//! The calendars of the demo accounts: invented appointments around today, a few
//! that overlap between the work and the private account, and room for the busy
//! blocks that the mirroring creates. Nothing is read from or written to disk or
//! the network.

use std::sync::{Mutex, PoisonError};

use whinchat_protocol::{
    BusyStatus, Calendar, CalendarEvent, CalendarEventId, CalendarId, Error, ErrorKind, Result,
    TimeRange,
};

const H: i64 = 3_600_000;
const DAY: i64 = 24 * H;

/// Day offset from today, start hour in quarter hours, length in quarter hours,
/// title (`None` hides it, as a private event of a service would), status, place.
type Seed = (
    i64,
    i64,
    i64,
    Option<&'static str>,
    BusyStatus,
    &'static str,
);

const WORK: [Seed; 8] = [
    (
        0,
        36,
        4,
        Some("Team sync"),
        BusyStatus::Busy,
        "Room Lighthouse",
    ),
    (
        0,
        56,
        6,
        Some("Project review"),
        BusyStatus::Busy,
        "Room Harbour",
    ),
    (1, 40, 4, Some("Planning"), BusyStatus::Tentative, ""),
    (2, 52, 4, Some("Customer call"), BusyStatus::Busy, "Online"),
    (
        3,
        0,
        96,
        Some("Offsite day"),
        BusyStatus::Free,
        "Demo Campus",
    ),
    (4, 38, 4, None, BusyStatus::Busy, ""),
    (6, 40, 8, Some("Workshop"), BusyStatus::Busy, "Room Harbour"),
    (
        9,
        36,
        4,
        Some("Team sync"),
        BusyStatus::Busy,
        "Room Lighthouse",
    ),
];

const PRIVATE: [Seed; 7] = [
    (
        0,
        48,
        4,
        Some("Lunch with Sam"),
        BusyStatus::Busy,
        "Corner Cafe",
    ),
    (0, 58, 6, Some("Dentist"), BusyStatus::Busy, "Demo Street 5"),
    (2, 54, 4, Some("Piano lesson"), BusyStatus::Busy, ""),
    (
        2,
        70,
        6,
        Some("Cinema"),
        BusyStatus::Tentative,
        "Demo Cinema",
    ),
    (5, 0, 96, Some("Family trip"), BusyStatus::OutOfOffice, ""),
    (
        7,
        34,
        8,
        Some("Bicycle service"),
        BusyStatus::Busy,
        "Workshop 12",
    ),
    (8, 44, 4, Some("Call with Alex"), BusyStatus::Busy, ""),
];

/// What one demo account's calendar holds.
pub struct DemoCalendar {
    /// The account: `true` for the work account's appointments.
    work: bool,
    /// Blocks that were created, changed or deleted (the account's own copies).
    made: Mutex<Vec<CalendarEvent>>,
    counter: Mutex<u64>,
}

fn today_ms(now_ms: i64) -> i64 {
    now_ms - now_ms.rem_euclid(DAY)
}

fn main_calendar() -> CalendarId {
    CalendarId("demo-main".into())
}

impl DemoCalendar {
    pub fn new(work: bool) -> Self {
        Self {
            work,
            made: Mutex::new(Vec::new()),
            counter: Mutex::new(0),
        }
    }

    pub fn calendars() -> Vec<Calendar> {
        vec![Calendar {
            id: main_calendar(),
            name: "Calendar".into(),
            writable: true,
            primary: true,
        }]
    }

    fn seeded(&self, now_ms: i64) -> Vec<CalendarEvent> {
        let today = today_ms(now_ms);
        let list: &[Seed] = if self.work { &WORK } else { &PRIVATE };
        list.iter()
            .enumerate()
            .map(|(n, (day, start, len, title, status, place))| {
                let all_day = *start == 0 && *len == 96;
                let from = today + day * DAY + start * H / 4;
                CalendarEvent {
                    id: CalendarEventId(format!("demo-event-{n}-{day}")),
                    calendar_id: main_calendar(),
                    title: title.map(ToString::to_string),
                    start_ms: from,
                    end_ms: from + len * H / 4,
                    all_day,
                    busy_status: *status,
                    organizer: None,
                    location: (!place.is_empty()).then(|| (*place).to_string()),
                    online_meeting_url: None,
                    etag: Some(format!("\"{n}\"")),
                    origin_marker: None,
                }
            })
            .collect()
    }

    pub fn events(&self, range: TimeRange, now_ms: i64) -> Vec<CalendarEvent> {
        let made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        let mut all = self.seeded(now_ms);
        all.extend(made.iter().cloned());
        all.retain(|e| {
            if e.end_ms > e.start_ms {
                e.start_ms < range.end_ms && e.end_ms > range.start_ms
            } else {
                e.start_ms >= range.start_ms && e.start_ms < range.end_ms
            }
        });
        all.sort_by(|a, b| (a.start_ms, a.end_ms, &a.id.0).cmp(&(b.start_ms, b.end_ms, &b.id.0)));
        all
    }

    pub fn create(&self, event: &CalendarEvent) -> Result<CalendarEvent> {
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(m) = &event.origin_marker
            && made.iter().any(|e| e.origin_marker.as_ref() == Some(m))
        {
            return Err(Error::new(ErrorKind::Conflict, "exists"));
        }
        let mut n = self.counter.lock().unwrap_or_else(PoisonError::into_inner);
        *n += 1;
        let mut e = event.clone();
        e.id = CalendarEventId(format!("demo-block-{n}"));
        e.calendar_id = main_calendar();
        e.etag = Some(format!("\"b{n}\""));
        made.push(e.clone());
        Ok(e)
    }

    pub fn update(&self, event: &CalendarEvent) -> Result<CalendarEvent> {
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        let mut n = self.counter.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(have) = made.iter_mut().find(|e| e.id == event.id) else {
            return Err(Error::new(ErrorKind::NotFound, "gone"));
        };
        if event.etag.is_some() && event.etag != have.etag {
            return Err(Error::new(ErrorKind::Conflict, "stale"));
        }
        *n += 1;
        *have = CalendarEvent {
            etag: Some(format!("\"b{n}\"")),
            ..event.clone()
        };
        Ok(have.clone())
    }

    pub fn delete(&self, event: &CalendarEventId, etag: Option<&str>) -> Result<()> {
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(at) = made.iter().position(|e| e.id == *event) else {
            return Err(Error::new(ErrorKind::NotFound, "gone"));
        };
        if etag.is_some() && etag != made[at].etag.as_deref() {
            return Err(Error::new(ErrorKind::Conflict, "stale"));
        }
        made.remove(at);
        Ok(())
    }
}
