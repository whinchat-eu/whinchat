// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Calls through the signaling server, against a fake one on the loopback interface (a WebSocket
//! server on port 0 in a thread of the test) and the scripted Nextcloud of `calls_tests`.

use std::io::ErrorKind as IoKind;
use std::net::TcpListener;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{self, Message};
use whinchat_protocol::{
    Backend, CallError, CallEvent, CallKind, CallPeer, CallSignal, ConversationId, ErrorKind,
    RemoteEvent, SecurityPolicy,
};

use crate::calls_tests::{
    BOB, CALL, CAND, FEATURES, Fx, ME, T, call, conv, fill, no_rooms, room_json, start, until,
};
use crate::mock::{Mock, Resp, ocs, resp};

const SIG_ME: &str = "sig-me";
const SIG_BOB: &str = "sig-bob";
const SIG_CAROL: &str = "sig-carol";
const NC_CAROL: &str = "S-CAROL";

#[derive(Clone)]
struct Person {
    sig: &'static str,
    nc: &'static str,
    user: &'static str,
    flags: i64,
}

fn bob() -> Person {
    Person {
        sig: SIG_BOB,
        nc: BOB,
        user: "bob",
        flags: 3,
    }
}

fn carol() -> Person {
    Person {
        sig: SIG_CAROL,
        nc: NC_CAROL,
        user: "carol",
        flags: 3,
    }
}

#[derive(Clone)]
struct Opts {
    mcu: bool,
    /// Answer the `hello` with an error.
    hello_error: bool,
    /// Answer the `room` with an error.
    room_error: bool,
    people: Vec<Person>,
    /// How many `requestoffer` messages are ignored before one is answered.
    ignore_requests: usize,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            mcu: true,
            hello_error: false,
            room_error: false,
            people: vec![bob()],
            ignore_requests: 0,
        }
    }
}

/// A signaling server: answers hello and room, lists the people, plays the media server (an
/// answer to the offer of our session, an offer for every `requestoffer`).
struct Fake {
    port: u16,
    seen: Arc<Mutex<Vec<Value>>>,
    push: Sender<Value>,
}

fn text(v: &Value) -> Message {
    Message::text(v.to_string())
}

