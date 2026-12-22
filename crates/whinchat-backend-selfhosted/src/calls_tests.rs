// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Calls against the scripted local server (see `mock`): a Talk that answers the call API and the
//! internal signaling. No device, no media, no real service.

use std::time::Duration;

use futures::StreamExt;
use serde_json::{Value, json};
use whinchat_protocol::{
    AccountId, Backend, BoxStream, CallError, CallEvent, CallId, CallKind, CallSecurity,
    CallSignal, ConversationId, ErrorKind, Event, RemoteEvent,
};

use crate::actions_tests::{CAPS, ROOMS, signed_in};
use crate::backend::TalkBackend;
use crate::mock::{Mock, Resp, ocs, resp};

pub(crate) const T: &str = "room1234";
pub(crate) const ME: &str = "S-ALICE";
pub(crate) const BOB: &str = "S-BOB";
pub(crate) const CALL: &str = "/ocs/v2.php/apps/spreed/api/v4/call";
pub(crate) const SIG: &str = "/ocs/v2.php/apps/spreed/api/v3/signaling";

pub(crate) const FEATURES: [&str; 7] = [
    "chat-v2",
    "audio",
    "video",
    "signaling-v3",
    "in-call-flags",
    "conversation-call-flags",
    "notification-levels",
];

pub(crate) fn caps(features: &[&str], enabled: bool) -> Resp {
    ocs(&json!({ "capabilities": { "spreed": {
        "features": features,
        "config": { "call": { "enabled": enabled }, "signaling": { "mode": "internal" } },
    }}})
    .to_string())
}

pub(crate) fn room_json(token: &str, kind: i64, has_call: bool, flags: i64, mine: i64) -> Value {
    json!({ "token": token, "type": kind, "name": "bob", "displayName": "Bob",
            "hasCall": has_call, "callFlag": flags, "participantFlags": mine,
            "canStartCall": true, "lastActivity": 100 })
}

pub(crate) fn path(suffix: &str) -> String {
    format!("{SIG}/{suffix}")
}

pub(crate) fn pull(items: &Value) -> Resp {
    ocs(&items.to_string())
}

pub(crate) fn roster(users: &[(&str, &str, i64)]) -> Value {
    json!({ "type": "usersInRoom", "data": users.iter()
        .map(|(s, u, f)| json!({ "sessionId": s, "userId": u, "inCall": f }))
        .collect::<Vec<_>>() })
}

pub(crate) fn message(from: &str, to: &str, kind: &str, payload: &Value) -> Value {
    let data = json!({ "from": from, "to": to, "type": kind, "roomType": "video",
                       "sid": "sid-bob", "payload": payload });
    json!({ "type": "message", "data": data.to_string() })
}

/// `v` (a message item) with the connection id `sid`.
pub(crate) fn resid(v: Value, sid: &str) -> Value {
    let mut data: Value = serde_json::from_str(v["data"].as_str().unwrap()).unwrap();
    data["sid"] = json!(sid);
    json!({ "type": "message", "data": data.to_string() })
}

pub(crate) fn offer_msg(from: &str, to: &str) -> Value {
    message(
        from,
        to,
        "offer",
        &json!({ "type": "offer", "sdp": "v=0 offer" }),
    )
}

pub(crate) fn answer_msg(from: &str, to: &str) -> Value {
    message(
        from,
        to,
        "answer",
        &json!({ "type": "answer", "sdp": "v=0 answer" }),
    )
}

pub(crate) fn cand_msg(from: &str, to: &str, line: &str) -> Value {
    message(
        from,
        to,
        "candidate",
        &json!({ "candidate": { "candidate": line, "sdpMLineIndex": 0, "sdpMid": "0" } }),
    )
}

pub(crate) const CAND: &str = "candidate:1 1 UDP 2130706431 192.0.2.7 50000 typ host";

/// A Talk that offers calls, with the answers every call needs. `pulls` are the answers of the
/// signaling long poll (the last one repeats); `rooms` the answers of the room list.
pub(crate) fn server(pulls: Vec<Resp>, rooms: Vec<Resp>) -> Mock {
    server_with(pulls, rooms, ocs("[]"), ocs("null"))
}

/// Like [`server`], with the answer of joining the call and of sending a signal.
pub(crate) fn server_with(pulls: Vec<Resp>, rooms: Vec<Resp>, join_call: Resp, send: Resp) -> Mock {
    let mock = Mock::http();
    fill(&mock, pulls, rooms, join_call, send);
    mock
}

