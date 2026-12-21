// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Trouter's frame handling and whole sessions: negotiate, the socket.io
//! session, the socket (a local WebSocket server through
//! [`MockServer::websocket_at`]), registration and the event loop, against
//! the local HTTPS test server ([`crate::test_support`]).

#![allow(clippy::result_large_err)] // the handshake callback's error type is fixed by tungstenite

use super::*;
use crate::event_hub::{Event, EventKind};
use crate::test_support::{MockServer, Reply, Request, signed_in_config};
use base64::Engine;
use futures::{SinkExt, StreamExt};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::broadcast::{Receiver, error::TryRecvError};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{
    Request as WsRequest, Response as WsResponse,
};

/// Held by the tests that publish or read this process's Trouter
/// endpoints ([`current_endpoint`], [`better_together_endpoint`]).
pub(crate) static ENDPOINTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

type WsServer = websocket::tests::WsServer;

const QUIET: ListenOptions = ListenOptions {
    console: false,
    auto_answer: false,
    better_together: false,
    calling_socket: true,
};

const REGISTRAR: &str = "https://teams.microsoft.com/registrar/prod/V2/registrations";
const WORK_SOCKET: &str = "https://pub-ent-test-t.trouter.teams.microsoft.com";
const WORK_SURL: &str = "https://pub-ent-test-f.trouter.teams.microsoft.com:3443/v4/f/abc/";

fn b64(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(text)
}

fn gzip_b64(text: &str) -> String {
    use std::io::Write;
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(text.as_bytes()).unwrap();
    base64::engine::general_purpose::STANDARD.encode(z.finish().unwrap())
}

fn marker() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// A `3:::` data frame posting `body` to `url`.
fn data(id: i64, url: &str, body: &str) -> String {
    format!(
        "3:::{}",
        json!({"id": id, "method": "POST", "url": url, "headers": {}, "body": body})
    )
}

fn parsed(frame: &str) -> DataFrame {
    DataFrame::parse(frame.strip_prefix("3:::").unwrap_or(frame)).unwrap()
}

/// The events carrying `marker` published since `rx` subscribed.
fn marked(rx: &mut Receiver<Event>, marker: &str) -> Vec<(EventKind, String)> {
    let mut got = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(e) if e.json.contains(marker) => got.push((e.kind, e.json)),
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(_) => return got,
        }
    }
}

/// Handle one frame as the session does, with the CLI's console output
/// and auto-answer on.
async fn handle(text: &str) {
    let opts = ListenOptions {
        console: true,
        auto_answer: true,
        better_together: false,
        calling_socket: true,
    };
    let http = reqwest::Client::new();
    handle_frame(&websocket::Frame::new(text.to_string()), &http, "tok", opts).await;
}

#[tokio::test]
async fn socketio_events_are_published_by_kind() {
    let m = marker();
    let mut rx = crate::event_hub::subscribe();
    let chat = json!({"resourceType": "NewMessage", "resource": {"content": m}}).to_string();
    let inner = json!({"callNotification": {"m": m}}).to_string();
    let wrapped = json!({"evt": 107, "gp": b64(&inner), "to": "NGCallManagerWin"}).to_string();
    let plain_call = json!({"callEnd": {"m": m}, "to": "NGCallManagerWin"}).to_string();
    let broken_call = format!("{{NGCallManagerWin {m}");
    // A peer's text that names a call app is still a chat event.
    let spoof = json!({"resourceType": "NewMessage", "resource": {"content": format!("NGCallManagerWin {m}")}}).to_string();
    for f in [
        format!("2::{m}"),
        format!("5:3::{chat}"),
        format!(
            "5:4::{}",
            json!({"name": "info", "m": m, "to": "SkypeSpacesWeb"})
        ),
        format!("5:5::{wrapped}"),
        format!("5:6::{plain_call}"),
        format!("5:7::{broken_call}"),
        format!("5:9::{spoof}"),
        format!("5:8::not json {m}"),
        format!("6:::1+[{{\"m\":\"{m}\"}}]"),
        format!("6:::{{\"m\":\"{m}\"}}"),
        format!("1::{m}"),
    ] {
        handle(&f).await;
    }
    assert_eq!(
        marked(&mut rx, &m),
        [
            (EventKind::Chat, chat),
            // A call controller's wrapper comes off.
            (EventKind::Call, inner),
            (EventKind::Call, plain_call),
            (EventKind::Chat, spoof),
        ]
    );
}

