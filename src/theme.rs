//! Color themes, shared with TLIG Benchmark: the palettes, the saved choice and
//! following the current Omarchy theme.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{fs, io};

use eframe::egui::{self, Color32, Stroke, ecolor::Hsva};

use crate::engine::{APP_ID, xdg_dir};

/// How often the Omarchy theme is checked for changes.
pub const POLL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tint {
    /// Colors from the current Omarchy theme, or Dark on other desktops.
    #[default]
    System,
    Light,
    Dark,
    Green,
    Amber,
    Blue,
    Red,
    Purple,
    Mono,
}

impl Tint {
    pub const ALL: [Self; 9] = [
        Self::System,
        Self::Light,
        Self::Dark,
        Self::Green,
        Self::Amber,
        Self::Blue,
        Self::Red,
        Self::Purple,
        Self::Mono,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "Match system",
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::Green => "Green",
            Self::Amber => "Amber",
            Self::Blue => "Blue",
            Self::Red => "Red",
            Self::Purple => "Purple",
            Self::Mono => "Mono",
        }
    }
}

/// The color choice, saved in `~/.config/linux-toolbox/settings.conf`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub tint: Tint,
    /// 0 (gray) to 10 (vivid).
    pub saturation: u8,
}

impl Settings {
    pub const MAX_SATURATION: u8 = 10;
    /// Shows the palettes exactly as they were designed.
    const NORMAL_SATURATION: u8 = 7;

    fn path() -> PathBuf {
        xdg_dir("XDG_CONFIG_HOME", ".config")
            .join(APP_ID)
            .join("settings.conf")
    }

    pub fn load() -> Self {
        Self::parse(&fs::read_to_string(Self::path()).unwrap_or_default())
    }

    /// A missing or bad value falls back to its default and keeps the other.
    fn parse(text: &str) -> Self {
        let default = Self::default();
        Self {
            tint: value(text, "colors")
                .and_then(|v| Tint::ALL.into_iter().find(|t| t.name() == v))
                .unwrap_or(default.tint),
            saturation: value(text, "saturation")
                .and_then(|v| v.parse().ok())
                .map_or(default.saturation, |s: u8| s.min(Self::MAX_SATURATION)),
        }
    }

    fn to_text(self) -> String {
        format!(
            "colors = {}\nsaturation = {}\n",
            self.tint.name(),
            self.saturation
        )
    }

    pub fn save(self) -> Result<(), String> {
        let path = Self::path();
        write_atomic(&path, &self.to_text())
            .map_err(|e| format!("Could not save {}: {e}", path.display()))
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            tint: Tint::System,
            saturation: Self::NORMAL_SATURATION,
        }
    }
}

/// Writes a file so a crash can't leave half of it behind.
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

/// Looks up `key = value` in a settings file or a flat TOML file.
fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"'))
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    dark: bool,
    pub bg: Color32,
    card: Color32,
    line: Color32,
    pub text: Color32,
    dim: Color32,
    accent: Color32,
    pub good: Color32,
    warn: Color32,
    bad: Color32,
}

