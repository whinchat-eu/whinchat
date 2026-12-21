//! Small comfort data that lives in the settings file (`gui.json`, key `comfort`): the emoji
//! used last, the conversations muted on this computer (with an end time) and the ones marked
//! as unread. Plain logic: the clock is passed in, nothing is read or written here.
//!
//! The data names conversations of this installation, so it is local only: the settings
//! export leaves it out, like the alarm and the focus profiles (`backup.rs`), and "delete
//! all local data" removes it with the settings file.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

/// Version of the stored `comfort` object.
pub const VERSION: u64 = 1;
/// The emoji row of the picker shows this many.
pub const MAX_RECENT_EMOJI: usize = 24;
/// The most muted conversations and the most conversations marked as unread.
pub const MAX_ENTRIES: usize = 500;
/// The longest emoji (bytes): a family or flag sequence with joiners fits.
const MAX_EMOJI_BYTES: usize = 64;
/// The longest conversation key kept (`account|conversation`).
const MAX_KEY_BYTES: usize = 1024;
const HOUR_MS: i64 = 3_600_000;
/// The end of a mute that was lifted here while the service still holds it: long past.
const RELEASED: i64 = 1;

/// How long a mute lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MuteFor {
    Hours(u32),
    Days(u32),
    /// Until the person turns it off.
    Forever,
    /// No mute.
    Off,
}

impl MuteFor {
    /// `1h`, `8h`, `1d`, `1w`, `forever` or `off`.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "1h" => Self::Hours(1),
            "8h" => Self::Hours(8),
            "1d" => Self::Days(1),
            "1w" => Self::Days(7),
            "forever" => Self::Forever,
            "off" => Self::Off,
            _ => return None,
        })
    }

    /// The end of a mute that starts at `now_ms`; `None` for "until turned off".
    fn until(self, now_ms: i64) -> Option<i64> {
        match self {
            Self::Hours(h) => Some(now_ms.saturating_add(i64::from(h) * HOUR_MS)),
            Self::Days(d) => Some(now_ms.saturating_add(i64::from(d) * 24 * HOUR_MS)),
            Self::Forever | Self::Off => None,
        }
    }
}

/// One mute on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mute {
    /// The moment it ends (ms since the epoch); `None` until the person turns it off.
    pub until_ms: Option<i64>,
    /// The service was told too (and is told again when the mute ends).
    pub on_service: bool,
}

