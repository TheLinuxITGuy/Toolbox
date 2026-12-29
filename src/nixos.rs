//! NixOS support. Packages there are declared in a configuration instead of
//! being installed one by one, so Toolbox keeps its own small module,
//! `/etc/nixos/linux-toolbox.nix`, imports it from `configuration.nix` and
//! applies it with `nixos-rebuild`.
//!
//! The system is always built before it is activated. If that build fails, the
//! files are put back as they were. Everything that writes runs as root in the
//! `pkexec` helper; the UI only reads.

use std::collections::{BTreeSet, HashSet};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{env, fs, io, thread};

use crate::engine::{capture, check_status, home, run_quiet, say, write_atomic};

const CONFIG_DIR: &str = "/etc/nixos";
const MODULE: &str = "linux-toolbox.nix";
const BACKUP: &str = "configuration.nix.before-toolbox";
/// Catalog names starting with this switch on a NixOS module
/// (`programs.steam`) instead of adding a package.
const PROGRAMS: &str = "programs.";
/// Set by Toolbox itself when a Flatpak task needs it, never by the catalog.
const FLATPAK: &str = "services.flatpak";
const HEADER: &str = "\
# Written by TLIG Toolbox. It replaces this file when you install or remove
# apps, so put your own settings in configuration.nix instead.
{ pkgs, ... }:

{
";
/// What NixOS itself uses; `pkexec` may start the helper without it.
const NIX_PATH: &str = "nixpkgs=/nix/var/nix/profiles/per-user/root/channels/nixos:\
nixos-config=/etc/nixos/configuration.nix:/nix/var/nix/profiles/per-user/root/channels";

type Names = BTreeSet<String>;

// ---------------------------------------------------------------------------
// Read by the UI
// ---------------------------------------------------------------------------

/// Why Toolbox can't manage this system's packages, if it can't.
pub fn unmanageable() -> Option<&'static str> {
    unmanageable_in(Path::new(CONFIG_DIR))
}

fn unmanageable_in(dir: &Path) -> Option<&'static str> {
    if dir.join("flake.nix").exists() || dir.join("system.nix").exists() {
        Some(
            "This system is built from a flake or system.nix, which Toolbox can't edit. Flatpaks and cursors still work.",
        )
    } else if !dir.join("configuration.nix").exists() {
        Some(
            "There is no /etc/nixos/configuration.nix for Toolbox to add apps to. Flatpaks and cursors still work.",
        )
    } else {
        None
    }
}

/// What to tell the user when `pkexec` can't work: NixOS only gives it root
/// rights when the desktop or the configuration asks for that.
pub fn pkexec_hint() -> Option<&'static str> {
    (!Path::new("/run/wrappers/bin/pkexec").exists()).then_some(
        "⚠ pkexec isn't set up on this system. Add `security.polkit.enable = true;` and `security.polkit.enablePkexecWrapper = true;` to configuration.nix, run `sudo nixos-rebuild switch` and try again.",
    )
}

/// COSMIC's password prompt registers with polkit only when it starts, but a
/// rebuild that changes the installed packages restarts polkit. From then on no
/// app can ask for a password until the next login. Restarts the prompt if it is
/// older than polkit (cosmic-session starts it again) and waits until it is back.
/// Returns whether that was needed.
pub fn revive_password_prompt() -> bool {
    const PROMPT: [&str; 2] = ["--user", "cosmic-osd.scope"];
    let Some(prompt) = started(&PROMPT) else {
        return false; // not COSMIC
    };
    if started(&["polkit.service"]).is_none_or(|polkit| polkit < prompt) {
        return false;
    }
    if !run_quiet(&["systemctl", "--user", "kill", "cosmic-osd.scope"]) {
        return false;
    }
    for _ in 0..50 {
        thread::sleep(Duration::from_millis(100));
        if started(&PROMPT).is_some_and(|new| new > prompt) {
            // It is running, but needs a moment to register.
            thread::sleep(Duration::from_secs(1));
            break;
        }
    }
    true
}

/// When a running systemd unit was started, in microseconds since boot.
fn started(unit: &[&str]) -> Option<u64> {
    let show = [
        "systemctl",
        "show",
        "--value",
        "-p",
        "ActiveEnterTimestampMonotonic",
    ];
    capture(&[&show[..], unit].concat())?
        .trim()
        .parse()
        .ok()
        .filter(|t| *t > 0)
}

