//! TLIG YouTube Updater: the window. Network work runs on a background thread.

mod plan;
mod store;
mod theme;
mod youtube;

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Align, Layout, RichText, ScrollArea, Ui, vec2};
use plan::{Change, Job, Kind, Rule};
use store::Saved;
use theme::{Palette, SystemTheme, Tint};
use youtube::Client;

const APP_NAME: &str = "TLIG YouTube Updater";
const LOGO_PNG: &[u8] = include_bytes!("../logo.png");
/// Quota units one write costs; a new Google project usually gets 10,000 a day.
const WRITE_COST: usize = 50;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_app_id(store::APP_ID)
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([860.0, 540.0]),
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))),
    )
}

enum Event {
    Log(String),
    Videos(usize),
    Preview(Vec<Change>),
    /// Index of a change and whether it was written.
    Written(usize, Result<(), String>),
    Done,
}

#[derive(Clone, PartialEq)]
enum State {
    Waiting,
    Done,
    Failed(String),
}

struct App {
    saved: Saved,
    /// False when the rules file is damaged, so it isn't overwritten.
    can_save: bool,
    on_disk: Saved,
    secret_path: String,
    has_secret: bool,
    changes: Vec<Change>,
    states: Vec<State>,
    /// The job used for the preview; editing it makes the preview out of date.
    previewed: Option<Job>,
    scanned: Option<usize>,
    busy: bool,
    confirm: bool,
    cancel: Arc<AtomicBool>,
    log: VecDeque<String>,
    logo: Option<egui::TextureHandle>,
    settings: theme::Settings,
    saved_settings: theme::Settings,
    system: SystemTheme,
    palette: Palette,
    tx: Sender<Event>,
    rx: Receiver<Event>,
}

