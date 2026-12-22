// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Mattermost names its emoji (`+1`, `tada`); the interface sends and shows the characters.
//! This is the table for the common ones. A reaction with a name that is not in it (a custom
//! emoji of the server) is shown as `:name:`; a character that is not in it cannot be sent.

/// The emoji and the names Mattermost knows them by (the first is the one sent).
const TABLE: &[(&str, &[&str])] = &[
    ("👍", &["+1", "thumbsup"]),
    ("👎", &["-1", "thumbsdown"]),
    ("❤", &["heart"]),
    ("😀", &["grinning"]),
    ("😄", &["smile"]),
    ("😁", &["grin"]),
    ("😂", &["joy"]),
    ("🤣", &["rofl"]),
    ("😊", &["blush"]),
    ("🙂", &["slightly_smiling_face"]),
    ("😉", &["wink"]),
    ("😍", &["heart_eyes"]),
    ("😘", &["kissing_heart"]),
    ("😎", &["sunglasses"]),
    ("🤔", &["thinking_face", "thinking"]),
    ("😅", &["sweat_smile"]),
    ("😮", &["open_mouth"]),
    ("😢", &["cry"]),
    ("😭", &["sob"]),
    ("😡", &["rage"]),
    ("😱", &["scream"]),
    ("🙄", &["roll_eyes"]),
    ("😴", &["sleeping"]),
    ("🎉", &["tada"]),
    ("🙏", &["pray"]),
    ("👀", &["eyes"]),
    ("🔥", &["fire"]),
    ("✅", &["white_check_mark"]),
    ("❌", &["x"]),
    ("⭐", &["star"]),
    ("✨", &["sparkles"]),
    ("💯", &["100"]),
    ("🚀", &["rocket"]),
    ("💡", &["bulb"]),
    ("🙌", &["raised_hands"]),
    ("👏", &["clap"]),
    ("👌", &["ok_hand"]),
    ("💪", &["muscle"]),
    ("🤝", &["handshake"]),
    ("👋", &["wave"]),
    ("☕", &["coffee"]),
    ("🍕", &["pizza"]),
    ("🎂", &["birthday"]),
    ("💔", &["broken_heart"]),
    ("⚠", &["warning"]),
    ("❓", &["question"]),
    ("❗", &["exclamation"]),
    ("➕", &["heavy_plus_sign"]),
    ("➖", &["heavy_minus_sign"]),
    ("🐛", &["bug"]),
];

/// The variation selector some systems add after a symbol.
fn bare(s: &str) -> String {
    s.chars().filter(|c| *c != '\u{fe0f}').collect()
}

/// The name Mattermost knows `glyph` by, if the table has it.
pub fn name_of(glyph: &str) -> Option<&'static str> {
    let g = bare(glyph.trim());
    TABLE.iter().find(|(e, _)| *e == g).map(|(_, n)| n[0])
}

/// What to show for the reaction `name`: the character, or `:name:` for a name the table lacks.
/// A skin tone (`+1::skin-tone-3`) is dropped.
pub fn glyph(name: &str) -> String {
    let base = name.split("::").next().unwrap_or(name);
    TABLE
        .iter()
        .find(|(_, n)| n.contains(&base))
        .map_or_else(|| format!(":{base}:"), |(e, _)| (*e).to_string())
}

/// Whether `name` can go into a path or a body as an emoji name.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_characters_round_trip() {
        for (e, names) in TABLE {
            assert_eq!(name_of(e), Some(names[0]), "{e}");
            assert_eq!(glyph(names[0]), *e);
            assert!(names.iter().all(|n| valid_name(n)));
        }
    }

    #[test]
    fn a_selector_a_skin_tone_and_an_unknown_name() {
        assert_eq!(name_of("❤\u{fe0f}"), Some("heart"));
        assert_eq!(glyph("thumbsup::skin-tone-2"), "👍");
        assert_eq!(glyph("party_parrot"), ":party_parrot:");
        assert_eq!(name_of("🦄"), None);
        assert!(!valid_name("a/b") && !valid_name("") && !valid_name("a b"));
    }
}