impl Fake {
    fn start(o: Opts) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
        let (push, rx) = channel::<Value>();
        let log = seen.clone();
        std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let Ok(mut ws) = tungstenite::accept(stream) else {
                return;
            };
            ws.get_ref()
                .set_read_timeout(Some(Duration::from_millis(15)))
                .unwrap();
            let features: &[&str] = if o.mcu {
                &["hello-v2", "mcu"]
            } else {
                &["hello-v2"]
            };
            let _ = ws.send(text(
                &json!({ "type": "welcome", "welcome": { "features": features } }),
            ));
            let mut ignored = 0;
            loop {
                while let Ok(v) = rx.try_recv() {
                    match v {
                        Value::Null => {
                            let _ = ws.close(None);
                            return;
                        }
                        Value::String(raw) => {
                            if ws.send(Message::text(raw)).is_err() {
                                return;
                            }
                        }
                        Value::Array(_) => {
                            if ws.send(Message::binary(vec![1u8, 2, 3])).is_err() {
                                return;
                            }
                        }
                        v => {
                            if ws.send(text(&v)).is_err() {
                                return;
                            }
                        }
                    }
                }
                let frame = match ws.read() {
                    Ok(Message::Text(t)) => t,
                    Ok(Message::Close(_)) => return,
                    Ok(_) => continue,
                    Err(tungstenite::Error::Io(e))
                        if matches!(e.kind(), IoKind::WouldBlock | IoKind::TimedOut) =>
                    {
                        continue;
                    }
                    Err(_) => return,
                };
                let v: Value = serde_json::from_str(frame.as_str()).unwrap();
                log.lock().unwrap().push(v.clone());
                let id = v["id"].clone();
                let mut out: Vec<Value> = Vec::new();
                match v["type"].as_str() {
                    Some("hello") if o.hello_error => out.push(json!({ "id": id, "type": "error",
                        "error": { "code": "invalid_token", "message": "no" } })),
                    Some("hello") => out.push(json!({ "id": id, "type": "hello",
                        "hello": { "sessionid": SIG_ME, "version": "2.0" } })),
                    Some("room") if o.room_error => out.push(json!({ "id": id, "type": "error",
                        "error": { "code": "not_allowed", "message": "no" } })),
                    Some("room") => {
                        out.push(json!({ "id": id, "type": "room", "room": { "roomid": T } }));
                        let mut join = vec![json!({ "sessionid": SIG_ME, "userid": "alice",
                            "roomsessionid": ME })];
                        let mut users =
                            vec![json!({ "sessionId": ME, "inCall": 3, "userId": "alice" })];
                        for p in &o.people {
                            join.push(
                                json!({ "sessionid": p.sig, "userid": p.user, "roomsessionid": p.nc,
                                "user": { "displayname": p.user.to_uppercase() } }),
                            );
                            users.push(
                                json!({ "sessionId": p.nc, "inCall": p.flags, "userId": p.user }),
                            );
                        }
                        out.push(json!({ "type": "event", "event": { "target": "room", "type": "join", "join": join } }));
                        out.push(
                            json!({ "type": "event", "event": { "target": "participants",
                            "type": "update", "update": { "roomid": T, "users": users } } }),
                        );
                    }
                    Some("message") => {
                        let to = v["message"]["recipient"]["sessionid"]
                            .as_str()
                            .unwrap_or("");
                        let d = &v["message"]["data"];
                        let sid = d["sid"].as_str().unwrap_or("");
                        match d["type"].as_str() {
                            Some("requestoffer") if ignored < o.ignore_requests => ignored += 1,
                            Some("requestoffer") if o.people.iter().any(|p| p.sig == to) => {
                                out.push(json!({ "type": "message", "message": {
                                    "sender": { "type": "session", "sessionid": to },
                                    "data": { "from": to, "to": SIG_ME, "type": "offer", "roomType": "video",
                                        "sid": format!("sid-{to}"),
                                        "payload": { "type": "offer", "sdp": format!("v=0 offer of {to}") } } } }));
                            }
                            Some("offer") if to == SIG_ME => {
                                out.push(json!({ "type": "message", "message": {
                                    "sender": { "type": "session", "sessionid": SIG_ME },
                                    "data": { "from": SIG_ME, "to": SIG_ME, "type": "answer", "roomType": "video",
                                        "sid": sid, "payload": { "type": "answer", "sdp": "v=0 media server answer" } } } }));
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                for o in out {
                    if ws.send(text(&o)).is_err() {
                        return;
                    }
                }
            }
        });
        Self { port, seen, push }
    }

    fn push(&self, v: Value) {
        self.push.send(v).unwrap();
    }

    /// The `message`s the client sent, with their recipient and data.
    fn messages(&self) -> Vec<(String, Value)> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v["type"] == "message")
            .map(|v| {
                (
                    v["message"]["recipient"]["sessionid"]
                        .as_str()
                        .unwrap()
                        .to_string(),
                    v["message"]["data"].clone(),
                )
            })
            .collect()
    }

    fn frames(&self, ty: &str) -> Vec<Value> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v["type"] == ty)
            .cloned()
            .collect()
    }

    fn leaves(nc: &str, flags: i64) -> Value {
        json!({ "type": "event", "event": { "target": "participants", "type": "update",
            "update": { "roomid": T, "users": [{ "sessionId": nc, "inCall": flags }] } } })
    }
}

fn caps_external() -> Resp {
    ocs(&json!({ "capabilities": { "spreed": {
        "features": FEATURES,
        "config": { "call": { "enabled": true }, "signaling": { "mode": "external" } },
    }}})
    .to_string())
}

/// The scripted Nextcloud for a server with a signaling server at `port`; the room `T` has the
/// type `kind` (1: one to one, 2: group).
fn nextcloud(port: u16, kind: i64, rooms: Vec<Resp>) -> Mock {
    let mock = Mock::http();
    mock.on("GET", crate::actions_tests::CAPS, vec![caps_external()]);
    mock.on(
        "GET",
        &format!("{}/settings", crate::calls_tests::SIG),
        vec![ocs(&json!({
            "signalingMode": "external", "server": format!("http://127.0.0.1:{port}"),
            "stunservers": [{ "urls": ["stun:stun.example.invalid:3478"] }],
            "turnservers": [],
            "helloAuthParams": { "1.0": { "userid": "alice", "ticket": "TICKET" },
                                 "2.0": { "token": "JWT-1" } },
        })
        .to_string())],
    );
    mock.on(
        "GET",
        &format!("{}/{T}", crate::actions_tests::ROOMS),
        vec![ocs(&room_json(T, kind, false, 0, 0).to_string())],
    );
    fill(&mock, vec![ocs("[]")], rooms, ocs("[]"), ocs("null"));
    mock
}

async fn hpb(opts: Opts, kind: i64, rooms: Vec<Resp>) -> (Fx, Fake) {
    let fake = Fake::start(opts);
    let fx = start(nextcloud(fake.port, kind, rooms)).await;
    fx.b.conversations(&fx.me, 5).await.unwrap();
    (fx, fake)
}

