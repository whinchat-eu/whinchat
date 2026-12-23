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

    /// The accent is a fill colour (2.8:1 on white in the light theme); text and state icons in
    /// the accent colour use `Theme.link`, the accent made readable on the surfaces. The sidebar
    /// (night colours, lines that name `night` or `sidebar`) keeps the accent: it is dark in every
    /// theme.
    #[test]
    fn no_text_or_icon_is_drawn_in_the_accent_fill_colour() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/qml");
        let mut bad = Vec::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.extension().is_none_or(|x| x != "qml") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            for (i, l) in lines.iter().enumerate() {
                let t = l.trim_start();
                let prop = if t.starts_with("Txt {")
                    || t.starts_with("Text {")
                    || t.starts_with("Label {")
                    || t.starts_with("Icon {")
                {
                    "color:"
                } else if t.starts_with("IconButton {") {
                    "iconColor:"
                } else {
                    continue;
                };
                let indent = l.len() - t.len();
                // The block's own properties: the lines below it that are indented one step more.
                for m in lines[i + 1..]
                    .iter()
                    .take_while(|m| m.trim().is_empty() || m.len() - m.trim_start().len() > indent)
                    .filter(|m| m.len() - m.trim_start().len() == indent + 4)
                {
                    let m = m.trim_start();
                    if m.starts_with(prop)
                        && !m.contains("night")
                        && !m.contains("sidebar")
                        && m.split("Theme.accent")
                            .skip(1)
                            .any(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
                    {
                        bad.push(format!("{}:{}", path.display(), i + 1));
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "text or icons in the accent fill colour: {bad:?}"
        );
    }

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
