//! Scheduled messages: the data model and the time logic. No I/O, no clock of its own
//! (every function takes the time or a zone function), so tests never sleep.
//!
//! A scheduled message is kept locally (`schedvault.rs`, sealed like the drafts) and
//! sent by the hub (`hub/sched.rs`) while the program runs. This file knows what an
//! item is, how a local wall-clock time becomes a moment, which presets exist and when
//! an item counts as missed.
//!
//! Time zones: the interface only knows the offset of the local zone at a given moment
//! (`Clock::utc_offset_at`). A wall-clock time is turned into a moment with the offsets
//! before and after it, so daylight saving changes are handled: a time that does not
//! exist (the clock jumps over it) moves forward by the length of the jump, a time that
//! exists twice is the first one.

use serde::{Deserialize, Serialize};

use super::mention::Picked;

/// The most scheduled items at a time.
pub const MAX_ITEMS: usize = 100;
/// The longest text of an item (bytes), as for a draft.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
/// The most files on one item.
pub const MAX_FILES: usize = 10;
/// The most bytes of files on one item (the attachment limit of the backends).
pub const MAX_ITEM_BYTES: u64 = whinchat_protocol::attachment::MAX_ATTACHMENT_BYTES;
/// The most bytes of files on all items together.
pub const MAX_TOTAL_BYTES: u64 = 4 * MAX_ITEM_BYTES;
/// How long after the due time a message is still sent by itself. Later it is a missed
/// time and the person decides.
pub const GRACE_MS: i64 = 5 * 60_000;
/// How long a send that failed for a reason that may pass waits for the next try.
pub const RETRY_MS: i64 = 15_000;
/// The furthest ahead a message can be scheduled.
pub const MAX_AHEAD_MS: i64 = 366 * 86_400_000;
/// The longest name of a conversation or an account kept with an item (file names follow
/// `whinchat_protocol::sanitize_filename`).
pub const MAX_NAME_CHARS: usize = 200;
/// The longest account key and conversation id of an item (bytes) that the stored list keeps.
pub const MAX_ACCOUNT_BYTES: usize = 200;
pub const MAX_CONVERSATION_BYTES: usize = 400;

/// Where an item stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// Waits for its time (or, after its time, for the connection, within the grace window).
    #[default]
    Waiting,
    /// The send began. Written to disk before the first byte goes out: if the program
    /// ends now, the next start does not know whether the message arrived and asks.
    Sending,
    /// Found in `Sending` at the start. Nothing is sent again without the person.
    Uncertain,
    /// The service refused it, or it failed for good. The person can try again.
    Failed,
    /// The account or the conversation is gone.
    Cannot,
}

/// A file kept with an item: the sealed copy is in the blob store under `blob`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    /// 32 lower-case hex digits; the name of the blob file.
    pub blob: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
}

/// One scheduled message.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Item {
    /// 32 lower-case hex digits.
    pub id: String,
    /// The account key (`corp:p1`) and the conversation id.
    pub account: String,
    pub conversation: String,
    /// The conversation's name and the account's label when it was scheduled, for the
    /// list when the account is gone.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub account_label: String,
    pub text: String,
    #[serde(default)]
    pub picked: Vec<Picked>,
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub files: Vec<FileRef>,
    /// When it goes out, milliseconds since the epoch.
    pub due_ms: i64,
    #[serde(default)]
    pub created_ms: i64,
    #[serde(default)]
    pub phase: Phase,
    /// How many parts went out (the text is the first, then each file). A send that is
    /// taken up again starts after them.
    #[serde(default)]
    pub progress: u32,
    #[serde(default)]
    pub attempts: u32,
    /// The earliest moment of the next try after a failure that may pass.
    #[serde(default)]
    pub retry_at_ms: i64,
    /// Why it failed or cannot be sent: a short key (`network`, `not-found`, `account`, ...).
    #[serde(default)]
    pub reason: String,
}

