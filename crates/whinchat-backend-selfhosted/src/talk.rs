// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Talk REST API's data (OCS v2 JSON) and its mapping to the protocol
//! types. Pure functions, no I/O.

use serde::Deserialize;
use serde_json::Value;
use whinchat_protocol::{
    AccountId, Conversation, ConversationId, ConversationKind, Error, ErrorKind, Event, Mention,
    Message, MessageId, Presence, Reaction, ReplyRef, Result, Sender,
};

/// The most mentions, files and reactions read from one message (the limit the other backends
/// use), so the lists of a message stay far below what one frame of a history may hold.
pub(crate) const MAX_PER_MESSAGE: usize = 100;
/// The text a message's placeholders may grow to (bytes) before the rest is left unfilled.
const MAX_RENDERED: usize = 256 * 1024;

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
    /// A call runs in the room.
    #[serde(rename = "hasCall", default)]
    pub has_call: bool,
    /// The union of the in-call flags of the room's call (4: video).
    #[serde(rename = "callFlag", default)]
    pub call_flag: i64,
    /// This account's own in-call flags (0: not in the call).
    #[serde(rename = "participantFlags", default)]
    pub participant_flags: i64,
    /// 1: call notifications on (the default), 0: off.
    #[serde(rename = "notificationCalls", default = "one")]
    pub notification_calls: i64,
    /// This account may start a call here.
    #[serde(rename = "canStartCall", default = "yes")]
    pub can_start_call: bool,
}

fn one() -> i64 {
    1
}

fn yes() -> bool {
    true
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
    /// The message this one answers, or the one a system message is about:
    /// an object, or absent.
    #[serde(default)]
    pub parent: Value,
    /// `{emoji: count}`, or an empty array when there are none.
    #[serde(default)]
    pub reactions: Value,
    /// The emojis the signed-in account reacted with.
    #[serde(rename = "reactionsSelf", default)]
    pub reactions_self: Value,
    /// Seconds since the epoch; present once the message was edited.
    #[serde(rename = "lastEditTimestamp", default)]
    pub last_edit: i64,
}

impl ChatMessage {
    /// System messages that only carry bookkeeping (reactions, deletions).
    pub fn is_noise(&self) -> bool {
        matches!(
            self.system_message.as_str(),
            "reaction"
                | "reaction_deleted"
                | "reaction_revoked"
                | "message_deleted"
                | "message_edited"
                | "poll_voted"
                | "poll_closed"
        )
    }

    /// The id of the message a system message is about.
    pub fn parent_id(&self) -> Option<i64> {
        self.parent.get("id").and_then(serde_json::Value::as_i64)
    }

    /// The message was deleted (what is left of it is a tombstone).
    pub fn is_deleted(&self) -> bool {
        self.message_type == "comment_deleted"
    }
}

/// Text being built, with its length in Unicode scalar values.
struct Text {
    text: String,
    length: usize,
}

impl Text {
    fn with_capacity(n: usize) -> Self {
        Self {
            text: String::with_capacity(n),
            length: 0,
        }
    }

    fn push(&mut self, part: &str) {
        self.text.push_str(part);
        self.length += part.chars().count();
    }
}

/// A message as text: the placeholders replaced by names, the files named,
/// and where the mentions are in the text.
pub struct Rendered {
    pub text: String,
    pub attachments: Vec<String>,
    /// Ranges in `text` (counted in Unicode scalar values) of the mentions of
    /// people, with their Talk user id (`guest/<hash>` for a guest).
    pub mentions: Vec<Mention>,
    /// The ids of people mentioned past the cap of `mentions`, each once: a mention of the own
    /// account is never lost to the cap.
    pub more: std::collections::BTreeSet<String>,
}

/// The text of a message with its placeholders (`{mention-user1}`,
/// `{file}`) replaced by names, and the names of the attached files.
pub fn render(m: &ChatMessage) -> (String, Vec<String>) {
    let r = render_full(m);
    (r.text, r.attachments)
}

