//! Local system inspection helpers. These never take user-controlled command
//! strings and never invoke a shell.

use std::{
    collections::{BTreeMap, HashMap},
    env,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::validate::{is_flatpak_id, is_package_name, is_snap_name};

pub fn distro_name() -> String {
    let Ok(contents) = fs::read_to_string("/etc/os-release") else {
        return "Linux".to_owned();
    };

    let mut fallback = None;
    for line in contents.lines() {
        if let Some(value) = line.strip_prefix("PRETTY_NAME=") {
            return trim_release_value(value);
        }
        if let Some(value) = line.strip_prefix("NAME=") {
            fallback = Some(trim_release_value(value));
        }
    }
    fallback.unwrap_or_else(|| "Linux".to_owned())
}

fn trim_release_value(value: &str) -> String {
    value.trim().trim_matches('"').to_owned()
}

/// Detected host package manager. Unknown is a real state, not a sentinel string.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PackageManager {
    Apt,
    Pacman,
    Dnf,
    #[default]
    Unknown,
}

impl PackageManager {
    pub fn detect() -> Self {
        if command_exists("apt-get") {
            Self::Apt
        } else if command_exists("pacman") {
            Self::Pacman
        } else if command_exists("dnf") {
            Self::Dnf
        } else {
            Self::Unknown
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Apt => "apt-get",
            Self::Pacman => "pacman",
            Self::Dnf => "dnf",
            Self::Unknown => "unknown",
        }
    }
}

impl std::fmt::Display for PackageManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

pub fn detect_package_manager() -> PackageManager {
    PackageManager::detect()
}

pub fn command_exists(name: &str) -> bool {
    match env::var_os("PATH") {
        Some(path) => command_exists_on_path(name, &path),
        None => {
            !name.is_empty()
                && !name.contains('/')
                && !name.contains('\0')
                && Path::new(name).is_file()
        }
    }
}

pub fn command_exists_on_path(name: &str, path_value: impl AsRef<OsStr>) -> bool {
    if name.is_empty() || name.contains('/') || name.contains('\0') {
        return false;
    }

    env::split_paths(path_value.as_ref()).any(|dir| dir.join(name).is_file())
}

pub fn command_output(program: &str, args: &[&str]) -> String {
    if program.is_empty() || program.contains('/') || program.contains('\0') {
        return "Unknown".to_owned();
    }

    Command::new(program)
        .args(args)
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "Unknown".to_owned())
}

pub fn env_or_unknown(keys: &[&str]) -> String {
    for key in keys {
        if let Ok(value) = env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    "Unknown".to_owned()
}

pub fn uptime_compact() -> String {
    format_uptime(uptime_parts(), true)
}

pub fn uptime_prose() -> String {
    format_uptime_prose(uptime_parts())
}

fn uptime_parts() -> Option<(u64, u64, u64)> {
    let contents = fs::read_to_string("/proc/uptime").ok()?;
    let first = contents.split_whitespace().next()?;
    let seconds = first.parse::<f64>().ok()?;
    let total = seconds as u64;
    Some((
        total / 86_400,
        (total % 86_400) / 3_600,
        (total % 3_600) / 60,
    ))
}

fn format_uptime(parts: Option<(u64, u64, u64)>, compact: bool) -> String {
    let Some((days, hours, minutes)) = parts else {
        return "Unknown".to_owned();
    };
    if compact {
        return match (days, hours) {
            (0, 0) => format!("{minutes}m"),
            (0, _) => format!("{hours}h"),
            (_, 0) => format!("{days}d"),
            _ => format!("{days}d {hours}h"),
        };
    }
    match (days, hours) {
        (0, 0) => format!("{minutes}m"),
        (0, _) => format!("{hours}h {minutes}m"),
        _ => format!("{days}d {hours}h {minutes}m"),
    }
}

fn format_uptime_prose(parts: Option<(u64, u64, u64)>) -> String {
    let Some((days, hours, minutes)) = parts else {
        return "Unknown".to_owned();
    };
    match (days, hours) {
        (0, 0) => unit_phrase(minutes, "minute", "minutes"),
        (0, _) => unit_phrase(hours, "hour", "hours"),
        (_, 0) => unit_phrase(days, "day", "days"),
        _ => format!(
            "{}, {}",
            unit_phrase(days, "day", "days"),
            unit_phrase(hours, "hour", "hours")
        ),
    }
}

fn unit_phrase(count: u64, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

pub fn strip_ansi(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            output.push(ch);
        }
    }

    output
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemovableSource {
    Native,
    Flatpak,
    Snap,
}

impl RemovableSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Flatpak => "flatpak",
            Self::Snap => "snap",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemovableApp {
    pub label: String,
    pub source: RemovableSource,
    /// Package name, Flatpak ID, or snap name: the removal target.
    pub detail: String,
    pub exec: Option<String>,
    pub is_toolbox: bool,
    /// Flatpak only: installed in the system installation, so removal needs root.
    pub system_wide: bool,
}

impl RemovableApp {
    pub fn icon_queries(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.label.as_str())
            .chain(std::iter::once(self.detail.as_str()))
            .chain(self.exec.as_deref())
    }
}

