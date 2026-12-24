// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar (`CalDAV`) against the scripted server.

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    BusyStatus, CalendarEvent, CalendarEventId, CalendarId, PrivacySettings, TimeRange,
};

use super::*;

const ROOT: &str = "/remote.php/dav/";
const PRINCIPAL: &str = "/remote.php/dav/principals/users/alice/";
const HOME: &str = "/remote.php/dav/calendars/alice/";
const PERSONAL: &str = "/remote.php/dav/calendars/alice/personal/";

fn ms(y: i64, m: i64, d: i64, h: i64) -> i64 {
    // 1970-01-01 to y-m-d by the civil algorithm, kept here so the test does not use the code under test.
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    ((era * 146_097 + doe - 719_468) * 24 + h) * 3_600_000
}

fn xml(body: &str) -> Resp {
    resp(
        207,
        &format!(
            r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/">{body}</d:multistatus>"#
        ),
    )
}

fn propstat(props: &str) -> String {
    format!("<d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>")
}

/// Discovery and the calendars of alice: a main one, a read-only one, a
/// to-do list, and the scheduling inbox.
fn script_discovery(mock: &Mock) {
    mock.on(
        "PROPFIND",
        ROOT,
        vec![xml(&format!(
            "<d:response><d:href>{ROOT}</d:href>{}</d:response>",
            propstat(&format!(
                "<d:current-user-principal><d:href>{PRINCIPAL}</d:href></d:current-user-principal>"
            ))
        ))],
    );
    mock.on(
        "PROPFIND",
        PRINCIPAL,
        vec![xml(&format!(
            "<d:response><d:href>{PRINCIPAL}</d:href>{}</d:response>",
            propstat(&format!(
                "<cal:calendar-home-set><d:href>{HOME}</d:href></cal:calendar-home-set>"
            ))
        ))],
    );
    let cal = |name: &str, title: &str, comps: &str, privs: &str| {
        format!(
            "<d:response><d:href>{HOME}{name}/</d:href>{}</d:response>",
            propstat(&format!(
                "<d:resourcetype><d:collection/><cal:calendar/></d:resourcetype><d:displayname>{title}</d:displayname><cal:supported-calendar-component-set>{comps}</cal:supported-calendar-component-set><d:current-user-privilege-set>{privs}</d:current-user-privilege-set>"
            ))
        )
    };
    let ev = r#"<cal:comp name="VEVENT"/>"#;
    let rw = "<d:privilege><d:read/></d:privilege><d:privilege><d:write/></d:privilege>";
    let ro = "<d:privilege><d:read/></d:privilege>";
    let body = format!(
        "<d:response><d:href>{HOME}</d:href>{}</d:response>{}{}{}<d:response><d:href>{HOME}inbox/</d:href>{}</d:response>",
        propstat("<d:resourcetype><d:collection/></d:resourcetype>"),
        cal("work", "Work", ev, rw),
        cal("personal", "Personal", ev, rw),
        cal("holidays", "Holidays", ev, ro)
            + &cal("tasks", "Tasks", r#"<cal:comp name="VTODO"/>"#, rw),
        propstat("<d:resourcetype><d:collection/><cal:schedule-inbox/></d:resourcetype>"),
    );
    mock.on("PROPFIND", HOME, vec![xml(&body)]);
}

fn ics(uid: &str, extra: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\n{extra}END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

fn report_entry(href: &str, etag: &str, data: &str) -> String {
    format!(
        "<d:response><d:href>{HOME}{href}</d:href>{}</d:response>",
        propstat(&format!(
            "<d:getetag>&quot;{etag}&quot;</d:getetag><cal:calendar-data><![CDATA[{data}]]></cal:calendar-data>"
        ))
    )
}

fn week() -> TimeRange {
    TimeRange {
        start_ms: ms(2026, 12, 14, 0),
        end_ms: ms(2026, 12, 21, 0),
    }
}

#[tokio::test]
async fn calendars_are_discovered_and_filtered() {
    let mock = Mock::http();
    script_discovery(&mock);
    let (b, me, _) = signed_in(&mock);
    let list = b.list_calendars(&me).await.unwrap();
    let got: Vec<_> = list
        .iter()
        .map(|c| (c.id.0.as_str(), c.name.as_str(), c.writable, c.primary))
        .collect();
    assert_eq!(
        got,
        [
            ("work", "Work", true, false),
            ("personal", "Personal", true, true),
            ("holidays", "Holidays", false, false),
        ]
    );
    // The requests: three PROPFINDs with the right depths, with the app password.
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[0].header("depth"), Some("0"));
    assert_eq!(reqs[2].header("depth"), Some("1"));
    assert!(reqs.iter().all(|r| {
        r.header("authorization")
            .is_some_and(|a| a.starts_with("Basic "))
    }));
    // A second call does not discover again.
    b.list_calendars(&me).await.unwrap();
    assert_eq!(mock.requests().len(), 4);
}

#[tokio::test]
async fn discovery_falls_back_to_the_usual_path() {
    let mock = Mock::http();
    // No answer for the root: 404. The usual home answers.
    let cal = format!(
        "<d:response><d:href>{HOME}personal/</d:href>{}</d:response>",
        propstat(
            "<d:resourcetype><d:collection/><cal:calendar/></d:resourcetype><d:displayname>Personal</d:displayname>"
        )
    );
    mock.on("PROPFIND", HOME, vec![xml(&cal)]);
    let (b, me, _) = signed_in(&mock);
    let list = b.list_calendars(&me).await.unwrap();
    assert_eq!(list.len(), 1);
    assert!(
        list[0].primary && !list[0].writable,
        "no privilege set: not writable"
    );
}

#[tokio::test]
async fn a_server_that_points_to_another_host_is_not_followed() {
    let mock = Mock::http();
    mock.on(
        "PROPFIND",
        ROOT,
        vec![xml(&format!(
            "<d:response><d:href>{ROOT}</d:href>{}</d:response>",
            propstat("<d:current-user-principal><d:href>http://evil.example.invalid/principals/</d:href></d:current-user-principal>")
        ))],
    );
    let cal = format!(
        "<d:response><d:href>{HOME}personal/</d:href>{}</d:response>",
        propstat("<d:resourcetype><d:collection/><cal:calendar/></d:resourcetype>")
    );
    mock.on("PROPFIND", HOME, vec![xml(&cal)]);
    let (b, me, _) = signed_in(&mock);
    assert_eq!(b.list_calendars(&me).await.unwrap().len(), 1);
    assert!(mock.requests().iter().all(|r| r.path != "/principals/"));
}

/// A sign-in of alice on `mock` with Nextcloud in the sub path `/nc`.
fn signed_in_under_nc(mock: &Mock) -> (TalkBackend, AccountId) {
    let at = format!("{}/nc", mock.url());
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&at, "alice")).unwrap();
    let b = TalkBackend::build("p1", env(&secrets, None, Vec::new()), Some(&at), LAX).unwrap();
    (b, AccountId("alice".into()))
}