/// Packages and modules that Toolbox added, which it can therefore remove.
pub fn managed() -> HashSet<String> {
    fs::read_to_string(Path::new(CONFIG_DIR).join(MODULE))
        .ok()
        .and_then(|text| parse(&text))
        .unwrap_or_default()
        .into_iter()
        .collect()
}

/// Commands provided by the system configuration, Home Manager or a user
/// profile. Shows which apps are there without Toolbox having added them.
pub fn commands() -> HashSet<String> {
    let user = env::var("USER").unwrap_or_default();
    [
        PathBuf::from("/run/current-system/sw/bin"),
        Path::new("/etc/profiles/per-user").join(user).join("bin"),
        home().join(".nix-profile/bin"),
        home().join(".local/state/nix/profile/bin"),
    ]
    .iter()
    .filter_map(|dir| fs::read_dir(dir).ok())
    .flat_map(|entries| entries.flatten())
    .filter_map(|entry| entry.file_name().into_string().ok())
    .collect()
}

// ---------------------------------------------------------------------------
// Run by the privileged helper
// ---------------------------------------------------------------------------

pub fn install(names: &[&str]) -> Result<(), String> {
    if let Some(bad) = names.iter().find(|n| !valid_attr(n)) {
        return Err(format!("{bad:?} is not a nixpkgs package name"));
    }
    change(
        Path::new(CONFIG_DIR),
        |set| {
            set.extend(names.iter().map(|n| (*n).to_owned()));
            Ok(())
        },
        &mut rebuild,
    )
}

pub fn remove(names: &[&str]) -> Result<(), String> {
    change(
        Path::new(CONFIG_DIR),
        |set| {
            names.iter().try_for_each(|n| {
                set.remove(*n).then_some(()).ok_or_else(|| {
                    format!("Toolbox didn't add {n}; remove it from your own NixOS configuration")
                })
            })
        },
        &mut rebuild,
    )
}

pub fn enable_flatpak() -> Result<(), String> {
    change(
        Path::new(CONFIG_DIR),
        |set| {
            set.insert(FLATPAK.to_owned());
            Ok(())
        },
        &mut rebuild,
    )?;
    say("Log out and back in once so Flatpak apps show up in your app menu.");
    Ok(())
}

/// Updates the channel and rebuilds, going back to the old channel if the new
/// one doesn't build.
pub fn upgrade() -> Result<(), String> {
    if let Some(why) = unmanageable() {
        return Err(why.into());
    }
    run(&["nix-channel", "--update"], None)?;
    if let Err(e) = rebuild("build") {
        return Err(match run(&["nix-channel", "--rollback"], None) {
            Ok(()) => format!("the update doesn't build, so nothing was changed: {e}"),
            Err(undo) => {
                format!("the update doesn't build ({e}) and the channel wasn't put back: {undo}")
            }
        });
    }
    rebuild("switch")
}

