//! The choices of the panic lock and of the tracker remover, in `privacy.json` beside
//! `gui.json` (private file, no message content). They are kept apart from `gui.json` on
//! purpose: a settings export or import never carries or changes them (the hash of the lock
//! passphrase must not travel, and an imported file must not switch the lock off).

use std::path::Path;

use serde_json::{Value, json};

use super::tracker;

/// The file is a few lines; a bigger one is not ours.
const MAX_FILE: u64 = 64 * 1024;
/// The longest stored passphrase hash (the text form of `applock`).
const MAX_HASH: usize = 256;
/// The shortcut that locks, until the person chooses another.
pub const DEFAULT_SHORTCUT: &str = "Ctrl+Alt+L";

/// What the person chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivPrefs {
    /// The key combination of the panic lock, in the text form of Qt (`Ctrl+Alt+L`).
    pub panic_shortcut: String,
    /// Locking also deletes the message cache (not accounts, not tokens). Default off.
    pub wipe_cache_on_lock: bool,
    /// Locking also deletes the drafts: the file and their key in the keyring. Default off.
    pub wipe_drafts_on_lock: bool,
    /// The next unlock changes the keys of the local stores. Default off.
    pub rotate_on_unlock: bool,
    /// Locking also disconnects the accounts. Default off.
    pub disconnect_on_lock: bool,
    /// Opening and copying a link takes tracking parameters out. Default on.
    pub strip_tracking: bool,
    /// Links in messages are shown without tracking parameters. Default off.
    pub strip_display: bool,
    /// The names to remove; `None` is the built-in list.
    pub tracker_params: Option<Vec<String>>,
    /// The hash of the lock passphrase (`applock`); `None` has no passphrase.
    pub passphrase: Option<String>,
}

impl Default for PrivPrefs {
    fn default() -> Self {
        Self {
            panic_shortcut: DEFAULT_SHORTCUT.into(),
            wipe_cache_on_lock: false,
            wipe_drafts_on_lock: false,
            rotate_on_unlock: false,
            disconnect_on_lock: false,
            strip_tracking: true,
            strip_display: false,
            tracker_params: None,
            passphrase: None,
        }
    }
}

/// A key combination as Qt writes it: modifiers (`Ctrl`, `Alt`, `Shift`, `Meta`) and one key (a
/// letter, a digit or `F1` to `F12`) joined by `+`. It needs `Ctrl`, `Alt` or `Meta`, or is
/// a function key, so that typing a letter never locks.
pub fn valid_shortcut(text: &str) -> bool {
    let parts: Vec<&str> = text.split('+').collect();
    let Some((key, mods)) = parts.split_last() else {
        return false;
    };
    let function = matches!(
        *key,
        "F1" | "F2" | "F3" | "F4" | "F5" | "F6" | "F7" | "F8" | "F9" | "F10" | "F11" | "F12"
    );
    let key_ok = function
        || (key.len() == 1
            && key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()));
    let mut seen = std::collections::BTreeSet::new();
    let mods_ok = mods
        .iter()
        .all(|m| matches!(*m, "Ctrl" | "Alt" | "Shift" | "Meta") && seen.insert(*m));
    let strong = mods.iter().any(|m| matches!(*m, "Ctrl" | "Alt" | "Meta"));
    key_ok && mods_ok && (strong || function)
}

impl PrivPrefs {
    /// The names the remover uses: the person's list, or the built-in one.
    pub fn tracker_list(&self) -> Vec<String> {
        self.tracker_params
            .clone()
            .unwrap_or_else(tracker::default_patterns)
    }

    pub fn rules(&self) -> tracker::Rules {
        tracker::Rules::new(&self.tracker_list())
    }

