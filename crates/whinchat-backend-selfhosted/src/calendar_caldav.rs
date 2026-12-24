// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Calendars of a Nextcloud server through `CalDAV` (RFC 4791), with the same
//! app password as Talk and on the same host.
//!
//! - Discovery: `PROPFIND` of `/remote.php/dav/` for the user's principal,
//!   of the principal for `calendar-home-set`, then of the home (depth 1) for
//!   its calendars. When discovery fails the usual path
//!   `/remote.php/dav/calendars/<user>/` is used.
//! - Events: `REPORT calendar-query` with a `time-range`, per calendar;
//!   recurring events are expanded here for the queried range (see
//!   [`crate::ical`] for what is supported and the bounds).
//! - Writing: `PUT` of one iCalendar object per event. A new event uses
//!   `If-None-Match: *`; a change reads the resource, patches its `VEVENT`
//!   (what the event does not carry stays: attendees, alarms) and writes it
//!   back with `If-Match`; a delete uses `If-Match` when an etag is given.
//!   A stale etag (412) is `ErrorKind::Conflict`.
//! - Ids: the event id is the resource name (`<name>.ics`); an instance of a
//!   series is `<name>#<start in ms>` and cannot be changed or deleted on its
//!   own. The calendar id is the name of the collection.
//! - The origin marker is the property `X-WHINCHAT-ORIGIN`. An event with a
//!   marker gets the resource name `whinchat-<marker>.ics`, so creating the
//!   same mirrored event twice fails with 412 instead of making a duplicate.
//!
//! Everything goes through [`Inner::send`]: the same security policy, the
//! same redirect refusal, bounded bodies. Titles, places and attendees are
//! never logged; errors name the HTTP status only.

use std::time::{SystemTime, UNIX_EPOCH};

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    Calendar, CalendarEvent, CalendarEventId, CalendarId, DataCategory, Error, ErrorKind, Result,
    TimeRange,
};

use crate::client::{Inner, Req, Resp, lock, status_error};
use crate::dav_xml::{self, DavResponse, Node};
use crate::ical;

const DAV_ROOT: &str = "/remote.php/dav/";
/// The most calendars, and the most events one call returns.
pub const MAX_CALENDARS: usize = 64;
pub const MAX_EVENTS: usize = 20_000;
/// The widest range one call reads: ten years.
const MAX_RANGE_MS: i64 = 10 * 366 * 86_400_000;
const MAX_TITLE: usize = ical::MAX_TITLE;
/// The longest calendar id or resource name (what Nextcloud stores).
const MAX_NAME: usize = 255;
const ICS: &str = "text/calendar; charset=utf-8";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

fn unit(feature_key: &'static str) -> impl Fn(&'static str, &str) -> Req {
    move |method, path| Req::dav(method, path, feature_key, DataCategory::Calendar)
}

fn service(msg: &str) -> Error {
    Error::new(ErrorKind::Service, msg)
}

/// A path segment: percent-encoded except unreserved characters.
fn enc(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for b in seg.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn dec(seg: &str) -> Option<String> {
    let mut out = Vec::with_capacity(seg.len());
    let b = seg.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = seg.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A calendar id or resource name that is safe in a path: no separators, no
/// dots-only names, no control characters.
fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_NAME
        && s != "."
        && s != ".."
        && !s.contains(['/', '\\', '#', '?'])
        && !s.chars().any(char::is_control)
}

/// The last non-empty segment of an href, decoded.
fn last_segment(href: &str) -> Option<String> {
    let path = href.split(['?', '#']).next().unwrap_or(href);
    let seg = path.trim_end_matches('/').rsplit('/').next()?;
    let seg = dec(seg)?;
    valid_segment(&seg).then_some(seg)
}

/// The quotes and weak marker of an etag, off.
fn etag_core(e: &str) -> &str {
    e.trim().trim_start_matches("W/").trim_matches('"')
}

fn same_etag(a: &str, b: &str) -> bool {
    etag_core(a) == etag_core(b)
}

/// A version tag that can go into an `If-Match` header: visible characters only,
/// so a tag (it comes from a server's answer) can never carry a line break.
fn check_etag(e: &str) -> Result<()> {
    if e.is_empty() || e.len() > 256 || e.chars().any(|c| c.is_control() || !c.is_ascii()) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "The version tag of the event is not usable",
        ));
    }
    Ok(())
}

