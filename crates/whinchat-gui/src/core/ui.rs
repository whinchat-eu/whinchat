//! Display and input choices of the person (font size, compact view, split view, how
//! Enter sends, reduced motion). Part of the settings file; every value is checked.

use serde::Serialize;
use serde_json::Value;

pub const FONT_SCALE_MIN: u16 = 80;
pub const FONT_SCALE_MAX: u16 = 200;
/// Share of the width the first pane takes in the split view, in percent.
pub const SPLIT_MIN: u8 = 25;
pub const SPLIT_MAX: u8 = 75;
pub const SEND_MODES: &[&str] = &["enter", "ctrl-enter"];
pub const MOTION_MODES: &[&str] = &["system", "on", "off"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ui {
    /// Scale of all text and spacing in percent (80 to 200).
    pub font_scale: u16,
    /// Denser conversation rows and messages, smaller avatars.
    pub compact: bool,
    /// Two conversations side by side (only on and the width ratio are kept, not the contents).
    pub split: bool,
    pub split_ratio: u8,
    /// `enter`: Enter sends, Shift+Enter breaks the line; `ctrl-enter`: Ctrl+Enter sends.
    pub send_mode: String,
    /// `system` follows the desktop, `on` and `off` decide.
    pub reduced_motion: String,
    /// The account's abbreviation next to its colour dot (colour is never the only cue).
    pub show_abbr: bool,
    /// Chats that were in windows of their own come back at the next start.
    pub restore_windows: bool,
    /// The formatting bar above the composer is shown.
    pub format_bar: bool,
    /// The setup wizard of the first start was finished or skipped. A file that does not have the
    /// key is an older profile and counts as done; only a profile without a file is new.
    pub first_start_done: bool,
    /// What the desktop asks for; read at start, never saved.
    #[serde(skip)]
    pub system_reduced_motion: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            font_scale: 100,
            compact: false,
            split: false,
            split_ratio: 50,
            send_mode: "enter".into(),
            reduced_motion: "system".into(),
            show_abbr: false,
            restore_windows: true,
            format_bar: true,
            first_start_done: false,
            system_reduced_motion: false,
        }
    }
}

/// A font scale in percent, clamped to the allowed range.
pub fn clamp_scale(percent: i64) -> u16 {
    u16::try_from(percent.clamp(i64::from(FONT_SCALE_MIN), i64::from(FONT_SCALE_MAX)))
        .unwrap_or(100)
}

impl Ui {
    /// Reads the keys of the settings file; a missing or wrong value keeps the default.
    pub fn from_json(v: &Value) -> Self {
        let mut ui = Self::default();
        let num = |k: &str| v.get(k).and_then(Value::as_i64);
        if let Some(n) = num("fontScale") {
            ui.font_scale = clamp_scale(n);
        }
        ui.compact = v.get("compact").and_then(Value::as_bool).unwrap_or(false);
        ui.show_abbr = v.get("showAbbr").and_then(Value::as_bool).unwrap_or(false);
        ui.restore_windows = v
            .get("restoreWindows")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        ui.format_bar = v.get("formatBar").and_then(Value::as_bool).unwrap_or(true);
        // A file without the key is from before the wizard: that person has seen the program.
        ui.first_start_done = v
            .get("firstStartDone")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        ui.split = v.get("split").and_then(Value::as_bool).unwrap_or(false);
        if let Some(n) = num("splitRatio") {
            ui.split_ratio =
                u8::try_from(n.clamp(i64::from(SPLIT_MIN), i64::from(SPLIT_MAX))).unwrap_or(50);
        }
        let text = |k: &str, ok: &[&str]| {
            v.get(k)
                .and_then(Value::as_str)
                .filter(|t| ok.contains(t))
                .map(String::from)
        };
        ui.send_mode = text("sendMode", SEND_MODES).unwrap_or(ui.send_mode);
        ui.reduced_motion = text("reducedMotion", MOTION_MODES).unwrap_or(ui.reduced_motion);
        ui
    }

