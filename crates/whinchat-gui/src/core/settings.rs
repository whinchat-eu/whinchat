//! The settings file: language, theme, accent colour and the global privacy switches, as
//! JSON (private file). No secrets in there.

use std::path::Path;

use serde::Serialize;

pub const LANGUAGES: &[&str] = &["en", "de", "fr"];
/// `system` follows the desktop (light or dark); the others are the built-in
/// theme files in `qml/themes/` and are named like them.
pub const THEMES: &[&str] = &[
    "system",
    "light",
    "dark",
    "high-contrast-light",
    "high-contrast-dark",
    "solarized-light",
    "solarized-dark",
];
/// The settings file is a few lines, but the lists in it are bounded and not small: 500 mutes
/// and 500 marks of Matrix-sized keys come to about 150 KB, and the keys may be 1 KiB each. A
/// bigger file is not ours. The limit must stay above what `save` can write, or one big list
/// would cost every other setting at the next start.
pub(crate) const MAX_FILE: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub language: String,
    pub theme: String,
    /// The accent colour as `#rrggbb`; empty keeps the theme's own.
    pub accent: String,
    /// Only connections with a post-quantum key exchange (default off).
    pub require_quantum_safe: bool,
    /// Images, link previews and GIFs from other hosts load only on click.
    pub load_external_on_click: bool,
    /// Notifications show no message text.
    pub notification_hide_content: bool,
    /// Calls hide this device's address: only relayed routes (default off). The organisation may
    /// force it on (`calls_hide_ip` in the policy).
    pub calls_hide_ip: bool,
    /// Font size, compact and split view, how Enter sends, reduced motion.
    pub ui: super::ui::Ui,
    /// Notifications per area, the do-not-disturb schedule, closing to the tray.
    pub notifications: super::notify::NotifyPrefs,
    /// Alarm mode: what breaks through do not disturb (never exported).
    pub alarm: super::alarm::AlarmPrefs,
    /// Focus profiles and the one that is on (never exported).
    pub focus: super::focus::FocusPrefs,
    /// Recent emoji, mutes and unread marks of this computer (never exported).
    pub comfort: super::comfort::Comfort,
    /// Detached chat windows: what was open, where (never exported).
    pub windows: super::winprefs::WinPrefs,
    /// What the person chose for calls: ring, devices' behaviour, push to talk, hide my address
    /// (never exported).
    pub calls: super::callprefs::CallPrefs,
}

/// What the file holds, as a writer sees it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct File {
    language: Option<String>,
    theme: Option<String>,
    accent: Option<String>,
    require_quantum_safe: Option<bool>,
    load_external_on_click: Option<bool>,
    notification_hide_content: Option<bool>,
    calls_hide_ip: Option<bool>,
    #[serde(flatten)]
    ui: super::ui::Ui,
    notifications: serde_json::Value,
    alarm: serde_json::Value,
    focus: serde_json::Value,
    comfort: serde_json::Value,
    windows: serde_json::Value,
    calls: serde_json::Value,
}

pub fn valid_language(code: &str) -> bool {
    LANGUAGES.contains(&code)
}

pub fn valid_theme(name: &str) -> bool {
    THEMES.contains(&name)
}

/// The accent in its stored form: `#rrggbb` in lower case (`#abc` and a missing
/// `#` are accepted), or empty for the theme's own. `None` when it is neither.
pub fn normalize_accent(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        return Some(String::new());
    }
    let h = t.strip_prefix('#').unwrap_or(t);
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match h.len() {
        3 => Some(format!(
            "#{}",
            h.chars()
                .flat_map(|c| [c, c])
                .collect::<String>()
                .to_ascii_lowercase()
        )),
        6 => Some(format!("#{}", h.to_ascii_lowercase())),
        _ => None,
    }
}

/// `de_DE.UTF-8` gives `de`; anything unknown or unset gives `en`.
pub fn language_from_locale(lang: Option<&str>) -> &'static str {
    let code = lang.unwrap_or("").split(['_', '.', '-', '@']).next();
    LANGUAGES
        .iter()
        .copied()
        .find(|l| Some(*l) == code)
        .unwrap_or("en")
}

