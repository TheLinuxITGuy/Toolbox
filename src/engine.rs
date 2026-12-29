//! Everything that is not drawing: distro detection, the app catalog
//! (`apps_config.csv`), the task model, the background runner, the privileged
//! helper that runs under `pkexec`, and cursor-theme handling.
//!
//! Nothing in here blocks the UI thread: scans and runs happen on worker
//! threads and report back through an `mpsc` channel plus a repaint waker.

use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, PipeReader, Write};
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::{env, fs, slice, thread};

use crate::cleanup::{self, Cleanup};
use crate::nixos;

pub const APP_ID: &str = "linux-toolbox";
pub const HELPER_FLAG: &str = "--privileged-helper";
const DONE_MARKER: &str = "\u{1e}TOOLBOX-STEP-DONE ";
const FLATHUB_URL: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";
const DEFAULT_CSV: &str = include_str!("../apps_config.csv");

/// Where a built-in cursor theme comes from when it isn't installed yet.
#[derive(Clone, Copy, Debug)]
pub enum CursorSource {
    /// A `.tar.xz` release archive downloaded on demand.
    Download(&'static str),
    /// A `.tar.xz` shipped beside the binary in `share/linux-toolbox/cursors/`.
    Bundled(&'static str),
}

impl CursorSource {
    pub fn note(self) -> &'static str {
        match self {
            Self::Download(_) => "downloads automatically from GitHub",
            Self::Bundled(_) => "included with Toolbox",
        }
    }
}

/// A cursor theme offered out of the box; `name` is its directory name.
pub struct BuiltinCursor {
    pub name: &'static str,
    pub label: &'static str,
    pub source: CursorSource,
}

pub const BUILTIN_CURSORS: [BuiltinCursor; 3] = [
    BuiltinCursor {
        name: "Bibata-Modern-Classic",
        label: "Bibata Modern Classic",
        source: CursorSource::Download(
            "https://github.com/ful1e5/Bibata_Cursor/releases/download/v2.0.7/Bibata-Modern-Classic.tar.xz",
        ),
    },
    BuiltinCursor {
        name: "Bibata-Modern-Ice",
        label: "Bibata Modern Ice",
        source: CursorSource::Download(
            "https://github.com/ful1e5/Bibata_Cursor/releases/download/v2.0.7/Bibata-Modern-Ice.tar.xz",
        ),
    },
    // KDE's Breeze cursors (GPL-2.0-or-later), see assets/cursors/README.md.
    BuiltinCursor {
        name: "Breeze",
        label: "Breeze (KDE Plasma)",
        source: CursorSource::Bundled("Breeze.tar.xz"),
    },
];

// ---------------------------------------------------------------------------
// Distro detection and package-manager command lines
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Arch,
    Debian,
    Fedora,
    NixOS,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PkgOp {
    Install,
    Remove,
}

const APT_OPTS: [&str; 6] = [
    "-o",
    "DPkg::Lock::Timeout=120",
    "-o",
    "Dpkg::Options::=--force-confdef",
    "-o",
    "Dpkg::Options::=--force-confold",
];

impl Family {
    /// Reads `ID` then `ID_LIKE` from os-release; falls back to probing for a
    /// package manager binary.
    pub fn detect() -> Option<Self> {
        let text = fs::read_to_string("/etc/os-release")
            .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        let field = |key: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .map_or("", |v| v.trim().trim_matches(['"', '\'']))
        };
        field("ID")
            .split_whitespace()
            .chain(field("ID_LIKE").split_whitespace())
            .find_map(Self::from_os_id)
            .or_else(|| {
                [
                    ("pacman", Self::Arch),
                    ("apt-get", Self::Debian),
                    ("dnf", Self::Fedora),
                ]
                .into_iter()
                .find(|(cmd, _)| has_cmd(cmd))
                .map(|(_, fam)| fam)
            })
    }

    fn from_os_id(id: &str) -> Option<Self> {
        Some(match id {
            "arch" | "archarm" | "manjaro" | "endeavouros" | "cachyos" | "garuda" | "artix" => {
                Self::Arch
            }
            "debian" | "ubuntu" | "linuxmint" | "pop" | "elementary" | "zorin" | "raspbian" => {
                Self::Debian
            }
            "fedora" | "rhel" | "centos" | "nobara" | "ultramarine" => Self::Fedora,
            "nixos" => Self::NixOS,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Arch => "Arch Linux family",
            Self::Debian => "Debian / Ubuntu family",
            Self::Fedora => "Fedora family",
            Self::NixOS => "NixOS",
        }
    }

    /// Prefix used for per-distro package overrides in the CSV (`arch:foo`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Arch => "arch",
            Self::Debian => "debian",
            Self::Fedora => "fedora",
            Self::NixOS => "nixos",
        }
    }

    pub fn manager(self) -> &'static str {
        match self {
            Self::Arch => "pacman",
            Self::Debian => "apt",
            Self::Fedora => "dnf",
            Self::NixOS => "nixpkgs",
        }
    }

    fn package_argv<'a>(self, op: PkgOp, pkgs: &[&'a str]) -> Vec<&'a str> {
        let mut argv: Vec<&str> = match (self, op) {
            (Self::Arch, PkgOp::Install) => vec!["pacman", "-S", "--needed", "--noconfirm"],
            (Self::Arch, PkgOp::Remove) => vec!["pacman", "-Rns", "--noconfirm"],
            (Self::Debian, PkgOp::Install) => {
                [&["apt-get", "install", "-y"][..], &APT_OPTS].concat()
            }
            (Self::Debian, PkgOp::Remove) => [&["apt-get", "remove", "-y"][..], &APT_OPTS].concat(),
            (Self::Fedora, PkgOp::Install) => vec!["dnf", "install", "-y"],
            (Self::Fedora, PkgOp::Remove) => vec!["dnf", "remove", "-y"],
            (Self::NixOS, _) => unreachable!("NixOS packages go through nixos.rs"),
        };
        argv.extend_from_slice(pkgs);
        argv
    }

    fn upgrade_argvs(self) -> Vec<Vec<&'static str>> {
        match self {
            Self::Arch => vec![vec!["pacman", "-Syu", "--noconfirm"]],
            Self::Debian => vec![
                [&["apt-get", "update"][..], &APT_OPTS[..2]].concat(),
                [&["apt-get", "full-upgrade", "-y"][..], &APT_OPTS].concat(),
            ],
            Self::Fedora => vec![vec!["dnf", "upgrade", "-y", "--refresh"]],
            Self::NixOS => unreachable!("NixOS updates go through nixos.rs"),
        }
    }
}

/// Package names, Flatpak IDs and theme names may only use a conservative
/// character set and may never look like an option.
pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-:@".contains(&b))
}

pub fn has_cmd(name: &str) -> bool {
    env::var_os("PATH").is_some_and(|p| env::split_paths(&p).any(|d| d.join(name).is_file()))
}

pub fn home() -> PathBuf {
    env::var_os("HOME").map_or_else(|| PathBuf::from("/root"), PathBuf::from)
}

pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .filter(|v| !v.is_empty())
        .map_or_else(|| home().join(fallback), PathBuf::from)
}

// ---------------------------------------------------------------------------
// Catalog (apps_config.csv)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct AppEntry {
    pub category: String,
    pub label: String,
    /// Native packages resolved for the detected distro (empty = none here).
    pub native: Vec<String>,
    pub flatpak: Option<String>,
    pub exec: String,
    pub notes: String,
    search: String,
}

impl AppEntry {
    /// `needle` must already be lowercase.
    pub fn matches(&self, needle: &str) -> bool {
        needle.is_empty() || self.search.contains(needle)
    }
}

pub struct Catalog {
    pub apps: Vec<AppEntry>,
    pub source: String,
    pub warnings: Vec<String>,
}

pub fn user_config_path() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", ".config")
        .join(APP_ID)
        .join("apps_config.csv")
}

