//! The "@ me" list: messages that mention the signed-in account, as the services say it
//! (`Message::mentions_me`, set by the backends from the service's own mention data).
//!
//! The list lives in memory (what arrived or was loaded in this run) and is filled from the
//! encrypted message cache when the view opens, so older mentions show up as well. Nothing
//! here writes message text anywhere: the only file is [`Seen`], which holds account and
//! conversation ids with times (no text, no names) and is private (mode 0600).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The most entries the list keeps; the oldest go first.
pub const MAX_ENTRIES: usize = 500;
/// The most characters of the text kept for the list.
pub const SNIPPET_CHARS: usize = 160;
/// The most conversation watermarks kept in the seen file.
const MAX_SEEN: usize = 2000;
/// A seen file is a few lines; a bigger one is not ours.
const MAX_FILE: u64 = 256 * 1024;

/// One message that mentions the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub account: String,
    pub conversation: String,
    pub id: String,
    pub sender: String,
    /// A short single line of the text, for the list (memory only).
    pub snippet: String,
    /// Milliseconds since the epoch; the time it was noticed when the service gave none.
    pub sent_ms: i64,
}

/// The one-line text of a message for the list: its markup taken away, control characters
/// become spaces, at most [`SNIPPET_CHARS`] characters.
pub fn snippet_of(text: &str) -> String {
    let one: String = crate::core::markdown::strip(text)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words: Vec<&str> = one.split_whitespace().collect();
    words
        .join(" ")
        .chars()
        .take(SNIPPET_CHARS)
        .collect::<String>()
}

/// The mentions seen so far, newest first, one per message.
#[derive(Debug, Default)]
pub struct Log {
    entries: Vec<Entry>,
}

impl Log {
    /// Adds a mention, or replaces the entry of the same message (an edit). Returns whether
    /// the list changed.
    pub fn note(&mut self, e: Entry) -> bool {
        let same =
            |x: &Entry| x.account == e.account && x.conversation == e.conversation && x.id == e.id;
        if let Some(old) = self.entries.iter_mut().find(|x| same(x)) {
            if *old == e {
                return false;
            }
            *old = e;
        } else {
            self.entries.push(e);
        }
        self.entries.sort_by_key(|x| std::cmp::Reverse(x.sent_ms));
        self.entries.truncate(MAX_ENTRIES);
        true
    }

    /// Takes a message out (it was deleted, or an edit removed the mention).
    pub fn drop_message(&mut self, account: &str, conversation: &str, id: &str) -> bool {
        let n = self.entries.len();
        self.entries
            .retain(|x| !(x.account == account && x.conversation == conversation && x.id == id));
        n != self.entries.len()
    }

    pub fn drop_account(&mut self, account: &str) {
        self.entries.retain(|x| x.account != account);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// What the person has seen: a time per conversation and one per account. A mention is unseen
/// while it is newer than both.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    #[serde(default)]
    accounts: BTreeMap<String, i64>,
    /// Keys are `account|conversation`.
    #[serde(default)]
    conversations: BTreeMap<String, i64>,
}

#[derive(Serialize, Deserialize)]
struct File {
    v: u32,
    #[serde(flatten)]
    seen: Seen,
}

impl Seen {
    pub fn unseen(&self, e: &Entry) -> bool {
        let a = self.accounts.get(&e.account).copied().unwrap_or(0);
        let c = self
            .conversations
            .get(&format!("{}|{}", e.account, e.conversation))
            .copied()
            .unwrap_or(0);
        e.sent_ms > a.max(c)
    }

