//! The live log of outgoing connections: time, host, feature, category, bytes
//! and the account. Never content. A bounded ring in memory, persisted as JSON
//! lines (private file), pruned to 24 hours.

use std::collections::VecDeque;
use std::path::Path;

use serde_json::{Value, json};
use whinchat_protocol::{DataCategory, TrafficRecord};

use super::fsutil;

pub const WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
pub const MAX_ENTRIES: usize = 2000;
const MAX_FILE: u64 = 2 * 1024 * 1024;
/// How far ahead of now an entry may lie (clock differences) before it goes.
const FUTURE_SLACK_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrafficEntry {
    /// Grows with every entry of this run; identifies a row.
    pub seq: u64,
    pub time_ms: i64,
    pub host: String,
    pub feature: String,
    /// Data category key, see the contract.
    pub category: &'static str,
    pub bytes_out: u64,
    pub bytes_in: u64,
    /// The UI id of the account.
    pub account: String,
}

pub fn category_name(c: DataCategory) -> &'static str {
    match c {
        DataCategory::Account => "account",
        DataCategory::Messages => "messages",
        DataCategory::Contacts => "contacts",
        DataCategory::Presence => "presence",
        DataCategory::Files => "files",
        DataCategory::Calendar => "calendar",
        _ => "metadata",
    }
}

fn category_from(name: &str) -> &'static str {
    [
        "account", "messages", "contacts", "presence", "files", "calendar", "metadata",
    ]
    .into_iter()
    .find(|c| *c == name)
    .unwrap_or("metadata")
}

fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

impl TrafficEntry {
    fn to_line(&self) -> String {
        let v = json!({
            "t": self.time_ms, "h": self.host, "f": self.feature, "c": self.category,
            "o": self.bytes_out, "i": self.bytes_in, "a": self.account,
        });
        format!("{v}\n")
    }

    fn from_line(line: &str, seq: u64) -> Option<Self> {
        let v: Value = serde_json::from_str(line).ok()?;
        Some(Self {
            seq,
            time_ms: v.get("t")?.as_i64()?,
            host: clean(v.get("h")?.as_str()?, 253),
            feature: clean(v.get("f")?.as_str()?, 64),
            category: category_from(v.get("c")?.as_str()?),
            bytes_out: v.get("o").and_then(Value::as_u64).unwrap_or(0),
            bytes_in: v.get("i").and_then(Value::as_u64).unwrap_or(0),
            account: clean(v.get("a")?.as_str()?, 140),
        })
    }
}

/// The entries of the last 24 hours, oldest first.
#[derive(Debug, Default)]
pub struct TrafficLog {
    entries: VecDeque<TrafficEntry>,
    next_seq: u64,
}

impl TrafficLog {
    /// Reads the file; old, broken and surplus lines are dropped. Of a file
    /// over the bound the last lines are read, the newest ones.
    pub fn load(path: &Path, now_ms: i64) -> Self {
        let mut log = Self::default();
        let text = fsutil::read_tail(path, MAX_FILE).unwrap_or_default();
        for line in text.lines() {
            if let Some(e) = TrafficEntry::from_line(line, log.next_seq) {
                log.next_seq += 1;
                log.entries.push_back(e);
            }
        }
        log.entries.make_contiguous().sort_by_key(|e| e.time_ms);
        log.prune(now_ms);
        log
    }

    /// Adds a record of `account`; the entry to append to the file.
    pub fn push(&mut self, account: &str, r: &TrafficRecord) -> TrafficEntry {
        let e = TrafficEntry {
            seq: self.next_seq,
            time_ms: r.time_ms,
            host: clean(&r.host, 253),
            feature: clean(&r.feature, 64),
            category: category_name(r.category),
            bytes_out: r.bytes_out,
            bytes_in: r.bytes_in,
            account: account.to_string(),
        };
        self.next_seq += 1;
        self.entries.push_back(e.clone());
        while self.entries.len() > MAX_ENTRIES {
            self.entries.pop_front();
        }
        e
    }

    /// Drops what is older than 24 hours or lies in the future (it would stay
    /// for ever); `true` when something went.
    pub fn prune(&mut self, now_ms: i64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| {
            e.time_ms > now_ms.saturating_sub(WINDOW_MS)
                && e.time_ms <= now_ms.saturating_add(FUTURE_SLACK_MS)
        });
        while self.entries.len() > MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.len() != before
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Newest first.
    pub fn newest_first(&self) -> impl Iterator<Item = &TrafficEntry> {
        self.entries.iter().rev()
    }

    /// Forgets the entries of an account that was removed.
    pub fn remove_account(&mut self, account: &str) {
        self.entries.retain(|e| e.account != account);
    }