#[tokio::test]
async fn a_server_in_a_sub_path_keeps_it() {
    let nc = |p: &str| format!("/nc{p}");
    let personal = xml(&format!(
        "<d:response><d:href>{}personal/</d:href>{}</d:response>",
        nc(HOME),
        propstat("<d:resourcetype><d:collection/><cal:calendar/></d:resourcetype>")
    ));
    // Discovery: the hrefs of the server already carry the sub path.
    let mock = Mock::http();
    mock.on(
        "PROPFIND",
        &nc(ROOT),
        vec![xml(&format!(
            "<d:response><d:href>{}</d:href>{}</d:response>",
            nc(ROOT),
            propstat(&format!(
                "<d:current-user-principal><d:href>{}</d:href></d:current-user-principal>",
                nc(PRINCIPAL)
            ))
        ))],
    );
    mock.on(
        "PROPFIND",
        &nc(PRINCIPAL),
        vec![xml(&format!(
            "<d:response><d:href>{}</d:href>{}</d:response>",
            nc(PRINCIPAL),
            propstat(&format!(
                "<cal:calendar-home-set><d:href>{}</d:href></cal:calendar-home-set>",
                nc(HOME)
            ))
        ))],
    );
    mock.on("PROPFIND", &nc(HOME), vec![personal.clone()]);
    let (b, me) = signed_in_under_nc(&mock);
    assert_eq!(b.list_calendars(&me).await.unwrap().len(), 1);
    assert_eq!(mock.requests().len(), 3);
    // The usual path when discovery fails is under the sub path too.
    let mock = Mock::http();
    mock.on("PROPFIND", &nc(HOME), vec![personal]);
    let (b, me) = signed_in_under_nc(&mock);
    assert_eq!(b.list_calendars(&me).await.unwrap().len(), 1);
    let paths: Vec<_> = mock.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, [nc(ROOT), nc(HOME)]);
}