    /// Everything up to `up_to` of the account (`conversation` empty) or of one conversation
    /// is seen. Returns whether anything moved.
    pub fn mark(&mut self, account: &str, conversation: &str, up_to: i64) -> bool {
        if account.is_empty() || account.len() > 256 || conversation.len() > 1024 {
            return false;
        }
        if conversation.is_empty() {
            let w = self.accounts.entry(account.to_string()).or_insert(0);
            if up_to <= *w {
                return false;
            }
            *w = up_to;
            // A conversation mark below the account's is of no use any more.
            self.conversations
                .retain(|k, v| !(k.starts_with(&format!("{account}|")) && *v <= up_to));
            return true;
        }
        let key = format!("{account}|{conversation}");
        let w = self.conversations.entry(key).or_insert(0);
        if up_to <= *w {
            return false;
        }
        *w = up_to;
        if self.conversations.len() > MAX_SEEN {
            // The oldest marks go (their mentions are old as well).
            let mut by_age: Vec<(i64, String)> = self
                .conversations
                .iter()
                .map(|(k, v)| (*v, k.clone()))
                .collect();
            by_age.sort();
            for (_, k) in by_age.into_iter().take(self.conversations.len() - MAX_SEEN) {
                self.conversations.remove(&k);
            }
        }
        true
    }

    pub fn forget_account(&mut self, account: &str) {
        self.accounts.remove(account);
        let prefix = format!("{account}|");
        self.conversations.retain(|k, _| !k.starts_with(&prefix));
    }

    /// Reads the file; a missing, broken, oversized or foreign file gives an empty one.
    pub fn load(path: &Path) -> Self {
        crate::core::fsutil::read_bounded(path, MAX_FILE)
            .and_then(|t| serde_json::from_str::<File>(&t).ok())
            .filter(|f| f.v == 1)
            .map_or_else(Self::default, |f| f.seen)
    }

    /// The file as written: the oldest conversation marks go until it fits what [`Seen::load`]
    /// reads back, so a long list never makes the whole file unreadable.
    fn to_bytes(&self) -> Option<Vec<u8>> {
        let mut file = File {
            v: 1,
            seen: self.clone(),
        };
        loop {
            let bytes = serde_json::to_vec(&file).ok()?;
            let marks = &mut file.seen.conversations;
            if bytes.len() as u64 <= MAX_FILE || marks.is_empty() {
                return Some(bytes);
            }
            let mut by_age: Vec<(i64, String)> =
                marks.iter().map(|(k, v)| (*v, k.clone())).collect();
            by_age.sort();
            let cut = (by_age.len() / 8).max(1);
            for (_, k) in by_age.into_iter().take(cut) {
                marks.remove(&k);
            }
        }
    }

    /// Writes the file (private, atomic).
    pub fn save(&self, path: &Path) {
        if let Some(bytes) = self.to_bytes()
            && let Some(dir) = path.parent()
            && crate::core::fsutil::create_private_dir(dir).is_ok()
        {
            let _ = crate::core::fsutil::write_private_atomic(path, &bytes);
        }
    }
}

/// The file of the seen marks, beside the drafts.
pub fn seen_file(drafts: &Option<PathBuf>) -> Option<PathBuf> {
    drafts
        .as_deref()
        .and_then(Path::parent)
        .map(|d| d.join("mentions-seen.json"))
}

/// What the list needs to know about a conversation to group and to count.
#[derive(Debug, Clone, Default)]
pub struct ConvLine {
    pub title: String,
    /// The conversation is muted, or a focus profile holds it back: its mentions are listed
    /// but do not count in the badge.
    pub quiet: bool,
}

/// The label, area and kind of an account, as the state shows them.
pub type AccountCard = (String, String, String);

/// The groups of the view as `[{accountId, convId, title, quiet, unseen, latestMs, items}]`,
/// the group with the newest mention first, the items of a group newest first.
pub fn groups_json(
    log: &Log,
    seen: &Seen,
    info: &dyn Fn(&str, &str) -> Option<ConvLine>,
    card: &dyn Fn(&str) -> Option<AccountCard>,
) -> String {
    let mut order: Vec<(String, String)> = Vec::new();
    let mut by: HashMap<(String, String), Vec<&Entry>> = HashMap::new();
    for e in log.entries() {
        // The list shows what the person can still open: an account that is gone has no info.
        if info(&e.account, &e.conversation).is_none() {
            continue;
        }
        let k = (e.account.clone(), e.conversation.clone());
        if !by.contains_key(&k) {
            order.push(k.clone());
        }
        by.entry(k).or_default().push(e);
    }
    let mut groups: Vec<(i64, serde_json::Value)> = Vec::new();
    for k in order {
        let items = &by[&k];
        let ci = info(&k.0, &k.1).unwrap_or_default();
        let (name, color, abbr) = card(&k.0).unwrap_or_default();
        let unseen = items.iter().filter(|e| seen.unseen(e)).count();
        let latest = items.iter().map(|e| e.sent_ms).max().unwrap_or(0);
        groups.push((
            latest,
            serde_json::json!({
                "accountId": k.0, "accountName": name, "accountColor": color, "accountAbbr": abbr,
                "convId": k.1, "title": ci.title, "quiet": ci.quiet,
                "unseen": unseen, "latestMs": latest,
                "items": items.iter().map(|e| serde_json::json!({
                    "messageId": e.id, "sender": e.sender, "snippet": e.snippet,
                    "sentAtMs": e.sent_ms, "unseen": seen.unseen(e),
                })).collect::<Vec<_>>(),
            }),
        ));
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.0));
    serde_json::Value::Array(groups.into_iter().map(|g| g.1).collect()).to_string()
}