impl Mute {
    fn active(self, now_ms: i64) -> bool {
        self.until_ms.is_none_or(|t| t > now_ms)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Comfort {
    /// The emoji used last, the newest first.
    pub recent_emoji: Vec<String>,
    /// By conversation key (`account|conversation`).
    pub mutes: BTreeMap<String, Mute>,
    /// Conversation keys marked as unread on this computer.
    pub marked_unread: BTreeSet<String>,
}

fn emoji_ok(e: &str) -> bool {
    !e.is_empty()
        && e.len() <= MAX_EMOJI_BYTES
        && !e.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn key_ok(k: &str) -> bool {
    k.contains('|') && k.len() <= MAX_KEY_BYTES && !k.chars().any(char::is_control)
}

impl Comfort {
    /// Reads the `comfort` value of the settings file; whatever is missing or wrong is the
    /// default, a newer version is not understood.
    pub fn from_value(v: &Value) -> Self {
        let mut c = Self::default();
        if v.get("version").and_then(Value::as_u64) != Some(VERSION) {
            return c;
        }
        for e in v
            .get("recentEmoji")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if emoji_ok(e) && !c.recent_emoji.iter().any(|x| x == e) {
                c.recent_emoji.push(e.to_string());
            }
            if c.recent_emoji.len() >= MAX_RECENT_EMOJI {
                break;
            }
        }
        for m in v
            .get("mutes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(MAX_ENTRIES)
        {
            let Some(key) = m.get("key").and_then(Value::as_str).filter(|k| key_ok(k)) else {
                continue;
            };
            // Only an explicit `null` means "until turned off". A missing, wrong or non-positive
            // end is a damaged entry: it is dropped, never turned into a mute without end.
            let until_ms = match m.get("untilMs") {
                Some(Value::Null) => None,
                Some(t) => match t.as_i64().filter(|t| *t > 0) {
                    Some(t) => Some(t),
                    None => continue,
                },
                None => continue,
            };
            c.mutes.insert(
                key.to_string(),
                Mute {
                    until_ms,
                    on_service: m.get("onService").and_then(Value::as_bool) == Some(true),
                },
            );
        }
        c.marked_unread = v
            .get("markedUnread")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|k| key_ok(k))
            .take(MAX_ENTRIES)
            .map(str::to_string)
            .collect();
        c
    }

    pub fn to_value(&self) -> Value {
        let mutes: Vec<Value> = self
            .mutes
            .iter()
            .map(|(k, m)| json!({"key": k, "untilMs": m.until_ms, "onService": m.on_service}))
            .collect();
        json!({"version": VERSION, "recentEmoji": self.recent_emoji, "mutes": mutes,
               "markedUnread": self.marked_unread})
    }

    /// An emoji was used: it goes to the front. `false` when it is not an emoji or already first.
    pub fn use_emoji(&mut self, emoji: &str) -> bool {
        if !emoji_ok(emoji) || self.recent_emoji.first().is_some_and(|e| e == emoji) {
            return false;
        }
        self.recent_emoji.retain(|e| e != emoji);
        self.recent_emoji.insert(0, emoji.to_string());
        self.recent_emoji.truncate(MAX_RECENT_EMOJI);
        true
    }

    /// Mutes a conversation as `how` says (`Off` ends the mute). Returns the new mute, `None`
    /// for none (`Off`, or a list that is full).
    pub fn mute(&mut self, key: &str, how: MuteFor, now_ms: i64) -> Option<Mute> {
        if !key_ok(key) {
            return None;
        }
        if how == MuteFor::Off {
            self.release(key);
            return None;
        }
        if !self.mutes.contains_key(key) && self.mutes.len() >= MAX_ENTRIES {
            return None;
        }
        let mute = Mute {
            until_ms: how.until(now_ms),
            on_service: false,
        };
        self.mutes.insert(key.to_string(), mute);
        Some(mute)
    }

    /// Ends the mute here. One the service holds stays as an expired entry until the service
    /// has taken it back (`pending_release`, `service_released`), so a missed call is tried again.
    pub fn release(&mut self, key: &str) {
        match self.mutes.get_mut(key) {
            Some(m) if m.on_service => m.until_ms = Some(RELEASED),
            _ => {
                self.mutes.remove(key);
            }
        }
    }

    /// Ends every mute here (see `release`).
    pub fn release_all(&mut self) {
        self.mutes.retain(|_, m| m.on_service);
        self.mutes
            .values_mut()
            .for_each(|m| m.until_ms = Some(RELEASED));
    }

    /// The keys of mutes that ended and that the service still has to take back.
    pub fn pending_release(&self, now_ms: i64) -> Vec<String> {
        self.mutes
            .iter()
            .filter(|(_, m)| m.on_service && !m.active(now_ms))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// The service took the mute back: an entry that has ended goes. A newer mute stays.
    pub fn service_released(&mut self, key: &str, now_ms: i64) {
        if self
            .mutes
            .get(key)
            .is_some_and(|m| m.on_service && !m.active(now_ms))
        {
            self.mutes.remove(key);
        }
    }

    /// Notes that the service knows about the mute.
    pub fn mute_on_service(&mut self, key: &str, until_ms: Option<i64>) {
        // Only the mute that was sent: a newer choice of the person is not marked.
        if let Some(m) = self.mutes.get_mut(key)
            && m.until_ms == until_ms
        {
            m.on_service = true;
        }
    }

    pub fn set_marked_unread(&mut self, key: &str, on: bool) -> bool {
        if !on {
            return self.marked_unread.remove(key);
        }
        if !key_ok(key)
            || (!self.marked_unread.contains(key) && self.marked_unread.len() >= MAX_ENTRIES)
        {
            return false;
        }
        self.marked_unread.insert(key.to_string())
    }

    /// Whether a mute has run out at `now_ms` that can go (the service holds none of it).
    pub fn has_expired(&self, now_ms: i64) -> bool {
        self.mutes
            .values()
            .any(|m| !m.active(now_ms) && !m.on_service)
    }

    /// Takes the mutes away that have run out and that the service does not hold. The ones it
    /// holds stay until it has taken them back (`pending_release`).
    pub fn expire(&mut self, now_ms: i64) {
        self.mutes.retain(|_, m| m.active(now_ms) || m.on_service);
    }

    /// The keys that are muted at `now_ms`.
    pub fn muted_keys(&self, now_ms: i64) -> BTreeSet<String> {
        self.mutes
            .iter()
            .filter(|(_, m)| m.active(now_ms))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// An account is gone: so is what names its conversations. `true` when anything changed.
    pub fn forget_account(&mut self, account: &str) -> bool {
        let prefix = format!("{account}|");
        let (a, b) = (self.mutes.len(), self.marked_unread.len());
        self.mutes.retain(|k, _| !k.starts_with(&prefix));
        self.marked_unread.retain(|k| !k.starts_with(&prefix));
        (a, b) != (self.mutes.len(), self.marked_unread.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_700_000_000_000;

    #[test]
    fn the_recent_emoji_are_newest_first_unique_and_bounded() {
        let mut c = Comfort::default();
        assert!(c.use_emoji("😀") && c.use_emoji("👍") && c.use_emoji("😀"));
        assert_eq!(c.recent_emoji, ["😀", "👍"]);
        // The one that is first already changes nothing.
        assert!(!c.use_emoji("😀"));
        for i in 0..40u32 {
            c.use_emoji(&char::from_u32(0x1F600 + i).unwrap().to_string());
        }
        assert_eq!(c.recent_emoji.len(), MAX_RECENT_EMOJI);
        assert_eq!(
            c.recent_emoji[0],
            char::from_u32(0x1F600 + 39).unwrap().to_string()
        );
        // A family with joiners is one emoji; text, spaces and controls are not.
        assert!(c.use_emoji("👨‍👩‍👧"));
        for bad in ["", "a b", "x\ny", "\u{0}", &"é".repeat(40)] {
            assert!(!c.use_emoji(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_mute_lasts_as_long_as_asked_and_ends_on_time() {
        let mut c = Comfort::default();
        let day = 24 * HOUR_MS;
        for (how, until) in [
            ("1h", Some(NOW + HOUR_MS)),
            ("8h", Some(NOW + 8 * HOUR_MS)),
            ("1d", Some(NOW + day)),
            ("1w", Some(NOW + 7 * day)),
            ("forever", None),
        ] {
            let key = format!("a|{how}");
            let m = c.mute(&key, MuteFor::parse(how).unwrap(), NOW).unwrap();
            assert_eq!((m.until_ms, m.on_service), (until, false), "{how}");
        }
        assert!(MuteFor::parse("2h").is_none() && MuteFor::parse("").is_none());
        // Just before the end it is muted, at the end it is not.
        assert!(c.muted_keys(NOW + HOUR_MS - 1).contains("a|1h"));
        assert!(!c.muted_keys(NOW + HOUR_MS).contains("a|1h"));
        assert!(!c.has_expired(NOW + HOUR_MS - 1) && c.has_expired(NOW + HOUR_MS));
        // The forever mute survives any time.
        assert!(c.muted_keys(i64::MAX).contains("a|forever"));
        c.expire(NOW + 8 * HOUR_MS);
        assert!(c.mutes.contains_key("a|1d") && !c.mutes.contains_key("a|1h"));
        assert!(!c.mutes.contains_key("a|8h"));
        // Unmuting.
        assert!(c.mute("a|1d", MuteFor::Off, NOW).is_none());
        assert!(!c.mutes.contains_key("a|1d"));
    }

    #[test]
    fn the_service_note_only_marks_the_mute_that_was_sent() {
        let mut c = Comfort::default();
        let first = c.mute("a|c", MuteFor::Hours(1), NOW).unwrap();
        // The person chose again meanwhile: the answer of the first call is not for this one.
        c.mute("a|c", MuteFor::Hours(8), NOW);
        c.mute_on_service("a|c", first.until_ms);
        assert!(!c.mutes["a|c"].on_service);
        c.mute_on_service("a|c", Some(NOW + 8 * HOUR_MS));
        assert!(c.mutes["a|c"].on_service);
    }

    #[test]
    fn the_lists_are_bounded_and_keys_are_checked() {
        let mut c = Comfort::default();
        for i in 0..MAX_ENTRIES + 5 {
            c.mute(&format!("a|{i}"), MuteFor::Forever, NOW);
            c.set_marked_unread(&format!("a|{i}"), true);
        }
        assert_eq!(
            (c.mutes.len(), c.marked_unread.len()),
            (MAX_ENTRIES, MAX_ENTRIES)
        );
        // An entry that is there can still change when the list is full.
        assert!(c.mute("a|0", MuteFor::Hours(1), NOW).is_some());
        assert!(c.mute("no-separator", MuteFor::Forever, NOW).is_none());
        assert!(!c.set_marked_unread("no-separator", true));
        assert!(
            c.mute(
                &format!("a|{}", "x".repeat(MAX_KEY_BYTES)),
                MuteFor::Forever,
                NOW
            )
            .is_none()
        );
    }

    #[test]
    fn marks_and_mutes_go_with_their_account() {
        let mut c = Comfort::default();
        c.mute("a|1", MuteFor::Forever, NOW);
        c.mute("ab|1", MuteFor::Forever, NOW);
        c.set_marked_unread("a|2", true);
        c.set_marked_unread("b|2", true);
        assert!(c.forget_account("a"));
        assert_eq!(c.mutes.keys().collect::<Vec<_>>(), ["ab|1"]);
        assert_eq!(c.marked_unread.iter().collect::<Vec<_>>(), ["b|2"]);
        assert!(!c.forget_account("a"));
    }

    #[test]
    fn the_stored_form_round_trips_and_a_hostile_one_gives_defaults_for_what_is_wrong() {
        let mut c = Comfort::default();
        c.use_emoji("👍");
        c.mute("a|1", MuteFor::Hours(1), NOW);
        c.mute("a|2", MuteFor::Forever, NOW);
        c.mute_on_service("a|2", None);
        c.set_marked_unread("a|3", true);
        assert_eq!(Comfort::from_value(&c.to_value()), c);
        for v in [
            json!(null),
            json!([]),
            json!({"version": 99, "recentEmoji": ["x"]}),
            json!({"version": 1, "recentEmoji": [1, "a b", "", "😀", "😀"], "mutes": [3, {}, {"key": "x"},
                {"key": "a|1", "untilMs": "soon"}, {"key": "a|2", "untilMs": -5, "onService": "yes"}],
                "markedUnread": [1, "x", "a|1"]}),
        ] {
            let c = Comfort::from_value(&v);
            assert!(c.recent_emoji.len() <= 1 && c.mutes.len() <= 2 && c.marked_unread.len() <= 1);
            // Whatever came in, what comes out is valid again.
            assert_eq!(Comfort::from_value(&c.to_value()), c);
        }
        // A damaged end is not "until turned off": the entry goes. Only `null` is that.
        let c = Comfort::from_value(&json!({"version": 1, "mutes": [
            {"key": "a|1", "untilMs": "soon"}, {"key": "a|2", "untilMs": -5, "onService": "yes"},
            {"key": "a|3"}, {"key": "a|4", "untilMs": 0}, {"key": "a|5", "untilMs": null},
            {"key": "a|6", "untilMs": 5_000}]}));
        assert_eq!(c.mutes.keys().collect::<Vec<_>>(), ["a|5", "a|6"]);
        assert_eq!(
            c.mutes["a|5"],
            Mute {
                until_ms: None,
                on_service: false
            }
        );
    }

    #[test]
    fn a_mute_the_service_holds_stays_until_the_service_took_it_back() {
        let mut c = Comfort::default();
        c.mute("a|1", MuteFor::Hours(1), NOW);
        c.mute_on_service("a|1", Some(NOW + HOUR_MS));
        c.mute("a|2", MuteFor::Hours(1), NOW);
        let later = NOW + 2 * HOUR_MS;
        assert!(c.has_expired(later), "a|2 can go");
        c.expire(later);
        assert_eq!(c.mutes.keys().collect::<Vec<_>>(), ["a|1"]);
        assert!(!c.has_expired(later), "nothing is left that can simply go");
        assert_eq!(c.pending_release(later), ["a|1"]);
        assert!(c.muted_keys(later).is_empty(), "it is not muted any more");
        c.service_released("a|1", later);
        assert!(c.mutes.is_empty());
        // Unmuting and clearing keep what the service holds, as released.
        c.mute("a|3", MuteFor::Forever, NOW);
        c.mute_on_service("a|3", None);
        c.mute("a|4", MuteFor::Forever, NOW);
        c.release_all();
        assert_eq!(c.mutes.keys().collect::<Vec<_>>(), ["a|3"]);
        assert_eq!(c.pending_release(NOW), ["a|3"]);
        assert_eq!(Comfort::from_value(&c.to_value()), c, "survives a restart");
        // A mute chosen again while it was pending is not taken away by the answer.
        c.mute("a|3", MuteFor::Forever, NOW);
        c.service_released("a|3", NOW);
        assert!(c.mutes.contains_key("a|3"));
        c.mute_on_service("a|3", None);
        c.mute("a|3", MuteFor::Off, NOW);
        assert_eq!(c.pending_release(NOW), ["a|3"]);
    }
}