/// Changing or deleting an event needs the tag of the version the person saw
/// (fail closed: no blind overwrite or delete).
fn require_etag(e: Option<&str>) -> Result<&str> {
    let e = e.ok_or_else(|| {
        Error::new(
            ErrorKind::InvalidInput,
            "The event has no version tag; fetch it again",
        )
    })?;
    check_etag(e)?;
    Ok(e)
}

/// A resource name for the event: from the marker when it has one.
fn resource_name(event: &CalendarEvent, uid: &str) -> String {
    if let Some(m) = &event.origin_marker
        && !m.is_empty()
        && m.len() <= 120
        && m.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
    {
        return format!("whinchat-{}.ics", m.replace(':', "-"));
    }
    format!("{uid}.ics")
}

fn random_uid() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::from("wc-");
    for round in 0u8..2 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        h.write_u8(round);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// Whether the resource is a calendar of events, writable, from its
/// properties.
fn calendar_from(r: &DavResponse, taken: &mut Vec<String>) -> Option<Calendar> {
    let rt = r.prop("resourcetype")?;
    if !rt.children.iter().any(|c| c.name == "calendar") {
        return None;
    }
    if let Some(set) = r.prop("supported-calendar-component-set") {
        let mut comps = Vec::new();
        set.find_all("comp", &mut comps);
        if !comps.iter().any(|c| {
            c.attr("name")
                .is_some_and(|n| n.eq_ignore_ascii_case("VEVENT"))
        }) {
            return None;
        }
    }
    let id = last_segment(&r.href)?;
    if taken.contains(&id) {
        return None;
    }
    taken.push(id.clone());
    let writable = r.prop("current-user-privilege-set").is_some_and(|p| {
        let mut privs: Vec<&Node> = Vec::new();
        p.find_all("write", &mut privs);
        p.find_all("write-content", &mut privs);
        p.find_all("all", &mut privs);
        !privs.is_empty()
    });
    let name = r
        .text("displayname")
        .filter(|n| !n.is_empty())
        .map_or_else(|| id.clone(), |n| n.chars().take(MAX_NAME).collect());
    Some(Calendar {
        id: CalendarId(id),
        name,
        writable,
        primary: false,
    })
}