impl Item {
    /// The parts that go out, in order: the text (when there is any), then the files.
    pub fn parts(&self) -> u32 {
        let text = u32::from(!self.text.trim().is_empty());
        text + u32::try_from(self.files.len()).unwrap_or(u32::MAX)
    }

    /// The bytes of its files.
    pub fn file_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// The due time passed by more than the grace window and it was not sent: the person
    /// decides. Only a waiting item can be missed.
    pub fn missed(&self, now_ms: i64) -> bool {
        self.phase == Phase::Waiting && is_missed(self.due_ms, now_ms)
    }

    /// Needs a decision of the person: a missed time, or a send that may or may not have
    /// arrived.
    pub fn needs_decision(&self, now_ms: i64) -> bool {
        self.phase == Phase::Uncertain || self.missed(now_ms)
    }
}

/// Whether `due_ms` is further back than the grace window.
pub fn is_missed(due_ms: i64, now_ms: i64) -> bool {
    now_ms.saturating_sub(due_ms) > GRACE_MS
}

/// Whether a person may set this due time now: in the future and not more than a year ahead.
pub fn due_ok(due_ms: i64, now_ms: i64) -> bool {
    due_ms > now_ms && due_ms <= now_ms.saturating_add(MAX_AHEAD_MS)
}

/// `true` for a 32-digit lower-case hex id (item and blob names; nothing else becomes a path).
pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A new random id.
pub fn new_id() -> Option<String> {
    use std::fmt::Write as _;
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).ok()?;
    let mut s = String::with_capacity(32);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    Some(s)
}

// ---- calendar arithmetic ----

/// A date and a time of the local wall clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Local {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

/// Days since 1970-01-01 of a date of the proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from((month + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day number (the opposite of [`days_from_civil`]).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

impl Local {
    /// `None` for a date or time that does not exist on any calendar (month 13, 31 June, 24:00).
    pub fn new(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> Option<Self> {
        let ok = (1..=12).contains(&month)
            && day >= 1
            && day <= days_in_month(i64::from(year), month)
            && hour < 24
            && minute < 60
            && (1970..=9999).contains(&year);
        ok.then_some(Self {
            year,
            month,
            day,
            hour,
            minute,
        })
    }

    /// The local wall clock of a moment, given the offset of the zone then.
    pub fn of(ms: i64, offset_secs: i32) -> Self {
        let local = ms.div_euclid(1000) + i64::from(offset_secs);
        let (days, rest) = (local.div_euclid(86_400), local.rem_euclid(86_400));
        let (y, m, d) = civil_from_days(days);
        Self {
            year: i32::try_from(y).unwrap_or(1970),
            month: m,
            day: d,
            hour: u32::try_from(rest / 3600).unwrap_or(0),
            minute: u32::try_from(rest % 3600 / 60).unwrap_or(0),
        }
    }

    /// The wall clock as if it were UTC, in seconds since the epoch.
    fn wall_secs(self) -> i64 {
        days_from_civil(i64::from(self.year), self.month, self.day) * 86_400
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
    }

    /// The same time on the next day (the calendar day, not 24 hours).
    fn next_day(self) -> Self {
        let (y, m, d) =
            civil_from_days(days_from_civil(i64::from(self.year), self.month, self.day) + 1);
        Self {
            year: i32::try_from(y).unwrap_or(self.year),
            month: m,
            day: d,
            ..self
        }
    }

    /// Monday 0 to Sunday 6.
    fn weekday(self) -> u32 {
        let days = days_from_civil(i64::from(self.year), self.month, self.day);
        u32::try_from((days + 3).rem_euclid(7)).unwrap_or(0)
    }
}

/// How a wall-clock time became a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved {
    pub ms: i64,
    /// The time does not exist (the clock jumps over it): the moment is later by the
    /// length of the jump.
    pub shifted: bool,
    /// The time exists twice (the clock goes back): the first one was taken.
    pub ambiguous: bool,
}

