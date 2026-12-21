//! Suggestions: entries of different accounts that may be one person. They are hints for the
//! "Suggestions" list and are never applied by themselves; a pair the person dismissed does not
//! come again.

use std::collections::{BTreeMap, HashMap};

use super::book::{Book, Entry};

/// The most suggestions listed.
pub const MAX_SUGGESTIONS: usize = 200;
/// A group of entries that look alike beyond this size is noise, not a hint.
const MAX_GROUP: usize = 40;
/// Names are compared up to this many characters.
const NAME_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    SimilarName,
    SimilarId,
    SameName,
    SameDetail,
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Self::SimilarName => "similar-name",
            Self::SimilarId => "similar-id",
            Self::SameName => "same-name",
            Self::SameDetail => "same-detail",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub a: String,
    pub b: String,
    pub why: Why,
}

/// A name for comparing: lower case, one space between the words, no punctuation at the ends.
pub fn norm_name(name: &str) -> String {
    let lower: String = name
        .chars()
        .take(NAME_CHARS * 2)
        .collect::<String>()
        .to_lowercase();
    lower
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(NAME_CHARS)
        .collect()
}

/// An address or a number for comparing; empty for a text that is neither.
pub fn norm_detail(detail: &str) -> String {
    let d = detail.trim().to_lowercase();
    if d.contains('@') && d.len() >= 5 {
        return d.trim_start_matches("mailto:").to_string();
    }
    let digits: String = d.chars().filter(char::is_ascii_digit).collect();
    // A phone number: at least seven digits, and nothing but number signs in the text.
    if digits.len() >= 7
        && d.chars()
            .all(|c| c.is_ascii_digit() || " +-()./".contains(c))
    {
        return digits.trim_start_matches('0').to_string();
    }
    String::new()
}

/// The handle of a user id: `@alice:example.org` and `alice@example.org` give `alice`; ids of the
/// kinds that are no handles (`dm:`, `name:`) give nothing.
fn handle(person: &str) -> Option<String> {
    if person.starts_with("dm:") || person.starts_with("name:") {
        return None;
    }
    let p = person.trim_start_matches('@');
    let h = p.split([':', '@']).next()?.to_lowercase();
    (h.chars().count() >= 3
        && h.chars()
            .all(|c| c.is_alphanumeric() || c == '.' || c == '_' || c == '-'))
    .then_some(h)
}

/// Whether two names are close: the words of one are in the other ("Ada" in "Ada Lovelace"), or
/// they differ by one letter (names of five letters or more).
fn close_names(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (wa, wb): (Vec<&str>, Vec<&str>) = (a.split(' ').collect(), b.split(' ').collect());
    let (short, long) = if wa.len() <= wb.len() {
        (&wa, &wb)
    } else {
        (&wb, &wa)
    };
    if short.len() < long.len()
        && short
            .iter()
            .all(|w| w.chars().count() >= 3 && long.contains(w))
    {
        return true;
    }
    let (ca, cb): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    ca.len() >= 5 && ca.len().abs_diff(cb.len()) <= 1 && edit_distance_at_most_one(&ca, &cb)
}

fn edit_distance_at_most_one(a: &[char], b: &[char]) -> bool {
    let (a, b) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let skip = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    if a.len() == b.len() {
        skip == a.len() || a[skip + 1..] == b[skip + 1..]
    } else {
        a[skip..] == b[skip + 1..]
    }
}

