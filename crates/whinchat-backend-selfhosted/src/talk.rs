// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Talk REST API's data (OCS v2 JSON) and its mapping to the protocol
//! types. Pure functions, no I/O.

use serde::Deserialize;
use serde_json::Value;
use whinchat_protocol::{
    AccountId, Conversation, ConversationId, ConversationKind, Error, ErrorKind, Message,
    MessageId, Presence, Result, Sender,
};

/// `{"ocs":{"meta":{..},"data":T}}`.
#[derive(Deserialize)]
struct Ocs<T> {
    ocs: OcsBody<T>,
}

#[derive(Deserialize)]
struct OcsBody<T> {
    data: T,
}

/// The `data` of an OCS answer.
pub fn ocs_data<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T> {
    serde_json::from_slice::<Ocs<T>>(body)
        .map(|o| o.ocs.data)
        .map_err(|_| Error::new(ErrorKind::Service, "The server's answer was not understood"))
}

/// A room as `GET .../api/v4/room` lists it.
#[derive(Deserialize)]
pub struct Room {
    pub token: String,
    #[serde(rename = "type", default)]
    pub kind: i64,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "displayName", default)]
    pub display_name: String,
    #[serde(rename = "unreadMessages", default)]
    pub unread: u32,
    /// Seconds since the epoch.
    #[serde(rename = "lastActivity", default)]
    pub last_activity: i64,
    /// An object, or an empty array when the room has no message.
    #[serde(rename = "lastMessage", default)]
    pub last_message: Value,
    /// 1 always, 2 on mention, 3 never.
    #[serde(rename = "notificationLevel", default)]
    pub notification_level: i64,
}

/// A chat message as `GET .../api/v1/chat/{token}` gives it.
#[derive(Deserialize)]
pub struct ChatMessage {
    pub id: i64,
    #[serde(default)]
    pub token: String,
    #[serde(rename = "actorType", default)]
    pub actor_type: String,
    #[serde(rename = "actorId", default)]
    pub actor_id: String,
    #[serde(rename = "actorDisplayName", default)]
    pub actor_display_name: String,
    /// Seconds since the epoch.
    #[serde(default)]
    pub timestamp: i64,
    #[serde(default)]
    pub message: String,
    /// An object, or an empty array.
    #[serde(rename = "messageParameters", default)]
    pub parameters: Value,
    #[serde(rename = "messageType", default)]
    pub message_type: String,
    #[serde(rename = "systemMessage", default)]
    pub system_message: String,
}

impl ChatMessage {
    /// System messages that only carry bookkeeping (reactions, deletions).
    pub fn is_noise(&self) -> bool {
        matches!(
            self.system_message.as_str(),
            "reaction" | "reaction_deleted" | "reaction_revoked" | "message_deleted"
        )
    }
}

/// The text of a message with its placeholders (`{mention-user1}`,
/// `{file}`) replaced by names, and the names of the attached files.
pub fn render(m: &ChatMessage) -> (String, Vec<String>) {
    if m.message_type == "comment_deleted" {
        return ("Message deleted".into(), Vec::new());
    }
    let mut attachments = Vec::new();
    let mut text = String::with_capacity(m.message.len());
    let mut rest = m.message.as_str();
    while let Some(open) = rest.find('{') {
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let key_end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(after.len());
        let key = &after[..key_end];
        let param = (after[key_end..].starts_with('}') && !key.is_empty())
            .then(|| m.parameters.get(key))
            .flatten()
            .filter(|p| p.is_object());
        if let Some(p) = param {
            let name = p.get("name").and_then(Value::as_str).unwrap_or_default();
            match p.get("type").and_then(Value::as_str) {
                Some("file") => {
                    // (A name from the server is data: safe for display and
                    // for a file system alike.)
                    let name = whinchat_protocol::sanitize_filename(name);
                    text.push_str(&name);
                    attachments.push(name);
                }
                _ if key.starts_with("mention") => {
                    text.push('@');
                    text.push_str(name);
                }
                _ => text.push_str(name),
            }
            rest = &after[key_end + 1..];
        } else {
            text.push('{');
            rest = after;
        }
    }
    text.push_str(rest);
    // A message that is only a file shows no text besides the attachment.
    if !attachments.is_empty() && m.message.trim() == "{file}" {
        text.clear();
    }
    (text, attachments)
}