    /// Sets one choice by its name (`fontScale`, `compact`, `split`, `splitRatio`, `sendMode`,
    /// `reducedMotion`). `false` for an unknown name or a value that does not fit.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let flag = || value.parse::<bool>().ok();
        match key {
            "fontScale" => value
                .parse::<i64>()
                .map(|n| self.font_scale = clamp_scale(n))
                .is_ok(),
            "splitRatio" => value
                .parse::<u8>()
                .map(|n| self.split_ratio = n.clamp(SPLIT_MIN, SPLIT_MAX))
                .is_ok(),
            "compact" => flag().map(|b| self.compact = b).is_some(),
            "split" => flag().map(|b| self.split = b).is_some(),
            "showAbbr" => flag().map(|b| self.show_abbr = b).is_some(),
            "restoreWindows" => flag().map(|b| self.restore_windows = b).is_some(),
            "formatBar" => flag().map(|b| self.format_bar = b).is_some(),
            "firstStartDone" => flag().map(|b| self.first_start_done = b).is_some(),
            "sendMode" if SEND_MODES.contains(&value) => {
                self.send_mode = value.into();
                true
            }
            "reducedMotion" if MOTION_MODES.contains(&value) => {
                self.reduced_motion = value.into();
                true
            }
            _ => false,
        }
    }

    /// Whether animations are off: by choice, or by the desktop when the choice is `system`.
    pub fn motion_reduced(&self) -> bool {
        match self.reduced_motion.as_str() {
            "on" => true,
            "off" => false,
            _ => self.system_reduced_motion,
        }
    }
}

