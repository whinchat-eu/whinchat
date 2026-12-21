//! Calendars and events, as plain data.

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub String);
    };
}

id!(
    /// Opaque identifier of a calendar, unique within one account.
    CalendarId
);
id!(
    /// Opaque identifier of an event, unique within its calendar.
    CalendarEventId
);

/// A calendar of an account.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Calendar {
    pub id: CalendarId,
    pub name: String,
    /// The account may create, change and delete events here.
    pub writable: bool,
    /// The account's main calendar.
    pub primary: bool,
}

/// How an event shows the person in their availability.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum BusyStatus {
    Free,
    Tentative,
    Busy,
    OutOfOffice,
    WorkingElsewhere,
    #[default]
    Unknown,
}

/// A half-open time range `[start_ms, end_ms)`, in milliseconds since the Unix
/// epoch (UTC).
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeRange {
    pub start_ms: i64,
    pub end_ms: i64,
}

/// An event. Times are milliseconds since the Unix epoch (UTC); an all-day
/// event covers whole days, `start_ms` at the first day's midnight in the
/// calendar's zone.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct CalendarEvent {
    /// Empty in `create_event`'s input; the service assigns it.
    pub id: CalendarEventId,
    pub calendar_id: CalendarId,
    /// `None` when the service hides the title (a private event or a
    /// free/busy-only share). Such an event is still shown, as busy time.
    pub title: Option<String>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub all_day: bool,
    pub busy_status: BusyStatus,
    pub organizer: Option<String>,
    pub location: Option<String>,
    /// Address of the online meeting, when there is one.
    pub online_meeting_url: Option<String>,
    /// The service's version tag. `update_event` and `delete_event` send it
    /// back; a stale tag fails with `ErrorKind::Conflict`.
    pub etag: Option<String>,
    /// Set on events this program created for a sync (for example busy blocks
    /// that mirror another calendar), so a sync recognises its own events and
    /// never mirrors them back. Opaque; the backend stores it with the event
    /// where the service allows, and the interface keeps its own record where
    /// it does not.
    pub origin_marker: Option<String>,
    /// One appointment of a repeating series (an instance or an exception), or
    /// the series itself. Such an event is not changed or deleted on its own
    /// through this interface. Set by the backend when it reads.
    #[serde(default)]
    pub recurring: bool,
}
