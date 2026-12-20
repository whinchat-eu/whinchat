//! Tests of the calendar logic, against the in-memory calendar of `fake`.

use whinchat_protocol::{BusyStatus, CalendarEvent, TimeRange};

mod agenda;
mod conflicts;
mod edit;
mod marker;
mod nextcloud;
mod settings;
mod sync;
mod view;

pub const H: i64 = 3_600_000;
pub const DAY: i64 = 24 * H;
/// 2027-01-15 12:00 UTC.
pub const NOW: i64 = 1_800_014_400_000;

/// `h` hours after NOW.
pub fn at(h: i64) -> i64 {
    NOW + h * H
}

pub fn window() -> TimeRange {
    TimeRange {
        start_ms: NOW - DAY,
        end_ms: NOW + 30 * DAY,
    }
}

pub fn busy(title: &str, from_h: i64, to_h: i64) -> CalendarEvent {
    CalendarEvent {
        title: Some(title.into()),
        start_ms: at(from_h),
        end_ms: at(to_h),
        busy_status: BusyStatus::Busy,
        ..CalendarEvent::default()
    }
}
