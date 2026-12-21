// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Trouter session negotiation against the local HTTPS test server
//! ([`crate::test_support`]).

use super::*;
use crate::test_support::{MockServer, Reply};
use serde_json::json;

const SOCKET: &str = "https://pub-ent-test-t.trouter.teams.microsoft.com";

/// A negotiate answer as Teams' Trouter gives it (`ttl` as text).
fn negotiate_reply(socketio: &str) -> serde_json::Value {
    json!({
        "socketio": format!("{socketio}/"),
        "surl": "https://pub-ent-test-f.trouter.teams.microsoft.com:3443/v4/f/abc/",
        "url": "https://pub-ent-test-f.trouter.teams.microsoft.com:3443/v4/f/abc/",
        "ttl": "589000",
        "connectparams": {
            "sr": "abc", "issuer": "prod-2", "sp": "connect",
            "se": "1767225600000", "st": "1767139200000", "sig": "s+i/g="
        },
        "registrarUrl": "https://teams.microsoft.com/registrar/prod/V2/registrations"
    })
}

fn session(ccid: Option<&str>) -> SessionResponse {
    let mut v = negotiate_reply(SOCKET);
    if let Some(c) = ccid {
        v["ccid"] = json!(c);
    }
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn negotiate_asks_the_work_trouter_with_the_skype_token() {
    let server = MockServer::start();
    server.json(
        "GET",
        "https://go.trouter.teams.microsoft.com/v4/a",
        200,
        negotiate_reply(SOCKET),
    );
    let http = crate::auth::token_hosts::http_client();
    let (s, epid) = negotiate(&http, "skype-tok").await.unwrap();
    assert!(uuid::Uuid::parse_str(&epid).is_ok(), "{epid}");
    assert_eq!(s.socketio, format!("{SOCKET}/"));
    assert_eq!(s.ttl, 589_000);
    assert_eq!(s.connectparams.sig, "s+i/g=");
    assert_eq!(
        s.registrar_url.as_deref(),
        Some("https://teams.microsoft.com/registrar/prod/V2/registrations")
    );
    assert!(s.ccid.is_none());
    let sent = server.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].method, "GET");
    assert_eq!(sent[0].path(), "/v4/a");
    assert_eq!(sent[0].query("epid").as_deref(), Some(epid.as_str()));
    assert_eq!(sent[0].header("x-skypetoken"), Some("skype-tok"));
}

#[tokio::test]
async fn a_personal_account_negotiates_at_the_skype_trouter() {
    let server = MockServer::start();
    let mut reply = negotiate_reply("https://pub-csm-x-t.trouter.skype.com");
    // A numeric ttl, a ccid and no registrar.
    reply["ttl"] = json!(3600);
    reply["ccid"] = json!("cc-1");
    reply.as_object_mut().unwrap().remove("registrarUrl");
    server.json("GET", "https://go.trouter.skype.com/v4/a", 200, reply);
    let http = crate::auth::token_hosts::http_client();
    let (s, _) = negotiate_at(&http, "t", PERSONAL_HOST).await.unwrap();
    assert_eq!(s.ttl, 3600);
    assert_eq!(s.ccid.as_deref(), Some("cc-1"));
    assert!(s.registrar_url.is_none());
    assert_eq!(server.requests_to("https://go.trouter.skype.com/").len(), 1);
}

#[tokio::test]
async fn a_refused_negotiate_is_an_error_naming_the_status_and_body() {
    let server = MockServer::start();
    server.on("GET", "https://go.trouter.teams.microsoft.com/", |_| {
        Reply::text(401, "token rejected")
    });
    let http = crate::auth::token_hosts::http_client();
    let err = negotiate(&http, "t").await.unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("401"), "{msg}");
    assert!(msg.contains("token rejected"), "{msg}");
}

#[tokio::test]
async fn a_negotiate_answer_missing_fields_or_with_a_bad_ttl_is_an_error() {
    let server = MockServer::start();
    let mut no_params = negotiate_reply(SOCKET);
    no_params.as_object_mut().unwrap().remove("connectparams");
    let mut bad_ttl = negotiate_reply(SOCKET);
    bad_ttl["ttl"] = json!("soon");
    let mut float_ttl = negotiate_reply(SOCKET);
    float_ttl["ttl"] = json!(1.5);
    server.sequence(
        "GET",
        "https://go.trouter.teams.microsoft.com/",
        vec![
            Reply::json(200, no_params),
            Reply::json(200, bad_ttl),
            Reply::json(200, float_ttl),
            Reply::text(200, "not json"),
        ],
    );
    let http = crate::auth::token_hosts::http_client();
    for _ in 0..4 {
        let err = negotiate(&http, "t").await.unwrap_err();
        assert!(
            format!("{err:#}").contains("Failed to parse trouter session response"),
            "{err:#}"
        );
    }
}