impl App {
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
        let (tx, rx) = mpsc::channel();
        let mut log = VecDeque::new();
        let (mut saved, can_save) = match Saved::load() {
            Ok(s) => (s, true),
            Err(e) => {
                log.push_back(format!("⚠ {e}. Fix or delete it, then restart."));
                (Saved::default(), false)
            }
        };
        if saved.rules.is_empty() {
            saved.rules.push(Rule::default());
        }
        Self {
            on_disk: saved.clone(),
            saved,
            can_save,
            secret_path: String::new(),
            has_secret: youtube::has_secret(),
            changes: Vec::new(),
            states: Vec::new(),
            previewed: None,
            scanned: None,
            busy: false,
            confirm: false,
            cancel: Arc::default(),
            log,
            logo: load_logo(ctx),
            settings,
            saved_settings: settings,
            system,
            palette,
            tx,
            rx,
        }
    }

    fn push_log(&mut self, line: String) {
        if self.log.len() == 2000 {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    /// Runs `work` on a thread with a signed-in client.
    fn spawn(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce(Client, &dyn Fn(Event), &AtomicBool) -> Result<(), String> + Send + 'static,
    ) {
        self.busy = true;
        self.cancel = Arc::default();
        let (tx, ctx, cancel) = (self.tx.clone(), ctx.clone(), self.cancel.clone());
        std::thread::spawn(move || {
            let send = |event| {
                let _ = tx.send(event);
                ctx.request_repaint();
            };
            let log = |line| send(Event::Log(line));
            if let Err(e) =
                Client::sign_in(&log, &cancel).and_then(|client| work(client, &send, &cancel))
            {
                log(format!("⚠ {e}"));
            }
            send(Event::Done);
        });
    }

    fn job(&self) -> Job {
        if self.saved.replace_all {
            Job::ReplaceAll {
                description: self.saved.new_description.clone(),
                comment: self.saved.new_comment.clone(),
            }
        } else {
            Job::FindReplace {
                rules: self.saved.rules.clone(),
                comments: self.saved.comments,
            }
        }
    }

    fn preview(&mut self, ctx: &egui::Context) {
        self.changes.clear();
        self.states.clear();
        self.scanned = None;
        let job = self.job();
        self.previewed = Some(job.clone());
        let protected: HashSet<String> = self.saved.protected.iter().cloned().collect();
        self.spawn(ctx, move |client, send, cancel| {
            let log = |line: String| send(Event::Log(line));
            log("Reading your videos…".into());
            let (channel, videos) = client.videos()?;
            send(Event::Videos(videos.len()));
            let mut changes = Vec::new();
            for video in videos.iter().filter(|v| !protected.contains(&v.id)) {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Preview stopped".into());
                }
                changes.extend(Change::new(
                    Kind::Description,
                    &video.id,
                    &video.id,
                    &video.title,
                    &video.description,
                    &job,
                ));
                if job.comments() {
                    match client.comment_changes(&channel, video, &job) {
                        Ok(found) => changes.extend(found),
                        Err(e) if e.contains("quotaExceeded") => return Err(e),
                        Err(e) => log(format!("⚠ Comments on \"{}\": {e}", video.title)),
                    }
                }
            }
            log(format!("Preview ready: {} change(s).", changes.len()));
            send(Event::Preview(changes));
            Ok(())
        });
    }

    /// The changes that "Apply" would write.
    fn ready(&self) -> Vec<(usize, Change)> {
        self.changes
            .iter()
            .zip(&self.states)
            .enumerate()
            .filter(|(_, (c, s))| {
                c.selected
                    && **s != State::Done
                    && c.problem().is_none()
                    && !self.saved.protected.contains(&c.video_id)
            })
            .map(|(i, (c, _))| (i, c.clone()))
            .collect()
    }

    fn apply(&mut self, ctx: &egui::Context) {
        let todo = self.ready();
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let backup = store::config_dir().join(format!("backup-{time}.json"));
        let written = serde_json::to_string_pretty(&todo.iter().map(|t| &t.1).collect::<Vec<_>>())
            .map_err(std::io::Error::from)
            .and_then(|text| store::write_atomic(&backup, &text));
        if let Err(e) = written {
            return self.push_log(format!("⚠ Nothing changed: could not save the backup: {e}"));
        }
        self.push_log(format!("Old text saved to {}", backup.display()));
        self.spawn(ctx, move |client, send, cancel| {
            for (i, change) in todo {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Stopped. The rest was not changed.".into());
                }
                let result = client.write(&change);
                let quota = result.as_ref().is_err_and(|e| e.contains("quotaExceeded"));
                send(Event::Written(i, result));
                if quota {
                    return Err("Daily quota used up. It resets at midnight Pacific time.".into());
                }
            }
            send(Event::Log("Finished.".into()));
            Ok(())
        });
    }

    fn pump(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Log(line) => self.push_log(line),
                Event::Videos(n) => self.scanned = Some(n),
                Event::Preview(changes) => {
                    self.states = vec![State::Waiting; changes.len()];
                    self.changes = changes;
                }
                Event::Written(i, result) => {
                    let title = self.changes[i].title.clone();
                    self.states[i] = match result {
                        Ok(()) => {
                            self.push_log(format!("✔ {title}"));
                            State::Done
                        }
                        Err(e) => {
                            self.push_log(format!("✖ {title}: {e}"));
                            State::Failed(e)
                        }
                    };
                }
                Event::Done => self.busy = false,
            }
        }
    }

    fn update_colors(&mut self, ctx: &egui::Context) {
        if self.settings.tint == Tint::System {
            self.system.poll();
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
        if self.settings != self.saved_settings && !ctx.input(|i| i.pointer.any_down()) {
            self.saved_settings = self.settings;
            if let Err(e) = self.settings.save() {
                self.push_log(format!("⚠ {e}"));
            }
        }
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if let Some(logo) = &self.logo {
                ui.add(
                    egui::Image::from_texture(logo)
                        .fit_to_exact_size(vec2(44.0, 44.0))
                        .corner_radius(8),
                );
            }
            ui.heading(RichText::new("YouTube Updater").strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let config = egui::containers::menu::MenuConfig::new()
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
                egui::containers::menu::MenuButton::new("🎨 Colors")
                    .config(config)
                    .ui(ui, |ui| {
                        for tint in Tint::ALL {
                            ui.radio_value(&mut self.settings.tint, tint, tint.name());
                        }
                        ui.separator();
                        let label = ui.label("Saturation");
                        ui.add(egui::Slider::new(
                            &mut self.settings.saturation,
                            0..=theme::Settings::MAX_SATURATION,
                        ))
                        .labelled_by(label.id);
                    });
                if self.has_secret
                    && ui
                        .add_enabled(!self.busy, egui::Button::new("Sign out"))
                        .on_hover_text("Forget the saved Google login on this computer")
                        .clicked()
                {
                    youtube::sign_out();
                    self.changes.clear();
                    self.states.clear();
                    self.push_log("Signed out.".into());
                }
            });
        });
    }

    fn setup(&mut self, ui: &mut Ui) {
        ui.strong("1. Google secret");
        if self.has_secret {
            ui.colored_label(self.palette.good, "✔ Added");
        } else {
            ui.weak("Drop your client_secret JSON onto this window, or type its path.");
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.secret_path)
                    .hint_text("/path/to/client_secret.json")
                    .desired_width(ui.available_width() - 60.0),
            );
            let dropped = ui.ctx().input(|i| {
                i.raw
                    .dropped_files
                    .first()
                    .and_then(|f| f.path.as_ref())
                    .map(|p| p.to_string_lossy().into_owned())
            });
            let add = ui.button("Add").clicked();
            if let Some(path) = &dropped {
                self.secret_path = path.clone();
            }
            if !self.busy && (add || dropped.is_some()) && !self.secret_path.trim().is_empty() {
                match youtube::import_secret(self.secret_path.trim()) {
                    Ok(()) => {
                        self.has_secret = true;
                        self.secret_path.clear();
                        youtube::sign_out();
                        self.push_log("Secret added.".into());
                    }
                    Err(e) => self.push_log(format!("⚠ {e}")),
                }
            }
        });
    }

    fn replace_all_editor(&mut self, ui: &mut Ui) {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "Overwrites the entire text on every video. Empty boxes are left alone.",
        );
        ScrollArea::vertical()
            .id_salt("replace_all")
            .max_height((ui.available_height() - 190.0).max(80.0))
            .show(ui, |ui| {
                ui.add_enabled_ui(!self.busy, |ui| {
                    for (label, text) in [
                        ("New description", &mut self.saved.new_description),
                        ("New comment (yours)", &mut self.saved.new_comment),
                    ] {
                        let label = ui.label(label);
                        ui.add(
                            egui::TextEdit::multiline(text)
                                .desired_rows(7)
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(label.id);
                    }
                });
            });
    }

    fn rules_editor(&mut self, ui: &mut Ui) {
        let mut remove = None;
        let count = self.saved.rules.len();
        ScrollArea::vertical()
            .max_height((ui.available_height() - 190.0).max(80.0))
            .show(ui, |ui| {
                ui.add_enabled_ui(!self.busy, |ui| {
                    for (i, rule) in self.saved.rules.iter_mut().enumerate() {
                        ui.group(|ui| {
                            for (label, text) in [
                                ("Find", &mut rule.find),
                                ("Replace with", &mut rule.replace),
                            ] {
                                let label = ui.label(label);
                                ui.add(
                                    egui::TextEdit::multiline(text)
                                        .desired_rows(2)
                                        .desired_width(f32::INFINITY),
                                )
                                .labelled_by(label.id);
                            }
                            if count > 1 && ui.small_button("✖ Remove rule").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if ui.button("➕ Add rule").clicked() {
                        self.saved.rules.push(Rule::default());
                    }
                });
            });
        if let Some(i) = remove {
            self.saved.rules.remove(i);
        }
        ui.add_enabled(
            !self.busy,
            egui::Checkbox::new(&mut self.saved.comments, "Also update my own comments"),
        );
    }

    fn rules_panel(&mut self, ui: &mut Ui) {
        self.setup(ui);
        ui.separator();
        ui.strong("2. What to change");
        ui.add_enabled_ui(!self.busy, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.saved.replace_all, false, "Find and replace");
                ui.selectable_value(&mut self.saved.replace_all, true, "Replace all");
            });
        });
        if self.saved.replace_all {
            self.replace_all_editor(ui);
        } else {
            self.rules_editor(ui);
        }
        ui.weak("YouTube's API can't pin comments. Editing works; pinning stays in YouTube.");
        ui.separator();
        ui.strong("3. Preview, then apply");
        let job = self.job();
        let can = self.has_secret && !job.is_empty() && !self.busy && self.can_save;
        if ui
            .add_enabled(can, egui::Button::new("🔍 Preview changes"))
            .clicked()
        {
            self.preview(ui.ctx());
        }
        let ready = self.ready().len();
        let stale = self.previewed != Some(self.job());
        if stale && !self.changes.is_empty() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Settings changed. Preview again.",
            );
        }
        let button = egui::Button::new(
            RichText::new(format!("▶ Apply {ready} change(s)"))
                .strong()
                .color(self.palette.bg),
        )
        .fill(self.palette.good)
        .min_size(vec2(ui.available_width(), 32.0));
        if self.busy {
            if ui.button("⏹ Stop").clicked() {
                self.cancel.store(true, Ordering::Relaxed);
            }
        } else if ui.add_enabled(ready > 0 && !stale, button).clicked() {
            self.confirm = true;
        }
    }

    fn changes_panel(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading(format!("Changes ({})", self.changes.len()));
            if self.busy {
                ui.spinner();
            }
            if let Some(n) = self.scanned {
                ui.weak(format!("{n} videos checked"));
            }
            if !self.changes.is_empty() {
                for (label, on) in [("Select all", true), ("Select none", false)] {
                    if ui
                        .add_enabled(!self.busy, egui::Button::new(label))
                        .clicked()
                    {
                        // Ones with a note must be ticked by hand.
                        for c in &mut self.changes {
                            c.selected = on && c.note.is_none();
                        }
                    }
                }
            }
        });
        if !self.saved.protected.is_empty() {
            let mut unprotect = None;
            ui.collapsing(
                format!("🔒 Protected videos ({})", self.saved.protected.len()),
                |ui| {
                    for id in &self.saved.protected {
                        ui.horizontal(|ui| {
                            ui.hyperlink_to(id, format!("https://youtu.be/{id}"));
                            if ui.small_button("Unprotect").clicked() {
                                unprotect = Some(id.clone());
                            }
                        });
                    }
                },
            );
            if let Some(id) = unprotect {
                self.saved.protected.retain(|p| *p != id);
            }
        }
        ui.separator();
        if self.changes.is_empty() {
            ui.weak("Add your rules, then choose Preview. Nothing is written until you apply.");
            return;
        }
        let mut protect = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (i, change) in self.changes.iter_mut().enumerate() {
                let protected = self.saved.protected.contains(&change.video_id);
                let problem = change.problem();
                let done = self.states[i] == State::Done;
                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let can = !self.busy && !done && !protected && problem.is_none();
                        ui.add_enabled(can, egui::Checkbox::without_text(&mut change.selected));
                        ui.strong(match change.kind {
                            Kind::Description => "Description",
                            Kind::Comment => "Comment",
                        });
                        ui.hyperlink_to(
                            &change.title,
                            format!("https://youtu.be/{}", change.video_id),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if protected {
                                ui.weak("🔒 protected");
                            } else if done {
                                ui.colored_label(self.palette.good, "✔ updated");
                            } else if ui
                                .add_enabled(!self.busy, egui::Button::new("🔒 Protect").small())
                                .on_hover_text("Never change this video or its comments")
                                .clicked()
                            {
                                protect = Some(change.video_id.clone());
                            }
                        });
                    });
                    if let Some(why) = problem.or(change.note) {
                        ui.colored_label(ui.visuals().warn_fg_color, why);
                    }
                    if let State::Failed(why) = &self.states[i] {
                        ui.colored_label(self.palette.bad, why);
                    }
                    let (old, new) = plan::changed_lines(&change.before, &change.after);
                    for (sign, lines, color) in
                        [("-", old, self.palette.bad), ("+", new, self.palette.good)]
                    {
                        for line in lines {
                            ui.label(
                                RichText::new(format!("{sign} {line}"))
                                    .monospace()
                                    .color(color),
                            );
                        }
                    }
                });
            }
        });
        self.saved.protected.extend(protect);
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        if !self.confirm {
            return;
        }
        let ready = self.ready().len();
        let mut choice = None;
        let modal = egui::Modal::new("confirm".into()).show(ctx, |ui| {
            ui.heading(format!("Change {ready} item(s) on YouTube?"));
            ui.label(format!(
                "Uses about {} quota units. The daily limit is usually 10,000.",
                ready * WRITE_COST
            ));
            if matches!(self.previewed, Some(Job::ReplaceAll { .. })) {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Replace all: each ticked text is overwritten completely.",
                );
            }
            ui.label("The old text is saved to a backup file first.");
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    choice = Some(false);
                }
                if ui.button("Apply").clicked() {
                    choice = Some(true);
                }
            });
        });
        if modal.should_close() {
            choice = Some(false);
        }
        if let Some(yes) = choice {
            self.confirm = false;
            if yes {
                self.apply(ctx);
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.pump();
        self.update_colors(ui.ctx());
        egui::Panel::top("top").show_inside(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(2.0);
        });
        egui::Panel::bottom("log")
            .resizable(true)
            .default_size(130.0)
            .min_size(60.0)
            .show_inside(ui, |ui| {
                ui.strong("Log");
                ScrollArea::vertical()
                    .auto_shrink(false)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for line in &self.log {
                            ui.monospace(line);
                        }
                    });
            });
        egui::Panel::right("rules")
            .resizable(true)
            .default_size(380.0)
            .min_size(300.0)
            .show_inside(ui, |ui| self.rules_panel(ui));
        egui::CentralPanel::default().show_inside(ui, |ui| self.changes_panel(ui));
        self.confirm_window(ui.ctx());
        // Save once the mouse is up, not on every frame.
        if self.can_save && self.saved != self.on_disk && !ui.ctx().input(|i| i.pointer.any_down())
        {
            self.on_disk = self.saved.clone();
            if let Err(e) = self.saved.save() {
                self.push_log(format!("⚠ {e}"));
            }
        }
    }
}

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