/// Edits the set of names Toolbox manages, then builds and activates it.
/// `rebuild` gets `build` first and `switch` second.
fn change(
    dir: &Path,
    edit: impl FnOnce(&mut Names) -> Result<(), String>,
    rebuild: &mut dyn FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    if let Some(why) = unmanageable_in(dir) {
        return Err(why.into());
    }
    let module = dir.join(MODULE);
    let config = dir.join("configuration.nix");
    let read = |path: &Path| {
        fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
    };

    let old_module = if module.exists() {
        Some(read(&module)?)
    } else {
        None
    };
    let mut names = match &old_module {
        Some(text) => parse(text).ok_or_else(|| {
            format!(
                "{} was edited by hand and Toolbox won't overwrite it. Move your changes to configuration.nix and delete that file",
                module.display()
            )
        })?,
        None => Names::new(),
    };
    edit(&mut names)?;

    let old_config = read(&config)?;
    let new_config =
        if imports_module(&old_config) {
            None
        } else {
            let manual = format!(
                "Add ./{MODULE} to the imports in {} yourself, then try again",
                config.display()
            );
            if config.is_symlink() {
                return Err(format!("{} is a symlink. {manual}", config.display()));
            }
            Some(add_import(&old_config).ok_or_else(|| {
                format!("couldn't find one clear imports list to extend. {manual}")
            })?)
        };

    let write = |path: &Path, text: &str| {
        replace(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
    };
    let undo = || {
        // The import goes first: without its file nothing would evaluate.
        let config_back = match &new_config {
            Some(_) => write(&config, &old_config),
            None => Ok(()),
        };
        let module_back = match &old_module {
            Some(text) => write(&module, text),
            None => fs::remove_file(&module)
                .or_else(|e| {
                    if e.kind() == io::ErrorKind::NotFound {
                        Ok(())
                    } else {
                        Err(e)
                    }
                })
                .map_err(|e| format!("cannot remove {}: {e}", module.display())),
        };
        config_back.and(module_back)
    };

    let built = write(&module, &render(&names))
        .and_then(|()| {
            let Some(text) = &new_config else {
                return Ok(());
            };
            let backup = dir.join(BACKUP);
            if !backup.exists() {
                fs::copy(&config, &backup)
                    .map_err(|e| format!("cannot write {}: {e}", backup.display()))?;
            }
            write(&config, text)?;
            say(&format!(
                "Added ./{MODULE} to the imports in {} (the original is in {BACKUP})",
                config.display()
            ));
            Ok(())
        })
        .and_then(|()| rebuild("build"));
    if let Err(e) = built {
        return Err(match undo() {
            Ok(()) => format!("{e}. Your configuration was put back as it was"),
            Err(u) => format!("{e}. Putting your configuration back also failed: {u}"),
        });
    }
    // From here on the system may already be running the new configuration, so
    // the files stay even when a service fails to restart.
    rebuild("switch")
}

fn rebuild(action: &str) -> Result<(), String> {
    // `build` leaves a `result` link in the current directory.
    let dir = PathBuf::from(format!("/run/linux-toolbox-{}", std::process::id()));
    fs::create_dir(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let result = run(&["nixos-rebuild", action], Some(&dir));
    let _ = fs::remove_dir_all(&dir);
    result
}

fn run(argv: &[&str], dir: Option<&Path>) -> Result<(), String> {
    say(&format!("# {}", argv.join(" ")));
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]).stdin(Stdio::null());
    if env::var_os("NIX_PATH").is_none_or(|v| v.is_empty()) {
        cmd.env("NIX_PATH", NIX_PATH);
    }
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    check_status(argv[0], cmd.status())
}

/// Replaces a file in one step, keeping the permissions it had.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    let mode = fs::metadata(path).map(|m| m.permissions()).ok();
    write_atomic(path, text)?;
    match mode {
        Some(mode) => fs::set_permissions(path, mode),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// Cleanup: old generations and the Nix store
// ---------------------------------------------------------------------------

const PROFILE: &str = "/nix/var/nix/profiles/system";
/// How many of the newest generations are always kept to roll back to.
const KEEP: usize = 5;

#[derive(Debug, PartialEq, Eq)]
struct Generation {
    number: u64,
    /// The `system-N-link` itself.
    link: PathBuf,
    /// The system in the Nix store it points to.
    system: PathBuf,
}

/// Generations that can go: not among the newest, not running, not booted, and
/// not the default for the next boot.
fn removable_generations() -> Vec<Generation> {
    let in_use: Vec<PathBuf> = [PROFILE, "/run/current-system", "/run/booted-system"]
        .iter()
        .filter_map(|p| fs::canonicalize(p).ok())
        .collect();
    removable(generations(Path::new(PROFILE)), &in_use)
}

fn generations(profile: &Path) -> Vec<Generation> {
    let (Some(dir), Some(name)) = (profile.parent(), profile.file_name()) else {
        return Vec::new();
    };
    let prefix = format!("{}-", name.to_string_lossy());
    let mut all: Vec<Generation> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let number = name.strip_prefix(&prefix)?.strip_suffix("-link")?;
            Some(Generation {
                number: number.parse().ok()?,
                system: fs::read_link(entry.path()).ok()?,
                link: entry.path(),
            })
        })
        .collect();
    all.sort_by_key(|g| g.number);
    all
}

fn removable(mut all: Vec<Generation>, in_use: &[PathBuf]) -> Vec<Generation> {
    all.truncate(all.len().saturating_sub(KEEP));
    all.retain(|g| !in_use.contains(&g.system));
    all
}

/// Space that only old generations take up, and which ones they are.
pub fn old_generations() -> (Option<u64>, String) {
    let old = removable_generations();
    let (Some(first), Some(last)) = (old.first(), old.last()) else {
        let detail = format!("Nothing to delete. The newest {KEEP} are kept to roll back to.");
        return (Some(0), detail);
    };
    let which = if first.number == last.number {
        format!("Deletes generation {}", first.number)
    } else {
        format!(
            "Deletes {} generations between {} and {}",
            old.len(),
            first.number,
            last.number
        )
    };
    let detail = format!(
        "{which}. The newest {KEEP} and the running one stay, so you can still roll back. Also clears unused Nix packages."
    );
    (only_used_by(&old), detail)
}