pub(crate) fn fill(mock: &Mock, pulls: Vec<Resp>, rooms: Vec<Resp>, join_call: Resp, send: Resp) {
    mock.on("GET", CAPS, vec![caps(&FEATURES, true)]);
    mock.on("GET", ROOMS, rooms);
    mock.on(
        "GET",
        &path("settings"),
        vec![ocs(&json!({
            "signalingMode": "internal", "server": "",
            "stunservers": [{ "urls": ["stun:stun.example.invalid:3478"] }],
            "turnservers": [{ "urls": ["turn:turn.example.invalid:3478?transport=udp"],
                              "username": "1700000000:alice", "credential": "TURN-SECRET" }],
        })
        .to_string())],
    );
    mock.on(
        "GET",
        &format!("{ROOMS}/{T}"),
        vec![ocs(&room_json(T, 1, false, 0, 0).to_string())],
    );
    mock.on(
        "POST",
        &format!("{ROOMS}/{T}/participants/active"),
        vec![
            ocs(&json!({ "token": T, "sessionId": ME }).to_string())
                .header("Set-Cookie", "nc_session=abc123; Path=/; HttpOnly"),
        ],
    );
    mock.on("POST", &format!("{CALL}/{T}"), vec![join_call]);
    mock.on("GET", &format!("{CALL}/{T}"), vec![ocs("[]")]);
    mock.on("DELETE", &format!("{CALL}/{T}"), vec![ocs("[]")]);
    mock.on(
        "DELETE",
        &format!("{ROOMS}/{T}/participants/active"),
        vec![ocs("[]")],
    );
    mock.on("GET", &path(T), pulls);
    mock.on("POST", &path(T), vec![send]);
}

pub(crate) fn idle() -> Resp {
    pull(&json!([roster(&[(ME, "alice", 3)])])).delayed(Duration::from_millis(150))
}

pub(crate) struct Fx {
    pub(crate) mock: Mock,
    pub(crate) b: TalkBackend,
    pub(crate) me: AccountId,
    pub(crate) events: BoxStream<'static, Event>,
}

pub(crate) async fn start(mock: Mock) -> Fx {
    let (b, me) = signed_in(&mock);
    let events = b.events(&me).await.unwrap();
    Fx {
        mock,
        b,
        me,
        events,
    }
}

impl Fx {
    pub(crate) async fn call_event(&mut self, f: impl Fn(&CallEvent) -> bool) -> CallEvent {
        tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(e) = self.events.next().await {
                if let Event::Call(c) = e {
                    assert!(c.is_sane(), "{c:?}");
                    if f(&c) {
                        return c;
                    }
                }
            }
            panic!("the stream ended");
        })
        .await
        .expect("the call event did not arrive in time")
    }

    pub(crate) async fn call_events(&mut self, n: usize) -> Vec<CallEvent> {
        let mut v = Vec::new();
        while v.len() < n {
            v.push(self.call_event(|_| true).await);
        }
        v
    }

    /// What was sent through the signaling endpoint (the refused ones included).
    pub(crate) fn posts_to_signaling(&self) -> Vec<Value> {
        self.mock
            .requests_to(&path(T))
            .into_iter()
            .filter(|r| r.method == "POST")
            .map(|r| {
                let body = r.json();
                let list: Value = serde_json::from_str(body["messages"].as_str().unwrap()).unwrap();
                let m = &list[0];
                assert_eq!(m["ev"], "message");
                assert_eq!(m["sessionId"], ME);
                serde_json::from_str(m["fn"].as_str().unwrap()).unwrap()
            })
            .collect()
    }

    pub(crate) fn count(&self, method: &str, p: &str) -> usize {
        self.mock
            .requests_to(p)
            .iter()
            .filter(|r| r.method == method)
            .count()
    }
}

pub(crate) async fn until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..500 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what}");
}

pub(crate) fn conv() -> ConversationId {
    ConversationId(T.into())
}

pub(crate) fn call() -> CallId {
    CallId(T.into())
}

/// The empty room list: the stream runs and sees nothing.
pub(crate) fn no_rooms() -> Vec<Resp> {
    vec![ocs("[]")]
}

// ------------------------------------------------------------------ capabilities

#[tokio::test]
async fn the_abilities_follow_the_servers_talk_and_the_build() {
    let mock = server(vec![idle()], no_rooms());
    let (b, me) = signed_in(&mock);
    // Nothing is known before the server was asked.
    assert!(!b.capabilities().call_audio);
    b.conversations(&me, 5).await.unwrap();
    let c = b.capabilities();
    assert!(c.call_audio && !c.call_group);
    // One-to-one calls on Talk's own signaling can carry a second offer.
    assert!(c.call_reoffer);
    // The engine has video (VP8): a server with Talk's "video" feature gets video calls and
    // screen sharing.
    assert!(c.call_video && c.call_screen_share);
    // Never end to end: the server's media relay sees the media.
    assert_eq!(c.call_security, CallSecurity::TransportOnly);

    // A server whose administrator switched calls off, and one without the call features.
    for (features, enabled) in [(&FEATURES[..], false), (&["chat-v2", "audio"][..], true)] {
        let mock = Mock::http();
        mock.on("GET", CAPS, vec![caps(features, enabled)]);
        mock.on("GET", ROOMS, no_rooms());
        let (b, me) = signed_in(&mock);
        b.conversations(&me, 5).await.unwrap();
        let c = b.capabilities();
        assert!(!c.call_audio && !c.call_video && !c.call_group && !c.call_reoffer);
        assert_eq!(c.call_security, CallSecurity::None);
        let e = b
            .start_call(&me, &conv(), CallKind::Audio)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Unsupported);
        assert!(mock.requests_to(&format!("{CALL}/{T}")).is_empty());
    }
}