/// Seconds from the server as milliseconds; a value that is not a plausible
/// time (zero, negative, too large) is dropped.
fn secs_to_ms(secs: i64) -> Option<i64> {
    secs.checked_mul(1000).filter(|ms| *ms > 0)
}

pub fn message_from(m: &ChatMessage, token: &str, me: &str) -> Message {
    let (text, attachments) = render(m);
    let is_user = m.actor_type == "users";
    Message {
        id: MessageId(m.id.to_string()),
        conversation: ConversationId(if m.token.is_empty() { token } else { &m.token }.to_string()),
        sender: Sender {
            id: (!m.actor_id.is_empty()).then(|| AccountId(m.actor_id.clone())),
            name: m.actor_display_name.clone(),
        },
        text,
        sent_at_ms: secs_to_ms(m.timestamp),
        attachments,
        attachment_info: crate::attachments::infos(m),
        from_me: is_user && m.actor_id == me,
        ..Default::default()
    }
}

fn preview(text: &str, attachments: &[String]) -> Option<String> {
    let t = if text.is_empty() {
        attachments.first().cloned().unwrap_or_default()
    } else {
        text.to_string()
    };
    let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty()).then(|| t.chars().take(120).collect())
}

/// The last message of a room, when it has one.
pub fn last_message(r: &Room) -> Option<ChatMessage> {
    r.last_message
        .is_object()
        .then(|| serde_json::from_value(r.last_message.clone()).ok())
        .flatten()
}

pub fn conversation_from(r: &Room) -> Conversation {
    let kind = match r.kind {
        1 | 5 => ConversationKind::Direct,
        3 => ConversationKind::Channel,
        6 => ConversationKind::Notes,
        _ => ConversationKind::Group,
    };
    let title = [&r.display_name, &r.name]
        .into_iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| r.token.clone());
    let preview = last_message(r).and_then(|m| {
        let (text, att) = render(&m);
        preview(&text, &att)
    });
    Conversation {
        id: ConversationId(r.token.clone()),
        title,
        kind,
        last_activity_ms: secs_to_ms(r.last_activity),
        preview,
        muted: r.notification_level == 3,
        unread: r.unread,
    }
}

/// Talk's `statusType` as a presence.
pub fn presence_from(status: &str) -> Presence {
    match status {
        "online" => Presence::Available,
        "away" => Presence::Away,
        "dnd" => Presence::DoNotDisturb,
        "busy" => Presence::Busy,
        "invisible" | "offline" => Presence::Offline,
        _ => Presence::Unknown,
    }
}