fn only_used_by(old: &[Generation]) -> Option<u64> {
    let roots = capture(&["nix-store", "--gc", "--print-roots"])?;
    let kept: BTreeSet<&str> = roots
        .lines()
        .filter_map(|l| l.rsplit_once(" -> "))
        .filter(|(root, _)| {
            let root = Path::new(root.trim_matches('"'));
            !old.iter().any(|g| g.link == root)
        })
        .map(|(_, path)| path)
        .collect();
    let old: BTreeSet<&str> = old.iter().filter_map(|g| g.system.to_str()).collect();
    let kept = nix_store(&["--query", "--requisites"], kept)?;
    let old = nix_store(&["--query", "--requisites"], old)?;
    let kept: HashSet<&str> = kept.lines().collect();
    store_size(old.lines().filter(|p| !kept.contains(p)))
}

/// Space taken up by store paths that nothing refers to.
pub fn unused_packages() -> (Option<u64>, String) {
    let dead = capture(&["nix-store", "--gc", "--print-dead"]);
    let bytes = dead.and_then(|dead| {
        let dead: BTreeSet<&str> = dead.lines().filter(|l| l.starts_with('/')).collect();
        // Interrupted builds leave paths behind that Nix has no size for.
        let check = ["--check-validity", "--print-invalid"];
        let invalid = nix_store(&check, dead.clone())?;
        let invalid: HashSet<&str> = invalid.lines().collect();
        store_size(dead.into_iter().filter(|p| !invalid.contains(p)))
    });
    let detail = "Left behind by updates and removed apps. No generation or profile uses them.";
    (bytes, detail.into())
}

fn store_size<'a>(paths: impl Iterator<Item = &'a str>) -> Option<u64> {
    let paths: BTreeSet<&str> = paths.collect();
    if paths.is_empty() {
        return Some(0);
    }
    let sizes = nix_store(&["--query", "--size"], paths)?;
    sizes.lines().map(|l| l.trim().parse::<u64>().ok()).sum()
}

/// Asks `nix-store`, split up so the command line never gets too long.
fn nix_store(question: &[&str], paths: BTreeSet<&str>) -> Option<String> {
    let paths: Vec<&str> = paths.into_iter().collect();
    paths
        .chunks(5000)
        .map(|chunk| capture(&[&["nix-store"], question, chunk].concat()))
        .collect()
}

/// Run by the privileged helper.
pub fn delete_old_generations() -> Result<(), String> {
    let old = removable_generations();
    if old.is_empty() {
        say("There are no old generations to delete.");
        return Ok(());
    }
    let base = ["nix-env", "--profile", PROFILE, "--delete-generations"];
    let numbers: Vec<String> = old.iter().map(|g| g.number.to_string()).collect();
    let numbers: Vec<&str> = numbers.iter().map(String::as_str).collect();
    // Before anything leaves the store: the boot menu must not offer a
    // generation whose files are gone.
    let switch = format!("{PROFILE}/bin/switch-to-configuration");
    let deleted =
        run(&[&base[..], &numbers].concat(), None).and_then(|()| run(&[&switch, "boot"], None));
    if let Err(e) = deleted {
        restore(&old).map_err(|io| format!("{e}; restoring the generations failed too: {io}"))?;
        return Err(format!("no generation was deleted: {e}"));
    }
    collect_garbage()
}

/// Puts back generations whose files are all still in the store.
fn restore(old: &[Generation]) -> io::Result<()> {
    for g in old {
        match symlink(&g.system, &g.link) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Run by the privileged helper.
pub fn collect_garbage() -> Result<(), String> {
    run(&["nix-collect-garbage"], None)
}

// ---------------------------------------------------------------------------
// The module Toolbox writes
// ---------------------------------------------------------------------------

/// A nixpkgs attribute such as `vlc`, `kdePackages.kate` or `programs.steam`.
fn valid_attr(name: &str) -> bool {
    name.split('.').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_+-".contains(&b))
    }) && !name.starts_with("services.")
        && name.strip_prefix(PROGRAMS).is_none_or(|p| !p.contains('.'))
}