#[tokio::test]
async fn the_person_can_switch_calls_off() {
    let mock = server(vec![idle()], no_rooms());
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    assert!(b.capabilities().call_audio);
    let mut p = whinchat_protocol::PrivacySettings::default();
    p.disabled_features
        .insert(whinchat_protocol::privacy::feature::CALLS.into());
    b.set_privacy(&me, &p).await.unwrap();
    assert!(!b.capabilities().call_audio);
    assert_eq!(
        b.start_call(&me, &conv(), CallKind::Audio)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
}

#[tokio::test]
async fn the_ice_servers_come_from_the_server_and_are_named_in_the_data_sheet() {
    let mock = server(vec![idle()], no_rooms());
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    let ice = b.call_ice_servers(&me).await.unwrap();
    assert_eq!(ice.len(), 2);
    assert_eq!(ice[0].urls, ["stun:stun.example.invalid:3478"]);
    assert_eq!(ice[1].username.as_deref(), Some("1700000000:alice"));
    assert_eq!(ice[1].credential.as_deref(), Some("TURN-SECRET"));
    assert!(!format!("{ice:?}").contains("TURN-SECRET"));
    let flow = b
        .data_sheet()
        .flows
        .into_iter()
        .find(|f| f.feature == "calls")
        .unwrap();
    assert!(flow.optional);
    assert!(flow.hosts.iter().any(|h| h == "turn.example.invalid"));
    assert!(flow.hosts.iter().any(|h| h == "stun.example.invalid"));
    // The login is a time-limited credential: it appears in no log record of the traffic.
    let traffic = format!("{flow:?}");
    assert!(!traffic.contains("TURN-SECRET"));
}

// ------------------------------------------------------------------ outgoing

#[tokio::test]
async fn an_outgoing_call_runs_from_the_join_to_the_hangup() {
    let items = |v: Vec<Value>| pull(&Value::Array(v));
    let both = || roster(&[(ME, "alice", 3), (BOB, "bob", 3)]);
    let mock = server(
        vec![
            idle(),
            items(vec![both()]).delayed(Duration::from_millis(60)),
            items(vec![both()]).delayed(Duration::from_millis(100)),
        ],
        no_rooms(),
    );
    let mut fx = start(mock).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    let info =
        fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
            .await
            .unwrap();
    assert_eq!((info.id.0.as_str(), info.conversation.0.as_str()), (T, T));
    assert_eq!(info.peer, "Bob");
    assert!(!info.group && info.security == CallSecurity::TransportOnly);
    assert!(info.is_sane());
    // The offer travels with the invitation: it is made before the other side joined.
    // The media engine names its media sections at random (str0m), not "0".
    let mine = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:k7Q\r\n";
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Offer(mine.into()))
        .await
        .unwrap();
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Candidate(CAND.into()))
        .await
        .unwrap();
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Accepted
        }
    );
    until("both signals sent", || fx.posts_to_signaling().len() == 2).await;
    // The answer carries the connection id of the offer: the script learns it from there.
    let sid = fx.posts_to_signaling()[0]["sid"]
        .as_str()
        .unwrap()
        .to_string();
    fx.mock.routes_clear();
    fill(
        &fx.mock,
        vec![
            items(vec![
                resid(answer_msg(BOB, ME), &sid),
                resid(cand_msg(BOB, ME, CAND), &sid),
                resid(cand_msg(BOB, ME, ""), &sid),
                both(),
            ]),
            items(vec![both()]).delayed(Duration::from_millis(150)),
        ],
        no_rooms(),
        ocs("[]"),
        ocs("null"),
    );
    let got = fx.call_events(3).await;
    let sig = |s: CallSignal| CallEvent::Signal {
        call: call(),
        peer: String::new(),
        signal: s,
    };
    assert_eq!(got[0], sig(CallSignal::Answer("v=0 answer".into())));
    assert_eq!(got[1], sig(CallSignal::Candidate(CAND.into())));
    assert_eq!(got[2], sig(CallSignal::EndOfCandidates));

    let sent = fx.posts_to_signaling();
    assert_eq!(sent[0]["type"], "offer");
    assert_eq!(sent[0]["to"], BOB);
    assert_eq!(sent[0]["roomType"], "video");
    assert_eq!(sent[0]["payload"]["sdp"], mine);
    assert_eq!(sent[1]["type"], "candidate");
    assert_eq!(sent[1]["payload"]["candidate"]["candidate"], CAND);
    // The candidate names the media section of our offer: a browser refuses one whose `sdpMid`
    // is not in the session ("Error processing ICE candidate").
    assert_eq!(sent[1]["payload"]["candidate"]["sdpMid"], "k7Q");
    // One connection: the same sid for everything, which the other side's messages carried too.
    assert_eq!(sent[0]["sid"], sent[1]["sid"]);

    // A second offer on the running call (an ICE restart) goes to the same peer with the same
    // connection id: the other side takes it as a renegotiation.
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Offer("v=0 again".into()))
        .await
        .unwrap();
    until("the second offer went out", || {
        fx.posts_to_signaling().len() == 3
    })
    .await;
    let again = &fx.posts_to_signaling()[2];
    assert_eq!(again["type"], "offer");
    assert_eq!(again["to"], BOB);
    assert_eq!(again["payload"]["sdp"], "v=0 again");
    assert_eq!(again["sid"], sent[0]["sid"]);

    fx.b.hangup(&fx.me, &call()).await.unwrap();
    assert_eq!(fx.count("DELETE", &format!("{CALL}/{T}")), 1);
    assert_eq!(
        fx.count("DELETE", &format!("{ROOMS}/{T}/participants/active")),
        1
    );

    // The order of the calls to the server, and the flags of the join (in call, audio).
    let order: Vec<String> = fx
        .mock
        .requests()
        .iter()
        .filter(|r| r.path.contains(T))
        .map(|r| {
            format!(
                "{} {}",
                r.method,
                r.path.trim_start_matches("/ocs/v2.php/apps/spreed/api/")
            )
        })
        .collect();
    let first = |needle: &str| order.iter().position(|o| o == needle).unwrap();
    assert!(
        first(&format!("GET v4/room/{T}"))
            < first(&format!("POST v4/room/{T}/participants/active"))
    );
    assert!(
        first(&format!("POST v4/room/{T}/participants/active"))
            < first(&format!("POST v4/call/{T}"))
    );
    assert!(first(&format!("POST v4/call/{T}")) < first(&format!("POST v3/signaling/{T}")));
    assert!(first(&format!("POST v3/signaling/{T}")) < first(&format!("DELETE v4/call/{T}")));
    assert!(
        first(&format!("DELETE v4/call/{T}"))
            < first(&format!("DELETE v4/room/{T}/participants/active"))
    );
    let join = &fx.mock.requests_to(&format!("{CALL}/{T}"))[0];
    assert_eq!(join.json()["flags"], 3);
    // The session cookie the server set when the conversation was joined goes with the call API.
    assert_eq!(join.header("cookie"), Some("nc_session=abc123"));
    let pulled = &fx.mock.requests_to(&path(T))[0];
    assert_eq!(pulled.header("cookie"), Some("nc_session=abc123"));
    // After the hangup the slot is free and nothing more is sent.
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::EndOfCandidates)
        .await
        .unwrap_err();
}