/// Loads `$LINUX_TOOLBOX_CONFIG`, else `~/.config/linux-toolbox/apps_config.csv`
/// (seeded from the built-in starter list on first run).
pub fn load_catalog(fam: Option<Family>) -> Catalog {
    let mut warnings = Vec::new();
    let path = env::var_os("LINUX_TOOLBOX_CONFIG").map_or_else(user_config_path, PathBuf::from);
    if !path.exists() {
        let seeded = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&path, DEFAULT_CSV));
        if let Err(e) = seeded {
            warnings.push(format!("Could not create {}: {e}", path.display()));
        }
    }
    let (text, source): (Cow<str>, String) = match fs::read_to_string(&path) {
        Ok(t) => (t.into(), path.display().to_string()),
        Err(e) => {
            warnings.push(format!(
                "Could not read {}: {e}; using built-in list",
                path.display()
            ));
            (DEFAULT_CSV.into(), "built-in defaults".into())
        }
    };
    let apps = parse_catalog(&text, fam, &mut warnings);
    Catalog {
        apps,
        source,
        warnings,
    }
}

fn parse_catalog(text: &str, fam: Option<Family>, warnings: &mut Vec<String>) -> Vec<AppEntry> {
    let mut rdr = csv::ReaderBuilder::new()
        .comment(Some(b'#'))
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes());
    let headers = match rdr.headers() {
        Ok(h) => h.clone(),
        Err(e) => {
            warnings.push(format!("apps_config.csv: bad header row: {e}"));
            return Vec::new();
        }
    };
    let col = |name: &str| headers.iter().position(|h| h.eq_ignore_ascii_case(name));
    let [c_cat, c_label, c_pkg, c_fp, c_exec, c_notes] = [
        "Category",
        "Label",
        "Package Name",
        "Flatpak ID",
        "Exec Name",
        "Notes",
    ]
    .map(col);
    if c_label.is_none() {
        warnings.push("apps_config.csv: missing the required `Label` column".into());
        return Vec::new();
    }

    let mut apps = Vec::new();
    let mut rec = csv::StringRecord::new();
    loop {
        match rdr.read_record(&mut rec) {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => {
                warnings.push(format!("apps_config.csv: {e}"));
                break;
            }
        }
        let line = rec.position().map_or(0, csv::Position::line);
        let get = |c: Option<usize>| c.and_then(|i| rec.get(i)).unwrap_or("");
        let label = get(c_label);
        if label.is_empty() {
            continue;
        }
        let packages = get(c_pkg);
        let flatpak = get(c_fp);
        let bad = packages
            .split_whitespace()
            .map(strip_distro_prefix)
            .chain((!flatpak.is_empty()).then_some(flatpak))
            .find(|n| *n != "-" && !valid_name(n));
        if let Some(bad) = bad {
            warnings.push(format!(
                "apps_config.csv line {line}: invalid name {bad:?}; row skipped"
            ));
            continue;
        }
        if packages.is_empty() && flatpak.is_empty() {
            warnings.push(format!(
                "apps_config.csv line {line}: {label} has no package or Flatpak ID"
            ));
            continue;
        }
        let native = fam
            .map(|f| resolve_packages(packages, f))
            .unwrap_or_default();
        if native.is_empty() && flatpak.is_empty() {
            continue; // native-only app that isn't available on this distro
        }
        let (category, notes) = (get(c_cat), get(c_notes));
        let category = if category.is_empty() {
            "Other"
        } else {
            category
        };
        apps.push(AppEntry {
            search: format!("{label} {category} {notes}").to_lowercase(),
            category: category.to_owned(),
            label: label.to_owned(),
            native,
            flatpak: (!flatpak.is_empty()).then(|| flatpak.to_owned()),
            exec: fam
                .map(|f| resolve_packages(get(c_exec), f).join(" "))
                .unwrap_or_default(),
            notes: notes.to_owned(),
        });
    }
    apps.sort_by_cached_key(|a| (a.category.to_lowercase(), a.label.to_lowercase()));
    apps
}

fn strip_distro_prefix(token: &str) -> &str {
    token
        .split_once(':')
        .filter(|(p, _)| matches!(*p, "arch" | "debian" | "fedora" | "nixos"))
        .map_or(token, |(_, n)| n)
}

/// Tokens prefixed for this distro (`fedora:foo`) win over unprefixed ones;
/// `fedora:-` means "no native package on Fedora".
fn resolve_packages(spec: &str, fam: Family) -> Vec<String> {
    let mine: Vec<&str> = spec
        .split_whitespace()
        .filter_map(|t| t.strip_prefix(fam.key())?.strip_prefix(':'))
        .collect();
    let chosen: Vec<&str> = if mine.is_empty() {
        spec.split_whitespace()
            .filter(|t| strip_distro_prefix(t) == *t)
            .collect()
    } else {
        mine
    };
    chosen
        .into_iter()
        .filter(|p| *p != "-")
        .map(str::to_owned)
        .collect()
}