/// The accounts of an entry.
fn accounts(e: &Entry) -> Vec<&str> {
    let mut v: Vec<&str> = e.idents.iter().map(|i| i.key.account.as_str()).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Whether the two entries have identities in different accounts (a pair inside one account is
/// two people the account itself tells apart).
fn across(a: &Entry, b: &Entry) -> bool {
    let (xa, xb) = (accounts(a), accounts(b));
    xa.iter().any(|x| xb.iter().any(|y| x != y))
}

/// The suggestions for `entries`, the surest first.
pub fn suggestions(entries: &[Entry], book: &Book) -> Vec<Suggestion> {
    let mut found: BTreeMap<(usize, usize), Why> = BTreeMap::new();
    let mut add = |i: usize, j: usize, why: Why| {
        let k = if i < j { (i, j) } else { (j, i) };
        let e = found.entry(k).or_insert(why);
        *e = (*e).max(why);
    };
    let mut groups = |keys: Vec<(String, usize)>, why: Why| {
        let mut by: HashMap<String, Vec<usize>> = HashMap::new();
        for (k, i) in keys {
            if !k.is_empty() {
                let v = by.entry(k).or_default();
                if !v.contains(&i) {
                    v.push(i);
                }
            }
        }
        for v in by.values().filter(|v| v.len() > 1 && v.len() <= MAX_GROUP) {
            for (n, &i) in v.iter().enumerate() {
                for &j in &v[n + 1..] {
                    if across(&entries[i], &entries[j]) {
                        add(i, j, why);
                    }
                }
            }
        }
    };
    let mut names = Vec::new();
    let mut details = Vec::new();
    let mut handles = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        names.push((norm_name(&e.name), i));
        for id in &e.idents {
            names.push((norm_name(&id.name), i));
            if let Some(d) = &id.detail {
                details.push((norm_detail(d), i));
            }
            if let Some(h) = handle(&id.key.person) {
                handles.push((h, i));
            }
        }
    }
    groups(names, Why::SameName);
    groups(details, Why::SameDetail);
    groups(handles, Why::SimilarId);
    // Close names: only inside a bucket of the first two letters, so the work stays small.
    let mut buckets: HashMap<String, Vec<(usize, String)>> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        let n = norm_name(&e.name);
        if n.chars().count() >= 3 {
            buckets
                .entry(n.chars().take(2).collect())
                .or_default()
                .push((i, n));
        }
    }
    for v in buckets.values().filter(|v| v.len() <= 200) {
        for (n, (i, a)) in v.iter().enumerate() {
            for (j, b) in &v[n + 1..] {
                if close_names(a, b) && across(&entries[*i], &entries[*j]) {
                    add(*i, *j, Why::SimilarName);
                }
            }
        }
    }
    let mut out: Vec<(Why, Suggestion)> = found
        .into_iter()
        .filter(|((i, j), _)| !book.is_dismissed(&entries[*i], &entries[*j]))
        .map(|((i, j), why)| {
            (
                why,
                Suggestion {
                    a: entries[i].id.clone(),
                    b: entries[j].id.clone(),
                    why,
                },
            )
        })
        .collect();
    out.sort_by(|x, y| {
        y.0.cmp(&x.0)
            .then_with(|| x.1.a.cmp(&y.1.a))
            .then_with(|| x.1.b.cmp(&y.1.b))
    });
    out.truncate(MAX_SUGGESTIONS);
    out.into_iter().map(|(_, s)| s).collect()
}

#[cfg(test)]
mod tests {
    use super::super::book::{IdKey, Seed};
    use super::*;

    fn seed(account: &str, person: &str, name: &str, detail: Option<&str>) -> Seed {
        Seed {
            key: IdKey::new(account, person),
            name: name.into(),
            detail: detail.map(str::to_string),
            convs: Vec::new(),
        }
    }

    fn why(seeds: &[Seed], book: &Book) -> Vec<(String, String, &'static str)> {
        let entries = book.directory(seeds);
        let name = |id: &str| {
            entries.iter().find(|e| e.id == id).unwrap().idents[0]
                .name
                .clone()
        };
        suggestions(&entries, book)
            .into_iter()
            .map(|s| (name(&s.a), name(&s.b), s.why.name()))
            .collect()
    }

    #[test]
    fn names_are_compared_without_case_and_spacing() {
        assert_eq!(norm_name("  Ada   LOVELACE, "), "ada lovelace");
        assert!(close_names("ada", "ada lovelace"));
        assert!(close_names("katherine", "katherina"));
        assert!(!close_names("ada", "adam"));
        assert!(!close_names("ab", "abc"), "too short to say");
        assert!(!close_names("mark smith", "mary jones"));
    }