/// Glare with the Talk web UI: it offers on a connection of its own when it joins the call, ends
/// that one when our offer comes and answers ours under our sid. The caller keeps its sid: the
/// other side's offer and what belongs to it are dropped, its answer to ours comes through.
#[tokio::test]
async fn the_callers_connection_survives_an_offer_of_the_other_side() {
    let items = |v: Vec<Value>| pull(&Value::Array(v));
    let both = || roster(&[(ME, "alice", 3), (BOB, "bob", 3)]);
    let mock = server(
        vec![
            idle(),
            items(vec![both()]).delayed(Duration::from_millis(60)),
        ],
        no_rooms(),
    );
    let mut fx = start(mock).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Offer("v=0 mine".into()))
        .await
        .unwrap();
    fx.call_event(|c| matches!(c, CallEvent::Remote { .. }))
        .await;
    until("the offer went out", || fx.posts_to_signaling().len() == 1).await;
    let sid = fx.posts_to_signaling()[0]["sid"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(sid, "sid-bob");
    fx.mock.routes_clear();
    fill(
        &fx.mock,
        vec![
            items(vec![
                // The other side's own connection ("sid-bob"), then its answer to ours.
                offer_msg(BOB, ME),
                cand_msg(BOB, ME, "candidate:9 1 UDP 1 192.0.2.9 9 typ host"),
                resid(answer_msg(BOB, ME), &sid),
                resid(cand_msg(BOB, ME, CAND), &sid),
                both(),
            ]),
            items(vec![both()]).delayed(Duration::from_millis(150)),
        ],
        no_rooms(),
        ocs("[]"),
        ocs("null"),
    );
    let sig = |s: CallSignal| CallEvent::Signal {
        call: call(),
        peer: String::new(),
        signal: s,
    };
    assert_eq!(
        fx.call_events(2).await,
        [
            sig(CallSignal::Answer("v=0 answer".into())),
            sig(CallSignal::Candidate(CAND.into()))
        ]
    );
    // What we send next stays on our connection.
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Candidate(CAND.into()))
        .await
        .unwrap();
    until("the candidate went out", || {
        fx.posts_to_signaling().len() == 2
    })
    .await;
    assert_eq!(fx.posts_to_signaling()[1]["sid"], sid.as_str());
    fx.b.hangup(&fx.me, &call()).await.unwrap();
}