impl Settings {
    pub fn defaults(lang: Option<&str>) -> Self {
        Self {
            language: language_from_locale(lang).into(),
            theme: "system".into(),
            accent: String::new(),
            require_quantum_safe: false,
            load_external_on_click: true,
            notification_hide_content: false,
            calls_hide_ip: false,
            ui: super::ui::Ui::default(),
            notifications: super::notify::NotifyPrefs::default(),
            alarm: super::alarm::AlarmPrefs::default(),
            focus: super::focus::FocusPrefs::default(),
            comfort: super::comfort::Comfort::default(),
            windows: super::winprefs::WinPrefs::default(),
            calls: super::callprefs::CallPrefs::default(),
        }
    }

    /// Reads the file; a missing, broken or incomplete file gives defaults,
    /// and so does each value that is wrong on its own.
    pub fn load(path: &Path, lang: Option<&str>) -> Self {
        let mut s = super::fsutil::read_bounded(path, MAX_FILE)
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .map_or_else(|| Self::defaults(lang), |v| Self::from_value(&v, lang));
        // A file that is there but cannot be read (broken, too big) is a profile of someone who
        // used the program: the first-start wizard is for a computer without any file.
        if path.exists() {
            s.ui.first_start_done = true;
        }
        s
    }

    /// The settings of a JSON object (the file, or the `gui` part of an
    /// exported file); every value that is missing or wrong gives its default.
    pub fn from_value(v: &serde_json::Value, lang: Option<&str>) -> Self {
        let mut s = Self::defaults(lang);
        let text = |k: &str| v.get(k).and_then(serde_json::Value::as_str);
        let flag = |k: &str, d: bool| v.get(k).and_then(serde_json::Value::as_bool).unwrap_or(d);
        if let Some(l) = text("language").filter(|l| valid_language(l)) {
            s.language = l.to_string();
        }
        if let Some(t) = text("theme").filter(|t| valid_theme(t)) {
            s.theme = t.to_string();
        }
        if let Some(a) = text("accent").and_then(normalize_accent) {
            s.accent = a;
        }
        s.require_quantum_safe = flag("requireQuantumSafe", s.require_quantum_safe);
        s.load_external_on_click = flag("loadExternalOnClick", s.load_external_on_click);
        s.notification_hide_content = flag("notificationHideContent", s.notification_hide_content);
        s.calls_hide_ip = flag("callsHideIp", s.calls_hide_ip);
        s.ui = super::ui::Ui::from_json(v);
        s.notifications = super::notify::NotifyPrefs::from_value(
            v.get("notifications").unwrap_or(&serde_json::Value::Null),
        );
        s.alarm = super::alarm::AlarmPrefs::from_value(
            v.get("alarm").unwrap_or(&serde_json::Value::Null),
        );
        s.focus = super::focus::FocusPrefs::from_value(
            v.get("focus").unwrap_or(&serde_json::Value::Null),
        );
        s.comfort = super::comfort::Comfort::from_value(
            v.get("comfort").unwrap_or(&serde_json::Value::Null),
        );
        s.windows = super::winprefs::WinPrefs::from_value(
            v.get("windows").unwrap_or(&serde_json::Value::Null),
        );
        s.calls = super::callprefs::CallPrefs::from_value(
            v.get("calls").unwrap_or(&serde_json::Value::Null),
        );
        s
    }

    /// What the file holds, as a JSON object.
    pub fn to_value(&self) -> serde_json::Value {
        let file = File {
            language: Some(self.language.clone()),
            theme: Some(self.theme.clone()),
            accent: Some(self.accent.clone()),
            require_quantum_safe: Some(self.require_quantum_safe),
            load_external_on_click: Some(self.load_external_on_click),
            notification_hide_content: Some(self.notification_hide_content),
            calls_hide_ip: Some(self.calls_hide_ip),
            ui: self.ui.clone(),
            notifications: self.notifications.to_value(),
            alarm: self.alarm.to_value(),
            focus: self.focus.to_value(),
            comfort: self.comfort.to_value(),
            windows: self.windows.to_value(),
            calls: self.calls.to_value(),
        };
        serde_json::to_value(file).unwrap_or_default()
    }

    /// Writes the file atomically (private, temporary file then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut text = serde_json::to_string_pretty(&self.to_value())?;
        text.push('\n');
        super::fsutil::write_private_atomic(path, text.as_bytes())
    }
}