// ---------------------------------------------------------------------------
// Tasks and events
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Install,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlatpakScope {
    System,
    User,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Task {
    Native {
        action: Action,
        label: String,
        packages: Vec<String>,
    },
    Flatpak {
        action: Action,
        label: String,
        id: String,
    },
    Cursor {
        theme: String,
    },
    UpgradeSystem,
    UpdateFlatpaks,
    Clean(Cleanup),
}

impl Task {
    pub fn title(&self) -> String {
        let verb = |a: &Action| {
            if *a == Action::Install {
                "Install"
            } else {
                "Remove"
            }
        };
        match self {
            Self::Native { action, label, .. } => {
                format!("{} {label} (system package)", verb(action))
            }
            Self::Flatpak { action, label, .. } => format!("{} {label} (Flatpak)", verb(action)),
            Self::Cursor { theme } => format!("Set cursor theme: {theme}"),
            Self::UpgradeSystem => "Update all system packages".into(),
            Self::UpdateFlatpaks => "Update all Flatpaks".into(),
            Self::Clean(what) => format!("Clean up: {}", what.label()),
        }
    }

    pub fn needs_root(&self, scope: FlatpakScope) -> bool {
        match self {
            Self::Native { .. } | Self::UpgradeSystem => true,
            Self::Flatpak { .. } | Self::UpdateFlatpaks | Self::Clean(Cleanup::FlatpakRuntimes) => {
                scope == FlatpakScope::System
            }
            Self::Clean(_) => true,
            Self::Cursor { .. } => false,
        }
    }

    /// Queue order: system updates run first, then Flatpak updates, then
    /// everything else in the order the user chose (sorts are stable), and
    /// cleanup last, so it also gets what the run itself leaves behind.
    pub fn run_priority(&self) -> u8 {
        match self {
            Self::UpgradeSystem => 0,
            Self::UpdateFlatpaks => 1,
            Self::Clean(_) => 3,
            _ => 2,
        }
    }

    pub fn is_flatpak(&self) -> bool {
        matches!(self, Self::Flatpak { .. } | Self::UpdateFlatpaks)
    }

    /// Two tasks that act on the same thing; queueing one replaces the other.
    pub fn conflicts(&self, other: &Task) -> bool {
        match (self, other) {
            (Self::Native { packages: a, .. }, Self::Native { packages: b, .. }) => a == b,
            (Self::Flatpak { id: a, .. }, Self::Flatpak { id: b, .. }) => a == b,
            (Self::Cursor { .. }, Self::Cursor { .. }) => true,
            _ => self == other,
        }
    }

    /// Queued action for these native packages, without allocating a `Task`.
    pub fn native_action(&self, pkgs: &[String]) -> Option<Action> {
        match self {
            Self::Native {
                action, packages, ..
            } if packages == pkgs => Some(*action),
            _ => None,
        }
    }

    pub fn flatpak_action(&self, flatpak_id: &str) -> Option<Action> {
        match self {
            Self::Flatpak { action, id, .. } if id == flatpak_id => Some(*action),
            _ => None,
        }
    }

    /// Adjacent tasks with the same key are merged into one transaction.
    fn batch_key(&self) -> Option<(bool, Action)> {
        match self {
            Self::Native { action, .. } => Some((false, *action)),
            Self::Flatpak { action, .. } => Some((true, *action)),
            _ => None,
        }
    }

    fn names(&self) -> &[String] {
        match self {
            Self::Native { packages, .. } => packages,
            Self::Flatpak { id, .. } => slice::from_ref(id),
            _ => &[],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepState {
    Pending,
    Running,
    Done,
    Failed(String),
    Skipped,
}

pub enum Event {
    Log(String),
    Step(usize, StepState),
    Finished { cancelled: bool },
    Scanned(Box<SystemScan>),
    Cleanup(u64, Vec<cleanup::Item>),
}

pub type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
struct Out {
    tx: Sender<Event>,
    wake: Waker,
}

impl Out {
    fn send(&self, ev: Event) {
        if self.tx.send(ev).is_ok() {
            (self.wake)();
        }
    }
    fn log(&self, line: impl Into<String>) {
        self.send(Event::Log(line.into()));
    }
}

// ---------------------------------------------------------------------------
// System scan (installed packages, Flatpaks, cursor themes)
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct SystemScan {
    pub native: HashSet<String>,
    /// NixOS only: commands the system provides, however they got there.
    pub nix_commands: HashSet<String>,
    pub flatpaks: HashSet<String>,
    pub flatpak_available: bool,
    pub cursors: Vec<CursorTheme>,
    pub current_cursor: Option<String>,
    /// Theme this login session started with (what COSMIC is showing).
    pub session_cursor: Option<String>,
}

pub fn spawn_scan(fam: Option<Family>, tx: Sender<Event>, wake: Waker) {
    thread::spawn(move || {
        let scan = thread::scope(|s| {
            let native = s.spawn(|| scan_native(fam));
            let flatpaks =
                s.spawn(|| capture(&["flatpak", "list", "--app", "--columns=application"]));
            let cursors = discover_cursors();
            let current_cursor = current_cursor_theme();
            let flatpaks = flatpaks.join().ok().flatten();
            SystemScan {
                native: native.join().unwrap_or_default(),
                nix_commands: if fam == Some(Family::NixOS) {
                    nixos::commands()
                } else {
                    HashSet::new()
                },
                flatpak_available: flatpaks.is_some() || has_cmd("flatpak"),
                flatpaks: flatpaks
                    .map(|s| s.lines().map(str::to_owned).collect())
                    .unwrap_or_default(),
                cursors,
                current_cursor,
                session_cursor: env::var("XCURSOR_THEME").ok().filter(|v| !v.is_empty()),
            }
        });
        Out { tx, wake }.send(Event::Scanned(Box::new(scan)));
    });
}

fn scan_native(fam: Option<Family>) -> HashSet<String> {
    let lines = |out: Option<String>| -> HashSet<String> {
        out.map(|s| s.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    };
    match fam {
        Some(Family::Arch) => lines(capture(&["pacman", "-Qq"])),
        Some(Family::Fedora) => lines(capture(&["rpm", "-qa", "--qf", "%{NAME}\n"])),
        Some(Family::Debian) => capture(&[
            "dpkg-query",
            "-W",
            "--showformat=${db:Status-Status} ${Package}\n",
        ])
        .map(|s| {
            s.lines()
                .filter_map(|l| l.strip_prefix("installed "))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default(),
        Some(Family::NixOS) => nixos::managed(),
        None => HashSet::new(),
    }
}

/// Runs a command and returns stdout on success.
pub fn capture(argv: &[&str]) -> Option<String> {
    let out = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn run_quiet(argv: &[&str]) -> bool {
    Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Runs `gsettings` and returns its output on success. NixOS has neither a
/// guaranteed `gsettings` command nor a common place for schemas, so the Nix
/// package builds in the paths of both.
fn gsettings(args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(option_env!("TOOLBOX_GSETTINGS").unwrap_or("gsettings"));
    if let Some(schemas) = option_env!("TOOLBOX_SCHEMA_DIR") {
        let dirs = env::var("GSETTINGS_SCHEMA_DIR")
            .ok()
            .filter(|v| !v.is_empty())
            .map_or_else(|| schemas.to_owned(), |v| format!("{v}:{schemas}"));
        cmd.env("GSETTINGS_SCHEMA_DIR", dirs);
    }
    let out = cmd
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Starts a program detached from the UI (its exit status is reaped on a thread).
pub fn launch(argv: &[&str]) -> io::Result<()> {
    let mut child = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}

// ---------------------------------------------------------------------------
// Runner
// ---------------------------------------------------------------------------

pub struct RunOptions {
    pub family: Option<Family>,
    pub scope: FlatpakScope,
}

pub fn spawn_run(
    tasks: Vec<Task>,
    opts: RunOptions,
    cancel: Arc<AtomicBool>,
    tx: Sender<Event>,
    wake: Waker,
) {
    thread::spawn(move || {
        let out = Out { tx, wake };
        let mut runner = Runner {
            opts,
            out: out.clone(),
            helper: None,
            flatpak_ready: false,
        };
        let cancelled = runner.run(&tasks, &cancel);
        if let Some(helper) = runner.helper.take() {
            helper.close();
        }
        if runner.opts.family == Some(Family::NixOS) && nixos::revive_password_prompt() {
            out.log("Restarted COSMIC's password prompt, which the rebuild had disconnected.");
        }
        out.send(Event::Finished { cancelled });
    });
}

struct Runner {
    opts: RunOptions,
    out: Out,
    helper: Option<Helper>,
    flatpak_ready: bool,
}

impl Runner {
    fn run(&mut self, tasks: &[Task], cancel: &AtomicBool) -> bool {
        let scope = self.opts.scope;
        let flatpak_missing = tasks.iter().any(Task::is_flatpak) && !has_cmd("flatpak");
        if flatpak_missing || tasks.iter().any(|t| t.needs_root(scope)) {
            self.out
                .log("Requesting administrator access (one prompt covers the whole queue)…");
            if self.opts.family == Some(Family::NixOS) {
                if let Some(hint) = nixos::pkexec_hint() {
                    self.out.log(hint);
                }
                // For a rebuild that was done outside Toolbox.
                nixos::revive_password_prompt();
            }
            match Helper::spawn() {
                Ok(h) => self.helper = Some(h),
                Err(e) => self
                    .out
                    .log(format!("Could not start pkexec: {e}. Is polkit installed?")),
            }
        }

        let mut i = 0;
        while i < tasks.len() {
            if cancel.load(Ordering::Relaxed) {
                self.out.log("Stopped by user; remaining steps skipped.");
                (i..tasks.len()).for_each(|j| self.out.send(Event::Step(j, StepState::Skipped)));
                return true;
            }
            let key = tasks[i].batch_key();
            let mut end = i + 1;
            while key.is_some() && end < tasks.len() && tasks[end].batch_key() == key {
                end += 1;
            }
            for (j, task) in tasks.iter().enumerate().take(end).skip(i) {
                self.out.send(Event::Step(j, StepState::Running));
                self.out.log(format!("▶ {}", task.title()));
            }
            match self.exec(&tasks[i..end]) {
                Ok(()) => (i..end).for_each(|j| self.out.send(Event::Step(j, StepState::Done))),
                Err(e) if end - i > 1 && self.helper_alive_for(&tasks[i]) => {
                    self.out
                        .log(format!("Batch failed ({e}); retrying items one by one…"));
                    for (j, task) in tasks.iter().enumerate().take(end).skip(i) {
                        let state = if cancel.load(Ordering::Relaxed) {
                            StepState::Skipped
                        } else {
                            self.exec(slice::from_ref(task))
                                .map_or_else(StepState::Failed, |()| StepState::Done)
                        };
                        self.out.send(Event::Step(j, state));
                    }
                }
                Err(e) => {
                    self.out.log(format!("✖ {e}"));
                    (i..end)
                        .for_each(|j| self.out.send(Event::Step(j, StepState::Failed(e.clone()))));
                }
            }
            i = end;
        }
        false
    }

    /// Retrying a batch one-by-one is pointless once root access is gone.
    fn helper_alive_for(&self, task: &Task) -> bool {
        !task.needs_root(self.opts.scope) || self.helper.is_some()
    }

    fn exec(&mut self, group: &[Task]) -> Result<(), String> {
        let names: Vec<&str> = group
            .iter()
            .flat_map(Task::names)
            .map(String::as_str)
            .collect();
        match &group[0] {
            Task::Native { action, .. } => self.root(
                if *action == Action::Install {
                    "install"
                } else {
                    "remove"
                },
                &names,
            ),
            Task::Flatpak { action, .. } => {
                self.ensure_flatpak()?;
                match (self.opts.scope, action) {
                    (FlatpakScope::System, Action::Install) => self.root("flatpak-install", &names),
                    (FlatpakScope::System, Action::Remove) => self.root("flatpak-remove", &names),
                    (FlatpakScope::User, Action::Install) => {
                        let base = [
                            "flatpak",
                            "install",
                            "--user",
                            "-y",
                            "--noninteractive",
                            "--or-update",
                            "flathub",
                        ];
                        run_streamed(&[&base[..], &names].concat(), &self.out)
                    }
                    (FlatpakScope::User, Action::Remove) => {
                        let base = ["flatpak", "uninstall", "--user", "-y", "--noninteractive"];
                        run_streamed(&[&base[..], &names].concat(), &self.out)
                    }
                }
            }
            Task::UpgradeSystem => self.root("upgrade", &[]),
            Task::UpdateFlatpaks => {
                self.ensure_flatpak()?;
                match self.opts.scope {
                    FlatpakScope::System => self.root("flatpak-update", &[]),
                    FlatpakScope::User => run_streamed(
                        &["flatpak", "update", "--user", "-y", "--noninteractive"],
                        &self.out,
                    ),
                }
            }
            Task::Clean(Cleanup::FlatpakRuntimes) if self.opts.scope == FlatpakScope::User => {
                run_streamed(&cleanup::flatpak_argv(FlatpakScope::User), &self.out)
            }
            Task::Clean(what) => self.root(what.verb(), &[]),
            Task::Cursor { theme } => apply_cursor(theme, &self.out),
        }
    }

    fn ensure_flatpak(&mut self) -> Result<(), String> {
        if self.flatpak_ready {
            return Ok(());
        }
        if self.opts.scope == FlatpakScope::System || !has_cmd("flatpak") {
            self.root("flatpak-setup", &[])?;
        }
        if self.opts.scope == FlatpakScope::User {
            run_streamed(
                &[
                    "flatpak",
                    "remote-add",
                    "--user",
                    "--if-not-exists",
                    "flathub",
                    FLATHUB_URL,
                ],
                &self.out,
            )?;
        }
        self.flatpak_ready = true;
        Ok(())
    }

    /// Sends one request to the pkexec helper and waits for it to finish.
    fn root(&mut self, verb: &str, args: &[&str]) -> Result<(), String> {
        if self.opts.family.is_none() && matches!(verb, "install" | "remove" | "upgrade") {
            return Err("unsupported distribution: no pacman, apt, dnf or NixOS found".into());
        }
        let helper = self
            .helper
            .as_mut()
            .ok_or("administrator access is not available (authentication was cancelled or pkexec is missing)")?;
        let mut line = String::with_capacity(64);
        line.push_str(verb);
        for a in args {
            line.push(' ');
            line.push_str(a);
        }
        let result = helper.request(&line, &self.out);
        if helper.dead {
            self.helper = None;
        }
        result
    }
}

/// Runs an unprivileged command, streaming stdout+stderr into the log.
fn run_streamed(argv: &[&str], out: &Out) -> Result<(), String> {
    out.log(format!("$ {}", argv.join(" ")));
    let (reader, writer) = io::pipe().map_err(|e| e.to_string())?;
    let mut child = {
        let mut cmd = Command::new(argv[0]);
        cmd.args(&argv[1..])
            .stdin(Stdio::null())
            .stdout(writer.try_clone().map_err(|e| e.to_string())?)
            .stderr(writer);
        cmd.spawn()
            .map_err(|e| format!("cannot run {}: {e}", argv[0]))?
    }; // `cmd` (and its copy of the pipe writer) is dropped here so we see EOF.
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::with_capacity(256);
    while matches!(reader.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
        let line = clean_line(&buf);
        if !line.is_empty() {
            out.log(line);
        }
        buf.clear();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{} failed ({status})", argv[0]))
    }
}

/// Strips ANSI escapes and keeps only the last carriage-return segment
/// (so progress bars collapse to their final state).
fn clean_line(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let text = text.trim_end_matches(['\n', '\r']);
    let text = text.rsplit('\r').next().unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
        } else if !c.is_control() || c == '\t' || c == '\u{1e}' {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Privileged helper: one `pkexec` per run, fed line-based requests on stdin
// ---------------------------------------------------------------------------

struct Helper {
    child: Child,
    stdin: Option<ChildStdin>,
    reader: BufReader<PipeReader>,
    dead: bool,
}

impl Helper {
    fn spawn() -> io::Result<Self> {
        let exe = env::current_exe()?;
        let (reader, writer) = io::pipe()?;
        let mut child = {
            let mut cmd = Command::new("pkexec");
            cmd.arg(exe)
                .arg(HELPER_FLAG)
                .stdin(Stdio::piped())
                .stdout(writer.try_clone()?)
                .stderr(writer);
            cmd.spawn()?
        };
        Ok(Self {
            stdin: child.stdin.take(),
            child,
            reader: BufReader::new(reader),
            dead: false,
        })
    }

    fn request(&mut self, line: &str, out: &Out) -> Result<(), String> {
        const GONE: &str = "administrator helper exited (authentication cancelled or denied)";
        // If the write fails we still drain the pipe so pkexec's own error is logged.
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = writeln!(stdin, "{line}").and_then(|()| stdin.flush());
        }
        let mut buf = Vec::with_capacity(256);
        loop {
            buf.clear();
            if matches!(self.reader.read_until(b'\n', &mut buf), Ok(0) | Err(_)) {
                self.dead = true;
                return Err(GONE.into());
            }
            let text = clean_line(&buf);
            let Some(pos) = text.find(DONE_MARKER) else {
                if !text.is_empty() {
                    out.log(text);
                }
                continue;
            };
            if pos > 0 {
                out.log(&text[..pos]);
            }
            return match &text[pos + DONE_MARKER.len()..] {
                "ok" => Ok(()),
                rest => Err(rest.strip_prefix("err ").unwrap_or(rest).to_owned()),
            };
        }
    }

    fn close(mut self) {
        drop(self.stdin.take()); // EOF ends the helper's request loop
        let _ = self.child.wait();
    }
}

pub fn say(line: &str) {
    let _ = writeln!(io::stdout(), "{line}");
}

/// Entry point when the binary is started as `pkexec linux-toolbox --privileged-helper`.
/// Accepts only a fixed set of verbs with validated names; never runs a shell.
pub fn helper_main() -> i32 {
    if fs::metadata("/proc/self").map_or(true, |m| m.uid() != 0) {
        eprintln!("{HELPER_FLAG} must be started as root through pkexec");
        return 2;
    }
    let Some(fam) = Family::detect() else {
        eprintln!("unsupported distribution");
        return 1;
    };
    let mut apt_fresh = false;
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let mut words = line.split_whitespace();
        let Some(verb) = words.next() else { continue };
        let args: Vec<&str> = words.collect();
        match helper_request(fam, verb, &args, &mut apt_fresh) {
            Ok(()) => say(&format!("\n{DONE_MARKER}ok")),
            Err(e) => say(&format!("\n{DONE_MARKER}err {e}")),
        }
    }
    0
}

fn helper_request(
    fam: Family,
    verb: &str,
    args: &[&str],
    apt_fresh: &mut bool,
) -> Result<(), String> {
    if let Some(bad) = args.iter().find(|a| !valid_name(a)) {
        return Err(format!("refusing suspicious name {bad:?}"));
    }
    let takes_args = matches!(
        verb,
        "install" | "remove" | "flatpak-install" | "flatpak-remove"
    );
    if takes_args == args.is_empty() {
        return Err(format!("malformed request {verb:?}"));
    }
    if let Some(what) = Cleanup::from_verb(verb) {
        return cleanup::run(what, fam);
    }
    if matches!(verb, "install" | "remove" | "upgrade")
        && fam == Family::Fedora
        && Path::new("/run/ostree-booted").exists()
    {
        return Err("image-based (rpm-ostree) system: use Flatpaks or rpm-ostree instead".into());
    }
    let refresh_apt = |fresh: &mut bool| {
        if fam == Family::Debian && !*fresh {
            if run_root(&[&["apt-get", "update"][..], &APT_OPTS[..2]].concat()).is_err() {
                say("warning: apt-get update failed; continuing with cached package lists");
            }
            *fresh = true;
        }
    };
    match verb {
        "install" if fam == Family::NixOS => nixos::install(args),
        "remove" if fam == Family::NixOS => nixos::remove(args),
        "upgrade" if fam == Family::NixOS => nixos::upgrade(),
        "install" => {
            refresh_apt(apt_fresh);
            run_root(&fam.package_argv(PkgOp::Install, args))
        }
        "remove" => run_root(&fam.package_argv(PkgOp::Remove, args)),
        "upgrade" => {
            fam.upgrade_argvs()
                .iter()
                .try_for_each(|argv| run_root(argv))?;
            *apt_fresh = true;
            Ok(())
        }
        "flatpak-setup" => {
            if !has_cmd("flatpak") {
                if fam == Family::NixOS {
                    nixos::enable_flatpak()?;
                } else {
                    refresh_apt(apt_fresh);
                    run_root(&fam.package_argv(PkgOp::Install, &["flatpak"]))?;
                }
            }
            run_root(&[
                "flatpak",
                "remote-add",
                "--system",
                "--if-not-exists",
                "flathub",
                FLATHUB_URL,
            ])
        }
        "flatpak-install" => {
            let base = [
                "flatpak",
                "install",
                "--system",
                "-y",
                "--noninteractive",
                "--or-update",
                "flathub",
            ];
            run_root(&[&base[..], args].concat())
        }
        "flatpak-remove" => {
            let base = ["flatpak", "uninstall", "--system", "-y", "--noninteractive"];
            run_root(&[&base[..], args].concat())
        }
        "flatpak-update" => run_root(&["flatpak", "update", "--system", "-y", "--noninteractive"]),
        _ => Err(format!("unknown request {verb:?}")),
    }
}

pub fn run_root(argv: &[&str]) -> Result<(), String> {
    say(&format!("# {}", argv.join(" ")));
    let status = Command::new(argv[0])
        .args(&argv[1..])
        .env("DEBIAN_FRONTEND", "noninteractive")
        .stdin(Stdio::null())
        .status();
    check_status(argv[0], status)
}

pub fn check_status(program: &str, status: io::Result<ExitStatus>) -> Result<(), String> {
    let status = status.map_err(|e| format!("cannot run {program}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} failed ({status})"))
    }
}

// ---------------------------------------------------------------------------
// Cursor themes
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct CursorTheme {
    pub name: String,
    pub label: String,
    pub installed: bool,
    /// How a built-in theme gets installed; `None` for themes found on disk.
    pub note: Option<&'static str>,
    /// The theme's arrow pointer, shown next to its name.
    pub preview: Option<Arc<CursorImage>>,
}

/// A cursor image as straight-alpha RGBA.
#[derive(Debug)]
pub struct CursorImage {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

/// Reads a theme's arrow pointer (XCursor format): the first frame of the image
/// nearest 48 px, which the list draws at 24 px so it stays sharp on 2x screens.
pub fn cursor_preview(theme_dir: &Path) -> Option<CursorImage> {
    let data = ["left_ptr", "default"]
        .iter()
        .find_map(|n| fs::read(theme_dir.join("cursors").join(n)).ok())?;
    let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if data.get(..4)? != b"Xcur" {
        return None;
    }
    let toc = word(4)? as usize;
    let (_, pos) = (0..(word(12)? as usize).min(4096))
        .filter_map(|i| {
            let entry = toc + i * 12;
            (word(entry)? == 0xfffd_0002).then_some((word(entry + 4)?, word(entry + 8)? as usize))
        })
        .min_by_key(|&(size, _)| (size.abs_diff(48), u32::MAX - size))?;
    let (w, h) = (word(pos + 16)? as usize, word(pos + 20)? as usize);
    let (x_hot, y_hot) = (word(pos + 24)? as usize, word(pos + 28)? as usize);
    if w == 0 || h == 0 || w > 256 || h > 256 {
        return None;
    }
    // Pixels are premultiplied little-endian ARGB.
    let full: Vec<u8> = data
        .get(pos + 36..pos + 36 + w * h * 4)?
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let a = u32::from(p[3]);
            let c = |v: u8| (u32::from(v) * 255).checked_div(a).unwrap_or(0).min(255) as u8;
            [c(p[2]), c(p[1]), c(p[0]), p[3]]
        })
        .collect();
    // A 48 px square with the hotspot (the pointer's tip) 4 px in from the
    // top-left corner, so the tips of all themes line up in the list.
    let mut rgba = vec![0; 48 * 48 * 4];
    for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (
            (x_hot + i % 48).wrapping_sub(4),
            (y_hot + i / 48).wrapping_sub(4),
        );
        if x < w && y < h {
            px.copy_from_slice(&full[(y * w + x) * 4..][..4]);
        }
    }
    Some(CursorImage {
        size: [48, 48],
        rgba,
    })
}

/// The preview shipped for a built-in theme that isn't installed yet.
fn bundled_preview(name: &str) -> Option<CursorImage> {
    let path = bundled_cursor_archive(&format!("previews/{name}.png"))?;
    let mut decoder = png::Decoder::new(BufReader::new(fs::File::open(path).ok()?))
        .read_info()
        .ok()?;
    let mut rgba = vec![0; decoder.output_buffer_size()?];
    let info = decoder.next_frame(&mut rgba).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    rgba.truncate(info.buffer_size());
    let size = [info.width as usize, info.height as usize];
    Some(CursorImage { size, rgba })
}

fn icon_dirs() -> Vec<PathBuf> {
    let data_dirs = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    [
        xdg_dir("XDG_DATA_HOME", ".local/share").join("icons"),
        home().join(".icons"),
    ]
    .into_iter()
    .chain(
        data_dirs
            .split(':')
            .filter(|d| !d.is_empty())
            .map(|d| Path::new(d).join("icons")),
    )
    .collect()
}

fn find_cursor_theme(name: &str) -> Option<PathBuf> {
    icon_dirs()
        .into_iter()
        .map(|d| d.join(name))
        .find(|p| p.join("cursors").is_dir())
}

/// Built-in themes only, used until the background scan finishes.
pub fn builtin_cursors() -> Vec<CursorTheme> {
    BUILTIN_CURSORS
        .iter()
        .map(|c| CursorTheme {
            name: c.name.into(),
            label: c.label.into(),
            installed: false,
            note: Some(c.source.note()),
            preview: bundled_preview(c.name).map(Arc::new),
        })
        .collect()
}

/// Built-in themes plus every cursor theme already present on the system.
pub fn discover_cursors() -> Vec<CursorTheme> {
    let mut themes = builtin_cursors();
    for t in &mut themes {
        if let Some(dir) = find_cursor_theme(&t.name) {
            t.installed = true;
            t.preview = cursor_preview(&dir).map(Arc::new).or(t.preview.take());
        }
    }
    let mut seen: HashSet<String> = themes.iter().map(|t| t.name.clone()).collect();
    let mut found = Vec::new();
    for dir in icon_dirs() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name != "default"
                && valid_name(&name)
                && entry.path().join("cursors").is_dir()
                && seen.insert(name.clone())
            {
                found.push(CursorTheme {
                    label: name.replace(['_', '-'], " "),
                    name,
                    installed: true,
                    note: None,
                    preview: cursor_preview(&entry.path()).map(Arc::new),
                });
            }
        }
    }
    found.sort_by_cached_key(|t| t.label.to_lowercase());
    themes.extend(found);
    themes
}

pub fn current_cursor_theme() -> Option<String> {
    gsettings(&["get", "org.gnome.desktop.interface", "cursor-theme"])
        .map(|s| s.trim().trim_matches('\'').to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let index = xdg_dir("XDG_DATA_HOME", ".local/share").join("icons/default/index.theme");
            let text = fs::read_to_string(index).ok()?;
            text.lines().find_map(|l| {
                Some(
                    l.strip_prefix("Inherits")?
                        .trim_start()
                        .strip_prefix('=')?
                        .trim()
                        .to_owned(),
                )
            })
        })
        .or_else(|| env::var("XCURSOR_THEME").ok())
}

/// Installs the theme if needed (user-level, no root) and applies it with
/// every mechanism the current desktop understands.
fn apply_cursor(theme: &str, out: &Out) -> Result<(), String> {
    if !valid_name(theme) {
        return Err(format!("invalid theme name {theme:?}"));
    }
    match find_cursor_theme(theme) {
        Some(path) => out.log(format!(
            "{theme} is already installed at {}",
            path.display()
        )),
        None => {
            let builtin = BUILTIN_CURSORS
                .iter()
                .find(|c| c.name == theme)
                .ok_or_else(|| format!("{theme} is not installed and Toolbox doesn't ship it"))?;
            let icons = xdg_dir("XDG_DATA_HOME", ".local/share").join("icons");
            match builtin.source {
                CursorSource::Download(url) => {
                    let cache = xdg_dir("XDG_CACHE_HOME", ".cache").join(APP_ID);
                    let archive = download_cursor(theme, url, &cache, out)?;
                    let result = install_cursor_archive(theme, &archive, &icons, out);
                    let _ = fs::remove_file(&archive);
                    result?;
                }
                CursorSource::Bundled(file) => {
                    let archive = bundled_cursor_archive(file).ok_or_else(|| {
                        format!("{file} is missing; reinstall Toolbox with `sudo make install`")
                    })?;
                    install_cursor_archive(theme, &archive, &icons, out)?;
                }
            }
        }
    }

    // Before the settings below: desktops load the cursor as soon as they change.
    let mut reselected_after_link = false;
    if let Some(path) = find_cursor_theme(theme) {
        match link_for_xcursor(theme, &path, &home().join(".icons")) {
            Ok(Some(link)) => {
                out.log(format!(
                    "Linked {} to {} so X11 apps can find it",
                    link.display(),
                    path.display()
                ));
                // Setting the same value again sends no change signal.
                reselected_after_link = current_cursor_theme().as_deref() == Some(theme);
            }
            Ok(None) => {}
            Err(e) => out.log(format!(
                "⚠ X11 desktops such as Cinnamon may not find {theme}: {e}"
            )),
        }
    }

    let mut applied: Vec<&str> = Vec::new();
    for (schema, label) in [
        ("org.gnome.desktop.interface", "GNOME/GTK settings"),
        ("org.cinnamon.desktop.interface", "Cinnamon"),
    ] {
        if gsettings(&["set", schema, "cursor-theme", theme]).is_some() {
            applied.push(label);
        }
    }
    if gsettings(&["set", "org.mate.peripherals-mouse", "cursor-theme", theme]).is_some() {
        applied.push("MATE");
    }
    if has_cmd("plasma-apply-cursortheme") && run_quiet(&["plasma-apply-cursortheme", theme]) {
        applied.push("KDE Plasma");
    }
    if has_cmd("xfconf-query")
        && run_quiet(&[
            "xfconf-query",
            "-c",
            "xsettings",
            "-p",
            "/Gtk/CursorThemeName",
            "-n",
            "-t",
            "string",
            "-s",
            theme,
        ])
    {
        applied.push("Xfce");
    }
    let size = env::var("XCURSOR_SIZE").unwrap_or_else(|_| "24".into());
    if env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
        && run_quiet(&["hyprctl", "setcursor", theme, &size])
    {
        applied.push("Hyprland (live)");
    }
    if env::var_os("SWAYSOCK").is_some()
        && run_quiet(&["swaymsg", "seat", "*", "xcursor_theme", theme, &size])
    {
        applied.push("Sway (live)");
    }

    // File-based fallbacks understood by X11, XWayland, GTK and most compositors.
    let data_icons = xdg_dir("XDG_DATA_HOME", ".local/share").join("icons");
    let config = xdg_dir("XDG_CONFIG_HOME", ".config");
    let mut files_ok = true;
    for path in [
        data_icons.join("default/index.theme"),
        home().join(".icons/default/index.theme"),
    ] {
        // Cinnamon's Themes settings writes this header as `[icon theme]`.
        files_ok &= set_ini_key(&path, "Icon Theme", true, "Inherits", theme).is_ok();
    }
    for gtk in ["gtk-3.0", "gtk-4.0"] {
        files_ok &= set_ini_key(
            &config.join(gtk).join("settings.ini"),
            "Settings",
            false,
            "gtk-cursor-theme-name",
            theme,
        )
        .is_ok();
    }
    let env_dir = config.join("environment.d");
    let _ = fs::remove_file(env_dir.join("90-linux-toolbox-cursor.conf")); // name used by early builds
    let assignment = format!("XCURSOR_THEME={theme}");
    files_ok &= write_atomic(&env_dir.join(CURSOR_ENV_FILE), &format!("{assignment}\n")).is_ok();
    applied.push(if files_ok {
        "XCursor default + GTK settings.ini + login environment"
    } else {
        "some config files (see warnings)"
    });
    // Newly started apps in this session inherit the theme too.
    if run_quiet(&[
        "dbus-update-activation-environment",
        "--systemd",
        &assignment,
    ]) || run_quiet(&["systemctl", "--user", "set-environment", &assignment])
    {
        applied.push("current session environment");
    }

    out.log(format!(
        "Cursor theme {theme} applied via: {}",
        applied.join(", ")
    ));
    for (file, value) in env_cursor_overrides(&env_dir) {
        if value != theme {
            out.log(format!(
                "⚠ {} sets XCURSOR_THEME={value} and is read after ours, so it wins at login. Remove that line to use {theme}.",
                file.display()
            ));
        }
    }
    out.log(if cursor_needs_relogin() {
        "COSMIC loads the cursor theme only when you log in: log out and back in to see it everywhere."
    } else {
        "Restart open apps to pick up the new cursor."
    });
    if reselected_after_link {
        out.log(format!(
            "{theme} was already selected but couldn't be found before: log out and back in if the cursor doesn't change."
        ));
    }
    Ok(())
}

/// libXcursor on Debian, Ubuntu and Mint only searches `~/.icons` and
/// `/usr/share/icons`, and silently falls back to the default theme otherwise.
/// Links a theme installed anywhere else into `dot_icons` and returns the new
/// link; `None` means it could already be found. Never replaces existing files.
fn link_for_xcursor(
    theme: &str,
    installed: &Path,
    dot_icons: &Path,
) -> Result<Option<PathBuf>, String> {
    let parent = installed.parent();
    if parent == Some(dot_icons) || parent == Some(Path::new("/usr/share/icons")) {
        return Ok(None);
    }
    let link = dot_icons.join(theme);
    if link.join("cursors").is_dir() {
        return Ok(None);
    }
    if link.symlink_metadata().is_ok() {
        return Err(format!(
            "{} exists but has no cursors; remove it and try again",
            link.display()
        ));
    }
    fs::create_dir_all(dot_icons)
        .and_then(|()| symlink(installed, &link))
        .map_err(|e| format!("could not create {}: {e}", link.display()))?;
    Ok(Some(link))
}

/// Sorts after the usual `NN-name.conf` files so it wins over stale settings.
const CURSOR_ENV_FILE: &str = "zz-linux-toolbox-cursor.conf";

/// Desktops whose compositor reads `XCURSOR_THEME` only at startup.
pub fn cursor_needs_relogin() -> bool {
    env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_ascii_uppercase().contains("COSMIC"))
}

/// environment.d files that sort after ours and set XCURSOR_THEME.
/// systemd applies every directory's files in one name-sorted pass.
fn env_cursor_overrides(user_dir: &Path) -> Vec<(PathBuf, String)> {
    let dirs = [
        user_dir,
        Path::new("/etc/environment.d"),
        Path::new("/run/environment.d"),
        Path::new("/usr/lib/environment.d"),
    ];
    let mut hits = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !name.ends_with(".conf") || name <= CURSOR_ENV_FILE {
                continue;
            }
            let Ok(text) = fs::read_to_string(entry.path()) else {
                continue;
            };
            if let Some(value) = text
                .lines()
                .rev()
                .find_map(|l| l.trim().strip_prefix("XCURSOR_THEME="))
            {
                hits.push((entry.path(), value.trim_matches(['"', '\'']).to_owned()));
            }
        }
    }
    hits
}