/// Directories whose `.desktop` files belong to native packages.
const NATIVE_APPLICATION_DIRS: &[&str] =
    &["/usr/share/applications", "/usr/local/share/applications"];

/// snapd exports one `<snap>_<app>.desktop` file per graphical snap app here.
const SNAP_APPLICATION_DIR: &str = "/var/lib/snapd/desktop/applications";

/// Scan apps that are actually installed. Never consults apps_config.csv.
///
/// Native apps are found from the launcher (`.desktop`) files on disk and then
/// mapped to the package that owns them. This deliberately does not filter on
/// "manually installed": distro installers mark most desktop apps as automatic
/// dependencies of a desktop metapackage, so filtering on that hides them.
pub fn scan_removable_apps(package_manager: PackageManager) -> Result<Vec<RemovableApp>, String> {
    let mut apps = Vec::new();
    let mut errors = Vec::new();
    if command_exists("flatpak") {
        match scan_flatpak_apps() {
            Ok(found) => apps.extend(found),
            Err(error) => errors.push(error),
        }
    }
    match scan_native_apps(package_manager) {
        Ok(found) => apps.extend(found),
        Err(error) => errors.push(error),
    }
    if command_exists("snap") {
        apps.extend(scan_snap_apps(Path::new(SNAP_APPLICATION_DIR)));
    }
    // One broken source should not hide the others; fail only if nothing worked.
    if apps.is_empty() && !errors.is_empty() {
        return Err(errors.join("; "));
    }
    apps.sort_by(|left, right| {
        left.label
            .to_ascii_lowercase()
            .cmp(&right.label.to_ascii_lowercase())
            .then(left.detail.cmp(&right.detail))
    });
    Ok(apps)
}

fn scan_flatpak_apps() -> Result<Vec<RemovableApp>, String> {
    // `installation` tells user installs (removable without root) from system ones.
    let (stdout, has_scope) = match command_stdout(
        "flatpak",
        &["list", "--app", "--columns=application,name,installation"],
    ) {
        Ok(stdout) => (stdout, true),
        Err(_) => (
            command_stdout("flatpak", &["list", "--app", "--columns=application,name"])
                .map_err(|error| format!("flatpak list failed: {error}"))?,
            false,
        ),
    };
    Ok(parse_flatpak_list(&stdout, has_scope))
}

fn parse_flatpak_list(stdout: &str, has_scope: bool) -> Vec<RemovableApp> {
    // An app can be installed in both the user and system installation; show
    // it once and remember whether any copy is system-wide.
    let mut by_id: BTreeMap<String, (String, bool)> = BTreeMap::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (id, name, scope) = split_flatpak_list_row(line, has_scope);
        if !is_flatpak_id(id) {
            continue;
        }
        let system = has_scope && !scope.is_empty() && scope != "user";
        let label = if name.is_empty() { id } else { name };
        let entry = by_id
            .entry(id.to_owned())
            .or_insert_with(|| (label.to_owned(), false));
        entry.1 |= system;
    }
    by_id
        .into_iter()
        .map(|(id, (label, system_wide))| RemovableApp {
            label,
            source: RemovableSource::Flatpak,
            detail: id,
            exec: None,
            is_toolbox: false,
            system_wide,
        })
        .collect()
}

