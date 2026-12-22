//! Calls as transcripts of events: what comes in, what is emitted and sent.

use serde_json::{Value, json};

use super::*;

const ME: &str = "@alice:example.invalid";
const PEER: &str = "@bob:example.invalid";
const ROOM: &str = "!room:example.invalid";
const NOW: i64 = 1_700_000_000_000;

const OFFER: &str = "v=0\r\no=- 1 1 IN IP4 192.0.2.1\r\ns=-\r\nt=0 0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:audio0\r\n";
const VIDEO_OFFER: &str = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:1\r\n";
const CAND: &str = "candidate:1 1 udp 2130706431 192.0.2.7 50000 typ host";

fn facts(now: i64) -> Facts<'static> {
    Facts {
        room: ROOM,
        own: ME,
        joined: 2,
        sender_joined: true,
        encrypted_room: false,
        event_encrypted: false,
        sender_name: "Bob",
        now_ms: now,
    }
}

fn event(kind: &str, sender: &str, content: Value, age: i64) -> Value {
    json!({
        "type": format!("m.call.{kind}"),
        "sender": sender,
        "event_id": "$e:example.invalid",
        "origin_server_ts": NOW - age,
        "content": content,
    })
}

fn base(id: &str, party: &str) -> Value {
    json!({"call_id": id, "party_id": party, "version": "1"})
}

fn with(mut v: Value, extra: Value) -> Value {
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    v
}

fn invite_content(id: &str, party: &str, sdp: &str) -> Value {
    with(
        base(id, party),
        json!({"lifetime": 60000, "offer": {"type": "offer", "sdp": sdp}}),
    )
}

fn emits(actions: &[Action]) -> Vec<&CallEvent> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Emit(e) => Some(e),
            Action::Send { .. } => None,
        })
        .collect()
}

fn sends(actions: &[Action]) -> Vec<(&'static str, &Value)> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Send { kind, content, .. } => Some((*kind, content)),
            Action::Emit(_) => None,
        })
        .collect()
}

/// An incoming call that rings: its id and our own party id.
fn ringing(c: &mut Calls) -> String {
    let a = c.on_event(
        &event("invite", PEER, invite_content("c1", "p1", OFFER), 1000),
        &facts(NOW),
    );
    assert!(matches!(emits(&a)[0], CallEvent::Incoming(_)));
    "c1".to_string()
}

/// An outgoing call whose invitation is sent.
fn invited(c: &mut Calls) -> (String, Value) {
    let info = c.start(ROOM, PEER, "Bob", CallKind::Audio, NOW).unwrap();
    let local = c
        .local_signal(&info.id.0, &CallSignal::Offer(OFFER.into()), NOW)
        .unwrap();
    let sent = sends(&local.actions);
    assert_eq!(sent.len(), 1);
    (info.id.0, sent[0].1.clone())
}

#[test]
fn an_outgoing_call_invites_with_the_offer_and_follows_the_answer() {
    let mut c = Calls::default();
    let info = c.start(ROOM, PEER, "Bob", CallKind::Audio, NOW).unwrap();
    assert_eq!(info.direction, CallDirection::Outgoing);
    assert_eq!(info.security, CallSecurity::TransportOnly);
    assert!(!info.group && info.peer == "Bob" && info.conversation.0 == ROOM);
    // Nothing is sent before the offer exists.
    assert!(c.drain().is_empty());
    let id = info.id.0.clone();
    let local = c
        .local_signal(&id, &CallSignal::Offer(OFFER.into()), NOW)
        .unwrap();
    let sent = sends(&local.actions);
    assert_eq!(sent[0].0, "m.call.invite");
    let invite = sent[0].1;
    assert_eq!(invite["version"], "1");
    assert_eq!(invite["call_id"], id.as_str());
    assert_eq!(invite["lifetime"], 60_000);
    assert_eq!(invite["invitee"], PEER);
    assert_eq!(invite["offer"]["type"], "offer");
    assert_eq!(invite["offer"]["sdp"], OFFER);
    let ours = invite["party_id"].as_str().unwrap().to_string();
    assert!(!ours.is_empty() && ours.len() <= MAX_ID_BYTES);

    // Candidates are collected, then sent in one event with the mid of our offer.
    let l = c
        .local_signal(&id, &CallSignal::Candidate(CAND.into()), NOW)
        .unwrap();
    assert!(l.actions.is_empty() && l.arm_flush);
    let l = c
        .local_signal(&id, &CallSignal::Candidate(CAND.into()), NOW)
        .unwrap();
    assert!(!l.arm_flush, "one timer per call");
    let flushed = c.flush(&id);
    let sent = sends(&flushed);
    assert_eq!(sent[0].0, "m.call.candidates");
    let list = sent[0].1["candidates"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["candidate"], CAND);
    assert_eq!(list[0]["sdpMid"], "audio0");
    assert_eq!(list[0]["sdpMLineIndex"], 0);
    // The end of candidates goes out at once, as an empty candidate.
    let l = c
        .local_signal(&id, &CallSignal::EndOfCandidates, NOW)
        .unwrap();
    let sent = sends(&l.actions);
    assert_eq!(sent[0].1["candidates"][0]["candidate"], "");

    // The answer: select it, tell the call, hand the SDP over.
    let answer = event(
        "answer",
        PEER,
        with(
            base(&id, "peerparty"),
            json!({"answer": {"type": "answer", "sdp": "v=0\r\n"}}),
        ),
        100,
    );
    let a = c.on_event(&answer, &facts(NOW));
    let sent = sends(&a);
    assert_eq!(sent[0].0, "m.call.select_answer");
    assert_eq!(sent[0].1["selected_party_id"], "peerparty");
    assert_eq!(sent[0].1["party_id"], ours.as_str());
    let e = emits(&a);
    assert!(matches!(
        e[0],
        CallEvent::Remote {
            event: RemoteEvent::Accepted,
            ..
        }
    ));
    assert!(matches!(
        e[1],
        CallEvent::Signal { signal: CallSignal::Answer(s), .. } if s == "v=0\r\n"
    ));
    // A second answer (another device of the callee) is ignored.
    let second = event(
        "answer",
        PEER,
        with(
            base(&id, "otherparty"),
            json!({"answer": {"type": "answer", "sdp": "v=0\r\n"}}),
        ),
        100,
    );
    assert!(c.on_event(&second, &facts(NOW)).is_empty());
    // Candidates of the chosen party come through, the other party's do not.
    let cands = |party: &str| {
        event(
            "candidates",
            PEER,
            with(
                base(&id, party),
                json!({"candidates": [{"candidate": CAND, "sdpMid": "0", "sdpMLineIndex": 0}, {"candidate": ""}]}),
            ),
            50,
        )
    };
    let a = c.on_event(&cands("peerparty"), &facts(NOW));
    let e = emits(&a);
    assert!(
        matches!(e[0], CallEvent::Signal { signal: CallSignal::Candidate(x), .. } if x == CAND)
    );
    assert!(matches!(
        e[1],
        CallEvent::Signal {
            signal: CallSignal::EndOfCandidates,
            ..
        }
    ));
    assert!(c.on_event(&cands("otherparty"), &facts(NOW)).is_empty());
    // The peer hangs up.
    let hangup = event("hangup", PEER, with(base(&id, "peerparty"), json!({})), 10);
    let a = c.on_event(&hangup, &facts(NOW));
    assert!(matches!(
        emits(&a)[0],
        CallEvent::Remote {
            event: RemoteEvent::Hangup,
            ..
        }
    ));
    assert_eq!(c.len(), 0);
}

