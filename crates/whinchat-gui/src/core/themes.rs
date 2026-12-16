//! The built-in theme files (`qml/themes/<id>.json`, schema in `docs/themes.md`),
//! embedded in the binary. The QML side parses and validates them; a user theme
//! will take the same road, as JSON text, once it can be loaded from a file.

/// The JSON text of the built-in theme `id`; none for `system` and unknown names.
pub fn builtin(id: &str) -> Option<&'static str> {
    Some(match id {
        "light" => include_str!("../../qml/themes/light.json"),
        "dark" => include_str!("../../qml/themes/dark.json"),
        "high-contrast-light" => include_str!("../../qml/themes/high-contrast-light.json"),
        "high-contrast-dark" => include_str!("../../qml/themes/high-contrast-dark.json"),
        "solarized-light" => include_str!("../../qml/themes/solarized-light.json"),
        "solarized-dark" => include_str!("../../qml/themes/solarized-dark.json"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::THEMES;

    #[test]
    fn every_theme_name_has_a_file_with_its_id() {
        for t in THEMES.iter().filter(|t| **t != "system") {
            let text = builtin(t).unwrap_or_else(|| panic!("{t}"));
            let v: serde_json::Value = serde_json::from_str(text).unwrap();
            assert_eq!(v["id"], *t);
            assert_eq!(v["version"], 1);
        }
        assert!(builtin("system").is_none() && builtin("../light").is_none());
    }

    #[test]
    fn there_is_no_theme_file_without_a_name() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("qml/themes");
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), THEMES.len() - 1);
    }
}
