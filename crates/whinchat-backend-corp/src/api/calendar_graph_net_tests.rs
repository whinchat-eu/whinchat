// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar against the local test server (never Microsoft).

use super::*;
use crate::test_support::{MockServer, Reply, signed_in_config};
use base64::Engine;

const BASE: &str = "https://graph.microsoft.com/v1.0";
const MARKER: &str = "wcb1.00112233445566778899aabbccddeeff.0a1b2c3d";

/// A token that names its permissions (unsigned: only the claim is read).
fn token_with(scp: &str) -> String {
    let b = |v: serde_json::Value| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
    };
    format!(
        "{}.{}.sig",
        b(json!({"alg": "none"})),
        b(json!({"scp": scp}))
    )
}

fn client_with(server: &MockServer, scp: Option<&str>) -> TeamsClient {
    let mut c = signed_in_config();
    if let Some(s) = scp {
        c.set_graph_token(token_with(s), Some(3600));
    }
    server.sign_in_with(c)
}

fn range() -> TimeRange {
    TimeRange {
        start_ms: 1_930_089_600_000,
        end_ms: 1_930_089_600_000 + 7 * 86_400_000,
    }
}

fn calendars_reply(server: &MockServer) {
    server.json(
        "GET",
        &format!("{BASE}/me/calendars?"),
        200,
        json!({"value": [
            {"id": "CAL1", "name": "Calendar", "canEdit": true, "isDefaultCalendar": true},
            {"id": "CAL2", "name": "Holidays", "canEdit": false, "isDefaultCalendar": false},
            {"name": "no id"}
        ]}),
    );
}

fn ev(id: &str, start: &str, end: &str) -> serde_json::Value {
    json!({
        "id": id, "subject": format!("S {id}"),
        "start": {"dateTime": start, "timeZone": "UTC"},
        "end": {"dateTime": end, "timeZone": "UTC"},
        "isAllDay": false, "isCancelled": false, "showAs": "busy",
        "@odata.etag": format!("W/\"{id}-1\""),
    })
}

#[test]
fn the_access_follows_the_scp_claim() {
    use Access::{Read, ReadWrite, Unknown};
    assert_eq!(access_from_scopes(Option::None), Unknown);
    assert_eq!(
        access_from_scopes(Some("User.Read Chat.Read")),
        Access::None
    );
    assert_eq!(access_from_scopes(Some("User.Read calendars.read")), Read);
    assert_eq!(access_from_scopes(Some("Calendars.Read.Shared")), Read);
    assert_eq!(
        access_from_scopes(Some("Calendars.Read Calendars.ReadWrite")),
        ReadWrite
    );
    assert_eq!(
        access_from_scopes(Some("Calendars.ReadWrite.Shared")),
        ReadWrite
    );
    // (A look-alike name is no permission.)
    assert_eq!(
        access_from_scopes(Some("XCalendars.ReadWrite")),
        Access::None
    );
    assert!(Unknown.can_read() && !Unknown.can_write());
    assert!(!Access::None.can_read());
    assert_eq!(access_of_token("test-graph"), Unknown);
    assert_eq!(access_of_token(&token_with("Calendars.Read")), Read);
}