#[tokio::test]
async fn video_is_refused_where_the_server_has_no_video() {
    let mock = Mock::http();
    let no_video: Vec<&str> = FEATURES.iter().copied().filter(|f| *f != "video").collect();
    mock.on("GET", CAPS, vec![caps(&no_video, true)]);
    mock.on("GET", ROOMS, no_rooms());
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    let c = b.capabilities();
    assert!(c.call_audio && !c.call_video && !c.call_screen_share);
    let e = b
        .start_call(&me, &conv(), CallKind::Video)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    assert!(mock.requests_to(&format!("{CALL}/{T}")).is_empty());
}

#[tokio::test]
async fn a_second_call_is_busy_and_a_ring_during_a_call_is_not_announced() {
    let busy_room = json!([room_json("other567", 1, true, 3, 0)]);
    let mock = server(vec![idle()], vec![ocs("[]"), ocs(&busy_room.to_string())]);
    let mut fx = start(mock).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    let e =
        fx.b.start_call(&fx.me, &ConversationId("other567".into()), CallKind::Audio)
            .await
            .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Conflict);
    // The other room's call starts while this one runs: nobody is asked.
    tokio::time::sleep(Duration::from_millis(500)).await;
    for _ in 0..30 {
        if let Ok(Some(Event::Call(CallEvent::Incoming(i)))) =
            tokio::time::timeout(Duration::from_millis(30), fx.events.next()).await
        {
            panic!("rang during a call: {i:?}");
        }
    }
    // Once the call is over a new one can start.
    fx.b.hangup(&fx.me, &call()).await.unwrap();
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_call_nobody_joins_times_out_and_leaves() {
    let mock = server(vec![idle()], no_rooms());
    let mut fx = start(mock).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    let e = fx.call_event(|_| true).await;
    assert_eq!(
        e,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::TimedOut
        }
    );
    until("left", || fx.count("DELETE", &format!("{CALL}/{T}")) == 1).await;
    // The slot is free again.
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_other_side_leaving_ends_the_call() {
    let both = roster(&[(ME, "alice", 3), (BOB, "bob", 3)]);
    let gone = roster(&[(ME, "alice", 3), (BOB, "bob", 0)]);
    let mock = server(
        vec![
            pull(&json!([both])).delayed(Duration::from_millis(80)),
            pull(&json!([gone])),
        ],
        no_rooms(),
    );
    let mut fx = start(mock).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Accepted
        }
    );
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Hangup
        }
    );
    until("left", || {
        fx.count("DELETE", &format!("{CALL}/{T}")) == 1
            && fx.count("DELETE", &format!("{ROOMS}/{T}/participants/active")) == 1
    })
    .await;
}

// ------------------------------------------------------------------ incoming