/// Quotes the parts of an attribute path that Nix wouldn't read as a name.
fn quoted(name: &str) -> String {
    const KEYWORDS: [&str; 10] = [
        "assert", "else", "if", "in", "inherit", "let", "or", "rec", "then", "with",
    ];
    let part = |p: &str| {
        let plain = p.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && !p.contains('+')
            && !KEYWORDS.contains(&p);
        if plain {
            p.to_owned()
        } else {
            format!("\"{p}\"")
        }
    };
    name.split('.').map(part).collect::<Vec<_>>().join(".")
}

fn is_option(name: &str) -> bool {
    name == FLATPAK || name.starts_with(PROGRAMS)
}

fn render(names: &Names) -> String {
    let mut out = String::from(HEADER);
    out.push_str("  environment.systemPackages = [\n");
    for name in names.iter().filter(|n| !is_option(n)) {
        out.push_str(&format!("    pkgs.{}\n", quoted(name)));
    }
    out.push_str("  ];\n");
    for name in names.iter().filter(|n| is_option(n)) {
        out.push_str(&format!("  {}.enable = true;\n", quoted(name)));
    }
    out.push_str("}\n");
    out
}

/// Reads back what `render` wrote; `None` if anything else is in there.
fn parse(text: &str) -> Option<Names> {
    let names: Names = text
        .lines()
        .map(str::trim)
        .filter_map(|l| {
            l.strip_prefix("pkgs.")
                .or_else(|| l.strip_suffix(".enable = true;"))
        })
        .map(|n| n.replace('"', ""))
        .collect();
    let known = names.iter().all(|n| n == FLATPAK || valid_attr(n));
    (known && render(&names) == text).then_some(names)
}

// ---------------------------------------------------------------------------
// The import line in configuration.nix
// ---------------------------------------------------------------------------

fn imports_module(config: &str) -> bool {
    String::from_utf8_lossy(&code_only(config)).contains(MODULE)
}

