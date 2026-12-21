//! The parts of a search that are not words: the person, the kind of attachment, and the
//! reader of the filters the interface sends (`filtersJson`, see `docs/gui-contract.md`).
//!
//! A person is named by the account and a stable key: the id the service gives the writer, or
//! `name:<lower case name>` for a writer without an id (the same keys as the contact book,
//! `contacts/book.rs`). Nothing here reads the index or the disk.

use super::index::Filters;

/// The most people one filter names.
pub const MAX_PEOPLE: usize = 64;
/// The most accounts one filter names.
pub const MAX_ACCOUNTS: usize = 256;
/// The longest account key, person key or sender text of a filter, in characters.
pub const MAX_FIELD_CHARS: usize = 256;
/// The longest sender text.
pub const MAX_SENDER_CHARS: usize = 100;

/// One person of one account.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Who {
    /// The account key.
    pub account: String,
    /// The writer's id, or `name:<lower case name>`.
    pub person: String,
}

/// The key a writer is known under in the index: the id when the service gave one.
pub fn person_key(sender_id: Option<&str>, name: &str) -> String {
    match sender_id.filter(|i| !i.is_empty()) {
        Some(id) => id.to_string(),
        None => format!("name:{}", name.trim().to_lowercase()),
    }
}

/// Whether a message of this writer belongs to the person named by `key`.
pub fn key_matches(key: &str, sender_id: Option<&str>, name: &str) -> bool {
    match sender_id.filter(|i| !i.is_empty()) {
        Some(id) => id == key,
        None => key
            .strip_prefix("name:")
            .is_some_and(|n| n == name.trim().to_lowercase()),
    }
}

/// The kind of an attached file, from the ending of its name (the cache keeps no bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachKind {
    Image,
    Audio,
    Video,
    Document,
    Archive,
    Other,
}

impl AttachKind {
    pub const ALL: [Self; 6] = [
        Self::Image,
        Self::Audio,
        Self::Video,
        Self::Document,
        Self::Archive,
        Self::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Document => "document",
            Self::Archive => "archive",
            Self::Other => "other",
        }
    }

    /// `None` for an unknown name (and for `any`, which is no restriction).
    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == s)
    }

    /// The kind of a file name; a name without an ending, or with an unknown one, is `Other`.
    pub fn of_file(name: &str) -> Self {
        let ext = match name.rsplit_once('.') {
            Some((_, ext)) => ext.to_ascii_lowercase(),
            None => return Self::Other,
        };
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "jpe" | "gif" | "webp" | "bmp" | "svg" | "heic" | "heif"
            | "avif" | "tif" | "tiff" | "ico" => Self::Image,
            "mp3" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "flac" | "wav" | "wma" | "amr" => {
                Self::Audio
            }
            "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "mpg" | "mpeg" | "3gp" => {
                Self::Video
            }
            "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "xls" | "xlsx" | "ods"
            | "csv" | "ppt" | "pptx" | "odp" | "epub" | "tex" => Self::Document,
            "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" => Self::Archive,
            _ => Self::Other,
        }
    }
}

/// A person the index knows, for the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonRow {
    pub account: String,
    /// The key to filter by (`Who::person`).
    pub person: String,
    /// The name the writer used last.
    pub name: String,
    /// How many messages of this person the index holds.
    pub messages: usize,
}