const fn c(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const DARK: Palette = Palette {
    dark: true,
    bg: c(0x0b0e13),
    card: c(0x151a23),
    line: c(0x283142),
    text: c(0xe9eef6),
    dim: c(0x94a1b5),
    accent: c(0x5b9bff),
    good: c(0x4ade80),
    warn: c(0xfbbf24),
    bad: c(0xf87171),
};

const LIGHT: Palette = Palette {
    dark: false,
    bg: c(0xf4f6f9),
    card: c(0xffffff),
    line: c(0xc9d1dd),
    text: c(0x161b24),
    dim: c(0x55617a),
    accent: c(0x1f5fd1),
    good: c(0x15803d),
    warn: c(0x926200),
    bad: c(0xc81e1e),
};

impl Palette {
    pub fn new(s: Settings, system: Option<Self>) -> Self {
        let mut p = match s.tint {
            Tint::System => system.unwrap_or(DARK),
            Tint::Light => LIGHT,
            Tint::Dark => DARK,
            Tint::Green => mono(0.36, 0.75),
            Tint::Amber => mono(0.11, 0.85),
            Tint::Blue => mono(0.58, 0.72),
            Tint::Red => mono(0.0, 0.75),
            Tint::Purple => mono(0.77, 0.6),
            Tint::Mono => mono(0.0, 0.0),
        };
        if s.saturation != Settings::NORMAL_SATURATION {
            let k = f32::from(s.saturation) / f32::from(Settings::NORMAL_SATURATION);
            for c in [
                &mut p.bg,
                &mut p.card,
                &mut p.line,
                &mut p.text,
                &mut p.dim,
                &mut p.accent,
                &mut p.good,
                &mut p.warn,
                &mut p.bad,
            ] {
                *c = saturate(*c, k);
            }
        }
        p
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let mut v = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        let edge = if self.dark {
            Color32::BLACK
        } else {
            Color32::WHITE
        };
        v.panel_fill = self.bg;
        v.window_fill = self.card;
        v.window_stroke = Stroke::new(1.0_f32, self.line);
        v.extreme_bg_color = mix(self.bg, edge, 0.4);
        v.faint_bg_color = mix(self.bg, self.text, 0.035);
        v.override_text_color = Some(self.text);
        v.weak_text_color = Some(self.dim);
        v.hyperlink_color = self.accent;
        v.selection.bg_fill = mix(self.bg, self.accent, 0.38);
        v.selection.stroke = Stroke::new(1.0_f32, self.text);
        v.warn_fg_color = self.warn;
        v.error_fg_color = self.bad;
        let w = &mut v.widgets;
        for (s, amount, line) in [
            (&mut w.noninteractive, 0.0, self.line),
            (&mut w.inactive, 0.09, self.line),
            (&mut w.hovered, 0.16, self.dim),
            (&mut w.active, 0.24, self.accent),
            (&mut w.open, 0.12, self.dim),
        ] {
            s.weak_bg_fill = mix(self.card, self.text, amount);
            // Radio buttons and slider tracks have no outline, so they need more.
            s.bg_fill = mix(self.card, self.text, amount + 0.16);
            s.bg_stroke = Stroke::new(1.0_f32, line);
            s.fg_stroke = Stroke::new(1.0_f32, self.text);
        }
        // Keyboard focus must be easy to see.
        v.widgets.active.bg_stroke = Stroke::new(2.0_f32, self.accent);
        ctx.set_theme(if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        });
        ctx.all_styles_mut(|s| s.visuals = v.clone());
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t)
}

/// Scales the saturation and keeps the brightness, so text stays readable.
fn saturate(c: Color32, k: f32) -> Color32 {
    let mut h = Hsva::from(c);
    h.s = (h.s * k).clamp(0.0, 1.0);
    let changed = luma(h.into());
    if changed > 0.0 {
        h.v = (h.v * luma(c) / changed).min(1.0);
    }
    h.into()
}

/// One phosphor color. States differ in brightness instead of hue.
fn mono(h: f32, s: f32) -> Palette {
    let k = |s2: f32, v: f32| -> Color32 { Hsva::new(h, s * s2, v, 1.0).into() };
    // Hsva is linear, so dark values here are smaller than they look.
    Palette {
        dark: true,
        bg: k(0.9, 0.006),
        card: k(0.9, 0.013),
        line: k(0.8, 0.06),
        text: k(0.25, 0.86),
        dim: k(0.5, 0.36),
        accent: k(0.9, 0.65),
        good: k(0.9, 0.7),
        warn: k(0.6, 0.85),
        bad: k(0.2, 1.0),
    }
}

/// Follows the current Omarchy theme and notices when it changes.
#[derive(Default)]
pub struct SystemTheme {
    pub palette: Option<Palette>,
    text: String,
    checked: Option<Instant>,
}

