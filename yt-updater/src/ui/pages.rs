//! The sidebar and the six pages.

use eframe::egui::{self, Align, Button, Layout, Margin, RichText, ScrollArea, Ui, vec2};

use super::widgets::{card, count, line_box, pill, primary, text_box, title};
use super::{App, Page, Source, State, WRITE_COST};
use crate::links::Health;
use crate::plan::{self, Kind, Mode, Rule};
use crate::store::{self, Template};
use crate::theme::{Settings, Tint};

/// Longest diff shown per side before it is folded.
const DIFF_LINES: usize = 6;

impl App {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
        let p = self.palette;
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(210.0)
            .show_inside(ui, |ui| self.sidebar(ui));
        egui::Panel::bottom("status").show_inside(ui, |ui| self.status(ui));
        let frame = egui::Frame::new()
            .fill(p.bg)
            .inner_margin(Margin::symmetric(24, 18));
        egui::CentralPanel::default()
            .frame(frame)
            .show_inside(ui, |ui| match self.page {
                Page::Videos => self.videos_page(ui),
                Page::Edit => self.edit_page(ui),
                Page::Review => self.review_page(ui),
                Page::Links => self.links_page(ui),
                Page::History => self.history_page(ui),
                Page::Settings => self.settings_page(ui),
            });
        self.confirm_window(ui.ctx());
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if let Some(logo) = &self.logo {
                ui.add(
                    egui::Image::from_texture(logo)
                        .fit_to_exact_size(vec2(44.0, 44.0))
                        .corner_radius(10),
                );
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("YouTube").strong().size(17.0));
                ui.label(RichText::new("Updater").color(self.palette.dim));
            });
        });
        ui.add_space(18.0);
        let targets = self.targets().len();
        let ready = self.ready().len();
        let items = [
            (Page::Videos, "1   Videos", targets),
            (Page::Edit, "2   Edit", 0),
            (Page::Review, "3   Review", ready),
            (Page::Links, "Link check", 0),
            (Page::History, "History", self.queue.len()),
            (Page::Settings, "Settings", 0),
        ];
        for (page, name, n) in items {
            if page == Page::Links {
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);
            }
            let text = if n > 0 {
                format!("{name}   ({n})")
            } else {
                name.to_owned()
            };
            let button = Button::selectable(self.page == page, text)
                .corner_radius(8)
                .min_size(vec2(ui.available_width(), 38.0));
            if ui.add(button).clicked() {
                self.page = page;
            }
        }
    }

    fn status(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if let Some(what) = self.busy {
                ui.spinner();
                ui.label(match self.progress {
                    Some((n, total)) => format!("{what} {n} of {total}"),
                    None => what.to_owned(),
                });
                if ui.button("Stop").clicked() {
                    self.cancel
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            let last = self.log.back().cloned().unwrap_or_else(|| "Ready".into());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button("Log", |ui| {
                    ui.set_min_width(520.0);
                    if ui.button("Copy all").clicked() {
                        let all: Vec<_> = self.log.iter().cloned().collect();
                        ui.ctx().copy_text(all.join("\n"));
                    }
                    ScrollArea::vertical()
                        .max_height(320.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for line in &self.log {
                                ui.monospace(line);
                            }
                        });
                });
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(last).color(self.palette.dim)).truncate(),
                    );
                });
            });
        });
        ui.add_space(4.0);
    }

    fn videos_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        title(ui, &p, "Videos", "Tick the videos you want to change.");
        ui.horizontal(|ui| {
            let can = self.blocked().is_none();
            let load = if self.videos.is_empty() {
                primary(ui, &p, can, "Load my videos")
            } else {
                ui.add_enabled(can, Button::new("Reload")).clicked()
            };
            if load {
                self.load_videos(ui.ctx());
            }
            if let Some(why) = self.blocked() {
                ui.label(RichText::new(why).color(p.dim));
            }
        });
        if self.videos.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(line_box(&mut self.search, "Search titles", 240.0));
            for (label, text) in [("From", &mut self.from), ("To", &mut self.to)] {
                let label = ui.label(label);
                ui.add(line_box(text, "YYYY-MM-DD", 125.0))
                    .labelled_by(label.id);
            }
        });
        let needle = self.search.trim().to_lowercase();
        let (from, to) = (self.from.trim(), self.to.trim());
        let shown: Vec<usize> = (0..self.videos.len())
            .filter(|&i| {
                let v = &self.videos[i];
                v.title.to_lowercase().contains(&needle)
                    && (from.is_empty() || v.date.as_str() >= from)
                    // "2026-03" includes every day in March.
                    && (to.is_empty() || v.date.as_str() <= to || v.date.starts_with(to))
            })
            .collect();
        ui.horizontal(|ui| {
            if ui.button("Tick shown").clicked() {
                self.picked
                    .extend(shown.iter().map(|&i| self.videos[i].id.clone()));
            }
            if ui.button("Only shown").clicked() {
                self.picked = shown.iter().map(|&i| self.videos[i].id.clone()).collect();
            }
            if ui.button("Untick all").clicked() {
                self.picked.clear();
            }
            ui.label(
                RichText::new(format!(
                    "{} shown · {} ticked",
                    shown.len(),
                    self.targets().len()
                ))
                .color(p.dim),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, &p, !self.targets().is_empty(), "Next: Edit  ➡") {
                    self.page = Page::Edit;
                }
            });
        });
        ui.separator();
        let mut toggle_protect = None;
        ScrollArea::vertical()
            .auto_shrink(false)
            .show_rows(ui, 34.0, shown.len(), |ui, rows| {
                for &i in &shown[rows] {
                    let video = &self.videos[i];
                    let protected = self.saved.protected.contains(&video.id);
                    ui.horizontal(|ui| {
                        ui.set_height(34.0);
                        let mut on = self.picked.contains(&video.id) && !protected;
                        if ui
                            .add_enabled(!protected, egui::Checkbox::without_text(&mut on))
                            .changed()
                        {
                            if on {
                                self.picked.insert(video.id.clone());
                            } else {
                                self.picked.remove(&video.id);
                            }
                        }
                        ui.label(RichText::new(&video.date).monospace().color(p.dim));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(14.0); // clear of the scroll bar
                            let label = if protected { "Unprotect" } else { "Protect" };
                            if ui
                                .small_button(label)
                                .on_hover_text("Protected videos are never changed")
                                .clicked()
                            {
                                toggle_protect = Some(video.id.clone());
                            }
                            if protected {
                                pill(ui, "protected", p.warn);
                            }
                            if video.private {
                                pill(ui, "private", p.dim);
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(&video.title).truncate());
                            });
                        });
                    });
                }
            });
        if let Some(id) = toggle_protect {
            match self.saved.protected.iter().position(|x| *x == id) {
                Some(at) => drop(self.saved.protected.remove(at)),
                None => self.saved.protected.push(id),
            }
        }
    }

    fn edit_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        title(ui, &p, "Edit", "Choose what happens to the ticked videos.");
        ui.horizontal(|ui| {
            for (mode, name) in [
                (Mode::FindReplace, "Find and replace"),
                (Mode::ReplaceAll, "Replace all"),
                (Mode::AddTop, "Add to top"),
                (Mode::AddBottom, "Add to bottom"),
            ] {
                let button = Button::selectable(self.saved.mode == mode, name)
                    .corner_radius(8)
                    .frame_when_inactive(true);
                if ui.add(button).clicked() {
                    self.saved.mode = mode;
                }
            }
        });
        ui.add_space(4.0);
        egui::Panel::bottom("edit_footer")
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show_inside(ui, |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let ticked = self.targets().len();
                    let why = self.blocked().or_else(|| {
                        if ticked == 0 {
                            Some("Tick some videos first.")
                        } else if self.saved.job().is_empty() {
                            Some("Type something to change.")
                        } else {
                            None
                        }
                    });
                    let label = format!("Preview {}  ➡", count(ticked, "video"));
                    if primary(ui, &p, why.is_none(), &label) {
                        self.preview(ui.ctx());
                    }
                    ui.label(RichText::new(why.unwrap_or("Nothing is written yet.")).color(p.dim));
                });
            });
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.saved.mode == Mode::FindReplace {
                self.rules_editor(ui);
            } else {
                self.text_editor(ui);
            }
        });
    }

    fn rules_editor(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let mut remove = None;
        let several = self.saved.rules.len() > 1;
        for (i, rule) in self.saved.rules.iter_mut().enumerate() {
            card(ui, &p, |ui| {
                ui.columns(2, |columns| {
                    text_box(&mut columns[0], "Find", &mut rule.find, 3);
                    text_box(&mut columns[1], "Replace with", &mut rule.replace, 3);
                });
                if several && ui.small_button("Remove rule").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.saved.rules.remove(i);
        }
        if ui.button("➕ Add another rule").clicked() {
            self.saved.rules.push(Rule::default());
        }
        ui.checkbox(&mut self.saved.comments, "Also change my own comments");
    }

    fn text_editor(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let replace = self.saved.mode == Mode::ReplaceAll;
        if replace {
            ui.colored_label(
                p.warn,
                "Replace all overwrites the whole text. Empty boxes are left alone.",
            );
        }
        self.templates(ui);
        card(ui, &p, |ui| {
            let saved = &mut self.saved;
            let (description, comment, labels) = if replace {
                (
                    &mut saved.new_description,
                    &mut saved.new_comment,
                    ["New description", "New comment"],
                )
            } else {
                (
                    &mut saved.add_description,
                    &mut saved.add_comment,
                    ["Add to descriptions", "Add to my comments"],
                )
            };
            text_box(ui, labels[0], description, 8);
            text_box(ui, labels[1], comment, 4);
            ui.label(
                RichText::new("Placeholders: {title}  {url}  {date}  {chapters}")
                    .small()
                    .color(p.dim),
            );
        });
        if replace {
            ui.checkbox(
                &mut self.saved.keep_chapters,
                "Keep each video's chapter timestamps",
            );
        }
        ui.checkbox(
            &mut self.saved.post_missing,
            "Post the comment on videos where I don't have one",
        );
        ui.label(
            RichText::new("YouTube's API can't pin comments, so pin new ones in YouTube.")
                .small()
                .color(p.dim),
        );
    }

    fn templates(&mut self, ui: &mut Ui) {
        let replace = self.saved.mode == Mode::ReplaceAll;
        ui.horizontal_wrapped(|ui| {
            ui.label("Templates:");
            let mut load = None;
            let mut delete = None;
            for (i, template) in self.saved.templates.iter().enumerate() {
                let button = ui
                    .button(&template.name)
                    .on_hover_text("Click to use. Right-click to delete.");
                if button.clicked() {
                    load = Some(template.clone());
                }
                button.context_menu(|ui| {
                    if ui.button("Delete template").clicked() {
                        delete = Some(i);
                    }
                });
            }
            if let Some(t) = load {
                self.template_name = t.name.clone();
                if replace {
                    self.saved.new_description = t.description;
                    self.saved.new_comment = t.comment;
                } else {
                    self.saved.add_description = t.description;
                    self.saved.add_comment = t.comment;
                }
            }
            if let Some(i) = delete {
                self.saved.templates.remove(i);
            }
            ui.add(line_box(&mut self.template_name, "Template name", 160.0));
            let name = self.template_name.trim().to_owned();
            if ui
                .add_enabled(!name.is_empty(), Button::new("Save"))
                .on_hover_text("Saving under an existing name updates it")
                .clicked()
            {
                let job = self.saved.job();
                let template = Template {
                    name,
                    description: job.description,
                    comment: job.comment,
                };
                match self
                    .saved
                    .templates
                    .iter_mut()
                    .find(|t| t.name == template.name)
                {
                    Some(old) => *old = template,
                    None => self.saved.templates.push(template),
                }
            }
        });
    }

    fn review_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let help = match self.source {
            Source::Preview(_) => "Check each change, then apply.",
            Source::Queue => "Changes still waiting from an earlier run.",
            Source::Undo => "Applying these puts the old text back.",
        };
        title(ui, &p, "Review", help);
        if self.changes.is_empty() {
            ui.label(if self.busy.is_some() {
                "Working…"
            } else {
                "No changes to show. Make a preview on the Edit page."
            });
            return;
        }
        let stale = self.stale();
        ui.horizontal(|ui| {
            let ready = self.ready().len();
            let can = ready > 0 && !stale && self.blocked().is_none();
            if primary(ui, &p, can, &format!("Apply {}", count(ready, "change"))) {
                self.confirm = true;
            }
            for (label, on) in [("Select all", true), ("Select none", false)] {
                if ui
                    .add_enabled(self.busy.is_none(), Button::new(label))
                    .clicked()
                {
                    // Ones with a note must be ticked by hand.
                    for c in &mut self.changes {
                        c.selected = on && c.note.is_none();
                    }
                }
            }
            let done = self.states.iter().filter(|s| **s == State::Done).count();
            ui.label(
                RichText::new(format!(
                    "{} · {done} done",
                    count(self.changes.len(), "change")
                ))
                .color(p.dim),
            );
        });
        if stale {
            ui.colored_label(
                p.warn,
                "You edited the text since this preview. Preview again.",
            );
        }
        ui.separator();
        let busy = self.busy.is_some();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (i, change) in self.changes.iter_mut().enumerate() {
                let protected = self.saved.protected.contains(&change.video_id);
                let problem = change.problem();
                let done = self.states[i] == State::Done;
                ui.push_id(i, |ui| {
                    card(ui, &p, |ui| {
                        ui.horizontal(|ui| {
                            let can = !busy && !done && !protected && problem.is_none();
                            ui.add_enabled(can, egui::Checkbox::without_text(&mut change.selected));
                            let color = if change.kind == Kind::DeleteComment {
                                p.bad
                            } else {
                                p.accent
                            };
                            pill(ui, change.kind.name(), color);
                            if done {
                                pill(ui, "done", p.good);
                            }
                            if protected {
                                pill(ui, "protected", p.warn);
                            }
                            ui.hyperlink_to(
                                &change.title,
                                format!("https://youtu.be/{}", change.video_id),
                            );
                        });
                        if let Some(why) = problem.or(change.note) {
                            ui.colored_label(p.warn, why);
                        }
                        if let State::Failed(why) = &self.states[i] {
                            ui.colored_label(p.bad, why);
                        }
                        let (old, new) = plan::changed_lines(&change.before, &change.after);
                        for (sign, lines, color) in [("-", old, p.bad), ("+", new, p.good)] {
                            let show = |ui: &mut Ui, lines: &[&str]| {
                                for line in lines {
                                    ui.label(
                                        RichText::new(format!("{sign} {line}"))
                                            .monospace()
                                            .color(color),
                                    );
                                }
                            };
                            let (first, rest) = lines.split_at(lines.len().min(DIFF_LINES));
                            show(ui, first);
                            if !rest.is_empty() {
                                ui.collapsing(format!("{sign} {} more lines", rest.len()), |ui| {
                                    show(ui, rest)
                                });
                            }
                        }
                    });
                });
            }
        });
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        if !self.confirm {
            return;
        }
        let p = self.palette;
        let ready = self.ready();
        let writes = ready.len();
        let deletes = ready
            .iter()
            .filter(|&&i| self.changes[i].kind == Kind::DeleteComment)
            .count();
        let mut choice = None;
        let modal = egui::Modal::new("confirm".into()).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(format!("Write {} to YouTube?", count(writes, "change")));
            ui.label(format!(
                "About {} quota units. The daily limit is usually 10,000; \
                 whatever doesn't fit stays queued under History.",
                writes * WRITE_COST
            ));
            if deletes > 0 {
                ui.colored_label(
                    p.bad,
                    format!("This deletes {}.", count(deletes, "comment")),
                );
            }
            if matches!(&self.source, Source::Preview(j) if j.mode == Mode::ReplaceAll) {
                ui.colored_label(
                    p.warn,
                    "Replace all overwrites each ticked text completely.",
                );
            }
            ui.label("You can undo from the History page.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if primary(ui, &p, true, "Apply") {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(false);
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

    fn links_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        title(
            ui,
            &p,
            "Link check",
            "Finds dead links in the descriptions of your ticked videos.",
        );
        ui.horizontal(|ui| {
            let can = self.busy.is_none() && !self.targets().is_empty();
            if primary(ui, &p, can, "Check links") {
                self.check_links(ui.ctx());
            }
            if self.videos.is_empty() {
                ui.label(RichText::new("Load your videos first.").color(p.dim));
            }
        });
        let mut fix = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (i, link) in self.links.iter().enumerate() {
                let (name, color) = match link.health {
                    Health::Broken => ("broken", p.bad),
                    Health::Unsure => ("check by hand", p.warn),
                    Health::Fine => ("ok", p.good),
                };
                ui.push_id(i, |ui| {
                    card(ui, &p, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            pill(ui, name, color);
                            ui.hyperlink(&link.url);
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&link.detail).small().color(p.dim));
                            if link.health != Health::Fine && ui.small_button("Replace…").clicked()
                            {
                                fix = Some(link.url.clone());
                            }
                        });
                        ui.collapsing(format!("In {}", count(link.videos.len(), "video")), |ui| {
                            for (id, video) in &link.videos {
                                ui.hyperlink_to(video, format!("https://youtu.be/{id}"));
                            }
                        });
                    });
                });
            }
        });
        if let Some(url) = fix {
            self.saved.mode = Mode::FindReplace;
            // Added to your own rules rather than replacing them.
            self.saved.rules.retain(|r| *r != Rule::default());
            if !self.saved.rules.iter().any(|r| r.find == url) {
                self.saved.rules.insert(
                    0,
                    Rule {
                        find: url,
                        replace: String::new(),
                    },
                );
            }
            self.page = Page::Edit;
        }
    }

    fn history_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        title(
            ui,
            &p,
            "History",
            "Resume waiting changes or undo earlier runs.",
        );
        let idle = self.busy.is_none();
        let mut resume = false;
        let mut discard = false;
        let mut restore = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if !self.queue.is_empty() {
                card(ui, &p, |ui| {
                    ui.strong(format!("{} waiting", count(self.queue.len(), "change")));
                    ui.horizontal(|ui| {
                        resume = ui
                            .add_enabled(idle, Button::new("Review and resume"))
                            .clicked();
                        discard = ui.add_enabled(idle, Button::new("Discard")).clicked();
                    });
                });
            }
            if self.backups.is_empty() {
                ui.label(RichText::new("No runs yet.").color(p.dim));
            }
            for backup in &self.backups {
                card(ui, &p, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong(store::date_time(backup.time));
                        ui.label(RichText::new(count(backup.count, "change")).color(p.dim));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add_enabled(idle, Button::new("Undo this run")).clicked() {
                                restore = Some(backup.path.clone());
                            }
                        });
                    });
                });
            }
        });
        if resume {
            self.resume_queue();
        }
        if discard {
            self.queue.clear();
            if let Err(e) = store::save_queue(&self.queue) {
                self.push_log(format!("⚠ {e}"));
            }
        }
        if let Some(path) = restore {
            self.restore(&path);
        }
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        title(ui, &p, "Settings", "Google sign-in and colors.");
        card(ui, &p, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Google secret");
                if self.has_secret {
                    pill(ui, "added", p.good);
                }
            });
            ui.label("The client_secret JSON you downloaded from Google Cloud.");
            let dropped = ui.ctx().input(|i| {
                i.raw
                    .dropped_files
                    .first()
                    .and_then(|f| f.path.as_ref())
                    .map(|p| p.to_string_lossy().into_owned())
            });
            ui.horizontal(|ui| {
                let idle = self.busy.is_none();
                if ui.add_enabled(idle, Button::new("Choose file…")).clicked() {
                    self.choose_secret(ui.ctx());
                }
                ui.label("or");
                ui.add(line_box(
                    &mut self.secret_path,
                    "/path/to/client_secret.json",
                    360.0,
                ));
                let typed = !self.secret_path.trim().is_empty();
                let add = ui
                    .add_enabled(idle && typed, Button::new("Add"))
                    .clicked()
                    .then(|| self.secret_path.clone());
                if let Some(path) = dropped.or(add) {
                    self.add_secret(&path);
                }
            });
            if self.has_secret
                && ui
                    .add_enabled(self.busy.is_none(), Button::new("Sign out"))
                    .clicked()
            {
                self.sign_out();
                self.push_log("Signed out.".into());
            }
        });
        card(ui, &p, |ui| {
            ui.strong("Colors");
            ui.horizontal_wrapped(|ui| {
                for tint in Tint::ALL {
                    ui.radio_value(&mut self.settings.tint, tint, tint.name());
                }
            });
            ui.horizontal(|ui| {
                let label = ui.label("Saturation");
                ui.add(egui::Slider::new(
                    &mut self.settings.saturation,
                    0..=Settings::MAX_SATURATION,
                ))
                .labelled_by(label.id);
            });
        });
    }
}