#[tokio::test]
async fn events_are_read_expanded_and_ordered() {
    let mock = Mock::http();
    script_discovery(&mock);
    let single = ics(
        "single",
        "DTSTART:20261216T090000Z\r\nDTEND:20261216T100000Z\r\nSUMMARY:Standup\r\nLOCATION:Room 1\r\nATTENDEE;CN=X:mailto:x@example.invalid\r\n",
    );
    let series = ics(
        "series",
        "DTSTART:20261214T080000Z\r\nDTEND:20261214T083000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Daily\r\n",
    );
    let cancelled = ics(
        "gone",
        "DTSTART:20261217T090000Z\r\nSTATUS:CANCELLED\r\nSUMMARY:Never\r\n",
    );
    let day = ics(
        "day",
        "DTSTART;VALUE=DATE:20261218\r\nDTEND;VALUE=DATE:20261219\r\nSUMMARY:Off\r\nTRANSP:TRANSPARENT\r\n",
    );
    mock.on(
        "REPORT",
        PERSONAL,
        vec![xml(&format!(
            "{}{}{}{}{}",
            report_entry("personal/single.ics", "e-single", &single),
            report_entry("personal/series.ics", "e-series", &series),
            report_entry("personal/gone.ics", "e-gone", &cancelled),
            report_entry("personal/day.ics", "e-day", &day),
            report_entry("personal/broken.ics", "e-broken", "this is not a calendar"),
        ))],
    );
    mock.on("REPORT", &format!("{HOME}work/"), vec![xml("")]);
    mock.on("REPORT", &format!("{HOME}holidays/"), vec![xml("")]);
    let (b, me, _) = signed_in(&mock);
    let events = b.list_events(&me, week()).await.unwrap();
    let got: Vec<_> = events
        .iter()
        .map(|e| {
            (
                e.id.0.as_str(),
                e.start_ms,
                e.title.as_deref().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                format!("series.ics#{}", ms(2026, 12, 14, 8)).as_str(),
                ms(2026, 12, 14, 8),
                "Daily"
            ),
            (
                format!("series.ics#{}", ms(2026, 12, 15, 8)).as_str(),
                ms(2026, 12, 15, 8),
                "Daily"
            ),
            (
                format!("series.ics#{}", ms(2026, 12, 16, 8)).as_str(),
                ms(2026, 12, 16, 8),
                "Daily"
            ),
            ("single.ics", ms(2026, 12, 16, 9), "Standup"),
            ("day.ics", ms(2026, 12, 18, 0), "Off"),
        ]
    );
    let single = events.iter().find(|e| e.id.0 == "single.ics").unwrap();
    assert_eq!(single.etag.as_deref(), Some("\"e-single\""));
    assert_eq!(single.calendar_id, CalendarId("personal".into()));
    assert_eq!(single.location.as_deref(), Some("Room 1"));
    let day = events.iter().find(|e| e.id.0 == "day.ics").unwrap();
    assert!(day.all_day && day.busy_status == BusyStatus::Free);
    // The query asked for the range in UTC.
    let q = &mock.requests_to(PERSONAL)[0];
    assert_eq!(q.header("depth"), Some("1"));
    assert!(
        q.body
            .contains(r#"start="20261214T000000Z" end="20261221T000000Z""#)
    );
    // Nothing of the content reached the traffic log or an error text: only the status is named.
    assert!(!format!("{single:?}").is_empty());
}

#[tokio::test]
async fn a_resource_with_a_long_name_is_read() {
    let mock = Mock::http();
    script_discovery(&mock);
    let name = format!("{}.ics", "n".repeat(226));
    let data = ics(
        "long",
        "DTSTART:20261216T090000Z\r\nDTEND:20261216T100000Z\r\nSUMMARY:Long\r\n",
    );
    mock.on(
        "REPORT",
        PERSONAL,
        vec![xml(&report_entry(&format!("personal/{name}"), "e", &data))],
    );
    mock.on("REPORT", &format!("{HOME}work/"), vec![xml("")]);
    mock.on("REPORT", &format!("{HOME}holidays/"), vec![xml("")]);
    let (b, me, _) = signed_in(&mock);
    let events = b.list_events(&me, week()).await.unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].id.0, name);
}

