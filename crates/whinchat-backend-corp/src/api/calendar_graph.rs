// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The person's own calendars through Microsoft Graph, for the calendar
//! methods of the backend trait.
//!
//! - Calendars: `GET /me/calendars`.
//! - Events: `GET /me/calendars/{id}/calendarView?startDateTime=..&endDateTime=..`
//!   per calendar (the view expands recurring events into their occurrences),
//!   with `Prefer: outlook.timezone="UTC"`, pages of 100 followed up to a bound.
//! - Writing: `POST /me/calendars/{id}/events`, `PATCH /me/events/{id}` and
//!   `DELETE /me/events/{id}` with `If-Match: <etag>`; a stale etag (412) is
//!   `ErrorKind::Conflict`.
//! - The origin marker is a single-value extended property
//!   (`String {GUID} Name WhinchatOrigin`), read with `$expand`. A created
//!   block also gets a `transactionId` made from its marker, so a retried
//!   `POST` does not make a second one, and no reminder.
//!
//! # The permission this needs
//!
//! The Graph token of the app is minted for the scope
//! `https://graph.microsoft.com/.default`: it holds whatever the signed-in
//! app is consented for, and that is not known here. This module reads the
//! `scp` claim of the token (unverified, only to decide what to offer):
//!
//! - `Calendars.Read` or `Calendars.ReadWrite` (also the `.Shared` forms):
//!   reading is offered; `Calendars.ReadWrite` is needed to create, change or
//!   delete events;
//! - an `scp` claim without any of them: calendar access is **unavailable
//!   until the permission is granted**. The methods fail with
//!   `ErrorKind::PermissionDenied` and a message naming the permission; no
//!   consent flow is started and no other token is asked for;
//! - a token that is not a JWT (or has no `scp`): reading is tried, writing is
//!   not offered, and a 403 from Graph is reported the same way.

use crate::net::Capped as _;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use whinchat_protocol::{
    BusyStatus, Calendar, CalendarEvent, CalendarEventId, CalendarId, TimeRange,
};

use super::client::{HttpError, TeamsClient};
use super::tabs::encode_uri_component as enc;
use crate::clock;

/// The extended property that holds the origin marker. The GUID names this
/// program's namespace (made up for it; no other program writes there).
pub const MARKER_PROPERTY: &str =
    "String {5c1c1d0e-7a5b-4f0e-9c41-2d6f8d3b7a19} Name WhinchatOrigin";
/// Pages followed, events per calendar and events in all.
const MAX_PAGES: usize = 20;
const MAX_EVENTS: usize = 20_000;
const MAX_CALENDARS: usize = 64;
const MAX_RANGE_MS: i64 = 10 * 366 * 86_400_000;
const TOP: usize = 100;
const MAX_TITLE: usize = 2_000;
/// The permission to read, and to change.
pub const SCOPE_READ: &str = "Calendars.Read";
pub const SCOPE_WRITE: &str = "Calendars.ReadWrite";

/// What the Graph token allows, as far as it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// The token names its permissions and none is a calendar one.
    None,
    /// The token does not say (not a JWT, or no `scp`).
    Unknown,
    Read,
    ReadWrite,
}

impl Access {
    /// Reading is offered (also when the token does not say).
    pub fn can_read(self) -> bool {
        !matches!(self, Self::None)
    }

    /// Writing is offered: only when the token says so.
    pub fn can_write(self) -> bool {
        self == Self::ReadWrite
    }
}

/// The access an `scp` claim (space separated) gives.
pub fn access_from_scopes(scp: Option<&str>) -> Access {
    let Some(scp) = scp else {
        return Access::Unknown;
    };
    let has = |name: &str| scp.split_whitespace().any(|s| s.eq_ignore_ascii_case(name));
    if has("Calendars.ReadWrite") || has("Calendars.ReadWrite.Shared") {
        Access::ReadWrite
    } else if has("Calendars.Read") || has("Calendars.Read.Shared") {
        Access::Read
    } else {
        Access::None
    }
}

/// The access of a Graph token.
pub fn access_of_token(token: &str) -> Access {
    access_from_scopes(crate::identity::jwt_claim(token, "scp").as_deref())
}

/// The calendar permission is missing: an error the backend maps to
/// `PermissionDenied` with a message that names it.
#[derive(Debug)]
pub struct ScopeMissing {
    pub needed: &'static str,
}