#[test]
fn session_and_socket_urls_carry_the_encoded_connect_params() {
    let s = session(None);
    let url = s.session_url("ep 1");
    assert!(
        url.starts_with(&format!("{SOCKET}/socket.io/1/?v=v4&sr=abc&")),
        "{url}"
    );
    let parsed = url::Url::parse(&url).unwrap();
    let q = |k: &str| {
        parsed
            .query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
    };
    assert_eq!(q("sig").as_deref(), Some("s+i/g="));
    assert!(url.contains("sig=s%2Bi%2Fg%3D"), "{url}");
    assert_eq!(q("issuer").as_deref(), Some("prod-2"));
    assert_eq!(q("epid").as_deref(), Some("ep 1"));
    assert_eq!(q("auth").as_deref(), Some("true"));
    assert_eq!(q("con_num").as_deref(), Some("0_1"));
    let tc: serde_json::Value = serde_json::from_str(&q("tc").unwrap()).unwrap();
    assert_eq!(tc["ua"], "TeamsCDL");
    assert!(q("ccid").is_none());

    let ws = s.ws_url("SID", "ep");
    assert!(
        ws.starts_with(&format!("{SOCKET}/socket.io/1/websocket/SID?v=v4&sr=abc&")),
        "the socket address names the session"
    );
    assert!(
        ws.ends_with("&epid=ep"),
        "the socket address ends with the endpoint"
    );

    let with = session(Some("c c"));
    assert!(with.session_url("e").ends_with("&epid=e&ccid=c+c"));
    assert!(with.ws_url("S", "e").ends_with("&epid=e&ccid=c+c"));
}

#[tokio::test]
async fn the_session_id_is_read_from_the_socketio_answer() {
    let server = MockServer::start();
    server.on("GET", &format!("{SOCKET}/socket.io/1/"), |_| {
        Reply::text(200, "SID-123:180:180:websocket,xhr-polling")
    });
    let s = session(Some("cc"));
    let id = get_session_id(&s, "skype-tok", "ep-1").await.unwrap();
    assert_eq!(id, "SID-123");
    let sent = server.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].path(), "/socket.io/1/");
    assert_eq!(sent[0].header("x-skypetoken"), Some("skype-tok"));
    assert_eq!(sent[0].query("epid").as_deref(), Some("ep-1"));
    assert_eq!(sent[0].query("ccid").as_deref(), Some("cc"));
    assert_eq!(sent[0].query("v").as_deref(), Some("v4"));
    assert_eq!(sent[0].query("timeout").as_deref(), Some("40"));
}

/// An answer without a session id is an error, not an empty id the
/// socket would then connect with.
#[tokio::test]
async fn an_answer_without_a_session_id_is_an_error() {
    let server = MockServer::start();
    server.sequence(
        "GET",
        &format!("{SOCKET}/socket.io/1/"),
        vec![Reply::text(200, ""), Reply::text(200, ":180:180:websocket")],
    );
    let s = session(None);
    for _ in 0..2 {
        let err = get_session_id(&s, "t", "e").await.unwrap_err();
        assert!(
            format!("{err:#}").contains("Empty session response"),
            "{err:#}"
        );
    }
}

#[tokio::test]
async fn a_failed_or_redirected_session_request_is_an_error() {
    let server = MockServer::start();
    server.sequence(
        "GET",
        &format!("{SOCKET}/socket.io/1/"),
        vec![
            Reply::text(503, "busy"),
            // Not followed: the token would go along.
            Reply::status(302).header("location", "https://teams.microsoft.com/elsewhere"),
        ],
    );
    let s = session(None);
    let err = get_session_id(&s, "t", "e").await.unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("503") && msg.contains("busy"), "{msg}");
    let err = get_session_id(&s, "t", "e").await.unwrap_err();
    assert!(format!("{err:#}").contains("302"), "{err:#}");
    assert_eq!(server.requests().len(), 2);
    assert!(
        server
            .requests_to("https://teams.microsoft.com/elsewhere")
            .is_empty()
    );
}

/// The socket's address comes from the negotiate answer: the Skype token
/// goes nowhere but a Microsoft service (cleartext is refused too: the
/// websocket module's `the_socket_is_only_opened_encrypted_at_microsoft`).
#[tokio::test]
async fn the_session_request_goes_only_to_a_microsoft_socket() {
    let server = MockServer::start();
    for socketio in [
        "https://trouter.example.com",
        "https://10.0.0.1",
        "https://trouter.teams.microsoft.com.example.com",
    ] {
        let s: SessionResponse = serde_json::from_value(negotiate_reply(socketio)).unwrap();
        let err = get_session_id(&s, "t", "e").await.unwrap_err();
        assert!(
            format!("{err:#}").contains("Trouter socket.io session"),
            "{err:#}"
        );
    }
    assert!(server.requests().is_empty());
}
