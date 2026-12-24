//! What the quick-access features keep: the "reply later" list, the bookmarks and the
//! text snippets. Plain data and the rules about it, no I/O (the encrypted file is
//! `store.rs`) and no clock (callers pass the time in milliseconds).
//!
//! Nothing here is a copy of a message unless the person chose to keep one: a bookmark
//! holds the ids that find the message again, the title of the conversation, a note and a
//! tag the person wrote, and the time the message was sent. Only with `keep copy` it
//! also holds a short excerpt and the name of the sender.

use serde::{Deserialize, Serialize};

use super::snippet;

pub const MAX_LATER: usize = 500;
pub const MAX_BOOKMARKS: usize = 2000;
pub const MAX_SNIPPETS: usize = 200;
pub const MAX_NOTE_CHARS: usize = 500;
pub const MAX_TAG_CHARS: usize = 32;
pub const MAX_TITLE_CHARS: usize = 200;
/// The excerpt a bookmark keeps when the person asked for a copy.
pub const MAX_COPY_CHARS: usize = 280;
const MAX_ID_BYTES: usize = 256;
/// A reminder lies at most this far ahead.
pub const MAX_AHEAD_MS: i64 = 366 * 86_400_000;

/// One line: control characters become spaces, cut to `max` characters.
fn cut(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Like [`cut`] but line breaks stay (a note or an excerpt may have several lines).
fn cut_lines(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

fn id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_ID_BYTES && !s.chars().any(char::is_control)
}

/// A conversation (and perhaps a message of it) the person wants to answer later.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Later {
    pub account: String,
    pub conv: String,
    /// The message to jump to; `None` opens the conversation at its end.
    #[serde(default)]
    pub message: Option<String>,
    /// The title of the conversation when it was marked (used when it is gone).
    #[serde(default)]
    pub title: String,
    /// When to remind; `0`: no reminder, only the mark.
    #[serde(default)]
    pub due_ms: i64,
    #[serde(default)]
    pub created_ms: i64,
    /// The reminder was shown (or deliberately not shown).
    #[serde(default)]
    pub notified: bool,
}

impl Later {
    pub fn key(&self) -> String {
        format!("{}|{}", self.account, self.conv)
    }

    /// The reminder time has come.
    pub fn is_due(&self, now_ms: i64) -> bool {
        self.due_ms > 0 && self.due_ms <= now_ms
    }
}

/// A bookmark of a message or (without `message`) of a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: String,
    pub account: String,
    pub conv: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub tag: String,
    /// An excerpt of the message, only when the person ticked "keep a copy".
    #[serde(default)]
    pub copy: Option<String>,
    /// The sender of the message, only with a copy.
    #[serde(default)]
    pub sender: Option<String>,
    /// When the message was sent; `0` when unknown.
    #[serde(default)]
    pub sent_ms: i64,
    #[serde(default)]
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    /// A short word that finds the snippet first in the picker; empty for none. Left out
    /// of the file when empty, and a file without it reads as empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub abbr: String,
    pub text: String,
}

/// Everything, as it is sealed on disk.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct QuickData {
    #[serde(default)]
    pub later: Vec<Later>,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub snippets: Vec<Snippet>,
}

/// Why a change was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// An id or a name that cannot be right.
    Invalid,
    /// The limit of that list is reached.
    Full,
    /// A snippet with this name exists.
    Duplicate,
    /// Another snippet has this abbreviation.
    AbbrTaken,
    /// The reminder lies in the past or too far ahead.
    Time,
    /// A snippet with this id or name does not pass the checks.
    Snippet(snippet::Problem),
    /// Nothing with this id.
    Unknown,
}