impl std::fmt::Display for ScopeMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Calendar access is not granted to this sign-in. It needs the Microsoft Graph \
             permission {} (delegated); an administrator or the person has to grant it.",
            self.needed
        )
    }
}

impl std::error::Error for ScopeMissing {}

/// Fails with [`ScopeMissing`] when the token says it lacks the permission.
fn require(client: &TeamsClient, write: bool) -> Result<()> {
    let access = client
        .graph_scopes()
        .map_or(Access::Unknown, |s| access_from_scopes(Some(&s)));
    let ok = if write {
        matches!(access, Access::ReadWrite | Access::Unknown)
    } else {
        access.can_read()
    };
    if ok {
        Ok(())
    } else {
        Err(ScopeMissing {
            needed: if write { SCOPE_WRITE } else { SCOPE_READ },
        }
        .into())
    }
}

/// A 403 from Graph on a calendar call is the missing permission.
fn forbidden(e: anyhow::Error, write: bool) -> anyhow::Error {
    if e.downcast_ref::<HttpError>()
        .is_some_and(|h| h.status == 403)
    {
        ScopeMissing {
            needed: if write { SCOPE_WRITE } else { SCOPE_READ },
        }
        .into()
    } else {
        e
    }
}

fn text<'a>(v: &'a Value, p: &str) -> Option<&'a str> {
    v.pointer(p).and_then(Value::as_str)
}

/// Graph's `dateTime` without zone, read as UTC (the request asked for UTC).
fn utc_ms(v: &Value, p: &str) -> Option<i64> {
    let s = text(v, p)?;
    let s = if s.ends_with('Z') || s.rfind(['+', '-']).is_some_and(|i| i > 10) {
        s.to_string()
    } else {
        format!("{s}Z")
    };
    clock::parse_instant(&s).map(clock::millis)
}

fn show_as(s: &str) -> BusyStatus {
    match s {
        "free" => BusyStatus::Free,
        "tentative" => BusyStatus::Tentative,
        "busy" => BusyStatus::Busy,
        "oof" => BusyStatus::OutOfOffice,
        "workingElsewhere" => BusyStatus::WorkingElsewhere,
        _ => BusyStatus::Unknown,
    }
}

fn show_as_name(s: BusyStatus) -> &'static str {
    match s {
        BusyStatus::Free => "free",
        BusyStatus::Tentative => "tentative",
        BusyStatus::OutOfOffice => "oof",
        BusyStatus::WorkingElsewhere => "workingElsewhere",
        _ => "busy",
    }
}

