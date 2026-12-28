//! App state and background work. The pages are drawn in `pages.rs`.

mod pages;
mod widgets;

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, FontFamily, FontId, TextStyle, Ui, vec2};

use crate::links::{self, Health, Link};
use crate::plan::{self, Change, Job, Kind, Video};
use crate::store::{self, Backup, Saved};
use crate::theme::{self, Palette, SystemTheme, Tint};
use crate::youtube::{self, Client, Failure};

const LOGO_PNG: &[u8] = include_bytes!("../../logo.png");
/// Quota units one write costs; a new Google project usually gets 10,000 a day.
const WRITE_COST: usize = 50;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Videos,
    Edit,
    Review,
    Links,
    History,
    Settings,
}

enum Event {
    Log(String),
    Videos(Vec<Video>),
    Preview(Vec<Change>),
    /// Index of a change; the ID is set for a newly posted comment.
    Written(usize, Result<Option<String>, String>),
    Links(Vec<Link>),
    /// Done so far, and the total.
    Progress(usize, usize),
    Secret(String),
    Done,
}

#[derive(Clone, PartialEq)]
enum State {
    Waiting,
    Done,
    Failed(String),
}

/// What the Review page is showing.
#[derive(Clone, PartialEq)]
enum Source {
    Preview(Job),
    Queue,
    Undo,
}

struct Run {
    backup: Backup,
    /// Indexes into `changes` being written.
    todo: Vec<usize>,
    written: Vec<Change>,
    handled: HashSet<usize>,
}

pub struct App {
    page: Page,
    saved: Saved,
    /// False when the settings file is damaged, so it isn't overwritten.
    can_save: bool,
    on_disk: Saved,

    videos: Vec<Video>,
    picked: HashSet<String>,
    search: String,
    from: String,
    to: String,

    changes: Vec<Change>,
    states: Vec<State>,
    source: Source,
    queue: Vec<Change>,
    backups: Vec<Backup>,
    run: Option<Run>,

    links: Vec<Link>,
    template_name: String,
    secret_path: String,
    has_secret: bool,

