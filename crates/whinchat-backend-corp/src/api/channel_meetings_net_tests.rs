// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! A channel's meetings against the local test server.

use super::*;
use crate::test_support::{MINTED_TOKEN, MockServer, Reply};
use serde_json::json;

const GROUP: &str = "00000000-0000-4000-8000-000000000006";
const CHANNEL: &str = "19:ab@thread.tacv2";

fn view() -> String {
    format!("https://graph.microsoft.com/v1.0/groups/{GROUP}/calendarView")
}

fn event(id: &str, start: &str) -> serde_json::Value {
    json!({
        "id": id, "subject": format!("S {id}"),
        "start": {"dateTime": start}, "end": {"dateTime": start},
        "singleValueExtendedProperties": [{"value": "{\"uid\":\"00000000-0000-4000-8000-000000000001\"}"}],
    })
}

#[tokio::test]
async fn past_and_coming_meetings_in_two_requests() {
    let server = MockServer::start();
    let client = server.sign_in();
    // Past (newest first), then coming (soonest first); "now" overlaps both.
    server.on("GET", &view(), |req| {
        if req.query("$orderby").as_deref() == Some("start/dateTime desc") {
            Reply::json(
                200,
                json!({"value": [event("now", "2026-01-02T00:00:00"), event("old", "2026-01-01T00:00:00")]}),
            )
        } else {
            Reply::json(
                200,
                json!({"value": [event("later", "2099-02-01T00:00:00"), event("now", "2026-01-02T00:00:00"), event("soon", "2099-01-01T00:00:00Z")]}),
            )
        }
    });
    let got = channel_meetings(&client, GROUP, CHANNEL, &Filters::default())
        .await
        .unwrap();
    assert_eq!(got.past, 2);
    assert_eq!(
        got.meetings
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["old", "now", "soon", "later"]
    );
    assert_eq!(
        got.meetings[0].organizer_mri,
        "8:orgid:00000000-0000-4000-8000-000000000001"
    );
    let sent = server.requests_to(&view());
    assert_eq!(sent.len(), 2);
    for r in &sent {
        assert_eq!(r.header("authorization"), Some("Bearer test-graph"));
        assert_eq!(r.query("$top").as_deref(), Some("50"));
        assert!(
            r.query("$filter")
                .unwrap()
                .contains("\"cid\":\"19:ab@thread.tacv2\"")
        );
    }
    // The coming range starts just after the past one ends.
    let past = sent
        .iter()
        .find(|r| r.query("$orderby").as_deref() == Some("start/dateTime desc"))
        .unwrap();
    let future = sent
        .iter()
        .find(|r| r.query("$orderby").as_deref() == Some("start/dateTime"))
        .unwrap();
    let end = crate::clock::parse_instant(&past.query("endDateTime").unwrap()).unwrap();
    let start = crate::clock::parse_instant(&future.query("startDateTime").unwrap()).unwrap();
    assert_eq!((start - end).as_millis(), 1);
}

#[tokio::test]
async fn a_range_away_from_now_is_one_request() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        &view(),
        200,
        json!({"value": [event("b", "2020-01-02T00:00:00"), event("a", "2020-01-01T00:00:00")]}),
    );
    let from = crate::clock::parse_instant("2020-01-01T00:00:00Z").unwrap();
    let f = Filters {
        from_ms: Some(from.as_millisecond()),
        to_ms: Some(from.as_millisecond() + 86_400_000 * 5),
        organizer: "8:orgid:o1".into(),
    };
    let got = channel_meetings(&client, GROUP, CHANNEL, &f).await.unwrap();
    assert_eq!(
        got.meetings
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert_eq!(got.past, 2);
    let sent = server.requests_to(&view());
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].query("startDateTime").as_deref(),
        Some("2020-01-01T00:00:00.000Z")
    );
    assert_eq!(
        sent[0].query("endDateTime").as_deref(),
        Some("2020-01-06T00:00:00.000Z")
    );
    assert!(
        sent[0]
            .query("$filter")
            .unwrap()
            .contains("\"uid\":\"8:orgid:o1\"")
    );

    // A future range with only its start: three months ahead of now ends it.
    let f = Filters {
        from_ms: Some(jiff::Timestamp::now().as_millisecond() + 86_400_000),
        ..Default::default()
    };
    server.json("GET", &view(), 200, json!({"value": []}));
    let got = channel_meetings(&client, GROUP, CHANNEL, &f).await.unwrap();
    assert!(got.meetings.is_empty());
    assert_eq!(got.past, 0);
}