#[tokio::test]
async fn data_frames_are_published_by_kind() {
    let m = marker();
    let mut rx = crate::event_hub::subscribe();
    let bt_url = "/v4/f/abc/bettertogether/send";
    let command = |name: &str| {
        json!({"registrationId": "phone-1", "command": name, "commandSequenceNumber": 2,
            "commandDetails": json!({"m": m}).to_string()})
        .to_string()
    };
    let invitation = json!({"callInvitation": {"m": m}}).to_string();
    let controller = json!({"evt": 107, "gp": b64(&invitation)}).to_string();
    let internal = json!({"evt": 107,
        "gp": b64(&json!({"callAgentPath": "ost/controlInput/", "m": m}).to_string())})
    .to_string();
    let not_json = format!("\"callInvitation\" {m}");
    let gzipped = format!(
        "3:::{}",
        json!({"id": 7, "url": "/v4/f/abc/messaging",
            "headers": {"X-Microsoft-Skype-Content-Encoding": "gzip"}, "body": gzip_b64(&not_json)})
    );
    let chat = json!({"resourceType": "NewMessage", "resource": {"m": m}}).to_string();
    for f in [
        data(2, bt_url, &command("Broadcast")),
        // From a phone that isn't paired: turned down, not published.
        data(3, bt_url, &command("Lock")),
        data(4, "/v4/f/abc/", &controller),
        data(5, "/v4/f/abc/", &internal),
        data(6, "/v4/f/abc/NGCallManagerWin", &invitation),
        gzipped,
        data(8, "/v4/f/abc/messaging", &chat),
        data(9, "/v4/f/abc/other", &json!({"m": m}).to_string()),
        format!("3:::{}", json!({"id": 10, "url": format!("/v4/f/abc/{m}")})),
    ] {
        handle(&f).await;
    }
    let got = marked(&mut rx, &m);
    assert_eq!(got.len(), 5, "{got:?}");
    assert_eq!(got[0], (EventKind::BetterTogether, command("Broadcast")));
    assert_eq!(
        &got[1..],
        [
            (EventKind::Call, invitation.clone()),
            (EventKind::Call, invitation),
            (EventKind::Call, not_json),
            (EventKind::Chat, chat),
        ]
    );
}

#[tokio::test]
async fn calendar_changes_are_published_for_the_calendar() {
    // Teams' /tpsUpdate/calendar push, as Test 2's socket got it on
    // 2026-12-09 for an event created in Outlook (the body a JSON string
    // whose rawPayload is JSON again).
    let m = marker();
    let mut rx = crate::event_hub::subscribe();
    let raw =
        json!({"ActionType": "Create", "ActionSubType": "CreateCalendarItem", "IsInitiator": true,
        "EventInfo": {"ObjectId": m, "StartTime": "2026-12-09T19:00:00+00:00"}})
        .to_string();
    let scenario =
        json!({"eventType": "CalendarScenario", "version": 410, "rawPayload": raw}).to_string();
    let other = json!({"eventType": "SomethingElse", "m": m}).to_string();
    for f in [
        data(1, "/v4/f/abc/tpsUpdate/calendar", &scenario),
        // Another TPS scenario, or a calendar scenario elsewhere: not ours.
        data(2, "/v4/f/abc/tpsUpdate/calendar", &other),
        data(
            3,
            "/v4/f/abc/tpsUpdate/other",
            &json!({"eventType": "Other", "m": m}).to_string(),
        ),
    ] {
        handle(&f).await;
    }
    assert_eq!(marked(&mut rx, &m), [(EventKind::Calendar, scenario)]);
}