impl QuickData {
    /// Cuts everything to its limits after reading (a file from another version, or
    /// damaged in a way that still authenticated): bad entries go, long text is cut.
    pub fn sanitize(&mut self) {
        self.later.retain(|l| id_ok(&l.account) && id_ok(&l.conv));
        let mut seen = std::collections::HashSet::new();
        self.later.retain(|l| seen.insert(l.key()));
        for l in &mut self.later {
            l.title = cut(&l.title, MAX_TITLE_CHARS);
            l.due_ms = l.due_ms.clamp(0, i64::MAX / 2);
            if l.message.as_deref().is_some_and(|m| !id_ok(m)) {
                l.message = None;
            }
        }
        self.later.truncate(MAX_LATER);
        self.bookmarks
            .retain(|b| id_ok(&b.id) && id_ok(&b.account) && id_ok(&b.conv));
        let mut seen = std::collections::HashSet::new();
        self.bookmarks.retain(|b| seen.insert(b.id.clone()));
        for b in &mut self.bookmarks {
            b.title = cut(&b.title, MAX_TITLE_CHARS);
            b.note = cut_lines(&b.note, MAX_NOTE_CHARS);
            b.tag = clean_tag(&b.tag);
            b.copy = b.copy.take().map(|c| cut_lines(&c, MAX_COPY_CHARS));
            b.sender = b.sender.take().map(|s| cut(&s, 120));
            if b.message.as_deref().is_some_and(|m| !id_ok(m)) {
                b.message = None;
            }
        }
        self.bookmarks.truncate(MAX_BOOKMARKS);
        self.snippets
            .retain(|s| id_ok(&s.id) && snippet::check(&s.name, &s.text).is_ok());
        let mut seen = std::collections::HashSet::new();
        self.snippets.retain(|s| seen.insert(s.id.clone()));
        self.snippets.truncate(MAX_SNIPPETS);
        // An abbreviation that does not pass, or that an earlier snippet has, goes; the
        // snippet stays.
        let mut seen = std::collections::HashSet::new();
        for s in &mut self.snippets {
            s.abbr = snippet::check_abbr(&s.abbr).unwrap_or_default();
            if !s.abbr.is_empty() && !seen.insert(s.abbr.to_lowercase()) {
                s.abbr.clear();
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.later.is_empty() && self.bookmarks.is_empty() && self.snippets.is_empty()
    }

    // ---- reply later ----

    /// Marks a conversation (or replaces its mark). `due_ms` 0 is a mark without a reminder.
    pub fn later_set(
        &mut self,
        account: &str,
        conv: &str,
        message: Option<&str>,
        title: &str,
        due_ms: i64,
        now_ms: i64,
    ) -> Result<(), Refused> {
        if !id_ok(account) || !id_ok(conv) || message.is_some_and(|m| !id_ok(m)) {
            return Err(Refused::Invalid);
        }
        if due_ms != 0 && (due_ms < now_ms - 60_000 || due_ms > now_ms + MAX_AHEAD_MS) {
            return Err(Refused::Time);
        }
        let entry = Later {
            account: account.to_string(),
            conv: conv.to_string(),
            message: message.map(str::to_string),
            title: cut(title, MAX_TITLE_CHARS),
            due_ms,
            created_ms: now_ms,
            notified: false,
        };
        if let Some(old) = self
            .later
            .iter_mut()
            .find(|l| l.account == account && l.conv == conv)
        {
            // The mark stays where it began; what it points to and when it rings changes.
            let created = old.created_ms;
            *old = Later {
                created_ms: created,
                ..entry
            };
        } else {
            if self.later.len() >= MAX_LATER {
                return Err(Refused::Full);
            }
            self.later.push(entry);
        }
        Ok(())
    }

    /// Moves the reminder of a mark. The notice may be shown again.
    pub fn later_snooze(
        &mut self,
        account: &str,
        conv: &str,
        due_ms: i64,
        now_ms: i64,
    ) -> Result<(), Refused> {
        if due_ms < now_ms - 60_000 || due_ms > now_ms + MAX_AHEAD_MS {
            return Err(Refused::Time);
        }
        let l = self
            .later
            .iter_mut()
            .find(|l| l.account == account && l.conv == conv)
            .ok_or(Refused::Unknown)?;
        l.due_ms = due_ms;
        l.notified = false;
        Ok(())
    }

    /// The mark goes (done, or the person answered). `true` when there was one.
    pub fn later_done(&mut self, account: &str, conv: &str) -> bool {
        let before = self.later.len();
        self.later
            .retain(|l| !(l.account == account && l.conv == conv));
        self.later.len() != before
    }

    pub fn later_get(&self, account: &str, conv: &str) -> Option<&Later> {
        self.later
            .iter()
            .find(|l| l.account == account && l.conv == conv)
    }

    /// The marks whose time has come and that were not announced yet, earliest first.
    pub fn later_pending(&self, now_ms: i64) -> Vec<&Later> {
        let mut v: Vec<&Later> = self
            .later
            .iter()
            .filter(|l| l.is_due(now_ms) && !l.notified)
            .collect();
        v.sort_by_key(|l| l.due_ms);
        v
    }

    /// Only while the mark is still due at `due_ms` (it was not moved since it was read).
    pub fn later_mark_notified(&mut self, account: &str, conv: &str, due_ms: i64) {
        if let Some(l) = self
            .later
            .iter_mut()
            .find(|l| l.account == account && l.conv == conv && l.due_ms == due_ms)
        {
            l.notified = true;
        }
    }

    /// The list for the view: marks that are due first (earliest first), then the ones with
    /// a later reminder, then the ones without a reminder (oldest first).
    pub fn later_sorted(&self, now_ms: i64) -> Vec<&Later> {
        let mut v: Vec<&Later> = self.later.iter().collect();
        let rank = |l: &Later| {
            if l.is_due(now_ms) {
                0
            } else if l.due_ms > 0 {
                1
            } else {
                2
            }
        };
        v.sort_by(|a, b| {
            rank(a)
                .cmp(&rank(b))
                .then(a.due_ms.cmp(&b.due_ms))
                .then(a.created_ms.cmp(&b.created_ms))
                .then(a.account.cmp(&b.account))
                .then(a.conv.cmp(&b.conv))
        });
        v
    }

    // ---- bookmarks ----

    /// Adds a bookmark, or changes the note and tag of the one of the same message.
    /// `copy` is the text to keep (cut to an excerpt), `None` keeps a reference only.
    #[allow(clippy::too_many_arguments)]
    pub fn bookmark_add(
        &mut self,
        id: &str,
        account: &str,
        conv: &str,
        message: Option<&str>,
        title: &str,
        note: &str,
        tag: &str,
        copy: Option<(&str, &str)>,
        sent_ms: i64,
        now_ms: i64,
    ) -> Result<String, Refused> {
        if !id_ok(id) || !id_ok(account) || !id_ok(conv) || message.is_some_and(|m| !id_ok(m)) {
            return Err(Refused::Invalid);
        }
        let (note, tag) = (cut_lines(note, MAX_NOTE_CHARS), clean_tag(tag));
        let (copy, sender) = match copy {
            Some((text, sender)) => (
                Some(cut_lines(text, MAX_COPY_CHARS)),
                Some(cut(sender, 120)),
            ),
            None => (None, None),
        };
        if let Some(b) = self
            .bookmarks
            .iter_mut()
            .find(|b| b.account == account && b.conv == conv && b.message.as_deref() == message)
        {
            b.note = note;
            b.tag = tag;
            b.title = cut(title, MAX_TITLE_CHARS);
            // A copy is kept only when asked for, and dropped when not asked for again.
            b.copy = copy;
            b.sender = sender;
            return Ok(b.id.clone());
        }
        if self.bookmarks.len() >= MAX_BOOKMARKS {
            return Err(Refused::Full);
        }
        self.bookmarks.push(Bookmark {
            id: id.to_string(),
            account: account.to_string(),
            conv: conv.to_string(),
            message: message.map(str::to_string),
            title: cut(title, MAX_TITLE_CHARS),
            note,
            tag,
            copy,
            sender,
            sent_ms,
            created_ms: now_ms,
        });
        Ok(id.to_string())
    }

    pub fn bookmark_update(&mut self, id: &str, note: &str, tag: &str) -> Result<(), Refused> {
        let b = self
            .bookmarks
            .iter_mut()
            .find(|b| b.id == id)
            .ok_or(Refused::Unknown)?;
        b.note = cut_lines(note, MAX_NOTE_CHARS);
        b.tag = clean_tag(tag);
        Ok(())
    }

    /// Drops the kept copy of a bookmark (the reference stays).
    pub fn bookmark_drop_copy(&mut self, id: &str) -> bool {
        self.bookmarks
            .iter_mut()
            .find(|b| b.id == id)
            .is_some_and(|b| b.copy.take().is_some() | b.sender.take().is_some())
    }

    pub fn bookmark_remove(&mut self, id: &str) -> bool {
        let before = self.bookmarks.len();
        self.bookmarks.retain(|b| b.id != id);
        self.bookmarks.len() != before
    }

    pub fn bookmark_of(
        &self,
        account: &str,
        conv: &str,
        message: Option<&str>,
    ) -> Option<&Bookmark> {
        self.bookmarks
            .iter()
            .find(|b| b.account == account && b.conv == conv && b.message.as_deref() == message)
    }

    /// The bookmarks that match, newest first. `query` looks at the note, the tag, the title
    /// of the conversation and a kept copy (case folded, all words must be in there);
    /// `tag` and `account` are exact when not empty.
    pub fn bookmarks_matching(&self, query: &str, tag: &str, account: &str) -> Vec<&Bookmark> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut v: Vec<&Bookmark> = self
            .bookmarks
            .iter()
            .filter(|b| tag.is_empty() || b.tag == tag)
            .filter(|b| account.is_empty() || b.account == account)
            .filter(|b| {
                let hay = format!(
                    "{}\n{}\n{}\n{}\n{}",
                    b.note,
                    b.tag,
                    b.title,
                    b.copy.as_deref().unwrap_or(""),
                    b.sender.as_deref().unwrap_or("")
                )
                .to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .collect();
        v.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(a.id.cmp(&b.id)));
        v
    }

    /// The tags in use, sorted, without repeats.
    pub fn tags(&self) -> Vec<String> {
        let mut t: Vec<String> = self
            .bookmarks
            .iter()
            .filter(|b| !b.tag.is_empty())
            .map(|b| b.tag.clone())
            .collect();
        t.sort();
        t.dedup();
        t
    }

    // ---- snippets ----

    /// Saves a snippet: `id` empty adds one, otherwise it changes that one. Names and the
    /// abbreviations that are not empty are unique (case folded).
    pub fn snippet_save(
        &mut self,
        id: &str,
        new_id: &str,
        name: &str,
        abbr: &str,
        text: &str,
    ) -> Result<String, Refused> {
        let name = snippet::check(name, text).map_err(Refused::Snippet)?;
        let abbr = snippet::check_abbr(abbr).map_err(Refused::Snippet)?;
        let same = |s: &Snippet| s.name.to_lowercase() == name.to_lowercase();
        let taken = |s: &Snippet| !abbr.is_empty() && s.abbr.to_lowercase() == abbr.to_lowercase();
        if self.snippets.iter().any(|s| s.id != id && taken(s)) {
            return Err(Refused::AbbrTaken);
        }
        if id.is_empty() {
            if self.snippets.iter().any(same) {
                return Err(Refused::Duplicate);
            }
            if self.snippets.len() >= MAX_SNIPPETS {
                return Err(Refused::Full);
            }
            if !id_ok(new_id) {
                return Err(Refused::Invalid);
            }
            self.snippets.push(Snippet {
                id: new_id.to_string(),
                name,
                abbr,
                text: text.to_string(),
            });
            return Ok(new_id.to_string());
        }
        if self.snippets.iter().any(|s| s.id != id && same(s)) {
            return Err(Refused::Duplicate);
        }
        let s = self
            .snippets
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or(Refused::Unknown)?;
        s.name = name;
        s.abbr = abbr;
        s.text = text.to_string();
        Ok(id.to_string())
    }

    pub fn snippet_remove(&mut self, id: &str) -> bool {
        let before = self.snippets.len();
        self.snippets.retain(|s| s.id != id);
        self.snippets.len() != before
    }

    pub fn snippet_get(&self, id: &str) -> Option<&Snippet> {
        self.snippets.iter().find(|s| s.id == id)
    }

    /// Snippets whose name contains `query` (case folded), by name.
    pub fn snippets_matching(&self, query: &str) -> Vec<&Snippet> {
        let q = query.trim().to_lowercase();
        let mut v: Vec<&Snippet> = self
            .snippets
            .iter()
            .filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q))
            .collect();
        v.sort_by_key(|s| s.name.to_lowercase());
        v
    }