/// Adds the module to the end of the top-level `imports` list. Returns `None`
/// unless there is exactly one such list, rather than guess.
fn add_import(config: &str) -> Option<String> {
    let code = code_only(config);
    let is_name = |b: u8| b.is_ascii_alphanumeric() || b"_'-.".contains(&b);
    let skip_space = |mut i: usize| {
        while code.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        i
    };
    let (mut depth, mut open, mut i) = (0usize, Vec::new(), 0);
    while i < code.len() {
        match code[i] {
            b'{' | b'[' | b'(' => depth += 1,
            b'}' | b']' | b')' => depth = depth.checked_sub(1)?,
            b if is_name(b) => {
                let start = i;
                while code.get(i).is_some_and(|b| is_name(*b)) {
                    i += 1;
                }
                if depth == 1 && &code[start..i] == b"imports" {
                    let equals = skip_space(i);
                    let list = skip_space(equals + 1);
                    if code.get(equals) == Some(&b'=') && code.get(list) == Some(&b'[') {
                        open.push(list);
                    }
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    let [open] = open[..] else { return None };
    let mut depth = 0usize;
    let close = (open..code.len()).find(|&i| {
        match code[i] {
            b'{' | b'[' | b'(' => depth += 1,
            b'}' | b']' | b')' => depth -= 1,
            _ => {}
        }
        depth == 0
    })?;

    let line = config[..close].rfind('\n').map_or(0, |n| n + 1);
    let indent = &config[line..close];
    let (at, entry) = if line > open && indent.trim().is_empty() {
        (line, format!("{indent}  ./{MODULE}\n"))
    } else {
        (close, format!(" ./{MODULE} "))
    };
    Some(format!("{}{entry}{}", &config[..at], &config[at..]))
}

/// The same text with comments and strings blanked out, so that offsets still
/// match and brackets or names inside them can't be mistaken for code.
fn code_only(text: &str) -> Vec<u8> {
    let mut code = text.as_bytes().to_vec();
    skip_code(text.as_bytes(), 0, false, &mut |from, to, first| {
        code[from..to].fill(b' ');
        code[from] = first;
    });
    code
}

/// Walks over Nix code from `i` and calls `blank(from, to, first)` for each
/// comment and string; `first` keeps a string visible as a value. Inside `${ }`
/// it stops after the closing brace. Returns where it stopped.
fn skip_code(
    s: &[u8],
    mut i: usize,
    interpolation: bool,
    blank: &mut dyn FnMut(usize, usize, u8),
) -> usize {
    let mut depth = 0usize;
    while i < s.len() {
        let rest = &s[i..];
        if rest[0] == b'#' {
            let end = rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
            blank(i, i + end, b' ');
            i += end;
        } else if rest.starts_with(b"/*") {
            let end = rest
                .windows(2)
                .skip(2)
                .position(|w| w == b"*/")
                .map_or(rest.len(), |p| p + 4);
            blank(i, i + end, b' ');
            i += end;
        } else if rest[0] == b'"' || rest.starts_with(b"''") {
            let end = skip_string(s, i, rest[0] == b'"');
            blank(i, end, b'"');
            i = end;
        } else if rest[0].is_ascii_alphabetic() || rest[0] == b'_' {
            // Names may contain quotes: foldl'
            while s
                .get(i)
                .is_some_and(|b| b.is_ascii_alphanumeric() || b"_'-".contains(b))
            {
                i += 1;
            }
        } else {
            if rest[0] == b'{' {
                depth += 1;
            } else if rest[0] == b'}' {
                if interpolation && depth == 0 {
                    return i + 1;
                }
                depth = depth.saturating_sub(1);
            }
            i += 1;
        }
    }
    i.min(s.len())
}

/// Returns the end of the string that starts at `i`: `"..."` or `''...''`.
fn skip_string(s: &[u8], mut i: usize, double: bool) -> usize {
    i += if double { 1 } else { 2 };
    while i < s.len() {
        let rest = &s[i..];
        if rest.starts_with(b"${") {
            i = skip_code(s, i + 2, true, &mut |_, _, _| {});
        } else if double {
            match rest[0] {
                b'"' => return i + 1,
                b'\\' => i += 2,
                _ => i += 1,
            }
        } else if rest.starts_with(b"'''") || rest.starts_with(b"''$") {
            i += 3;
        } else if rest.starts_with(b"''\\") {
            i += 4;
        } else if rest.starts_with(b"''") {
            return i + 2;
        } else {
            i += 1;
        }
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What nixos-generate-config writes, with traps around the real list.
    const CONFIG: &str = r#"# imports = [ ./fake.nix ];
{ config, pkgs, ... }:

let
  text = ''
    imports = [ ${"]"} ''${x} ];
  '';
  noise = foldl' f { } [ "imports = [" ];
in
{
  imports =
    [ # Include the results of the hardware scan. ]
      ./hardware-configuration.nix
    ];
  home-manager.users.me = { imports = [ ./home.nix ]; };
  networking.hostName = "café"; /* imports = [ ]; */
}
"#;

    fn names(list: &[&str]) -> Names {
        list.iter().map(|n| (*n).to_owned()).collect()
    }

    fn config_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("toolbox-nixos-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("configuration.nix"), CONFIG).unwrap();
        dir
    }

    fn add(name: &'static str) -> impl FnOnce(&mut Names) -> Result<(), String> {
        move |set| {
            set.insert(name.into());
            Ok(())
        }
    }

    #[test]
    #[ignore = "needs a COSMIC session where polkit was restarted"]
    fn password_prompt_is_revived() {
        assert!(revive_password_prompt());
        assert!(!revive_password_prompt());
    }

    #[test]
    fn module_round_trips() {
        let set = names(&[
            "vlc",
            "kdePackages.kate",
            "7zz",
            "with",
            "programs.steam",
            FLATPAK,
        ]);
        let text = render(&set);
        assert!(text.contains("    pkgs.kdePackages.kate\n"));
        assert!(text.contains("    pkgs.\"7zz\"\n"));
        assert!(text.contains("    pkgs.\"with\"\n"));
        assert!(text.contains("  programs.steam.enable = true;\n"));
        assert!(text.contains("  services.flatpak.enable = true;\n"));
        assert_eq!(parse(&text), Some(set));
        assert_eq!(parse(&render(&Names::new())), Some(Names::new()));
        assert_eq!(parse(&text.replace("pkgs.vlc", "pkgs.vlc # mine")), None);
    }

    #[test]
    fn generations_in_use_are_kept() {
        let dir = config_dir("generations");
        for n in 1..=12 {
            let link = dir.join(format!("system-{n}-link"));
            symlink(format!("/nix/store/{n}"), link).unwrap();
        }
        symlink("system-12-link", dir.join("system")).unwrap();
        symlink("/nix/store/x", dir.join("system-profiles")).unwrap();
        let numbers = |in_use: &[&str]| -> Vec<u64> {
            let in_use: Vec<PathBuf> = in_use.iter().map(PathBuf::from).collect();
            removable(generations(&dir.join("system")), &in_use)
                .iter()
                .map(|g| g.number)
                .collect()
        };
        assert_eq!(numbers(&["/nix/store/12"]), [1, 2, 3, 4, 5, 6, 7]);
        // Rolled back to 3 and booted from 1.
        assert_eq!(numbers(&["/nix/store/3", "/nix/store/1"]), [2, 4, 5, 6, 7]);
        let all = generations(&dir.join("system"));
        for g in &all[..8] {
            fs::remove_file(&g.link).unwrap();
        }
        assert!(numbers(&[]).is_empty());
        restore(&all).unwrap();
        assert_eq!(generations(&dir.join("system")), all);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_package_names_are_accepted() {
        for ok in ["vlc", "kdePackages.kate", "7zz", "programs.steam"] {
            assert!(valid_attr(ok), "{ok}");
        }
        for bad in [
            "",
            "a..b",
            "libstdc++6:i386",
            "x@y",
            "services.openssh",
            "programs.steam.package",
        ] {
            assert!(!valid_attr(bad), "{bad}");
        }
    }

    #[test]
    fn import_is_added_to_the_right_list() {
        assert!(!imports_module(CONFIG));
        let new = add_import(CONFIG).unwrap();
        assert_eq!(
            new,
            CONFIG.replace(
                "      ./hardware-configuration.nix\n",
                "      ./hardware-configuration.nix\n      ./linux-toolbox.nix\n"
            )
        );
        assert!(imports_module(&new));
        assert_eq!(
            add_import("{ imports = [ ./a.nix ]; }").unwrap(),
            "{ imports = [ ./a.nix  ./linux-toolbox.nix ]; }"
        );
        assert!(!imports_module("{ } # ./linux-toolbox.nix"));
    }

    #[test]
    fn unclear_imports_are_left_alone() {
        for text in [
            "{ }",
            "{ imports = map f [ ./a.nix ]; }",
            "let a = { imports = [ ]; }; in { imports = [ ]; }",
            "{ imports = [ ./a.nix",
        ] {
            assert_eq!(add_import(text), None, "{text}");
        }
    }

    #[test]
    fn failed_build_restores_the_configuration() {
        let dir = config_dir("undo");
        let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
        let err = change(&dir, add("nope"), &mut |_| Err("boom".into())).unwrap_err();
        assert!(err.starts_with("boom"), "{err}");
        assert_eq!(read("configuration.nix").as_deref(), Some(CONFIG));
        assert_eq!(read(MODULE), None);

        let mut steps = Vec::new();
        change(&dir, add("vlc"), &mut |a| {
            steps.push(a.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(steps, ["build", "switch"]);
        assert_eq!(read(BACKUP).as_deref(), Some(CONFIG));
        let good = read(MODULE).unwrap();
        assert_eq!(parse(&good), Some(names(&["vlc"])));

        // A later failure goes back to the last good state, import included.
        change(&dir, add("nope"), &mut |_| Err("boom".into())).unwrap_err();
        assert_eq!(read(MODULE), Some(good));
        assert!(imports_module(&read("configuration.nix").unwrap()));

        // Once built, the files describe the running system and stay.
        let mut switch_fails = |a: &str| (a == "build").then_some(()).ok_or("unit failed".into());
        change(&dir, add("mpv"), &mut switch_fails).unwrap_err();
        assert_eq!(parse(&read(MODULE).unwrap()), Some(names(&["mpv", "vlc"])));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn flakes_and_hand_edits_are_refused() {
        let dir = config_dir("refuse");
        let mut never = |_: &str| -> Result<(), String> { panic!("must not rebuild") };
        fs::write(dir.join(MODULE), "{ }").unwrap();
        let err = change(&dir, add("vlc"), &mut never).unwrap_err();
        assert!(err.contains("edited by hand"), "{err}");
        fs::remove_file(dir.join(MODULE)).unwrap();
        fs::write(dir.join("flake.nix"), "{ }").unwrap();
        let err = change(&dir, add("vlc"), &mut never).unwrap_err();
        assert!(err.contains("flake"), "{err}");
        assert_eq!(
            fs::read_to_string(dir.join("configuration.nix")).unwrap(),
            CONFIG
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
