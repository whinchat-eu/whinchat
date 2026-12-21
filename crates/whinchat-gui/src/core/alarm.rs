//! Alarm mode: chosen contacts, senders and keywords whose messages break through do not
//! disturb, a pause, the quiet hours, a muted conversation and a focus profile.
//!
//! Everything here is plain logic. The mode is off until the person switches it on, and
//! nothing breaks through unless the person named it: a contact, a sender of one account
//! or a keyword. The keywords are plain text, matched without case; whole-word matching is a
//! choice per keyword. There is no pattern language, so no pattern a person (or an imported
//! file) writes can run away: the work is bounded by the lengths below.

use serde_json::{Value, json};

/// Version of the stored `alarm` object (`gui.json`).
pub const VERSION: u64 = 1;
pub const MAX_CONTACTS: usize = 200;
pub const MAX_SENDERS: usize = 200;
pub const MAX_KEYWORDS: usize = 50;
/// The longest keyword, in characters.
pub const MAX_KEYWORD_CHARS: usize = 64;
/// How much of a message is looked at (bytes, cut at a character boundary).
pub const MAX_SCAN_BYTES: usize = 16 * 1024;
/// The longest stored name or id, in characters.
const MAX_FIELD_CHARS: usize = 256;

/// A keyword, kept in lower case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyword {
    pub text: String,
    /// Matches only where the characters around it are not letters or digits.
    pub whole_word: bool,
}

/// One person of one account: its id for the backend (or `name:<lower case name>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    pub account: String,
    pub person: String,
    /// What the settings page shows; not used for matching.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AlarmPrefs {
    /// The master switch (default off): while it is off nothing breaks through.
    pub enabled: bool,
    /// An alarm also asks the desktop for a sound.
    pub sound: bool,
    /// Ids of the contacts of the contact book.
    pub contacts: Vec<String>,
    pub senders: Vec<Sender>,
    pub keywords: Vec<Keyword>,
}

/// Why a message is an alarm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Contact,
    Sender,
    Keyword,
}

/// A message, as far as the alarm looks at it.
#[derive(Debug, Clone, Copy)]
pub struct Probe<'a> {
    pub account: &'a str,
    /// The keys of the writer in the account (see `contacts::person_keys`).
    pub keys: &'a [String],
    /// The contact of the writer, when the contact book has one.
    pub contact: Option<&'a str>,
    pub text: &'a str,
}