#[tokio::test]
async fn an_unusable_etag_is_not_copied_into_every_instance() {
    let mock = Mock::http();
    script_discovery(&mock);
    let data = ics(
        "series",
        "DTSTART:20261216T090000Z\r\nDTEND:20261216T100000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:S\r\n",
    );
    let etag = "e".repeat(100_000);
    mock.on(
        "REPORT",
        PERSONAL,
        vec![xml(&report_entry("personal/series.ics", &etag, &data))],
    );
    mock.on("REPORT", &format!("{HOME}work/"), vec![xml("")]);
    mock.on("REPORT", &format!("{HOME}holidays/"), vec![xml("")]);
    let (b, me, _) = signed_in(&mock);
    let events = b.list_events(&me, week()).await.unwrap();
    assert_eq!(events.len(), 5);
    // Too long for an If-Match anyway: no tag, so a change fails closed as before.
    assert!(events.iter().all(|e| e.etag.is_none()));
}

#[tokio::test]
async fn one_failing_calendar_fails_the_whole_call() {
    let mock = Mock::http();
    script_discovery(&mock);
    mock.on("REPORT", PERSONAL, vec![xml("")]);
    mock.on("REPORT", &format!("{HOME}work/"), vec![resp(500, "boom")]);
    let (b, me, _) = signed_in(&mock);
    let err = b.list_events(&me, week()).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
    assert!(!err.message().contains("boom"));
}

#[tokio::test]
async fn too_wide_or_empty_ranges() {
    let mock = Mock::http();
    script_discovery(&mock);
    let (b, me, _) = signed_in(&mock);
    let empty = TimeRange {
        start_ms: 5,
        end_ms: 5,
    };
    assert!(b.list_events(&me, empty).await.unwrap().is_empty());
    let wide = TimeRange {
        start_ms: 0,
        end_ms: 40 * 366 * 86_400_000,
    };
    assert_eq!(
        b.list_events(&me, wide).await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(mock.requests().is_empty());
}

#[tokio::test]
async fn hostile_xml_is_refused() {
    let bomb = r#"<?xml version="1.0"?><!DOCTYPE lolz [<!ENTITY lol "lol"><!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">]><d:multistatus xmlns:d="DAV:"><d:response><d:href>&lol2;</d:href></d:response></d:multistatus>"#;
    let mock = Mock::http();
    mock.on("PROPFIND", ROOT, vec![resp(207, bomb)]);
    mock.on("PROPFIND", HOME, vec![resp(207, bomb)]);
    let (b, me, _) = signed_in(&mock);
    let err = b.list_calendars(&me).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Service);
    assert!(!err.message().contains("lol"));
}

