//! The Linux IT Guy Toolbox — the GUI layer (egui/eframe). All system work lives in
//! `engine`; this file only draws state and turns clicks into queued tasks.

mod cleanup;
mod engine;
mod nixos;
mod theme;

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, Align, Layout, RichText, ScrollArea, TextWrapMode, Ui, vec2};
use engine::{
    Action, AppEntry, Catalog, CursorTheme, Event, Family, FlatpakScope, StepState, SystemScan,
    Task, Waker,
};
use theme::{Palette, SystemTheme, Tint};

const APP_NAME: &str = "The Linux IT Guy Toolbox";
const LOGO_PNG: &[u8] = include_bytes!("../logo.png");
const LOG_CAP: usize = 5000;

fn main() -> eframe::Result {
    if std::env::args().nth(1).as_deref() == Some(engine::HELPER_FLAG) {
        std::process::exit(engine::helper_main());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_app_id(engine::APP_ID)
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([820.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|cc| Ok(Box::new(Toolbox::new(&cc.egui_ctx)))),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Apps,
    Cursor,
    System,
    Cleanup,
}

/// A batch run in progress (or just finished, until dismissed).
struct RunView {
    tasks: Vec<Task>,
    states: Vec<StepState>,
    /// The run mirrors `queue[..tasks.len()]`; finished items leave the queue.
    from_queue: bool,
    finished: bool,
    cancelled: bool,
}

/// Deferred UI actions so drawing code can borrow `self` immutably.
enum Ui2 {
    Toggle(Task),
    Launch(Vec<String>),
}

/// Whether one source of an app is on the system.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Presence {
    /// The scan hasn't finished.
    Unknown,
    Missing,
    Installed,
    /// Comes from the user's own NixOS configuration, so Toolbox can't remove it.
    Theirs,
}

impl Presence {
    fn new(installed: Option<bool>) -> Self {
        match installed {
            None => Self::Unknown,
            Some(false) => Self::Missing,
            Some(true) => Self::Installed,
        }
    }
}

/// What the Cleanup tab shows.
#[derive(Default)]
struct CleanupView {
    /// Number of the latest scan; results of earlier ones are dropped.
    id: u64,
    /// The Flatpak scope that scan is for; `None` asks for a new scan.
    scope: Option<FlatpakScope>,
    items: Option<Vec<cleanup::Item>>,
}

struct Toolbox {
    family: Option<Family>,
    /// Why system packages can't be changed here, if they can't (NixOS).
    native_blocked: Option<&'static str>,
    catalog: Catalog,
    scan: Option<SystemScan>,
    cleanup: CleanupView,
    cursors: Vec<CursorTheme>,
    queue: Vec<Task>,
    run: Option<RunView>,
    log: VecDeque<String>,
    tab: Tab,
    filter: String,
    scope: FlatpakScope,
    cursor_choice: String,
    cursor_icons: HashMap<String, egui::TextureHandle>,
    logo: Option<egui::TextureHandle>,
    settings: theme::Settings,
    /// What the settings file holds, to notice changes.
    saved: theme::Settings,
    system: SystemTheme,
    palette: Palette,
    cancel: Arc<AtomicBool>,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    wake: Waker,
}

impl Toolbox {
    fn new(ctx: &egui::Context) -> Self {
        ctx.all_styles_mut(|s| {
            s.spacing.item_spacing = vec2(8.0, 6.0);
            s.spacing.button_padding = vec2(8.0, 4.0);
        });
        let settings = theme::Settings::load();
        let mut system = SystemTheme::default();
        system.poll();
        let palette = Palette::new(settings, system.palette);
        palette.apply(ctx);
        let family = Family::detect();
        let native_blocked = (family == Some(Family::NixOS))
            .then(nixos::unmanageable)
            .flatten();
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        let mut app = Self {
            family,
            native_blocked,
            catalog: engine::load_catalog(family),
            scan: None,
            cleanup: CleanupView::default(),
            cursors: engine::builtin_cursors(),
            queue: Vec::new(),
            run: None,
            log: VecDeque::with_capacity(256),
            tab: Tab::Apps,
            filter: String::new(),
            scope: FlatpakScope::System,
            cursor_choice: engine::BUILTIN_CURSORS[0].name.to_owned(),
            cursor_icons: HashMap::new(),
            logo: load_logo(ctx),
            settings,
            saved: settings,
            system,
            palette,
            cancel: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
            wake: Arc::new(move || repaint.request_repaint()),
        };
        app.after_catalog_load();
        app.rescan();
        app
    }

    fn after_catalog_load(&mut self) {
        let msg = format!(
            "{} · {} apps loaded from {}",
            self.family
                .map_or("Unsupported distro (Flatpak only)", Family::name),
            self.catalog.apps.len(),
            self.catalog.source
        );
        for w in std::mem::take(&mut self.catalog.warnings) {
            self.push_log(format!("⚠ {w}"));
        }
        self.push_log(msg);
    }

    fn rescan(&mut self) {
        self.cleanup.scope = None;
        engine::spawn_scan(self.family, self.tx.clone(), self.wake.clone());
    }

    fn push_log(&mut self, line: String) {
        if self.log.len() == LOG_CAP {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    fn running(&self) -> bool {
        self.run.as_ref().is_some_and(|r| !r.finished)
    }

    /// Queue entries that belong to the active run and must not be edited.
    fn locked_len(&self) -> usize {
        match &self.run {
            Some(r) if r.from_queue && !r.finished => r.tasks.len(),
            _ => 0,
        }
    }

    fn needs_root(&self, tasks: &[Task]) -> bool {
        let no_flatpak = self.scan.as_ref().is_some_and(|s| !s.flatpak_available);
        tasks
            .iter()
            .any(|t| t.needs_root(self.scope) || (no_flatpak && t.is_flatpak()))
    }

    // -- events --------------------------------------------------------------

    fn pump(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Event::Log(line) => self.push_log(line),
                Event::Step(i, state) => {
                    if let Some(slot) = self.run.as_mut().and_then(|r| r.states.get_mut(i)) {
                        *slot = state;
                    }
                }
                Event::Finished { cancelled } => self.finish_run(cancelled),
                Event::Scanned(scan) => {
                    let mut scan = *scan;
                    self.cursors = std::mem::take(&mut scan.cursors);
                    self.cursor_icons.clear();
                    self.scan = Some(scan);
                }
                Event::Cleanup(id, items) if id == self.cleanup.id => {
                    self.cleanup.items = Some(items);
                }
                Event::Cleanup(..) => {}
            }
        }
    }

    fn finish_run(&mut self, cancelled: bool) {
        let Some(run) = self.run.as_mut() else { return };
        run.finished = true;
        run.cancelled = cancelled;
        let ok = run.states.iter().filter(|s| **s == StepState::Done).count();
        let failed = run
            .states
            .iter()
            .filter(|s| matches!(s, StepState::Failed(_)))
            .count();
        if run.from_queue {
            let (n, states) = (run.tasks.len(), &run.states);
            let mut i = 0;
            self.queue.retain(|_| {
                let keep = i >= n || states[i] != StepState::Done;
                i += 1;
                keep
            });
        }
        let stopped = if cancelled { ", stopped early" } else { "" };
        self.push_log(format!(
            "── Finished: {ok} succeeded, {failed} failed{stopped} ──"
        ));
        self.rescan();
    }

    fn start_run(&mut self, tasks: Vec<Task>, from_queue: bool) {
        if self.running() || tasks.is_empty() {
            return;
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        self.push_log(format!("── Running {} task(s) ──", tasks.len()));
        let opts = engine::RunOptions {
            family: self.family,
            scope: self.scope,
        };
        engine::spawn_run(
            tasks.clone(),
            opts,
            self.cancel.clone(),
            self.tx.clone(),
            self.wake.clone(),
        );
        let states = vec![StepState::Pending; tasks.len()];
        self.run = Some(RunView {
            tasks,
            states,
            from_queue,
            finished: false,
            cancelled: false,
        });
    }

    /// Adds a task, or removes it if the identical task is already queued.
    /// A conflicting task (e.g. install vs. remove of the same app) is replaced.
    /// Updates are kept at the front so the queue shows the real run order.
    fn toggle(&mut self, task: Task) {
        let locked = self.locked_len();
        if let Some(pos) = self.queue.iter().skip(locked).position(|t| *t == task) {
            self.queue.remove(locked + pos);
            return;
        }
        let mut i = 0;
        self.queue.retain(|t| {
            let keep = i < locked || !t.conflicts(&task);
            i += 1;
            keep
        });
        self.queue.push(task);
        self.queue[locked..].sort_by_key(Task::run_priority);
    }

    fn apply(&mut self, action: Option<Ui2>) {
        match action {
            Some(Ui2::Toggle(task)) => self.toggle(task),
            Some(Ui2::Launch(argv)) => {
                let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
                if let Err(e) = engine::launch(&argv) {
                    self.push_log(format!("Could not launch {}: {e}", argv[0]));
                }
            }
            None => {}
        }
    }

    // -- colors --------------------------------------------------------------

    /// Applies and saves a changed color choice, and follows the Omarchy theme.
    fn update_colors(&mut self, ctx: &egui::Context) {
        if self.settings.tint == Tint::System {
            self.system.poll();
            // Nothing else redraws an idle window when the theme changes.
            if self.system.palette.is_some() {
                ctx.request_repaint_after(theme::POLL);
            }
        }
        let palette = Palette::new(self.settings, self.system.palette);
        if palette != self.palette {
            self.palette = palette;
            palette.apply(ctx);
            ctx.request_repaint();
        }
        // Wait until the saturation slider is let go.
        if self.settings != self.saved && !ctx.input(|i| i.pointer.any_down()) {
            self.saved = self.settings;
            if let Err(e) = self.settings.save() {
                self.push_log(format!("⚠ {e}"));
            }
        }
    }

    fn colors_menu(&mut self, ui: &mut Ui) {
        // Stays open so several themes can be tried in a row.
        let config = egui::containers::menu::MenuConfig::new()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        egui::containers::menu::MenuButton::new("🎨 Colors")
            .config(config)
            .ui(ui, |ui| {
                for tint in Tint::ALL {
                    let choice = ui.radio_value(&mut self.settings.tint, tint, tint.name());
                    if tint == Tint::System {
                        choice.on_hover_text(
                            "Follows your Omarchy theme and changes with it. Dark on other desktops.",
                        );
                    }
                }
                ui.separator();
                let label = ui.label("Saturation");
                ui.add(egui::Slider::new(
                    &mut self.settings.saturation,
                    0..=theme::Settings::MAX_SATURATION,
                ))
                .labelled_by(label.id);
            });
    }

    // -- panels --------------------------------------------------------------

    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            match &self.logo {
                Some(logo) => {
                    let image = egui::Image::from_texture(logo)
                        .fit_to_exact_size(vec2(44.0, 44.0))
                        .corner_radius(8);
                    ui.add(image).on_hover_text(APP_NAME);
                }
                None => drop(ui.heading(RichText::new(APP_NAME).strong())),
            }
            ui.separator();
            ui.selectable_value(&mut self.tab, Tab::Apps, "📦 Apps");
            ui.selectable_value(&mut self.tab, Tab::Cursor, "🖱 Cursor");
            ui.selectable_value(&mut self.tab, Tab::System, "⚙ System");
            ui.selectable_value(&mut self.tab, Tab::Cleanup, "🗑 Cleanup");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button("⟳ Rescan")
                    .on_hover_text("Re-check installed apps and themes")
                    .clicked()
                {
                    self.rescan();
                }
                self.colors_menu(ui);
                egui::ComboBox::from_id_salt("scope")
                    .selected_text(match self.scope {
                        FlatpakScope::System => "Flatpak: system-wide",
                        FlatpakScope::User => "Flatpak: per-user",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.scope,
                            FlatpakScope::System,
                            "System-wide (needs admin)",
                        );
                        ui.selectable_value(
                            &mut self.scope,
                            FlatpakScope::User,
                            "Per-user (no admin)",
                        );
                    });
                ui.weak(self.family.map_or("unsupported distro", Family::name));
            });
        });
    }

    fn apps_tab(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("🔍 Search apps…")
                    .desired_width(260.0),
            );
            if !self.filter.is_empty() && ui.small_button("✖").clicked() {
                self.filter.clear();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button("Reload")
                    .on_hover_text("Re-read apps_config.csv")
                    .clicked()
                {
                    self.catalog = engine::load_catalog(self.family);
                    self.after_catalog_load();
                }
                if ui.button("✏ Edit apps_config.csv").clicked() {
                    let path = engine::user_config_path();
                    if let Err(e) = engine::launch(&["xdg-open", &path.to_string_lossy()]) {
                        self.push_log(format!("Could not open {}: {e}", path.display()));
                    }
                }
            });
        });
        if self.family == Some(Family::NixOS) {
            ui.weak(self.native_blocked.unwrap_or(
                "System apps go into /etc/nixos/linux-toolbox.nix, which is added to the imports in configuration.nix, and nixos-rebuild applies them.",
            ));
        }
        ui.separator();

        let needle = self.filter.trim().to_lowercase();
        let mut action = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.catalog.apps.is_empty() {
                ui.label("No apps loaded — check the log for apps_config.csv errors.");
            }
            for group in self.catalog.apps.chunk_by(|a, b| a.category == b.category) {
                if !group.iter().any(|a| a.matches(&needle)) {
                    continue;
                }
                let header =
                    egui::CollapsingHeader::new(RichText::new(&group[0].category).heading())
                        .id_salt(&group[0].category)
                        .default_open(true);
                let header = if needle.is_empty() {
                    header
                } else {
                    header.open(Some(true))
                };
                header.show(ui, |ui| {
                    for app in group.iter().filter(|a| a.matches(&needle)) {
                        if let Some(a) = self.app_row(ui, app) {
                            action = Some(a);
                        }
                    }
                });
            }
        });
        self.apply(action);
    }

    fn app_row(&self, ui: &mut Ui, app: &AppEntry) -> Option<Ui2> {
        let mut action = None;
        let scan = self.scan.as_ref();
        ui.horizontal(|ui| {
            ui.label(RichText::new(&app.label).strong());
            if !app.notes.is_empty() {
                ui.weak(&app.notes);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(id) = &app.flatpak {
                    let presence = Presence::new(scan.map(|s| s.flatpaks.contains(id)));
                    let queued = self.queue.iter().find_map(|t| t.flatpak_action(id));
                    let make = |action| Task::Flatpak {
                        action,
                        label: app.label.clone(),
                        id: id.clone(),
                    };
                    let launch = || vec!["flatpak".into(), "run".into(), id.clone()];
                    action = source_controls(
                        ui,
                        &self.palette,
                        "Flatpak",
                        presence,
                        queued,
                        make,
                        Some(launch),
                    );
                }
                let native_here = !app.native.is_empty() && self.native_blocked.is_none();
                if let (true, Some(fam)) = (native_here, self.family) {
                    if app.flatpak.is_some() {
                        ui.separator();
                    }
                    // On NixOS `native` holds only what Toolbox added; apps from the
                    // user's own configuration are recognised by their command.
                    let ours = scan.map(|s| app.native.iter().all(|p| s.native.contains(p)));
                    let mut presence = Presence::new(ours);
                    let command = app.exec.split_whitespace().next().unwrap_or_default();
                    if presence == Presence::Missing
                        && scan.is_some_and(|s| s.nix_commands.contains(command))
                    {
                        presence = Presence::Theirs;
                    }
                    let queued = self.queue.iter().find_map(|t| t.native_action(&app.native));
                    let make = |action| Task::Native {
                        action,
                        label: app.label.clone(),
                        packages: app.native.clone(),
                    };
                    let launch = || app.exec.split_whitespace().map(str::to_owned).collect();
                    let launch = (!app.exec.is_empty()).then_some(launch);
                    let clicked = source_controls(
                        ui,
                        &self.palette,
                        fam.manager(),
                        presence,
                        queued,
                        make,
                        launch,
                    );
                    action = clicked.or(action.take());
                }
            });
        });
        action
    }

    fn cursor_tab(&mut self, ui: &mut Ui) {
        ui.heading("Cursor theme");
        let current = self
            .scan
            .as_ref()
            .and_then(|s| s.current_cursor.as_deref())
            .unwrap_or("unknown");
        ui.label(format!("Saved theme: {current}"));
        let session = self.scan.as_ref().and_then(|s| s.session_cursor.as_deref());
        if let Some(session) = session.filter(|s| *s != current && engine::cursor_needs_relogin()) {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("This COSMIC session is still showing {session}. COSMIC loads the cursor at login, so log out and back in to switch."),
            );
        }
        ui.add_space(6.0);
        for theme in &self.cursors {
            if let Some(p) = &theme.preview
                && !self.cursor_icons.contains_key(&theme.name)
            {
                let image = egui::ColorImage::from_rgba_unmultiplied(p.size, &p.rgba);
                let texture = ui.ctx().load_texture(
                    format!("cursor-{}", theme.name),
                    image,
                    egui::TextureOptions::LINEAR,
                );
                self.cursor_icons.insert(theme.name.clone(), texture);
            }
        }
        let mut pick = None;
        ScrollArea::vertical()
            .max_height(ui.available_height() - 120.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for theme in &self.cursors {
                    ui.horizontal(|ui| {
                        // Drawn at half its pixel size, so it stays sharp on 2x screens.
                        let icon = vec2(32.0, 32.0);
                        match self.cursor_icons.get(&theme.name) {
                            Some(t) => ui.add_sized(
                                icon,
                                egui::Image::new((t.id(), (t.size_vec2() * 0.5).min(icon))),
                            ),
                            None => ui.allocate_exact_size(icon, egui::Sense::hover()).1,
                        };
                        if ui
                            .radio(self.cursor_choice == theme.name, &theme.label)
                            .clicked()
                        {
                            pick = Some(theme.name.clone());
                        }
                        if theme.installed {
                            ui.colored_label(self.palette.good, "installed");
                        } else if let Some(note) = theme.note {
                            ui.weak(note);
                        }
                        if current == theme.name {
                            ui.strong("· active");
                        }
                    });
                }
            });
        if let Some(name) = pick {
            self.cursor_choice = name;
        }
        ui.add_space(8.0);
        let task = Task::Cursor {
            theme: self.cursor_choice.clone(),
        };
        ui.horizontal(|ui| {
            let queued = self.queue.contains(&task);
            if ui
                .button(if queued {
                    "✔ Queued (click to remove)"
                } else {
                    "➕ Add to queue"
                })
                .clicked()
            {
                self.toggle(task.clone());
            }
            if ui
                .add_enabled(!self.running(), egui::Button::new("⚡ Apply now"))
                .clicked()
            {
                self.start_run(vec![task], false);
            }
        });
        ui.add_space(6.0);
        ui.weak(
            "Themes are installed per-user into ~/.local/share/icons (no admin needed) and applied via \
             gsettings (GNOME, Cinnamon, MATE, Budgie), plasma-apply-cursortheme (KDE), xfconf (Xfce), \
             hyprctl/swaymsg (live), plus the XCursor default, GTK settings.ini and ~/.config/environment.d.",
        );
    }

    fn system_tab(&mut self, ui: &mut Ui) {
        ui.heading("System");
        egui::Grid::new("sysinfo")
            .num_columns(2)
            .spacing([16.0, 6.0])
            .show(ui, |ui| {
                ui.label("Distribution family");
                ui.label(
                    self.family
                        .map_or("unsupported (Flatpak only)", Family::name),
                );
                ui.end_row();
                ui.label("Package manager");
                ui.label(self.family.map_or("—", Family::manager));
                ui.end_row();
                ui.label("Flatpak");
                ui.label(match &self.scan {
                    None => "checking…",
                    Some(s) if s.flatpak_available => "available",
                    Some(_) => "not installed (installed automatically when needed)",
                });
                ui.end_row();
                ui.label("App list");
                ui.label(&self.catalog.source);
                ui.end_row();
            });
        ui.add_space(10.0);
        let mut toggle = None;
        ui.horizontal(|ui| {
            let upgrade = Task::UpgradeSystem;
            let label = if self.queue.contains(&upgrade) {
                "✔ System update queued"
            } else {
                "➕ Queue system update"
            };
            if ui
                .add_enabled(
                    self.family.is_some() && self.native_blocked.is_none(),
                    egui::Button::new(label),
                )
                .clicked()
            {
                toggle = Some(upgrade);
            }
            let flatpaks = Task::UpdateFlatpaks;
            let label = if self.queue.contains(&flatpaks) {
                "✔ Flatpak update queued"
            } else {
                "➕ Queue Flatpak update"
            };
            if ui.button(label).clicked() {
                toggle = Some(flatpaks);
            }
        });
        if let Some(t) = toggle {
            self.toggle(t);
        }
    }

    fn cleanup_tab(&mut self, ui: &mut Ui) {
        // Scanned when the tab is opened, not at startup: it can take a while.
        if self.cleanup.scope != Some(self.scope) && !self.running() {
            self.cleanup.id += 1;
            self.cleanup.scope = Some(self.scope);
            self.cleanup.items = None;
            cleanup::spawn_scan(
                self.cleanup.id,
                self.family,
                self.scope,
                self.tx.clone(),
                self.wake.clone(),
            );
        }
        ui.heading("Cleanup");
        ui.weak("Pick what to clear. Nothing is deleted until you run the queue, and your apps and personal files are never touched.");
        ui.separator();
        let Some(items) = &self.cleanup.items else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Checking how much space can be freed…");
            });
            return;
        };
        let mut toggle = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for item in items {
                let task = Task::Clean(item.kind);
                let queued = self.queue.contains(&task);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(item.kind.label()).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let button = if queued {
                            egui::Button::new(RichText::new("✔ Queued").color(self.palette.text))
                                .fill(ui.visuals().selection.bg_fill)
                        } else {
                            egui::Button::new("➕ Add to queue")
                        };
                        if ui.add_enabled(queued || !item.is_clean(), button).clicked() {
                            toggle = Some(task);
                        }
                        match item.bytes {
                            Some(0) => ui.colored_label(self.palette.good, "clean"),
                            Some(bytes) => ui.strong(format!("about {}", cleanup::human(bytes))),
                            None => ui.weak("size unknown"),
                        };
                    });
                });
                ui.add(egui::Label::new(RichText::new(&item.detail).weak()).wrap());
                ui.add_space(8.0);
            }
        });
        if let Some(t) = toggle {
            self.toggle(t);
        }
    }

    fn queue_panel(&mut self, ui: &mut Ui) {
        if self.run.is_some() {
            return self.run_panel(ui);
        }
        let mut run_now = false;
        egui::Panel::bottom("queue_actions").show_inside(ui, |ui| {
            ui.add_space(6.0);
            if self.needs_root(&self.queue) {
                ui.small(
                    "🔒 Needs administrator access — you will be asked once for the whole run.",
                );
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.queue.is_empty(), egui::Button::new("🗑 Clear"))
                    .clicked()
                {
                    self.queue.clear();
                }
                let run = egui::Button::new(
                    RichText::new("▶ Apply / Run Queue")
                        .strong()
                        .color(self.palette.bg),
                )
                .fill(self.palette.good)
                .min_size(vec2(ui.available_width(), 32.0));
                run_now = ui.add_enabled(!self.queue.is_empty(), run).clicked();
            });
            ui.add_space(4.0);
        });
        egui::CentralPanel::default().show_inside(ui, |ui| {
            ui.heading(format!("Queue ({})", self.queue.len()));
            if self.queue.iter().any(|t| t.run_priority() < 2) {
                ui.small("System and Flatpak updates always run first.");
            }
            if self.queue.iter().any(|t| matches!(t, Task::Clean(_))) {
                ui.small("Cleanup always runs last.");
            }
            ui.separator();
            if self.queue.is_empty() {
                ui.weak("Nothing queued yet. Pick apps, a cursor theme or system updates, then run them all in one go.");
                return;
            }
            let (len, mut op) = (self.queue.len(), None);
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for (i, task) in self.queue.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.weak(format!("{}.", i + 1));
                        ui.label(task.title());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("✖").on_hover_text("Remove").clicked() {
                                op = Some((i, 0));
                            }
                            // Moves never cross the updates-first and cleanup-last boundaries.
                            let same = |j: usize| self.queue[j].run_priority() == task.run_priority();
                            let down = i + 1 < len && same(i + 1);
                            let up = i > 0 && same(i - 1);
                            if ui.add_enabled(down, egui::Button::new("⬇").small()).clicked() {
                                op = Some((i, 1));
                            }
                            if ui.add_enabled(up, egui::Button::new("⬆").small()).clicked() {
                                op = Some((i, -1));
                            }
                        });
                    });
                }
            });
            match op {
                Some((i, 0)) => {
                    self.queue.remove(i);
                }
                Some((i, 1)) => self.queue.swap(i, i + 1),
                Some((i, _)) => self.queue.swap(i, i - 1),
                None => {}
            }
        });
        if run_now {
            self.queue.sort_by_key(Task::run_priority);
            self.start_run(self.queue.clone(), true);
        }
    }

    fn run_panel(&mut self, ui: &mut Ui) {
        let Some(run) = &self.run else { return };
        let total = run.tasks.len();
        let done = run
            .states
            .iter()
            .filter(|s| !matches!(s, StepState::Pending | StepState::Running))
            .count();
        let extra = if run.from_queue {
            self.queue.len().saturating_sub(total)
        } else {
            self.queue.len()
        };
        let mut dismiss = false;
        egui::Panel::bottom("run_actions").show_inside(ui, |ui| {
            ui.add_space(6.0);
            if extra > 0 {
                ui.small(format!("{extra} more task(s) queued for the next run."));
            }
            if run.finished {
                dismiss = ui
                    .add_sized(
                        [ui.available_width(), 30.0],
                        egui::Button::new("Done — back to queue"),
                    )
                    .clicked();
            } else {
                let stopping = self.cancel.load(Ordering::Relaxed);
                let label = if stopping {
                    "Stopping after current step…"
                } else {
                    "⏹ Stop after current step"
                };
                if ui
                    .add_enabled(
                        !stopping,
                        egui::Button::new(label).min_size(vec2(ui.available_width(), 30.0)),
                    )
                    .clicked()
                {
                    self.cancel.store(true, Ordering::Relaxed);
                }
            }
            ui.add_space(4.0);
        });
        egui::CentralPanel::default().show_inside(ui, |ui| {
            ui.heading(match (run.finished, run.cancelled) {
                (false, _) => "Running…",
                (true, true) => "Run stopped",
                (true, false) => "Run finished",
            });
            ui.add(
                egui::ProgressBar::new(done as f32 / total.max(1) as f32)
                    .text(format!("{done} / {total} steps")),
            );
            ui.separator();
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for (i, (task, state)) in run.tasks.iter().zip(&run.states).enumerate() {
                    ui.horizontal(|ui| {
                        let error = ui.visuals().error_fg_color;
                        let _ = match state {
                            StepState::Pending => ui.weak("•"),
                            StepState::Running => ui.spinner(),
                            StepState::Done => ui.colored_label(self.palette.good, "✔"),
                            StepState::Failed(_) => ui.colored_label(error, "✖"),
                            StepState::Skipped => ui.weak("⏭"),
                        };
                        let title = RichText::new(task.title());
                        ui.label(if *state == StepState::Running {
                            title.strong()
                        } else {
                            title
                        });
                    });
                    if let StepState::Failed(why) = state {
                        ui.indent(("failed", i), |ui| {
                            ui.colored_label(ui.visuals().error_fg_color, why)
                        });
                    }
                }
            });
        });
        if dismiss {
            self.run = None;
        }
    }

    fn log_panel(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.strong("Log");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Clear").clicked() {
                    self.log.clear();
                }
                if ui.small_button("Copy").clicked() {
                    let text = self
                        .log
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join("\n");
                    ui.ctx().copy_text(text);
                }
            });
        });
        let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
        ScrollArea::both()
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show_rows(ui, row_height, self.log.len(), |ui, rows| {
                for line in self.log.range(rows) {
                    ui.add(
                        egui::Label::new(RichText::new(line).monospace())
                            .wrap_mode(TextWrapMode::Extend),
                    );
                }
            });
    }
}