#[test]
fn candidates_before_the_answer_wait_for_their_party() {
    let mut c = Calls::default();
    let (id, _) = invited(&mut c);
    let early = |party: &str| {
        event(
            "candidates",
            PEER,
            with(
                base(&id, party),
                json!({"candidates": [{"candidate": CAND, "sdpMid": "0", "sdpMLineIndex": 0}]}),
            ),
            10,
        )
    };
    assert!(c.on_event(&early("good"), &facts(NOW)).is_empty());
    assert!(c.on_event(&early("bad"), &facts(NOW)).is_empty());
    let answer = event(
        "answer",
        PEER,
        with(
            base(&id, "good"),
            json!({"answer": {"type": "answer", "sdp": "v=0\r\n"}}),
        ),
        10,
    );
    let a = c.on_event(&answer, &facts(NOW));
    let e = emits(&a);
    let candidates = e
        .iter()
        .filter(|e| {
            matches!(
                e,
                CallEvent::Signal {
                    signal: CallSignal::Candidate(_),
                    ..
                }
            )
        })
        .count();
    assert_eq!(candidates, 1, "only the answering party's candidate");
}

#[test]
fn an_incoming_call_rings_and_is_answered_with_the_answer_sdp() {
    let id = "c1".to_string();
    let mut c2 = Calls::default();
    let a = c2.on_event(
        &event("invite", PEER, invite_content(&id, "p1", OFFER), 1000),
        &facts(NOW),
    );
    let e = emits(&a);
    let CallEvent::Incoming(info) = e[0] else {
        panic!("no ring")
    };
    assert_eq!(info.direction, CallDirection::Incoming);
    assert_eq!(info.kind, CallKind::Audio);
    assert_eq!(info.peer, "Bob");
    assert_eq!(info.conversation.0, ROOM);
    assert_eq!(info.security, CallSecurity::TransportOnly);
    assert!(matches!(
        e[1],
        CallEvent::Signal { peer, signal: CallSignal::Offer(s), .. } if peer == PEER && s == OFFER
    ));
    // The same invitation again (a sync that repeats it) rings once.
    assert!(
        c2.on_event(
            &event("invite", PEER, invite_content(&id, "p1", OFFER), 1000),
            &facts(NOW)
        )
        .is_empty()
    );
    // Candidates of the caller's party come through while it rings.
    let cands = event(
        "candidates",
        PEER,
        with(
            base(&id, "p1"),
            json!({"candidates": [{"candidate": CAND, "sdpMid": "0", "sdpMLineIndex": 0}]}),
        ),
        10,
    );
    assert_eq!(emits(&c2.on_event(&cands, &facts(NOW))).len(), 1);
    // Our candidates and the answer: nothing is sent before the person accepted and the answer
    // exists; then the answer goes first and the candidates after it.
    assert!(
        c2.local_signal(&id, &CallSignal::Answer("v=0\r\n".into()), NOW)
            .is_err(),
        "an answer for a call that was not accepted"
    );
    c2.accept(&id, NOW).unwrap();
    let l = c2
        .local_signal(&id, &CallSignal::Candidate(CAND.into()), NOW)
        .unwrap();
    assert!(
        l.actions.is_empty() && !l.arm_flush,
        "no sending before the answer"
    );
    let l = c2
        .local_signal(&id, &CallSignal::Answer("v=0\r\na=mid:m9\r\n".into()), NOW)
        .unwrap();
    let sent = sends(&l.actions);
    assert_eq!(sent[0].0, "m.call.answer");
    assert_eq!(sent[0].1["answer"]["type"], "answer");
    assert_eq!(sent[0].1["version"], "1");
    assert_eq!(sent[1].0, "m.call.candidates");
    assert_eq!(sent[1].1["candidates"][0]["sdpMid"], "m9");
    // The person hangs up.
    let sent_hangup = c2.hangup(&id);
    assert_eq!(sends(&sent_hangup)[0].0, "m.call.hangup");
    assert_eq!(sends(&sent_hangup)[0].1["reason"], "user_hangup");
    assert_eq!(c2.len(), 0);
    // Over: more of the same sends nothing and is no error.
    assert!(c2.hangup(&id).is_empty() && c2.decline(&id).is_empty());
}