#[tokio::test]
async fn an_incoming_call_rings_is_answered_and_ends_when_the_caller_leaves() {
    let quiet = json!([room_json(T, 1, false, 0, 0)]);
    let ringing = json!([room_json(T, 1, true, 3, 0)]);
    let answered = json!([room_json(T, 1, true, 3, 3)]);
    let mock = server(
        vec![
            // Before the answer nothing is pulled; after it the caller's offer waits.
            pull(&json!([roster(&[(ME, "alice", 3), (BOB, "bob", 3)])]))
                .delayed(Duration::from_millis(100)),
            pull(&json!([
                offer_msg(BOB, ME),
                cand_msg(BOB, ME, CAND),
                roster(&[(ME, "alice", 3), (BOB, "bob", 3)])
            ])),
            pull(&json!([roster(&[(ME, "alice", 3), (BOB, "bob", 3)])]))
                .delayed(Duration::from_millis(120)),
            pull(&json!([roster(&[(ME, "alice", 3), (BOB, "bob", 0)])])),
        ],
        vec![
            ocs(&quiet.to_string()),
            ocs(&ringing.to_string()),
            ocs(&answered.to_string()),
        ],
    );
    let mut fx = start(mock).await;
    let ring = fx.call_event(|c| matches!(c, CallEvent::Incoming(_))).await;
    let CallEvent::Incoming(info) = ring else {
        unreachable!()
    };
    assert_eq!((info.id.0.as_str(), info.peer.as_str()), (T, "Bob"));
    assert_eq!(info.kind, CallKind::Audio);
    assert_eq!(info.direction, whinchat_protocol::CallDirection::Incoming);
    assert!(!info.group && info.security == CallSecurity::TransportOnly);
    // Nothing was joined while it rang.
    assert_eq!(fx.count("POST", &format!("{CALL}/{T}")), 0);

    fx.b.accept_call(&fx.me, &call(), CallKind::Audio)
        .await
        .unwrap();
    assert_eq!(fx.count("POST", &format!("{CALL}/{T}")), 1);
    let sig = |s: CallSignal| CallEvent::Signal {
        call: call(),
        peer: String::new(),
        signal: s,
    };
    assert_eq!(
        fx.call_event(|c| matches!(c, CallEvent::Signal { .. }))
            .await,
        sig(CallSignal::Offer("v=0 offer".into()))
    );
    assert_eq!(
        fx.call_event(|c| matches!(c, CallEvent::Signal { .. }))
            .await,
        sig(CallSignal::Candidate(CAND.into()))
    );
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Answer("v=0 mine".into()))
        .await
        .unwrap();
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::EndOfCandidates)
        .await
        .unwrap();
    until("answer sent", || fx.posts_to_signaling().len() == 2).await;
    let sent = fx.posts_to_signaling();
    assert_eq!(
        (sent[0]["type"].as_str(), sent[0]["to"].as_str()),
        (Some("answer"), Some(BOB))
    );
    // The answer carries the sid of the offer.
    assert_eq!(sent[0]["sid"], "sid-bob");
    assert_eq!(sent[1]["payload"]["candidate"]["candidate"], "");
    assert_eq!(
        fx.call_event(|c| matches!(c, CallEvent::Remote { .. }))
            .await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Hangup
        }
    );
    until("left", || fx.count("DELETE", &format!("{CALL}/{T}")) == 1).await;
}

#[tokio::test]
async fn a_call_that_ends_before_it_is_answered_is_missed() {
    let ringing = json!([room_json(T, 1, true, 3, 0)]);
    let mock = server(
        vec![idle()],
        vec![
            ocs(&json!([room_json(T, 1, false, 0, 0)]).to_string()),
            ocs(&ringing.to_string()),
            ocs(&json!([room_json(T, 1, false, 0, 0)]).to_string()),
        ],
    );
    let mut fx = start(mock).await;
    fx.call_event(|c| matches!(c, CallEvent::Incoming(_))).await;
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Hangup
        }
    );
    // It cannot be answered any more.
    let e =
        fx.b.accept_call(&fx.me, &call(), CallKind::Audio)
            .await
            .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
    assert_eq!(fx.count("POST", &format!("{CALL}/{T}")), 0);
}

#[tokio::test]
async fn a_declined_call_does_not_ring_again_but_the_next_one_does() {
    let q = || ocs(&json!([room_json(T, 1, false, 0, 0)]).to_string());
    let r = || ocs(&json!([room_json(T, 1, true, 3, 0)]).to_string());
    let mock = server(vec![idle()], vec![q(), r(), r(), r(), q(), r()]);
    let mut fx = start(mock).await;
    let CallEvent::Incoming(_) = fx.call_event(|c| matches!(c, CallEvent::Incoming(_))).await
    else {
        unreachable!()
    };
    fx.b.decline_call(&fx.me, &call()).await.unwrap();
    // Nothing was sent to the server for it: Talk has no refusal.
    assert_eq!(fx.count("POST", &format!("{CALL}/{T}")), 0);
    assert_eq!(fx.count("DELETE", &format!("{CALL}/{T}")), 0);
    // Several refreshes still see the same call: no second ring. The next call there rings.
    let again = fx.call_event(|c| matches!(c, CallEvent::Incoming(_))).await;
    assert!(matches!(again, CallEvent::Incoming(_)));
    assert!(fx.count("GET", ROOMS) >= 5);
}

#[tokio::test]
async fn rooms_that_cannot_ring_do_not_ring() {
    let mut off = room_json("muted123", 1, true, 3, 0);
    off["notificationCalls"] = json!(0);
    let group = room_json("group123", 2, true, 3, 0);
    let note = room_json("note1234", 6, true, 3, 0);
    let ok = room_json("good1234", 1, true, 7, 0);
    let before = json!([
        room_json("muted123", 1, false, 0, 0),
        room_json("group123", 2, false, 0, 0),
        room_json("note1234", 6, false, 0, 0),
        room_json("good1234", 1, false, 0, 0)
    ]);
    let mock = server(
        vec![idle()],
        vec![
            ocs(&before.to_string()),
            ocs(&json!([off, group, note, ok]).to_string()),
        ],
    );
    let mut fx = start(mock).await;
    // Only the one-to-one room with notifications on rings (group calls need a signaling
    // server); its call carries video.
    let CallEvent::Incoming(i) = fx.call_event(|c| matches!(c, CallEvent::Incoming(_))).await
    else {
        unreachable!()
    };
    assert_eq!(i.id.0, "good1234");
    assert_eq!(i.kind, CallKind::Video);
}