    /// Every value that is missing or wrong gives its default.
    pub fn from_value(v: &Value) -> Self {
        let d = Self::default();
        let flag = |k: &str, def: bool| v.get(k).and_then(Value::as_bool).unwrap_or(def);
        Self {
            panic_shortcut: v
                .get("panicShortcut")
                .and_then(Value::as_str)
                .filter(|s| valid_shortcut(s))
                .map_or(d.panic_shortcut, String::from),
            wipe_cache_on_lock: flag("wipeCacheOnLock", d.wipe_cache_on_lock),
            wipe_drafts_on_lock: flag("wipeDraftsOnLock", d.wipe_drafts_on_lock),
            rotate_on_unlock: flag("rotateOnUnlock", d.rotate_on_unlock),
            disconnect_on_lock: flag("disconnectOnLock", d.disconnect_on_lock),
            strip_tracking: flag("stripTracking", d.strip_tracking),
            strip_display: flag("stripDisplay", d.strip_display),
            tracker_params: v.get("trackerParams").and_then(Value::as_array).map(|a| {
                tracker::normalize_list(a.iter().filter_map(|x| x.as_str().map(String::from)))
            }),
            passphrase: v
                .get("passphrase")
                .and_then(Value::as_str)
                .filter(|h| !h.is_empty() && h.len() <= MAX_HASH && h.is_ascii())
                .map(String::from),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "version": 1,
            "panicShortcut": self.panic_shortcut,
            "wipeCacheOnLock": self.wipe_cache_on_lock,
            "wipeDraftsOnLock": self.wipe_drafts_on_lock,
            "rotateOnUnlock": self.rotate_on_unlock,
            "disconnectOnLock": self.disconnect_on_lock,
            "stripTracking": self.strip_tracking,
            "stripDisplay": self.strip_display,
            "trackerParams": self.tracker_params,
            "passphrase": self.passphrase,
        })
    }

    /// A missing, broken or oversized file gives the defaults.
    pub fn load(path: &Path) -> Self {
        super::fsutil::read_bounded(path, MAX_FILE)
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map_or_else(Self::default, |v| Self::from_value(&v))
    }

    /// Writes the file atomically, private.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut text = serde_json::to_string_pretty(&self.to_value())?;
        text.push('\n');
        super::fsutil::write_private_atomic(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_need_a_modifier_or_a_function_key() {
        for ok in [
            "Ctrl+Alt+L",
            "Ctrl+Shift+9",
            "Meta+L",
            "F9",
            "Shift+F12",
            "Alt+X",
        ] {
            assert!(valid_shortcut(ok), "{ok}");
        }
        for bad in [
            "",
            "L",
            "Shift+L",
            "Ctrl+",
            "Ctrl+Alt",
            "Ctrl+Ctrl+L",
            "ctrl+l",
            "Ctrl+Alt+Del",
            "Ctrl+F13",
            "Ctrl+F0",
            "F",
            "F01",
            "Ctrl+LL",
            "Ctrl +L",
            "Ctrl+Alt+Ä",
            "Ctrl+Alt+l",
            "Ctrl++",
            "Ctrl+Alt+L+M",
        ] {
            assert!(!valid_shortcut(bad), "{bad}");
        }
    }

    #[test]
    fn defaults_are_the_careful_ones() {
        let p = PrivPrefs::default();
        assert!(!p.wipe_cache_on_lock && !p.rotate_on_unlock && !p.disconnect_on_lock);
        assert!(!p.wipe_drafts_on_lock);
        assert!(p.strip_tracking && !p.strip_display && p.tracker_params.is_none());
        assert_eq!(p.panic_shortcut, "Ctrl+Alt+L");
        assert!(p.passphrase.is_none());
        assert!(p.rules().matches("utm_source"));
    }

    #[test]
    fn save_and_load_round_trip_and_broken_values_give_defaults() {
        let dir = super::super::settings::temp_dir("privprefs");
        let path = dir.join("privacy.json");
        let p = PrivPrefs {
            panic_shortcut: "Ctrl+Shift+F9".into(),
            wipe_cache_on_lock: true,
            wipe_drafts_on_lock: true,
            rotate_on_unlock: true,
            disconnect_on_lock: true,
            strip_tracking: false,
            strip_display: true,
            tracker_params: Some(vec!["mine".into(), "xy_*".into()]),
            passphrase: Some("pbkdf2-sha256$1$AAAA$BBBB".into()),
        };
        p.save(&path).unwrap();
        assert_eq!(PrivPrefs::load(&path), p);
        std::fs::write(
            &path,
            r#"{"panicShortcut":"L","wipeCacheOnLock":"yes","trackerParams":["ok","bad name",7],"passphrase":""}"#,
        )
        .unwrap();
        let q = PrivPrefs::load(&path);
        assert_eq!(q.panic_shortcut, "Ctrl+Alt+L");
        assert!(!q.wipe_cache_on_lock);
        assert_eq!(q.tracker_params, Some(vec!["ok".to_string()]));
        assert!(q.passphrase.is_none());
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(PrivPrefs::load(&path), PrivPrefs::default());
        std::fs::write(&path, " ".repeat(70_000)).unwrap();
        assert_eq!(PrivPrefs::load(&path), PrivPrefs::default());
    }

    /// A file of an older version has no `wipeDraftsOnLock`: it loads as before, with the drafts
    /// kept at lock.
    #[test]
    fn a_file_without_the_drafts_choice_keeps_the_drafts() {
        let dir = super::super::settings::temp_dir("privprefs-old");
        let path = dir.join("privacy.json");
        std::fs::write(
            &path,
            r#"{"version":1,"panicShortcut":"Ctrl+Alt+K","wipeCacheOnLock":true,"rotateOnUnlock":false,"disconnectOnLock":true,"stripTracking":true,"stripDisplay":false,"trackerParams":null,"passphrase":null}"#,
        )
        .unwrap();
        let p = PrivPrefs::load(&path);
        assert!(!p.wipe_drafts_on_lock);
        assert!(p.wipe_cache_on_lock && p.disconnect_on_lock);
        assert_eq!(p.panic_shortcut, "Ctrl+Alt+K");
        // Saved again, the new key is written and the rest stays.
        p.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"wipeDraftsOnLock\": false"), "{text}");
        assert_eq!(PrivPrefs::load(&path), p);
    }
}
