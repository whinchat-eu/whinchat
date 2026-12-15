// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Better Together's discover and commands through the local test server.

use super::*;
use crate::test_support::{MockServer, Reply};
use serde_json::json;

const PEER: &str =
    "https://pub-ent-usea-01-t.trouter.teams.microsoft.com:443/v4/f/peer/bettertogether/send";
/// The same address as the server sees it (the default port isn't named).
const PEER_SEEN: &str =
    "https://pub-ent-usea-01-t.trouter.teams.microsoft.com/v4/f/peer/bettertogether/send";

#[tokio::test]
async fn discover_lists_the_users_better_together_endpoints() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        REGISTRAR_URL,
        200,
        json!({ "registrations": [
            { "registrationId": "phone-1", "clientDescription": { "appId": "TeamsPhone", "platform": "android" },
              "transports": { "TROUTER": [
                  { "context": TRANSPORT_CONTEXT, "path": PEER },
                  { "context": "", "path": "https://x.trouter.teams.microsoft.com/calls" }
              ] } },
            { "registrationId": "", "transports": { "TROUTER": [{ "context": TRANSPORT_CONTEXT, "path": PEER }] } }
        ] }),
    );
    let peers = discover(client.http(), "skype-tok", &format!("{REGISTRAR_URL}/"))
        .await
        .unwrap();
    assert_eq!(
        peers,
        [Peer {
            id: "phone-1".into(),
            url: PEER.into(),
            app_id: "TeamsPhone".into(),
            platform: "android".into(),
        }]
    );
    let sent = &server.requests_to(REGISTRAR_URL)[0];
    // The trailing slash goes.
    assert_eq!(sent.url, REGISTRAR_URL);
    assert_eq!(sent.header("x-skypetoken"), Some("skype-tok"));

    // A refusal is an error; an answer that isn't JSON lists nobody.
    server.on("GET", REGISTRAR_URL, |_| Reply::status(401));
    let err = discover(client.http(), "t", REGISTRAR_URL)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("401"), "{err}");
    server.on("GET", REGISTRAR_URL, |_| Reply::text(200, "nope"));
    assert!(
        discover(client.http(), "t", REGISTRAR_URL)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_command_goes_to_the_peer_with_its_ids_and_the_ack_comes_back() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("POST", PEER_SEEN, |req| {
        let m: Message = serde_json::from_slice(&req.body).unwrap();
        if m.name() == command::UNPAIR {
            Reply::json(300, json!({ "errorCode": ERROR_NOT_PAIRED }))
        } else {
            Reply::json(200, json!({}))
        }
    });
    let me = Endpoint::from_surl(
        "desk-1",
        "https://pub-ent-usea-01-f.trouter.teams.microsoft.com:3443/v4/f/desk/",
    );
    assert_eq!(
        me.url,
        "https://pub-ent-usea-01-t.trouter.teams.microsoft.com:443/v4/f/desk/bettertogether/send"
    );
    let msg = me.message(command::KEEP_ALIVE, &json!({ "a": 1 }), 3);
    let (status, body) = send(client.http(), "skype-tok", PEER, &msg).await.unwrap();
    assert_eq!((status, body.as_str()), (200, "{}"));
    let sent = &server.requests_to(PEER_SEEN)[0];
    assert_eq!(sent.header("x-skypetoken"), Some("skype-tok"));
    assert_eq!(
        sent.header("x-microsoft-skype-chain-id"),
        Some(msg.debug_content.chain_id.as_str())
    );
    assert!(
        sent.header("x-microsoft-skype-message-id")
            .is_some_and(|m| uuid::Uuid::parse_str(m).is_ok())
    );
    assert!(sent.header("ms-cv").is_some_and(|c| c.ends_with(".1")));
    assert_eq!(sent.header("content-type"), Some("application/json"));
    let b = sent.json();
    assert_eq!(b["registrationId"], "desk-1");
    assert_eq!(b["command"], "keepalive");
    assert_eq!(b["commandSequenceNumber"], 3);
    assert_eq!(b["commandDetails"], "{\"a\":1}");
    assert_eq!(b["transportDetails"]["endpointType"], ENDPOINT_TYPE);

    let unpair = me.message(command::UNPAIR, &json!({}), 4);
    let (status, body) = send(client.http(), "t", PEER, &unpair).await.unwrap();
    assert_eq!(status, 300);
    assert!(body.contains(ERROR_NOT_PAIRED));
}