#[tokio::test]
async fn a_call_already_running_when_the_stream_starts_does_not_ring() {
    let ringing = ocs(&json!([room_json(T, 1, true, 3, 0)]).to_string());
    let mut fx = start(server(vec![idle()], vec![ringing])).await;
    for _ in 0..20 {
        if let Ok(Some(Event::Call(c))) =
            tokio::time::timeout(Duration::from_millis(30), fx.events.next()).await
        {
            panic!("{c:?}");
        }
    }
    assert!(fx.count("GET", ROOMS) >= 2);
}

// ------------------------------------------------------------------ failures

#[tokio::test]
async fn a_failing_join_leaves_the_session_and_says_why() {
    for (status, kind) in [
        (403, ErrorKind::PermissionDenied),
        (412, ErrorKind::InvalidInput),
        (404, ErrorKind::NotFound),
    ] {
        let mock = server_with(vec![idle()], no_rooms(), resp(status, "{}"), ocs("null"));
        let (b, me) = signed_in(&mock);
        b.conversations(&me, 5).await.unwrap();
        let e = b
            .start_call(&me, &conv(), CallKind::Audio)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), kind, "status {status}");
        assert_eq!(
            mock.requests_to(&format!("{ROOMS}/{T}/participants/active"))
                .iter()
                .filter(|r| r.method == "DELETE")
                .count(),
            1
        );
        // The slot is free: the failure did not leave a half call behind.
        let e = b
            .start_call(&me, &conv(), CallKind::Audio)
            .await
            .unwrap_err();
        assert_ne!(e.kind(), ErrorKind::Conflict);
    }
}

#[tokio::test]
async fn a_pull_that_fails_is_retried_and_a_dead_session_ends_the_call() {
    // Two failures in a row (the limit is three), then the answer: the call goes on.
    let ok = pull(&json!([roster(&[(ME, "alice", 3), (BOB, "bob", 3)])]));
    let mock = server(
        vec![
            resp(502, "{}"),
            resp(500, "{}"),
            ok,
            pull(&json!([answer_msg(BOB, ME)])),
        ],
        no_rooms(),
    );
    let mut fx = start(mock).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Accepted
        }
    );
    assert!(matches!(
        fx.call_event(|c| matches!(c, CallEvent::Signal { .. }))
            .await,
        CallEvent::Signal {
            signal: CallSignal::Answer(_),
            ..
        }
    ));
    assert!(fx.count("GET", &path(T)) >= 4);
    fx.b.hangup(&fx.me, &call()).await.unwrap();

    // Three failures in a row end it.
    let mock = server(vec![resp(500, "{}")], no_rooms());
    let mut fx = start(mock).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Failed(CallError::Signaling)
        }
    );
    until("left", || fx.count("DELETE", &format!("{CALL}/{T}")) == 1).await;

    // A session the server dropped (409: the account joined elsewhere) ends it at once.
    for status in [409, 404, 403] {
        let mock = server(vec![resp(status, "{}")], no_rooms());
        let mut fx = start(mock).await;
        fx.b.conversations(&fx.me, 5).await.unwrap();
        fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
            .await
            .unwrap();
        assert_eq!(
            fx.call_event(|_| true).await,
            CallEvent::Remote {
                call: call(),
                event: RemoteEvent::Failed(CallError::Signaling)
            }
        );
        assert_eq!(fx.count("GET", &path(T)), 1, "status {status}");
    }
}

#[tokio::test]
async fn a_signal_the_server_refuses_ends_the_call_as_failed() {
    let both = pull(&json!([roster(&[(ME, "alice", 3), (BOB, "bob", 3)])]));
    let mock = server_with(vec![both], no_rooms(), ocs("[]"), resp(500, "{}"));
    let mut fx = start(mock).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Offer("v=0".into()))
        .await
        .unwrap();
    assert_eq!(
        fx.call_event(|c| matches!(
            c,
            CallEvent::Remote {
                event: RemoteEvent::Failed(_),
                ..
            }
        ))
        .await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Failed(CallError::Signaling)
        }
    );
    // Sent twice (one retry), then the call ends.
    assert_eq!(
        fx.mock
            .requests_to(&path(T))
            .iter()
            .filter(|r| r.method == "POST")
            .count(),
        2
    );
    until("left", || fx.count("DELETE", &format!("{CALL}/{T}")) == 1).await;
}