#[tokio::test]
async fn bad_input_and_errors() {
    let server = MockServer::start();
    let client = server.sign_in();
    let f = Filters::default();
    assert!(
        channel_meetings(&client, "team", CHANNEL, &f)
            .await
            .is_err()
    );
    assert!(
        channel_meetings(&client, GROUP, "19:a/b", &f)
            .await
            .is_err()
    );
    let bad = Filters {
        organizer: "8:orgid:'x".into(),
        ..Default::default()
    };
    assert!(
        channel_meetings(&client, GROUP, CHANNEL, &bad)
            .await
            .is_err()
    );
    assert!(server.requests().is_empty());
    server.on("GET", &view(), |_| Reply::status(500));
    assert!(channel_meetings(&client, GROUP, CHANNEL, &f).await.is_err());
    server.on("GET", &view(), |_| Reply::text(200, "x"));
    let e = channel_meetings(&client, GROUP, CHANNEL, &f)
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("Channel meetings"));
}

#[tokio::test]
async fn add_to_my_calendar_posts_to_the_middle_tier() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    server.json(
        "GET",
        &format!("https://graph.microsoft.com/v1.0/groups/{GROUP}"),
        200,
        json!({"mail": "team@example.test"}),
    );
    let add =
        "https://teams.microsoft.com/api/mt/amer/beta/teams/team%40example.test/addtomycalendar/";
    server.on("POST", add, |_| Reply::status(204));
    add_to_my_calendar(&client, GROUP, "AAMk=").await.unwrap();
    let sent = &server.requests_to(add)[0];
    assert_eq!(
        sent.path(),
        "/api/mt/amer/beta/teams/team%40example.test/addtomycalendar/AAMk%3D"
    );
    assert_eq!(sent.query("useICalUId").as_deref(), Some("false"));
    assert_eq!(
        sent.header("authorization"),
        Some(format!("Bearer {MINTED_TOKEN}").as_str())
    );
    assert_eq!(sent.header("content-length"), Some("0"));
    let group = &server.requests_to("https://graph.microsoft.com/v1.0/groups/")[0];
    assert_eq!(group.query("$select").as_deref(), Some("mail"));

    server.on("POST", add, |_| Reply::status(403));
    assert!(add_to_my_calendar(&client, GROUP, "AAMk").await.is_err());
    server.json(
        "GET",
        &format!("https://graph.microsoft.com/v1.0/groups/{GROUP}"),
        200,
        json!({}),
    );
    let e = add_to_my_calendar(&client, GROUP, "AAMk")
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("no address"));
    let before = server.requests().len();
    assert!(add_to_my_calendar(&client, "x", "AAMk").await.is_err());
    assert!(add_to_my_calendar(&client, GROUP, "a/b").await.is_err());
    assert!(add_to_my_calendar(&client, GROUP, "").await.is_err());
    assert_eq!(server.requests().len(), before);
}

#[test]
fn times_and_ids() {
    assert_eq!(utc(""), "");
    assert_eq!(
        utc("2026-01-01T00:00:00+05:30"),
        "2026-01-01T00:00:00+05:30"
    );
    assert_eq!(utc("2026-01-01T00:00:00"), "2026-01-01T00:00:00Z");
    let uid = |v: &str| teams_uid(&json!({"singleValueExtendedProperties": [{"value": v}]}));
    assert_eq!(uid("{\"uid\":\"8:orgid:x\"}"), "8:orgid:x");
    assert_eq!(uid("{\"uid\":\"nope\"}"), "");
    assert_eq!(uid("not json"), "");
}