/// Splits `id<TAB>name[<TAB>installation]`. Falls back to runs of two spaces
/// for older flatpak builds that pad columns instead of tab-separating them.
fn split_flatpak_list_row(line: &str, has_scope: bool) -> (&str, &str, &str) {
    let fields: Vec<&str> = if line.contains('\t') {
        line.split('\t').map(str::trim).collect()
    } else {
        line.split("  ")
            .map(str::trim)
            .filter(|field| !field.is_empty())
            .collect()
    };
    let id = fields.first().copied().unwrap_or_default();
    let name = fields.get(1).copied().unwrap_or_default();
    let scope = if has_scope {
        fields.get(2).copied().unwrap_or_default()
    } else {
        ""
    };
    (id, name, scope)
}

struct DesktopCandidate {
    path: PathBuf,
    entry: DesktopEntry,
}

fn scan_native_apps(package_manager: PackageManager) -> Result<Vec<RemovableApp>, String> {
    if package_manager == PackageManager::Unknown {
        return Ok(Vec::new());
    }
    let candidates: Vec<DesktopCandidate> = NATIVE_APPLICATION_DIRS
        .iter()
        .flat_map(|dir| desktop_files_in(Path::new(dir)))
        .filter_map(|path| {
            let contents = fs::read_to_string(&path).ok()?;
            let entry = parse_desktop_entry(&contents);
            entry
                .is_visible_app()
                .then_some(DesktopCandidate { path, entry })
        })
        .collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    let exe = env::current_exe().ok().filter(|path| path.is_absolute());
    let mut query: Vec<PathBuf> = candidates.iter().map(|c| c.path.clone()).collect();
    if let Some(exe) = &exe {
        query.push(exe.clone());
    }
    let owners = owning_packages(package_manager, &query)?;
    let toolbox_package = exe.as_ref().and_then(|path| owners.get(path));
    let exe_name = exe
        .as_ref()
        .and_then(|path| path.file_name())
        .and_then(|name| name.to_str());

    let mut by_package: BTreeMap<&str, Vec<&DesktopCandidate>> = BTreeMap::new();
    for candidate in &candidates {
        if let Some(package) = owners.get(&candidate.path) {
            by_package.entry(package).or_default().push(candidate);
        }
    }

    let mut apps = Vec::new();
    for (package, entries) in by_package {
        let Some(best) = pick_desktop_for_package(package, &entries) else {
            continue;
        };
        let is_toolbox = package == "linux-it-guy-toolbox"
            || package == "linux-it-guy-toolbox-bin"
            || toolbox_package.is_some_and(|owner| owner == package)
            || entries
                .iter()
                .any(|c| exe_name.is_some() && c.entry.exec.as_deref() == exe_name);
        let label = if best.entry.name.is_empty() {
            package.to_owned()
        } else {
            best.entry.name.clone()
        };
        apps.push(RemovableApp {
            label,
            source: RemovableSource::Native,
            detail: package.to_owned(),
            exec: best.entry.exec.clone(),
            is_toolbox,
            system_wide: false,
        });
    }
    Ok(apps)
}