/// The `statusType` to set for a presence; `None` has no equivalent (the
/// caller treats it as unsupported).
pub fn status_for(p: Presence) -> Option<&'static str> {
    Some(match p {
        Presence::Available => "online",
        Presence::Away | Presence::BeRightBack => "away",
        Presence::Busy | Presence::DoNotDisturb => "dnd",
        Presence::Offline => "invisible",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(v: Value) -> ChatMessage {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn mentions_become_readable_text() {
        let m = msg(json!({
            "id": 7, "message": "Hi {mention-user1}, see {mention-call1}!",
            "messageParameters": {
                "mention-user1": {"type": "user", "id": "bob", "name": "Demo Bob"},
                "mention-call1": {"type": "call", "id": "t", "name": "Demo Room"}
            }
        }));
        assert_eq!(render(&m).0, "Hi @Demo Bob, see @Demo Room!");
    }

    #[test]
    fn files_become_attachments() {
        let params = json!({"file": {"type": "file", "name": "plan.pdf"}});
        let only = msg(json!({"id": 1, "message": "{file}", "messageParameters": params}));
        assert_eq!(render(&only), (String::new(), vec!["plan.pdf".to_string()]));
        let with_text =
            msg(json!({"id": 2, "message": "look: {file}", "messageParameters": params}));
        assert_eq!(
            render(&with_text),
            ("look: plan.pdf".to_string(), vec!["plan.pdf".to_string()])
        );
    }

    #[test]
    fn odd_placeholders_stay_as_they_are() {
        // An empty parameter list arrives as `[]`, not `{}`.
        let m =
            msg(json!({"id": 1, "message": "{unknown} {} { and } {x", "messageParameters": []}));
        assert_eq!(render(&m).0, "{unknown} {} { and } {x");
        let m = msg(
            json!({"id": 1, "message": "{a}{b}", "messageParameters": {"a": 5, "b": {"name": "B"}}}),
        );
        assert_eq!(render(&m).0, "{a}B");
    }

    #[test]
    fn implausible_times_are_dropped() {
        assert_eq!(secs_to_ms(1_700_000_000), Some(1_700_000_000_000));
        for bad in [0, -5, i64::MAX, i64::MIN, i64::MAX / 1000 + 1] {
            assert_eq!(secs_to_ms(bad), None, "{bad}");
        }
        let m = msg(json!({"id": 1, "timestamp": i64::MAX, "message": "x"}));
        assert_eq!(message_from(&m, "t", "me").sent_at_ms, None);
        let r: Room =
            serde_json::from_value(json!({"token": "t", "lastActivity": i64::MAX})).unwrap();
        assert_eq!(conversation_from(&r).last_activity_ms, None);
    }

    #[test]
    fn deleted_and_noise() {
        let m = msg(json!({"id": 1, "message": "x", "messageType": "comment_deleted"}));
        assert_eq!(render(&m).0, "Message deleted");
        assert!(msg(json!({"id": 1, "systemMessage": "reaction"})).is_noise());
        assert!(!msg(json!({"id": 1, "systemMessage": "user_added"})).is_noise());
    }

    #[test]
    fn message_fields_map() {
        let m = msg(json!({
            "id": 9, "token": "abc", "actorType": "users", "actorId": "alice",
            "actorDisplayName": "Demo Alice", "timestamp": 1_700_000_000, "message": "hello"
        }));
        let out = message_from(&m, "abc", "alice");
        assert_eq!(out.id, MessageId("9".into()));
        assert_eq!(out.conversation, ConversationId("abc".into()));
        assert_eq!(out.sent_at_ms, Some(1_700_000_000_000));
        assert!(out.from_me);
        // A guest with the same id is not "me".
        let g = msg(json!({"id": 9, "actorType": "guests", "actorId": "alice", "message": "x"}));
        assert!(!message_from(&g, "abc", "alice").from_me);
    }

    #[test]
    fn rooms_map_to_conversations() {
        let r: Room = serde_json::from_value(json!({
            "token": "t1", "type": 3, "name": "pub", "displayName": "Demo Public",
            "unreadMessages": 4, "lastActivity": 1_700_000_000, "notificationLevel": 3,
            "lastMessage": {"id": 5, "message": "{file}", "messageParameters": {"file": {"type": "file", "name": "a.png"}}}
        }))
        .unwrap();
        let c = conversation_from(&r);
        assert_eq!(c.kind, ConversationKind::Channel);
        assert_eq!((c.unread, c.muted), (4, true));
        assert_eq!(c.title, "Demo Public");
        assert_eq!(c.preview.as_deref(), Some("a.png"));
        for (t, k) in [
            (1, ConversationKind::Direct),
            (2, ConversationKind::Group),
            (4, ConversationKind::Group),
            (5, ConversationKind::Direct),
            (6, ConversationKind::Notes),
        ] {
            let r: Room =
                serde_json::from_value(json!({"token": "x", "type": t, "lastMessage": []}))
                    .unwrap();
            let c = conversation_from(&r);
            assert_eq!(c.kind, k);
            assert_eq!(c.title, "x");
            assert_eq!(c.preview, None);
        }
    }

    #[test]
    fn presence_maps_both_ways() {
        for (s, p) in [
            ("online", Presence::Available),
            ("away", Presence::Away),
            ("dnd", Presence::DoNotDisturb),
            ("busy", Presence::Busy),
            ("invisible", Presence::Offline),
            ("offline", Presence::Offline),
            ("weird", Presence::Unknown),
        ] {
            assert_eq!(presence_from(s), p);
        }
        assert_eq!(status_for(Presence::Available), Some("online"));
        assert_eq!(status_for(Presence::BeRightBack), Some("away"));
        assert_eq!(status_for(Presence::Busy), Some("dnd"));
        assert_eq!(status_for(Presence::Offline), Some("invisible"));
        assert_eq!(status_for(Presence::Unknown), None);
    }
}
