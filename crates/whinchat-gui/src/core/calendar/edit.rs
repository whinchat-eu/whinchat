//! Creating, changing and deleting appointments from the interface, and the
//! confirmation that has to come first. Pure: no state of the hub, no backend.
//!
//! Nothing is written because of a sync or a refresh, and nothing is written
//! because an action was asked for: an action ([`Draft`] with an [`EditOp`])
//! only makes a [`Proposal`], which names the account, the appointment and the
//! time. The proposal carries a random single-use token; the write happens only
//! when the interface hands that token back ([`take_confirmed`]), within
//! [`PROPOSAL_TTL_MS`], and only once. A proposal that is replaced, cancelled,
//! expired or used is gone.
//!
//! Writing is a per-account setting that is off by default and never exported
//! (`AccountMeta::calendar_edit`). Appointments that mirror another calendar
//! (they carry an origin marker), members of a series, appointments whose title
//! the service hides, and appointments without a version tag cannot be changed
//! or deleted from here.

use whinchat_protocol::{BusyStatus, CalendarEvent, CalendarId};

/// How long a proposal waits for its confirmation.
pub const PROPOSAL_TTL_MS: i64 = 10 * 60_000;
/// The longest title and place, in characters.
pub const MAX_TEXT_CHARS: usize = 200;
/// The longest appointment.
pub const MAX_DURATION_MS: i64 = 366 * 86_400_000;
/// Times outside 1970 to 2100 are refused.
const MAX_TIME_MS: i64 = 4_102_444_800_000;

/// What the person wants to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditOp {
    Create,
    Update,
    Delete,
}

impl EditOp {
    pub fn name(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }
}

/// The fields of an appointment the interface edits. An all-day appointment
/// runs from the UTC midnight of its first day to the UTC midnight after its
/// last day, like the events the backends return.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub title: String,
    pub location: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub all_day: bool,
}

/// Why nothing was proposed or written. The names (`calendar-edit-refused-<name>`)
/// are texts of the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The account's "allow editing" setting is off.
    Off,
    /// The backend says it cannot write (or the permission is missing).
    NoWrite,
    /// The account is not connected, or blocked, or its calendar is off.
    Unavailable,
    /// The account has no calendar the program may write to.
    NoCalendar,
    /// The appointment is not (or no longer) in the agenda.
    Unknown,
    /// A block that mirrors another calendar: the mirroring owns it.
    Mirrored,
    /// One appointment of a series.
    Series,
    /// The service hides the title (a private appointment).
    Hidden,
    /// The service gave no version tag, so a change could not be checked.
    NoVersion,
    /// The title is empty or holds control characters.
    Title,
    /// The place holds control characters.
    Place,
    /// Title or place too long.
    TooLong,
    /// The time is out of range, or the end is not after the start.
    Time,
    /// The token does not belong to a waiting proposal (wrong, used, expired).
    Token,
}

impl Refusal {
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::NoWrite => "no-write",
            Self::Unavailable => "unavailable",
            Self::NoCalendar => "no-calendar",
            Self::Unknown => "unknown",
            Self::Mirrored => "mirrored",
            Self::Series => "series",
            Self::Hidden => "hidden",
            Self::NoVersion => "no-version",
            Self::Title => "title",
            Self::Place => "place",
            Self::TooLong => "too-long",
            Self::Time => "time",
            Self::Token => "token",
        }
    }
}

/// Checks what the person typed. The title is trimmed by the caller of
/// [`event_from`]; here it must not be empty and no field may hold a control
/// character (a line break in a title is never wanted, and the iCalendar and
/// JSON writers do not depend on this: it is the first of several checks).
pub fn validate(d: &Draft) -> Result<(), Refusal> {
    let title = d.title.trim();
    if title.is_empty() || title.chars().any(char::is_control) {
        return Err(Refusal::Title);
    }
    if d.location.chars().any(char::is_control) {
        return Err(Refusal::Place);
    }
    if title.chars().count() > MAX_TEXT_CHARS || d.location.chars().count() > MAX_TEXT_CHARS {
        return Err(Refusal::TooLong);
    }
    let day = 86_400_000;
    if !(0..MAX_TIME_MS).contains(&d.start_ms)
        || !(0..MAX_TIME_MS).contains(&d.end_ms)
        || d.end_ms <= d.start_ms
        || d.end_ms - d.start_ms > MAX_DURATION_MS
        || d.all_day && (d.start_ms % day != 0 || d.end_ms % day != 0)
    {
        return Err(Refusal::Time);
    }
    Ok(())
}

/// The event a draft stands for, over `base` (the appointment that is changed,
/// whose id, calendar, version tag and other details stay) or as a new one.
pub fn event_from(d: &Draft, calendar: &CalendarId, base: Option<&CalendarEvent>) -> CalendarEvent {
    let mut e = base.cloned().unwrap_or_else(|| CalendarEvent {
        calendar_id: calendar.clone(),
        busy_status: BusyStatus::Busy,
        ..CalendarEvent::default()
    });
    e.title = Some(d.title.trim().to_string());
    e.location = Some(d.location.trim().to_string()).filter(|l| !l.is_empty());
    e.start_ms = d.start_ms;
    e.end_ms = d.end_ms;
    e.all_day = d.all_day;
    e
}

/// Whether an existing appointment may be changed or deleted from here.
pub fn editable(e: &CalendarEvent) -> Result<(), Refusal> {
    if e.origin_marker.is_some() {
        Err(Refusal::Mirrored)
    } else if e.recurring || e.id.0.contains('#') {
        Err(Refusal::Series)
    } else if e.title.is_none() {
        Err(Refusal::Hidden)
    } else if e.etag.as_deref().is_none_or(str::is_empty) {
        Err(Refusal::NoVersion)
    } else {
        Ok(())
    }
}

/// What waits for the person's confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    /// Random, single use; the interface gets it with the proposal and hands it back.
    pub token: String,
    pub op: EditOp,
    /// The account key.
    pub account: String,
    pub account_label: String,
    pub abbr: String,
    pub color: String,
    pub calendar_name: String,
    /// The appointment as it will be written (for a delete: as it is now).
    pub event: CalendarEvent,
    /// For a change: the appointment as it is now.
    pub before: Option<CalendarEvent>,
    pub made_ms: i64,
}

/// A fresh token: 128 random bits as hex. `None` if the system has no randomness
/// (then nothing is proposed).
pub fn new_token() -> Option<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).ok()?;
    Some(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Takes the proposal out of `slot` when `token` is its token and it has not
/// expired. A wrong token leaves the proposal waiting; an expired one is dropped.
pub fn take_confirmed(
    slot: &mut Option<Proposal>,
    token: &str,
    now_ms: i64,
) -> Result<Proposal, Refusal> {
    let Some(p) = slot.as_ref() else {
        return Err(Refusal::Token);
    };
    if now_ms.saturating_sub(p.made_ms) > PROPOSAL_TTL_MS || now_ms < p.made_ms {
        *slot = None;
        return Err(Refusal::Token);
    }
    // Equal length, compared without stopping at the first difference.
    let same = p.token.len() == token.len()
        && p.token
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if !same || token.is_empty() {
        return Err(Refusal::Token);
    }
    slot.take().ok_or(Refusal::Token)
}