/// The calendars of a `GET /me/calendars` answer.
pub fn calendars_from(v: &Value) -> Vec<Calendar> {
    v.get("value")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let id = text(c, "/id").filter(|i| !i.is_empty() && i.len() <= 512)?;
            Some(Calendar {
                id: CalendarId(id.to_string()),
                name: text(c, "/name")
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect(),
                writable: c.get("canEdit").and_then(Value::as_bool).unwrap_or(false),
                primary: c
                    .get("isDefaultCalendar")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .take(MAX_CALENDARS)
        .collect()
}

/// One event of a view (`None` for a cancelled one or one without a time).
pub fn event_from(v: &Value, calendar: &CalendarId) -> Option<CalendarEvent> {
    if v.get("isCancelled").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let id = text(v, "/id").filter(|i| !i.is_empty() && i.len() <= 1024)?;
    let all_day = v.get("isAllDay").and_then(Value::as_bool).unwrap_or(false);
    let (start_ms, end_ms) = (utc_ms(v, "/start/dateTime")?, utc_ms(v, "/end/dateTime")?);
    let marker = v
        .get("singleValueExtendedProperties")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|p| text(p, "/id").is_some_and(|i| i.eq_ignore_ascii_case(MARKER_PROPERTY)))
        .and_then(|p| text(p, "/value"))
        .filter(|m| !m.is_empty() && m.len() <= 256)
        .map(str::to_string);
    let nonempty = |p: &str| {
        text(v, p)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    };
    Some(CalendarEvent {
        id: CalendarEventId(id.to_string()),
        calendar_id: calendar.clone(),
        title: nonempty("/subject"),
        start_ms,
        end_ms: end_ms.max(start_ms),
        all_day,
        busy_status: show_as(text(v, "/showAs").unwrap_or_default()),
        organizer: nonempty("/organizer/emailAddress/name")
            .or_else(|| nonempty("/organizer/emailAddress/address")),
        location: nonempty("/location/displayName"),
        online_meeting_url: text(v, "/onlineMeeting/joinUrl")
            .filter(|u| u.starts_with("https://") && u.len() <= 2048)
            .map(str::to_string),
        etag: text(v, "/@odata.etag").map(str::to_string),
        origin_marker: marker,
        // `singleInstance` is the only kind that is one event on its own.
        recurring: text(v, "/type").is_some_and(|t| t != "singleInstance"),
    })
}

fn view_path(calendar: &CalendarId, range: TimeRange) -> Option<String> {
    let start = clock::ms_iso(range.start_ms)?;
    let end = clock::ms_iso(range.end_ms)?;
    let select =
        "id,subject,start,end,isAllDay,isCancelled,showAs,organizer,location,onlineMeeting,type";
    Some(format!(
        "/me/calendars/{}/calendarView?startDateTime={}&endDateTime={}&$top={TOP}&$select={}&$expand={}",
        enc(&calendar.0),
        enc(&start),
        enc(&end),
        enc(select),
        enc(&format!(
            "singleValueExtendedProperties($filter=id eq '{MARKER_PROPERTY}')"
        )),
    ))
}

/// The path of a `nextLink`, when it points at Graph v1.0.
fn next_path(v: &Value) -> Option<String> {
    let link = text(v, "/@odata.nextLink")?;
    link.strip_prefix("https://graph.microsoft.com/v1.0")
        .filter(|p| p.starts_with('/'))
        .map(str::to_string)
}

/// The calendars of the account.
pub async fn calendars(client: &TeamsClient) -> Result<Vec<Calendar>> {
    require(client, false)?;
    let resp = client
        .graph_get("/me/calendars?$select=id,name,canEdit,isDefaultCalendar&$top=100")
        .await
        .map_err(|e| forbidden(e, false))?;
    Ok(calendars_from(&resp.json_capped::<Value>().await?))
}

/// The events of all calendars that touch `range`, ordered by start.
pub async fn events(client: &TeamsClient, range: TimeRange) -> Result<Vec<CalendarEvent>> {
    require(client, false)?;
    if range.end_ms <= range.start_ms {
        return Ok(Vec::new());
    }
    if range.end_ms.saturating_sub(range.start_ms) > MAX_RANGE_MS {
        bail!(InvalidRange);
    }
    let mut out: Vec<CalendarEvent> = Vec::new();
    for cal in calendars(client).await? {
        let Some(mut path) = view_path(&cal.id, range) else {
            bail!(InvalidRange);
        };
        for _ in 0..MAX_PAGES {
            let resp = client
                .graph_get_with(&path, &[("Prefer", "outlook.timezone=\"UTC\"")])
                .await
                .map_err(|e| forbidden(e, false))?;
            let page: Value = resp.json_capped().await?;
            for e in page
                .get("value")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| event_from(v, &cal.id))
            {
                out.push(e);
                if out.len() > MAX_EVENTS {
                    bail!(TooManyEvents);
                }
            }
            match next_path(&page) {
                Some(p) => path = p,
                None => break,
            }
        }
    }
    out.sort_by(|a, b| (a.start_ms, a.end_ms, &a.id.0).cmp(&(b.start_ms, b.end_ms, &b.id.0)));
    Ok(out)
}

/// The range is too wide or out of bounds.
#[derive(Debug)]
pub struct InvalidRange;

impl std::fmt::Display for InvalidRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The time range is too wide or out of bounds")
    }
}

impl std::error::Error for InvalidRange {}

/// The range holds too many events.
#[derive(Debug)]
pub struct TooManyEvents;

impl std::fmt::Display for TooManyEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The range holds too many events; ask for a shorter one")
    }
}

impl std::error::Error for TooManyEvents {}