#[test]
fn data_frames_decode_whatever_shape_they_come_in() {
    assert!(DataFrame::parse("[1,2]").is_none());
    assert!(DataFrame::parse("nope").is_none());
    // Names in any case, the url and body under `data`, a non-numeric id.
    let d = DataFrame::parse(r#"{"id":"7","Data":{"URL":"/u","Body":"{\"a\":1}"}}"#).unwrap();
    assert_eq!(d.id, None);
    assert_eq!(d.url, "/u");
    assert_eq!(d.body.as_deref(), Some(r#"{"a":1}"#));
    assert_eq!(d.json, Some(json!({"a": 1})));
    // A url that isn't text names nowhere; a number is no body.
    let d = DataFrame::parse(r#"{"id":2,"url":5,"body":7}"#).unwrap();
    assert_eq!((d.id, d.url.as_str()), (Some(2), ""));
    assert!(d.body.is_none() && d.json.is_none());
    // `data` that isn't an object is ignored.
    let d = DataFrame::parse(r#"{"id":4,"data":"x","body":"{}"}"#).unwrap();
    assert_eq!(d.body.as_deref(), Some("{}"));
    // Said to be gzip but isn't: no body.
    let d = DataFrame::parse(
        &json!({"id": 3, "headers": {"x-microsoft-skype-content-encoding": "GZIP"},
            "body": "{\"a\":1}"})
        .to_string(),
    )
    .unwrap();
    assert!(d.body.is_none() && d.json.is_none());
    // Text that is neither JSON nor base64 + gzip: no body.
    let d = parsed(&data(5, "/x", "plain words"));
    assert!(d.body.is_none());
    // Gzipped text that isn't JSON: the text, no JSON.
    let d = DataFrame::parse(
        &json!({"id": 6, "headers": {"X-Microsoft-Skype-Content-Encoding": "gzip"},
            "body": gzip_b64("plain words")})
        .to_string(),
    )
    .unwrap();
    assert_eq!(d.body.as_deref(), Some("plain words"));
    assert!(d.json.is_none());
}

#[test]
fn call_callbacks_and_wrappers_edge_cases() {
    // A callback whose body isn't JSON is tagged with a null body.
    let f = json!({"id": 1, "url": "/v4/f/abc/callAgent/ep/1/call/end/",
        "headers": {"X-Microsoft-Skype-Content-Encoding": "gzip"}, "body": gzip_b64("bye")})
    .to_string();
    let (v, internal) = data_frame_call(&DataFrame::parse(&f).unwrap()).unwrap();
    assert_eq!(v, r#"{"body":null,"callAgentPath":"call/end/"}"#);
    assert!(!internal);
    // Only a hex tag counts.
    for seg in ["xZZ", "x"] {
        let d = parsed(&data(
            2,
            &format!("/v4/f/abc/{seg}/callAgent/ep/1/call/end/"),
            "{}",
        ));
        let (v, _) = data_frame_call(&d).unwrap();
        assert!(!v.contains("callTag"), "{seg}: {v}");
        assert_eq!(
            tagged_base(WORK_SURL, &format!("/v4/f/abc/{seg}/callAgent/ep/")),
            WORK_SURL
        );
    }
    // No body, or nothing call-like: no call.
    assert!(data_frame_call(&parsed(r#"{"id":3,"url":"/v4/f/abc/callAgent/e/1/x"}"#)).is_none());
    assert!(
        data_frame_call(&parsed(&data(4, "/v4/f/abc/", r#"{"evt":"107","gp":"x"}"#))).is_none()
    );

    // Call controller wrappers.
    let inner = r#"{"callInvitation":{}}"#;
    assert!(is_call_controller_event(&json!({"evt": 107, "cp": "x"})));
    assert!(!is_call_controller_event(&json!({"evt": -1, "gp": "x"})));
    assert!(!is_call_controller_event(&json!({"evt": 107, "cp": 5})));
    assert!(!is_call_controller_event(&json!({"evt": 107})));
    assert_eq!(
        unwrap_call_payload(&json!({"gp": b64(inner)}).to_string()),
        inner
    );
    // A `cp` that doesn't inflate falls back to `gp`.
    assert_eq!(
        unwrap_call_payload(&json!({"cp": "not gzip", "gp": b64(inner)}).to_string()),
        inner
    );
    let invalid = [
        json!({"gp": "!!!"}).to_string(),
        json!({"gp": base64::engine::general_purpose::STANDARD.encode([0xff, 0xfe])}).to_string(),
        "not json".to_string(),
    ];
    for w in &invalid {
        assert_eq!(&unwrap_call_payload(w), w);
    }
    // A wrapped call event on an internal path (with a leading slash) is
    // internal once unwrapped; another path isn't.
    let (inner, internal) =
        socket_call_event(&json!({"gp": b64(r#"{"callAgentPath":"/ost/x/"}"#)}).to_string());
    assert_eq!(inner, r#"{"callAgentPath":"/ost/x/"}"#);
    assert!(internal);
    let (_, internal) =
        socket_call_event(&json!({"gp": b64(r#"{"callAgentPath":"call/ost/"}"#)}).to_string());
    assert!(!internal);
}

#[test]
fn chat_events_unwrap_only_valid_wrappers() {
    let bad_utf8 = base64::engine::general_purpose::STANDARD.encode([0xff, 0xfe]);
    for text in [
        json!({"gp": "!!!"}).to_string(),
        json!({"gp": bad_utf8}).to_string(),
        json!({"cp": "not gzip"}).to_string(),
        "[1]".to_string(),
        "not json".to_string(),
        r#"{"type":"x"}"#.to_string(),
    ] {
        assert!(chat_event_json(&text).is_none(), "{text}");
    }
    let ev = r#"{"Resource":{},"EventMessages":[]}"#;
    assert_eq!(chat_event_json(ev).as_deref(), Some(ev));
}

/// The synchronous replies and the Better Together endpoint follow the
/// endpoints this process has published.
#[tokio::test]
async fn replies_and_endpoints_follow_the_published_session() {
    let _endpoints = ENDPOINTS.lock().await;
    let acceptance = parsed(&data(
        1,
        "/v4/f/abc/callAgent/ep-1/h/call/acceptance",
        r#"{"callAcceptance":{}}"#,
    ));
    // No socket: no acknowledgement, no Better Together endpoint.
    assert!(sync_reply(&acceptance).is_none());
    assert!(better_together_endpoint().is_none());
    {
        let _p = PublishedEndpoints::publish(
            Some((WORK_SURL.into(), "epid".into())),
            Some((WORK_SURL.into(), String::new())),
        );
        let (status, body) = sync_reply(&acceptance).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, acceptance_ack_body(WORK_SURL, "ep-1").to_string());
        // An acceptance path without an acceptance body gets none.
        let other = parsed(&data(
            2,
            "/v4/f/abc/callAgent/ep-1/h/call/acceptance/",
            "{}",
        ));
        assert!(sync_reply(&other).is_none());
        // No registrar named: SlimCore's default.
        let (ep, registrar) = better_together_endpoint().unwrap();
        assert_eq!(ep.id, registrar::calling_registration_id());
        assert_eq!(ep.url, crate::api::better_together::trouter_url(WORK_SURL));
        assert_eq!(registrar, crate::api::better_together::REGISTRAR_URL);
    }
    {
        let _p = PublishedEndpoints::publish(None, Some((WORK_SURL.into(), REGISTRAR.into())));
        assert_eq!(better_together_endpoint().unwrap().1, REGISTRAR);
        assert!(current_endpoint().is_none());
    }
    assert!(better_together_endpoint().is_none());
}

// ---- Whole sessions ----

fn negotiated(socketio: &str, surl: &str, registrar: Option<&str>) -> serde_json::Value {
    let mut v = json!({
        "socketio": format!("{socketio}/"), "surl": surl, "url": surl, "ttl": "589000",
        "connectparams": {"sr": "a", "issuer": "b", "sp": "c", "se": "d", "st": "e", "sig": "f"}
    });
    if let Some(r) = registrar {
        v["registrarUrl"] = json!(r);
    }
    v
}

/// The Trouter at `host` negotiates a socket at `socketio` whose
/// socket.io session is `sid`.
fn trouter(
    server: &MockServer,
    host: &str,
    socketio: &str,
    surl: &str,
    registrar: Option<&str>,
    sid: &str,
) {
    server.json(
        "GET",
        &format!("https://{host}/v4/a"),
        200,
        negotiated(socketio, surl, registrar),
    );
    let reply = format!("{sid}:180:180:websocket,xhr-polling");
    server.on("GET", &format!("{socketio}/socket.io/1/"), move |_| {
        Reply::text(200, &reply)
    });
}

/// A local WebSocket server this thread's Trouter sockets go to: `serve`
/// gets each socket with the path and query it was opened with.
async fn ws_server<F, Fut>(server: &MockServer, serve: F)
where
    F: Fn(String, WsServer) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    server.websocket_at(listener.local_addr().unwrap());
    let serve = Arc::new(serve);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let serve = serve.clone();
            tokio::spawn(async move {
                let mut path = String::new();
                let ws = tokio_tungstenite::accept_hdr_async(
                    tcp,
                    |req: &WsRequest, resp: WsResponse| {
                        path = req.uri().to_string();
                        Ok(resp)
                    },
                )
                .await;
                if let Ok(ws) = ws {
                    serve(path, ws).await;
                }
            });
        }
    });
}

/// The next text frame the client sends.
async fn next_text(ws: &mut WsServer) -> String {
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(t))) => return t.to_string(),
            Some(Ok(_)) => {}
            other => panic!("the client went away: {other:?}"),
        }
    }
}

/// The error a short session ended with.
fn ended_with(r: Result<DisconnectReason>) -> anyhow::Error {
    match r {
        Err(e) => e,
        Ok(DisconnectReason::Shutdown) => panic!("the session shut down"),
        Ok(DisconnectReason::Error(e)) => panic!("a short session counted as stable: {e:#}"),
    }
}

fn never() -> std::future::Pending<()> {
    std::future::pending()
}

/// The requests under `prefix`, once there are `n` (spawned requests come
/// a little later).
async fn requests(server: &MockServer, prefix: &str, n: usize) -> Vec<Request> {
    for _ in 0..250 {
        let got = server.requests_to(prefix);
        if got.len() >= n {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    server.requests_to(prefix)
}

/// A work account's session from negotiate to the server's close: the
/// socket.io session and socket under the negotiated epid, the three
/// registrations (with Better Together's transport), the presence
/// endpoint, Teams' `user.activity` report, a pushed chat message
/// confirmed and published, and the chat entry re-registered after a
/// message loss. Its endpoints are withdrawn when it ends.
#[tokio::test]
async fn a_work_session_registers_reports_activity_and_handles_pushes() {
    let _endpoints = ENDPOINTS.lock().await;
    let server = MockServer::start();
    server.sign_in();
    trouter(
        &server,
        session::WORK_HOST,
        WORK_SOCKET,
        WORK_SURL,
        Some(REGISTRAR),
        "SID1",
    );
    server.json("POST", REGISTRAR, 201, json!({}));
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-presence", "expires_in": 3600}),
    );
    server.json(
        "PUT",
        "https://presence.teams.microsoft.com/v1/me/endpoints/",
        200,
        json!({}),
    );
    let m = marker();
    let chat = json!({"resourceType": "NewMessage", "resource": {"content": m}}).to_string();
    let push = data(5, "/v4/f/abc/messaging", &chat);
    let (tx, mut seen) = tokio::sync::mpsc::unbounded_channel::<String>();
    ws_server(&server, move |path, mut ws| {
        let (tx, push) = (tx.clone(), push.clone());
        async move {
            let _ = tx.send(path);
            ws.send(Message::text("1::")).await.unwrap();
            let _ = tx.send(next_text(&mut ws).await);
            let _ = tx.send(format!("{:?}", current_endpoint()));
            let bt = better_together_endpoint().map(|(e, r)| (e.id, e.url, r));
            let _ = tx.send(format!("{bt:?}"));
            ws.send(Message::text("6:::1+[]")).await.unwrap();
            ws.send(Message::text(push)).await.unwrap();
            let _ = tx.send(next_text(&mut ws).await);
            ws.send(Message::text(r#"5:9::{"name":"trouter.message_loss"}"#))
                .await
                .unwrap();
            let _ = tx.send(next_text(&mut ws).await);
            ws.close(None).await.unwrap();
        }
    })
    .await;
    let mut events = crate::event_hub::subscribe();
    let opts = ListenOptions {
        better_together: true,
        ..QUIET
    };
    let ended = tokio::time::timeout(Duration::from_secs(20), connect_and_run_inner(opts, &never))
        .await
        .expect("the session ends");
    let err = ended_with(ended);
    assert!(
        format!("{err:#}").contains("WebSocket closed by server"),
        "{err:#}"
    );

    let negotiate = &server.requests_to("https://go.trouter.teams.microsoft.com/v4/a")[0];
    assert_eq!(negotiate.header("x-skypetoken"), Some("test-skype"));
    let epid = negotiate.query("epid").unwrap();
    let sid = &server.requests_to(&format!("{WORK_SOCKET}/socket.io/1/"))[0];
    assert_eq!(sid.header("x-skypetoken"), Some("test-skype"));
    assert_eq!(sid.query("epid").as_deref(), Some(epid.as_str()));
    let opened = crate::test_support::websockets_opened();
    assert_eq!(opened.len(), 1);
    assert!(
        opened[0].starts_with(
            "wss://pub-ent-test-t.trouter.teams.microsoft.com/socket.io/1/websocket/SID1?"
        ),
        "{}",
        opened[0]
    );
    assert!(
        opened[0].ends_with(&format!("&epid={epid}")),
        "{}",
        opened[0]
    );

    let path = seen.recv().await.unwrap();
    assert!(path.starts_with("/socket.io/1/websocket/SID1?"), "{path}");
    // Teams' activity report, asking for an ack.
    let report = seen.recv().await.unwrap();
    let (head, body) = report.split_once("::").unwrap();
    assert_eq!(head, "5:1+");
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["name"], "user.activity");
    assert_eq!(body["args"][0]["state"], "active");
    assert!(
        body["args"][0]["cv"].as_str().unwrap().ends_with(".0.1"),
        "{body}"
    );
    // Published once registered.
    assert_eq!(
        seen.recv().await.unwrap(),
        format!("{:?}", Some((WORK_SURL.to_string(), epid.clone())))
    );
    let bt_allowed = crate::policy::current().better_together_allowed();
    let want_bt = bt_allowed.then(|| {
        (
            registrar::calling_registration_id().to_string(),
            crate::api::better_together::trouter_url(WORK_SURL),
            REGISTRAR.to_string(),
        )
    });
    assert_eq!(seen.recv().await.unwrap(), format!("{want_bt:?}"));
    assert_eq!(seen.recv().await.unwrap(), r#"3:::{"id":5,"status":200}"#);
    assert_eq!(seen.recv().await.unwrap(), "6:9::");

    // The three registrations, then the chat entry's 1.9 re-registration.
    let regs: Vec<_> = requests(&server, REGISTRAR, 4)
        .await
        .iter()
        .map(|r| {
            assert_eq!(r.header("x-skypetoken"), Some("test-skype"));
            r.json()
        })
        .collect();
    assert_eq!(regs.len(), 4);
    assert_eq!(regs[0]["registrationId"], epid.as_str());
    assert_eq!(
        regs[0]["clientDescription"]["templateKey"],
        "TeamsCDLWebWorker_2.1"
    );
    assert_eq!(
        regs[2]["transports"]["TROUTER"].as_array().unwrap().len(),
        if bt_allowed { 2 } else { 1 }
    );
    assert_eq!(
        regs[3]["clientDescription"]["templateKey"],
        "TeamsCDLWebWorker_1.9"
    );
    assert_eq!(regs[3]["registrationId"], epid.as_str());
    // The presence endpoint, so the user isn't shown offline.
    let put = server.requests_to("https://presence.teams.microsoft.com/v1/me/endpoints/");
    assert_eq!(put.len(), 1);
    assert_eq!(put[0].header("x-ms-endpoint-id"), Some(epid.as_str()));
    assert_eq!(put[0].json()["id"], epid.as_str());

    let mut connected = false;
    let mut chats = Vec::new();
    loop {
        match events.try_recv() {
            Ok(e) if e.kind == EventKind::Connected => connected = true,
            Ok(e) if e.json.contains(&m) => chats.push((e.kind, e.json)),
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(_) => break,
        }
    }
    assert!(connected);
    assert_eq!(chats, [(EventKind::Chat, chat)]);
    // Withdrawn with the session.
    assert!(current_endpoint().is_none());
    assert!(better_together_endpoint().is_none());
}

/// A session that is up when the person switches presence off ends, so the
/// next one is made under the new rules; changes that don't concern a
/// socket leave it alone.
#[tokio::test]
async fn a_session_ends_when_the_rules_of_its_socket_change() {
    let _endpoints = ENDPOINTS.lock().await;
    let server = MockServer::start();
    let instance = crate::instance::Instance::new(Some("rules-change")).unwrap();
    instance.run(|| server.sign_in());
    trouter(
        &server,
        session::WORK_HOST,
        WORK_SOCKET,
        WORK_SURL,
        Some(REGISTRAR),
        "SID1",
    );
    server.json("POST", REGISTRAR, 201, json!({}));
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-presence", "expires_in": 3600}),
    );
    server.json(
        "PUT",
        "https://presence.teams.microsoft.com/v1/me/endpoints/",
        200,
        json!({}),
    );
    let (tx, mut up) = tokio::sync::mpsc::unbounded_channel::<()>();
    ws_server(&server, move |_, mut ws| {
        let tx = tx.clone();
        async move {
            ws.send(Message::text("1::")).await.unwrap();
            let _ = next_text(&mut ws).await;
            let _ = tx.send(());
            while let Some(Ok(_)) = ws.next().await {}
        }
    })
    .await;
    crate::instance::scope(instance, async {
        let session = crate::instance::spawn(async { connect_and_run_inner(QUIET, &never).await });
        up.recv().await.unwrap();
        let guard = crate::security::Guard::current();
        // A GIF switch is not the socket's business.
        let mut p = guard.privacy();
        p.disabled_features.insert("gifs".into());
        guard.set_privacy(p.clone());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!session.is_finished());
        p.disabled_features.insert("presence".into());
        guard.set_privacy(p);
        let ended = tokio::time::timeout(Duration::from_secs(10), session)
            .await
            .expect("the session ends")
            .unwrap();
        let err = ended_with(ended);
        assert!(format!("{err:#}").contains("rules changed"), "{err:#}");
    })
    .await;
}

/// A personal account runs its chat socket at the Skype Trouter and a
/// calling socket at Teams', each registered at its own registrar, until
/// shutdown. A first frame that isn't the handshake doesn't stop either.
#[tokio::test]
async fn a_personal_account_runs_chat_and_calling_sockets_until_shutdown() {
    const CHAT_SOCKET: &str = "https://pub-csm-test-t.trouter.skype.com";
    const CHAT_SURL: &str = "https://pub-csm-test-f.trouter.skype.com:3443/v4/f/chat/";
    const CALL_SURL: &str = "https://pub-ent-test-f.trouter.teams.microsoft.com:3443/v4/f/call/";
    let _endpoints = ENDPOINTS.lock().await;
    let server = MockServer::start();
    let mut config = signed_in_config();
    config.auth_flow = Some(crate::auth::TEAMS_LIVE_FLOW.into());
    server.sign_in_with(config);
    trouter(
        &server,
        session::PERSONAL_HOST,
        CHAT_SOCKET,
        CHAT_SURL,
        None,
        "CHATSID",
    );
    trouter(
        &server,
        session::WORK_HOST,
        WORK_SOCKET,
        CALL_SURL,
        None,
        "CALLSID",
    );
    server.json("POST", registrar::PERSONAL_REGISTRAR, 202, json!({}));
    server.json(
        "POST",
        registrar::PERSONAL_CALLING_REGISTRAR,
        201,
        json!({}),
    );
    let m = marker();
    let invitation = json!({"callInvitation": {"m": m}}).to_string();
    let call_push = data(
        21,
        "/v4/f/call/",
        &json!({"evt": 107, "gp": b64(&invitation)}).to_string(),
    );
    let (tx, mut seen) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
    ws_server(&server, move |path, mut ws| {
        let (tx, call_push) = (tx.clone(), call_push.clone());
        async move {
            ws.send(Message::text("0::")).await.unwrap();
            if path.contains("/websocket/CHATSID?") {
                let _ = tx.send(("chat".into(), next_text(&mut ws).await));
                ws.send(Message::text("6:::1")).await.unwrap();
            } else {
                ws.send(Message::text(call_push)).await.unwrap();
                let _ = tx.send(("call".into(), next_text(&mut ws).await));
                let _ = tx.send(("endpoint".into(), format!("{:?}", current_endpoint())));
            }
            while let Some(Ok(_)) = ws.next().await {}
        }
    })
    .await;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let shutdown = move || {
        let mut rx = stop_rx.clone();
        async move {
            let _ = rx.wait_for(|stop| *stop).await;
        }
    };
    let driver = async {
        let mut got = std::collections::HashMap::new();
        while got.len() < 3 {
            let (k, v) = seen.recv().await.unwrap();
            got.insert(k, v);
        }
        stop_tx.send(true).unwrap();
        got
    };
    let mut events = crate::event_hub::subscribe();
    let (ended, got) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(listen(ListenOptions::EMBEDDED, shutdown), driver)
    })
    .await
    .expect("both sockets shut down");
    ended.unwrap();

    let chat_epid = server.requests_to("https://go.trouter.skype.com/v4/a")[0]
        .query("epid")
        .unwrap();
    let call_epid = server.requests_to("https://go.trouter.teams.microsoft.com/v4/a")[0]
        .query("epid")
        .unwrap();
    assert_ne!(chat_epid, call_epid);
    let mut opened = crate::test_support::websockets_opened();
    opened.sort();
    assert_eq!(opened.len(), 2);
    assert!(
        opened[0]
            .starts_with("wss://pub-csm-test-t.trouter.skype.com/socket.io/1/websocket/CHATSID?"),
        "{}",
        opened[0]
    );
    assert!(
        opened[1].starts_with(
            "wss://pub-ent-test-t.trouter.teams.microsoft.com/socket.io/1/websocket/CALLSID?"
        ),
        "{}",
        opened[1]
    );

    assert!(got["chat"].starts_with("5:1+::"), "{}", got["chat"]);
    assert!(got["chat"].contains("user.activity"), "{}", got["chat"]);
    assert_eq!(got["call"], r#"3:::{"id":21,"status":200}"#);
    // Call signalling names the calling socket.
    assert_eq!(
        got["endpoint"],
        format!("{:?}", Some((CALL_SURL.to_string(), call_epid.clone())))
    );

    let chat_regs = server.requests_to(registrar::PERSONAL_REGISTRAR);
    assert_eq!(chat_regs.len(), 2);
    assert_eq!(chat_regs[0].json()["registrationId"], chat_epid.as_str());
    assert_eq!(
        chat_regs[1].json()["registrationId"],
        format!("{chat_epid}_GG")
    );
    let call_regs = server.requests_to(registrar::PERSONAL_CALLING_REGISTRAR);
    assert_eq!(call_regs.len(), 2);
    assert_eq!(call_regs[0].json()["registrationId"], call_epid.as_str());
    assert_eq!(
        call_regs[0].json()["transports"]["TROUTER"][0]["path"],
        CALL_SURL
    );
    assert_eq!(
        call_regs[1].json()["registrationId"],
        format!("{call_epid}-gg")
    );
    assert!(server.requests_to(REGISTRAR).is_empty());

    assert_eq!(marked(&mut events, &m), [(EventKind::Call, invitation)]);
    assert!(current_endpoint().is_none());
}

/// A session that fails is retried after a second, then two, for each
/// socket, until shutdown.
#[tokio::test]
async fn failed_sessions_are_retried_until_shutdown() {
    let server = MockServer::start();
    let mut config = signed_in_config();
    config.auth_flow = Some(crate::auth::TEAMS_LIVE_FLOW.into());
    server.sign_in_with(config);
    let chat = Arc::new(AtomicUsize::new(0));
    let call = Arc::new(AtomicUsize::new(0));
    for (host, n) in [
        ("https://go.trouter.skype.com/v4/a", chat.clone()),
        ("https://go.trouter.teams.microsoft.com/v4/a", call.clone()),
    ] {
        server.on("GET", host, move |_| {
            n.fetch_add(1, Ordering::SeqCst);
            Reply::text(503, "down")
        });
    }
    let (c, k) = (chat.clone(), call.clone());
    let shutdown = move || {
        let (c, k) = (c.clone(), k.clone());
        async move {
            while c.load(Ordering::SeqCst) < 2 || k.load(Ordering::SeqCst) < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    let started = std::time::Instant::now();
    tokio::time::timeout(
        Duration::from_secs(20),
        listen(ListenOptions::CLI, shutdown),
    )
    .await
    .expect("shut down")
    .unwrap();
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(chat.load(Ordering::SeqCst), 2);
    assert_eq!(call.load(Ordering::SeqCst), 2);
}

/// No session starts without a live Skype token, and nothing is sent.
#[tokio::test]
async fn a_session_needs_a_live_skype_token() {
    let server = MockServer::start();
    server.sign_in_with(Config::default());
    let err = ended_with(connect_and_run_inner(QUIET, &never).await);
    assert!(
        format!("{err:#}").contains("No skype token found"),
        "{err:#}"
    );
    let mut lapsed = Config::default();
    lapsed.set_skype_token("old".into(), Some(60));
    server.sign_in_with(lapsed);
    let err = ended_with(connect_and_run_inner(QUIET, &never).await);
    assert!(
        format!("{err:#}").contains("Skype token expired"),
        "{err:#}"
    );
    let err = ended_with(calling_session(QUIET, &never).await);
    assert!(
        format!("{err:#}").contains("No usable Skype token for the calling socket"),
        "{err:#}"
    );
    assert!(server.requests().is_empty());
}

/// A lapsed Skype token is renewed before connecting; a renewal that fails
/// ends the attempt before Trouter is asked.
#[tokio::test]
async fn a_failed_token_renewal_ends_the_attempt() {
    let server = MockServer::start();
    let mut config = signed_in_config();
    config.set_skype_token("old".into(), Some(60));
    server.sign_in_with(config);
    server.on("POST", "https://login.microsoftonline.com/", |_| {
        Reply::json(
            400,
            json!({"error": "temporarily_unavailable", "error_description": "try later"}),
        )
    });
    let err = ended_with(connect_and_run_inner(QUIET, &never).await);
    assert!(
        format!("{err:#}").contains("Token refresh failed"),
        "{err:#}"
    );
    assert!(
        !server
            .requests_to("https://login.microsoftonline.com/")
            .is_empty()
    );
    assert!(server.requests_to("https://go.trouter").is_empty());
}

/// A socket closed before its handshake, a registration turned down, and
/// a connection dropped mid-session each end the session with their error.
#[tokio::test]
async fn sessions_that_break_end_with_their_error() {
    let _endpoints = ENDPOINTS.lock().await;
    let server = MockServer::start();
    server.sign_in();
    // No registrar named: SlimCore's default, which first turns it down.
    trouter(
        &server,
        session::WORK_HOST,
        WORK_SOCKET,
        WORK_SURL,
        None,
        "SID",
    );
    let default_registrar = crate::api::better_together::REGISTRAR_URL;
    server.on("POST", default_registrar, |_| Reply::text(500, "no"));
    let round = Arc::new(AtomicUsize::new(0));
    ws_server(&server, move |_, mut ws| {
        let n = round.fetch_add(1, Ordering::SeqCst);
        async move {
            match n {
                0 => {
                    let _ = ws.close(None).await;
                }
                1 => {
                    ws.send(Message::text("1::")).await.unwrap();
                    while let Some(Ok(_)) = ws.next().await {}
                }
                _ => {
                    ws.send(Message::text("1::")).await.unwrap();
                    // The activity report, then gone without a close.
                    let _ = next_text(&mut ws).await;
                    drop(ws);
                }
            }
        }
    })
    .await;
    let run = || async {
        tokio::time::timeout(
            Duration::from_secs(20),
            connect_and_run_inner(QUIET, &never),
        )
        .await
        .expect("the session ends")
    };

    let err = ended_with(run().await);
    assert!(
        format!("{err:#}").contains("Connection closed before handshake"),
        "{err:#}"
    );

    let err = ended_with(run().await);
    let msg = format!("{err:#}");
    assert!(
        msg.contains("Initial registrar registration failed"),
        "{msg}"
    );
    assert!(msg.contains("500"), "{msg}");
    assert_eq!(server.requests_to(default_registrar).len(), 1);
    assert!(current_endpoint().is_none());

    server.json("POST", default_registrar, 201, json!({}));
    let err = ended_with(run().await);
    assert!(
        format!("{err:#}").contains("WebSocket recv error"),
        "{err:#}"
    );
    assert_eq!(server.requests_to(default_registrar).len(), 4);
    assert_eq!(crate::test_support::websockets_opened().len(), 3);
    assert!(current_endpoint().is_none());
}
