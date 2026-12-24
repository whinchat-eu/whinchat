// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hints about calls, read from chat pushes.
//!
//! This program takes no part in Teams calls. The chat service still says, as a message of type
//! `Event/Call` in the chat, that a call started or ended there (`callStarted`, `<ended/>`, with
//! the duration of the call; a call that ended with no duration is how Teams itself shows a
//! missed one). Those messages become [`CallNotice`]s: information the interface shows as
//! "call on Teams, answer in the Teams app". No call is created, nothing can be accepted or
//! declined, and no device is opened.
//!
//! The calling socket of a personal account (the one on which a call rings) stays off in this
//! program (`ListenOptions::CHAT_ONLY`): an endpoint that rings but cannot answer would hold
//! the call hostage from the person's other devices.
//!
//! The text of the push is untrusted: the name is cut, stripped of control characters and
//! bounded, and a push that does not name a chat says nothing.

use serde_json::Value;
use whinchat_protocol::calls::MAX_CALL_TEXT;
use whinchat_protocol::{CallKind, CallNotice, ConversationId, NoticeKind};

use crate::event_hub::{chat_events, event_conversation_id};

/// The longest name kept, in characters.
const MAX_NAME_CHARS: usize = 100;

/// The text between `<tag>` and the next `<`.
fn xml_text(content: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    content
        .split(&open)
        .nth(1)
        .and_then(|rest| rest.split('<').next())
        .map(|t| t.trim().to_string())
}

/// A name as someone's client sent it, safe to show: no control characters,
/// none that reorder or hide text, at most [`MAX_NAME_CHARS`].
pub(crate) fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{061C}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
        })
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

/// The hints a chat push holds. `me` is the account's id: calls of the account itself (started on
/// another device) are not news.
#[must_use]
pub fn notices(json: &str, me: Option<&str>) -> Vec<CallNotice> {
    chat_events(json)
        .iter()
        .filter_map(|ev| notice_of(ev, me))
        .collect()
}