/// The moment of a wall-clock time. `offset_at(ms)` gives the offset of the zone, in
/// seconds ahead of UTC, at a moment.
pub fn resolve_local(l: Local, offset_at: &dyn Fn(i64) -> i32) -> Resolved {
    let wall = l.wall_secs();
    // The offsets a day before and a day after: they differ only around a change.
    let before = offset_at((wall - 86_400) * 1000);
    let after = offset_at((wall + 86_400) * 1000);
    let mut valid: Vec<i64> = [before, after]
        .into_iter()
        .map(|o| (wall - i64::from(o), o))
        .filter(|(utc, o)| offset_at(utc * 1000) == *o)
        .map(|(utc, _)| utc)
        .collect();
    valid.sort_unstable();
    valid.dedup();
    match valid.first() {
        Some(&utc) => Resolved {
            ms: utc * 1000,
            shifted: false,
            ambiguous: valid.len() > 1,
        },
        // In the gap: the offset from before the jump puts it after the jump.
        None => Resolved {
            ms: (wall - i64::from(before)) * 1000,
            shifted: true,
            ambiguous: false,
        },
    }
}

/// A preset the dialog offers: its id and the moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub ms: i64,
}

/// The presets from `now_ms` on: 30 minutes, an hour, three hours, this evening (18:00, when
/// it is at least half an hour away), tomorrow 08:00 and the next Monday 08:00 (when that
/// is not tomorrow). Moments are whole minutes.
pub fn presets(now_ms: i64, offset_at: &dyn Fn(i64) -> i32) -> Vec<Preset> {
    let minute = |ms: i64| ms - ms.rem_euclid(60_000);
    let mut out: Vec<Preset> = [("in-30m", 30), ("in-1h", 60), ("in-3h", 180)]
        .into_iter()
        .map(|(id, m)| Preset {
            id,
            ms: minute(now_ms) + m * 60_000,
        })
        .collect();
    let today = Local::of(now_ms, offset_at(now_ms));
    let at = |l: Local, hour: u32| Local {
        hour,
        minute: 0,
        ..l
    };
    let evening = resolve_local(at(today, 18), offset_at).ms;
    if evening >= now_ms + 30 * 60_000 {
        out.push(Preset {
            id: "evening",
            ms: evening,
        });
    }
    let tomorrow = at(today.next_day(), 8);
    out.push(Preset {
        id: "tomorrow",
        ms: resolve_local(tomorrow, offset_at).ms,
    });
    let mut monday = tomorrow;
    while monday.weekday() != 0 || monday == tomorrow {
        monday = monday.next_day();
    }
    out.push(Preset {
        id: "monday",
        ms: resolve_local(monday, offset_at).ms,
    });
    out.retain(|p| p.ms > now_ms);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_MS: i64 = 86_400_000;

    /// A zone like Central Europe: +1 h, +2 h from 2024-03-31 01:00 UTC to 2024-10-27 01:00 UTC.
    fn berlin(ms: i64) -> i32 {
        const SPRING: i64 = 1_711_846_800_000; // 2024-03-31T01:00:00Z
        const AUTUMN: i64 = 1_729_990_800_000; // 2024-10-27T01:00:00Z
        if (SPRING..AUTUMN).contains(&ms) {
            7200
        } else {
            3600
        }
    }

    fn utc(_: i64) -> i32 {
        0
    }

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> Local {
        Local::new(y, mo, d, h, mi).unwrap()
    }

    #[test]
    fn calendar_arithmetic_round_trips() {
        for (y, m, d) in [(1970, 1, 1), (2000, 2, 29), (2024, 12, 31), (2100, 3, 1)] {
            let n = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(n), (y, m, d));
        }
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2024, 1, 1), 19_723);
        assert_eq!(at(2024, 1, 1, 0, 0).weekday(), 0, "2024-01-01 was a Monday");
        assert_eq!(at(2024, 1, 7, 0, 0).weekday(), 6);
        assert!(Local::new(2023, 2, 29, 0, 0).is_none());
        assert!(Local::new(2024, 2, 29, 0, 0).is_some());
        assert!(Local::new(2024, 13, 1, 0, 0).is_none());
        assert!(Local::new(2024, 4, 31, 0, 0).is_none());
        assert!(Local::new(2024, 4, 30, 24, 0).is_none());
        assert!(Local::new(2024, 4, 30, 23, 60).is_none());
        assert!(Local::new(1969, 12, 31, 0, 0).is_none());
    }

    #[test]
    fn the_wall_clock_of_a_moment_follows_the_offset() {
        let l = Local::of(1_704_067_200_000, 3600); // 2024-01-01T00:00Z in +1 h
        assert_eq!(l, at(2024, 1, 1, 1, 0));
        let l = Local::of(1_704_067_200_000, -5 * 3600);
        assert_eq!(l, at(2023, 12, 31, 19, 0));
    }

    #[test]
    fn an_ordinary_time_resolves_once() {
        let r = resolve_local(at(2024, 1, 15, 8, 0), &berlin);
        assert_eq!(r.ms, 1_705_302_000_000); // 07:00Z
        assert!(!r.shifted && !r.ambiguous);
        let r = resolve_local(at(2024, 7, 15, 8, 0), &berlin);
        assert_eq!(r.ms, 1_721_023_200_000); // 06:00Z
        assert!(!r.shifted && !r.ambiguous);
        assert_eq!(
            resolve_local(at(2024, 1, 1, 0, 0), &utc).ms,
            1_704_067_200_000
        );
    }

    #[test]
    fn a_time_the_clock_jumps_over_moves_forward() {
        // 2024-03-31 02:30 does not exist in the zone: 02:00 became 03:00.
        let r = resolve_local(at(2024, 3, 31, 2, 30), &berlin);
        assert!(r.shifted && !r.ambiguous);
        assert_eq!(Local::of(r.ms, berlin(r.ms)), at(2024, 3, 31, 3, 30));
        // Just before and after the gap are plain.
        assert!(!resolve_local(at(2024, 3, 31, 1, 59), &berlin).shifted);
        assert!(!resolve_local(at(2024, 3, 31, 3, 0), &berlin).shifted);
    }

    #[test]
    fn a_time_that_exists_twice_is_the_first_one() {
        // 2024-10-27 02:30 happens at 00:30Z (+2 h) and at 01:30Z (+1 h).
        let r = resolve_local(at(2024, 10, 27, 2, 30), &berlin);
        assert!(r.ambiguous && !r.shifted);
        assert_eq!(r.ms, 1_729_989_000_000, "00:30Z, the first one");
        assert_eq!(Local::of(r.ms, berlin(r.ms)), at(2024, 10, 27, 2, 30));
        assert!(!resolve_local(at(2024, 10, 27, 1, 59), &berlin).ambiguous);
        assert!(!resolve_local(at(2024, 10, 27, 3, 0), &berlin).ambiguous);
    }

    #[test]
    fn eight_in_the_morning_stays_eight_across_a_change() {
        let before = resolve_local(at(2024, 3, 30, 8, 0), &berlin).ms;
        let after = resolve_local(at(2024, 3, 31, 8, 0), &berlin).ms;
        assert_eq!(
            after - before,
            DAY_MS - 3_600_000,
            "the day is an hour shorter"
        );
        let before = resolve_local(at(2024, 10, 26, 8, 0), &berlin).ms;
        let after = resolve_local(at(2024, 10, 27, 8, 0), &berlin).ms;
        assert_eq!(after - before, DAY_MS + 3_600_000, "and an hour longer");
    }

    #[test]
    fn presets_follow_the_local_day_and_the_change() {
        // Saturday 2024-03-30 20:00 local (19:00Z): the evening is gone; tomorrow is the
        // day of the change (08:00 local is 06:00Z); Monday is the 1st of April.
        let now = resolve_local(at(2024, 3, 30, 20, 0), &berlin).ms;
        let p = presets(now, &berlin);
        let ids: Vec<_> = p.iter().map(|p| p.id).collect();
        assert_eq!(ids, ["in-30m", "in-1h", "in-3h", "tomorrow", "monday"]);
        let get = |id| p.iter().find(|p| p.id == id).unwrap().ms;
        assert_eq!(
            Local::of(get("tomorrow"), berlin(get("tomorrow"))),
            at(2024, 3, 31, 8, 0)
        );
        assert_eq!(
            Local::of(get("monday"), berlin(get("monday"))),
            at(2024, 4, 1, 8, 0)
        );
        assert_eq!(
            get("in-1h") - now,
            3_600_000 + (60_000 - now.rem_euclid(60_000)) % 60_000
        );
        // Friday morning: the evening is offered, and Monday is not tomorrow.
        let now = resolve_local(at(2024, 3, 29, 9, 0), &berlin).ms;
        let p = presets(now, &berlin);
        assert!(p.iter().any(|p| p.id == "evening"));
        let monday = p.iter().find(|p| p.id == "monday").unwrap().ms;
        assert_eq!(Local::of(monday, berlin(monday)), at(2024, 4, 1, 8, 0));
        // Sunday: tomorrow is the Monday, so there is one entry for it.
        let now = resolve_local(at(2024, 3, 31, 9, 0), &berlin).ms;
        let p = presets(now, &berlin);
        let tomorrow = p.iter().find(|p| p.id == "tomorrow").unwrap().ms;
        let monday = p.iter().find(|p| p.id == "monday").unwrap().ms;
        assert_eq!(Local::of(tomorrow, berlin(tomorrow)), at(2024, 4, 1, 8, 0));
        assert_eq!(Local::of(monday, berlin(monday)), at(2024, 4, 8, 8, 0));
    }

    #[test]
    fn a_missed_time_is_one_past_the_grace_window() {
        let due = 1_000_000;
        assert!(!is_missed(due, due - 10));
        assert!(!is_missed(due, due));
        assert!(!is_missed(due, due + GRACE_MS));
        assert!(is_missed(due, due + GRACE_MS + 1));
        // A clock that went back: not missed, the time lies ahead again.
        assert!(!is_missed(due, due - 3_600_000));
        let item = Item {
            due_ms: due,
            ..Item::default()
        };
        assert!(item.missed(due + GRACE_MS + 1));
        let sending = Item {
            phase: Phase::Sending,
            ..item.clone()
        };
        assert!(!sending.missed(due + GRACE_MS + 1));
        let unsure = Item {
            phase: Phase::Uncertain,
            ..item
        };
        assert!(unsure.needs_decision(due - 1));
    }

    #[test]
    fn a_due_time_must_lie_ahead_and_not_too_far() {
        assert!(due_ok(1001, 1000));
        assert!(!due_ok(1000, 1000));
        assert!(!due_ok(5, 1000));
        assert!(due_ok(1000 + MAX_AHEAD_MS, 1000));
        assert!(!due_ok(1001 + MAX_AHEAD_MS, 1000));
    }

    #[test]
    fn ids_are_hex_and_nothing_else_is_a_path() {
        let id = new_id().unwrap();
        assert!(valid_id(&id));
        assert!(!valid_id("../etc/passwd"));
        assert!(!valid_id(&id.to_uppercase()));
        assert!(!valid_id(&id[1..]));
        assert_ne!(new_id().unwrap(), id);
    }

    #[test]
    fn parts_count_the_text_and_the_files() {
        let mut i = Item::default();
        assert_eq!(i.parts(), 0);
        i.text = "hi".into();
        assert_eq!(i.parts(), 1);
        i.files.push(FileRef {
            blob: "0".repeat(32),
            name: "a.txt".into(),
            mime: String::new(),
            size: 5,
        });
        assert_eq!(i.parts(), 2);
        assert_eq!(i.file_bytes(), 5);
        i.text = "  ".into();
        assert_eq!(i.parts(), 1, "a file alone is a message");
    }
}
