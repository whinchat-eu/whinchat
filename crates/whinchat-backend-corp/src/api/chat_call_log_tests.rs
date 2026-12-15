// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Call history rows' edge cases: a call placed to one person in a chat,
//! a missed call's caller, durations as text, a transfer's transferor.

use super::*;
use serde_json::json;

const ME: &str = "8:orgid:me";

fn parse(v: serde_json::Value) -> Option<CallRecord> {
    parse_call_log("m1", &v, ME).map(|p| p.record)
}

#[test]
fn a_call_placed_to_one_person_names_them_and_text_durations_count() {
    let r = parse(json!({
        "callDirection": "Outgoing", "startTime": "2026-12-11T10:00:00Z",
        "callState": "accepted", "callType": "twoParty", "callId": "c1",
        "participantList": [{"id": ME}, {"id": "8:orgid:ann", "displayName": "Ann"}, {"id": "28:bot"}],
        "durationInSeconds": "12.5",
    }))
    .unwrap();
    assert_eq!(
        (r.peer_mri.as_str(), r.peer_name.as_str()),
        ("8:orgid:ann", "Ann")
    );
    assert_eq!(r.duration_ms, 12_500);
    assert_eq!(r.direction, "outgoing");
    assert!(!r.is_group);
}

#[test]
fn a_missed_calls_caller_is_its_person() {
    let r = parse(json!({
        "callDirection": "Incoming", "startTime": "2026-12-11T10:00:00Z",
        "callState": "missed", "callType": "twoParty", "callId": "c2",
        "originatorParticipant": {"id": "8:orgid:bob", "displayName": "Bob"},
        "connectTime": "bad", "endTime": "2026-12-11T10:01:00Z",
    }))
    .unwrap();
    assert_eq!(r.peer_name, "Bob");
    assert_eq!(r.duration_ms, 0, "an unreadable connect time");
    // Neither end known and not missed: no person.
    let r = parse(json!({
        "callDirection": "Incoming", "startTime": "2026-12-11T10:00:00Z",
        "callState": "accepted", "callType": "twoParty",
        "participantList": [{"id": "8:orgid:x"}, {"id": "8:orgid:y"}],
    }))
    .unwrap();
    assert!(r.peer_mri.is_empty());
}

#[test]
fn a_transfers_transferor_is_kept_unless_it_is_someone_already_shown() {
    let base = |transferor: serde_json::Value| {
        json!({
            "callDirection": "Incoming", "startTime": "2026-12-11T10:00:00Z",
            "callState": "accepted", "callType": "twoParty",
            "originatorParticipant": {"id": "8:orgid:bob", "displayName": "Bob"},
            "targetParticipant": {"id": ME},
            "callAttributes": {"transferor": transferor},
        })
    };
    let r = parse(base(json!({"id": "8:orgid:cat", "displayName": "Cat"}))).unwrap();
    assert_eq!(r.transferor_name, "Cat");
    for who in [ME, "8:orgid:bob", "28:bot", ""] {
        let r = parse(base(json!({"id": who}))).unwrap();
        assert!(r.transferor_mri.is_empty(), "{who}");
    }
}