#[tokio::test]
async fn a_peer_outside_teams_never_gets_the_token() {
    let server = MockServer::start();
    let client = server.sign_in();
    let me = Endpoint::from_surl("d", "https://x.trouter.teams.microsoft.com/");
    let msg = me.message(command::PAIR, &json!({}), 1);
    for url in [
        "https://evil.example/bettertogether/send".to_string(),
        plain_http("https://x.trouter.teams.microsoft.com/a"),
    ] {
        let err = send(client.http(), "tok", &url, &msg).await.unwrap_err();
        assert!(err.to_string().contains("Refusing"), "{err}");
    }
    assert!(server.requests().is_empty());
}

#[test]
fn responses_name_the_request_and_its_outcome() {
    let me = Endpoint::from_surl("d", "https://x.trouter.teams.microsoft.com/");
    let req = me.message(command::PAIR, &json!({}), 1);
    let ok = response_details(&req, true, json!({ "accepted": true, "salt": 5 }));
    assert_eq!(ok["requestCauseId"], req.cause_id());
    assert_eq!(ok["statusCode"], STATUS_OK);
    assert_eq!(ok["accepted"], true);
    let bad = response_details(&req, false, json!("not an object"));
    assert_eq!(bad["statusCode"], STATUS_ERROR);
    assert_eq!(bad.as_object().unwrap().len(), 2);
    #[cfg(target_os = "linux")]
    assert_eq!(os_name(), "Linux");
    // Details that aren't JSON read as none; null details are empty.
    let m: Message =
        serde_json::from_value(json!({ "command": "PAIR", "commandDetails": null })).unwrap();
    assert_eq!(m.command_details, "");
    assert_eq!(m.details(), json!({}));
    assert_eq!(m.name(), "pair");
    // Wired phones say so in their capabilities.
    assert_eq!(
        connection_type(&json!({ "capabilities": ["X", "WIRED_CONNECTION"] })),
        CONNECTION_WIRED
    );
    assert_eq!(connection_type(&json!({})), CONNECTION_BLUETOOTH);
}

#[test]
fn acknowledgements_refuse_odd_or_misaddressed_commands() {
    let (status, body) = acknowledgement("not json", Some("me"));
    assert_eq!(status, STATUS_FAILED);
    assert!(body.contains(ERROR_INVALID_REQUEST));
    let me = Endpoint::from_surl("phone", "https://x.trouter.teams.microsoft.com/");
    let msg = me.message(
        command::PAIR,
        &json!({ "targetEndpointId": "someone-else" }),
        1,
    );
    let text = serde_json::to_string(&msg).unwrap();
    let (status, body) = acknowledgement(&text, Some("me"));
    assert_eq!(status, STATUS_FAILED);
    assert!(body.contains(ERROR_WRONG_ENDPOINT));
    // Addressed to us, or with no endpoint of our own to compare: a
    // pairing is taken.
    let to_me = me.message(command::PAIR, &json!({ "targetEndpointId": "me" }), 1);
    let to_me = serde_json::to_string(&to_me).unwrap();
    assert_eq!(acknowledgement(&to_me, Some("me")).0, STATUS_OK);
    assert_eq!(acknowledgement(&text, None).0, STATUS_OK);
}

#[test]
fn beacons_from_others_or_bad_ids_are_ignored() {
    let oid = "11111111-2222-3333-4444-555555555555";
    // (Any salt: the phone picks it; a test's is random.)
    let salt = u16::from_le_bytes([uuid::Uuid::new_v4().as_bytes()[0], 0x5a]);
    assert_eq!(companion_beacon("not-a-guid", salt, 2), None);
    let good = companion_beacon(oid, salt, -3).unwrap();
    assert!(parse_companion(BEACON_COMPANY, &good, -60).is_some());
    // Another company, too short, too far, or another kind of beacon.
    assert!(parse_companion(0x004C, &good, -60).is_none());
    assert!(parse_companion(BEACON_COMPANY, &good[..10], -60).is_none());
    assert!(parse_companion(BEACON_COMPANY, &good, COMPANION_RSSI - 1).is_none());
    let mut other = good.clone();
    other[2] = 1 << 5;
    assert!(parse_companion(BEACON_COMPANY, &other, -60).is_none());
    // Without salt and signature bytes.
    let short = parse_companion(BEACON_COMPANY, &good[..19], -60).unwrap();
    assert_eq!(short.oid, oid);
    assert_eq!((short.salt, short.tail), (None, None));
    assert_eq!(short.signature(), None);
    assert!(!short.matches(oid, Some(1)));
}

/// `https_url` as plain http: an address the code must refuse (made at
/// run time, as no request may name a plain-http address).
fn plain_http(https_url: &str) -> String {
    let mut u = url::Url::parse(https_url).unwrap();
    u.set_scheme("http").unwrap();
    u.to_string()
}