#[test]
fn events_are_read_with_their_fields() {
    let cal = CalendarId("CAL1".into());
    let mut v = ev(
        "E1",
        "2031-03-01T09:00:00.0000000",
        "2031-03-01T10:00:00.0000000",
    );
    v["showAs"] = json!("oof");
    v["organizer"] =
        json!({"emailAddress": {"name": "Demo Person", "address": "demo@example.invalid"}});
    v["location"] = json!({"displayName": "Room 1"});
    v["onlineMeeting"] = json!({"joinUrl": "https://meet.example.invalid/x"});
    v["singleValueExtendedProperties"] = json!([{"id": MARKER_PROPERTY, "value": MARKER}]);
    let e = event_from(&v, &cal).unwrap();
    assert_eq!(e.start_ms, 1_930_122_000_000);
    assert_eq!(e.end_ms - e.start_ms, 3_600_000);
    assert_eq!(e.busy_status, BusyStatus::OutOfOffice);
    assert_eq!(e.organizer.as_deref(), Some("Demo Person"));
    assert_eq!(e.location.as_deref(), Some("Room 1"));
    assert_eq!(
        e.online_meeting_url.as_deref(),
        Some("https://meet.example.invalid/x")
    );
    assert_eq!(e.etag.as_deref(), Some("W/\"E1-1\""));
    assert_eq!(e.origin_marker.as_deref(), Some(MARKER));
    assert_eq!(e.calendar_id, cal);

    // Cancelled, without a time, with a non-https join link, backwards.
    v["isCancelled"] = json!(true);
    assert!(event_from(&v, &cal).is_none());
    let mut w = ev("E2", "2031-03-01T09:00:00", "2031-03-01T08:00:00Z");
    w["onlineMeeting"] = json!({"joinUrl": "javascript:x"});
    let e = event_from(&w, &cal).unwrap();
    assert_eq!(e.end_ms, e.start_ms);
    assert!(e.online_meeting_url.is_none());
    assert!(event_from(&json!({"id": "x"}), &cal).is_none());
    assert!(event_from(&json!({"start": {"dateTime": "2031-03-01T09:00:00"}}), &cal).is_none());
}

#[test]
fn members_of_a_series_are_marked_recurring() {
    let cal = CalendarId("CAL1".into());
    let mut v = ev("E1", "2031-03-01T09:00:00", "2031-03-01T10:00:00");
    assert!(!event_from(&v, &cal).unwrap().recurring);
    for (kind, recurring) in [
        ("singleInstance", false),
        ("occurrence", true),
        ("exception", true),
        ("seriesMaster", true),
    ] {
        v["type"] = json!(kind);
        assert_eq!(event_from(&v, &cal).unwrap().recurring, recurring, "{kind}");
    }
}