#[test]
fn a_video_offer_is_video_and_a_rejected_video_section_is_not() {
    let mut c = Calls::default();
    let a = c.on_event(
        &event("invite", PEER, invite_content("v1", "p", VIDEO_OFFER), 10),
        &facts(NOW),
    );
    assert!(matches!(emits(&a)[0], CallEvent::Incoming(i) if i.kind == CallKind::Video));
    let off = VIDEO_OFFER.replace("m=video 9", "m=video 0");
    let mut c = Calls::default();
    let a = c.on_event(
        &event("invite", PEER, invite_content("v2", "p", &off), 10),
        &facts(NOW),
    );
    assert!(matches!(emits(&a)[0], CallEvent::Incoming(i) if i.kind == CallKind::Audio));
}

#[test]
fn declining_sends_a_reject_and_a_caller_that_gave_up_is_a_missed_call() {
    let mut c = Calls::default();
    let id = ringing(&mut c);
    let a = c.decline(&id);
    let sent = sends(&a);
    assert_eq!(sent[0].0, "m.call.reject");
    assert_eq!(sent[0].1["call_id"], id.as_str());
    assert_eq!(c.len(), 0);
    // The caller cancels while it rings: the interface learns a hangup (a missed call).
    let mut c = Calls::default();
    let id = ringing(&mut c);
    let hangup = event("hangup", PEER, base(&id, "p1"), 5);
    let a = c.on_event(&hangup, &facts(NOW));
    assert!(matches!(
        emits(&a)[0],
        CallEvent::Remote {
            event: RemoteEvent::Hangup,
            ..
        }
    ));
    assert!(sends(&a).is_empty());
}

#[test]
fn the_callee_rejecting_ends_the_call_as_declined_and_reasons_are_mapped() {
    let mut c = Calls::default();
    let (id, _) = invited(&mut c);
    let reject = event("reject", PEER, base(&id, "any"), 5);
    let a = c.on_event(&reject, &facts(NOW));
    assert!(matches!(
        emits(&a)[0],
        CallEvent::Remote {
            event: RemoteEvent::Declined,
            ..
        }
    ));
    for (reason, want) in [
        ("user_busy", RemoteEvent::Busy),
        ("ice_failed", RemoteEvent::Failed(CallError::Ice)),
        ("invite_timeout", RemoteEvent::TimedOut),
        ("something_new", RemoteEvent::Hangup),
    ] {
        let mut c = Calls::default();
        let (id, _) = invited(&mut c);
        let hangup = event(
            "hangup",
            PEER,
            with(base(&id, "x"), json!({"reason": reason})),
            5,
        );
        let a = c.on_event(&hangup, &facts(NOW));
        assert!(matches!(emits(&a)[0], CallEvent::Remote { event, .. } if *event == want));
    }
}

#[test]
fn old_invitations_are_ignored_and_the_lifetime_is_bounded() {
    let ring = |age: i64, lifetime: Value, with_age: bool| {
        let mut c = Calls::default();
        let mut e = event(
            "invite",
            PEER,
            with(
                invite_content("c1", "p", OFFER),
                json!({ "lifetime": lifetime }),
            ),
            age,
        );
        if with_age {
            e["unsigned"] = json!({"age": age});
            // The server's age wins over a clock that is far off.
            e["origin_server_ts"] = json!(0);
        }
        !c.on_event(&e, &facts(NOW)).is_empty()
    };
    assert!(ring(1000, json!(60000), false));
    assert!(ring(59_999, json!(60000), false));
    assert!(!ring(60_000, json!(60000), false), "the lifetime is over");
    assert!(!ring(200_000, json!(60000), false));
    assert!(ring(1000, json!(60000), true));
    assert!(!ring(70_000, json!(60000), true));
    // A lifetime of a day is believed for two minutes only.
    assert!(!ring(130_000, json!(86_400_000), false));
    assert!(ring(100_000, json!(86_400_000), false));
    // No or odd lifetime: no call.
    assert!(!ring(1000, json!(0), false));
    assert!(!ring(1000, json!("60000"), false));
    assert!(!ring(1000, json!(-5), false));
    // An event from the future (a clock that is behind) is age 0.
    assert!(ring(-5000, json!(60000), false));
}

#[test]
fn a_ringing_call_runs_out_and_an_unanswered_invitation_hangs_up() {
    let mut c = Calls::default();
    let id = ringing(&mut c);
    c.expire(NOW + 10_000);
    assert!(c.drain().is_empty());
    c.expire(NOW + 60_000);
    let a = c.drain();
    assert!(matches!(
        emits(&a)[0],
        CallEvent::Remote { call, event: RemoteEvent::TimedOut } if call.0 == id
    ));
    assert!(c.accept(&id, NOW + 61_000).is_err());
    // Ours: the hangup carries the reason.
    let mut c = Calls::default();
    let (id, _) = invited(&mut c);
    c.expire(NOW + 59_000);
    assert!(c.drain().is_empty());
    c.expire(NOW + 60_000);
    let a = c.drain();
    assert_eq!(sends(&a)[0].1["reason"], "invite_timeout");
    assert!(matches!(
        emits(&a)[0],
        CallEvent::Remote { call, event: RemoteEvent::TimedOut } if call.0 == id
    ));
    // An offer that never comes frees the call.
    let mut c = Calls::default();
    c.start(ROOM, PEER, "Bob", CallKind::Audio, NOW).unwrap();
    c.expire(NOW + 31_000);
    assert_eq!(c.len(), 0);
    assert!(c.drain().is_empty());
}