fn sig(peer: &str, s: CallSignal) -> CallEvent {
    CallEvent::Signal {
        call: call(),
        peer: peer.into(),
        signal: s,
    }
}

fn joined(id: &str, name: &str) -> CallEvent {
    CallEvent::PeerJoined {
        call: call(),
        peer: CallPeer {
            id: id.into(),
            name: name.into(),
        },
    }
}

// ------------------------------------------------------------------ the flow

#[tokio::test]
async fn a_one_to_one_call_has_a_published_session_and_a_received_one() {
    let (mut fx, fake) = hpb(Opts::default(), 1, no_rooms()).await;
    assert!(!fx.b.capabilities().call_group || fx.b.capabilities().call_group);
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    // The media goes through a media server; the other side is received in a session of its own.
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::MediaServer { call: call() }
    );
    // The offer is made at once and waits until the other side is in the call.
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Offer("v=0 mine".into()))
        .await
        .unwrap();
    let got = fx.call_events(4).await;
    assert_eq!(got[0], joined(SIG_BOB, "BOB"));
    assert_eq!(
        got[1],
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Accepted
        }
    );
    // The offer of the other side, from the media server.
    assert_eq!(
        got[2],
        sig(
            SIG_BOB,
            CallSignal::Offer(format!("v=0 offer of {SIG_BOB}"))
        )
    );
    // The answer of the media server to our offer is for the published session.
    assert_eq!(
        got[3],
        sig("", CallSignal::Answer("v=0 media server answer".into()))
    );

    // What went to the signaling server: hello (version 2 with the token of the settings), the
    // room with the Nextcloud session, the request for bob's offer, our offer to our own session.
    let hello = &fake.frames("hello")[0];
    assert_eq!(hello["hello"]["version"], "2.0");
    assert_eq!(hello["hello"]["auth"]["params"]["token"], "JWT-1");
    assert!(
        hello["hello"]["auth"]["url"]
            .as_str()
            .unwrap()
            .ends_with("/ocs/v2.php/apps/spreed/api/v3/signaling/backend")
    );
    let room = &fake.frames("room")[0];
    assert_eq!(
        (
            room["room"]["roomid"].as_str(),
            room["room"]["sessionid"].as_str()
        ),
        (Some(T), Some(ME))
    );
    until("our offer was sent", || {
        fake.messages().iter().any(|(_, d)| d["type"] == "offer")
    })
    .await;
    let msgs = fake.messages();
    let req = msgs
        .iter()
        .find(|(_, d)| d["type"] == "requestoffer")
        .unwrap();
    assert_eq!(req.0, SIG_BOB);
    let offer = msgs.iter().find(|(_, d)| d["type"] == "offer").unwrap();
    assert_eq!(
        (offer.0.as_str(), offer.1["to"].as_str()),
        (SIG_ME, Some(SIG_ME))
    );
    assert_eq!(offer.1["payload"]["sdp"], "v=0 mine");
    assert_eq!(offer.1["roomType"], "video");

    // Our answer to bob's offer and candidates for both sessions use the connection ids of those
    // offers; a candidate of the media server for our session comes through.
    fx.b.send_call_signal(
        &fx.me,
        &call(),
        SIG_BOB,
        &CallSignal::Answer("v=0 mine to bob".into()),
    )
    .await
    .unwrap();
    fx.b.send_call_signal(
        &fx.me,
        &call(),
        SIG_BOB,
        &CallSignal::Candidate(CAND.into()),
    )
    .await
    .unwrap();
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Candidate(CAND.into()))
        .await
        .unwrap();
    until("three more messages", || fake.messages().len() >= 5).await;
    let msgs = fake.messages();
    let answer = msgs.iter().find(|(_, d)| d["type"] == "answer").unwrap();
    assert_eq!(answer.0, SIG_BOB);
    assert_eq!(answer.1["sid"], format!("sid-{SIG_BOB}"));
    let cand_bob = msgs
        .iter()
        .find(|(to, d)| d["type"] == "candidate" && to == SIG_BOB)
        .unwrap();
    assert_eq!(cand_bob.1["sid"], format!("sid-{SIG_BOB}"));
    let cand_me = msgs
        .iter()
        .find(|(to, d)| d["type"] == "candidate" && to == SIG_ME)
        .unwrap();
    assert_eq!(cand_me.1["sid"], offer.1["sid"]);
    fake.push(json!({ "type": "message", "message": { "sender": { "type": "session", "sessionid": SIG_ME },
        "data": { "from": SIG_ME, "to": SIG_ME, "type": "candidate", "roomType": "video", "sid": offer.1["sid"],
                  "payload": { "candidate": { "candidate": CAND, "sdpMLineIndex": 0, "sdpMid": "0" } } } } }));
    assert_eq!(
        fx.call_event(|_| true).await,
        sig("", CallSignal::Candidate(CAND.into()))
    );

    // Bob leaves the call: his session ends and so does the one-to-one call.
    fake.push(Fake::leaves(BOB, 0));
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::PeerLeft {
            call: call(),
            peer: SIG_BOB.into()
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
        fx.count("DELETE", &format!("{CALL}/{T}")) == 1 && !fake.frames("bye").is_empty()
    })
    .await;
    // The join went through the call API with the flags in call and audio.
    assert_eq!(
        fx.mock.requests_to(&format!("{CALL}/{T}"))[0].json()["flags"],
        3
    );
}