    pub fn to_file_text(&self) -> String {
        self.entries.iter().map(TrafficEntry::to_line).collect()
    }
}

pub fn append(path: &Path, e: &TrafficEntry) -> std::io::Result<()> {
    fsutil::append_private(path, e.to_line().as_bytes())
}

pub fn rewrite(path: &Path, text: &str) -> std::io::Result<()> {
    fsutil::write_private_atomic(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::temp_dir;

    fn rec(t: i64, host: &str) -> TrafficRecord {
        TrafficRecord {
            time_ms: t,
            host: host.into(),
            feature: "messages".into(),
            category: DataCategory::Messages,
            bytes_out: 10,
            bytes_in: 20,
        }
    }

    #[test]
    fn entries_are_newest_first_and_pruned_to_24_hours() {
        let now = 10 * WINDOW_MS;
        let mut log = TrafficLog::default();
        log.push("a", &rec(now - WINDOW_MS - 1, "old.example.invalid"));
        log.push("a", &rec(now - 5, "mid.example.invalid"));
        log.push("b", &rec(now, "new.example.invalid"));
        assert!(log.prune(now));
        let hosts: Vec<_> = log.newest_first().map(|e| e.host.as_str()).collect();
        assert_eq!(hosts, ["new.example.invalid", "mid.example.invalid"]);
        assert!(!log.prune(now));
    }

    #[test]
    fn entries_from_the_future_go_but_a_little_clock_difference_stays() {
        let now = 10 * WINDOW_MS;
        let mut log = TrafficLog::default();
        log.push("a", &rec(i64::MAX, "max.example.invalid"));
        log.push("a", &rec(now + FUTURE_SLACK_MS + 1, "far.example.invalid"));
        log.push("a", &rec(now + 1_000, "near.example.invalid"));
        assert!(log.prune(now));
        let hosts: Vec<_> = log.newest_first().map(|e| e.host.as_str()).collect();
        assert_eq!(hosts, ["near.example.invalid"]);
    }

    #[test]
    fn a_file_over_the_bound_keeps_its_newest_lines() {
        let dir = temp_dir("traffic-big");
        let path = dir.join("traffic.jsonl");
        let now = 5 * WINDOW_MS;
        let mut log = TrafficLog::default();
        let mut text = String::new();
        // Old lines to fill the file up to the bound, then three recent ones.
        let old = log.push("a", &rec(now - WINDOW_MS - 1, "old.example.invalid"));
        while text.len() as u64 <= MAX_FILE {
            text.push_str(&old.to_line());
        }
        for i in 0..3 {
            text.push_str(
                &log.push("a", &rec(now - i, "new.example.invalid"))
                    .to_line(),
            );
        }
        std::fs::write(&path, text).unwrap();
        let loaded = TrafficLog::load(&path, now);
        assert_eq!(loaded.newest_first().count(), 3);
    }

    #[test]
    fn the_ring_is_bounded() {
        let mut log = TrafficLog::default();
        for i in 0..(MAX_ENTRIES + 10) {
            log.push(
                "a",
                &rec(i64::try_from(i).unwrap() + 1, "h.example.invalid"),
            );
        }
        assert_eq!(log.newest_first().count(), MAX_ENTRIES);
        assert_eq!(
            log.newest_first().next().unwrap().seq,
            (MAX_ENTRIES + 9) as u64
        );
    }

    #[test]
    fn the_file_round_trips_and_start_prunes_and_skips_junk() {
        let dir = temp_dir("traffic-file");
        let path = dir.join("traffic.jsonl");
        let now = 5 * WINDOW_MS;
        let mut log = TrafficLog::default();
        let e1 = log.push("a", &rec(now - WINDOW_MS - 5, "old.example.invalid"));
        let e2 = log.push("a", &rec(now - 10, "new.example.invalid"));
        append(&path, &e1).unwrap();
        append(&path, &e2).unwrap();
        append(&path, &e2).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"garbage\n{\"t\":1}\n"))
            .unwrap();
        let loaded = TrafficLog::load(&path, now);
        assert_eq!(
            loaded.newest_first().count(),
            2,
            "old and broken lines are gone"
        );
        assert!(
            loaded
                .newest_first()
                .all(|e| e.host == "new.example.invalid")
        );
        rewrite(&path, &loaded.to_file_text()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn control_characters_and_long_hosts_are_cut() {
        let mut log = TrafficLog::default();
        let e = log.push("a", &rec(1, &format!("a\nb{}", "x".repeat(400))));
        assert!(!e.host.contains('\n') && e.host.len() == 253);
    }
}