/// Whether the desktop turned animations off: KDE (`AnimationDurationFactor=0`) or the GTK
/// setting `gtk-enable-animations=false`. `var` reads an environment variable.
pub fn system_reduces_motion(var: &dyn Fn(&str) -> Option<String>) -> bool {
    let dir = match (var("XDG_CONFIG_HOME"), var("HOME")) {
        (Some(x), _) if std::path::Path::new(&x).is_absolute() => std::path::PathBuf::from(x),
        (_, Some(h)) if !h.is_empty() => std::path::PathBuf::from(h).join(".config"),
        _ => return false,
    };
    let read = |p: &str| super::fsutil::read_bounded(&dir.join(p), 256 * 1024).unwrap_or_default();
    let value = |text: &str, key: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(key)?.trim().strip_prefix('='))
            .map(|v| v.trim().to_ascii_lowercase())
    };
    value(&read("kdeglobals"), "AnimationDurationFactor")
        .is_some_and(|v| v.parse::<f64>().is_ok_and(|f| f <= 0.0))
        || value(&read("gtk-3.0/settings.ini"), "gtk-enable-animations")
            .is_some_and(|v| v == "false" || v == "0")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_are_clamped_and_checked() {
        let mut ui = Ui::default();
        assert!(ui.set("fontScale", "300") && ui.font_scale == 200);
        assert!(ui.set("fontScale", "10") && ui.font_scale == 80);
        assert!(!ui.set("fontScale", "big") && ui.font_scale == 80);
        assert!(ui.set("splitRatio", "90") && ui.split_ratio == 75);
        assert!(ui.set("compact", "true") && ui.compact);
        assert!(!ui.set("compact", "yes") && ui.compact);
        assert!(ui.set("sendMode", "ctrl-enter") && ui.send_mode == "ctrl-enter");
        assert!(!ui.set("sendMode", "shift-enter") && ui.send_mode == "ctrl-enter");
        assert!(!ui.set("reducedMotion", "maybe") && ui.reduced_motion == "system");
        assert!(!ui.set("nope", "1"));
        // Chat windows come back by default; the choice is a flag.
        assert!(ui.restore_windows);
        assert!(ui.set("restoreWindows", "false") && !ui.restore_windows);
        assert!(!ui.set("restoreWindows", "off") && !ui.restore_windows);
        assert!(!Ui::from_json(&json!({"restoreWindows": false})).restore_windows);
        assert!(Ui::from_json(&json!({"restoreWindows": "no"})).restore_windows);
        // The formatting bar is on until it is switched off, and the choice is kept.
        assert!(ui.format_bar);
        assert!(ui.set("formatBar", "false") && !ui.format_bar);
        assert!(!ui.set("formatBar", "maybe") && !ui.format_bar);
        assert!(!Ui::from_json(&json!({"formatBar": false})).format_bar);
        assert!(Ui::from_json(&json!({"formatBar": "no"})).format_bar);
    }

    #[test]
    fn the_first_start_flag_is_new_for_no_file_and_done_for_every_older_file() {
        assert!(!Ui::default().first_start_done, "a new profile");
        assert!(Ui::from_json(&json!({"theme": "dark"})).first_start_done);
        assert!(Ui::from_json(&json!({"firstStartDone": "no"})).first_start_done);
        assert!(!Ui::from_json(&json!({"firstStartDone": false})).first_start_done);
        let mut ui = Ui::default();
        assert!(ui.set("firstStartDone", "true") && ui.first_start_done);
        assert!(!ui.set("firstStartDone", "maybe") && ui.first_start_done);
        assert!(ui.set("firstStartDone", "false") && !ui.first_start_done);
    }

    #[test]
    fn the_file_is_read_defensively() {
        let ui = Ui::from_json(&json!({"fontScale": 140, "compact": true, "splitRatio": 5,
            "sendMode": "ctrl-enter", "reducedMotion": "bogus", "split": "yes"}));
        assert_eq!(ui.font_scale, 140);
        assert!(ui.compact && !ui.split);
        assert_eq!((ui.split_ratio, ui.send_mode.as_str()), (25, "ctrl-enter"));
        assert_eq!(ui.reduced_motion, "system");
        // Only the first-start flag differs: a file without it is an older profile.
        let empty = Ui::from_json(&json!({}));
        assert!(empty.first_start_done);
        assert_eq!(
            Ui {
                first_start_done: false,
                ..empty
            },
            Ui::default()
        );
    }

    #[test]
    fn reduced_motion_follows_the_choice_then_the_desktop() {
        let mut ui = Ui::default();
        assert!(!ui.motion_reduced());
        ui.system_reduced_motion = true;
        assert!(ui.motion_reduced());
        ui.reduced_motion = "off".into();
        assert!(!ui.motion_reduced());
        ui.reduced_motion = "on".into();
        ui.system_reduced_motion = false;
        assert!(ui.motion_reduced());
    }

    #[test]
    fn the_desktop_setting_is_found_in_the_config_files() {
        let dir = super::super::settings::temp_dir("ui-motion");
        let d = dir.to_string_lossy().into_owned();
        let var = |n: &str| (n == "XDG_CONFIG_HOME").then(|| d.clone());
        assert!(!system_reduces_motion(&var));
        assert!(!system_reduces_motion(&|_| None));
        std::fs::write(
            dir.join("kdeglobals"),
            "[KDE]\nAnimationDurationFactor=0.5\n",
        )
        .unwrap();
        assert!(!system_reduces_motion(&var));
        std::fs::write(dir.join("kdeglobals"), "[KDE]\nAnimationDurationFactor=0\n").unwrap();
        assert!(system_reduces_motion(&var));
        std::fs::remove_file(dir.join("kdeglobals")).unwrap();
        std::fs::create_dir_all(dir.join("gtk-3.0")).unwrap();
        std::fs::write(
            dir.join("gtk-3.0/settings.ini"),
            "[Settings]\ngtk-enable-animations = false\n",
        )
        .unwrap();
        assert!(system_reduces_motion(&var));
    }
}
