// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hints about calls, read from TDLib's updates and call messages.
//!
//! This program takes no part in Telegram calls: TDLib's call API (`acceptCall`, `discardCall`,
//! the key exchange and the Telegram call protocol) is deliberately not used, so a call that
//! rings here is a *hint* only ("incoming call on Telegram, answer in the Telegram app"). The
//! hints are `CallEvent::Notice`s: no call exists, nothing can be accepted or declined, no
//! device is opened. What decides:
//!
//! * `updateNewCall` / `updateCall` of an incoming call (`is_outgoing` false): pending is
//!   "ringing", an exchange of keys or a ready call is "in progress" (somebody, perhaps another
//!   device of this account, answered), a discarded call is "missed" (reason missed) or "ended".
//!   Outgoing calls (started in another Telegram program of this account) say nothing.
//! * `messageCall`, the service message a call leaves in the chat: the same end states, for an
//!   incoming call.
//!
//! Everything TDLib sends is untrusted (a bad client library, a replayed update): the ids are
//! numbers or nothing, the names are cut, the table of calls seen is bounded.

use std::collections::HashMap;

use serde_json::Value;
use whinchat_protocol::{CallKind, CallNotice, ConversationId, NoticeKind};

use crate::decode::{kind, num};

/// The most calls remembered at once (one hint per stage of each).
const MAX_SEEN: usize = 32;
/// The longest name kept, in characters.
const MAX_NAME_CHARS: usize = 100;

/// Where a call was last seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Ringing,
    InProgress,
}

/// The calls seen, by TDLib's call id.
#[derive(Default)]
pub struct Seen(HashMap<i64, Stage>);