impl Inner {
    fn require_calendar(&self, sync: bool) -> Result<()> {
        let privacy = self.privacy();
        if !privacy.feature_enabled(feature::CALENDAR) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "The calendar is switched off for this account",
            ));
        }
        if sync && !privacy.feature_enabled(feature::CALENDAR_SYNC) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "Calendar sync is switched off for this account",
            ));
        }
        Ok(())
    }

    /// The address of an href of the server: only its own origin.
    fn dav_url(&self, href: &str) -> Result<String> {
        let server = self.server()?;
        let base = url::Url::parse(server.as_str())
            .map_err(|_| service("The server address is invalid"))?;
        let joined = base
            .join(href)
            .map_err(|_| service("The server sent an invalid address"))?;
        if !server.same_origin(&joined) || joined.username() != "" || joined.fragment().is_some() {
            return Err(service(
                "The server pointed to another address; not followed",
            ));
        }
        Ok(joined.to_string())
    }

    /// The path from the server root of one of the client's own paths
    /// (`/remote.php/dav/...`): under the sub path of the server
    /// (`/nextcloud`), which joining an absolute path would drop.
    fn own_path(&self, path: &str) -> Result<String> {
        let url = url::Url::parse(&self.server()?.endpoint(path))
            .map_err(|_| service("The server address is invalid"))?;
        Ok(url.path().to_string())
    }

    async fn propfind(&self, url: &str, depth: &str, body: String) -> Result<Vec<DavResponse>> {
        let resp = self
            .send(
                unit(feature::CALENDAR)("PROPFIND", "")
                    .at_url(url)
                    .header("Depth", depth)
                    .accept("application/xml")
                    .raw_body(body.into_bytes(), "application/xml; charset=utf-8"),
            )
            .await?;
        if resp.status != 207 {
            return Err(status_error(resp.status));
        }
        dav_xml::multistatus(&resp.body).map_err(|e| service(&e.to_string()))
    }

    /// The path of the calendar home: found once, then kept.
    async fn calendar_home(&self) -> Result<String> {
        if let Some(h) = lock(&self.calendar_home).clone() {
            return Ok(h);
        }
        let user = self.session().await?.user;
        let fallback = self.own_path(&format!("{DAV_ROOT}calendars/{}/", enc(&user)))?;
        let found = self.discover_home().await;
        let home = match found {
            Ok(h) => h,
            // Sign-in problems and a refusing policy are not for a fallback.
            Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::Service) => {
                return Err(e);
            }
            Err(_) => fallback,
        };
        *lock(&self.calendar_home) = Some(home.clone());
        Ok(home)
    }

    async fn discover_home(&self) -> Result<String> {
        let root = self.dav_url(&self.own_path(DAV_ROOT)?)?;
        let principals = self
            .propfind(&root, "0", dav_xml::propfind_principal())
            .await?;
        let principal = principals
            .iter()
            .find_map(|r| r.prop("current-user-principal")?.find_text("href"))
            .filter(|h| !h.is_empty())
            .ok_or_else(|| service("The server names no principal"))?
            .to_string();
        let url = self.dav_url(&principal)?;
        let homes = self.propfind(&url, "0", dav_xml::propfind_home()).await?;
        let home = homes
            .iter()
            .find_map(|r| r.prop("calendar-home-set")?.find_text("href"))
            .filter(|h| !h.is_empty())
            .ok_or_else(|| service("The server names no calendar home"))?
            .to_string();
        // Only a path of this server is kept.
        let checked = self.dav_url(&home)?;
        let path = url::Url::parse(&checked)
            .map_err(|_| service("The server sent an invalid address"))?
            .path()
            .to_string();
        Ok(if path.ends_with('/') {
            path
        } else {
            format!("{path}/")
        })
    }

    pub async fn calendars(&self) -> Result<Vec<Calendar>> {
        self.require_calendar(false)?;
        let home = self.calendar_home().await?;
        let url = self.dav_url(&home)?;
        let responses = self
            .propfind(&url, "1", dav_xml::propfind_calendars())
            .await?;
        let mut taken = Vec::new();
        let mut out: Vec<Calendar> = responses
            .iter()
            .filter_map(|r| calendar_from(r, &mut taken))
            .take(MAX_CALENDARS)
            .collect();
        // Nextcloud's own default calendar is `personal`; else the first one
        // that can be written.
        let main = out
            .iter()
            .position(|c| c.id.0 == "personal")
            .or_else(|| out.iter().position(|c| c.writable));
        if let Some(i) = main {
            out[i].primary = true;
        }
        Ok(out)
    }

    fn calendar_url(&self, home: &str, id: &CalendarId) -> Result<String> {
        if !valid_segment(&id.0) {
            return Err(Error::new(ErrorKind::NotFound, "No such calendar"));
        }
        self.dav_url(&format!("{home}{}/", enc(&id.0)))
    }

    pub async fn events(&self, range: TimeRange) -> Result<Vec<CalendarEvent>> {
        self.require_calendar(false)?;
        if range.end_ms <= range.start_ms {
            return Ok(Vec::new());
        }
        if range.end_ms.saturating_sub(range.start_ms) > MAX_RANGE_MS {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "The time range is too wide",
            ));
        }
        let calendars = self.calendars().await?;
        let home = self.calendar_home().await?;
        let (from, to) = (
            ical::utc_stamp(range.start_ms),
            ical::utc_stamp(range.end_ms),
        );
        let mut out: Vec<CalendarEvent> = Vec::new();
        for cal in &calendars {
            let url = self.calendar_url(&home, &cal.id)?;
            let resp = self
                .send(
                    unit(feature::CALENDAR)("REPORT", "")
                        .at_url(&url)
                        .header("Depth", "1")
                        .accept("application/xml")
                        .raw_body(
                            dav_xml::calendar_query(&from, &to).into_bytes(),
                            "application/xml; charset=utf-8",
                        ),
                )
                .await?;
            if resp.status != 207 {
                return Err(status_error(resp.status));
            }
            let responses =
                dav_xml::multistatus(&resp.body).map_err(|e| service(&e.to_string()))?;
            for r in &responses {
                let (Some(data), Some(name)) = (r.text_raw("calendar-data"), last_segment(&r.href))
                else {
                    continue;
                };
                // A resource that does not parse is skipped, not fatal.
                let Ok(root) = ical::parse(data) else {
                    continue;
                };
                // Copied into every instance: only one a change could use.
                let etag = r
                    .text("getetag")
                    .filter(|e| check_etag(e).is_ok())
                    .map(str::to_string);
                for inst in ical::events_in_range(&root, range) {
                    let mut e = inst.event;
                    e.id = CalendarEventId(match inst.recurrence_ms {
                        Some(ms) => format!("{name}#{ms}"),
                        None => name.clone(),
                    });
                    e.calendar_id = cal.id.clone();
                    e.etag = etag.clone();
                    out.push(e);
                    if out.len() > MAX_EVENTS {
                        return Err(Error::new(
                            ErrorKind::InvalidInput,
                            "The range holds too many events; ask for a shorter one",
                        ));
                    }
                }
            }
        }
        out.sort_by(|a, b| (a.start_ms, a.end_ms, &a.id.0).cmp(&(b.start_ms, b.end_ms, &b.id.0)));
        Ok(out)
    }

    fn check_event(event: &CalendarEvent) -> Result<()> {
        let bad = |m: &str| Err(Error::new(ErrorKind::InvalidInput, m.to_string()));
        if event.end_ms < event.start_ms {
            return bad("The event ends before it starts");
        }
        if event
            .title
            .as_deref()
            .is_some_and(|t| t.chars().count() > MAX_TITLE)
            || event
                .location
                .as_deref()
                .is_some_and(|t| t.chars().count() > MAX_TITLE)
        {
            return bad("The title or the place is too long");
        }
        if !(0..253_402_300_800_000).contains(&event.start_ms)
            || !(0..253_402_300_800_000).contains(&event.end_ms)
        {
            return bad("The time is out of range");
        }
        Ok(())
    }

    fn resource_url(&self, home: &str, cal: &CalendarId, name: &str) -> Result<String> {
        if !valid_segment(&cal.0) || !valid_segment(name) {
            return Err(Error::new(ErrorKind::NotFound, "No such event"));
        }
        self.dav_url(&format!("{home}{}/{}", enc(&cal.0), enc(name)))
    }

    pub async fn create(&self, event: &CalendarEvent) -> Result<CalendarEvent> {
        self.require_calendar(event.origin_marker.is_some())?;
        Self::check_event(event)?;
        let home = self.calendar_home().await?;
        let uid = random_uid();
        let name = resource_name(event, &uid);
        let url = self.resource_url(&home, &event.calendar_id, &name)?;
        let body = ical::new_object(event, &uid_for(&name, &uid), now_ms());
        let resp = self
            .send(
                unit(feature::CALENDAR)("PUT", "")
                    .at_url(&url)
                    .header("If-None-Match", "*")
                    .accept("application/xml")
                    .raw_body(body.into_bytes(), ICS),
            )
            .await?;
        let resp = write_ok(resp)?;
        let etag = match resp.etag {
            Some(e) => Some(e),
            None => self.fetch(&url).await.ok().and_then(|(_, e)| e),
        };
        let mut stored = event.clone();
        stored.id = CalendarEventId(name);
        stored.etag = etag;
        Ok(stored)
    }

    /// The text and etag of a resource.
    async fn fetch(&self, url: &str) -> Result<(String, Option<String>)> {
        let resp = self
            .send(
                unit(feature::CALENDAR)("GET", "")
                    .at_url(url)
                    .accept("text/calendar"),
            )
            .await?
            .ok()?;
        let text =
            String::from_utf8(resp.body).map_err(|_| service("The server's answer is not text"))?;
        Ok((text, resp.etag))
    }

    pub async fn update(&self, event: &CalendarEvent) -> Result<CalendarEvent> {
        self.require_calendar(event.origin_marker.is_some())?;
        Self::check_event(event)?;
        if event.id.0.contains('#') {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "One event of a series cannot be changed on its own",
            ));
        }
        let have = require_etag(event.etag.as_deref())?;
        let home = self.calendar_home().await?;
        let url = self.resource_url(&home, &event.calendar_id, &event.id.0)?;
        let (text, current) = self.fetch(&url).await?;
        // The tag the person saw must still be the server's; the write then carries
        // the server's own tag, so it fails (412) if the event changes in between.
        if current.as_deref().is_none_or(|now| !same_etag(have, now)) {
            return Err(conflict());
        }
        let patched = ical::patch_object(&text, event, now_ms()).map_err(|e| match e {
            ical::PatchError::Recurring => Error::new(
                ErrorKind::InvalidInput,
                "A repeating event cannot be changed here",
            ),
            ical::PatchError::NotOneEvent => Error::new(
                ErrorKind::InvalidInput,
                "This resource cannot be changed here",
            ),
        })?;
        let mut req = unit(feature::CALENDAR)("PUT", "")
            .at_url(&url)
            .accept("application/xml")
            .raw_body(patched.into_bytes(), ICS);
        if let Some(c) = &current {
            req = req.header("If-Match", c);
        }
        let resp = write_ok(self.send(req).await?)?;
        let etag = match resp.etag {
            Some(e) => Some(e),
            None => self.fetch(&url).await.ok().and_then(|(_, e)| e),
        };
        let mut stored = event.clone();
        stored.etag = etag;
        Ok(stored)
    }

    pub async fn delete_event(
        &self,
        calendar: &CalendarId,
        event: &CalendarEventId,
        etag: Option<&str>,
    ) -> Result<()> {
        self.require_calendar(false)?;
        if event.0.contains('#') {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "One event of a series cannot be deleted on its own",
            ));
        }
        let etag = require_etag(etag)?;
        let home = self.calendar_home().await?;
        let url = self.resource_url(&home, calendar, &event.0)?;
        let req = unit(feature::CALENDAR)("DELETE", "")
            .at_url(&url)
            .accept("application/xml")
            .header("If-Match", etag);
        let resp = self.send(req).await?;
        if resp.status == 412 {
            return Err(conflict());
        }
        resp.ok().map(|_| ())
    }
}

/// The UID of a new object: the resource name without its extension for a
/// marked event (so the same mirrored event has one identity), else the random one.
fn uid_for(name: &str, random: &str) -> String {
    name.strip_prefix("whinchat-")
        .and_then(|n| n.strip_suffix(".ics"))
        .map_or_else(|| random.to_string(), |n| format!("whinchat-{n}"))
}

fn conflict() -> Error {
    Error::new(
        ErrorKind::Conflict,
        "The event was changed meanwhile; fetch it again",
    )
}

fn write_ok(resp: Resp) -> Result<Resp> {
    if resp.status == 412 {
        return Err(conflict());
    }
    resp.ok()
}