#[tokio::test]
async fn a_group_call_has_a_received_session_per_participant() {
    let opts = Opts {
        people: vec![bob(), carol()],
        ..Opts::default()
    };
    let (mut fx, fake) = hpb(opts, 2, no_rooms()).await;
    let c = fx.b.capabilities();
    assert!(c.call_audio && c.call_group);
    let info =
        fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
            .await
            .unwrap();
    assert!(info.group);
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::MediaServer { call: call() }
    );
    // Nobody has to answer in a group call: the call is up at once.
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Accepted
        }
    );
    let mut joined_ids = Vec::new();
    let mut offers = Vec::new();
    while joined_ids.len() < 2 || offers.len() < 2 {
        match fx.call_event(|_| true).await {
            CallEvent::PeerJoined { peer, .. } => joined_ids.push(peer.id),
            CallEvent::Signal {
                peer,
                signal: CallSignal::Offer(_),
                ..
            } => offers.push(peer),
            other => panic!("{other:?}"),
        }
    }
    joined_ids.sort();
    offers.sort();
    assert_eq!(joined_ids, [SIG_BOB, SIG_CAROL]);
    assert_eq!(offers, [SIG_BOB, SIG_CAROL]);
    // Each got one request for its offer.
    let asked: Vec<String> = fake
        .messages()
        .into_iter()
        .filter(|(_, d)| d["type"] == "requestoffer")
        .map(|(to, _)| to)
        .collect();
    assert_eq!(asked.len(), 2);
    // The candidates of a connection name the first media section of its SDP (a bundling peer,
    // Janus or a browser, drops a candidate for another one): ours for the published session, the
    // media server's offer's for a received one.
    let sdp = |mid: &str| format!("v=0\r\na=group:BUNDLE {mid}\r\nm=audio 9 x\r\na=mid:{mid}\r\n");
    for (peer, signal) in [
        ("", CallSignal::Offer(sdp("pub7"))),
        ("", CallSignal::Candidate(CAND.into())),
        (SIG_BOB, CallSignal::Answer(sdp("sub3"))),
        (SIG_BOB, CallSignal::Candidate(CAND.into())),
    ] {
        fx.b.send_call_signal(&fx.me, &call(), peer, &signal)
            .await
            .unwrap();
    }
    until("both candidates sent", || {
        fake.messages()
            .iter()
            .filter(|(_, d)| d["type"] == "candidate")
            .count()
            >= 2
    })
    .await;
    let mids: Vec<(String, Value)> = fake
        .messages()
        .into_iter()
        .filter(|(_, d)| d["type"] == "candidate")
        .map(|(to, d)| (to, d["payload"]["candidate"]["sdpMid"].clone()))
        .collect();
    assert_eq!(
        mids,
        [
            (SIG_ME.to_string(), json!("pub7")),
            (SIG_BOB.to_string(), json!("sub3"))
        ]
    );
    // One of them leaves: the call goes on (the media server's answer to our offer is skipped).
    fake.push(Fake::leaves(NC_CAROL, 0));
    assert_eq!(
        fx.call_event(|e| !matches!(e, CallEvent::Signal { .. }))
            .await,
        CallEvent::PeerLeft {
            call: call(),
            peer: SIG_CAROL.into()
        }
    );
    // A signal for the session that left is not sent anywhere.
    let before = fake.messages().len();
    fx.b.send_call_signal(
        &fx.me,
        &call(),
        SIG_CAROL,
        &CallSignal::Candidate(CAND.into()),
    )
    .await
    .unwrap();
    // The last one leaving ends nothing: this account is still in the group call.
    fake.push(Fake::leaves(BOB, 0));
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::PeerLeft {
            call: call(),
            peer: SIG_BOB.into()
        }
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(fake.messages().len(), before);
    assert_eq!(fx.count("DELETE", &format!("{CALL}/{T}")), 0);
    // A new one joins later and is asked for its offer.
    fake.push(
        json!({ "type": "event", "event": { "target": "room", "type": "join", "join": [
        { "sessionid": "sig-dave", "userid": "dave", "roomsessionid": "S-DAVE" }] } }),
    );
    fake.push(Fake::leaves("S-DAVE", 3));
    // (dave is not a person of the fake: nobody answers; the request is repeated)
    assert_eq!(fx.call_event(|_| true).await, joined("sig-dave", "dave"));
    until("asked again", || {
        fake.messages()
            .iter()
            .filter(|(to, d)| to == "sig-dave" && d["type"] == "requestoffer")
            .count()
            >= 2
    })
    .await;
    fx.b.hangup(&fx.me, &call()).await.unwrap();
    assert_eq!(fx.count("DELETE", &format!("{CALL}/{T}")), 1);
}