/// Finds a cursor archive shipped with Toolbox: in the installed data dirs
/// (`/usr/local/share`, `~/.local/share`, ...), next to the binary's prefix,
/// or in the source tree when running from `target/`.
fn bundled_cursor_archive(file: &str) -> Option<PathBuf> {
    let rel = Path::new(APP_ID).join("cursors").join(file);
    let data_dirs = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let exe_share = env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("share")));
    [xdg_dir("XDG_DATA_HOME", ".local/share")]
        .into_iter()
        .chain(
            data_dirs
                .split(':')
                .filter(|d| !d.is_empty())
                .map(PathBuf::from),
        )
        .chain(exe_share)
        .map(|dir| dir.join(&rel))
        .chain([Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/cursors")
            .join(file)])
        .find(|p| p.is_file())
}

/// Downloads a release archive into `cache` and returns its path.
fn download_cursor(theme: &str, url: &str, cache: &Path, out: &Out) -> Result<PathBuf, String> {
    fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    let archive = cache.join(format!("{theme}.tar.xz"));
    let a = archive.to_str().ok_or("cache path is not valid UTF-8")?;
    out.log(format!("Downloading {theme}…"));
    if has_cmd("curl") {
        let argv = [
            "curl",
            "-fL",
            "--retry",
            "2",
            "--silent",
            "--show-error",
            "-o",
            a,
            url,
        ];
        run_streamed(&argv, out)?;
    } else if has_cmd("wget") {
        run_streamed(&["wget", "-q", "-O", a, url], out)?;
    } else {
        return Err("curl or wget is required to download cursor themes".into());
    }
    Ok(archive)
}