/// The unseen mentions that count for the badge: not in a quiet conversation, and of an
/// account that still exists (`info` gives `None` for one that does not).
pub fn badge(log: &Log, seen: &Seen, info: &dyn Fn(&str, &str) -> Option<ConvLine>) -> usize {
    log.entries()
        .iter()
        .filter(|e| seen.unseen(e))
        .filter(|e| info(&e.account, &e.conversation).is_some_and(|i| !i.quiet))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(account: &str, conv: &str, id: &str, at: i64) -> Entry {
        Entry {
            account: account.into(),
            conversation: conv.into(),
            id: id.into(),
            sender: "Ada".into(),
            snippet: format!("text {id}"),
            sent_ms: at,
        }
    }

    #[test]
    fn the_log_is_newest_first_without_doubles_and_bounded() {
        let mut l = Log::default();
        assert!(l.note(e("a", "c", "1", 10)));
        assert!(l.note(e("a", "c", "2", 30)));
        assert!(l.note(e("a", "d", "3", 20)));
        assert!(
            !l.note(e("a", "c", "1", 10)),
            "the same entry changes nothing"
        );
        let ids: Vec<&str> = l.entries().iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["2", "3", "1"]);
        // An edit replaces the entry.
        let mut edited = e("a", "c", "1", 10);
        edited.snippet = "changed".into();
        assert!(l.note(edited));
        assert_eq!(l.entries().len(), 3);
        for i in 0..(MAX_ENTRIES + 20) {
            l.note(e("b", "c", &format!("m{i}"), 1000 + i as i64));
        }
        assert_eq!(l.entries().len(), MAX_ENTRIES);
        assert_eq!(l.entries()[0].id, format!("m{}", MAX_ENTRIES + 19));
        assert!(l.drop_message("b", "c", "m519"));
        assert!(!l.drop_message("b", "c", "m519"));
        l.drop_account("b");
        assert!(l.entries().iter().all(|x| x.account == "a"));
        l.clear();
        assert!(l.is_empty());
    }

    #[test]
    fn a_snippet_is_one_short_clean_line() {
        assert_eq!(snippet_of("a\n\tb\u{7}  c"), "a b c");
        assert_eq!(snippet_of(&"x".repeat(1000)).chars().count(), SNIPPET_CHARS);
        assert_eq!(snippet_of(""), "");
        // The markup is not part of what the list shows.
        assert_eq!(
            snippet_of(r"**bold** server\_down \[URGENT\] [a link](https://x.invalid)"),
            "bold server_down [URGENT] a link (https://x.invalid)"
        );
        assert_eq!(snippet_of(&"ä".repeat(1000)).chars().count(), SNIPPET_CHARS);
    }

    #[test]
    fn seen_marks_work_per_conversation_and_per_account() {
        let mut s = Seen::default();
        let (a, b) = (e("a", "c", "1", 10), e("a", "d", "2", 10));
        assert!(s.unseen(&a) && s.unseen(&b));
        assert!(s.mark("a", "c", 10));
        assert!(!s.unseen(&a) && s.unseen(&b));
        assert!(!s.mark("a", "c", 5), "a mark never goes back");
        assert!(!s.unseen(&e("a", "c", "0", 9)));
        assert!(
            s.unseen(&e("a", "c", "3", 11)),
            "a newer mention is unseen again"
        );
        assert!(s.mark("a", "", 20));
        assert!(!s.unseen(&b));
        assert!(
            s.unseen(&e("z", "c", "1", 10)),
            "another account is untouched"
        );
        s.forget_account("a");
        assert!(s.unseen(&a));
        // Rubbish is refused.
        assert!(!s.mark("", "c", 10));
        assert!(!s.mark(&"x".repeat(300), "", 10));
    }

    #[test]
    fn the_seen_marks_are_bounded_and_survive_a_file() {
        let mut s = Seen::default();
        for i in 0..(MAX_SEEN + 50) {
            s.mark("a", &format!("c{i}"), 100 + i as i64);
        }
        assert_eq!(s.conversations.len(), MAX_SEEN);
        assert!(s.unseen(&e("a", "c0", "1", 101)), "the oldest marks went");
        assert!(!s.unseen(&e("a", &format!("c{}", MAX_SEEN + 49), "1", 100)));
        let dir = std::env::temp_dir().join(format!("wc-seen-{}", std::process::id()));
        let path = dir.join("mentions-seen.json");
        s.save(&path);
        assert_eq!(Seen::load(&path), s);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "private file");
        }
        // The file holds ids and times, no text.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("text"));
        // Hostile files give an empty one.
        for bad in [
            "",
            "{",
            "[]",
            "{\"v\":2}",
            "{\"v\":1,\"accounts\":{\"a\":\"x\"}}",
            "null",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(Seen::load(&path), Seen::default(), "{bad}");
        }
        std::fs::write(&path, vec![b' '; (MAX_FILE + 1) as usize]).unwrap();
        assert_eq!(Seen::load(&path), Seen::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_seen_file_too_large_to_read_back_keeps_its_newest_marks() {
        // Long conversation ids of a server, with quotes JSON doubles: far over the read limit.
        let mut s = Seen::default();
        for i in 0..MAX_SEEN {
            s.mark("a", &format!("{i}{}", "\"".repeat(1000)), 100 + i as i64);
        }
        s.mark("a", "", 50);
        let dir = std::env::temp_dir().join(format!("wc-seen-big-{}", std::process::id()));
        let path = dir.join("mentions-seen.json");
        s.save(&path);
        let back = Seen::load(&path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(back.accounts.get("a"), Some(&50));
        let newest = format!("{}{}", MAX_SEEN - 1, "\"".repeat(1000));
        assert!(!back.unseen(&e("a", &newest, "1", 100 + MAX_SEEN as i64 - 1)));
        assert!(back.unseen(&e("a", &format!("0{}", "\"".repeat(1000)), "1", 101)));
    }

    #[test]
    fn groups_are_newest_first_and_the_badge_skips_quiet_conversations() {
        let mut l = Log::default();
        l.note(e("a", "c", "1", 10));
        l.note(e("a", "c", "2", 40));
        l.note(e("a", "d", "3", 30));
        l.note(e("a", "q", "4", 50));
        l.note(e("gone", "c", "5", 60));
        let info = |a: &str, c: &str| {
            (a != "gone").then(|| ConvLine {
                title: format!("T{c}"),
                quiet: c == "q",
            })
        };
        let card = |a: &str| (a != "gone").then(|| (a.to_string(), "#000".into(), "A".into()));
        let mut seen = Seen::default();
        let v: serde_json::Value =
            serde_json::from_str(&groups_json(&l, &seen, &info, &card)).unwrap();
        let convs: Vec<&str> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["convId"].as_str().unwrap())
            .collect();
        assert_eq!(
            convs,
            ["q", "c", "d"],
            "the account that is gone is not listed"
        );
        assert_eq!(v[1]["items"][0]["messageId"], "2");
        assert_eq!(v[1]["unseen"], 2);
        assert_eq!(v[0]["quiet"], true);
        // Quiet conversations are listed but do not count; an account that is gone neither.
        assert_eq!(badge(&l, &seen, &info), 3);
        seen.mark("a", "c", 100);
        assert_eq!(badge(&l, &seen, &info), 1);
    }
}