    // ---- an account is gone ----

    /// Removes everything that belongs to the account. `true` when anything went.
    pub fn remove_account(&mut self, account: &str) -> bool {
        let n = self.later.len() + self.bookmarks.len();
        self.later.retain(|l| l.account != account);
        self.bookmarks.retain(|b| b.account != account);
        self.later.len() + self.bookmarks.len() != n
    }
}

/// A tag: one line, lower case (so "Money" and "money" are one tag), no white space at the
/// ends, at most [`MAX_TAG_CHARS`] characters, no commas (they could not be told apart in a
/// list).
pub fn clean_tag(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_control() || c == ',' { ' ' } else { c })
        .take(MAX_TAG_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;
    const H: i64 = 3_600_000;

    #[test]
    fn a_mark_is_replaced_not_doubled_and_keeps_its_birth() {
        let mut d = QuickData::default();
        d.later_set("a", "c1", Some("m1"), "Title", NOW + H, NOW)
            .unwrap();
        d.later_set("a", "c1", Some("m2"), "Title", NOW + 2 * H, NOW + 10)
            .unwrap();
        assert_eq!(d.later.len(), 1);
        let l = d.later_get("a", "c1").unwrap();
        assert_eq!(
            (l.message.as_deref(), l.due_ms, l.created_ms),
            (Some("m2"), NOW + 2 * H, NOW)
        );
        assert!(!l.notified);
    }

    #[test]
    fn times_are_checked() {
        let mut d = QuickData::default();
        assert_eq!(
            d.later_set("a", "c", None, "t", NOW - 2 * H, NOW),
            Err(Refused::Time)
        );
        assert_eq!(
            d.later_set("a", "c", None, "t", NOW + MAX_AHEAD_MS + 1, NOW),
            Err(Refused::Time)
        );
        // No reminder is fine; a time a few seconds back is too (a click that took long).
        assert!(d.later_set("a", "c", None, "t", 0, NOW).is_ok());
        assert!(d.later_set("a", "c", None, "t", NOW - 5_000, NOW).is_ok());
        assert_eq!(
            d.later_set("", "c", None, "t", 0, NOW),
            Err(Refused::Invalid)
        );
        assert_eq!(
            d.later_set("a", "c\u{0}", None, "t", 0, NOW),
            Err(Refused::Invalid)
        );
        assert_eq!(
            d.later_snooze("a", "nope", NOW + H, NOW),
            Err(Refused::Unknown)
        );
        assert_eq!(
            d.later_snooze("a", "c", NOW - 3 * H, NOW),
            Err(Refused::Time)
        );
    }

    #[test]
    fn due_marks_are_announced_once_and_snoozing_rearms() {
        let mut d = QuickData::default();
        d.later_set("a", "c1", None, "One", NOW + H, NOW).unwrap();
        d.later_set("a", "c2", None, "Two", 0, NOW).unwrap();
        d.later_set("b", "c3", None, "Three", NOW + 2 * H, NOW)
            .unwrap();
        assert!(d.later_pending(NOW).is_empty());
        let due = d.later_pending(NOW + H);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].conv, "c1");
        // A stale time (the mark moved meanwhile) marks nothing.
        d.later_mark_notified("a", "c1", NOW);
        assert_eq!(d.later_pending(NOW + H).len(), 1);
        d.later_mark_notified("a", "c1", NOW + H);
        assert!(d.later_pending(NOW + 5 * H).iter().all(|l| l.conv != "c1"));
        d.later_snooze("a", "c1", NOW + 6 * H, NOW + 5 * H).unwrap();
        assert!(!d.later_get("a", "c1").unwrap().notified);
        assert_eq!(d.later_pending(NOW + 7 * H).len(), 2);
    }

    #[test]
    fn the_list_is_sorted_by_due_with_unscheduled_last() {
        let mut d = QuickData::default();
        d.later_set("a", "none", None, "", 0, NOW).unwrap();
        d.later_set("a", "late", None, "", NOW + 9 * H, NOW)
            .unwrap();
        d.later_set("a", "soon", None, "", NOW + H, NOW).unwrap();
        d.later_set("a", "due2", None, "", NOW + 2 * H, NOW)
            .unwrap();
        d.later_set("a", "due1", None, "", NOW + H / 2, NOW)
            .unwrap();
        let order: Vec<&str> = d
            .later_sorted(NOW + 3 * H / 2 + 10)
            .iter()
            .map(|l| l.conv.as_str())
            .collect();
        assert_eq!(order, ["due1", "soon", "due2", "late", "none"]);
    }

    #[test]
    fn done_and_account_removal() {
        let mut d = QuickData::default();
        d.later_set("a", "c", None, "", 0, NOW).unwrap();
        d.later_set("b", "c", None, "", 0, NOW).unwrap();
        assert!(d.later_done("a", "c"));
        assert!(!d.later_done("a", "c"));
        d.bookmark_add("id1", "b", "c", None, "t", "", "", None, 0, NOW)
            .unwrap();
        assert!(d.remove_account("b"));
        assert!(d.later.is_empty() && d.bookmarks.is_empty());
        assert!(!d.remove_account("b"));
    }

    #[test]
    fn a_bookmark_keeps_a_reference_unless_a_copy_is_asked_for() {
        let mut d = QuickData::default();
        let id = d
            .bookmark_add(
                "b1",
                "a",
                "c",
                Some("m"),
                "Chat",
                "check",
                "work",
                None,
                5,
                NOW,
            )
            .unwrap();
        let b = d.bookmark_of("a", "c", Some("m")).unwrap();
        assert_eq!(
            (b.id.as_str(), b.copy.as_ref(), b.sender.as_ref(), b.sent_ms),
            (id.as_str(), None, None, 5)
        );
        // The same message again changes note, tag and the choice about the copy.
        let again = d
            .bookmark_add(
                "b2",
                "a",
                "c",
                Some("m"),
                "Chat",
                "n2",
                "home",
                Some((&"x".repeat(1000), "Pat")),
                5,
                NOW + 1,
            )
            .unwrap();
        assert_eq!(again, "b1");
        assert_eq!(d.bookmarks.len(), 1);
        let b = &d.bookmarks[0];
        assert_eq!(b.copy.as_ref().unwrap().chars().count(), MAX_COPY_CHARS);
        assert_eq!(
            (b.note.as_str(), b.tag.as_str(), b.sender.as_deref()),
            ("n2", "home", Some("Pat"))
        );
        assert!(d.bookmark_drop_copy("b1"));
        assert!(d.bookmarks[0].copy.is_none() && d.bookmarks[0].sender.is_none());
        assert!(!d.bookmark_drop_copy("b1"));
        // A conversation bookmark is its own entry.
        d.bookmark_add("b3", "a", "c", None, "Chat", "", "", None, 0, NOW)
            .unwrap();
        assert_eq!(d.bookmarks.len(), 2);
    }

    #[test]
    fn bookmarks_are_searched_and_filtered() {
        let mut d = QuickData::default();
        d.bookmark_add(
            "1",
            "a",
            "c1",
            Some("m1"),
            "Garden club",
            "Plant list",
            "home",
            None,
            0,
            NOW,
        )
        .unwrap();
        d.bookmark_add(
            "2",
            "b",
            "c2",
            Some("m2"),
            "Team",
            "Invoice number",
            "work",
            Some(("Pay by Friday", "Sam")),
            0,
            NOW + 1,
        )
        .unwrap();
        d.bookmark_add("3", "b", "c3", None, "Team 2", "", "", None, 0, NOW + 2)
            .unwrap();
        let ids = |v: Vec<&Bookmark>| v.iter().map(|b| b.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(d.bookmarks_matching("", "", "")), ["3", "2", "1"]);
        assert_eq!(ids(d.bookmarks_matching("", "work", "")), ["2"]);
        assert_eq!(ids(d.bookmarks_matching("", "", "b")), ["3", "2"]);
        assert_eq!(ids(d.bookmarks_matching("PAY friday", "", "")), ["2"]);
        assert_eq!(
            ids(d.bookmarks_matching("garden", "", "b")),
            Vec::<String>::new()
        );
        assert_eq!(ids(d.bookmarks_matching("sam", "", "")), ["2"]);
        assert_eq!(d.tags(), ["home", "work"]);
        d.bookmark_update("1", "x", " a,b ").unwrap();
        assert_eq!(d.bookmark_of("a", "c1", Some("m1")).unwrap().tag, "a b");
        assert_eq!(d.bookmark_update("zz", "", ""), Err(Refused::Unknown));
        assert!(d.bookmark_remove("1") && !d.bookmark_remove("1"));
    }

    #[test]
    fn the_limits_hold() {
        let mut d = QuickData::default();
        for i in 0..MAX_LATER {
            d.later_set("a", &format!("c{i}"), None, "", 0, NOW)
                .unwrap();
        }
        assert_eq!(
            d.later_set("a", "extra", None, "", 0, NOW),
            Err(Refused::Full)
        );
        // Changing an existing one is still fine.
        assert!(d.later_set("a", "c1", None, "x", 0, NOW).is_ok());
        for i in 0..MAX_BOOKMARKS {
            d.bookmark_add(
                &format!("b{i}"),
                "a",
                "c",
                Some(&format!("m{i}")),
                "",
                "",
                "",
                None,
                0,
                NOW,
            )
            .unwrap();
        }
        assert_eq!(
            d.bookmark_add("bx", "a", "c", Some("mx"), "", "", "", None, 0, NOW),
            Err(Refused::Full)
        );
        for i in 0..MAX_SNIPPETS {
            d.snippet_save("", &format!("s{i}"), &format!("n{i}"), "", "t")
                .unwrap();
        }
        assert_eq!(d.snippet_save("", "sx", "nx", "", "t"), Err(Refused::Full));
    }

    #[test]
    fn snippets_have_unique_names_and_can_be_changed() {
        let mut d = QuickData::default();
        let id = d
            .snippet_save("", "s1", " Greeting ", "", "Hi {name}")
            .unwrap();
        assert_eq!(
            d.snippet_save("", "s2", "greeting", "", "x"),
            Err(Refused::Duplicate)
        );
        let other = d.snippet_save("", "s2", "Bye", "", "Bye").unwrap();
        assert_eq!(
            d.snippet_save(&other, "", "GREETING", "", "x"),
            Err(Refused::Duplicate)
        );
        assert_eq!(
            d.snippet_save(&id, "", "Greeting", "", "Hello {name}")
                .unwrap(),
            id
        );
        assert_eq!(d.snippet_get(&id).unwrap().text, "Hello {name}");
        assert_eq!(
            d.snippet_save("nope", "", "x", "", "y"),
            Err(Refused::Unknown)
        );
        assert!(matches!(
            d.snippet_save("", "s3", "", "", "x"),
            Err(Refused::Snippet(_))
        ));
        assert_eq!(d.snippet_save("", "", "ok", "", "x"), Err(Refused::Invalid));
        let names: Vec<&str> = d
            .snippets_matching("")
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, ["Bye", "Greeting"]);
        assert_eq!(d.snippets_matching("GREE").len(), 1);
        assert!(d.snippet_remove(&id) && !d.snippet_remove(&id));
    }

    #[test]
    fn abbreviations_are_unique_and_can_be_changed_or_cleared() {
        let mut d = QuickData::default();
        let a = d.snippet_save("", "s1", "Greeting", " gr ", "Hi").unwrap();
        assert_eq!(d.snippet_get(&a).unwrap().abbr, "gr");
        assert_eq!(
            d.snippet_save("", "s2", "Other", "GR", "x"),
            Err(Refused::AbbrTaken)
        );
        assert_eq!(
            d.snippet_save("", "s2", "Other", "a b", "x"),
            Err(Refused::Snippet(snippet::Problem::BadAbbr))
        );
        // Many snippets without an abbreviation do not collide.
        let b = d.snippet_save("", "s2", "Other", "", "x").unwrap();
        d.snippet_save("", "s3", "Third", "", "x").unwrap();
        assert_eq!(
            d.snippet_save(&b, "", "Other", "Gr", "x"),
            Err(Refused::AbbrTaken)
        );
        // Its own abbreviation is not taken; then it is changed and cleared.
        assert_eq!(
            d.snippet_save(&a, "", "Greeting", "GR", "Hi"),
            Ok(a.clone())
        );
        assert_eq!(d.snippet_get(&a).unwrap().abbr, "GR");
        d.snippet_save(&a, "", "Greeting", "", "Hi").unwrap();
        assert_eq!(d.snippet_get(&a).unwrap().abbr, "");
        assert_eq!(d.snippet_save(&b, "", "Other", "gr", "x"), Ok(b.clone()));
    }

    #[test]
    fn old_data_without_abbreviations_reads_and_writes_unchanged() {
        let old = r#"{"snippets":[{"id":"s1","name":"Sig","text":"Regards, {me}"}]}"#;
        let mut d: QuickData = serde_json::from_str(old).unwrap();
        d.sanitize();
        assert_eq!(d.snippets[0].abbr, "");
        assert_eq!(d.snippets[0].text, "Regards, {me}");
        // Without an abbreviation the field is not written: the file stays as it was.
        let back = serde_json::to_string(&d.snippets[0]).unwrap();
        assert_eq!(back, r#"{"id":"s1","name":"Sig","text":"Regards, {me}"}"#);
        d.snippet_save("s1", "", "Sig", "sig", "Regards, {me}")
            .unwrap();
        assert!(
            serde_json::to_string(&d)
                .unwrap()
                .contains(r#""abbr":"sig""#)
        );
    }

    #[test]
    fn sanitize_drops_and_cuts_what_does_not_fit() {
        let mut d = QuickData {
            later: vec![
                Later {
                    account: "a".into(),
                    conv: "c".into(),
                    title: "t".repeat(1000),
                    due_ms: -5,
                    ..Later::default()
                },
                Later {
                    account: "a".into(),
                    conv: "c".into(),
                    ..Later::default()
                },
                Later {
                    account: String::new(),
                    conv: "c".into(),
                    ..Later::default()
                },
            ],
            bookmarks: vec![
                Bookmark {
                    id: "1".into(),
                    account: "a".into(),
                    conv: "c".into(),
                    note: "n".repeat(900),
                    tag: "a,b\n".into(),
                    copy: Some("c".repeat(900)),
                    ..Bookmark::default()
                },
                Bookmark {
                    id: "1".into(),
                    account: "a".into(),
                    conv: "c".into(),
                    ..Bookmark::default()
                },
                Bookmark {
                    id: String::new(),
                    account: "a".into(),
                    conv: "c".into(),
                    ..Bookmark::default()
                },
            ],
            snippets: vec![
                Snippet {
                    id: "s".into(),
                    name: "ok".into(),
                    abbr: " k ".into(),
                    text: "t".into(),
                },
                Snippet {
                    id: "t".into(),
                    name: String::new(),
                    text: "t".into(),
                    ..Snippet::default()
                },
                Snippet {
                    id: "u".into(),
                    name: "same abbreviation".into(),
                    abbr: "K".into(),
                    text: "t".into(),
                },
                Snippet {
                    id: "v".into(),
                    name: "bad abbreviation".into(),
                    abbr: "a b".into(),
                    text: "t".into(),
                },
            ],
        };
        d.sanitize();
        assert_eq!(d.later.len(), 1);
        assert_eq!(
            (d.later[0].title.chars().count(), d.later[0].due_ms),
            (MAX_TITLE_CHARS, 0)
        );
        assert_eq!(d.bookmarks.len(), 1);
        let b = &d.bookmarks[0];
        assert_eq!(
            (
                b.note.chars().count(),
                b.tag.as_str(),
                b.copy.as_ref().unwrap().chars().count()
            ),
            (MAX_NOTE_CHARS, "a b", MAX_COPY_CHARS)
        );
        let abbrs: Vec<&str> = d.snippets.iter().map(|s| s.abbr.as_str()).collect();
        assert_eq!(abbrs, ["k", "", ""]);
    }

    #[test]
    fn text_is_cut_on_characters() {
        let mut d = QuickData::default();
        d.bookmark_add(
            "1",
            "a",
            "c",
            None,
            &"ü".repeat(500),
            &"日".repeat(900),
            "😀".repeat(50).as_str(),
            None,
            0,
            NOW,
        )
        .unwrap();
        let b = &d.bookmarks[0];
        assert_eq!(b.title.chars().count(), MAX_TITLE_CHARS);
        assert_eq!(b.note.chars().count(), MAX_NOTE_CHARS);
        assert_eq!(b.tag.chars().count(), MAX_TAG_CHARS);
    }
}