#[test]
fn senders_rooms_and_members_that_do_not_fit_are_ignored() {
    let invite = event("invite", PEER, invite_content("c1", "p", OFFER), 10);
    let try_with = |f: Facts<'_>| !Calls::default().on_event(&invite, &f).is_empty();
    assert!(try_with(facts(NOW)));
    // Not a joined member.
    assert!(!try_with(Facts {
        sender_joined: false,
        ..facts(NOW)
    }));
    // Not exactly two people.
    for joined in [0, 1, 3, 10] {
        assert!(
            !try_with(Facts {
                joined,
                ..facts(NOW)
            }),
            "{joined} members"
        );
    }
    // A plain event in an encrypted room; the same event, decrypted, is fine.
    assert!(!try_with(Facts {
        encrypted_room: true,
        ..facts(NOW)
    }));
    assert!(try_with(Facts {
        encrypted_room: true,
        event_encrypted: true,
        ..facts(NOW)
    }));

    // An invitation for somebody else; one for us.
    let to = |who: &str| {
        event(
            "invite",
            PEER,
            with(invite_content("c1", "p", OFFER), json!({"invitee": who})),
            10,
        )
    };
    assert!(
        Calls::default()
            .on_event(&to("@carol:example.invalid"), &facts(NOW))
            .is_empty()
    );
    assert!(!Calls::default().on_event(&to(ME), &facts(NOW)).is_empty());

    // Events for a call of another room, or from somebody who is not its peer, do nothing.
    let mut c = Calls::default();
    let (id, _) = invited(&mut c);
    let hangup = |sender: &str| event("hangup", sender, base(&id, "x"), 5);
    let other_room = Facts {
        room: "!other:example.invalid",
        ..facts(NOW)
    };
    assert!(c.on_event(&hangup(PEER), &other_room).is_empty());
    assert!(
        c.on_event(&hangup("@carol:example.invalid"), &facts(NOW))
            .is_empty()
    );
    assert_eq!(c.len(), 1);
    assert!(!c.on_event(&hangup(PEER), &facts(NOW)).is_empty());
    // Events about calls that do not exist.
    assert!(
        Calls::default()
            .on_event(&hangup(PEER), &facts(NOW))
            .is_empty()
    );
}

#[test]
fn events_of_another_version_or_with_odd_fields_do_nothing() {
    let good = invite_content("c1", "p", OFFER);
    let cases = [
        with(good.clone(), json!({"version": 0})),
        with(good.clone(), json!({"version": "0"})),
        with(good.clone(), json!({"version": "2"})),
        with(good.clone(), json!({"version": null})),
        with(good.clone(), json!({"call_id": ""})),
        with(good.clone(), json!({"call_id": "x".repeat(129)})),
        with(good.clone(), json!({"call_id": "a\u{0}b"})),
        with(good.clone(), json!({"party_id": 7})),
        with(good.clone(), json!({"party_id": "p\n"})),
        with(
            good.clone(),
            json!({"offer": {"type": "answer", "sdp": OFFER}}),
        ),
        with(good.clone(), json!({"offer": {"type": "offer", "sdp": ""}})),
        with(good.clone(), json!({"offer": {"type": "offer"}})),
        with(
            good.clone(),
            json!({"offer": {"type": "offer", "sdp": "x".repeat(70_000)}}),
        ),
        with(good.clone(), json!({"offer": "v=0"})),
        json!("not an object"),
        json!(null),
        json!([]),
    ];
    for content in cases {
        let mut c = Calls::default();
        let a = c.on_event(&event("invite", PEER, content.clone(), 10), &facts(NOW));
        assert!(a.is_empty(), "{content}");
        assert_eq!(c.len(), 0);
    }
    // Missing pieces of the event itself.
    for e in [
        json!({}),
        json!({"type": "m.call.invite"}),
        json!({"type": "m.call.invite", "sender": PEER}),
        json!({"type": 5, "sender": PEER, "content": good}),
        json!({"type": "m.call.invite", "sender": 5, "content": good}),
        json!({"type": "m.call.negotiate", "sender": PEER, "content": good}),
        json!({"type": "m.room.message", "sender": PEER, "content": good}),
    ] {
        assert!(Calls::default().on_event(&e, &facts(NOW)).is_empty(), "{e}");
    }
}

#[test]
fn before_the_answer_a_second_offer_is_refused_and_negotiate_is_ignored() {
    // A renegotiation needs an answered invitation (and the peer's party).
    let mut c = Calls::default();
    let (id, _) = invited(&mut c);
    let e = c
        .local_signal(&id, &CallSignal::Offer(OFFER.into()), NOW)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    let a = c.on_event(
        &event(
            "negotiate",
            PEER,
            with(
                base(&id, "p"),
                json!({"lifetime": 10000, "description": {"type": "offer", "sdp": OFFER}}),
            ),
            10,
        ),
        &facts(NOW),
    );
    assert!(emits(&a).is_empty());
}

