//! Where things are kept on disk: rules, the Google secret, the login and backups.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::{env, fs};

use serde::{Deserialize, Serialize};

use crate::plan::Rule;

pub const APP_ID: &str = "tlig-yt-updater";

pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(fallback))
}

pub fn config_dir() -> PathBuf {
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

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Saved {
    pub rules: Vec<Rule>,
    pub comments: bool,
    pub replace_all: bool,
    pub new_description: String,
    pub new_comment: String,
    /// Video IDs that are never changed.
    pub protected: Vec<String>,
}

impl Saved {
    fn path() -> PathBuf {
        config_dir().join("rules.json")
    }

    /// A damaged file is an error, so protected videos are never silently forgotten.
    pub fn load() -> Result<Self, String> {
        let path = Self::path();
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| format!("{} is damaged: {e}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self {
                comments: true,
                ..Self::default()
            }),
            Err(e) => Err(format!("Could not read {}: {e}", path.display())),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_atomic(&Self::path(), &text).map_err(|e| format!("Could not save rules: {e}"))
    }
}