/// Checks a `.tar.xz` holding `<theme>/...`, extracts it into a staging
/// directory and moves the theme into `icons`.
fn install_cursor_archive(
    theme: &str,
    archive: &Path,
    icons: &Path,
    out: &Out,
) -> Result<(), String> {
    fs::create_dir_all(icons).map_err(|e| e.to_string())?;
    let staging = icons.join(format!(".{theme}.staging"));
    let (Some(a), Some(s)) = (archive.to_str(), staging.to_str()) else {
        return Err("path is not valid UTF-8".into());
    };
    verify_archive(theme, a)?;

    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let result =
        run_streamed(&["tar", "-xJf", a, "-C", s, "--no-same-owner"], out).and_then(|()| {
            let extracted = staging.join(theme);
            if !extracted.join("cursors").is_dir() {
                return Err(format!("archive did not contain {theme}/cursors"));
            }
            let dest = icons.join(theme);
            let _ = fs::remove_dir_all(&dest);
            fs::rename(&extracted, &dest).map_err(|e| e.to_string())?;
            out.log(format!("Installed {theme} to {}", dest.display()));
            Ok(())
        });
    let _ = fs::remove_dir_all(&staging);
    result
}

/// Every entry must live under `<theme>/`, with no absolute paths, no `..`
/// and no symlinks that point outside the theme.
fn verify_archive(theme: &str, archive: &str) -> Result<(), String> {
    let unsafe_path = |p: &str| p.starts_with('/') || p.split('/').any(|c| c == "..");
    let names =
        capture(&["tar", "-tJf", archive]).ok_or("could not read the downloaded archive")?;
    for name in names.lines() {
        let inside = name
            .strip_prefix(theme)
            .is_some_and(|r| r.is_empty() || r.starts_with('/'));
        if !inside || unsafe_path(name) {
            return Err(format!("refusing unsafe archive entry {name:?}"));
        }
    }
    let verbose =
        capture(&["tar", "-tvJf", archive]).ok_or("could not read the downloaded archive")?;
    for line in verbose.lines().filter(|l| l.starts_with('l')) {
        if let Some((_, target)) = line.rsplit_once(" -> ")
            && unsafe_path(target)
        {
            return Err(format!("refusing archive symlink to {target:?}"));
        }
    }
    Ok(())
}