    busy: Option<&'static str>,
    progress: Option<(usize, usize)>,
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
    pub fn new(ctx: &egui::Context) -> Self {
        ctx.all_styles_mut(|s| {
            s.spacing.item_spacing = vec2(10.0, 8.0);
            s.spacing.button_padding = vec2(14.0, 7.0);
            s.spacing.interact_size.y = 30.0;
            s.spacing.icon_width = 18.0;
            for (style, size) in [
                (TextStyle::Small, 12.5),
                (TextStyle::Body, 15.0),
                (TextStyle::Button, 15.0),
                (TextStyle::Heading, 24.0),
                (TextStyle::Monospace, 13.5),
            ] {
                let family = if style == TextStyle::Monospace {
                    FontFamily::Monospace
                } else {
                    FontFamily::Proportional
                };
                s.text_styles.insert(style, FontId::new(size, family));
            }
        });
        let settings = theme::Settings::load();
        let mut system = SystemTheme::default();
        system.poll();
        let palette = Palette::new(settings, system.palette);
        palette.apply(ctx);
        let (tx, rx) = mpsc::channel();
        let mut log = VecDeque::new();
        let (saved, can_save) = match Saved::load() {
            Ok(s) => (s, true),
            Err(e) => {
                log.push_back(format!("⚠ {e}. Fix or delete it, then restart."));
                (Saved::default(), false)
            }
        };
        let queue = store::load_queue().unwrap_or_else(|e| {
            log.push_back(format!("⚠ {e}"));
            Vec::new()
        });
        let has_secret = youtube::has_secret();
        Self {
            page: if has_secret {
                Page::Videos
            } else {
                Page::Settings
            },
            on_disk: saved.clone(),
            saved,
            can_save,
            videos: Vec::new(),
            picked: HashSet::new(),
            search: String::new(),
            from: String::new(),
            to: String::new(),
            changes: Vec::new(),
            states: Vec::new(),
            source: Source::Undo,
            queue,
            backups: store::backups(),
            run: None,
            links: Vec::new(),
            template_name: String::new(),
            secret_path: String::new(),
            has_secret,
            busy: None,
            progress: None,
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

    /// Why network actions are unavailable, if they are.
    fn blocked(&self) -> Option<&'static str> {
        if !self.has_secret {
            Some("Add your Google secret in Settings first.")
        } else if !self.can_save {
            Some("Your settings file is damaged. See the log.")
        } else {
            self.busy
        }
    }

    fn thread(
        &mut self,
        ctx: &egui::Context,
        label: &'static str,
        work: impl FnOnce(&dyn Fn(Event), &AtomicBool) -> Result<(), String> + Send + 'static,
    ) {
        self.busy = Some(label);
        self.progress = None;
        self.cancel = Arc::default();
        let (tx, ctx, cancel) = (self.tx.clone(), ctx.clone(), self.cancel.clone());
        std::thread::spawn(move || {
            let send = |event| {
                let _ = tx.send(event);
                ctx.request_repaint();
            };
            if let Err(e) = work(&send, &cancel) {
                send(Event::Log(format!("⚠ {e}")));
            }
            send(Event::Done);
        });
    }

    /// Runs `work` on a thread with a signed-in client.
    fn signed_in(
        &mut self,
        ctx: &egui::Context,
        label: &'static str,
        work: impl FnOnce(Client, &dyn Fn(Event), &AtomicBool) -> Result<(), String> + Send + 'static,
    ) {
        self.thread(ctx, label, move |send, cancel| {
            let log = |line| send(Event::Log(line));
            let client = Client::sign_in(&log, cancel)?;
            work(client, send, cancel)
        });
    }

    fn load_videos(&mut self, ctx: &egui::Context) {
        self.signed_in(ctx, "Loading your videos…", |client, send, _| {
            let videos = client.videos()?;
            send(Event::Log(format!("Loaded {} videos.", videos.len())));
            send(Event::Videos(videos));
            Ok(())
        });
    }

    /// The ticked videos that aren't protected.
    fn targets(&self) -> Vec<String> {
        self.videos
            .iter()
            .filter(|v| self.picked.contains(&v.id) && !self.saved.protected.contains(&v.id))
            .map(|v| v.id.clone())
            .collect()
    }

    fn set_changes(&mut self, changes: Vec<Change>, source: Source) {
        self.states = vec![State::Waiting; changes.len()];
        self.changes = changes;
        self.source = source;
    }

    fn preview(&mut self, ctx: &egui::Context) {
        let job = self.saved.job();
        let ids = self.targets();
        self.set_changes(Vec::new(), Source::Preview(job.clone()));
        self.page = Page::Review;
        self.signed_in(
            ctx,
            "Building the preview…",
            move |client, send, cancel| {
                let log = |line: String| send(Event::Log(line));
                let channel = if job.comments() {
                    client.channel()?.0
                } else {
                    String::new()
                };
                // Read the text again, so the preview shows what is there now.
                let videos = client.details(&ids.iter().map(String::as_str).collect::<Vec<_>>())?;
                let mut changes = Vec::new();
                for (n, video) in videos.iter().enumerate() {
                    send(Event::Progress(n, videos.len()));
                    if cancel.load(Ordering::Relaxed) {
                        return Err("Preview stopped".into());
                    }
                    let after = job.result(Kind::Description, &video.description, video);
                    changes.extend(Change::new(
                        Kind::Description,
                        &video.id,
                        video,
                        &video.description,
                        after,
                    ));
                    if job.comments() {
                        match client.comment_changes(&channel, video, &job) {
                            Ok(found) => changes.extend(found),
                            Err(e) if youtube::failure(&e) == Failure::Stop => return Err(e),
                            Err(e) => log(format!("⚠ Comments on \"{}\": {e}", video.title)),
                        }
                    }
                }
                log(format!("Preview ready: {} change(s).", changes.len()));
                send(Event::Preview(changes));
                Ok(())
            },
        );
    }

    /// The changes that "Apply" would write.
    fn ready(&self) -> Vec<usize> {
        (0..self.changes.len())
            .filter(|&i| {
                let c = &self.changes[i];
                c.selected
                    && self.states[i] != State::Done
                    && c.problem().is_none()
                    && !self.saved.protected.contains(&c.video_id)
            })
            .collect()
    }

    /// True when the editor changed after the preview was made.
    fn stale(&self) -> bool {
        matches!(&self.source, Source::Preview(job) if *job != self.saved.job())
    }

    /// Saves the queue and the backup before anything is written.
    fn begin_run(&mut self) -> Result<Vec<(usize, Change)>, String> {
        let todo = self.ready();
        let work: Vec<(usize, Change)> =
            todo.iter().map(|&i| (i, self.changes[i].clone())).collect();
        // Queue first, so nothing is lost if the app closes halfway.
        let mut queue = self.queue.clone();
        for (_, change) in &work {
            queue.retain(|q| (&q.id, q.kind) != (&change.id, change.kind));
            queue.push(change.clone());
        }
        let backup = store::new_backup();
        store::write_json(&backup.path, &work.iter().map(|w| &w.1).collect::<Vec<_>>())?;
        store::save_queue(&queue)?;
        self.queue = queue;
        self.run = Some(Run {
            backup,
            todo,
            written: Vec::new(),
            handled: HashSet::new(),
        });
        Ok(work)
    }

    fn apply(&mut self, ctx: &egui::Context) {
        let work = match self.begin_run() {
            Ok(work) => work,
            Err(e) => return self.push_log(format!("⚠ Nothing changed: {e}")),
        };
        self.signed_in(ctx, "Writing to YouTube…", move |client, send, cancel| {
            let channel = client.channel()?.0;
            let total = work.len();
            for (n, (i, change)) in work.into_iter().enumerate() {
                send(Event::Progress(n, total));
                if cancel.load(Ordering::Relaxed) {
                    return Err("Stopped. The rest is queued under History.".into());
                }
                let result = client.write(&channel, &change);
                if let Err(e) = &result
                    && youtube::failure(e) == Failure::Stop
                {
                    let why = if e.contains("quotaExceeded") {
                        "Daily quota used up. It resets at midnight Pacific time."
                    } else {
                        e
                    };
                    return Err(format!("{why} The rest is queued under History."));
                }
                send(Event::Written(i, result));
            }
            send(Event::Log("Finished.".into()));
            Ok(())
        });
    }

    fn written(&mut self, i: usize, result: Result<Option<String>, String>) {
        let title = self.changes[i].title.clone();
        let change = &self.changes[i];
        // Done or refused, it leaves the queue. Ones worth retrying stay.
        if !matches!(&result, Err(e) if youtube::failure(e) != Failure::Refused) {
            self.queue
                .retain(|q| (&q.id, q.kind) != (&change.id, change.kind));
        }
        if let Some(run) = &mut self.run {
            run.handled.insert(i);
        }
        match result {
            Ok(new_id) => {
                let mut done = self.changes[i].clone();
                if let Some(id) = new_id {
                    done.id = id;
                }
                if done.kind == Kind::Description
                    && let Some(v) = self.videos.iter_mut().find(|v| v.id == done.video_id)
                {
                    v.description = done.after.clone();
                }
                if let Some(run) = &mut self.run {
                    run.written.push(done);
                }
                self.states[i] = State::Done;
                self.push_log(format!("✔ {title}"));
            }
            Err(e) => {
                self.push_log(format!("✖ {title}: {e}"));
                self.states[i] = State::Failed(e);
            }
        }
        if let Err(e) = store::save_queue(&self.queue) {
            self.push_log(format!("⚠ {e}"));
        }
        self.save_backup();
    }

    /// The backup lists what was written, which is what undo needs.
    fn save_backup(&mut self) {
        let Some(run) = &self.run else { return };
        let mut list = run.written.clone();
        // Until a change is handled, keep its old text in case the app closes.
        list.extend(
            run.todo
                .iter()
                .filter(|i| !run.handled.contains(i))
                .map(|&i| self.changes[i].clone())
                .filter(|c| c.kind != Kind::NewComment),
        );
        if let Err(e) = store::write_json(&run.backup.path, &list) {
            self.push_log(format!("⚠ {e}"));
        }
    }

    fn finish_run(&mut self) {
        let Some(mut run) = self.run.take() else {
            return;
        };
        let path = run.backup.path.clone();
        run.todo.clear();
        let result = if run.written.is_empty() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())
        } else {
            store::write_json(&path, &run.written)
        };
        if let Err(e) = result {
            self.push_log(format!("⚠ {e}"));
        }
        self.backups = store::backups();
    }

    fn resume_queue(&mut self) {
        let mut changes = self.queue.clone();
        changes.iter_mut().for_each(|c| c.selected = true);
        self.set_changes(changes, Source::Queue);
        self.page = Page::Review;
    }

    fn restore(&mut self, path: &std::path::Path) {
        match store::load_backup(path) {
            Ok(changes) => {
                let undo = changes.iter().map(Change::reversed).collect();
                self.set_changes(undo, Source::Undo);
                self.page = Page::Review;
            }
            Err(e) => self.push_log(format!("⚠ {e}")),
        }
    }

    fn check_links(&mut self, ctx: &egui::Context) {
        let mut found: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        let targets = self.targets();
        for video in self.videos.iter().filter(|v| targets.contains(&v.id)) {
            for url in plan::links(&video.description) {
                let videos = found.entry(url).or_default();
                if !videos.iter().any(|v| v.0 == video.id) {
                    videos.push((video.id.clone(), video.title.clone()));
                }
            }
        }
        let list: Vec<Link> = found
            .into_iter()
            .map(|(url, videos)| Link {
                url,
                videos,
                health: Health::Unsure,
                detail: String::new(),
            })
            .collect();
        self.links.clear();
        self.thread(ctx, "Checking links…", move |send, cancel| {
            let total = list.len();
            let checked = links::check_all(list, cancel);
            let broken = checked
                .iter()
                .filter(|l| l.health == Health::Broken)
                .count();
            send(Event::Log(format!(
                "Checked {} of {total} links, {broken} broken.",
                checked.len()
            )));
            send(Event::Links(checked));
            Ok(())
        });
    }

    /// Opens the system's file picker without freezing the window.
    fn choose_secret(&self, ctx: &egui::Context) {
        let dialog = rfd::FileDialog::new()
            .set_title("Choose your Google secret")
            .add_filter("JSON", &["json"]);
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        let pick = move || {
            if let Some(path) = dialog.pick_file() {
                let _ = tx.send(Event::Secret(path.to_string_lossy().into_owned()));
                ctx.request_repaint();
            }
        };
        // macOS only allows dialogs on the main thread.
        if cfg!(target_os = "macos") {
            pick();
        } else {
            std::thread::spawn(pick);
        }
    }

    fn add_secret(&mut self, path: &str) {
        if self.busy.is_some() {
            return self.push_log("⚠ Wait for the current task, then add the secret.".into());
        }
        match youtube::import_secret(path.trim()) {
            Ok(()) => {
                self.has_secret = true;
                self.secret_path.clear();
                self.sign_out();
                self.push_log("Secret added.".into());
                self.page = Page::Videos;
            }
            Err(e) => self.push_log(format!("⚠ {e}")),
        }
    }

    fn sign_out(&mut self) {
        youtube::sign_out();
        self.videos.clear();
        self.picked.clear();
        self.links.clear();
        self.set_changes(Vec::new(), Source::Undo);
    }

    fn pump(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Log(line) => self.push_log(line),
                // Nothing starts ticked, and reloading keeps what was.
                Event::Videos(videos) => self.videos = videos,
                Event::Progress(n, total) => self.progress = Some((n, total)),
                Event::Secret(path) => self.add_secret(&path),
                Event::Preview(changes) => {
                    let source = self.source.clone();
                    self.set_changes(changes, source);
                }
                Event::Written(i, result) => self.written(i, result),
                Event::Links(links) => self.links = links,
                Event::Done => {
                    self.busy = None;
                    self.finish_run();
                }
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
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.pump();
        self.update_colors(ui.ctx());
        self.draw(ui);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_that_is_cut_off_can_be_resumed_and_undone() {
        let mut app = App::new(&egui::Context::default());
        let change = |id: &str, kind| {
            let video = Video {
                id: id.into(),
                ..Video::default()
            };
            let before = if kind == Kind::NewComment { "" } else { "old" };
            Change::new(kind, id, &video, before, "new".into()).unwrap()
        };
        let all = vec![
            change("a", Kind::Description),
            change("b", Kind::NewComment),
            change("c", Kind::Description),
            change("d", Kind::Description),
            change("e", Kind::Description),
        ];
        app.set_changes(all, Source::Undo);
        app.saved.protected.push("e".into());
        assert_eq!(app.begin_run().unwrap().len(), 4, "protected is left out");
        assert_eq!(store::load_queue().unwrap().len(), 4);

        app.written(0, Ok(None));
        app.written(1, Ok(Some("comment1".into())));
        app.written(2, Err("HTTP 500 backendError: ".into()));
        // The run stops here, before "d".
        app.finish_run();
        let waiting: Vec<_> = store::load_queue()
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(waiting, ["c", "d"], "a hiccup and the unattempted one");

        assert_eq!(app.backups[0].count, 2, "only what was written");
        let path = app.backups[0].path.clone();
        app.restore(&path);
        assert_eq!(app.changes[0].after, "old");
        assert_eq!(app.changes[1].kind, Kind::DeleteComment);
        assert_eq!(app.changes[1].id, "comment1");

        app.resume_queue();
        assert_eq!(app.ready().len(), 2);
        let _ = std::fs::remove_dir_all(store::config_dir());
    }
}