/// `.desktop` files in `dir` and one level of subdirectories (e.g. `kde4/`).
fn desktop_files_in(dir: &Path) -> Vec<PathBuf> {
    fn collect(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.is_dir() && depth > 0 {
                collect(&path, depth - 1, out);
            } else if meta.is_file() && is_application_desktop(&path) {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    collect(dir, 1, &mut out);
    out.sort();
    out
}

/// Prefer the launcher named after the package (`vlc.desktop`,
/// `org.gnome.Evince.desktop` for `evince`, `debian-xterm.desktop` for `xterm`).
fn pick_desktop_for_package<'a>(
    package: &str,
    entries: &[&'a DesktopCandidate],
) -> Option<&'a DesktopCandidate> {
    let score = |candidate: &DesktopCandidate| -> u8 {
        let Some(stem) = candidate.path.file_stem().and_then(|stem| stem.to_str()) else {
            return 0;
        };
        let last = stem.rsplit('.').next().unwrap_or(stem);
        if stem == package {
            4
        } else if last.eq_ignore_ascii_case(package) {
            3
        } else if stem.ends_with(&format!("-{package}")) {
            2
        } else if stem
            .to_ascii_lowercase()
            .contains(&package.to_ascii_lowercase())
        {
            1
        } else {
            0
        }
    };
    // max_by_key keeps the last maximum; iterate in reverse so ties keep path order.
    entries
        .iter()
        .rev()
        .max_by_key(|candidate| score(candidate))
        .copied()
}

/// Map each path to the native package that owns it, in as few process
/// launches as possible. Unowned paths are simply absent from the map.
fn owning_packages(
    package_manager: PackageManager,
    paths: &[PathBuf],
) -> Result<HashMap<PathBuf, String>, String> {
    let args: Vec<&str> = paths.iter().filter_map(|path| path.to_str()).collect();
    match package_manager {
        PackageManager::Apt => {
            let mut argv = vec!["-S"];
            argv.extend(&args);
            // Exits 1 when any path is unowned, but still lists the owned ones.
            let stdout = command_stdout_lenient("dpkg-query", &argv)?;
            Ok(parse_dpkg_search(&stdout))
        }
        PackageManager::Pacman => {
            let mut argv = vec!["-Qo", "--"];
            argv.extend(&args);
            let stdout = command_stdout_lenient("pacman", &argv)?;
            Ok(parse_pacman_owners(&stdout))
        }
        PackageManager::Dnf => rpm_owners(&args),
        PackageManager::Unknown => Ok(HashMap::new()),
    }
}

/// Parses `dpkg-query -S` lines: `pkg: /path`, `pkg1, pkg2: /path`, or
/// `pkg:arch: /path`. Diversion notes (`diversion by x from: /path`) are skipped.
fn parse_dpkg_search(stdout: &str) -> HashMap<PathBuf, String> {
    let mut owners = HashMap::new();
    for line in stdout.lines() {
        let Some(split) = line.find(": /") else {
            continue;
        };
        let (packages, path) = (&line[..split], line[split + 2..].trim());
        let owner = packages
            .split(", ")
            .map(|package| package.split(':').next().unwrap_or(package).trim())
            .find(|package| is_package_name(package));
        if let Some(owner) = owner {
            owners
                .entry(PathBuf::from(path))
                .or_insert_with(|| owner.to_owned());
        }
    }
    owners
}

/// Parses `pacman -Qo` lines: `/path is owned by pkg 1.0-1`.
fn parse_pacman_owners(stdout: &str) -> HashMap<PathBuf, String> {
    let mut owners = HashMap::new();
    for line in stdout.lines() {
        let Some((path, rest)) = line.split_once(" is owned by ") else {
            continue;
        };
        if let Some(package) = rest
            .split_whitespace()
            .next()
            .filter(|p| is_package_name(p))
        {
            owners.insert(PathBuf::from(path.trim()), package.to_owned());
        }
    }
    owners
}

fn rpm_owners(paths: &[&str]) -> Result<HashMap<PathBuf, String>, String> {
    let mut argv = vec!["-qf", "--qf", "%{NAME}\\n", "--"];
    argv.extend(paths);
    let stdout = command_stdout_lenient("rpm", &argv)?;
    let lines: Vec<&str> = stdout.lines().collect();
    // One line per path (name, or "file ... is not owned") lets us zip. A path
    // with two owners breaks that, so fall back to asking one path at a time.
    if lines.len() == paths.len() {
        return Ok(paths
            .iter()
            .zip(lines)
            .filter(|(_, name)| is_package_name(name.trim()))
            .map(|(path, name)| (PathBuf::from(path), name.trim().to_owned()))
            .collect());
    }
    let mut owners = HashMap::new();
    for path in paths {
        let Ok(stdout) = command_stdout_lenient("rpm", &["-qf", "--qf", "%{NAME}\\n", "--", path])
        else {
            continue;
        };
        if let Some(name) = stdout
            .lines()
            .map(str::trim)
            .find(|name| is_package_name(name))
        {
            owners.insert(PathBuf::from(path), name.to_owned());
        }
    }
    Ok(owners)
}

fn scan_snap_apps(dir: &Path) -> Vec<RemovableApp> {
    let mut by_snap: BTreeMap<String, Vec<(String, DesktopEntry)>> = BTreeMap::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("desktop") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let (snap, app) = stem.split_once('_').unwrap_or((stem, stem));
        if !is_snap_name(snap) {
            continue;
        }
        let Ok(contents) = fs::read_to_string(&path) else {
            continue;
        };
        let parsed = parse_desktop_entry(&contents);
        if parsed.is_visible_app() {
            by_snap
                .entry(snap.to_owned())
                .or_default()
                .push((app.to_owned(), parsed));
        }
    }
    by_snap
        .into_iter()
        .filter_map(|(snap, mut apps)| {
            apps.sort_by(|left, right| left.0.cmp(&right.0));
            let index = apps.iter().position(|(app, _)| *app == snap).unwrap_or(0);
            let (_, entry) = apps.into_iter().nth(index)?;
            Some(RemovableApp {
                label: if entry.name.is_empty() {
                    snap.clone()
                } else {
                    entry.name
                },
                source: RemovableSource::Snap,
                detail: snap,
                exec: entry.exec,
                is_toolbox: false,
                system_wide: true,
            })
        })
        .collect()
}