/// The event's content is not acceptable.
#[derive(Debug)]
pub struct BadEvent(pub &'static str);

impl std::fmt::Display for BadEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for BadEvent {}

fn check(e: &CalendarEvent) -> Result<()> {
    if e.end_ms < e.start_ms {
        bail!(BadEvent("The event ends before it starts"));
    }
    if e.title
        .as_deref()
        .is_some_and(|t| t.chars().count() > MAX_TITLE)
        || e.location
            .as_deref()
            .is_some_and(|t| t.chars().count() > MAX_TITLE)
    {
        bail!(BadEvent("The title or the place is too long"));
    }
    if clock::ms_iso(e.start_ms).is_none() || clock::ms_iso(e.end_ms).is_none() {
        bail!(BadEvent("The time is out of range"));
    }
    Ok(())
}

/// Changing or deleting needs the tag of the version the person saw (fail closed:
/// no blind overwrite or delete); it has to fit into a header.
fn require_etag(e: Option<&str>) -> Result<&str> {
    match e {
        Some(e)
            if !e.is_empty()
                && e.len() <= 256
                && e.chars().all(|c| c.is_ascii() && !c.is_control()) =>
        {
            Ok(e)
        }
        _ => bail!(BadEvent(
            "The event has no usable version tag; fetch it again"
        )),
    }
}

fn local_time(ms: i64) -> String {
    // "2026-12-16T09:00:00.0000000" (Graph's own shape), in UTC.
    clock::from_ms(ms).map_or_else(String::new, |t| {
        clock::format(t, "%Y-%m-%dT%H:%M:%S.0000000")
    })
}

/// A `transactionId` for a marker: its hash digits as a GUID.
fn transaction_id(marker: &str) -> Option<String> {
    let digits = marker.split('.').nth(1)?;
    (digits.len() == 32 && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| {
        format!(
            "{}-{}-{}-{}-{}",
            &digits[0..8],
            &digits[8..12],
            &digits[12..16],
            &digits[16..20],
            &digits[20..32]
        )
    })
}

fn body_of(e: &CalendarEvent, create: bool) -> Value {
    let mut b = json!({
        "start": {"dateTime": local_time(e.start_ms), "timeZone": "UTC"},
        "end": {"dateTime": local_time(e.end_ms.max(e.start_ms)), "timeZone": "UTC"},
        "isAllDay": e.all_day,
        "showAs": show_as_name(e.busy_status),
    });
    if let Some(t) = &e.title {
        b["subject"] = json!(t);
    }
    if let Some(l) = &e.location {
        b["location"] = json!({"displayName": l});
    }
    if let Some(m) = &e.origin_marker {
        b["singleValueExtendedProperties"] = json!([{"id": MARKER_PROPERTY, "value": m}]);
        // A mirrored block does not ring.
        b["isReminderOn"] = json!(false);
        if create && let Some(t) = transaction_id(m) {
            b["transactionId"] = json!(t);
        }
    }
    b
}

/// Creates the event in `event.calendar_id`.
pub async fn create(client: &TeamsClient, event: &CalendarEvent) -> Result<CalendarEvent> {
    require(client, true)?;
    check(event)?;
    let path = format!("/me/calendars/{}/events", enc(&event.calendar_id.0));
    let resp = client
        .graph_post(&path, &body_of(event, true))
        .await
        .map_err(|e| forbidden(e, true))?;
    let made: Value = resp.json_capped().await?;
    let mut stored = event.clone();
    match text(&made, "/id") {
        Some(id) if !id.is_empty() => stored.id = CalendarEventId(id.to_string()),
        _ => bail!("Graph returned no event id"),
    }
    stored.etag = text(&made, "/@odata.etag").map(str::to_string);
    Ok(stored)
}

/// Changes the event `event.id` (a stale `event.etag` is a conflict).
pub async fn update(client: &TeamsClient, event: &CalendarEvent) -> Result<CalendarEvent> {
    require(client, true)?;
    check(event)?;
    let path = format!("/me/events/{}", enc(&event.id.0));
    let etag = require_etag(event.etag.as_deref())?;
    let resp = client
        .graph_change_with(&path, Some(&body_of(event, false)), &[("If-Match", etag)])
        .await
        .map_err(|e| forbidden(e, true))?;
    let made: Value = resp.json_capped().await.unwrap_or(Value::Null);
    let mut stored = event.clone();
    stored.etag = text(&made, "/@odata.etag").map(str::to_string);
    Ok(stored)
}

/// Deletes an event.
pub async fn delete(
    client: &TeamsClient,
    event: &CalendarEventId,
    etag: Option<&str>,
) -> Result<()> {
    require(client, true)?;
    let path = format!("/me/events/{}", enc(&event.0));
    let etag = require_etag(etag)?;
    client
        .graph_change_with(&path, None, &[("If-Match", etag)])
        .await
        .map_err(|e| forbidden(e, true))?;
    Ok(())
}

#[cfg(test)]
#[path = "calendar_graph_net_tests.rs"]
mod net_tests;