#[test]
fn only_graph_next_links_are_followed() {
    let ok = json!({"@odata.nextLink": "https://graph.microsoft.com/v1.0/me/x?$skip=1"});
    assert_eq!(next_path(&ok).as_deref(), Some("/me/x?$skip=1"));
    for bad in [
        "https://evil.example/v1.0/me/x",
        "https://graph.microsoft.com.evil.example/v1.0/me/x",
        "https://graph.microsoft.com/beta/me/x",
        "http://graph.microsoft.com/v1.0/me/x",
    ] {
        assert!(
            next_path(&json!({"@odata.nextLink": bad})).is_none(),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn calendars_and_events_come_from_graph() {
    let server = MockServer::start();
    let client = client_with(&server, Some("Calendars.Read User.Read"));
    calendars_reply(&server);
    server.on(
        "GET",
        &format!("{BASE}/me/calendars/CAL1/calendarView"),
        |_| {
            Reply::json(
                200,
                json!({"value": [
                    ev("B", "2031-03-02T09:00:00.0000000", "2031-03-02T10:00:00.0000000"),
                    ev("A", "2031-03-01T09:00:00.0000000", "2031-03-01T10:00:00.0000000"),
                ]}),
            )
        },
    );
    server.on("GET", &format!("{BASE}/me/calendars/CAL2/calendarView"), |_| {
        let mut cancelled = ev("C", "2031-03-01T08:00:00.0000000", "2031-03-01T09:00:00.0000000");
        cancelled["isCancelled"] = json!(true);
        Reply::json(
            200,
            json!({"value": [cancelled, ev("H", "2031-03-01T00:00:00.0000000", "2031-03-02T00:00:00.0000000")]}),
        )
    });
    let cals = calendars(&client).await.unwrap();
    assert_eq!(cals.len(), 2);
    assert!(cals[0].primary && cals[0].writable && !cals[1].writable);
    let got = events(&client, range()).await.unwrap();
    assert_eq!(
        got.iter().map(|e| e.id.0.as_str()).collect::<Vec<_>>(),
        ["H", "A", "B"]
    );
    let sent = server.requests_to(&format!("{BASE}/me/calendars/CAL1/calendarView"));
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].header("prefer"), Some("outlook.timezone=\"UTC\""));
    assert_eq!(
        sent[0]
            .header("authorization")
            .map(|a| a.starts_with("Bearer ")),
        Some(true)
    );
    assert_eq!(sent[0].query("$top").as_deref(), Some("100"));
    assert!(
        sent[0]
            .query("startDateTime")
            .unwrap()
            .starts_with("2031-03-01T00:00:00")
    );
    assert!(sent[0].query("$expand").unwrap().contains("WhinchatOrigin"));
}

#[tokio::test]
async fn pages_are_followed_within_bounds() {
    let server = MockServer::start();
    let client = client_with(&server, None);
    server.json(
        "GET",
        &format!("{BASE}/me/calendars?"),
        200,
        json!({"value": [{"id": "C", "name": "C", "canEdit": true}]}),
    );
    // A page that always points at the next one: the page cap ends it.
    server.on("GET", &format!("{BASE}/me/calendars/C/calendarView"), |_| {
        Reply::json(
            200,
            json!({
                "value": [ev("E", "2031-03-01T09:00:00", "2031-03-01T10:00:00")],
                "@odata.nextLink": "https://graph.microsoft.com/v1.0/me/calendars/C/calendarView?startDateTime=2031-03-01T00:00:00Z&endDateTime=2031-03-08T00:00:00Z&$skip=1"
            }),
        )
    });
    let got = events(&client, range()).await.unwrap();
    assert_eq!(got.len(), MAX_PAGES);
    // A link to another host is not followed.
    let server = MockServer::start();
    let client = client_with(&server, None);
    server.json(
        "GET",
        &format!("{BASE}/me/calendars?"),
        200,
        json!({"value": [{"id": "C", "name": "C"}]}),
    );
    server.json(
        "GET",
        &format!("{BASE}/me/calendars/C/calendarView"),
        200,
        json!({"value": [], "@odata.nextLink": "https://evil.example/steal"}),
    );
    assert!(events(&client, range()).await.unwrap().is_empty());
    assert!(
        server
            .requests()
            .iter()
            .all(|r| !r.url.contains("evil.example"))
    );
}

#[tokio::test]
async fn a_bad_range_is_refused_before_any_request() {
    let server = MockServer::start();
    let client = client_with(&server, None);
    let wide = TimeRange {
        start_ms: 0,
        end_ms: 12 * 366 * 86_400_000,
    };
    let e = events(&client, wide).await.unwrap_err();
    assert!(e.is::<InvalidRange>());
    let empty = TimeRange {
        start_ms: 5,
        end_ms: 5,
    };
    assert!(events(&client, empty).await.unwrap().is_empty());
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn without_the_permission_nothing_is_sent() {
    let server = MockServer::start();
    let client = client_with(&server, Some("User.Read Chat.ReadWrite"));
    for e in [
        calendars(&client).await.unwrap_err(),
        events(&client, range()).await.unwrap_err(),
    ] {
        let m = e.downcast_ref::<ScopeMissing>().unwrap();
        assert_eq!(m.needed, SCOPE_READ);
        assert!(e.to_string().contains("Calendars.Read"));
    }
    let event = new_event("CAL1", None);
    assert!(
        create(&client, &event)
            .await
            .unwrap_err()
            .is::<ScopeMissing>()
    );
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn read_only_permission_does_not_write() {
    let server = MockServer::start();
    let client = client_with(&server, Some("Calendars.Read"));
    let event = new_event("CAL1", None);
    let e = create(&client, &event).await.unwrap_err();
    assert_eq!(
        e.downcast_ref::<ScopeMissing>().unwrap().needed,
        SCOPE_WRITE
    );
    assert!(
        update(&client, &event)
            .await
            .unwrap_err()
            .is::<ScopeMissing>()
    );
    assert!(
        delete(&client, &CalendarEventId("X".into()), None)
            .await
            .unwrap_err()
            .is::<ScopeMissing>()
    );
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn a_403_with_an_opaque_token_names_the_permission() {
    let server = MockServer::start();
    let client = client_with(&server, None);
    server.json(
        "GET",
        &format!("{BASE}/me/calendars?"),
        403,
        json!({"error": {}}),
    );
    let e = calendars(&client).await.unwrap_err();
    assert_eq!(e.downcast_ref::<ScopeMissing>().unwrap().needed, SCOPE_READ);
    server.json(
        "POST",
        &format!("{BASE}/me/calendars/CAL1/events"),
        403,
        json!({}),
    );
    let e = create(&client, &new_event("CAL1", None)).await.unwrap_err();
    assert_eq!(
        e.downcast_ref::<ScopeMissing>().unwrap().needed,
        SCOPE_WRITE
    );
    // Other statuses stay as they are.
    server.json("GET", &format!("{BASE}/me/calendars?"), 429, json!({}));
    let e = calendars(&client).await.unwrap_err();
    assert_eq!(e.downcast_ref::<HttpError>().unwrap().status, 429);
}

fn new_event(calendar: &str, marker: Option<&str>) -> CalendarEvent {
    CalendarEvent {
        id: CalendarEventId(String::new()),
        calendar_id: CalendarId(calendar.into()),
        title: Some("Busy".into()),
        start_ms: 1_930_122_000_000,
        end_ms: 1_930_125_600_000,
        all_day: false,
        busy_status: BusyStatus::Busy,
        organizer: None,
        location: None,
        online_meeting_url: None,
        etag: None,
        origin_marker: marker.map(str::to_string),
        recurring: false,
    }
}

#[tokio::test]
async fn a_marked_block_is_created_once_over_with_a_transaction_id() {
    let server = MockServer::start();
    let client = client_with(&server, Some("Calendars.ReadWrite"));
    server.json(
        "POST",
        &format!("{BASE}/me/calendars/CAL1/events"),
        201,
        json!({"id": "NEW", "@odata.etag": "W/\"n1\""}),
    );
    let made = create(&client, &new_event("CAL1", Some(MARKER)))
        .await
        .unwrap();
    assert_eq!(made.id.0, "NEW");
    assert_eq!(made.etag.as_deref(), Some("W/\"n1\""));
    assert_eq!(made.origin_marker.as_deref(), Some(MARKER));
    let body = server.requests_to(&format!("{BASE}/me/calendars/CAL1/events"))[0].json();
    assert_eq!(
        body["transactionId"],
        "00112233-4455-6677-8899-aabbccddeeff"
    );
    assert_eq!(body["isReminderOn"], false);
    assert_eq!(body["subject"], "Busy");
    assert_eq!(body["showAs"], "busy");
    assert_eq!(body["start"]["dateTime"], "2031-03-01T09:00:00.0000000");
    assert_eq!(body["start"]["timeZone"], "UTC");
    assert_eq!(
        body["singleValueExtendedProperties"][0]["id"],
        MARKER_PROPERTY
    );
    assert_eq!(body["singleValueExtendedProperties"][0]["value"], MARKER);
    // An unmarked event has none of that.
    server.json(
        "POST",
        &format!("{BASE}/me/calendars/CAL2/events"),
        201,
        json!({"id": "N2"}),
    );
    create(&client, &new_event("CAL2", None)).await.unwrap();
    let body = server.requests_to(&format!("{BASE}/me/calendars/CAL2/events"))[0].json();
    assert!(body.get("transactionId").is_none() && body.get("isReminderOn").is_none());
    assert!(body.get("singleValueExtendedProperties").is_none());
}

#[tokio::test]
async fn a_reply_without_an_id_is_an_error() {
    let server = MockServer::start();
    let client = client_with(&server, Some("Calendars.ReadWrite"));
    server.json(
        "POST",
        &format!("{BASE}/me/calendars/C/events"),
        201,
        json!({}),
    );
    assert!(create(&client, &new_event("C", None)).await.is_err());
}

#[tokio::test]
async fn bad_events_are_refused_before_any_request() {
    let server = MockServer::start();
    let client = client_with(&server, Some("Calendars.ReadWrite"));
    let mut e = new_event("C", None);
    e.end_ms = e.start_ms - 1;
    assert!(create(&client, &e).await.unwrap_err().is::<BadEvent>());
    let mut e = new_event("C", None);
    e.title = Some("x".repeat(MAX_TITLE + 1));
    assert!(create(&client, &e).await.unwrap_err().is::<BadEvent>());
    let mut e = new_event("C", None);
    e.start_ms = i64::MAX;
    e.end_ms = i64::MAX;
    assert!(create(&client, &e).await.unwrap_err().is::<BadEvent>());
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn update_and_delete_send_the_etag_and_a_stale_one_is_a_412() {
    let server = MockServer::start();
    let client = client_with(&server, Some("Calendars.ReadWrite"));
    server.on("PATCH", &format!("{BASE}/me/events/E%2F1"), |req| {
        if req.header("if-match") == Some("W/\"old\"") {
            Reply::status(412)
        } else {
            Reply::json(200, json!({"id": "E/1", "@odata.etag": "W/\"new\""}))
        }
    });
    server.on("DELETE", &format!("{BASE}/me/events/E%2F1"), |req| {
        if req.header("if-match") == Some("W/\"old\"") {
            Reply::status(412)
        } else {
            Reply::status(204)
        }
    });
    let mut e = new_event("C", Some(MARKER));
    e.id = CalendarEventId("E/1".into());
    e.etag = Some("W/\"cur\"".into());
    let stored = update(&client, &e).await.unwrap();
    assert_eq!(stored.etag.as_deref(), Some("W/\"new\""));
    let sent = &server.requests_to(&format!("{BASE}/me/events/"))[0];
    assert_eq!(sent.header("if-match"), Some("W/\"cur\""));
    assert!(sent.json().get("transactionId").is_none());
    e.etag = Some("W/\"old\"".into());
    let err = update(&client, &e).await.unwrap_err();
    assert_eq!(err.downcast_ref::<HttpError>().unwrap().status, 412);
    delete(&client, &e.id, Some("W/\"cur\"")).await.unwrap();
    delete(&client, &e.id, Some("W/\"cur2\"")).await.unwrap();
    let err = delete(&client, &e.id, Some("W/\"old\"")).await.unwrap_err();
    assert_eq!(err.downcast_ref::<HttpError>().unwrap().status, 412);
    let dels: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|r| r.method == "DELETE")
        .collect();
    assert_eq!(dels[0].header("if-match"), Some("W/\"cur\""));
    assert_eq!(dels[1].header("if-match"), Some("W/\"cur2\""));
    // No tag, or one that cannot go into a header: nothing is sent (no blind overwrite or delete).
    let sent = server.requests().len();
    for bad in [None, Some(""), Some("\"v\"\r\nX-Evil: 1")] {
        assert!(
            delete(&client, &e.id, bad)
                .await
                .unwrap_err()
                .is::<BadEvent>()
        );
    }
    for bad in [None, Some(""), Some("a\nb")] {
        let mut u = e.clone();
        u.etag = bad.map(str::to_string);
        assert!(update(&client, &u).await.unwrap_err().is::<BadEvent>());
    }
    assert_eq!(server.requests().len(), sent);
}