#[tokio::test]
async fn hostile_signaling_messages_are_dropped() {
    let both = roster(&[(ME, "alice", 3), (BOB, "bob", 3), ("S-CAROL", "carol", 0)]);
    let huge = message(
        BOB,
        ME,
        "offer",
        &json!({ "type": "offer", "sdp": "x".repeat(whinchat_protocol::calls::MAX_SIGNAL_BYTES + 1) }),
    );
    let mut stranger = answer_msg("S-MALLORY", ME);
    stranger["data"] = json!(stranger["data"].as_str().unwrap());
    let items = json!([
        both,
        // From a session that is not in the call; for somebody else; too large; not JSON;
        // another connection's sid; the wrong shape; a screen; a type nobody knows.
        stranger,
        answer_msg("S-CAROL", ME),
        answer_msg(BOB, "S-SOMEBODY-ELSE"),
        huge,
        json!({ "type": "message", "data": "{not json" }),
        json!({ "type": "message", "data": [1, 2, 3] }),
        json!({ "type": "message", "data": null }),
        json!({ "type": "message" }),
        message(BOB, ME, "offer", &json!({})),
        json!({ "type": "message", "data": json!({ "from": BOB, "to": ME, "type": "answer",
            "roomType": "screen", "sid": "s", "payload": { "sdp": "v=0" } }).to_string() }),
        message(BOB, ME, "surprise", &json!({ "x": 1 })),
        json!({ "type": 7, "data": 8 }),
        // The good one, last: it must still come through.
        message(
            BOB,
            ME,
            "answer",
            &json!({ "type": "answer", "sdp": "v=0 good" })
        ),
        // The same connection's sid is kept: a stale sid is dropped.
        json!({ "type": "message", "data": json!({ "from": BOB, "to": ME, "type": "candidate",
            "roomType": "video", "sid": "stale", "payload": { "candidate": { "candidate": CAND } } }).to_string() }),
    ]);
    let mock = server(
        vec![
            pull(&items),
            pull(&json!([roster(&[(ME, "alice", 3), (BOB, "bob", 3)])]))
                .delayed(Duration::from_millis(300)),
        ],
        no_rooms(),
    );
    let mut fx = start(mock).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    let got = fx.call_events(2).await;
    assert_eq!(
        got[0],
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Accepted
        }
    );
    assert_eq!(
        got[1],
        CallEvent::Signal {
            call: call(),
            peer: String::new(),
            signal: CallSignal::Answer("v=0 good".into())
        }
    );
    // Nothing else came through.
    for _ in 0..20 {
        if let Ok(Some(Event::Call(c))) =
            tokio::time::timeout(Duration::from_millis(30), fx.events.next()).await
        {
            panic!("{c:?}");
        }
    }
}

#[tokio::test]
async fn a_disinvite_ends_the_call_and_unknown_calls_are_not_found() {
    let mock = server(vec![pull(&json!([{ "type": "disinvite" }]))], no_rooms());
    let mut fx = start(mock).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Hangup
        }
    );
    until("left", || fx.count("DELETE", &format!("{CALL}/{T}")) == 1).await;
    let nope = CallId("nothing99".into());
    assert_eq!(
        fx.b.send_call_signal(&fx.me, &nope, "", &CallSignal::EndOfCandidates)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    // Hanging up and declining what does not exist is not an error.
    fx.b.hangup(&fx.me, &nope).await.unwrap();
    fx.b.decline_call(&fx.me, &nope).await.unwrap();
    // A path that is not a room token never reaches the server.
    let e =
        fx.b.accept_call(&fx.me, &CallId("../../x".into()), CallKind::Audio)
            .await
            .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
    let e =
        fx.b.start_call(&fx.me, &ConversationId("a/b".into()), CallKind::Audio)
            .await
            .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
}

#[tokio::test]
async fn an_oversized_signal_is_refused_before_it_is_queued() {
    let mock = server(vec![idle()], no_rooms());
    let (b, me) = signed_in(&mock);
    let _s = b.events(&me).await.unwrap();
    b.conversations(&me, 5).await.unwrap();
    b.start_call(&me, &conv(), CallKind::Audio).await.unwrap();
    let big = "x".repeat(whinchat_protocol::calls::MAX_SIGNAL_BYTES + 1);
    let e = b
        .send_call_signal(&me, &call(), "", &CallSignal::Offer(big))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
}

#[tokio::test]
async fn group_calls_are_not_offered_without_a_signaling_server() {
    let mock = server(vec![idle()], no_rooms());
    mock.on(
        "GET",
        &format!("{ROOMS}/grp12345"),
        vec![ocs(&room_json("grp12345", 2, false, 0, 0).to_string())],
    );
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    let e = b
        .start_call(&me, &ConversationId("grp12345".into()), CallKind::Audio)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    assert!(
        mock.requests_to("/ocs/v2.php/apps/spreed/api/v4/room/grp12345/participants/active")
            .is_empty()
    );
}