pub fn is_application_desktop(path: &Path) -> bool {
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return false;
    }
    let text = path.to_string_lossy();
    (text.contains("/usr/share/applications/") || text.contains("/usr/local/share/applications/"))
        && text.ends_with(".desktop")
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DesktopEntry {
    pub name: String,
    pub exec: Option<String>,
    pub no_display: bool,
    pub hidden: bool,
    /// `Type=` value; empty when the key is missing.
    pub kind: String,
}

impl DesktopEntry {
    /// Shown in app menus: an Application that is neither NoDisplay nor Hidden.
    pub fn is_visible_app(&self) -> bool {
        !self.no_display && !self.hidden && (self.kind.is_empty() || self.kind == "Application")
    }
}

pub fn parse_desktop_entry(contents: &str) -> DesktopEntry {
    let mut in_entry = false;
    let mut entry = DesktopEntry::default();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_entry = line.eq_ignore_ascii_case("[Desktop Entry]");
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim();
            match key.trim() {
                "Name" if entry.name.is_empty() => entry.name = value.to_owned(),
                "Exec" if entry.exec.is_none() => {
                    entry.exec = Some(first_exec_token(value));
                }
                "NoDisplay" => entry.no_display = value.eq_ignore_ascii_case("true"),
                "Hidden" => entry.hidden = value.eq_ignore_ascii_case("true"),
                "Type" => entry.kind = value.to_owned(),
                _ => {}
            }
        }
    }
    entry
}

pub fn first_exec_token(exec: &str) -> String {
    let exec = exec.trim();
    let token = if let Some(rest) = exec.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest)
    } else {
        exec.split_whitespace().next().unwrap_or(exec)
    };
    Path::new(token)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(token)
        .to_owned()
}

fn checked_command(program: &str, args: &[&str]) -> Result<Command, String> {
    if program.is_empty() || program.contains('/') || program.contains('\0') {
        return Err(format!("refusing to run {program}"));
    }
    if args.iter().any(|arg| arg.contains('\0')) {
        return Err("command argument contains NUL".to_owned());
    }
    let mut command = Command::new(program);
    // Parsers below match English output (`is owned by`), so pin the locale.
    command.args(args).env("LC_ALL", "C").stdin(Stdio::null());
    Ok(command)
}

fn command_stdout(program: &str, args: &[&str]) -> Result<String, String> {
    let output = checked_command(program, args)?
        .output()
        .map_err(|error| format!("{program} failed to start: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        if detail.is_empty() {
            return Err(format!(
                "{program} exited with {}",
                output.status.code().unwrap_or(-1)
            ));
        }
        return Err(format!("{program}: {detail}"));
    }
    String::from_utf8(output.stdout).map_err(|_| format!("{program} output is not valid UTF-8"))
}