fn clean(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

fn kind_of(video: bool) -> CallKind {
    if video {
        CallKind::Video
    } else {
        CallKind::Audio
    }
}

/// `updateNewCall` and `updateCall`. `name` gives the name of a user. A private chat has the
/// number of its user as its chat id, which is the conversation of the hint.
pub fn from_update(v: &Value, seen: &mut Seen, name: &dyn Fn(i64) -> String) -> Option<CallNotice> {
    if !matches!(kind(v), "updateNewCall" | "updateCall") {
        return None;
    }
    let call = &v["call"];
    // An outgoing call is one this account placed in another Telegram program.
    if call["is_outgoing"].as_bool() != Some(false) {
        return None;
    }
    let (id, user) = (num(&call["id"])?, num(&call["user_id"])?);
    let video = call["is_video"].as_bool().unwrap_or(false);
    let state = &call["state"];
    let what = match kind(state) {
        "callStatePending" => {
            if seen.0.contains_key(&id) {
                return None;
            }
            seen.0.insert(id, Stage::Ringing);
            NoticeKind::Ringing
        }
        "callStateExchangingKeys" | "callStateReady" => {
            if seen.0.get(&id) == Some(&Stage::InProgress) {
                return None;
            }
            seen.0.insert(id, Stage::InProgress);
            NoticeKind::InProgress
        }
        "callStateDiscarded" => {
            // Only a call that was shown ends a hint; a call that ended before anybody heard
            // of it (a replayed update) is no news.
            seen.0.remove(&id)?;
            if kind(&state["reason"]) == "callDiscardReasonMissed" {
                NoticeKind::Missed
            } else {
                NoticeKind::Ended
            }
        }
        "callStateError" => {
            seen.0.remove(&id)?;
            NoticeKind::Ended
        }
        // Hanging up is on its way to the end.
        _ => return None,
    };
    if seen.0.len() > MAX_SEEN {
        seen.0.clear();
    }
    Some(CallNotice {
        conversation: ConversationId(user.to_string()),
        kind: kind_of(video),
        peer: clean(&name(user)),
        what,
    })
}

/// A new `messageCall` of an incoming call: how it ended.
pub fn from_message(m: &Value, name: &dyn Fn(i64) -> String) -> Option<CallNotice> {
    let c = &m["content"];
    if kind(c) != "messageCall" || m["is_outgoing"].as_bool() != Some(false) {
        return None;
    }
    let chat = num(&m["chat_id"])?;
    let user = num(&m["sender_id"]["user_id"]);
    let what = if kind(&c["discard_reason"]) == "callDiscardReasonMissed" {
        NoticeKind::Missed
    } else {
        NoticeKind::Ended
    };
    Some(CallNotice {
        conversation: ConversationId(chat.to_string()),
        kind: kind_of(c["is_video"].as_bool().unwrap_or(false)),
        peer: user.map(name).map(|n| clean(&n)).unwrap_or_default(),
        what,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn name(user: i64) -> String {
        format!("User {user}")
    }

    fn call(update: &str, id: i64, state: Value, outgoing: bool) -> Value {
        json!({"@type": update, "call": {"@type": "call", "id": id, "user_id": 2000,
            "is_outgoing": outgoing, "is_video": false, "state": state}})
    }

    fn pending() -> Value {
        json!({"@type": "callStatePending", "is_created": true, "is_received": false})
    }

    fn discarded(reason: &str) -> Value {
        json!({"@type": "callStateDiscarded", "reason": {"@type": reason}, "need_rating": false})
    }

    #[test]
    fn an_incoming_call_rings_then_is_missed() {
        let mut seen = Seen::default();
        let n = from_update(
            &call("updateNewCall", 7, pending(), false),
            &mut seen,
            &name,
        )
        .unwrap();
        assert_eq!(n.what, NoticeKind::Ringing);
        assert_eq!(n.conversation.0, "2000");
        assert_eq!(n.peer, "User 2000");
        assert_eq!(n.kind, CallKind::Audio);
        // The same state again (is_received) says nothing.
        assert!(from_update(&call("updateCall", 7, pending(), false), &mut seen, &name).is_none());
        let n = from_update(
            &call("updateCall", 7, discarded("callDiscardReasonMissed"), false),
            &mut seen,
            &name,
        )
        .unwrap();
        assert_eq!(n.what, NoticeKind::Missed);
        // The end of a call that is not known says nothing.
        assert!(
            from_update(
                &call("updateCall", 7, discarded("callDiscardReasonMissed"), false),
                &mut seen,
                &name
            )
            .is_none()
        );
    }

    #[test]
    fn an_answered_call_is_in_progress_once_and_then_ended() {
        let mut seen = Seen::default();
        let mut video = call("updateNewCall", 8, pending(), false);
        video["call"]["is_video"] = json!(true);
        assert_eq!(
            from_update(&video, &mut seen, &name).unwrap().kind,
            CallKind::Video
        );
        let ex = json!({"@type": "callStateExchangingKeys"});
        let ready = json!({"@type": "callStateReady", "protocol": {}, "servers": [], "encryption_key": "AAAA"});
        let n = from_update(&call("updateCall", 8, ex, false), &mut seen, &name).unwrap();
        assert_eq!(n.what, NoticeKind::InProgress);
        assert!(from_update(&call("updateCall", 8, ready, false), &mut seen, &name).is_none());
        let n = from_update(
            &call("updateCall", 8, discarded("callDiscardReasonHungUp"), false),
            &mut seen,
            &name,
        )
        .unwrap();
        assert_eq!(n.what, NoticeKind::Ended);
    }

    #[test]
    fn outgoing_calls_and_odd_updates_say_nothing() {
        let mut seen = Seen::default();
        assert!(
            from_update(&call("updateNewCall", 1, pending(), true), &mut seen, &name).is_none()
        );
        let mut no_flag = call("updateNewCall", 1, pending(), false);
        no_flag["call"]["is_outgoing"] = Value::Null;
        assert!(from_update(&no_flag, &mut seen, &name).is_none());
        let mut no_user = call("updateNewCall", 1, pending(), false);
        no_user["call"]["user_id"] = json!("x");
        assert!(from_update(&no_user, &mut seen, &name).is_none());
        for v in [
            json!({}),
            json!({"@type": "updateNewCall"}),
            json!("x"),
            json!(null),
        ] {
            assert!(from_update(&v, &mut seen, &name).is_none());
        }
        let hanging = json!({"@type": "callStateHangingUp"});
        assert!(from_update(&call("updateCall", 9, hanging, false), &mut seen, &name).is_none());
        assert!(from_update(&json!({"@type": "updateUser"}), &mut seen, &name).is_none());
    }

    #[test]
    fn the_table_of_calls_stays_bounded_and_names_are_cut() {
        let mut seen = Seen::default();
        for id in 0..500 {
            let _ = from_update(
                &call("updateNewCall", id, pending(), false),
                &mut seen,
                &name,
            );
            assert!(seen.0.len() <= MAX_SEEN + 1);
        }
        let long = |_: i64| "N\u{7}".repeat(500);
        let n = from_update(
            &call("updateNewCall", 9999, pending(), false),
            &mut seen,
            &long,
        )
        .unwrap();
        assert_eq!(n.peer.chars().count(), MAX_NAME_CHARS);
        assert!(n.is_sane());
    }

    fn message(reason: &str, outgoing: bool) -> Value {
        json!({"@type": "message", "id": 5, "chat_id": 2000, "is_outgoing": outgoing,
            "sender_id": {"@type": "messageSenderUser", "user_id": 2000},
            "content": {"@type": "messageCall", "is_video": true,
                "discard_reason": {"@type": reason}, "duration": 0}})
    }

    #[test]
    fn the_service_message_of_a_call_is_a_hint_for_an_incoming_call_only() {
        let n = from_message(&message("callDiscardReasonMissed", false), &name).unwrap();
        assert_eq!((n.what, n.kind), (NoticeKind::Missed, CallKind::Video));
        assert_eq!(n.conversation.0, "2000");
        let n = from_message(&message("callDiscardReasonHungUp", false), &name).unwrap();
        assert_eq!(n.what, NoticeKind::Ended);
        assert!(from_message(&message("callDiscardReasonMissed", true), &name).is_none());
        let text = json!({"@type": "message", "chat_id": 1, "is_outgoing": false,
            "content": {"@type": "messageText"}});
        assert!(from_message(&text, &name).is_none());
        assert!(from_message(&json!({}), &name).is_none());
    }
}
