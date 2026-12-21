//! What the settings file remembers of detached chat windows: which conversations were in a
//! window of their own when the program ended, and the position and size of each. Account and
//! conversation ids only, never a title or a text. Like the focus profiles the list names
//! conversations of this installation, so it is never exported.

use serde_json::{Value, json};

/// Detached windows at the same time.
pub const MAX_WINDOWS: usize = 8;
/// Remembered conversations (open ones and closed ones with a geometry).
const MAX_ENTRIES: usize = 32;
const MAX_ID: usize = 512;
const MAX_COORD: i64 = 100_000;
const MIN_SIZE: i64 = 120;

/// Position and size of a window in device independent pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Geometry {
    /// `None` for values that cannot be a window (too small, absurdly far away).
    pub fn checked(x: i64, y: i64, w: i64, h: i64) -> Option<Self> {
        let pos = (-MAX_COORD..=MAX_COORD).contains(&x) && (-MAX_COORD..=MAX_COORD).contains(&y);
        let size = (MIN_SIZE..=MAX_COORD).contains(&w) && (MIN_SIZE..=MAX_COORD).contains(&h);
        (pos && size).then(|| Self {
            x: i32::try_from(x).unwrap_or(0),
            y: i32::try_from(y).unwrap_or(0),
            w: i32::try_from(w).unwrap_or(0),
            h: i32::try_from(h).unwrap_or(0),
        })
    }

    pub fn to_value(self) -> Value {
        json!({"x": self.x, "y": self.y, "w": self.w, "h": self.h})
    }

    fn from_value(v: &Value) -> Option<Self> {
        let n = |k: &str| v.get(k).and_then(Value::as_i64);
        Self::checked(n("x")?, n("y")?, n("w")?, n("h")?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub account: String,
    pub conversation: String,
    /// In a window when the program ended (or now).
    pub open: bool,
    pub geometry: Option<Geometry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WinPrefs {
    pub entries: Vec<Entry>,
}

fn id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_ID && !s.chars().any(char::is_control)
}

impl WinPrefs {
    /// Reads the `windows` part of the settings file; every wrong entry is dropped.
    pub fn from_value(v: &Value) -> Self {
        let mut out = Self::default();
        let text = |e: &Value, k: &str| e.get(k).and_then(Value::as_str).map(str::to_string);
        for e in v.as_array().into_iter().flatten().take(MAX_ENTRIES) {
            let (Some(account), Some(conversation)) = (text(e, "account"), text(e, "conversation"))
            else {
                continue;
            };
            if !id_ok(&account)
                || !id_ok(&conversation)
                || out.find(&account, &conversation).is_some()
            {
                continue;
            }
            let open = e.get("open").and_then(Value::as_bool).unwrap_or(false);
            out.entries.push(Entry {
                account,
                conversation,
                open: open && out.open_count() < MAX_WINDOWS,
                geometry: e.get("geometry").and_then(Geometry::from_value),
            });
        }
        out
    }

    pub fn to_value(&self) -> Value {
        Value::Array(
            self.entries
                .iter()
                .map(|e| {
                    json!({
                        "account": e.account, "conversation": e.conversation, "open": e.open,
                        "geometry": e.geometry.map(Geometry::to_value),
                    })
                })
                .collect(),
        )
    }

    fn find(&self, account: &str, conversation: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.account == account && e.conversation == conversation)
    }

    pub fn open_count(&self) -> usize {
        self.entries.iter().filter(|e| e.open).count()
    }

    pub fn geometry_of(&self, account: &str, conversation: &str) -> Option<Geometry> {
        self.find(account, conversation)
            .and_then(|i| self.entries[i].geometry)
    }

    /// The conversations that were in a window, oldest first.
    pub fn open_list(&self) -> Vec<(String, String)> {
        self.entries
            .iter()
            .filter(|e| e.open)
            .map(|e| (e.account.clone(), e.conversation.clone()))
            .collect()
    }

    /// A window opened or closed. The entry moves to the end (the newest); when the list is
    /// full the oldest closed one goes.
    pub fn set_open(&mut self, account: &str, conversation: &str, open: bool) {
        let mut entry = match self.find(account, conversation) {
            Some(i) => self.entries.remove(i),
            None => Entry {
                account: account.into(),
                conversation: conversation.into(),
                open,
                geometry: None,
            },
        };
        entry.open = open;
        self.entries.push(entry);
        while self.entries.len() > MAX_ENTRIES {
            let at = self.entries.iter().position(|e| !e.open).unwrap_or(0);
            self.entries.remove(at);
        }
    }

    pub fn set_geometry(&mut self, account: &str, conversation: &str, g: Geometry) {
        if let Some(i) = self.find(account, conversation) {
            self.entries[i].geometry = Some(g);
        }
    }

    pub fn close_all(&mut self) {
        self.entries.iter_mut().for_each(|e| e.open = false);
    }

    /// Forgets everything about the conversations of an account that is gone.
    pub fn forget_account(&mut self, account: &str) {
        self.entries.retain(|e| e.account != account);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(x: i64) -> Option<Geometry> {
        Geometry::checked(x, 20, 400, 500)
    }

    #[test]
    fn geometry_must_be_a_plausible_window() {
        assert!(g(10).is_some() && g(-300).is_some());
        assert!(Geometry::checked(0, 0, 10, 500).is_none());
        assert!(Geometry::checked(0, 0, 400, 0).is_none());
        assert!(Geometry::checked(MAX_COORD + 1, 0, 400, 500).is_none());
        assert!(Geometry::checked(0, 0, i64::MAX, 500).is_none());
    }

    #[test]
    fn the_file_round_trips_and_wrong_entries_are_dropped() {
        let mut p = WinPrefs::default();
        p.set_open("a1", "c1", true);
        p.set_geometry("a1", "c1", g(5).unwrap());
        p.set_open("a1", "c2", false);
        let v = p.to_value();
        assert_eq!(WinPrefs::from_value(&v), p);
        let hostile = json!([
            {"account": "", "conversation": "c"},
            {"account": "a", "conversation": "c\u{0}x"},
            {"account": 5, "conversation": "c"},
            {"account": "a", "conversation": "ok", "open": "yes",
             "geometry": {"x": 1, "y": 2, "w": 3, "h": 4}},
            {"account": "a", "conversation": "ok"},
            "text", null
        ]);
        let q = WinPrefs::from_value(&hostile);
        assert_eq!(
            q.entries.len(),
            1,
            "one valid, the duplicate and the rest dropped"
        );
        assert!(!q.entries[0].open && q.entries[0].geometry.is_none());
        assert!(
            WinPrefs::from_value(&json!({"not": "a list"}))
                .entries
                .is_empty()
        );
    }

    #[test]
    fn no_more_than_the_limits_are_kept() {
        let many: Vec<Value> = (0..100)
            .map(|i| json!({"account": "a", "conversation": format!("c{i}"), "open": true}))
            .collect();
        let p = WinPrefs::from_value(&Value::Array(many));
        assert_eq!(p.entries.len(), MAX_ENTRIES);
        assert_eq!(p.open_count(), MAX_WINDOWS);
        let mut p = WinPrefs::default();
        for i in 0..40 {
            p.set_open("a", &format!("c{i}"), i % 2 == 0);
        }
        assert_eq!(p.entries.len(), MAX_ENTRIES);
        assert!(p.open_count() > 0);
    }

    #[test]
    fn closing_keeps_the_geometry_and_an_account_can_be_forgotten() {
        let mut p = WinPrefs::default();
        p.set_open("a", "c", true);
        p.set_geometry("a", "c", g(1).unwrap());
        p.set_open("a", "c", false);
        assert!(p.open_list().is_empty());
        assert_eq!(p.geometry_of("a", "c"), g(1));
        p.set_open("b", "c", true);
        p.forget_account("a");
        assert_eq!(p.open_list(), vec![("b".to_string(), "c".to_string())]);
        assert!(p.geometry_of("a", "c").is_none());
    }
}