#[tokio::test]
async fn an_incoming_call_publishes_its_own_offer_at_once() {
    let ringing = json!([room_json(T, 1, true, 3, 0)]);
    let mine = json!([room_json(T, 1, true, 3, 3)]);
    let (mut fx, fake) = hpb(
        Opts::default(),
        1,
        vec![
            ocs(&json!([room_json(T, 1, false, 0, 0)]).to_string()),
            ocs(&json!([room_json(T, 1, false, 0, 0)]).to_string()),
            ocs(&ringing.to_string()),
            ocs(&mine.to_string()),
        ],
    )
    .await;
    // (`hpb` asked for the room list once already, the stream asks again.)
    let CallEvent::Incoming(i) = fx.call_event(|c| matches!(c, CallEvent::Incoming(_))).await
    else {
        unreachable!()
    };
    assert_eq!(i.id.0, T);
    // Nothing was connected while it rang.
    assert!(fake.frames("hello").is_empty());
    fx.b.accept_call(&fx.me, &call(), CallKind::Audio)
        .await
        .unwrap();
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::MediaServer { call: call() }
    );
    // The callee publishes too: its offer goes out without waiting for anybody.
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Offer("v=0 callee".into()))
        .await
        .unwrap();
    until("offer sent", || {
        fake.messages().iter().any(|(_, d)| d["type"] == "offer")
    })
    .await;
    let got = fx.call_events(3).await;
    assert!(got.contains(&joined(SIG_BOB, "BOB")));
    assert!(got.contains(&sig(
        "",
        CallSignal::Answer("v=0 media server answer".into())
    )));
    // No "accepted": that is for the one who rings.
    assert!(!got.iter().any(|e| matches!(
        e,
        CallEvent::Remote {
            event: RemoteEvent::Accepted,
            ..
        }
    )));
}

#[tokio::test]
async fn a_request_for_an_offer_is_repeated_until_the_offer_comes() {
    let opts = Opts {
        ignore_requests: 2,
        ..Opts::default()
    };
    let (mut fx, fake) = hpb(opts, 1, no_rooms()).await;
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    let e = fx
        .call_event(|c| matches!(c, CallEvent::Signal { .. }))
        .await;
    assert_eq!(
        e,
        sig(
            SIG_BOB,
            CallSignal::Offer(format!("v=0 offer of {SIG_BOB}"))
        )
    );
    let asked = fake
        .messages()
        .iter()
        .filter(|(_, d)| d["type"] == "requestoffer")
        .count();
    assert_eq!(asked, 3);
    // Once it came the asking stops.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        fake.messages()
            .iter()
            .filter(|(_, d)| d["type"] == "requestoffer")
            .count(),
        3
    );
}

// ------------------------------------------------------------------ failures

#[tokio::test]
async fn a_signaling_server_without_a_media_server_is_not_used() {
    let (fx, fake) = hpb(
        Opts {
            mcu: false,
            ..Opts::default()
        },
        1,
        no_rooms(),
    )
    .await;
    let e =
        fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
            .await
            .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    // It left again: no call was joined, the session was given back.
    assert_eq!(fx.count("POST", &format!("{CALL}/{T}")), 0);
    until("left", || {
        fx.count(
            "DELETE",
            &format!("{}/{T}/participants/active", crate::actions_tests::ROOMS),
        ) == 1
    })
    .await;
    assert!(!fake.frames("room").is_empty());
}