impl SystemTheme {
    /// Rereads the theme, at most once per `POLL`.
    pub fn poll(&mut self) {
        if self.checked.is_some_and(|c| c.elapsed() < POLL) {
            return;
        }
        self.checked = Some(Instant::now());
        let text = [
            xdg_dir("XDG_STATE_HOME", ".local/state"),
            xdg_dir("XDG_CONFIG_HOME", ".config"),
        ]
        .iter()
        .find_map(|d| fs::read_to_string(d.join("omarchy/current/theme/colors.toml")).ok())
        .unwrap_or_default();
        if text != self.text {
            self.palette = omarchy(&text);
            self.text = text;
        }
    }
}

/// Builds a palette from an Omarchy `colors.toml`.
fn omarchy(text: &str) -> Option<Palette> {
    let get = |k: &str| Color32::from_hex(value(text, k)?).ok();
    let (bg, fg) = (get("background")?, get("foreground")?);
    let dark = luma(bg) < luma(fg);
    let base = if dark { DARK } else { LIGHT };
    // Themes reuse colors freely; a state must still stand out from the background.
    let pick = |keys: &[&str], or: Color32| {
        let found = keys
            .iter()
            .filter_map(|k| get(k))
            .find(|c| contrast(*c, bg) >= 3.0);
        let Some(mut c) = found else { return or };
        // Themes pick these for large blocks of color; here they are also text.
        for _ in 0..12 {
            if contrast(c, bg) >= 5.0 {
                break;
            }
            c = mix(c, fg, 0.1);
        }
        c
    };
    Some(Palette {
        dark,
        bg,
        card: get("lighter_background").unwrap_or(mix(bg, fg, 0.05)),
        line: mix(bg, fg, 0.2),
        text: fg,
        dim: mix(bg, fg, 0.68),
        accent: pick(&["accent", "blue", "color4"], base.accent),
        good: pick(&["green", "bright_green", "color2"], base.good),
        warn: pick(&["yellow", "color3"], base.warn),
        bad: pick(&["red", "bright_red", "color1"], base.bad),
    })
}

fn luma(c: Color32) -> f32 {
    let [r, g, b, _] = egui::Rgba::from(c).to_array();
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luma(a) + 0.05, luma(b) + 0.05);
    a.max(b) / a.min(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tint_is_readable() {
        for tint in Tint::ALL {
            for saturation in 0..=Settings::MAX_SATURATION {
                let p = Palette::new(Settings { tint, saturation }, None);
                for (name, color, min) in [
                    ("text", p.text, 7.0),
                    ("dim", p.dim, 4.5),
                    ("accent", p.accent, 3.0),
                    ("good", p.good, 3.0),
                    ("warn", p.warn, 3.0),
                    ("bad", p.bad, 3.0),
                ] {
                    for (on, bg) in [("bg", p.bg), ("card", p.card)] {
                        let got = contrast(color, bg);
                        assert!(
                            got >= min,
                            "{tint:?} at {saturation}: {name} on {on} is {got:.1}"
                        );
                    }
                }
                let got = contrast(p.text, mix(p.bg, p.accent, 0.38));
                assert!(got >= 4.5, "{tint:?} at {saturation}: selected is {got:.1}");
            }
        }
    }

    #[test]
    fn omarchy_colors() {
        let p = omarchy(
            "mode = \"dark\"\naccent = \"#faa968\"\nbackground = \"#05182e\"\n\
             foreground = \"#f6dcac\"\nred = \"#06192f\"\n",
        )
        .unwrap();
        assert!(p.dark);
        assert_eq!(p.accent, c(0xfaa968));
        assert_eq!(p.bad, DARK.bad, "an unreadable theme color is replaced");
        assert!(omarchy("").is_none());
    }

    #[test]
    fn settings_round_trip() {
        for tint in Tint::ALL {
            let s = Settings {
                tint,
                saturation: 3,
            };
            assert_eq!(Settings::parse(&s.to_text()), s);
        }
        assert_eq!(Settings::parse(""), Settings::default());
        let s = Settings::parse("colors = Plaid\nsaturation = 99\n");
        assert_eq!((s.tint, s.saturation), (Tint::System, 10));
    }
}
