//! An in-memory calendar account for the tests: etags, the marker rule of
//! `CalDAV` (a second create with the same marker is a conflict), and failures
//! that can be scripted.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use whinchat_protocol::{
    BoxFuture, BusyStatus, Calendar, CalendarEvent, CalendarEventId, CalendarId, Error, ErrorKind,
    Result, TimeRange,
};

use super::access::{CalendarAccess, overlaps};

type Hook = Box<dyn FnMut(&mut BTreeMap<String, CalendarEvent>) + Send>;

#[derive(Default)]
struct State {
    calendars: Vec<Calendar>,
    events: BTreeMap<String, CalendarEvent>,
    next: u64,
    etag: u64,
    /// Failures for the next writes, oldest first: `None` lets one through.
    script: VecDeque<Option<ErrorKind>>,
    /// Failures for the next listings.
    list_script: VecDeque<Option<ErrorKind>>,
    /// Runs before each write, with the event the write is about.
    hook: Option<Hook>,
    drop_markers: bool,
    reads: u32,
    creates: u32,
    updates: u32,
    deletes: u32,
    read_only: bool,
    cannot_read: bool,
}

/// A fake calendar account.
pub struct Fake {
    state: Mutex<State>,
}

impl Fake {
    /// One writable main calendar called `main`.
    pub fn new() -> Self {
        let s = State {
            calendars: vec![Calendar {
                id: CalendarId("main".into()),
                name: "Main".into(),
                writable: true,
                primary: true,
            }],
            ..State::default()
        };
        Self {
            state: Mutex::new(s),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Adds an event as the person would (no marker), `from_h` to `to_h`
    /// hours after the tests' `NOW`.
    pub fn add(&self, title: &str, from_h: i64, to_h: i64) -> CalendarEventId {
        self.add_event(CalendarEvent {
            title: Some(title.into()),
            start_ms: super::tests::at(from_h),
            end_ms: super::tests::at(to_h),
            busy_status: BusyStatus::Busy,
            ..CalendarEvent::default()
        })
    }

    pub fn add_event(&self, mut e: CalendarEvent) -> CalendarEventId {
        let mut s = self.lock();
        s.next += 1;
        s.etag += 1;
        let id = format!("e{}", s.next);
        e.id = CalendarEventId(id.clone());
        if e.calendar_id.0.is_empty() {
            e.calendar_id = CalendarId("main".into());
        }
        e.etag = Some(format!("\"{}\"", s.etag));
        s.events.insert(id.clone(), e);
        CalendarEventId(id)
    }

    /// Changes an event as the person would (new etag).
    pub fn edit(&self, id: &CalendarEventId, f: impl FnOnce(&mut CalendarEvent)) {
        let mut s = self.lock();
        s.etag += 1;
        let etag = format!("\"{}\"", s.etag);
        if let Some(e) = s.events.get_mut(&id.0) {
            f(e);
            e.etag = Some(etag);
        }
    }

    pub fn remove(&self, id: &CalendarEventId) {
        self.lock().events.remove(&id.0);
    }

    pub fn get(&self, id: &CalendarEventId) -> Option<CalendarEvent> {
        self.lock().events.get(&id.0).cloned()
    }

    /// Every event, by id.
    pub fn all(&self) -> Vec<CalendarEvent> {
        self.lock().events.values().cloned().collect()
    }

    /// The events with a marker.
    pub fn blocks(&self) -> Vec<CalendarEvent> {
        self.all()
            .into_iter()
            .filter(|e| e.origin_marker.is_some())
            .collect()
    }

    /// The events without a marker (what the person made).
    pub fn own(&self) -> Vec<CalendarEvent> {
        self.all()
            .into_iter()
            .filter(|e| e.origin_marker.is_none())
            .collect()
    }

    /// The next writes fail as listed (`None` lets one through).
    pub fn script_writes(&self, v: &[Option<ErrorKind>]) {
        self.lock().script = v.iter().copied().collect();
    }

    pub fn script_lists(&self, v: &[Option<ErrorKind>]) {
        self.lock().list_script = v.iter().copied().collect();
    }

    /// Runs `f` before the next write is looked at (a change from outside).
    pub fn before_write(
        &self,
        f: impl FnMut(&mut BTreeMap<String, CalendarEvent>) + Send + 'static,
    ) {
        self.lock().hook = Some(Box::new(f));
    }

    pub fn drop_markers(&self, on: bool) {
        self.lock().drop_markers = on;
    }

    pub fn read_only(&self, on: bool) {
        self.lock().read_only = on;
    }

    pub fn cannot_read(&self, on: bool) {
        self.lock().cannot_read = on;
    }

    pub fn set_calendars(&self, c: Vec<Calendar>) {
        self.lock().calendars = c;
    }

    /// (reads, creates, updates, deletes)
    pub fn counts(&self) -> (u32, u32, u32, u32) {
        let s = self.lock();
        (s.reads, s.creates, s.updates, s.deletes)
    }

    pub fn writes(&self) -> u32 {
        let (_, c, u, d) = self.counts();
        c + u + d
    }

    fn gate(s: &mut State, list: bool) -> Result<()> {
        let next = if list {
            s.list_script.pop_front()
        } else {
            s.script.pop_front()
        };
        match next.flatten() {
            Some(kind) => Err(Error::new(kind, "scripted failure")),
            None => Ok(()),
        }
    }

    fn run_hook(s: &mut State) {
        if let Some(mut h) = s.hook.take() {
            h(&mut s.events);
            s.hook = Some(h);
        }
    }

    fn fresh_etag(s: &mut State) -> String {
        s.etag += 1;
        format!("\"{}\"", s.etag)
    }
}

impl CalendarAccess for Fake {
    fn can_read(&self) -> bool {
        !self.lock().cannot_read
    }

    fn can_write(&self) -> bool {
        !self.lock().read_only
    }

    fn list_calendars(&self) -> BoxFuture<'_, Result<Vec<Calendar>>> {
        Box::pin(async move { Ok(self.lock().calendars.clone()) })
    }

    fn list_events(&self, range: TimeRange) -> BoxFuture<'_, Result<Vec<CalendarEvent>>> {
        Box::pin(async move {
            let mut s = self.lock();
            s.reads += 1;
            Self::gate(&mut s, true)?;
            let mut v: Vec<CalendarEvent> = s
                .events
                .values()
                .filter(|e| overlaps(e, range))
                .cloned()
                .collect();
            v.sort_by(|a, b| (a.start_ms, a.end_ms, &a.id.0).cmp(&(b.start_ms, b.end_ms, &b.id.0)));
            Ok(v)
        })
    }