#[test]
fn glare_the_smaller_user_id_keeps_its_call() {
    // We (alice) are smaller than bob: our call stays, his invitation is ignored.
    let mut c = Calls::default();
    let (ours, _) = invited(&mut c);
    let a = c.on_event(
        &event("invite", PEER, invite_content("theirs", "p", OFFER), 10),
        &facts(NOW),
    );
    assert!(a.is_empty());
    assert_eq!(c.len(), 1);
    assert!(
        c.local_signal(&ours, &CallSignal::Candidate(CAND.into()), NOW)
            .is_ok()
    );

    // We are the larger id: we hang up ours and ring for his.
    let big = Facts {
        own: "@zed:example.invalid",
        ..facts(NOW)
    };
    let mut c = Calls::default();
    let info = c.start(ROOM, PEER, "Bob", CallKind::Audio, NOW).unwrap();
    c.local_signal(&info.id.0, &CallSignal::Offer(OFFER.into()), NOW)
        .unwrap();
    let a = c.on_event(
        &event("invite", PEER, invite_content("theirs", "p", OFFER), 10),
        &big,
    );
    let sent = sends(&a);
    assert_eq!(sent[0].0, "m.call.hangup");
    assert_eq!(sent[0].1["call_id"], info.id.0.as_str());
    let e = emits(&a);
    assert!(
        matches!(e[0], CallEvent::Remote { call, event: RemoteEvent::Hangup } if *call == info.id)
    );
    assert!(matches!(e[1], CallEvent::Incoming(i) if i.id.0 == "theirs"));
    assert_eq!(c.len(), 1);

    // Our call has no offer yet: it is dropped without a hangup (nothing was sent).
    let mut c = Calls::default();
    let info = c.start(ROOM, PEER, "Bob", CallKind::Audio, NOW).unwrap();
    let a = c.on_event(
        &event("invite", PEER, invite_content("theirs", "p", OFFER), 10),
        &big,
    );
    assert!(sends(&a).is_empty());
    assert!(matches!(emits(&a)[0], CallEvent::Remote { call, .. } if *call == info.id));
    assert!(matches!(emits(&a)[1], CallEvent::Incoming(_)));
}

#[test]
fn a_second_call_in_a_room_is_refused() {
    let mut c = Calls::default();
    ringing(&mut c);
    // Another invitation while one rings or runs: ignored.
    let a = c.on_event(
        &event("invite", PEER, invite_content("c2", "p", OFFER), 10),
        &facts(NOW),
    );
    assert!(a.is_empty());
    assert!(c.start(ROOM, PEER, "Bob", CallKind::Audio, NOW).is_err());
    // A call id that is taken (by another room) is not reused.
    let other = Facts {
        room: "!second:example.invalid",
        ..facts(NOW)
    };
    assert!(
        c.on_event(
            &event("invite", PEER, invite_content("c1", "p", OFFER), 10),
            &other
        )
        .is_empty()
    );
    // At most MAX_CALLS calls.
    let mut c = Calls::default();
    for i in 0..MAX_CALLS + 3 {
        let room = format!("!r{i}:example.invalid");
        let f = Facts {
            room: &room,
            ..facts(NOW)
        };
        c.on_event(
            &event(
                "invite",
                PEER,
                invite_content(&format!("c{i}"), "p", OFFER),
                10,
            ),
            &f,
        );
    }
    assert_eq!(c.len(), MAX_CALLS);
}

#[test]
fn another_device_of_ours_that_answers_stops_the_ring() {
    for kind in ["answer", "reject", "hangup"] {
        let mut c = Calls::default();
        let id = ringing(&mut c);
        let content = with(
            base(&id, "mydevice"),
            json!({"answer": {"type": "answer", "sdp": "v=0"}}),
        );
        let a = c.on_event(&event(kind, ME, content, 5), &facts(NOW));
        assert!(
            matches!(
                emits(&a)[0],
                CallEvent::Remote {
                    event: RemoteEvent::Hangup,
                    ..
                }
            ),
            "{kind}"
        );
        assert_eq!(c.len(), 0);
    }
    // Chosen answer of another party: not ours.
    let mut c = Calls::default();
    let id = ringing(&mut c);
    let sel = |party: &str| {
        event(
            "select_answer",
            PEER,
            with(base(&id, "p1"), json!({"selected_party_id": party})),
            5,
        )
    };
    // (An unrelated party id is another device's answer being chosen.)
    let a = c.on_event(&sel("somebody-else"), &facts(NOW));
    assert!(matches!(
        emits(&a)[0],
        CallEvent::Remote {
            event: RemoteEvent::Hangup,
            ..
        }
    ));
    // Our own echo does nothing.
    let mut c = Calls::default();
    let (id, _) = invited(&mut c);
    let echo = event("hangup", ME, base(&id, "x"), 5);
    assert!(c.on_event(&echo, &facts(NOW)).is_empty());
    assert_eq!(c.len(), 1);
}

#[test]
fn local_signals_that_do_not_fit_are_errors() {
    let mut c = Calls::default();
    assert!(
        c.local_signal("nothing", &CallSignal::Offer(OFFER.into()), NOW)
            .is_err()
    );
    let info = c.start(ROOM, PEER, "Bob", CallKind::Audio, NOW).unwrap();
    let id = info.id.0;
    // An answer on an outgoing call; a candidate with a line break; an offer too long.
    assert!(
        c.local_signal(&id, &CallSignal::Answer("v=0".into()), NOW)
            .is_err()
    );
    assert!(
        c.local_signal(&id, &CallSignal::Candidate("a\nb".into()), NOW)
            .is_err()
    );
    assert!(
        c.local_signal(&id, &CallSignal::Candidate(String::new()), NOW)
            .is_err()
    );
    assert!(
        c.local_signal(&id, &CallSignal::Offer("x".repeat(MAX_SDP_BYTES + 1)), NOW)
            .is_err()
    );
    assert!(
        c.local_signal(&id, &CallSignal::Offer(OFFER.into()), NOW)
            .is_ok()
    );
    // Not twice.
    assert!(
        c.local_signal(&id, &CallSignal::Offer(OFFER.into()), NOW)
            .is_err()
    );
    // A video call is made like a voice call; the offer says it is one.
    let mut v = Calls::default();
    let info = v.start(ROOM, PEER, "Bob", CallKind::Video, NOW).unwrap();
    assert_eq!(info.kind, CallKind::Video);
}

