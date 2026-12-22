//! The "What's new" list of the help dialog. The text is `data/whatsnew.md` (English) with
//! `whatsnew.de.md` and `whatsnew.fr.md`, built into the program: nothing is read from the disk or
//! the network. Lines that start with `- ` are the items; everything else is a note for the
//! people who maintain the files. The three files keep the same lines in the same order.

const TEXT: &str = include_str!("../../data/whatsnew.md");
const TEXT_DE: &str = include_str!("../../data/whatsnew.de.md");
const TEXT_FR: &str = include_str!("../../data/whatsnew.fr.md");

/// The file of a language (English for any other).
fn text_for(language: &str) -> &'static str {
    match language {
        "de" => TEXT_DE,
        "fr" => TEXT_FR,
        _ => TEXT,
    }
}

/// At most this many items are shown, and each is cut to the length.
const MAX_ITEMS: usize = 20;
const MAX_CHARS: usize = 160;

/// The items of `text`.
fn items_of(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("- "))
        .map(|l| l.trim().chars().take(MAX_CHARS).collect::<String>())
        .filter(|l| !l.is_empty())
        .take(MAX_ITEMS)
        .collect()
}

/// The built-in list in `language`, as a JSON array of strings.
pub fn json(language: &str) -> String {
    serde_json::to_string(&items_of(text_for(language))).unwrap_or_else(|_| "[]".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_list_is_short_plain_and_not_empty() {
        for language in ["en", "de", "fr"] {
            list_is_short_plain_and_not_empty(text_for(language));
        }
    }

    #[test]
    fn every_language_has_the_same_number_of_items() {
        let n = items_of(TEXT).len();
        assert_eq!(items_of(TEXT_DE).len(), n);
        assert_eq!(items_of(TEXT_FR).len(), n);
        assert_ne!(
            items_of(TEXT_DE),
            items_of(TEXT),
            "the German list is translated"
        );
        assert_ne!(
            items_of(TEXT_FR),
            items_of(TEXT),
            "the French list is translated"
        );
        assert_eq!(
            text_for("sv"),
            TEXT,
            "any other language shows the English list"
        );
    }

    fn list_is_short_plain_and_not_empty(text: &str) {
        let raw: Vec<&str> = text.lines().filter(|l| l.starts_with("- ")).collect();
        let items = items_of(text);
        assert!((5..=MAX_ITEMS).contains(&items.len()), "{}", items.len());
        assert_eq!(raw.len(), items.len(), "no item is dropped");
        for (line, item) in raw.iter().zip(&items) {
            assert!(line.chars().count() - 2 <= MAX_CHARS, "too long: {line}");
            assert!(!item.contains('`') && !item.contains("http"), "{item}");
        }
        let all = items.join("\n").to_ascii_lowercase();
        for bad in ["token", "password", "secret"] {
            assert!(!all.contains(bad), "{bad}");
        }
    }

    #[test]
    fn notes_and_overlong_lines_are_handled() {
        let text = format!("# Title\nnote\n- one\n-two\n- {}\n", "x".repeat(300));
        let items = items_of(&text);
        assert_eq!(items[0], "one");
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].chars().count(), MAX_CHARS);
        let many: String = (0..50).map(|i| format!("- n{i}\n")).collect();
        assert_eq!(items_of(&many).len(), MAX_ITEMS);
    }

    #[test]
    fn json_is_an_array_of_strings() {
        let v: serde_json::Value = serde_json::from_str(&json("de")).unwrap();
        assert!(
            v.as_array()
                .unwrap()
                .iter()
                .all(serde_json::Value::is_string)
        );
    }
}
