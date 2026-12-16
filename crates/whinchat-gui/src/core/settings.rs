//! The settings file: language, theme and the global privacy switches, as
//! JSON (private file). No secrets in there.

use std::path::Path;

use serde::Serialize;

pub const LANGUAGES: &[&str] = &["en", "de"];
pub const THEMES: &[&str] = &["system", "light", "dark"];
/// The settings file is a few lines; a bigger one is not ours.
const MAX_FILE: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub language: String,
    pub theme: String,
    /// Only connections with a post-quantum key exchange (default off).
    pub require_quantum_safe: bool,
    /// Images, link previews and GIFs from other hosts load only on click.
    pub load_external_on_click: bool,
    /// Notifications show no message text.
    pub notification_hide_content: bool,
}

/// What the file holds, as a writer sees it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct File {
    language: Option<String>,
    theme: Option<String>,
    require_quantum_safe: Option<bool>,
    load_external_on_click: Option<bool>,
    notification_hide_content: Option<bool>,
}

pub fn valid_language(code: &str) -> bool {
    LANGUAGES.contains(&code)
}

pub fn valid_theme(name: &str) -> bool {
    THEMES.contains(&name)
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
            require_quantum_safe: false,
            load_external_on_click: true,
            notification_hide_content: false,
        }
    }

    /// Reads the file; a missing, broken or incomplete file gives defaults,
    /// and so does each value that is wrong on its own.
    pub fn load(path: &Path, lang: Option<&str>) -> Self {
        let mut s = Self::defaults(lang);
        let Some(v) = super::fsutil::read_bounded(path, MAX_FILE)
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            return s;
        };
        let text = |k: &str| v.get(k).and_then(serde_json::Value::as_str);
        let flag = |k: &str, d: bool| v.get(k).and_then(serde_json::Value::as_bool).unwrap_or(d);
        if let Some(l) = text("language").filter(|l| valid_language(l)) {
            s.language = l.to_string();
        }
        if let Some(t) = text("theme").filter(|t| valid_theme(t)) {
            s.theme = t.to_string();
        }
        s.require_quantum_safe = flag("requireQuantumSafe", s.require_quantum_safe);
        s.load_external_on_click = flag("loadExternalOnClick", s.load_external_on_click);
        s.notification_hide_content = flag("notificationHideContent", s.notification_hide_content);
        s
    }

    /// Writes the file atomically (private, temporary file then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let file = File {
            language: Some(self.language.clone()),
            theme: Some(self.theme.clone()),
            require_quantum_safe: Some(self.require_quantum_safe),
            load_external_on_click: Some(self.load_external_on_click),
            notification_hide_content: Some(self.notification_hide_content),
        };
        let mut text = serde_json::to_string_pretty(&file)?;
        text.push('\n');
        super::fsutil::write_private_atomic(path, text.as_bytes())
    }
}

#[cfg(test)]
pub fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("whinchat-gui-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_comes_from_the_locale() {
        assert_eq!(language_from_locale(Some("de_DE.UTF-8")), "de");
        assert_eq!(language_from_locale(Some("de")), "de");
        assert_eq!(language_from_locale(Some("en_US.UTF-8")), "en");
        assert_eq!(language_from_locale(Some("fr_FR.UTF-8")), "en");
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
            require_quantum_safe: true,
            load_external_on_click: false,
            notification_hide_content: true,
        };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path, Some("en")), s);
        assert!(!dir.join("sub").join("gui.json.tmp").exists());
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["language"], "de");
        assert_eq!(json["theme"], "dark");
        assert_eq!(json["requireQuantumSafe"], true);
    }

    #[test]
    fn privacy_defaults_are_the_careful_ones() {
        let s = Settings::defaults(None);
        assert!(
            !s.require_quantum_safe && s.load_external_on_click && !s.notification_hide_content
        );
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
        assert_eq!(Settings::load(&path, None), Settings::defaults(None));
        std::fs::write(&path, r#"{"language":"xx","theme":"dark"}"#).unwrap();
        let s = Settings::load(&path, Some("de"));
        assert_eq!((s.language.as_str(), s.theme.as_str()), ("de", "dark"));
        std::fs::write(&path, r#"{"theme":"neon"}"#).unwrap();
        assert_eq!(Settings::load(&path, None).theme, "system");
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