#[test]
fn an_invitation_that_was_never_sent_is_cancelled_without_a_word() {
    let mut c = Calls::default();
    let info = c.start(ROOM, PEER, "Bob", CallKind::Audio, NOW).unwrap();
    assert!(c.hangup(&info.id.0).is_empty());
    assert_eq!(c.len(), 0);
    // One that was sent says so.
    let mut c = Calls::default();
    let (id, _) = invited(&mut c);
    let a = c.hangup(&id);
    assert_eq!(sends(&a)[0].0, "m.call.hangup");
}

#[test]
fn hostile_candidates_are_bounded() {
    let mut c = Calls::default();
    let id = ringing(&mut c);
    let many: Vec<Value> = (0..500).map(|_| json!({"candidate": CAND})).collect();
    let mut taken = 0;
    for _ in 0..10 {
        let ev = event(
            "candidates",
            PEER,
            with(base(&id, "p1"), json!({"candidates": many})),
            5,
        );
        taken += emits(&c.on_event(&ev, &facts(NOW))).len();
    }
    assert!(taken <= MAX_REMOTE_CANDIDATES, "{taken}");
    let mut c = Calls::default();
    let id = ringing(&mut c);
    let odd = json!({"candidates": [
        {"candidate": "x".repeat(MAX_CANDIDATE_BYTES + 1)},
        {"candidate": "a\u{7}b"},
        {"candidate": 5},
        "text",
        {"sdpMid": "0"},
        {"candidate": format!("a={CAND}")},
    ]});
    let a = c.on_event(
        &event("candidates", PEER, with(base(&id, "p1"), odd), 5),
        &facts(NOW),
    );
    let e = emits(&a);
    assert_eq!(e.len(), 1);
    assert!(
        matches!(e[0], CallEvent::Signal { signal: CallSignal::Candidate(x), .. } if x == CAND)
    );
    // Not a list.
    let a = c.on_event(
        &event(
            "candidates",
            PEER,
            with(base(&id, "p1"), json!({"candidates": "x"})),
            5,
        ),
        &facts(NOW),
    );
    assert!(a.is_empty());
    // Early candidates before an answer are held to a bound.
    let mut c = Calls::default();
    let (id, _) = invited(&mut c);
    for _ in 0..10 {
        let ev = event(
            "candidates",
            PEER,
            with(base(&id, "p"), json!({"candidates": many})),
            5,
        );
        c.on_event(&ev, &facts(NOW));
    }
    let answer = event(
        "answer",
        PEER,
        with(
            base(&id, "p"),
            json!({"answer": {"type": "answer", "sdp": "v=0"}}),
        ),
        5,
    );
    let n = emits(&c.on_event(&answer, &facts(NOW))).len();
    assert!(n <= 2 + MAX_EARLY, "{n}");
}

#[test]
fn local_candidates_go_out_in_bounded_events() {
    let mut c = Calls::default();
    let (id, _) = invited(&mut c);
    let mut batches = 0;
    for i in 0..(PER_EVENT * 3 + 5) {
        let l = c
            .local_signal(&id, &CallSignal::Candidate(format!("candidate:{i}")), NOW)
            .unwrap_or_else(|e| panic!("{i}: {e}"));
        for (kind, content) in sends(&l.actions) {
            assert_eq!(kind, "m.call.candidates");
            assert!(content["candidates"].as_array().unwrap().len() <= PER_EVENT);
            batches += 1;
        }
    }
    assert!(batches >= 3);
}

#[test]
fn a_room_call_of_matrixrtc_is_only_a_hint() {
    let member = |sender: &str, content: Value, age: i64| {
        json!({
            "type": "org.matrix.msc3401.call.member",
            "sender": sender,
            "state_key": sender,
            "origin_server_ts": NOW - age,
            "content": content,
        })
    };
    let joined =
        json!({"application": "m.call", "call_id": "", "device_id": "D", "expires": 14_400_000});
    let mut c = Calls::default();
    let a = c.on_event(&member(PEER, joined.clone(), 1000), &facts(NOW));
    let e = emits(&a);
    assert!(matches!(
        e[0],
        CallEvent::Notice(n) if n.what == NoticeKind::InProgress && n.conversation.0 == ROOM && n.peer == "Bob"
    ));
    // A second member of the same call is not news; a refresh neither.
    let third = "@carol:example.invalid";
    assert!(
        c.on_event(&member(third, joined.clone(), 1000), &facts(NOW))
            .is_empty()
    );
    assert!(
        c.on_event(&member(PEER, joined.clone(), 500), &facts(NOW))
            .is_empty()
    );
    // Nobody left: the call ended.
    assert!(
        c.on_event(&member(third, json!({}), 10), &facts(NOW))
            .is_empty()
    );
    let a = c.on_event(&member(PEER, json!({}), 10), &facts(NOW));
    assert!(matches!(emits(&a)[0], CallEvent::Notice(n) if n.what == NoticeKind::Ended));
    // Old news, our own entries, strangers and plain events in an encrypted room do nothing.
    let mut c = Calls::default();
    assert!(
        c.on_event(&member(PEER, joined.clone(), 20_000_000), &facts(NOW))
            .is_empty()
    );
    assert!(
        c.on_event(&member(ME, joined.clone(), 10), &facts(NOW))
            .is_empty()
    );
    assert!(
        c.on_event(
            &member(PEER, joined.clone(), 10),
            &Facts {
                sender_joined: false,
                ..facts(NOW)
            }
        )
        .is_empty()
    );
    assert!(
        c.on_event(
            &member(PEER, joined.clone(), 10),
            &Facts {
                encrypted_room: true,
                ..facts(NOW)
            }
        )
        .is_empty()
    );
    // The legacy list form.
    let legacy = json!({"memberships": [{"application": "m.call", "device_id": "D"}]});
    let a = c.on_event(&member(PEER, legacy, 10), &facts(NOW));
    assert!(matches!(emits(&a)[0], CallEvent::Notice(n) if n.what == NoticeKind::InProgress));
    let a = c.on_event(&member(PEER, json!({"memberships": []}), 10), &facts(NOW));
    assert!(matches!(emits(&a)[0], CallEvent::Notice(n) if n.what == NoticeKind::Ended));
    // No call is created, nothing can be answered.
    assert_eq!(c.len(), 0);
}