fn notice_of(ev: &Value, me: Option<&str>) -> Option<CallNotice> {
    if ev.get("resourceType")?.as_str()? != "NewMessage" {
        return None;
    }
    let r = ev.get("resource")?;
    if !r
        .get("messagetype")?
        .as_str()?
        .eq_ignore_ascii_case("Event/Call")
    {
        return None;
    }
    // An edit or a deletion of the message says nothing new.
    if r.get("skypeeditedid").is_some()
        || r.get("deletetime").is_some()
        || r.pointer("/properties/deletetime").is_some()
    {
        return None;
    }
    let conversation = event_conversation_id(ev)?;
    // The interface takes a longer id as a broken frame (`CallNotice::is_sane`).
    if !(conversation.starts_with("19:") || conversation.starts_with("8:"))
        || conversation.len() > MAX_CALL_TEXT
    {
        return None;
    }
    let from = r
        .get("from")
        .and_then(Value::as_str)
        .and_then(|f| f.rsplit("/contacts/").next())
        .unwrap_or_default();
    if me.is_some_and(|m| !from.is_empty() && m.eq_ignore_ascii_case(from)) {
        return None;
    }
    let content = r.get("content")?.as_str()?;
    let what = if content.contains("<ended/>") {
        let seconds: u64 = xml_text(content, "duration")
            .and_then(|d| d.parse().ok())
            .unwrap_or(0);
        if seconds == 0 {
            NoticeKind::Missed
        } else {
            NoticeKind::Ended
        }
    } else if content.contains("callStarted") || content.contains("<partlist") {
        NoticeKind::InProgress
    } else {
        return None;
    };
    let name = r
        .get("imdisplayname")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .or_else(|| xml_text(content, "displayName"))
        .unwrap_or_default();
    // The id comes from the push unbounded; the wire refuses one above its limit.
    Some(CallNotice {
        conversation: ConversationId(conversation),
        // Whether the call carries video is not in the message; audio is the placeholder.
        kind: CallKind::Audio,
        peer: clean_name(&name),
        what,
    })
    .filter(CallNotice::is_sane)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ME: &str = "8:orgid:me";

    fn push(content: &str, from: &str, extra: Value) -> String {
        let mut resource = json!({
            "id": "100", "messagetype": "Event/Call", "content": content,
            "from": format!("https://x/v1/users/ME/contacts/{from}"),
            "imdisplayname": "Ann",
            "conversationLink": "https://x/v1/users/ME/conversations/19:chat@thread.v2",
        });
        resource
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({"resourceType": "NewMessage", "resource": resource}).to_string()
    }

    #[test]
    fn a_started_call_is_a_hint_that_one_is_going_on() {
        let started = "<partlist type=\"started\" alt=\"\"><part identity=\"8:orgid:ann\"><name>8:orgid:ann</name></part></partlist><callEventType>callStarted</callEventType><callId>c1</callId>";
        let n = notices(&push(started, "8:orgid:ann", json!({})), Some(ME));
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].what, NoticeKind::InProgress);
        assert_eq!(n[0].peer, "Ann");
        assert_eq!(n[0].conversation.0, "19:chat@thread.v2");
        assert_eq!(n[0].kind, CallKind::Audio);
    }

    #[test]
    fn a_call_in_a_channel_post_is_a_hint_for_the_channel() {
        let started = "<partlist alt=\"\"></partlist><callEventType>callStarted</callEventType>";
        let link = json!({"conversationLink": "https://x/v1/users/ME/conversations/19:c@thread.tacv2;messageid=1"});
        let n = notices(&push(started, "8:orgid:ann", link), Some(ME));
        assert_eq!(n[0].conversation.0, "19:c@thread.tacv2");
    }

    #[test]
    fn an_ended_call_is_ended_and_one_without_duration_is_missed() {
        let ended = "<ended/><partlist alt=\"\" count=\"2\"><part identity=\"8:orgid:ann\"><duration>134</duration></part></partlist><callEventType>callEnded</callEventType><callId>c1</callId>";
        let n = notices(&push(ended, "8:orgid:ann", json!({})), Some(ME));
        assert_eq!(n[0].what, NoticeKind::Ended);
        let missed = "<ended/><partlist><part><duration>0</duration></part></partlist>";
        let n = notices(&push(missed, "8:orgid:ann", json!({})), Some(ME));
        assert_eq!(n[0].what, NoticeKind::Missed);
        let n = notices(&push("<ended/>", "8:orgid:ann", json!({})), Some(ME));
        assert_eq!(n[0].what, NoticeKind::Missed);
    }

    #[test]
    fn a_batch_gives_one_hint_per_call_message() {
        let one = |content: &str| {
            json!({"resourceType": "NewMessage", "resource": {
                "id": "1", "messagetype": "Event/Call", "content": content,
                "from": "https://x/contacts/8:orgid:ann",
                "conversationLink": "https://x/v1/users/ME/conversations/19:a@thread.v2"}})
        };
        let batch = json!({"eventMessages": [
            {"resourceType": "ThreadUpdate", "resource": {}},
            one("<partlist alt=\"\"></partlist>"),
            one("<ended/>"),
        ]});
        let n = notices(&batch.to_string(), Some(ME));
        assert_eq!(
            n.iter().map(|x| x.what).collect::<Vec<_>>(),
            [NoticeKind::InProgress, NoticeKind::Missed]
        );
    }

    #[test]
    fn what_is_not_a_call_of_someone_else_in_a_chat_says_nothing() {
        let started = "<partlist alt=\"\"></partlist><callEventType>callStarted</callEventType>";
        // Our own call (from another device).
        assert!(notices(&push(started, ME, json!({})), Some(ME)).is_empty());
        assert!(notices(&push(started, "8:ORGID:ME", json!({})), Some(ME)).is_empty());
        // An edit, a deletion, another message type, a message of no call, a stream.
        assert!(
            notices(
                &push(started, "8:orgid:ann", json!({"skypeeditedid": "1"})),
                Some(ME)
            )
            .is_empty()
        );
        assert!(
            notices(
                &push(started, "8:orgid:ann", json!({"deletetime": "1"})),
                Some(ME)
            )
            .is_empty()
        );
        assert!(
            notices(
                &push(started, "8:orgid:ann", json!({"messagetype": "Text"})),
                Some(ME)
            )
            .is_empty()
        );
        assert!(notices(&push("hello", "8:orgid:ann", json!({})), Some(ME)).is_empty());
        let stream =
            json!({"conversationLink": "https://x/v1/users/ME/conversations/48:notifications"});
        assert!(notices(&push(started, "8:orgid:ann", stream), Some(ME)).is_empty());
        // Not JSON, not an object, no content.
        for text in [
            "",
            "nonsense",
            "[]",
            "{}",
            "{\"resourceType\":\"NewMessage\"}",
        ] {
            assert!(notices(text, Some(ME)).is_empty(), "{text}");
        }
    }

    #[test]
    fn names_are_cut_and_cleaned() {
        let started = "<partlist alt=\"\"></partlist>";
        let long = "A".repeat(500);
        let n = notices(
            &push(started, "8:orgid:ann", json!({"imdisplayname": long})),
            None,
        );
        assert_eq!(n[0].peer.chars().count(), MAX_NAME_CHARS);
        let n = notices(
            &push(
                started,
                "8:orgid:ann",
                json!({"imdisplayname": "A\u{0}\u{7}n\nn"}),
            ),
            None,
        );
        assert_eq!(n[0].peer, "Ann");
        // No display name on the message: the one in the content, else none.
        let c = "<partlist alt=\"\"></partlist><displayName>Cy</displayName>";
        let n = notices(&push(c, "8:orgid:ann", json!({"imdisplayname": ""})), None);
        assert_eq!(n[0].peer, "Cy");
        let n = notices(
            &push(started, "8:orgid:ann", json!({"imdisplayname": ""})),
            None,
        );
        assert_eq!(n[0].peer, "");
        assert!(n[0].is_sane());
    }

    #[test]
    fn a_call_in_a_chat_with_a_too_long_id_says_nothing() {
        let started = "<partlist alt=\"\"></partlist>";
        let link = |id: &str| json!({"conversationLink": format!("https://x/v1/users/ME/conversations/{id}")});
        let long = format!("19:{}@thread.v2", "a".repeat(600));
        assert!(notices(&push(started, "8:orgid:ann", link(&long)), Some(ME)).is_empty());
        let fine = notices(
            &push(started, "8:orgid:ann", link("19:b@thread.v2")),
            Some(ME),
        );
        assert_eq!(fine[0].conversation.0, "19:b@thread.v2");
    }

    #[test]
    fn a_chat_id_the_interface_would_refuse_says_nothing() {
        let started = "<partlist alt=\"\"></partlist>";
        let link = |id: &str| json!({"conversationLink": format!("https://x/conversations/{id}")});
        let long = format!("19:{}@thread.v2", "a".repeat(MAX_CALL_TEXT));
        assert!(notices(&push(started, "8:orgid:ann", link(&long)), Some(ME)).is_empty());
        let edge = format!("19:{}", "a".repeat(MAX_CALL_TEXT - 3));
        let n = notices(&push(started, "8:orgid:ann", link(&edge)), Some(ME));
        assert!(n.len() == 1 && n[0].is_sane());
    }
}
