//! The Cleanup tab: finds out how much space can be freed, and frees it.
//!
//! `scan` runs as the user and never changes anything. `run` runs as root in
//! the `pkexec` helper; it takes no names or paths from the UI and works out
//! for itself what is safe to delete.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::{Duration, SystemTime};
use std::{collections::HashSet, fs, io, os::unix::fs::MetadataExt, thread};

use crate::engine::{Event, Family, FlatpakScope, Waker, capture, run_root};
use crate::nixos;

const LOG_DAYS: u64 = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cleanup {
    PackageCache,
    FlatpakRuntimes,
    Logs,
    NixGenerations,
    NixStore,
}

impl Cleanup {
    pub const ALL: [Self; 5] = [
        Self::PackageCache,
        Self::FlatpakRuntimes,
        Self::Logs,
        Self::NixGenerations,
        Self::NixStore,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PackageCache => "Package downloads",
            Self::FlatpakRuntimes => "Unused Flatpak runtimes",
            Self::Logs => "Old system logs",
            Self::NixGenerations => "Old NixOS generations",
            Self::NixStore => "Unused Nix packages",
        }
    }

    /// What the privileged helper is asked to do.
    pub fn verb(self) -> &'static str {
        match self {
            Self::PackageCache => "clean-packages",
            Self::FlatpakRuntimes => "clean-flatpak",
            Self::Logs => "clean-logs",
            Self::NixGenerations => "clean-generations",
            Self::NixStore => "clean-store",
        }
    }

    pub fn from_verb(verb: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.verb() == verb)
    }

    fn applies_to(self, fam: Option<Family>) -> bool {
        match self {
            Self::PackageCache => fam.is_some_and(|f| f != Family::NixOS),
            Self::FlatpakRuntimes | Self::Logs => true,
            Self::NixGenerations | Self::NixStore => fam == Some(Family::NixOS),
        }
    }
}

/// One row of the tab.
#[derive(Debug)]
pub struct Item {
    pub kind: Cleanup,
    /// `None` when only root can tell.
    pub bytes: Option<u64>,
    pub detail: String,
}

impl Item {
    pub fn is_clean(&self) -> bool {
        self.bytes == Some(0)
    }
}

/// `id` comes back with the result, so that outdated ones can be ignored.
pub fn spawn_scan(
    id: u64,
    fam: Option<Family>,
    scope: FlatpakScope,
    tx: Sender<Event>,
    wake: Waker,
) {
    thread::spawn(move || {
        if tx.send(Event::Cleanup(id, scan(fam, scope))).is_ok() {
            wake();
        }
    });
}

fn scan(fam: Option<Family>, scope: FlatpakScope) -> Vec<Item> {
    Cleanup::ALL
        .into_iter()
        .filter(|c| c.applies_to(fam))
        .filter_map(|kind| {
            let (bytes, detail) = match kind {
                Cleanup::PackageCache => package_cache(fam?),
                Cleanup::FlatpakRuntimes => flatpak_runtimes(scope)?,
                Cleanup::Logs => old_logs(),
                Cleanup::NixGenerations => nixos::old_generations(),
                Cleanup::NixStore => nixos::unused_packages(),
            };
            Some(Item {
                kind,
                bytes,
                detail,
            })
        })
        .collect()
}

/// Called by the privileged helper.
pub fn run(kind: Cleanup, fam: Family) -> Result<(), String> {
    match kind {
        Cleanup::PackageCache => run_root(package_cache_argv(fam, is_image_based())?),
        Cleanup::FlatpakRuntimes => run_root(&flatpak_argv(FlatpakScope::System)),
        Cleanup::Logs => run_root(&["journalctl", &format!("--vacuum-time={LOG_DAYS}d")]),
        Cleanup::NixGenerations if fam == Family::NixOS => nixos::delete_old_generations(),
        Cleanup::NixStore if fam == Family::NixOS => nixos::collect_garbage(),
        Cleanup::NixGenerations | Cleanup::NixStore => Err("this is only for NixOS".into()),
    }
}

pub fn flatpak_argv(scope: FlatpakScope) -> [&'static str; 6] {
    let scope = scope_flag(scope);
    [
        "flatpak",
        "uninstall",
        "--unused",
        scope,
        "-y",
        "--noninteractive",
    ]
}