    #[test]
    fn details_are_addresses_or_numbers_and_nothing_else() {
        assert_eq!(norm_detail(" Ada@Example.COM "), "ada@example.com");
        assert_eq!(norm_detail("mailto:a@b.example"), "a@b.example");
        assert_eq!(norm_detail("+49 (170) 123-4567"), "491701234567");
        assert_eq!(norm_detail("0170 1234567"), "1701234567");
        assert_eq!(norm_detail("room 12"), "");
        assert_eq!(norm_detail("12345"), "");
    }

    #[test]
    fn the_same_name_in_two_accounts_is_suggested_and_never_merged() {
        let seeds = [
            seed("corp:a", "dm:1", "Ada Lovelace", None),
            seed("talk:b", "dm:9", "ada  lovelace", None),
            seed("talk:b", "dm:8", "Bob Builder", None),
        ];
        let book = Book::default();
        let found = why(&seeds, &book);
        assert_eq!(found.len(), 1);
        let (a, b, reason) = &found[0];
        let mut pair = [a.as_str(), b.as_str()];
        pair.sort_unstable();
        assert_eq!(pair, ["Ada Lovelace", "ada  lovelace"]);
        assert_eq!(*reason, "same-name");
        assert!(book.contacts.is_empty(), "a suggestion changes nothing");
    }

    #[test]
    fn the_same_address_beats_a_similar_name() {
        let seeds = [
            seed("corp:a", "u1", "A. Lovelace", Some("ada@example.invalid")),
            seed(
                "matrix:m",
                "@ada:example.invalid",
                "Countess",
                Some("ADA@example.invalid"),
            ),
        ];
        let r = why(&seeds, &Book::default());
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].2, "same-detail");
    }

    #[test]
    fn a_similar_user_id_and_a_close_name_are_weaker_hints() {
        let seeds = [
            seed("talk:b", "alice", "A. Smith", None),
            seed("matrix:m", "@alice:example.invalid", "Someone", None),
            seed("corp:a", "u2", "Katherine Jones", None),
            seed("talk:b", "dm:4", "Katherina Jones", None),
        ];
        let r = why(&seeds, &Book::default());
        assert!(r.iter().any(|x| x.2 == "similar-id"), "{r:?}");
        assert!(r.iter().any(|x| x.2 == "similar-name"), "{r:?}");
        assert!(
            r[0].2 == "similar-id" || r[0].2 == "same-name",
            "the surer first"
        );
    }

    #[test]
    fn the_same_account_is_never_suggested() {
        let seeds = [
            seed("talk:b", "dm:1", "Chris Miller", None),
            seed("talk:b", "dm:2", "Chris Miller", None),
        ];
        assert!(why(&seeds, &Book::default()).is_empty());
    }

    #[test]
    fn a_dismissed_pair_does_not_come_again_and_can_be_brought_back() {
        let seeds = [
            seed("corp:a", "dm:1", "Eve Online", None),
            seed("talk:b", "dm:2", "Eve Online", None),
        ];
        let mut book = Book::default();
        let entries = book.directory(&seeds);
        assert_eq!(suggestions(&entries, &book).len(), 1);
        assert!(book.dismiss(&entries[0], &entries[1]));
        assert!(!book.dismiss(&entries[0], &entries[1]), "nothing new");
        assert!(suggestions(&entries, &book).is_empty());
        assert!(book.clear_dismissed());
        assert_eq!(suggestions(&entries, &book).len(), 1);
    }

    #[test]
    fn merged_entries_are_not_suggested_to_themselves_and_the_work_is_bounded() {
        let mut seeds: Vec<Seed> = (0..3000)
            .map(|i| {
                seed(
                    if i % 2 == 0 { "a" } else { "b" },
                    &format!("dm:{i}"),
                    "Same Name",
                    None,
                )
            })
            .collect();
        // A group that large is noise: no suggestions at all.
        assert!(why(&seeds, &Book::default()).is_empty());
        seeds.truncate(2);
        let mut book = Book::default();
        let entries = book.directory(&seeds);
        let id = book.merge(&entries[0].id, &entries[1].id, &seeds).unwrap();
        let after = book.directory(&seeds);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].id, id);
        assert!(suggestions(&after, &book).is_empty());
    }
}
