//! The settings file: language and theme, as JSON. No secrets in there.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const LANGUAGES: &[&str] = &["en", "de"];
pub const THEMES: &[&str] = &["system", "light", "dark"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub language: String,
    pub theme: String,
}

/// What the file holds; a missing or unknown value falls back to the default.
#[derive(Serialize, Deserialize)]
struct File {
    language: Option<String>,
    theme: Option<String>,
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

/// `$XDG_CONFIG_HOME/whinchat/gui.json`, else `~/.config/whinchat/gui.json`.
pub fn default_path(xdg_config_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    let base = match (xdg_config_home, home) {
        (Some(x), _) if Path::new(x).is_absolute() => PathBuf::from(x),
        (_, Some(h)) if !h.is_empty() => Path::new(h).join(".config"),
        _ => return None,
    };
    Some(base.join("whinchat").join("gui.json"))
}

impl Settings {
    pub fn defaults(lang: Option<&str>) -> Self {
        Self {
            language: language_from_locale(lang).into(),
            theme: "system".into(),
        }
    }

    /// Reads the file; a missing, broken or incomplete file gives defaults.
    pub fn load(path: &Path, lang: Option<&str>) -> Self {
        let mut s = Self::defaults(lang);
        let file = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<File>(&t).ok());
        if let Some(f) = file {
            if let Some(l) = f.language.filter(|l| valid_language(l)) {
                s.language = l;
            }
            if let Some(t) = f.theme.filter(|t| valid_theme(t)) {
                s.theme = t;
            }
        }
        s
    }

    /// Writes the file atomically: a temporary file next to it, then a rename.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(dir)?;
        let file = File {
            language: Some(self.language.clone()),
            theme: Some(self.theme.clone()),
        };
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(serde_json::to_string_pretty(&file)?.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
pub fn temp_dir(name: &str) -> PathBuf {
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
    fn default_path_follows_xdg() {
        assert_eq!(
            default_path(Some("/x/cfg"), Some("/home/u")),
            Some("/x/cfg/whinchat/gui.json".into())
        );
        assert_eq!(
            default_path(Some("relative"), Some("/home/u")),
            Some("/home/u/.config/whinchat/gui.json".into())
        );
        assert_eq!(
            default_path(None, Some("/home/u")),
            Some("/home/u/.config/whinchat/gui.json".into())
        );
        assert_eq!(default_path(None, None), None);
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = temp_dir("settings-roundtrip");
        let path = dir.join("sub").join("gui.json");
        let s = Settings {
            language: "de".into(),
            theme: "dark".into(),
        };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path, Some("en")), s);
        assert!(!dir.join("sub").join("gui.json.tmp").exists());
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["language"], "de");
        assert_eq!(json["theme"], "dark");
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
}