fn scope_flag(scope: FlatpakScope) -> &'static str {
    match scope {
        FlatpakScope::System => "--system",
        FlatpakScope::User => "--user",
    }
}

fn is_image_based() -> bool {
    Path::new("/run/ostree-booted").exists()
}

/// Only downloads are deleted; everything installed stays.
fn package_cache_argv(fam: Family, image_based: bool) -> Result<&'static [&'static str], String> {
    Ok(match fam {
        // Keeps the downloads of the installed versions.
        Family::Arch => &["pacman", "-Sc", "--noconfirm"],
        Family::Debian => &["apt-get", "clean", "-o", "DPkg::Lock::Timeout=120"],
        Family::Fedora if image_based => &["rpm-ostree", "cleanup", "--repomd"],
        Family::Fedora => &["dnf", "clean", "packages"],
        Family::NixOS => return Err("NixOS has no package cache".into()),
    })
}

// ---------------------------------------------------------------------------
// Measuring
// ---------------------------------------------------------------------------

fn package_cache(fam: Family) -> (Option<u64>, String) {
    let ends_with = |ext: &'static str| move |name: &str, _: &fs::Metadata| name.ends_with(ext);
    match fam {
        Family::Arch => {
            let bytes = capture(&["pacman", "-Q"]).and_then(|list| {
                let installed: HashSet<String> =
                    list.lines().map(|l| l.replacen(' ', "-", 1)).collect();
                let old = |name: &str, _: &fs::Metadata| {
                    cached_package(name).is_some_and(|p| !installed.contains(p))
                };
                disk_usage(Path::new("/var/cache/pacman/pkg"), &old)
            });
            (
                bytes,
                "Old versions and removed packages. Installed versions are kept, so you can reinstall them offline.".into(),
            )
        }
        Family::Debian => (
            disk_usage(Path::new("/var/cache/apt/archives"), &ends_with(".deb")),
            "Installers that apt has already used. They are downloaded again if ever needed."
                .into(),
        ),
        Family::Fedora if is_image_based() => (
            disk_usage(Path::new("/var/cache/rpm-ostree/repomd"), &|_, _| true),
            "Downloaded package lists. Your deployments are kept.".into(),
        ),
        Family::Fedora => {
            let sizes = ["/var/cache/libdnf5", "/var/cache/dnf"]
                .map(|dir| disk_usage(Path::new(dir), &ends_with(".rpm")));
            (
                sizes.into_iter().sum(),
                "Installers that dnf has already used. They are downloaded again if ever needed."
                    .into(),
            )
        }
        Family::NixOS => (Some(0), String::new()),
    }
}

/// `name-version-release` of a file in pacman's cache.
fn cached_package(file: &str) -> Option<&str> {
    let (package, rest) = file.split_once(".pkg.tar")?;
    if rest.ends_with(".sig") {
        return None;
    }
    package.rsplit_once('-').map(|(p, _arch)| p)
}

/// `None` if Flatpak isn't installed.
fn flatpak_runtimes(scope: FlatpakScope) -> Option<(Option<u64>, String)> {
    let scope = scope_flag(scope);
    // Without a terminal Flatpak lists what it would remove, answers its own
    // question with "no" and exits with an error.
    let out = Command::new("flatpak")
        .args(["uninstall", "--unused", scope])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let unused = unused_runtimes(&String::from_utf8_lossy(&out.stdout));
    let bytes = unused
        .iter()
        .map(|r| {
            capture(&["flatpak", "info", scope, "--show-size", r])?
                .trim()
                .parse::<u64>()
                .ok()
        })
        .sum();
    let detail = if unused.is_empty() {
        "Shared parts that no installed Flatpak uses any more.".into()
    } else {
        let names: Vec<&str> = unused.iter().filter_map(|r| r.split("//").next()).collect();
        format!("No installed Flatpak uses these: {}", names.join(", "))
    };
    Some((bytes, detail))
}

/// Reads rows like ` 1.\t   \torg.gnome.Platform\t50\tr` as `name//branch`.
fn unused_runtimes(preview: &str) -> Vec<String> {
    preview
        .lines()
        .filter_map(|line| {
            let mut cols = line.split('\t').map(str::trim);
            cols.next()?.strip_suffix('.')?.parse::<u32>().ok()?;
            let mut cols = cols.filter(|c| !c.is_empty());
            Some(format!("{}//{}", cols.next()?, cols.next()?))
        })
        .collect()
}