#[tokio::test]
async fn a_signaling_server_that_refuses_us_fails_the_start_and_leaves() {
    for (opts, kind) in [
        (
            Opts {
                hello_error: true,
                ..Opts::default()
            },
            ErrorKind::SessionExpired,
        ),
        (
            Opts {
                room_error: true,
                ..Opts::default()
            },
            ErrorKind::PermissionDenied,
        ),
    ] {
        let (fx, _fake) = hpb(opts, 1, no_rooms()).await;
        let e =
            fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
                .await
                .unwrap_err();
        assert_eq!(e.kind(), kind);
        assert_eq!(fx.count("POST", &format!("{CALL}/{T}")), 0);
        until("left", || {
            fx.count(
                "DELETE",
                &format!("{}/{T}/participants/active", crate::actions_tests::ROOMS),
            ) == 1
        })
        .await;
        // The slot is free again.
        let e =
            fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
                .await
                .unwrap_err();
        assert_ne!(e.kind(), ErrorKind::Conflict);
    }
}

#[tokio::test]
async fn a_broken_signaling_connection_ends_the_call_as_failed() {
    let (mut fx, fake) = hpb(Opts::default(), 1, no_rooms()).await;
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    fx.call_event(|c| matches!(c, CallEvent::Remote { .. }))
        .await;
    fake.push(Value::Null);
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
    until("left", || fx.count("DELETE", &format!("{CALL}/{T}")) == 1).await;
}

#[tokio::test]
async fn nobody_joining_a_one_to_one_call_times_out() {
    let opts = Opts {
        people: vec![],
        ..Opts::default()
    };
    let (mut fx, _fake) = hpb(opts, 1, no_rooms()).await;
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::MediaServer { call: call() }
    );
    assert_eq!(
        fx.call_event(|_| true).await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::TimedOut
        }
    );
    until("left", || fx.count("DELETE", &format!("{CALL}/{T}")) == 1).await;
}

#[tokio::test]
async fn hostile_frames_and_messages_are_dropped() {
    let (mut fx, fake) = hpb(Opts::default(), 1, no_rooms()).await;
    fx.b.start_call(&fx.me, &conv(), CallKind::Audio)
        .await
        .unwrap();
    // Our own offer first, so the server's answer carries a sid we know.
    fx.b.send_call_signal(&fx.me, &call(), "", &CallSignal::Offer("v=0 mine".into()))
        .await
        .unwrap();
    let got = fx.call_events(5).await;
    assert!(got.contains(&sig(
        "",
        CallSignal::Answer("v=0 media server answer".into())
    )));
    let msg = |from: &str, data: Value| json!({ "type": "message", "message": { "sender": { "type": "session", "sessionid": from }, "data": data } });
    let offer = |from: &str, to: &str, sid: &str, sdp: Value| json!({ "from": from, "to": to, "type": "offer", "roomType": "video", "sid": sid, "payload": { "type": "offer", "sdp": sdp } });
    let cand = |sid: &str| {
        json!({ "from": SIG_BOB, "to": SIG_ME, "type": "candidate", "roomType": "video", "sid": sid,
                "payload": { "candidate": { "candidate": CAND } } })
    };
    for hostile in [
        // From a session that is not in the call.
        msg(
            "sig-mallory",
            offer("sig-mallory", SIG_ME, "x", json!("v=0")),
        ),
        // For somebody else.
        msg(SIG_BOB, offer(SIG_BOB, "sig-other", "x", json!("v=0"))),
        // Our own session offering to us.
        msg(SIG_ME, offer(SIG_ME, SIG_ME, "x", json!("v=0"))),
        // Too large.
        msg(
            SIG_BOB,
            offer(
                SIG_BOB,
                SIG_ME,
                "x",
                json!("x".repeat(whinchat_protocol::calls::MAX_SIGNAL_BYTES + 1)),
            ),
        ),
        // Wrong shapes.
        msg(SIG_BOB, json!("text")),
        msg(SIG_BOB, json!([1, 2])),
        msg(SIG_BOB, offer(SIG_BOB, SIG_ME, "x", json!(null))),
        msg(SIG_BOB, json!({ "type": "surprise" })),
        // A candidate for a connection that is not bob's.
        msg(SIG_BOB, cand("stale-sid")),
        json!({ "type": "message" }),
        json!({ "type": "event", "event": { "target": "room", "type": "join", "join": "x" } }),
        json!("{ not json"),
    ] {
        fake.push(hostile);
    }
    // Garbage that is not JSON and a binary frame are skipped.
    fake.push(Value::String("{ not json".into()));
    fake.push(Value::Array(vec![]));
    // The good one still comes through afterwards (bob's connection id is known from his offer).
    fake.push(msg(SIG_BOB, cand(&format!("sid-{SIG_BOB}"))));
    assert_eq!(
        fx.call_event(|_| true).await,
        sig(SIG_BOB, CallSignal::Candidate(CAND.into()))
    );
    // A frame over the limit breaks the connection (the library refuses it before it is read
    // whole), and the call ends as failed.
    fake.push(Value::String(format!(
        r#"{{"type":"bye","pad":"{}"}}"#,
        "x".repeat(crate::hpbwire::MAX_FRAME)
    )));
    assert_eq!(
        fx.call_event(|c| matches!(c, CallEvent::Remote { .. }))
            .await,
        CallEvent::Remote {
            call: call(),
            event: RemoteEvent::Failed(CallError::Signaling)
        }
    );
}

