//! What the calendar logic needs of an account: [`CalendarAccess`]. The real
//! implementation wraps a backend; the tests use an in-memory calendar.

use std::sync::Arc;

use whinchat_protocol::{
    AccountId, Backend, BoxFuture, Calendar, CalendarEvent, CalendarEventId, CalendarId, Result,
    TimeRange,
};

/// One account's calendar operations. The contract is the backend's
/// (`docs/backend-contract.md`): `list_events` covers all calendars of the
/// account, `update_event` and `delete_event` fail with `ErrorKind::Conflict`
/// on a stale etag.
pub trait CalendarAccess: Send + Sync {
    /// The account can list calendars and events.
    fn can_read(&self) -> bool;
    /// The account can create, change and delete events.
    fn can_write(&self) -> bool;
    fn list_calendars(&self) -> BoxFuture<'_, Result<Vec<Calendar>>>;
    fn list_events(&self, range: TimeRange) -> BoxFuture<'_, Result<Vec<CalendarEvent>>>;
    fn create_event<'a>(&'a self, event: &'a CalendarEvent)
    -> BoxFuture<'a, Result<CalendarEvent>>;
    fn update_event<'a>(&'a self, event: &'a CalendarEvent)
    -> BoxFuture<'a, Result<CalendarEvent>>;
    fn delete_event<'a>(
        &'a self,
        calendar: &'a CalendarId,
        event: &'a CalendarEventId,
        etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<()>>;
}

/// A backend's account, as [`CalendarAccess`]. Capabilities are read once.
pub struct BackendAccess {
    backend: Arc<dyn Backend>,
    account: AccountId,
    read: bool,
    write: bool,
}

impl BackendAccess {
    pub fn new(backend: Arc<dyn Backend>, account: AccountId) -> Self {
        let caps = backend.capabilities();
        Self {
            read: caps.calendar_read,
            write: caps.calendar_write,
            backend,
            account,
        }
    }
}

impl BackendAccess {
    /// Like [`BackendAccess::new`], but asks the backend for the events even
    /// when it says it has no calendar: the backend refuses by itself (before
    /// any request), and its answer names the missing permission.
    pub fn trying(backend: Arc<dyn Backend>, account: AccountId) -> Self {
        Self {
            read: true,
            ..Self::new(backend, account)
        }
    }
}

impl CalendarAccess for BackendAccess {
    fn can_read(&self) -> bool {
        self.read
    }
    fn can_write(&self) -> bool {
        self.write
    }
    fn list_calendars(&self) -> BoxFuture<'_, Result<Vec<Calendar>>> {
        self.backend.list_calendars(&self.account)
    }
    fn list_events(&self, range: TimeRange) -> BoxFuture<'_, Result<Vec<CalendarEvent>>> {
        self.backend.list_events(&self.account, range)
    }
    fn create_event<'a>(
        &'a self,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        self.backend.create_event(&self.account, event)
    }
    fn update_event<'a>(
        &'a self,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        self.backend.update_event(&self.account, event)
    }
    fn delete_event<'a>(
        &'a self,
        calendar: &'a CalendarId,
        event: &'a CalendarEventId,
        etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<()>> {
        self.backend
            .delete_event(&self.account, calendar, event, etag)
    }
}

/// Whether `[start, end)` of an event touches `range` (a zero-length event
/// counts when its start is in the range).
pub fn overlaps(e: &CalendarEvent, range: TimeRange) -> bool {
    if e.end_ms > e.start_ms {
        e.start_ms < range.end_ms && e.end_ms > range.start_ms
    } else {
        e.start_ms >= range.start_ms && e.start_ms < range.end_ms
    }
}
