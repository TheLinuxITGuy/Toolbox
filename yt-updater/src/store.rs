//! Everything kept on disk: your settings, templates, the queue and backups.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::plan::{Change, Job, Mode, Rule};

pub const APP_ID: &str = "tlig-yt-updater";

pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(fallback))
}

pub fn config_dir() -> PathBuf {
    // Tests must never touch your real settings.
    if cfg!(test) {
        return env::temp_dir().join(format!("{APP_ID}-test-{}", std::process::id()));
    }
    xdg_dir("XDG_CONFIG_HOME", ".config").join(APP_ID)
}

/// Writes a private file so a crash can't leave half of it behind.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&tmp)?.write_all(text.as_bytes())?;
    fs::rename(&tmp, path)
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    serde_json::to_string_pretty(value)
        .map_err(io::Error::from)
        .and_then(|text| write_atomic(path, &text))
        .map_err(|e| format!("Could not save {}: {e}", path.display()))
}

/// The default when the file does not exist; an error when it is damaged.
fn read_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T, String> {
    match fs::read_to_string(path) {
        Ok(text) => {
            serde_json::from_str(&text).map_err(|e| format!("{} is damaged: {e}", path.display()))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("Could not read {}: {e}", path.display())),
    }
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
pub struct Template {
    pub name: String,
    pub description: String,
    pub comment: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Saved {
    pub mode: Mode,
    pub rules: Vec<Rule>,
    pub comments: bool,
    pub new_description: String,
    pub new_comment: String,
    pub add_description: String,
    pub add_comment: String,
    pub keep_chapters: bool,
    pub post_missing: bool,
    pub templates: Vec<Template>,
    /// Video IDs that are never changed.
    pub protected: Vec<String>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            mode: Mode::FindReplace,
            rules: vec![Rule::default()],
            comments: true,
            new_description: String::new(),
            new_comment: String::new(),
            add_description: String::new(),
            add_comment: String::new(),
            keep_chapters: true,
            post_missing: false,
            templates: Vec::new(),
            protected: Vec::new(),
        }
    }
}

impl Saved {
    fn path() -> PathBuf {
        config_dir().join("rules.json")
    }

    /// A damaged file is an error, so protected videos are never silently forgotten.
    pub fn load() -> Result<Self, String> {
        read_json(&Self::path())
    }

    pub fn save(&self) -> Result<(), String> {
        write_json(&Self::path(), self)
    }

    pub fn job(&self) -> Job {
        let (description, comment) = match self.mode {
            Mode::FindReplace => (String::new(), String::new()),
            Mode::ReplaceAll => (self.new_description.clone(), self.new_comment.clone()),
            Mode::AddTop | Mode::AddBottom => {
                (self.add_description.clone(), self.add_comment.clone())
            }
        };
        Job {
            mode: self.mode,
            rules: self.rules.clone(),
            comments_too: self.comments,
            description,
            comment,
            keep_chapters: self.keep_chapters,
            post_missing: self.post_missing,
        }
    }
}

/// Changes still waiting, for example after the daily quota ran out.
/// A damaged file is set aside, so saving a new queue doesn't destroy it.
pub fn load_queue() -> Result<Vec<Change>, String> {
    let path = config_dir().join("queue.json");
    read_json(&path).map_err(|e| {
        let _ = fs::rename(&path, path.with_extension("damaged"));
        format!("{e}. It was renamed to queue.damaged.")
    })
}

pub fn save_queue(queue: &[Change]) -> Result<(), String> {
    let path = config_dir().join("queue.json");
    if queue.is_empty() {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    write_json(&path, &queue)
}

/// A file of changes that were written, newest first.
pub struct Backup {
    pub path: PathBuf,
    pub time: u64,
    pub count: usize,
}

pub fn new_backup() -> Backup {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    Backup {
        path: config_dir().join(format!("backup-{time}.json")),
        time,
        count: 0,
    }
}

pub fn backups() -> Vec<Backup> {
    let mut found: Vec<Backup> = fs::read_dir(config_dir())
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let time: u64 = path
                .file_name()?
                .to_str()?
                .strip_prefix("backup-")?
                .strip_suffix(".json")?
                .parse()
                .ok()?;
            // Older versions named backups in seconds.
            let time = if time < 100_000_000_000 {
                time * 1000
            } else {
                time
            };
            let count = load_backup(&path).map_or(0, |list| list.len());
            Some(Backup { path, time, count })
        })
        .collect();
    found.sort_by_key(|b| std::cmp::Reverse(b.time));
    found
}

pub fn load_backup(path: &Path) -> Result<Vec<Change>, String> {
    read_json(path)
}

/// `YYYY-MM-DD HH:MM` in UTC.
pub fn date_time(millis: u64) -> String {
    let secs = millis / 1000;
    // Days since 1970 to a calendar date (Howard Hinnant's algorithm).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year}-{month:02}-{day:02} {:02}:{:02} UTC",
        secs / 3600 % 24,
        secs / 60 % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date_time(0), "1970-01-01 00:00 UTC");
        assert_eq!(date_time(951_827_696_000), "2000-02-29 12:34 UTC");
    }

    #[test]
    fn older_settings_still_load() {
        let old: Saved =
            serde_json::from_str(r#"{"rules":[],"protected":["x"],"replace_all":true}"#).unwrap();
        assert_eq!(old.protected, ["x"]);
        assert!(old.keep_chapters);
    }
}