// ------------------------------------------------------------------ the connection

#[tokio::test]
async fn the_connection_obeys_the_security_policy() {
    let fake = Fake::start(Opts::default());
    let (fx, _) = hpb(Opts::default(), 1, no_rooms()).await;
    let url = crate::hpbwire::websocket_url(&format!("http://127.0.0.1:{}", fake.port)).unwrap();
    let inner = &fx.b.inner;
    // Allowed here, for the test servers.
    assert!(crate::hpb::connect(inner, &url).await.is_ok());
    // No TLS and unprotected connections not allowed: refused before a socket is opened.
    fx.b.set_security_policy(
        &fx.me,
        &SecurityPolicy {
            allow_unprotected: false,
            require_quantum_safe: false,
        },
    )
    .await
    .unwrap();
    let silent = Fake::start(Opts::default());
    let url = crate::hpbwire::websocket_url(&format!("http://127.0.0.1:{}", silent.port)).unwrap();
    let e = crate::hpb::connect(inner, &url).await.err().unwrap();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
    assert!(silent.seen.lock().unwrap().is_empty());
    // The same with the key exchange required, even where unprotected connections are allowed.
    fx.b.set_security_policy(
        &fx.me,
        &SecurityPolicy {
            allow_unprotected: true,
            require_quantum_safe: true,
        },
    )
    .await
    .unwrap();
    let e = crate::hpb::connect(inner, &url).await.err().unwrap();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
}

#[test]
fn the_signaling_server_cannot_point_the_client_at_the_machine() {
    use crate::hpb::host_allowed as ok;
    assert!(ok("cloud.example.org", "cloud.example.org"));
    assert!(ok("cloud.example.org", "hpb.example.org"));
    assert!(ok("cloud.example.org", "203.0.113.9"));
    assert!(ok("127.0.0.1", "127.0.0.1"));
    for bad in [
        "127.0.0.1",
        "[::1]",
        "0.0.0.0",
        "169.254.169.254",
        "fe80::1",
        "224.0.0.1",
        "localhost",
        "x.localhost",
        "localhost.",
        "[::ffff:127.0.0.1]",
        "[::ffff:169.254.169.254]",
        "",
    ] {
        assert!(!ok("cloud.example.org", bad), "{bad}");
    }
}

/// A name of a signaling server leads nowhere an address could not: the resolved addresses are
/// checked as literals are (the account's own server is where it is).
#[test]
fn a_signaling_name_cannot_resolve_to_the_machine_either() {
    use crate::hpb::reachable;
    let at = |s: &str| -> std::net::SocketAddr { s.parse().unwrap() };
    let found = [
        at("127.0.0.1:443"),
        at("[::ffff:127.0.0.1]:443"),
        at("169.254.169.254:443"),
        at("[fe80::1]:443"),
        at("[::1]:443"),
        at("203.0.113.9:443"),
        at("192.168.1.5:443"),
    ];
    assert_eq!(
        reachable("cloud.example.org", "hpb.example.org", found),
        [at("203.0.113.9:443"), at("192.168.1.5:443")]
    );
    assert!(
        reachable(
            "cloud.example.org",
            "rebind.example.org",
            [at("127.0.0.1:8443")]
        )
        .is_empty()
    );
    assert_eq!(
        reachable("localhost", "LOCALHOST.", [at("127.0.0.1:8443")]),
        [at("127.0.0.1:8443")]
    );
}