#[test]
fn turn_servers_are_read_defensively() {
    let body = json!({
        "username": "1700000000:u", "password": "secret",
        "uris": ["turn:turn.example.invalid:3478?transport=udp", "turns:turn.example.invalid:5349?transport=tcp",
                 "http://evil.example.invalid/", "javascript:alert(1)", "turn:bad host", "stun:s.example.invalid"],
        "ttl": 86400,
    });
    let (servers, ttl) = turn_servers(body.to_string().as_bytes()).unwrap();
    assert_eq!(ttl, 86_400);
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].urls.len(), 3);
    assert_eq!(servers[0].username.as_deref(), Some("1700000000:u"));
    assert!(!format!("{:?}", servers[0]).contains("secret"));
    // A server without TURN answers `{}`: no servers, no error.
    assert_eq!(turn_servers(b"{}").unwrap().0.len(), 0);
    assert_eq!(turn_servers(br#"{"uris": []}"#).unwrap().0.len(), 0);
    // Garbage; a ttl that is huge is capped; texts that are too long are dropped.
    assert!(turn_servers(b"not json").is_none());
    let huge =
        json!({"uris": ["turn:t.example.invalid"], "ttl": u64::MAX, "password": "x".repeat(600)});
    let (s, ttl) = turn_servers(huge.to_string().as_bytes()).unwrap();
    assert_eq!(ttl, 86_400);
    assert!(s[0].credential.is_none());
    let urls: Vec<String> = (0..30)
        .map(|i| format!("turn:t{i}.example.invalid"))
        .collect();
    let (s, _) = turn_servers(json!({"uris": urls}).to_string().as_bytes()).unwrap();
    assert!(s[0].urls.len() <= whinchat_protocol::calls::MAX_ICE_URLS);
    assert!(whinchat_protocol::calls::ice_servers_are_sane(&s));
}

#[test]
fn random_ids_are_distinct_and_fit() {
    let a = random_id(24);
    let b = random_id(24);
    assert_ne!(a, b);
    assert!(valid_id(&a) && a.len() == 24);
    assert!(!valid_id("") && !valid_id(&"x".repeat(129)) && !valid_id("a\tb"));
}

#[test]
fn the_mid_is_read_from_the_sdp() {
    assert_eq!(mid_of(OFFER), "audio0");
    assert_eq!(mid_of("v=0\r\n"), "0");
    assert_eq!(mid_of("a=mid:\r\n"), "0");
    assert_eq!(mid_of(&format!("a=mid:{}\r\n", "x".repeat(100))), "0");
}

#[test]
fn a_long_multibyte_display_name_stays_within_the_call_text_limit() {
    // Found by the fuzzer: 200 characters of four bytes are 800 bytes, over `MAX_CALL_TEXT`,
    // and the wire refuses such an event.
    let long = "😀".repeat(300);
    let mut f = facts(NOW);
    f.sender_name = &long;
    let mut c = Calls::default();
    let a = c.on_event(
        &event("invite", PEER, invite_content("c1", "p1", OFFER), 1000),
        &f,
    );
    let e = emits(&a);
    assert!(matches!(e[0], CallEvent::Incoming(_)));
    assert!(e.iter().all(|e| e.is_sane()));
    let mut out = Calls::default();
    let info = out.start(ROOM, PEER, &long, CallKind::Audio, NOW).unwrap();
    assert!(info.is_sane());
}

#[test]
fn an_event_from_a_sender_longer_than_a_user_id_can_be_is_ignored() {
    // Found by the fuzzer: such a sender became the `peer` of a signal over `MAX_CALL_TEXT`,
    // which the wire refuses.
    let long = format!("@{}:example.invalid", "b".repeat(600));
    let mut c = Calls::default();
    let a = c.on_event(
        &event("invite", &long, invite_content("c1", "p1", OFFER), 1000),
        &facts(NOW),
    );
    assert!(emits(&a).is_empty() && sends(&a).is_empty());
    let (id, _) = invited(&mut c);
    let a = c.on_event(
        &event(
            "answer",
            &long,
            with(
                base(&id, "p9"),
                json!({"answer": {"type": "answer", "sdp": OFFER}}),
            ),
            1000,
        ),
        &facts(NOW),
    );
    assert!(emits(&a).is_empty());
}

fn negotiate(id: &str, party: &str, kind: &str, sdp: &str, age: i64) -> Value {
    event(
        "negotiate",
        PEER,
        with(
            base(id, party),
            json!({"lifetime": 10000, "description": {"type": kind, "sdp": sdp}}),
        ),
        age,
    )
}

/// An outgoing call that the peer's party `peerparty` answered.
fn answered_outgoing(c: &mut Calls) -> String {
    let (id, _) = invited(c);
    let answer = event(
        "answer",
        PEER,
        with(
            base(&id, "peerparty"),
            json!({"answer": {"type": "answer", "sdp": "v=0\r\n"}}),
        ),
        100,
    );
    assert!(!emits(&c.on_event(&answer, &facts(NOW))).is_empty());
    id
}

#[test]
fn an_ice_restart_of_ours_travels_as_negotiate_and_takes_the_answer_once() {
    let mut c = Calls::default();
    let id = answered_outgoing(&mut c);
    let local = c
        .local_signal(&id, &CallSignal::Offer(OFFER.into()), NOW)
        .unwrap();
    let sent = sends(&local.actions);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "m.call.negotiate");
    let n = sent[0].1;
    assert_eq!(n["version"], "1");
    assert_eq!(n["call_id"], id.as_str());
    assert_eq!(n["lifetime"], NEGOTIATE_LIFETIME_MS);
    assert_eq!(n["description"]["type"], "offer");
    assert_eq!(n["description"]["sdp"], OFFER);
    // The candidates of the new round go out as before.
    let l = c
        .local_signal(&id, &CallSignal::EndOfCandidates, NOW)
        .unwrap();
    assert_eq!(sends(&l.actions)[0].0, "m.call.candidates");
    // Another party's answer does nothing; the peer's is handed over, once.
    assert!(
        c.on_event(
            &negotiate(&id, "other", "answer", "v=0\r\n", 10),
            &facts(NOW)
        )
        .is_empty()
    );
    let a = c.on_event(
        &negotiate(&id, "peerparty", "answer", "v=0\r\n", 10),
        &facts(NOW),
    );
    assert!(matches!(
        emits(&a)[..],
        [CallEvent::Signal { signal: CallSignal::Answer(s), .. }] if s == "v=0\r\n"
    ));
    assert!(
        c.on_event(
            &negotiate(&id, "peerparty", "answer", "v=0\r\n", 10),
            &facts(NOW)
        )
        .is_empty(),
        "no answer is awaited any more"
    );
}