/// Like `command_stdout`, but keeps stdout when the program exits non-zero
/// (owner queries fail if *any* path is unowned yet still report the rest).
fn command_stdout_lenient(program: &str, args: &[&str]) -> Result<String, String> {
    let output = checked_command(program, args)?
        .output()
        .map_err(|error| format!("{program} failed to start: {error}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Point-in-time hardware numbers for the System tab.
#[derive(Clone, Debug, Default)]
pub struct HardwareSnapshot {
    pub cpu_model: String,
    pub cpu_cores: usize,
    /// One-minute load average as a 0..=1 share of all cores.
    pub cpu_load: f32,
    pub mem_used_kb: u64,
    pub mem_total_kb: u64,
    pub swap_used_kb: u64,
    pub swap_total_kb: u64,
    pub disk_used_kb: u64,
    pub disk_total_kb: u64,
    pub disk_fs: String,
}

impl HardwareSnapshot {
    pub fn read() -> Self {
        let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let cpu_model = cpuinfo
            .lines()
            .find_map(|line| {
                line.strip_prefix("model name")
                    .and_then(|rest| rest.split_once(':'))
                    .map(|(_, value)| value.trim().to_owned())
            })
            .unwrap_or_else(|| "Unknown".to_owned());
        let cpu_cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let load = fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|text| {
                text.split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<f32>().ok())
            })
            .unwrap_or(0.0);
        let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let field = |name: &str| -> u64 {
            meminfo
                .lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
                .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
                .unwrap_or(0)
        };
        let mem_total_kb = field("MemTotal");
        let swap_total_kb = field("SwapTotal");
        let (disk_total_kb, disk_used_kb, disk_fs) = parse_df(&command_output(
            "df",
            &["-P", "-T", "-k", "/"],
        ))
        .unwrap_or((0, 0, "Unknown".to_owned()));
        Self {
            cpu_model,
            cpu_cores,
            cpu_load: (load / cpu_cores as f32).clamp(0.0, 1.0),
            mem_used_kb: mem_total_kb.saturating_sub(field("MemAvailable")),
            mem_total_kb,
            swap_used_kb: swap_total_kb.saturating_sub(field("SwapFree")),
            swap_total_kb,
            disk_used_kb,
            disk_total_kb,
            disk_fs,
        }
    }
}

/// Parses `df -P -T -k /` into (total, used, filesystem type).
fn parse_df(output: &str) -> Option<(u64, u64, String)> {
    let line = output.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    Some((
        cols[2].parse().ok()?,
        cols[3].parse().ok()?,
        cols[1].to_owned(),
    ))
}

pub fn format_kb(kb: u64) -> String {
    let gb = kb as f64 / 1024.0 / 1024.0;
    if gb >= 100.0 {
        format!("{gb:.0} GB")
    } else if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", kb as f64 / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_manager_is_a_closed_set() {
        assert_eq!(PackageManager::Apt.as_str(), "apt-get");
        assert_eq!(PackageManager::Pacman.as_str(), "pacman");
        assert_eq!(PackageManager::Dnf.as_str(), "dnf");
        assert_eq!(PackageManager::Unknown.as_str(), "unknown");
        assert_eq!(PackageManager::detect(), detect_package_manager());
        assert_eq!(
            format!("{}", PackageManager::Apt),
            PackageManager::Apt.as_str()
        );
    }

    #[test]
    fn command_exists_rejects_path_payloads() {
        assert!(!command_exists(""));
        assert!(!command_exists("/bin/sh"));
        assert!(!command_exists("sh\0id"));
    }

    #[test]
    fn command_exists_finds_sh() {
        assert!(command_exists("sh"));
    }

    #[test]
    fn command_exists_is_false_for_flatpak_on_empty_path() {
        assert!(!command_exists_on_path(
            "flatpak",
            "/var/empty-toolbox-no-bin"
        ));
        assert!(!command_exists_on_path("flatpak", ""));
    }

    #[test]
    fn command_output_does_not_run_shell_strings() {
        assert_eq!(command_output("sh;id", &[]), "Unknown");
        assert_eq!(command_output("/bin/echo", &["hi"]), "Unknown");
    }

    #[test]
    fn strip_ansi_removes_escape_sequences() {
        assert_eq!(
            strip_ansi("\u{1b}[0;32mhello\u{1b}[0m world"),
            "hello world"
        );
    }

    #[test]
    fn trim_release_value_strips_quotes() {
        assert_eq!(trim_release_value("\"Arch Linux\""), "Arch Linux");
    }

    #[test]
    fn compact_uptime_matches_glance_mock_shape() {
        assert_eq!(format_uptime(Some((2, 4, 12)), true), "2d 4h");
        assert_eq!(format_uptime(Some((0, 3, 12)), true), "3h");
        assert_eq!(format_uptime(Some((0, 0, 9)), true), "9m");
        assert_eq!(format_uptime(Some((2, 4, 12)), false), "2d 4h 12m");
        assert_eq!(format_uptime(None, true), "Unknown");
        assert_eq!(format_uptime_prose(Some((2, 4, 12))), "2 days, 4 hours");
        assert_eq!(format_uptime_prose(Some((1, 0, 0))), "1 day");
        assert_eq!(format_uptime_prose(Some((0, 1, 8))), "1 hour");
        assert_eq!(format_uptime_prose(Some((0, 0, 1))), "1 minute");
        assert_eq!(format_uptime_prose(None), "Unknown");
    }

    #[test]
    fn parse_desktop_entry_reads_name_exec_and_nodisplay() {
        let visible = parse_desktop_entry(
            "[Desktop Entry]\nName=Firefox Web Browser\nExec=/usr/lib/firefox/firefox %u\n",
        );
        assert_eq!(visible.name, "Firefox Web Browser");
        assert_eq!(visible.exec.as_deref(), Some("firefox"));
        assert!(!visible.no_display);

        let hidden = parse_desktop_entry(
            "[Desktop Entry]\nName=Helper\nExec=helper\nNoDisplay=true\n[Desktop Action X]\nName=Nope\n",
        );
        assert!(hidden.no_display);
        assert_eq!(hidden.name, "Helper");
    }

    #[test]
    fn application_desktop_paths_are_restricted() {
        assert!(is_application_desktop(Path::new(
            "/usr/share/applications/firefox.desktop"
        )));
        assert!(is_application_desktop(Path::new(
            "/usr/local/share/applications/custom.desktop"
        )));
        assert!(!is_application_desktop(Path::new(
            "/usr/share/doc/firefox.desktop"
        )));
        assert!(!is_application_desktop(Path::new(
            "/usr/share/applications/firefox.png"
        )));
        assert!(!is_application_desktop(Path::new(
            "/usr/share/applications/../../etc/passwd.desktop"
        )));
    }

    #[test]
    fn first_exec_token_uses_basename() {
        assert_eq!(
            first_exec_token("/usr/bin/telegram-desktop -- %u"),
            "telegram-desktop"
        );
        assert_eq!(first_exec_token("\"/opt/Foo Bar/app\" %f"), "app");
    }

    #[test]
    fn command_stdout_rejects_path_payloads() {
        assert!(command_stdout("/bin/echo", &["hi"]).is_err());
        assert!(command_stdout("sh;id", &[]).is_err());
    }

    #[test]
    fn split_flatpak_list_row_handles_tab_and_spaces() {
        assert_eq!(
            split_flatpak_list_row(
                "org.gimp.GIMP\tGNU Image Manipulation Program\tsystem",
                true
            ),
            ("org.gimp.GIMP", "GNU Image Manipulation Program", "system")
        );
        assert_eq!(
            split_flatpak_list_row("com.brave.Browser  Brave", false),
            ("com.brave.Browser", "Brave", "")
        );
    }

    #[test]
    fn flatpak_list_dedupes_and_tracks_system_scope() {
        let apps = parse_flatpak_list(
            "org.gimp.GIMP\tGIMP\tuser\n\
             org.gimp.GIMP\tGIMP\tsystem\n\
             com.spotify.Client\tSpotify\tuser\n\
             not-an-id\tx\tuser\n",
            true,
        );
        assert_eq!(apps.len(), 2);
        let gimp = apps.iter().find(|a| a.detail == "org.gimp.GIMP").unwrap();
        assert!(gimp.system_wide, "a system copy means removal needs root");
        let spotify = apps
            .iter()
            .find(|a| a.detail == "com.spotify.Client")
            .unwrap();
        assert!(!spotify.system_wide);
        assert_eq!(spotify.source, RemovableSource::Flatpak);
    }

    #[test]
    fn dpkg_search_handles_multiarch_multi_owner_and_diversions() {
        let owners = parse_dpkg_search(
            "firefox-esr: /usr/share/applications/firefox-esr.desktop\n\
             wine32:i386: /usr/share/applications/wine.desktop\n\
             libreoffice-common, libreoffice-core: \
             /usr/share/applications/libreoffice-startcenter.desktop\n\
             diversion by foo from: /usr/share/applications/bar.desktop\n\
             dpkg-query: no path found matching pattern /usr/share/applications/x.desktop\n",
        );
        let get = |p: &str| owners.get(Path::new(p)).map(String::as_str);
        assert_eq!(
            get("/usr/share/applications/firefox-esr.desktop"),
            Some("firefox-esr")
        );
        assert_eq!(get("/usr/share/applications/wine.desktop"), Some("wine32"));
        assert_eq!(
            get("/usr/share/applications/libreoffice-startcenter.desktop"),
            Some("libreoffice-common")
        );
        assert_eq!(get("/usr/share/applications/bar.desktop"), None);
        assert_eq!(owners.len(), 3);
    }

    #[test]
    fn pacman_owner_lines_parse() {
        let owners = parse_pacman_owners(
            "/usr/share/applications/vlc.desktop is owned by vlc 3.0.21-5\n\
             error: No package owns /usr/share/applications/x.desktop\n",
        );
        assert_eq!(
            owners
                .get(Path::new("/usr/share/applications/vlc.desktop"))
                .map(String::as_str),
            Some("vlc")
        );
        assert_eq!(owners.len(), 1);
    }

    #[test]
    fn desktop_visibility_honours_hidden_and_type() {
        let visible =
            |body: &str| parse_desktop_entry(&format!("[Desktop Entry]\n{body}")).is_visible_app();
        assert!(visible("Type=Application\nName=A\n"));
        assert!(visible("Name=A\n"));
        assert!(!visible("Type=Link\nName=A\n"));
        assert!(!visible("Name=A\nHidden=true\n"));
        assert!(!visible("Name=A\nNoDisplay=true\n"));
    }

    #[test]
    fn package_launcher_preference() {
        let candidate = |path: &str| DesktopCandidate {
            path: PathBuf::from(path),
            entry: DesktopEntry::default(),
        };
        let uxterm = candidate("/usr/share/applications/debian-uxterm.desktop");
        let xterm = candidate("/usr/share/applications/debian-xterm.desktop");
        let best = pick_desktop_for_package("xterm", &[&uxterm, &xterm]).unwrap();
        assert_eq!(best.path, xterm.path);

        let evince = candidate("/usr/share/applications/org.gnome.Evince.desktop");
        let other = candidate("/usr/share/applications/a-previewer.desktop");
        let best = pick_desktop_for_package("evince", &[&other, &evince]).unwrap();
        assert_eq!(best.path, evince.path);

        let first = candidate("/usr/share/applications/a.desktop");
        let second = candidate("/usr/share/applications/b.desktop");
        let best = pick_desktop_for_package("zzz", &[&first, &second]).unwrap();
        assert_eq!(best.path, first.path, "ties keep path order");
    }

    #[test]
    fn snap_scan_groups_by_snap_and_skips_hidden() {
        let dir = std::env::temp_dir().join(format!("toolbox-snap-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, body: &str| {
            fs::write(dir.join(name), format!("[Desktop Entry]\n{body}")).unwrap();
        };
        write(
            "firefox_firefox.desktop",
            "Name=Firefox Web Browser\nExec=firefox\n",
        );
        write("firefox_geckodriver.desktop", "Name=Gecko\n");
        write("snapd-helper_x.desktop", "Name=X\nNoDisplay=true\n");
        write("Bad_Name.desktop", "Name=Bad\n");
        let apps = scan_snap_apps(&dir);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].label, "Firefox Web Browser");
        assert_eq!(apps[0].detail, "firefox");
        assert_eq!(apps[0].source, RemovableSource::Snap);
    }

    /// Prints what the scanner finds on the machine running the tests.
    /// `cargo test scan_this_machine -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn scan_this_machine() {
        let started = std::time::Instant::now();
        let apps = scan_removable_apps(detect_package_manager()).expect("scan");
        for app in &apps {
            println!(
                "{:8} {:40} {}{}",
                app.source.label(),
                app.label,
                app.detail,
                if app.system_wide { " (system)" } else { "" }
            );
        }
        println!("{} apps in {:?}", apps.len(), started.elapsed());
    }

    #[test]
    fn scan_does_not_invoke_a_shell_string() {
        let src = include_str!("system.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap();
        assert!(!prod.contains("bash -c"));
        assert!(!prod.contains("sh -c"));
        assert!(prod.contains("scan_removable_apps"));
        assert!(prod.contains("dpkg-query"));
        assert!(prod.contains("rpm"));
        assert!(prod.contains("pacman"));
        assert!(prod.contains("dnf"));
    }
}