fn string_list(v: &serde_json::Value, key: &str, max: usize) -> Vec<String> {
    v[key].as_array().map_or_else(Vec::new, |a| {
        a.iter()
            .filter_map(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .take(max)
            .map(|s| s.chars().take(MAX_FIELD_CHARS).collect())
            .collect()
    })
}

/// Reads the filters of the interface. `accounts_in_area` tells the accounts of an area.
/// Anything wrong or unknown means no restriction by that key, except an area without accounts,
/// which gives `None` (nothing can match). Times that are not positive whole numbers are no
/// restriction; a range whose start is after its end is kept as it is and matches nothing.
pub fn parse_filters(
    json: &str,
    accounts_in_area: &dyn Fn(&str) -> Vec<String>,
) -> Option<Filters> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or(serde_json::Value::Null);
    let mut accounts = string_list(&v, "accounts", MAX_ACCOUNTS);
    if let Some(area) = v["area"].as_str().filter(|a| !a.is_empty()) {
        let in_area = accounts_in_area(area);
        accounts = if accounts.is_empty() {
            in_area
        } else {
            accounts
                .into_iter()
                .filter(|a| in_area.contains(a))
                .collect()
        };
        if accounts.is_empty() {
            return None;
        }
    }
    let conversation = match (
        v["conversation"]["accountId"].as_str(),
        v["conversation"]["convId"].as_str(),
    ) {
        (Some(a), Some(c)) if !a.is_empty() && !c.is_empty() => {
            Some((a.to_string(), c.to_string()))
        }
        _ => None,
    };
    let time = |k: &str| v[k].as_i64().filter(|t| *t > 0);
    let people = v["people"].as_array().map_or_else(Vec::new, |a| {
        a.iter()
            .filter_map(|p| {
                let (account, person) = (p["accountId"].as_str()?, p["person"].as_str()?);
                (!account.is_empty() && !person.is_empty()).then(|| Who {
                    account: account.chars().take(MAX_FIELD_CHARS).collect(),
                    person: person.chars().take(MAX_FIELD_CHARS).collect(),
                })
            })
            .take(MAX_PEOPLE)
            .collect()
    });
    Some(Filters {
        accounts,
        conversation,
        sender: v["sender"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(MAX_SENDER_CHARS)
            .collect(),
        people,
        from_ms: time("fromMs"),
        to_ms: time("toMs"),
        has_attachment: v["hasAttachment"].as_bool().unwrap_or(false),
        attachment: v["attachmentKind"].as_str().and_then(AttachKind::from_name),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_area(_: &str) -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn kinds_follow_the_ending_of_the_name() {
        use AttachKind::*;
        for (name, kind) in [
            ("photo.JPG", Image),
            ("a.b.png", Image),
            ("voice.opus", Audio),
            ("clip.MP4", Video),
            ("report.pdf", Document),
            ("backup.tar", Archive),
            ("archive.7z", Archive),
            ("README", Other),
            ("noext.", Other),
            (".hidden", Other),
            ("", Other),
            ("weird.exe", Other),
        ] {
            assert_eq!(AttachKind::of_file(name), kind, "{name}");
        }
        for k in AttachKind::ALL {
            assert_eq!(AttachKind::from_name(k.name()), Some(k));
        }
        assert_eq!(AttachKind::from_name("any"), None);
        assert_eq!(AttachKind::from_name(""), None);
    }

    #[test]
    fn a_person_key_is_the_id_or_the_lower_case_name() {
        assert_eq!(person_key(Some("u1"), "Ada"), "u1");
        assert_eq!(person_key(Some(""), " Ada Lovelace "), "name:ada lovelace");
        assert_eq!(person_key(None, "Ada"), "name:ada");
        assert!(key_matches("u1", Some("u1"), "Whoever"));
        assert!(!key_matches("u1", Some("u2"), "u1"));
        assert!(
            !key_matches("name:ada", Some("u1"), "Ada"),
            "an id wins over a name"
        );
        assert!(key_matches("name:ada", None, " ADA "));
        assert!(!key_matches("ada", None, "ada"));
    }

    #[test]
    fn the_filters_are_read_with_limits_and_defaults() {
        let f = parse_filters("{}", &no_area).unwrap();
        assert_eq!(f, Filters::default());
        assert_eq!(
            parse_filters("not json", &no_area).unwrap(),
            Filters::default()
        );
        assert_eq!(
            parse_filters("[1,2]", &no_area).unwrap(),
            Filters::default()
        );
        let f = parse_filters(
            r#"{"accounts":["a","",5,"b"],"fromMs":5,"toMs":-1,"hasAttachment":true,
                "attachmentKind":"image","sender":"x",
                "people":[{"accountId":"a","person":"u1"},{"accountId":"","person":"u2"},{"accountId":"a"},7]}"#,
            &no_area,
        )
        .unwrap();
        assert_eq!(f.accounts, ["a", "b"]);
        assert_eq!((f.from_ms, f.to_ms), (Some(5), None));
        assert!(f.has_attachment);
        assert_eq!(f.attachment, Some(AttachKind::Image));
        assert_eq!(
            f.people,
            [Who {
                account: "a".into(),
                person: "u1".into()
            }]
        );
        // Unknown kinds and "any" are no restriction.
        for k in ["any", "", "nonsense", "IMAGE"] {
            let j = format!(r#"{{"attachmentKind":"{k}"}}"#);
            assert_eq!(parse_filters(&j, &no_area).unwrap().attachment, None, "{k}");
        }
    }

    #[test]
    fn an_area_narrows_the_accounts_and_an_empty_area_matches_nothing() {
        let area = |a: &str| {
            if a == "work" {
                vec!["a".to_string(), "b".to_string()]
            } else {
                Vec::new()
            }
        };
        let f = parse_filters(r#"{"area":"work"}"#, &area).unwrap();
        assert_eq!(f.accounts, ["a", "b"]);
        let f = parse_filters(r#"{"area":"work","accounts":["b","z"]}"#, &area).unwrap();
        assert_eq!(f.accounts, ["b"]);
        assert!(parse_filters(r#"{"area":"gone"}"#, &area).is_none());
        assert!(parse_filters(r#"{"area":"work","accounts":["z"]}"#, &area).is_none());
    }

    #[test]
    fn hostile_filters_are_bounded() {
        // Times that are not positive integers fit no restriction; huge ones are kept.
        let f = parse_filters(
            r#"{"fromMs":1e30,"toMs":"9","people":"x","accounts":{"a":1}}"#,
            &no_area,
        )
        .unwrap();
        assert_eq!((f.from_ms, f.to_ms), (None, None));
        assert!(f.people.is_empty() && f.accounts.is_empty());
        let f = parse_filters(&format!(r#"{{"fromMs":1,"toMs":{}}}"#, i64::MAX), &no_area).unwrap();
        assert_eq!((f.from_ms, f.to_ms), (Some(1), Some(i64::MAX)));
        // Lists and fields are cut.
        let many: Vec<String> = (0..1000)
            .map(|i| format!(r#"{{"accountId":"a{i}","person":"{}"}}"#, "p".repeat(5000)))
            .collect();
        let accounts: Vec<String> = (0..1000).map(|i| format!("\"a{i}\"")).collect();
        let j = format!(
            r#"{{"people":[{}],"accounts":[{}],"sender":"{}"}}"#,
            many.join(","),
            accounts.join(","),
            "s".repeat(10_000)
        );
        let f = parse_filters(&j, &no_area).unwrap();
        assert_eq!(f.people.len(), MAX_PEOPLE);
        assert!(
            f.people
                .iter()
                .all(|p| p.person.chars().count() == MAX_FIELD_CHARS)
        );
        assert_eq!(f.accounts.len(), MAX_ACCOUNTS);
        assert_eq!(f.sender.chars().count(), MAX_SENDER_CHARS);
    }
}