    fn create_event<'a>(
        &'a self,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        Box::pin(async move {
            let mut s = self.lock();
            Self::run_hook(&mut s);
            Self::gate(&mut s, false)?;
            if let Some(m) = &event.origin_marker
                && s.events
                    .values()
                    .any(|e| e.origin_marker.as_ref() == Some(m))
            {
                return Err(Error::new(ErrorKind::Conflict, "exists"));
            }
            s.creates += 1;
            s.next += 1;
            let mut e = event.clone();
            e.id = CalendarEventId(format!("e{}", s.next));
            e.etag = Some(Self::fresh_etag(&mut s));
            if s.drop_markers {
                e.origin_marker = None;
            }
            s.events.insert(e.id.0.clone(), e.clone());
            Ok(e)
        })
    }

    fn update_event<'a>(
        &'a self,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        Box::pin(async move {
            let mut s = self.lock();
            Self::run_hook(&mut s);
            Self::gate(&mut s, false)?;
            let Some(have) = s.events.get(&event.id.0) else {
                return Err(Error::new(ErrorKind::NotFound, "gone"));
            };
            // Like the backends: a change needs the tag of the version it is based on.
            if event.etag.is_none() {
                return Err(Error::new(ErrorKind::InvalidInput, "no version tag"));
            }
            if event.etag != have.etag {
                return Err(Error::new(ErrorKind::Conflict, "stale"));
            }
            s.updates += 1;
            let mut e = event.clone();
            e.etag = Some(Self::fresh_etag(&mut s));
            if s.drop_markers {
                e.origin_marker = None;
            }
            s.events.insert(e.id.0.clone(), e.clone());
            Ok(e)
        })
    }

    fn delete_event<'a>(
        &'a self,
        _calendar: &'a CalendarId,
        event: &'a CalendarEventId,
        etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mut s = self.lock();
            Self::run_hook(&mut s);
            Self::gate(&mut s, false)?;
            let Some(have) = s.events.get(&event.0) else {
                return Err(Error::new(ErrorKind::NotFound, "gone"));
            };
            if etag.is_none() {
                return Err(Error::new(ErrorKind::InvalidInput, "no version tag"));
            }
            if etag != have.etag.as_deref() {
                return Err(Error::new(ErrorKind::Conflict, "stale"));
            }
            s.deletes += 1;
            s.events.remove(&event.0);
            Ok(())
        })
    }
}