/// Sets `key=value` inside every `[section]`, preserving everything else in the
/// file. `any_case` also accepts section headers that differ only in case.
fn set_ini_key(
    path: &Path,
    section: &str,
    any_case: bool,
    key: &str,
    value: &str,
) -> io::Result<()> {
    let old = fs::read_to_string(path).unwrap_or_default();
    let header = format!("[{section}]");
    let entry = format!("{key}={value}\n");
    let mut out = String::with_capacity(old.len() + header.len() + entry.len() + 2);
    let (mut in_section, mut seen, mut done) = (false, false, false);
    for line in old.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if in_section && !done {
                out.push_str(&entry);
                done = true;
            }
            in_section = t == header || (any_case && t.eq_ignore_ascii_case(&header));
            seen |= in_section;
        } else if in_section && t.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            out.push_str(&entry);
            done = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !done {
        if !seen {
            if !out.is_empty() && !out.ends_with("\n\n") {
                out.push('\n');
            }
            out.push_str(&header);
            out.push('\n');
        }
        out.push_str(&entry);
    }
    write_atomic(path, &out)
}

pub fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toolbox-tmp");
    fs::write(&tmp, contents)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_overrides() {
        assert_eq!(resolve_packages("firefox", Family::Arch), ["firefox"]);
        let spec = "foo arch:foo-git fedora:-";
        assert_eq!(resolve_packages(spec, Family::Arch), ["foo-git"]);
        assert_eq!(resolve_packages(spec, Family::Debian), ["foo"]);
        assert!(resolve_packages(spec, Family::Fedora).is_empty());
        let spec = "steam nixos:programs.steam";
        assert_eq!(resolve_packages(spec, Family::Arch), ["steam"]);
        assert_eq!(resolve_packages(spec, Family::NixOS), ["programs.steam"]);
    }

    #[test]
    fn names_are_validated() {
        assert!(valid_name("com.brave.Browser"));
        assert!(valid_name("libstdc++6:i386"));
        assert!(!valid_name("--force"));
        assert!(!valid_name("a;rm"));
        assert!(!valid_name("a b"));
    }

    #[test]
    fn clean_line_strips_escapes_and_progress() {
        assert_eq!(clean_line(b"10%\r50%\r\x1b[32mdone\x1b[0m\n"), "done");
    }

    #[test]
    fn ini_editing_preserves_other_keys() {
        let dir = env::temp_dir().join(format!("toolbox-test-{}", std::process::id()));
        let path = dir.join("settings.ini");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &path,
            "[Settings]\ngtk-theme-name=Adwaita\ngtk-cursor-theme-name=old\n[Other]\nx=1\n",
        )
        .unwrap();
        set_ini_key(
            &path,
            "Settings",
            false,
            "gtk-cursor-theme-name",
            "Bibata-Modern-Ice",
        )
        .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "[Settings]\ngtk-theme-name=Adwaita\ngtk-cursor-theme-name=Bibata-Modern-Ice\n[Other]\nx=1\n"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    /// Cinnamon's lowercase header is reused, and files that already got a
    /// second section from older Toolbox versions end up consistent.
    #[test]
    fn ini_section_case_is_ignored_on_request() {
        let dir = env::temp_dir().join(format!("toolbox-ini-case-{}", std::process::id()));
        let path = dir.join("index.theme");
        fs::create_dir_all(&dir).unwrap();
        for (old, any_case, expected) in [
            (
                "[icon theme]\nInherits=Old\n",
                true,
                "[icon theme]\nInherits=Breeze\n",
            ),
            (
                "[icon theme]\nInherits=Old\n\n[Icon Theme]\nInherits=Older\n",
                true,
                "[icon theme]\nInherits=Breeze\n\n[Icon Theme]\nInherits=Breeze\n",
            ),
            (
                "[icon theme]\nInherits=Old\n",
                false,
                "[icon theme]\nInherits=Old\n\n[Icon Theme]\nInherits=Breeze\n",
            ),
        ] {
            fs::write(&path, old).unwrap();
            set_ini_key(&path, "Icon Theme", any_case, "Inherits", "Breeze").unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn links_themes_where_xcursor_looks() {
        let root = env::temp_dir().join(format!("toolbox-link-{}", std::process::id()));
        let installed = root.join("data/icons/Breeze");
        let dot_icons = root.join(".icons");
        let link = dot_icons.join("Breeze");
        fs::create_dir_all(installed.join("cursors")).unwrap();

        // Created once (along with ~/.icons), then left alone.
        let first = link_for_xcursor("Breeze", &installed, &dot_icons);
        assert_eq!(first, Ok(Some(link.clone())));
        assert_eq!(fs::read_link(&link).unwrap(), installed);
        let again = link_for_xcursor("Breeze", &installed, &dot_icons);
        assert_eq!(again, Ok(None));

        // Themes libXcursor already finds need no link.
        for dir in [dot_icons.as_path(), Path::new("/usr/share/icons")] {
            let found = link_for_xcursor("Other", &dir.join("Other"), &dot_icons);
            assert_eq!(found, Ok(None));
        }
        assert!(!dot_icons.join("Other").exists());

        // A real theme of the same name is used as is.
        fs::remove_file(&link).unwrap();
        fs::create_dir_all(link.join("cursors")).unwrap();
        let real = link_for_xcursor("Breeze", &installed, &dot_icons);
        assert_eq!(real, Ok(None));
        assert!(!link.is_symlink());

        // Anything else in the way is reported, not replaced.
        fs::remove_dir(link.join("cursors")).unwrap();
        assert!(link_for_xcursor("Breeze", &installed, &dot_icons).is_err());
        fs::remove_dir(&link).unwrap();
        symlink(root.join("missing"), &link).unwrap();
        assert!(link_for_xcursor("Breeze", &installed, &dot_icons).is_err());
        assert_eq!(fs::read_link(&link).unwrap(), root.join("missing"));
        fs::remove_dir_all(root).unwrap();
    }

    /// Downloads and unpacks a real Bibata archive into a temp dir:
    /// `cargo test -- --ignored`
    #[test]
    #[ignore = "needs network"]
    fn downloads_and_unpacks_bibata() {
        let root = env::temp_dir().join(format!("toolbox-cursor-{}", std::process::id()));
        let (tx, rx) = std::sync::mpsc::channel();
        let out = Out {
            tx,
            wake: Arc::new(|| {}),
        };
        let BuiltinCursor {
            name,
            source: CursorSource::Download(url),
            ..
        } = BUILTIN_CURSORS[1]
        else {
            panic!("Bibata Modern Ice should be a download");
        };
        let archive = download_cursor(name, url, &root.join("cache"), &out);
        let result =
            archive.and_then(|a| install_cursor_archive(name, &a, &root.join("icons"), &out));
        let log: Vec<String> = rx
            .try_iter()
            .filter_map(|e| if let Event::Log(l) = e { Some(l) } else { None })
            .collect();
        assert!(result.is_ok(), "{result:?}\n{}", log.join("\n"));
        assert!(
            root.join("icons")
                .join(name)
                .join("cursors/left_ptr")
                .exists()
        );
        assert!(!root.join("icons").join(format!(".{name}.staging")).exists());
        fs::remove_dir_all(root).unwrap();
    }

    /// The bundled Breeze archive passes the safety checks and installs offline.
    #[test]
    fn installs_bundled_breeze() {
        let root = env::temp_dir().join(format!("toolbox-breeze-{}", std::process::id()));
        let (tx, _rx) = std::sync::mpsc::channel();
        let out = Out {
            tx,
            wake: Arc::new(|| {}),
        };
        let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/cursors/Breeze.tar.xz");
        install_cursor_archive("Breeze", &archive, &root.join("icons"), &out).unwrap();
        assert!(root.join("icons/Breeze/cursors/left_ptr").exists());
        assert!(root.join("icons/Breeze/index.theme").exists());
        let preview = cursor_preview(&root.join("icons/Breeze")).unwrap();
        assert_eq!(preview.rgba.len(), preview.size[0] * preview.size[1] * 4);
        assert!(preview.rgba.chunks(4).any(|p| p[3] == 255));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn builtin_previews_are_shipped() {
        for c in &BUILTIN_CURSORS {
            assert!(bundled_preview(c.name).is_some(), "{}", c.name);
        }
    }

    /// Rebuilds `assets/cursors/previews/` from unpacked themes:
    /// `TOOLBOX_THEMES=/dir cargo test write_builtin_previews -- --ignored`
    #[test]
    #[ignore = "maintainer tool"]
    fn write_builtin_previews() {
        let src = PathBuf::from(env::var("TOOLBOX_THEMES").unwrap());
        let dest = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/cursors/previews");
        fs::create_dir_all(&dest).unwrap();
        for c in &BUILTIN_CURSORS {
            let p = cursor_preview(&src.join(c.name)).unwrap();
            let file = fs::File::create(dest.join(format!("{}.png", c.name))).unwrap();
            let mut enc = png::Encoder::new(file, p.size[0] as u32, p.size[1] as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_compression(png::Compression::High);
            enc.write_header()
                .unwrap()
                .write_image_data(&p.rgba)
                .unwrap();
        }
    }

    #[test]
    fn updates_run_first() {
        let app = |label: &str| Task::Flatpak {
            action: Action::Install,
            label: label.into(),
            id: format!("org.example.{label}"),
        };
        let mut queue = vec![
            app("A"),
            Task::UpdateFlatpaks,
            app("B"),
            Task::UpgradeSystem,
        ];
        queue.insert(0, Task::Clean(Cleanup::Logs));
        queue.sort_by_key(Task::run_priority);
        assert_eq!(
            queue,
            [
                Task::UpgradeSystem,
                Task::UpdateFlatpaks,
                app("A"),
                app("B"),
                Task::Clean(Cleanup::Logs),
            ]
        );
    }

    #[test]
    fn starter_csv_parses_cleanly() {
        let mut warnings = Vec::new();
        let apps = parse_catalog(DEFAULT_CSV, Some(Family::Debian), &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(apps.iter().any(|a| a.label == "Firefox"));
        let telegram = |fam| {
            let apps = parse_catalog(DEFAULT_CSV, Some(fam), &mut Vec::new());
            let app = apps.into_iter().find(|a| a.label == "Telegram").unwrap();
            app.exec
        };
        assert_eq!(telegram(Family::Debian), "telegram-desktop");
        assert_eq!(telegram(Family::NixOS), "Telegram");
    }
}