/// [`render`], with the mentions of people found as well.
pub fn render_full(m: &ChatMessage) -> Rendered {
    if m.message_type == "comment_deleted" {
        return Rendered {
            text: "Message deleted".into(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            more: Default::default(),
        };
    }
    let mut attachments = Vec::new();
    let mut mentions = Vec::new();
    let mut more = std::collections::BTreeSet::new();
    let mut out = Text::with_capacity(m.message.len());
    let mut rest = m.message.as_str();
    while let Some(open) = rest.find('{') {
        // A name may be named again and again: past this the rest stays as it came.
        if out.text.len() > MAX_RENDERED {
            break;
        }
        out.push(&rest[..open]);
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
                    if attachments.len() < MAX_PER_MESSAGE {
                        attachments.push(name.clone());
                    }
                    out.push(&name);
                }
                _ if key.starts_with("mention") => {
                    let start = out.length;
                    out.push("@");
                    out.push(name);
                    // A user of another server (federation) has an id of that server, which
                    // may well be the id of somebody here: not a person of this account.
                    let person = matches!(
                        p.get("type").and_then(Value::as_str),
                        Some("user" | "guest")
                    ) && p
                        .get("server")
                        .and_then(Value::as_str)
                        .is_none_or(str::is_empty);
                    let id = p.get("id").and_then(Value::as_str).unwrap_or_default();
                    if person && !id.is_empty() {
                        if mentions.len() < MAX_PER_MESSAGE {
                            mentions.push(Mention {
                                start,
                                len: out.length - start,
                                account_or_user_id: AccountId(id.to_string()),
                            });
                        } else if !more.contains(id) {
                            more.insert(id.to_string());
                        }
                    }
                }
                _ => out.push(name),
            }
            rest = &after[key_end + 1..];
        } else {
            out.push("{");
            rest = after;
        }
    }
    out.push(rest);
    let mut text = out.text;
    // A message that is only a file shows no text besides the attachment.
    if !attachments.is_empty() && m.message.trim() == "{file}" {
        text.clear();
        mentions.clear();
        more.clear();
    }
    Rendered {
        text,
        attachments,
        mentions,
        more,
    }
}

/// Seconds from the server as milliseconds; a value that is not a plausible
/// time (zero, negative, too large) is dropped.
fn secs_to_ms(secs: i64) -> Option<i64> {
    secs.checked_mul(1000).filter(|ms| *ms > 0)
}

/// The reactions of a message, most used first.
pub fn reactions_of(m: &ChatMessage) -> Vec<Reaction> {
    let mine: Vec<&str> = m
        .reactions_self
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(MAX_PER_MESSAGE)
        .collect();
    let mut out: Vec<Reaction> = m
        .reactions
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(emoji, n)| {
            let count = u32::try_from(n.as_u64()?).unwrap_or(u32::MAX);
            (count > 0 && !emoji.is_empty()).then(|| Reaction {
                emoji: emoji.clone(),
                count,
                mine: mine.contains(&emoji.as_str()),
            })
        })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.emoji.cmp(&b.emoji)));
    out.truncate(MAX_PER_MESSAGE);
    out
}

/// The message `m` answers, for a quote. System messages have a parent too,
/// but they answer nothing.
fn reply_of(m: &ChatMessage) -> Option<ReplyRef> {
    if !m.system_message.is_empty() {
        return None;
    }
    let parent: ChatMessage = serde_json::from_value(m.parent.clone()).ok()?;
    let (text, attachments) = render(&parent);
    Some(ReplyRef {
        id: MessageId(parent.id.to_string()),
        sender_name: Some(sender_name(&parent)).filter(|n| !n.is_empty()),
        preview: if parent.is_deleted() {
            None
        } else {
            preview(&text, &attachments)
        },
    })
}

/// The name of whoever wrote `m`, as text: no control or direction characters, at most 64. A
/// guest, a bridged sender or a user of another server picks the name freely, so it says what it
/// is and cannot pass for a user of this server.
fn sender_name(m: &ChatMessage) -> String {
    let name = m
        .actor_display_name
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
        })
        .take(64)
        .collect::<String>();
    let name = name.trim();
    match m.actor_type.as_str() {
        _ if name.is_empty() => String::new(),
        "guests" => format!("{name} (guest)"),
        "bridged" => format!("{name} (bridge)"),
        "federated_users" => format!("{name} (federated)"),
        _ => name.to_string(),
    }
}