fn old_logs() -> (Option<u64>, String) {
    let limit = SystemTime::now() - Duration::from_secs(LOG_DAYS * 24 * 60 * 60);
    // journald only deletes archived files, which have an @ in their name.
    let old = |name: &str, meta: &fs::Metadata| {
        name.contains('@') && meta.modified().is_ok_and(|t| t < limit)
    };
    (
        disk_usage(Path::new("/var/log/journal"), &old),
        format!("Log files older than {LOG_DAYS} days."),
    )
}

/// Space used by the files below `dir` that `wanted` picks; symlinks are not
/// followed. `None` if a folder can't be read, 0 if `dir` doesn't exist.
fn disk_usage(dir: &Path, wanted: &dyn Fn(&str, &fs::Metadata) -> bool) -> Option<u64> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(0),
        Err(_) => return None,
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.path().symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            total += disk_usage(&entry.path(), wanted)?;
        } else if meta.is_file() && wanted(&entry.file_name().to_string_lossy(), &meta) {
            total += meta.blocks() * 512;
        }
    }
    Some(total)
}

/// 1234567890 → "1.2 GB", in the units file managers use.
pub fn human(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => format!("{} kB", bytes.div_ceil(1000)),
        1_000_000..1_000_000_000 => format!("{:.0} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbs_round_trip() {
        for kind in Cleanup::ALL {
            assert_eq!(Cleanup::from_verb(kind.verb()), Some(kind));
        }
        assert_eq!(Cleanup::from_verb("install"), None);
    }

    #[test]
    fn rows_fit_the_distro() {
        let rows = |fam| Cleanup::ALL.into_iter().filter(move |c| c.applies_to(fam));
        assert!(!rows(Some(Family::NixOS)).any(|c| c == Cleanup::PackageCache));
        assert!(!rows(Some(Family::Arch)).any(|c| c == Cleanup::NixStore));
        assert!(rows(None).eq([Cleanup::FlatpakRuntimes, Cleanup::Logs]));
        assert!(package_cache_argv(Family::NixOS, false).is_err());
        assert_eq!(
            package_cache_argv(Family::Fedora, true).unwrap()[0],
            "rpm-ostree"
        );
    }

    #[test]
    fn pacman_cache_names() {
        assert_eq!(
            cached_package("gcc-libs-1:15.1.1-2-x86_64.pkg.tar.zst"),
            Some("gcc-libs-1:15.1.1-2")
        );
        assert_eq!(cached_package("vlc-3.0-1-x86_64.pkg.tar.zst.sig"), None);
        assert_eq!(cached_package("download-abc"), None);
    }

    #[test]
    fn flatpak_preview() {
        let text = "\n\n 1.\t   \torg.gnome.Platform\t50\tr\n 2.\t   \torg.x.Codecs\t25.08-extra\tr\n\nProceed with these changes to the user installation? [Y/n]: n\n";
        assert_eq!(
            unused_runtimes(text),
            ["org.gnome.Platform//50", "org.x.Codecs//25.08-extra"]
        );
        assert!(unused_runtimes("Nothing unused to uninstall\n").is_empty());
    }

    #[test]
    fn measures_only_wanted_files() {
        let dir = std::env::temp_dir().join(format!("toolbox-cleanup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        assert_eq!(disk_usage(&dir.join("missing"), &|_, _| true), Some(0));
        fs::write(dir.join("sub/a.deb"), vec![1; 20_000]).unwrap();
        fs::write(dir.join("lock"), vec![1; 90_000]).unwrap();
        std::os::unix::fs::symlink("/", dir.join("sub/root.deb")).unwrap();
        let debs = disk_usage(&dir, &|n, _| n.ends_with(".deb")).unwrap();
        assert!((20_000..60_000).contains(&debs), "{debs}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore = "prints what the Cleanup tab would offer on this computer"]
    fn scan_this_computer() {
        for scope in [FlatpakScope::System, FlatpakScope::User] {
            for item in scan(Family::detect(), scope) {
                println!(
                    "SCAN {scope:?} {} {:?} {}",
                    item.kind.verb(),
                    item.bytes,
                    item.detail
                );
            }
        }
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(human(0), "0 kB");
        assert_eq!(human(43_712_512), "44 MB");
        assert_eq!(human(4_150_000_000), "4.2 GB");
    }
}