/// Decodes the embedded logo once at startup (192 px RGBA PNG).
fn load_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(LOGO_PNG))
        .read_info()
        .ok()?;
    let mut buf = vec![0; decoder.output_buffer_size()?];
    let info = decoder.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let size = [info.width as usize, info.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &buf[..info.buffer_size()]);
    Some(ctx.load_texture("logo", image, egui::TextureOptions::LINEAR))
}

/// Status badge + install/remove (+ launch) buttons for one source of an app,
/// laid out right-to-left. Returns what was clicked.
fn source_controls(
    ui: &mut Ui,
    palette: &Palette,
    source: &str,
    presence: Presence,
    queued: Option<Action>,
    make: impl Fn(Action) -> Task,
    launch: Option<impl FnOnce() -> Vec<String>>,
) -> Option<Ui2> {
    let mut out = None;
    let accent = ui.visuals().selection.bg_fill;
    if let Some(action) = queued {
        let text = if action == Action::Install {
            "✔ Install queued"
        } else {
            "✔ Remove queued"
        };
        if ui
            .add(egui::Button::new(RichText::new(text).color(palette.text)).fill(accent))
            .on_hover_text("Click to unqueue")
            .clicked()
        {
            out = Some(Ui2::Toggle(make(action)));
        }
    } else {
        if matches!(presence, Presence::Unknown | Presence::Missing)
            && ui.button("Install").clicked()
        {
            out = Some(Ui2::Toggle(make(Action::Install)));
        }
        if matches!(presence, Presence::Unknown | Presence::Installed)
            && ui.button("Remove").clicked()
        {
            out = Some(Ui2::Toggle(make(Action::Remove)));
        }
    }
    if matches!(presence, Presence::Installed | Presence::Theirs) {
        if let Some(launch) = launch
            && ui.small_button("⏵").on_hover_text("Launch").clicked()
        {
            out = Some(Ui2::Launch(launch()));
        }
        let badge = ui.colored_label(palette.good, "installed");
        if presence == Presence::Theirs {
            badge.on_hover_text("Comes from your own NixOS configuration; remove it there");
        }
    }
    ui.weak(source);
    out
}

impl eframe::App for Toolbox {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.pump();
        self.update_colors(ui.ctx());
        egui::Panel::top("top").show_inside(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(2.0);
        });
        egui::Panel::right("queue")
            .resizable(true)
            .default_size(380.0)
            .min_size(300.0)
            .show_inside(ui, |ui| self.queue_panel(ui));
        egui::Panel::bottom("log")
            .resizable(true)
            .default_size(190.0)
            .min_size(80.0)
            .show_inside(ui, |ui| self.log_panel(ui));
        egui::CentralPanel::default().show_inside(ui, |ui| match self.tab {
            Tab::Apps => self.apps_tab(ui),
            Tab::Cursor => self.cursor_tab(ui),
            Tab::System => self.system_tab(ui),
            Tab::Cleanup => self.cleanup_tab(ui),
        });
    }
}