pub fn message_from(m: &ChatMessage, token: &str, me: &str) -> Message {
    let Rendered {
        text,
        attachments,
        mentions,
        more,
    } = render_full(m);
    let deleted = m.is_deleted();
    let is_user = m.actor_type == "users";
    // Talk names the mentioned user in the message parameters: only an id there counts.
    let mentions_me = !deleted
        && !me.is_empty()
        && (mentions.iter().any(|x| x.account_or_user_id.0 == me) || more.contains(me));
    Message {
        id: MessageId(m.id.to_string()),
        conversation: ConversationId(if m.token.is_empty() { token } else { &m.token }.to_string()),
        sender: Sender {
            id: (!m.actor_id.is_empty()).then(|| AccountId(m.actor_id.clone())),
            name: sender_name(m),
        },
        // A tombstone has no text (the interface says "deleted").
        text: if deleted { String::new() } else { text },
        sent_at_ms: secs_to_ms(m.timestamp),
        attachments,
        attachment_info: crate::attachments::infos(m),
        from_me: is_user && m.actor_id == me,
        reactions: if deleted { Vec::new() } else { reactions_of(m) },
        edited: m.last_edit > 0 && !deleted,
        deleted,
        reply_to: reply_of(m),
        mentions: if deleted { Vec::new() } else { mentions },
        mentions_me,
        ..Message::default()
    }
}

