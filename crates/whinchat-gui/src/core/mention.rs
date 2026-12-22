//! Mentions between the composer and the backends.
//!
//! The composer keeps the people the person picked as pairs of the text that
//! stands for them (`@Anna Example`) and their id. When the message goes out,
//! [`resolve`] finds that text in the final message and makes the ranges the
//! trait wants. Nothing tracks positions while the person types: a mention whose
//! text was edited away is simply gone, and one that is still there is found,
//! wherever it moved. Ranges count Unicode scalar values (`char`s), as
//! `whinchat_protocol::Mention` says.

use serde::{Deserialize, Serialize};
use whinchat_protocol::{AccountId, Mention};

/// The most mentions in one message (both backends take at most 100).
pub const MAX_MENTIONS: usize = 100;

/// A person the composer picked: the text in the message and who it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picked {
    pub label: String,
    pub id: String,
}

/// The ranges of `picked` in `text`, left to right. A label is found where it
/// starts a word and is not followed by a letter or digit, and each place is
/// used once.
pub fn resolve(text: &str, picked: &[Picked]) -> Vec<Mention> {
    let chars: Vec<char> = text.chars().collect();
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let mut out = Vec::new();
    for p in picked.iter().take(MAX_MENTIONS) {
        let label: Vec<char> = p.label.chars().collect();
        if label.len() < 2 || label[0] != '@' || p.id.is_empty() || label.len() > chars.len() {
            continue;
        }
        let mut at = 0;
        while at + label.len() <= chars.len() {
            let end = at + label.len();
            let starts_word = at == 0 || !chars[at - 1].is_alphanumeric();
            let ends_word = end == chars.len() || !chars[end].is_alphanumeric();
            let free = taken.iter().all(|&(a, b)| end <= a || at >= b);
            if chars[at..end] == label[..] && starts_word && ends_word && free {
                taken.push((at, end));
                out.push(Mention {
                    start: at,
                    len: label.len(),
                    account_or_user_id: AccountId(p.id.clone()),
                });
                break;
            }
            at += 1;
        }
    }
    out.sort_by_key(|m| m.start);
    out
}

/// What `mentions` stand for in `text`, for editing a sent message: the text of
/// each range and the id. A range outside the text is dropped.
pub fn picked_of(text: &str, mentions: &[Mention]) -> Vec<Picked> {
    // Most messages name nobody: no copy of the text, which a long list of rows would pay for
    // on every change.
    if mentions.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    mentions
        .iter()
        .take(MAX_MENTIONS)
        .filter_map(|m| {
            let end = m.start.checked_add(m.len)?;
            let label: String = chars.get(m.start..end)?.iter().collect();
            (m.len > 0 && !m.account_or_user_id.0.is_empty()).then(|| Picked {
                label,
                id: m.account_or_user_id.0.clone(),
            })
        })
        .collect()
}

/// A picked list as the composer hands it over (JSON); what is broken is dropped.
pub fn parse_picked(json: &str) -> Vec<Picked> {
    if json.len() > 64 * 1024 {
        return Vec::new();
    }
    serde_json::from_str::<Vec<Picked>>(json).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pk(label: &str, id: &str) -> Picked {
        Picked {
            label: label.into(),
            id: id.into(),
        }
    }

    #[test]
    fn a_label_becomes_a_range_in_characters() {
        let m = resolve(
            "Hi @Zoë Ünal, and @Bo!",
            &[pk("@Bo", "u2"), pk("@Zoë Ünal", "u1")],
        );
        assert_eq!(m.len(), 2);
        assert_eq!(
            (m[0].start, m[0].len, m[0].account_or_user_id.0.as_str()),
            (3, 9, "u1")
        );
        assert_eq!(
            (m[1].start, m[1].len, m[1].account_or_user_id.0.as_str()),
            (18, 3, "u2")
        );
    }

    #[test]
    fn edited_away_and_partial_matches_are_dropped() {
        assert!(resolve("Hi Anna", &[pk("@Anna", "a")]).is_empty());
        assert!(resolve("mail@Anna.invalid", &[pk("@Anna", "a")]).is_empty());
        assert!(resolve("@Annabel", &[pk("@Ann", "a")]).is_empty());
        assert!(resolve("@Ann", &[pk("Ann", "a"), pk("@", "a"), pk("@Ann", "")]).is_empty());
    }

    #[test]
    fn the_same_person_twice_uses_each_place_once() {
        let m = resolve("@Al and @Al", &[pk("@Al", "a"), pk("@Al", "a")]);
        assert_eq!(m.iter().map(|m| m.start).collect::<Vec<_>>(), [0, 8]);
        // One entry, two places: only the first is a mention.
        assert_eq!(resolve("@Al and @Al", &[pk("@Al", "a")]).len(), 1);
    }

    #[test]
    fn the_ranges_read_back_into_the_picked_list() {
        let text = "Hi @Zoë, ok";
        let m = resolve(text, &[pk("@Zoë", "u1")]);
        assert_eq!(picked_of(text, &m), vec![pk("@Zoë", "u1")]);
        let bad = [Mention {
            start: 50,
            len: 3,
            account_or_user_id: AccountId("x".into()),
        }];
        assert!(picked_of(text, &bad).is_empty());
        let huge = [Mention {
            start: usize::MAX,
            len: 2,
            account_or_user_id: AccountId("x".into()),
        }];
        assert!(picked_of(text, &huge).is_empty());
    }

    #[test]
    fn the_composers_json_is_read_defensively() {
        assert_eq!(
            parse_picked(r#"[{"label":"@A","id":"x"}]"#),
            vec![pk("@A", "x")]
        );
        assert!(parse_picked("nonsense").is_empty());
        assert!(parse_picked(r#"[{"label":1}]"#).is_empty());
    }

    #[test]
    fn at_most_a_hundred_mentions() {
        let text = "@a ".repeat(150);
        let picked: Vec<Picked> = (0..150).map(|_| pk("@a", "x")).collect();
        assert_eq!(resolve(&text, &picked).len(), MAX_MENTIONS);
    }
}