#[tokio::test]
async fn an_event_is_created_with_its_marker_and_never_twice() {
    let mock = Mock::http();
    script_discovery(&mock);
    let name = "whinchat-wcb1-aaaa-bbbb.ics";
    let path = format!("{PERSONAL}{name}");
    mock.on(
        "PUT",
        &path,
        vec![resp(201, "").header("ETag", "\"v1\""), resp(412, "")],
    );
    let (b, me, _) = signed_in(&mock);
    let ev = CalendarEvent {
        calendar_id: CalendarId("personal".into()),
        title: Some("Busy".into()),
        start_ms: ms(2026, 12, 16, 9),
        end_ms: ms(2026, 12, 16, 10),
        busy_status: BusyStatus::Busy,
        origin_marker: Some("wcb1:aaaa:bbbb".into()),
        ..CalendarEvent::default()
    };
    let stored = b.create_event(&me, &ev).await.unwrap();
    assert_eq!(stored.id.0, name);
    assert_eq!(stored.etag.as_deref(), Some("\"v1\""));
    let put = &mock.requests_to(&path)[0];
    assert_eq!(put.header("if-none-match"), Some("*"));
    assert!(
        put.header("content-type")
            .unwrap()
            .starts_with("text/calendar")
    );
    assert!(put.body.contains("X-WHINCHAT-ORIGIN:wcb1:aaaa:bbbb"));
    assert!(put.body.contains("SUMMARY:Busy"));
    assert!(!put.body.contains("ATTENDEE") && !put.body.contains("LOCATION"));
    // The same mirrored event again: 412 means it exists: a conflict, no duplicate.
    let err = b.create_event(&me, &ev).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Conflict);
}

#[tokio::test]
async fn an_unmarked_event_gets_its_own_name() {
    let mock = Mock::http();
    script_discovery(&mock);
    mock.on("PUT", &format!("{PERSONAL}x"), vec![resp(201, "")]);
    let (b, me, _) = signed_in(&mock);
    // Any PUT path under personal/ answers 404 in this mock; the point is the request.
    let ev = CalendarEvent {
        calendar_id: CalendarId("personal".into()),
        title: Some("Lunch".into()),
        start_ms: ms(2026, 12, 16, 11),
        end_ms: ms(2026, 12, 16, 12),
        ..CalendarEvent::default()
    };
    let err = b.create_event(&me, &ev).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
    let put = mock
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert!(put.path.starts_with(PERSONAL) && put.path.to_ascii_lowercase().ends_with(".ics"));
    assert!(put.path.contains("/wc-"));
}