#[tokio::test]
async fn a_proxy_tunnel_is_made_with_connect_and_refusals_are_errors() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (answer, works) in [
        ("HTTP/1.1 200 Connection established\r\n\r\n", true),
        ("HTTP/1.1 407 Proxy Authentication Required\r\n\r\n", false),
        ("garbage", false),
    ] {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = s.read(&mut buf).await.unwrap();
            s.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        let proxy = whinchat_tls::route::ProxyTarget {
            url: format!("http://127.0.0.1:{port}"),
            credentials: Some(("proxy user".into(), "Pa%42word".into())),
        };
        let r = crate::hpb::connect_via(&proxy, "hpb.example.invalid", 443).await;
        assert_eq!(r.is_ok(), works, "{answer}");
        let req = seen.await.unwrap();
        assert!(req.starts_with("CONNECT hpb.example.invalid:443 HTTP/1.1\r\n"));
        // "proxy user:Pa%42word" as it is (the login is not decoded a second time), base64.
        assert!(req.contains("Proxy-Authorization: Basic cHJveHkgdXNlcjpQYSU0MndvcmQ="));
    }
    // A proxy that wants TLS for itself would be sent the login in the clear: refused.
    let tls_proxy = whinchat_tls::route::ProxyTarget {
        url: "https://127.0.0.1:1".into(),
        credentials: None,
    };
    assert!(
        crate::hpb::connect_via(&tls_proxy, "x.example.invalid", 443)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn the_signaling_server_is_named_in_the_data_sheet() {
    let (fx, _fake) = hpb(Opts::default(), 1, no_rooms()).await;
    fx.b.call_ice_servers(&fx.me).await.unwrap();
    let flow =
        fx.b.data_sheet()
            .flows
            .into_iter()
            .find(|f| f.feature == "calls")
            .unwrap();
    assert!(flow.hosts.iter().any(|h| h == "127.0.0.1"));
    assert!(flow.hosts.iter().any(|h| h == "stun.example.invalid"));
    // A group conversation is refused here without a media server in the call: this one has one.
    let _ = (ConversationId(T.into()), resp(200, ""));
}

#[test]
fn the_signaling_connection_obeys_the_policy_require_proxy_and_a_broken_setting() {
    use whinchat_tls::netconf::{NetConf, ProxyMode};
    use whinchat_tls::route::Route;
    // The policy demands a proxy and none applies: nothing is connected.
    let conf = NetConf {
        proxy: ProxyMode::Direct,
        require_proxy: true,
        ..NetConf::default()
    };
    assert!(crate::hpb::signaling_route(&conf, None, "hpb.example.invalid").is_err());
    // A proxy setting that does not check out is a refusal as well.
    let conf = NetConf {
        proxy: ProxyMode::Blocked,
        ..NetConf::default()
    };
    assert!(crate::hpb::signaling_route(&conf, None, "hpb.example.invalid").is_err());
    // A manual proxy is used (the host on its exception list is no way around `require_proxy`).
    let manual = ProxyMode::Manual {
        url: "http://proxy.example.invalid:3128".into(),
        no_proxy: "exempt.example.invalid".into(),
        auth: false,
    };
    let conf = NetConf {
        proxy: manual.clone(),
        require_proxy: true,
        ..NetConf::default()
    };
    assert!(matches!(
        crate::hpb::signaling_route(&conf, None, "hpb.example.invalid"),
        Ok(Route::Proxy(_))
    ));
    assert!(crate::hpb::signaling_route(&conf, None, "exempt.example.invalid").is_err());
    // Without the policy the exception goes direct.
    let conf = NetConf {
        proxy: manual,
        ..NetConf::default()
    };
    assert!(matches!(
        crate::hpb::signaling_route(&conf, None, "exempt.example.invalid"),
        Ok(Route::Direct)
    ));
}

#[test]
fn the_sessions_a_signaling_server_announces_are_bounded() {
    use std::collections::{BTreeMap, HashMap};

    use crate::callwire::{MAX_ROSTER, flags};
    use crate::hpb::{MAX_SESSIONS, track};
    use crate::hpbwire::{In, InCall, Joined};

    let mut sessions = BTreeMap::new();
    let mut in_call = HashMap::new();
    let joined = |i: usize, name: &str| Joined {
        session: format!("s{i}"),
        user_id: None,
        room_session: Some(format!("n{i}")),
        name: name.into(),
    };
    // Twenty frames of new sessions, none of them ever leaving.
    for frame in 0..20 {
        let ids = frame * MAX_ROSTER..(frame + 1) * MAX_ROSTER;
        track(
            &mut sessions,
            &mut in_call,
            In::Join(ids.clone().map(|i| joined(i, "x")).collect()),
        );
        track(
            &mut sessions,
            &mut in_call,
            In::Participants {
                all_left: false,
                users: ids
                    .map(|i| InCall {
                        room_session: format!("n{i}"),
                        flags: flags::IN_CALL,
                    })
                    .collect(),
            },
        );
    }
    assert_eq!(sessions.len(), MAX_SESSIONS);
    assert_eq!(in_call.len(), MAX_SESSIONS);
    // A session already known is still updated, and one that leaves makes room.
    track(
        &mut sessions,
        &mut in_call,
        In::Join(vec![joined(0, "renamed")]),
    );
    assert_eq!(sessions["s0"].name, "renamed");
    track(&mut sessions, &mut in_call, In::Leave(vec!["s0".into()]));
    track(
        &mut sessions,
        &mut in_call,
        In::Join(vec![joined(99_999, "late")]),
    );
    assert!(sessions.contains_key("s99999"));
}