#[test]
fn the_peers_new_offer_is_handed_over_and_answered_with_negotiate() {
    let mut c = Calls::default();
    let id = ringing(&mut c);
    c.accept(&id, NOW).unwrap();
    let l = c
        .local_signal(&id, &CallSignal::Answer("v=0\r\n".into()), NOW)
        .unwrap();
    assert_eq!(sends(&l.actions)[0].0, "m.call.answer");
    // No renegotiation from the peer yet: a second answer does not fit.
    let e = c
        .local_signal(&id, &CallSignal::Answer("v=0\r\n".into()), NOW)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    let a = c.on_event(&negotiate(&id, "p1", "offer", OFFER, 10), &facts(NOW));
    assert!(matches!(
        emits(&a)[..],
        [CallEvent::Signal { signal: CallSignal::Offer(s), peer, .. }] if s == OFFER && peer == PEER
    ));
    let l = c
        .local_signal(&id, &CallSignal::Answer("v=1\r\n".into()), NOW)
        .unwrap();
    let sent = sends(&l.actions);
    assert_eq!(sent[0].0, "m.call.negotiate");
    assert_eq!(sent[0].1["description"]["type"], "answer");
    assert_eq!(sent[0].1["description"]["sdp"], "v=1\r\n");
    // Answered once; the next answer needs the next offer.
    assert!(
        c.local_signal(&id, &CallSignal::Answer("v=1\r\n".into()), NOW)
            .is_err()
    );
}

#[test]
fn a_hostile_or_stale_negotiate_is_ignored() {
    let mut c = Calls::default();
    let id = ringing(&mut c);
    c.accept(&id, NOW).unwrap();
    c.local_signal(&id, &CallSignal::Answer("v=0\r\n".into()), NOW)
        .unwrap();
    let good = base(&id, "p1");
    let cases = [
        // Past its lifetime, without one, with none left.
        negotiate(&id, "p1", "offer", OFFER, 10_000),
        event(
            "negotiate",
            PEER,
            with(
                good.clone(),
                json!({"description": {"type": "offer", "sdp": OFFER}}),
            ),
            10,
        ),
        event(
            "negotiate",
            PEER,
            with(
                good.clone(),
                json!({"lifetime": 0, "description": {"type": "offer", "sdp": OFFER}}),
            ),
            10,
        ),
        // Another party, an answer nobody waits for, a type that is not one, no SDP, too much.
        negotiate(&id, "p2", "offer", OFFER, 10),
        negotiate(&id, "p1", "answer", OFFER, 10),
        negotiate(&id, "p1", "pranswer", OFFER, 10),
        negotiate(&id, "p1", "offer", "", 10),
        negotiate(&id, "p1", "offer", &"x".repeat(MAX_SDP_BYTES + 1), 10),
        event(
            "negotiate",
            PEER,
            with(
                good.clone(),
                json!({"lifetime": 10000, "description": "v=0"}),
            ),
            10,
        ),
        event(
            "negotiate",
            PEER,
            with(good, json!({"lifetime": 10000})),
            10,
        ),
    ];
    for e in cases {
        assert!(c.on_event(&e, &facts(NOW)).is_empty(), "{e}");
    }
    // Somebody else in the room, or an event from another room, does not move the call.
    let mut other = negotiate(&id, "p1", "offer", OFFER, 10);
    other["sender"] = json!("@mallory:example.invalid");
    assert!(c.on_event(&other, &facts(NOW)).is_empty());
    let elsewhere = Facts {
        room: "!other:example.invalid",
        ..facts(NOW)
    };
    assert!(
        c.on_event(&negotiate(&id, "p1", "offer", OFFER, 10), &elsewhere)
            .is_empty()
    );
    // A peer that renegotiates without end is cut off.
    for _ in 0..MAX_NEGOTIATIONS {
        assert_eq!(
            emits(&c.on_event(&negotiate(&id, "p1", "offer", OFFER, 10), &facts(NOW))).len(),
            1
        );
    }
    assert!(
        c.on_event(&negotiate(&id, "p1", "offer", OFFER, 10), &facts(NOW))
            .is_empty()
    );
}