/// A fresh, empty test folder `whinchat-gui-test-<pid>-<name>` in the temp folder. It is
/// removed with what is in it when the last clone is dropped, also when the test fails, and
/// once more when the test process exits.
#[cfg(test)]
pub fn temp_dir(name: &str) -> TempDir {
    let d = std::env::temp_dir().join(format!("whinchat-gui-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    // A background write of a core that outlives its test can make the folder again.
    whinchat_protocol::paths::remove_at_exit(d.clone());
    TempDir(std::sync::Arc::new(TempDirOwner(d)))
}

/// See [`temp_dir`]; clones share the folder (a restarted core keeps the files of the first).
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct TempDir(std::sync::Arc<TempDirOwner>);

#[cfg(test)]
#[derive(Debug)]
pub struct TempDirOwner(std::path::PathBuf);

#[cfg(test)]
impl Drop for TempDirOwner {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
impl std::ops::Deref for TempDir {
    type Target = std::path::PathBuf;
    fn deref(&self) -> &Self::Target {
        &self.0.0
    }
}

#[cfg(test)]
impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0.0
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn language_comes_from_the_locale() {
        assert_eq!(language_from_locale(Some("de_DE.UTF-8")), "de");
        assert_eq!(language_from_locale(Some("de")), "de");
        assert_eq!(language_from_locale(Some("en_US.UTF-8")), "en");
        assert_eq!(language_from_locale(Some("fr_FR.UTF-8")), "fr");
        assert_eq!(language_from_locale(Some("fr")), "fr");
        assert_eq!(language_from_locale(Some("es_ES.UTF-8")), "en");
        assert_eq!(language_from_locale(Some("C")), "en");
        assert_eq!(language_from_locale(None), "en");
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = temp_dir("settings-roundtrip");
        let path = dir.join("sub").join("gui.json");
        let s = Settings {
            language: "de".into(),
            theme: "dark".into(),
            accent: "#3a6593".into(),
            require_quantum_safe: true,
            load_external_on_click: false,
            notification_hide_content: true,
            calls_hide_ip: true,
            ui: super::super::ui::Ui {
                font_scale: 140,
                compact: true,
                split: true,
                split_ratio: 40,
                send_mode: "ctrl-enter".into(),
                reduced_motion: "on".into(),
                show_abbr: true,
                restore_windows: false,
                format_bar: false,
                first_start_done: true,
                system_reduced_motion: false,
            },
            notifications: {
                let mut n = super::super::notify::NotifyPrefs {
                    close_to_tray: true,
                    ..Default::default()
                };
                n.set_enabled("w", false);
                n
            },
            alarm: {
                let mut a = super::super::alarm::AlarmPrefs {
                    enabled: true,
                    ..Default::default()
                };
                a.add_keyword("outage", true);
                a
            },
            focus: super::super::focus::FocusPrefs {
                profiles: vec![super::super::focus::Profile {
                    id: "p1".into(),
                    name: "Focus".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            comfort: {
                let mut c = super::super::comfort::Comfort::default();
                c.use_emoji("\u{1F44D}");
                c
            },
            windows: {
                let mut w = super::super::winprefs::WinPrefs::default();
                w.set_open("a1", "c1", true);
                w.set_geometry(
                    "a1",
                    "c1",
                    super::super::winprefs::Geometry::checked(10, 20, 400, 500).unwrap(),
                );
                w
            },
            calls: {
                let mut c = super::super::callprefs::CallPrefs::default();
                c.set("ringVolume", "35");
                c
            },
        };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path, Some("en")), s);
        assert!(!dir.join("sub").join("gui.json.tmp").exists());
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["language"], "de");
        assert_eq!(json["theme"], "dark");
        assert_eq!(json["accent"], "#3a6593");
        assert_eq!(json["requireQuantumSafe"], true);
        assert_eq!(json["comfort"]["recentEmoji"][0], "\u{1F44D}");
    }

    #[test]
    fn only_a_profile_without_a_settings_file_is_new() {
        let dir = temp_dir("settings-first-start");
        let path = dir.join("gui.json");
        assert!(!Settings::load(&path, None).ui.first_start_done, "no file");
        assert!(!Settings::defaults(None).ui.first_start_done);
        for text in [r#"{"theme":"dark"}"#, "{}", "not json", ""] {
            std::fs::write(&path, text).unwrap();
            assert!(Settings::load(&path, None).ui.first_start_done, "{text:?}");
        }
        // The flag is written and read back.
        let mut s = Settings::defaults(None);
        s.save(&path).unwrap();
        assert!(
            Settings::load(&path, None).ui.first_start_done,
            "the file exists now"
        );
        s.ui.first_start_done = true;
        s.save(&path).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["firstStartDone"], true);
        std::fs::write(&path, r#"{"firstStartDone":false}"#).unwrap();
        assert!(
            !Settings::from_value(&json!({"firstStartDone": false}), None)
                .ui
                .first_start_done
        );
    }

    #[test]
    fn theme_names_are_validated() {
        assert!(valid_theme("high-contrast-dark") && valid_theme("system"));
        assert!(!valid_theme("hc-dark") && !valid_theme(""));
    }

    #[test]
    fn the_accent_is_a_hex_colour_or_empty() {
        let n = |t: &str| normalize_accent(t);
        assert_eq!(n("#A8430A").as_deref(), Some("#a8430a"));
        assert_eq!(n("abc").as_deref(), Some("#aabbcc"));
        assert_eq!(n("  ").as_deref(), Some(""));
        for bad in ["#12345", "#12345g", "red", "#1234567", "##aabbcc", "#ÄÄÄ"] {
            assert!(n(bad).is_none(), "{bad}");
        }
        let dir = temp_dir("settings-accent");
        let path = dir.join("gui.json");
        std::fs::write(&path, r##"{"accent":"#C2570C"}"##).unwrap();
        assert_eq!(Settings::load(&path, None).accent, "#c2570c");
        std::fs::write(&path, r#"{"accent":"orange"}"#).unwrap();
        assert_eq!(Settings::load(&path, None).accent, "");
    }

    #[test]
    fn privacy_defaults_are_the_careful_ones() {
        let s = Settings::defaults(None);
        assert!(
            !s.require_quantum_safe && s.load_external_on_click && !s.notification_hide_content
        );
        // Hiding the address in calls is the person's choice: off until they turn it on.
        assert!(!s.calls_hide_ip);
        let dir = temp_dir("settings-privacy");
        let path = dir.join("gui.json");
        std::fs::write(
            &path,
            r#"{"loadExternalOnClick":false,"requireQuantumSafe":"yes"}"#,
        )
        .unwrap();
        let s = Settings::load(&path, None);
        assert!(!s.load_external_on_click && !s.require_quantum_safe);
    }

    #[test]
    fn missing_broken_or_invalid_files_give_defaults() {
        let dir = temp_dir("settings-broken");
        let path = dir.join("gui.json");
        assert_eq!(
            Settings::load(&path, Some("de_DE")),
            Settings::defaults(Some("de"))
        );
        std::fs::write(&path, "not json").unwrap();
        // A file that exists means the first start is over, however broken it is.
        let mut broken = Settings::defaults(None);
        broken.ui.first_start_done = true;
        assert_eq!(Settings::load(&path, None), broken);
        std::fs::write(&path, r#"{"language":"xx","theme":"dark"}"#).unwrap();
        let s = Settings::load(&path, Some("de"));
        assert_eq!((s.language.as_str(), s.theme.as_str()), ("de", "dark"));
        std::fs::write(&path, r#"{"theme":"neon"}"#).unwrap();
        assert_eq!(Settings::load(&path, None).theme, "system");
    }

    #[test]
    fn a_full_list_of_mutes_and_marks_does_not_cost_the_other_settings() {
        let dir = temp_dir("settings-full");
        let path = dir.join("gui.json");
        let mut s = Settings::defaults(None);
        s.theme = "dark".into();
        for i in 0..super::super::comfort::MAX_ENTRIES {
            // Keys of the size a Matrix room has.
            let key = format!("matrix:profile-{i:04}|!{}:example.invalid", "r".repeat(40));
            s.comfort
                .mute(&key, super::super::comfort::MuteFor::Forever, 1);
            s.comfort.set_marked_unread(&key, true);
        }
        s.save(&path).unwrap();
        let back = Settings::load(&path, None);
        assert_eq!(back.theme, "dark", "the settings are still read");
        assert_eq!(back.comfort, s.comfort);
    }

    #[test]
    fn a_file_over_the_bound_is_not_read() {
        let dir = temp_dir("settings-big");
        let path = dir.join("gui.json");
        let pad = " ".repeat(usize::try_from(MAX_FILE).unwrap());
        std::fs::write(&path, format!(r#"{{"theme":"dark"{pad}}}"#)).unwrap();
        assert_eq!(Settings::load(&path, None).theme, "system");
        std::fs::write(&path, r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(Settings::load(&path, None).theme, "dark");
    }
}