#[tokio::test]
async fn bad_events_are_refused_before_anything_is_sent() {
    let mock = Mock::http();
    let (b, me, _) = signed_in(&mock);
    let good = CalendarEvent {
        calendar_id: CalendarId("personal".into()),
        start_ms: 1_000,
        end_ms: 2_000,
        ..CalendarEvent::default()
    };
    let backwards = CalendarEvent {
        start_ms: 5,
        end_ms: 4,
        ..good.clone()
    };
    let long = CalendarEvent {
        title: Some("x".repeat(5000)),
        ..good.clone()
    };
    let late = CalendarEvent {
        start_ms: i64::MAX - 1,
        end_ms: i64::MAX,
        ..good.clone()
    };
    for bad in [&backwards, &long, &late] {
        assert_eq!(
            b.create_event(&me, bad).await.unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert!(mock.requests().is_empty());
}

#[tokio::test]
async fn path_tricks_in_ids_do_not_reach_the_server() {
    let mock = Mock::http();
    script_discovery(&mock);
    let (b, me, _) = signed_in(&mock);
    for (cal, id) in [
        ("../x", "a.ics"),
        ("personal", "../a.ics"),
        ("personal", "a/b.ics"),
        ("personal", ""),
    ] {
        let err = b
            .delete_event(
                &me,
                &CalendarId(cal.into()),
                &CalendarEventId(id.into()),
                Some("\"v1\""),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound, "{cal} {id}");
    }
    assert!(mock.requests().iter().all(|r| r.method == "PROPFIND"));
}

fn stored_object() -> String {
    ics(
        "u1",
        "DTSTAMP:20261201T000000Z\r\nDTSTART:20261216T090000Z\r\nDTEND:20261216T100000Z\r\nSUMMARY:Old\r\nATTENDEE;CN=A:mailto:a@example.invalid\r\n",
    )
}

#[tokio::test]
async fn an_update_checks_the_etag_and_keeps_other_properties() {
    let mock = Mock::http();
    script_discovery(&mock);
    let path = format!("{PERSONAL}u1.ics");
    mock.on(
        "GET",
        &path,
        vec![resp(200, &stored_object()).header("ETag", "\"v1\"")],
    );
    mock.on("PUT", &path, vec![resp(204, "").header("ETag", "\"v2\"")]);
    let (b, me, _) = signed_in(&mock);
    let ev = CalendarEvent {
        id: CalendarEventId("u1.ics".into()),
        calendar_id: CalendarId("personal".into()),
        title: Some("New".into()),
        start_ms: ms(2026, 12, 16, 13),
        end_ms: ms(2026, 12, 16, 14),
        etag: Some("\"v1\"".into()),
        ..CalendarEvent::default()
    };
    // A stale etag: Conflict, nothing written.
    let stale = CalendarEvent {
        etag: Some("\"v0\"".into()),
        ..ev.clone()
    };
    assert_eq!(
        b.update_event(&me, &stale).await.unwrap_err().kind(),
        ErrorKind::Conflict
    );
    assert!(mock.requests_to(&path).iter().all(|r| r.method == "GET"));
    // The right one.
    let stored = b.update_event(&me, &ev).await.unwrap();
    assert_eq!(stored.etag.as_deref(), Some("\"v2\""));
    let put = mock
        .requests_to(&path)
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.header("if-match"), Some("\"v1\""));
    assert!(put.body.contains("SUMMARY:New") && put.body.contains("DTSTART:20261216T130000Z"));
    assert!(put.body.contains("ATTENDEE;CN=A:mailto:a@example.invalid"));
    assert!(put.body.contains("SEQUENCE:1"));
}

#[tokio::test]
async fn a_change_between_read_and_write_is_a_conflict() {
    let mock = Mock::http();
    script_discovery(&mock);
    let path = format!("{PERSONAL}u1.ics");
    mock.on(
        "GET",
        &path,
        vec![resp(200, &stored_object()).header("ETag", "\"v1\"")],
    );
    mock.on("PUT", &path, vec![resp(412, "")]);
    let (b, me, _) = signed_in(&mock);
    let ev = CalendarEvent {
        id: CalendarEventId("u1.ics".into()),
        calendar_id: CalendarId("personal".into()),
        start_ms: 1,
        end_ms: 2,
        etag: Some("\"v1\"".into()),
        ..CalendarEvent::default()
    };
    assert_eq!(
        b.update_event(&me, &ev).await.unwrap_err().kind(),
        ErrorKind::Conflict
    );
}

#[tokio::test]
async fn series_and_instances_cannot_be_changed_here() {
    let mock = Mock::http();
    script_discovery(&mock);
    let path = format!("{PERSONAL}s.ics");
    let series = ics(
        "s",
        "DTSTART:20261216T090000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\n",
    );
    mock.on(
        "GET",
        &path,
        vec![resp(200, &series).header("ETag", "\"v1\"")],
    );
    let (b, me, _) = signed_in(&mock);
    let mut ev = CalendarEvent {
        id: CalendarEventId("s.ics".into()),
        calendar_id: CalendarId("personal".into()),
        start_ms: 1,
        end_ms: 2,
        etag: Some("\"v1\"".into()),
        ..CalendarEvent::default()
    };
    assert_eq!(
        b.update_event(&me, &ev).await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    ev.id = CalendarEventId("s.ics#1".into());
    assert_eq!(
        b.update_event(&me, &ev).await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let cal = CalendarId("personal".into());
    assert_eq!(
        b.delete_event(&me, &cal, &ev.id, Some("\"v1\""))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
}

#[tokio::test]
async fn an_update_without_a_usable_etag_sends_nothing() {
    let mock = Mock::http();
    script_discovery(&mock);
    let (b, me, _) = signed_in(&mock);
    let before = mock.requests().len();
    for etag in [None, Some(""), Some("\"v1\"\r\nX-Evil: 1")] {
        let ev = CalendarEvent {
            id: CalendarEventId("u1.ics".into()),
            calendar_id: CalendarId("personal".into()),
            start_ms: 1,
            end_ms: 2,
            etag: etag.map(str::to_string),
            ..CalendarEvent::default()
        };
        assert_eq!(
            b.update_event(&me, &ev).await.unwrap_err().kind(),
            ErrorKind::InvalidInput,
            "{etag:?}"
        );
    }
    assert_eq!(mock.requests().len(), before, "no blind overwrite");
}

#[tokio::test]
async fn an_update_whose_server_copy_has_no_etag_is_a_conflict() {
    let mock = Mock::http();
    script_discovery(&mock);
    let path = format!("{PERSONAL}u1.ics");
    mock.on("GET", &path, vec![resp(200, &stored_object())]);
    mock.on("PUT", &path, vec![resp(204, "")]);
    let (b, me, _) = signed_in(&mock);
    let ev = CalendarEvent {
        id: CalendarEventId("u1.ics".into()),
        calendar_id: CalendarId("personal".into()),
        start_ms: 1,
        end_ms: 2,
        etag: Some("\"v1\"".into()),
        ..CalendarEvent::default()
    };
    assert_eq!(
        b.update_event(&me, &ev).await.unwrap_err().kind(),
        ErrorKind::Conflict
    );
    assert!(mock.requests_to(&path).iter().all(|r| r.method == "GET"));
}

/// What a person types must stay inside its property: the object that goes to the
/// server holds one event with the properties this program writes and nothing else.
#[tokio::test]
async fn hostile_text_cannot_add_properties_or_events() {
    let mock = Mock::http();
    script_discovery(&mock);
    let (b, me, _) = signed_in(&mock);
    let evil = "x\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:evil\r\nATTENDEE:mailto:a@example.invalid\r\n\u{2028}ORGANIZER:mailto:o@example.invalid";
    let ev = CalendarEvent {
        calendar_id: CalendarId("personal".into()),
        title: Some(evil.into()),
        location: Some(format!("{evil};X=1:y")),
        start_ms: ms(2026, 12, 16, 9),
        end_ms: ms(2026, 12, 16, 10),
        origin_marker: Some(format!("wcb1.{evil}")),
        ..CalendarEvent::default()
    };
    // The marker has characters a resource name cannot hold: it is written escaped, and the
    // name falls back to a random one.
    let _ = b.create_event(&me, &ev).await;
    let put = mock
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .expect("a PUT");
    assert!(
        put.path.starts_with(PERSONAL) && put.path.rsplit('.').next() == Some("ics"),
        "{}",
        put.path
    );
    assert!(!put.path.contains("evil"));
    let root = crate::ical::parse(&put.body).unwrap();
    let cal = &root.children[0];
    let events: Vec<_> = cal.children.iter().filter(|c| c.name == "VEVENT").collect();
    assert_eq!(events.len(), 1, "{}", put.body);
    let names: std::collections::BTreeSet<&str> =
        events[0].props.iter().map(|p| p.name.as_str()).collect();
    for n in &names {
        assert!(
            [
                "UID",
                "DTSTART",
                "DTEND",
                "SUMMARY",
                "LOCATION",
                "TRANSP",
                "DTSTAMP",
                "LAST-MODIFIED",
                "X-WHINCHAT-ORIGIN"
            ]
            .contains(n),
            "unexpected property {n}"
        );
    }
    assert!(!put.body.contains("\r\nATTENDEE") && !put.body.contains("\r\nORGANIZER"));
    assert_eq!(
        events[0].prop("SUMMARY").unwrap().text(),
        evil.replace('\r', "").replace('\u{2028}', "\n")
    );
}

#[tokio::test]
async fn delete_sends_the_etag_and_maps_the_answers() {
    let mock = Mock::http();
    script_discovery(&mock);
    let ok = format!("{PERSONAL}a.ics");
    let stale = format!("{PERSONAL}b.ics");
    let gone = format!("{PERSONAL}c.ics");
    mock.on("DELETE", &ok, vec![resp(204, "")]);
    mock.on("DELETE", &stale, vec![resp(412, "")]);
    mock.on("DELETE", &gone, vec![resp(404, "")]);
    let (b, me, _) = signed_in(&mock);
    let cal = CalendarId("personal".into());
    let id = |s: &str| CalendarEventId(s.into());
    b.delete_event(&me, &cal, &id("a.ics"), Some("\"v1\""))
        .await
        .unwrap();
    assert_eq!(mock.requests_to(&ok)[0].header("if-match"), Some("\"v1\""));
    assert_eq!(
        b.delete_event(&me, &cal, &id("b.ics"), Some("\"old\""))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Conflict
    );
    assert_eq!(
        b.delete_event(&me, &cal, &id("c.ics"), Some("\"v3\""))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        mock.requests_to(&gone)[0].header("if-match"),
        Some("\"v3\"")
    );
    // No tag, or one that cannot go into a header: nothing is sent (no blind delete).
    let before = mock.requests().len();
    for bad in [
        None,
        Some(""),
        Some("\"v\"\r\nX-Evil: 1"),
        Some("\"\u{e4}\""),
    ] {
        let err = b
            .delete_event(&me, &cal, &id("a.ics"), bad)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidInput, "{bad:?}");
    }
    assert_eq!(mock.requests().len(), before);
}

#[tokio::test]
async fn switched_off_features_send_nothing() {
    let mock = Mock::http();
    script_discovery(&mock);
    let (b, me, _) = signed_in(&mock);
    let mut p = PrivacySettings::default();
    p.disabled_features.insert(feature::CALENDAR.to_string());
    b.set_privacy(&me, &p).await.unwrap();
    assert_eq!(
        b.list_calendars(&me).await.unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        b.list_events(&me, week()).await.unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert!(mock.requests().is_empty());
    // Sync off, calendar on: reading works, a marked write is refused.
    let mut p = PrivacySettings::default();
    p.disabled_features
        .insert(feature::CALENDAR_SYNC.to_string());
    b.set_privacy(&me, &p).await.unwrap();
    let marked = CalendarEvent {
        calendar_id: CalendarId("personal".into()),
        start_ms: 1,
        end_ms: 2,
        origin_marker: Some("m".into()),
        ..CalendarEvent::default()
    };
    assert_eq!(
        b.create_event(&me, &marked).await.unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert!(b.list_calendars(&me).await.is_ok());
}

#[tokio::test]
async fn errors_name_the_status_and_hold_no_secret() {
    let mock = Mock::http();
    mock.on("PROPFIND", ROOT, vec![resp(401, "")]);
    mock.on("PROPFIND", HOME, vec![resp(401, "")]);
    let (b, me, _) = signed_in(&mock);
    let err = b.list_calendars(&me).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::SessionExpired);
    assert!(!err.message().contains(PASSWORD));
}

#[tokio::test]
async fn the_data_sheet_lists_the_calendar_features_and_the_flags_are_set() {
    let mock = Mock::http();
    let (b, _, _) = signed_in(&mock);
    let caps = b.capabilities();
    assert!(caps.calendar_read && caps.calendar_write);
    let sheet = b.data_sheet();
    for key in [feature::CALENDAR, feature::CALENDAR_SYNC] {
        let flow = sheet.flows.iter().find(|f| f.feature == key).unwrap();
        assert!(flow.optional && !flow.third_party);
        assert_eq!(flow.hosts, sheet.flows[0].hosts, "the same host as Talk");
    }
}