fn clean(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// A keyword as it is stored: no control characters, trimmed, lower case, at most 64 characters;
/// `None` for an empty one.
pub fn normalize_keyword(text: &str) -> Option<String> {
    let t = clean(text, MAX_KEYWORD_CHARS).to_lowercase();
    // Lower casing can lengthen a text (`İ`); the bound counts the result.
    let t: String = t.chars().take(MAX_KEYWORD_CHARS).collect();
    (!t.trim().is_empty()).then_some(t)
}

fn cut(text: &str) -> &str {
    if text.len() <= MAX_SCAN_BYTES {
        return text;
    }
    let mut end = MAX_SCAN_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Whether `keyword` (lower case) is in `haystack` (lower case).
fn found(haystack: &str, keyword: &Keyword) -> bool {
    haystack
        .match_indices(keyword.text.as_str())
        .any(|(at, m)| {
            if !keyword.whole_word {
                return true;
            }
            let before = haystack[..at].chars().next_back();
            let after = haystack[at + m.len()..].chars().next();
            let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            // A keyword that itself starts or ends with a non-word character needs no boundary there.
            let (first, last) = (m.chars().next(), m.chars().next_back());
            (!word(first) || !word(before)) && (!word(last) || !word(after))
        })
}

impl AlarmPrefs {
    /// Whether anything is named at all.
    pub fn is_empty(&self) -> bool {
        self.contacts.is_empty() && self.senders.is_empty() && self.keywords.is_empty()
    }

    /// The reason a message is an alarm, `None` when it is none (or the mode is off).
    pub fn check(&self, p: &Probe<'_>) -> Option<Reason> {
        if !self.enabled {
            return None;
        }
        if let Some(c) = p.contact
            && self.contacts.iter().any(|x| x == c)
        {
            return Some(Reason::Contact);
        }
        if self
            .senders
            .iter()
            .any(|s| s.account == p.account && p.keys.contains(&s.person))
        {
            return Some(Reason::Sender);
        }
        if self.keywords.is_empty() {
            return None;
        }
        let lower = cut(p.text).to_lowercase();
        self.keywords
            .iter()
            .any(|k| found(&lower, k))
            .then_some(Reason::Keyword)
    }

    pub fn set_contact(&mut self, id: &str, on: bool) {
        self.contacts.retain(|c| c != id);
        if on
            && !id.is_empty()
            && id.chars().count() <= MAX_FIELD_CHARS
            && self.contacts.len() < MAX_CONTACTS
        {
            self.contacts.push(id.to_string());
        }
    }

    pub fn set_sender(&mut self, account: &str, person: &str, name: &str, on: bool) {
        self.senders
            .retain(|s| !(s.account == account && s.person == person));
        if on && !account.is_empty() && !person.is_empty() && self.senders.len() < MAX_SENDERS {
            self.senders.push(Sender {
                account: clean(account, MAX_FIELD_CHARS),
                person: clean(person, MAX_FIELD_CHARS),
                name: clean(name, MAX_FIELD_CHARS),
            });
        }
    }

    /// Adds a keyword; `false` for an empty one, a duplicate or a full list.
    pub fn add_keyword(&mut self, text: &str, whole_word: bool) -> bool {
        let Some(text) = normalize_keyword(text) else {
            return false;
        };
        if self.keywords.len() >= MAX_KEYWORDS || self.keywords.iter().any(|k| k.text == text) {
            return false;
        }
        self.keywords.push(Keyword { text, whole_word });
        true
    }

    pub fn remove_keyword(&mut self, index: usize) {
        if index < self.keywords.len() {
            self.keywords.remove(index);
        }
    }

    /// Forgets a contact that is gone from the contact book.
    pub fn forget_contact(&mut self, id: &str) {
        self.contacts.retain(|c| c != id);
    }

    /// Forgets the senders of an account that is gone.
    pub fn forget_account(&mut self, account: &str) {
        self.senders.retain(|s| s.account != account);
    }

    /// Reads the stored object; whatever is missing or wrong is the default, a newer version is
    /// not understood and gives the defaults.
    pub fn from_value(v: &Value) -> Self {
        if v.get("version").and_then(Value::as_u64) != Some(VERSION) {
            return Self::default();
        }
        let list = |k: &str| v.get(k).and_then(Value::as_array).into_iter().flatten();
        let text = |x: &Value, k: &str| {
            x.get(k)
                .and_then(Value::as_str)
                .map_or_default(|s| clean(s, MAX_FIELD_CHARS))
        };
        let mut p = Self {
            enabled: v.get("enabled").and_then(Value::as_bool) == Some(true),
            sound: v.get("sound").and_then(Value::as_bool) == Some(true),
            ..Self::default()
        };
        for c in list("contacts").filter_map(Value::as_str) {
            p.set_contact(c, true);
        }
        for s in list("senders") {
            p.set_sender(
                &text(s, "account"),
                &text(s, "person"),
                &text(s, "name"),
                true,
            );
        }
        for k in list("keywords") {
            if let Some(t) = k.get("text").and_then(Value::as_str) {
                p.add_keyword(t, k.get("wholeWord").and_then(Value::as_bool) == Some(true));
            }
        }
        p
    }

    pub fn to_value(&self) -> Value {
        json!({
            "version": VERSION,
            "enabled": self.enabled,
            "sound": self.sound,
            "contacts": self.contacts,
            "senders": self.senders.iter()
                .map(|s| json!({"account": s.account, "person": s.person, "name": s.name}))
                .collect::<Vec<_>>(),
            "keywords": self.keywords.iter()
                .map(|k| json!({"text": k.text, "wholeWord": k.whole_word}))
                .collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> AlarmPrefs {
        AlarmPrefs {
            enabled: true,
            ..AlarmPrefs::default()
        }
    }

    fn probe<'a>(text: &'a str, keys: &'a [String], contact: Option<&'a str>) -> Probe<'a> {
        Probe {
            account: "corp:a",
            keys,
            contact,
            text,
        }
    }

    #[test]
    fn nothing_breaks_through_while_the_mode_is_off() {
        let mut p = AlarmPrefs::default();
        p.add_keyword("outage", false);
        p.set_contact("c-1", true);
        assert!(p.check(&probe("outage", &[], Some("c-1"))).is_none());
        p.enabled = true;
        assert_eq!(
            p.check(&probe("x", &[], Some("c-1"))),
            Some(Reason::Contact)
        );
    }

    #[test]
    fn an_empty_list_matches_nothing() {
        let p = on();
        assert!(p.is_empty());
        assert!(
            p.check(&probe("anything at all", &["a".into()], None))
                .is_none()
        );
    }

    #[test]
    fn keywords_match_without_case_and_whole_word_on_request() {
        let mut p = on();
        p.add_keyword("  Outage ", true);
        p.add_keyword("Pager", false);
        let check = |t: &str| p.check(&probe(t, &[], None));
        assert_eq!(check("OUTAGE in zone 3"), Some(Reason::Keyword));
        assert_eq!(check("big outage."), Some(Reason::Keyword));
        assert_eq!(check("(outage)"), Some(Reason::Keyword));
        assert!(check("outages happen").is_none(), "whole word");
        assert!(check("the Outage2").is_none());
        assert_eq!(check("pagerduty"), Some(Reason::Keyword), "substring");
        assert!(check("nothing here").is_none());
    }

    #[test]
    fn a_keyword_with_symbols_needs_no_boundary_beside_them() {
        let mut p = on();
        p.add_keyword("c++", true);
        p.add_keyword("#urgent", true);
        let check = |t: &str| p.check(&probe(t, &[], None));
        assert!(check("I like c++ a lot").is_some());
        assert!(check("c++x").is_some(), "the plus signs are no letters");
        assert!(check("tag #urgent!").is_some());
        assert!(
            check("tag a#urgent").is_some(),
            "the hash starts the keyword"
        );
        assert!(check("urgent").is_none());
    }

    #[test]
    fn contacts_and_senders_match_by_account_and_key() {
        let mut p = on();
        p.set_sender("corp:a", "alice", "Alice", true);
        let keys = vec!["name:ada".to_string(), "alice".to_string()];
        assert_eq!(p.check(&probe("hi", &keys, None)), Some(Reason::Sender));
        let other = Probe {
            account: "corp:b",
            ..probe("hi", &keys, None)
        };
        assert!(p.check(&other).is_none(), "another account");
        p.set_sender("corp:a", "alice", "", false);
        assert!(p.check(&probe("hi", &keys, None)).is_none());
        p.set_contact("c-9", true);
        assert!(p.check(&probe("hi", &keys, Some("c-8"))).is_none());
        assert_eq!(
            p.check(&probe("hi", &keys, Some("c-9"))),
            Some(Reason::Contact)
        );
        p.forget_contact("c-9");
        assert!(p.check(&probe("hi", &keys, Some("c-9"))).is_none());
    }

    #[test]
    fn the_limits_hold() {
        let mut p = on();
        for i in 0..MAX_KEYWORDS + 10 {
            p.add_keyword(&format!("kw{i}"), false);
        }
        assert_eq!(p.keywords.len(), MAX_KEYWORDS);
        assert!(!p.add_keyword("   ", false) && !p.add_keyword("\u{7}\u{0}", false));
        assert!(!p.add_keyword("KW0", false), "no duplicate");
        p.keywords.clear();
        p.add_keyword(&"x".repeat(1000), false);
        assert_eq!(p.keywords[0].text.chars().count(), MAX_KEYWORD_CHARS);
        for i in 0..MAX_CONTACTS + 5 {
            p.set_contact(&format!("c{i}"), true);
        }
        assert_eq!(p.contacts.len(), MAX_CONTACTS);
        for i in 0..MAX_SENDERS + 5 {
            p.set_sender("a", &format!("p{i}"), "", true);
        }
        assert_eq!(p.senders.len(), MAX_SENDERS);
    }

    #[test]
    fn hostile_text_is_scanned_in_bounded_time() {
        let mut p = on();
        p.add_keyword(&"a".repeat(MAX_KEYWORD_CHARS), true);
        p.add_keyword("İ", true);
        let nasty = "a".repeat(5_000_000);
        assert!(p.check(&probe(&nasty, &[], None)).is_none());
        // Cut at a character boundary, not inside one.
        let wide = "é".repeat(MAX_SCAN_BYTES);
        assert!(p.check(&probe(&wide, &[], None)).is_none());
        let marker = format!("{} outage", "x ".repeat(MAX_SCAN_BYTES));
        let mut q = on();
        q.add_keyword("outage", false);
        assert!(
            q.check(&probe(&marker, &[], None)).is_none(),
            "beyond the scanned part"
        );
    }

    #[test]
    fn the_stored_form_round_trips_and_hostile_input_gives_a_valid_state() {
        let mut p = on();
        p.sound = true;
        p.set_contact("c-1", true);
        p.set_sender("corp:a", "alice", "Alice", true);
        p.add_keyword("Outage", true);
        assert_eq!(AlarmPrefs::from_value(&p.to_value()), p);
        for bad in [
            json!(null),
            json!(5),
            json!({"version": 2, "enabled": true}),
            json!({"version": 1, "enabled": "yes", "contacts": [1, null, {}], "senders": [5, {"account": 1}],
                   "keywords": [{"text": 5}, {"text": ""}, "x", null]}),
            json!({"version": 1, "keywords": {"a": 1}, "contacts": "c"}),
        ] {
            let q = AlarmPrefs::from_value(&bad);
            assert!(!q.enabled || bad["enabled"] == json!(true));
            assert!(q.keywords.is_empty() && q.senders.is_empty() && q.contacts.is_empty());
        }
        // Too many entries and control characters are cut.
        let many: Vec<Value> = (0..500)
            .map(|i| json!({"text": format!("k{i}\u{1}")}))
            .collect();
        let q = AlarmPrefs::from_value(&json!({"version": 1, "keywords": many}));
        assert_eq!(q.keywords.len(), MAX_KEYWORDS);
        assert!(q.keywords.iter().all(|k| !k.text.contains('\u{1}')));
    }
}