/// What a system message of the chat means for messages already shown: a
/// deletion, an edit or a change of reactions of its parent message. `None`
/// for any other message.
///
/// The parent that a system message carries is a snapshot that can lag
/// behind (a reaction just added may be missing from it); `fresh` is the
/// parent as the server holds it now, when the caller looked it up.
pub fn change_event(
    m: &ChatMessage,
    token: &str,
    me: &str,
    fresh: Option<&ChatMessage>,
) -> Option<Event> {
    let parent: ChatMessage = serde_json::from_value(m.parent.clone()).ok()?;
    let parent = fresh.filter(|f| f.id == parent.id).unwrap_or(&parent);
    let conversation = ConversationId(token.to_string());
    match m.system_message.as_str() {
        "message_deleted" => Some(Event::MessageDeleted {
            conversation,
            message: MessageId(parent.id.to_string()),
        }),
        "message_edited" => {
            let mut edited = message_from(parent, token, me);
            edited.edited = true;
            Some(Event::MessageEdited(edited))
        }
        "reaction" | "reaction_deleted" | "reaction_revoked" => Some(Event::ReactionsChanged {
            conversation,
            message: MessageId(parent.id.to_string()),
            reactions: reactions_of(parent),
        }),
        _ => None,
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
    fn placeholders_cannot_blow_up_the_text() {
        // A long name used many times: the text stays bounded however often it is named.
        let m = msg(json!({
            "id": 8, "message": "{mention-user1}{file}".repeat(10_000),
            "messageParameters": {
                "mention-user1": {"type": "user", "id": "bob", "name": "n".repeat(100_000)},
                "file": {"type": "file", "id": "f", "name": "f".repeat(100_000)}
            }
        }));
        let out = render_full(&m);
        // At most one name past the bound, then the rest of the message as it came.
        let bound = MAX_RENDERED + 100_001 + m.message.len();
        assert!(out.text.len() <= bound, "{}", out.text.len());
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
    fn a_mention_of_the_own_user_is_flagged_and_nothing_else() {
        let body = |me_id: &str, text: &str| {
            msg(json!({
                "id": 7, "message": text, "actorType": "users", "actorId": "bob",
                "messageParameters": {
                    "mention-user1": {"type": "user", "id": me_id, "name": "Demo Alice"},
                    "mention-call1": {"type": "call", "id": "alice", "name": "Demo Room"}
                }
            }))
        };
        let hit = message_from(&body("alice", "Hi {mention-user1}"), "t", "alice");
        assert!(hit.mentions_me);
        // Somebody else is mentioned.
        assert!(!message_from(&body("carol", "Hi {mention-user1}"), "t", "alice").mentions_me);
        // The plain text names the account, the parameters do not: no guess.
        assert!(!message_from(&body("carol", "Hi @alice"), "t", "alice").mentions_me);
        // A room mention with the own id is no mention of the person.
        assert!(!message_from(&body("carol", "Hi {mention-call1}"), "t", "alice").mentions_me);
        // Unknown own id.
        assert!(!message_from(&body("alice", "Hi {mention-user1}"), "t", "").mentions_me);
        // A deleted message has no mentions.
        let mut gone = body("alice", "Hi {mention-user1}");
        gone.message_type = "comment_deleted".into();
        assert!(!message_from(&gone, "t", "alice").mentions_me);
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
    fn guests_and_bridged_senders_cannot_pass_for_a_user() {
        let from = |actor_type: &str, name: &str| {
            let m = msg(json!({
                "id": 9, "actorType": actor_type, "actorId": "x", "actorDisplayName": name,
                "message": "hi", "parent": {"id": 8, "actorType": actor_type, "actorId": "x", "actorDisplayName": name, "message": "a"}
            }));
            let out = message_from(&m, "t", "me");
            assert_eq!(
                out.reply_to.and_then(|r| r.sender_name),
                Some(out.sender.name.clone()).filter(|n| !n.is_empty())
            );
            out.sender.name
        };
        assert_eq!(from("guests", "Demo Alice\u{202E}"), "Demo Alice (guest)");
        assert_eq!(
            from("bridged", " Demo\u{200F} Alice\n"),
            "Demo Alice (bridge)"
        );
        assert_eq!(
            from("federated_users", "Demo Alice"),
            "Demo Alice (federated)"
        );
        assert_eq!(from("users", "Demo Alice"), "Demo Alice");
        assert_eq!(from("users", &"x".repeat(100)), "x".repeat(64));
        assert_eq!(from("guests", "\u{202E}"), "");
    }

    #[test]
    fn a_mention_of_me_past_the_cap_still_counts() {
        let m = msg(json!({
            "id": 7, "actorType": "users", "actorId": "bob",
            "message": format!("{}{{mention-user1}}", "{mention-user2} ".repeat(MAX_PER_MESSAGE)),
            "messageParameters": {
                "mention-user1": {"type": "user", "id": "alice", "name": "Demo Alice"},
                "mention-user2": {"type": "user", "id": "carol", "name": "Demo Carol"}
            }
        }));
        let out = message_from(&m, "t", "alice");
        assert_eq!(out.mentions.len(), MAX_PER_MESSAGE);
        assert!(out.mentions_me);
        assert!(!message_from(&m, "t", "dave").mentions_me);
    }

    #[test]
    fn a_federated_user_with_the_own_id_is_not_a_mention_of_me() {
        let m = msg(json!({
            "id": 7, "actorType": "users", "actorId": "bob", "message": "Hi {mention-federated-user1}",
            "messageParameters": {
                "mention-federated-user1": {"type": "user", "id": "alice", "name": "Demo Alice", "server": "https://other.example.invalid"}
            }
        }));
        let out = message_from(&m, "t", "alice");
        assert_eq!(out.text, "Hi @Demo Alice");
        assert!(!out.mentions_me);
        assert!(out.mentions.is_empty());
        // Without a server (or with an empty one) it is a user of this server.
        let local = msg(json!({
            "id": 7, "actorType": "users", "actorId": "bob", "message": "Hi {mention-user1}",
            "messageParameters": {
                "mention-user1": {"type": "user", "id": "alice", "name": "Demo Alice", "server": ""}
            }
        }));
        assert!(message_from(&local, "t", "alice").mentions_me);
    }

    #[test]
    fn the_lists_of_a_message_are_bounded() {
        let reactions: serde_json::Map<String, Value> =
            (0..25_000).map(|i| (format!("r{i}"), json!(1))).collect();
        let mine: Vec<String> = (0..100_000).map(|i| format!("m{i}")).collect();
        let m = msg(json!({
            "id": 7, "actorType": "users", "actorId": "bob", "message": "{mention-user1} {file} ".repeat(5000),
            "messageParameters": {
                "mention-user1": {"type": "user", "id": "alice", "name": "Demo Alice"},
                "file": {"type": "file", "id": "12", "name": "a.png", "path": "a.png", "mimetype": "image/png"}
            },
            "reactions": reactions, "reactionsSelf": mine
        }));
        let started = std::time::Instant::now();
        let out = message_from(&m, "t", "alice");
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert!(out.mentions_me);
        for n in [
            out.mentions.len(),
            out.attachments.len(),
            out.attachment_info.len(),
            out.reactions.len(),
        ] {
            assert_eq!(n, MAX_PER_MESSAGE);
        }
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
