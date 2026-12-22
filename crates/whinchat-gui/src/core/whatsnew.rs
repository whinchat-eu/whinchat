//! The "What's new" list of the help dialog. The text is `data/whatsnew.md`, built into the
//! program: nothing is read from the disk or the network. Lines that start with `- ` are the
//! items; everything else is a note for the people who maintain the file.

const TEXT: &str = include_str!("../../data/whatsnew.md");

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

/// The built-in list, as a JSON array of strings.
pub fn json() -> String {
    serde_json::to_string(&items_of(TEXT)).unwrap_or_else(|_| "[]".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_list_is_short_plain_and_not_empty() {
        let raw: Vec<&str> = TEXT.lines().filter(|l| l.starts_with("- ")).collect();
        let items = items_of(TEXT);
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
        let v: serde_json::Value = serde_json::from_str(&json()).unwrap();
        assert!(
            v.as_array()
                .unwrap()
                .iter()
                .all(serde_json::Value::is_string)
        );
    }
}
