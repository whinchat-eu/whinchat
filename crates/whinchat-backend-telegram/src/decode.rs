// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! TDLib's JSON objects as Whinchat's model. Everything here is pure and
//! total: the objects come from outside the process (TDLib relays what the
//! Telegram servers and other people sent), so a missing or oddly typed field
//! is skipped, never a panic. This module is what the fuzz target feeds.
//!
//! TDLib writes `int53` as a JSON number and `int64` as a string; [`num`]
//! takes both.

use serde_json::Value;
use whinchat_protocol::{
    AccountId, ConnectionState, Conversation, ConversationId, ConversationKind, Error, ErrorKind,
    Mention, Message, MessageId, Presence, Reaction, ReplyRef, Sender,
};

/// The `@type` of an object, `""` when it has none.
pub fn kind(v: &Value) -> &str {
    v["@type"].as_str().unwrap_or("")
}

/// An integer that TDLib wrote as a number or as a decimal string.
pub fn num(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}

/// The longest preview of a message in a conversation list, in characters.
const PREVIEW_CHARS: usize = 100;

/// At most this many mentions are read from or sent in one message.
pub const MAX_MENTIONS: usize = 100;

/// Where the authorization of the TDLib client stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthState {
    /// Nothing seen yet.
    Unknown,
    WaitParameters,
    /// TDLib before 1.8.6 asks for the database key as a separate step.
    WaitEncryptionKey,
    WaitPhone,
    WaitCode,
    WaitPassword,
    /// A step this backend does not offer (an e-mail code, a registration, a
    /// confirmation on another device); the text says which, in English.
    Unsupported(&'static str),
    Ready,
    LoggingOut,
    Closing,
    Closed,
}

impl AuthState {
    /// A state the sign-in can wait for: the person has to act, or it is over.
    pub fn is_settled(&self) -> bool {
        !matches!(
            self,
            Self::Unknown
                | Self::WaitParameters
                | Self::WaitEncryptionKey
                | Self::LoggingOut
                | Self::Closing
        )
    }
}

/// The state in an `updateAuthorizationState` (`authorization_state`).
pub fn auth_state(v: &Value) -> AuthState {
    match kind(v) {
        "authorizationStateWaitTdlibParameters" => AuthState::WaitParameters,
        "authorizationStateWaitEncryptionKey" => AuthState::WaitEncryptionKey,
        "authorizationStateWaitPhoneNumber" => AuthState::WaitPhone,
        "authorizationStateWaitCode" => AuthState::WaitCode,
        "authorizationStateWaitPassword" => AuthState::WaitPassword,
        "authorizationStateWaitEmailAddress" | "authorizationStateWaitEmailCode" => {
            AuthState::Unsupported(
                "Telegram asked for an e-mail sign-in step, which is not supported",
            )
        }
        "authorizationStateWaitRegistration" => AuthState::Unsupported(
            "This phone number has no Telegram account yet; create it in the official app first",
        ),
        "authorizationStateWaitOtherDeviceConfirmation" => AuthState::Unsupported(
            "Telegram asked for a confirmation on another device, which is not supported",
        ),
        "authorizationStateReady" => AuthState::Ready,
        "authorizationStateLoggingOut" => AuthState::LoggingOut,
        "authorizationStateClosing" => AuthState::Closing,
        "authorizationStateClosed" => AuthState::Closed,
        _ => AuthState::Unknown,
    }
}

/// The connection state of an `updateConnectionState` (`state`).
pub fn connection_state(v: &Value) -> Option<ConnectionState> {
    match kind(v) {
        "connectionStateReady" | "connectionStateUpdating" => Some(ConnectionState::Connected),
        "connectionStateConnecting"
        | "connectionStateConnectingToProxy"
        | "connectionStateWaitingForNetwork" => Some(ConnectionState::Reconnecting),
        _ => None,
    }
}

/// A TDLib `error` object as a Whinchat error. The text is only kept when it
/// is one of Telegram's upper-case codes (`PHONE_CODE_INVALID`): anything
/// else could echo what the person typed.
pub fn td_error(v: &Value) -> Error {
    let code = v["code"].as_i64().unwrap_or(0);
    let raw = v["message"].as_str().unwrap_or("");
    let tag: String = raw
        .chars()
        .take(64)
        .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
        .collect();
    let tag = if tag.len() >= 3 { tag } else { String::new() };
    let wait = tag
        .strip_prefix("FLOOD_WAIT_")
        .or_else(|| tag.strip_prefix("SLOWMODE_WAIT_"))
        .and_then(|s| s.parse::<u64>().ok());
    let starts = |p: &[&str]| p.iter().any(|p| tag.starts_with(p));
    let kind = if wait.is_some() || code == 420 || code == 429 {
        ErrorKind::RateLimited
    } else if starts(&["PHONE_CODE_EXPIRED", "CODE_EXPIRED"]) {
        ErrorKind::SignInExpired
    } else if starts(&[
        "PHONE_NUMBER_BANNED",
        "USER_DEACTIVATED",
        "PHONE_NUMBER_FLOOD",
    ]) {
        ErrorKind::SignInBlocked
    } else if starts(&["PHONE_", "PASSWORD_", "CODE_", "API_ID_", "SMS_"]) {
        ErrorKind::InvalidInput
    } else if code == 401 || starts(&["AUTH_KEY_", "SESSION_", "USER_DEACTIVATED"]) {
        ErrorKind::SessionExpired
    } else if code == 403 || starts(&["CHAT_WRITE_FORBIDDEN", "USER_BANNED", "CHAT_ADMIN"]) {
        ErrorKind::PermissionDenied
    } else if code == 404 || starts(&["MESSAGE_ID_INVALID", "CHAT_ID_INVALID", "PEER_ID_INVALID"]) {
        ErrorKind::NotFound
    } else if code == 400 || code == 405 || code == 413 {
        ErrorKind::InvalidInput
    } else if code >= 500 || code == 406 {
        ErrorKind::Network
    } else {
        ErrorKind::Service
    };
    let text = match (kind, wait) {
        (ErrorKind::RateLimited, Some(s)) => format!("Telegram asks to wait {s} seconds"),
        (_, _) if tag.is_empty() => "Telegram refused the request".to_string(),
        _ => format!("Telegram refused the request ({tag})"),
    };
    Error::new(kind, text)
}

// ---- text and entities ----

/// The UTF-16 offset of the `scalar`-th character of `text`; `None` past the end.
pub fn utf16_of_scalar(text: &str, scalar: usize) -> Option<usize> {
    let mut units = 0;
    let mut chars = text.chars();
    for _ in 0..scalar {
        units += chars.next()?.len_utf16();
    }
    // `scalar` may be the length itself (the end of the text).
    Some(units)
}

/// The character index of the UTF-16 offset `utf16`; `None` inside a
/// surrogate pair or past the end.
pub fn scalar_of_utf16(text: &str, utf16: usize) -> Option<usize> {
    let mut units = 0;
    for (i, c) in text.chars().enumerate() {
        if units == utf16 {
            return Some(i);
        }
        if units > utf16 {
            return None;
        }
        units += c.len_utf16();
    }
    (units == utf16).then(|| text.chars().count())
}

/// The text of a `formattedText` and its mentions (`textEntityTypeMentionName`).
pub fn formatted(v: &Value) -> (String, Vec<Mention>) {
    let text = v["text"].as_str().unwrap_or("").to_string();
    let mut mentions = Vec::new();
    for e in v["entities"].as_array().into_iter().flatten() {
        if mentions.len() >= MAX_MENTIONS {
            break;
        }
        let t = &e["type"];
        if kind(t) != "textEntityTypeMentionName" {
            continue;
        }
        let (Some(user), Some(off), Some(len)) = (
            num(&t["user_id"]),
            e["offset"].as_u64().and_then(|n| usize::try_from(n).ok()),
            e["length"].as_u64().and_then(|n| usize::try_from(n).ok()),
        ) else {
            continue;
        };
        let (Some(start), Some(end)) = (
            scalar_of_utf16(&text, off),
            off.checked_add(len).and_then(|e| scalar_of_utf16(&text, e)),
        ) else {
            continue;
        };
        if end > start {
            mentions.push(Mention {
                start,
                len: end - start,
                account_or_user_id: AccountId(user.to_string()),
            });
        }
    }
    (text, mentions)
}

/// The `formattedText` that sends `text` with `mentions`; `None` when a
/// mention does not fit the text or its user id is not a Telegram user id.
pub fn to_formatted(text: &str, mentions: &[Mention]) -> Option<Value> {
    if mentions.len() > MAX_MENTIONS {
        return None;
    }
    let total = text.chars().count();
    let mut entities = Vec::new();
    for m in mentions {
        let end = m.start.checked_add(m.len)?;
        let user: i64 = m.account_or_user_id.0.parse().ok().filter(|u| *u > 0)?;
        if m.len == 0 || end > total {
            return None;
        }
        let off = utf16_of_scalar(text, m.start)?;
        let stop = utf16_of_scalar(text, end)?;
        entities.push(serde_json::json!({
            "@type": "textEntity",
            "offset": off,
            "length": stop - off,
            "type": {"@type": "textEntityTypeMentionName", "user_id": user},
        }));
    }
    Some(serde_json::json!({
        "@type": "formattedText",
        "text": text,
        "entities": entities,
    }))
}

/// What a message shows, its mentions and the names of its files.
pub fn content(c: &Value) -> (String, Vec<Mention>, Vec<String>) {
    let caption = |c: &Value| formatted(&c["caption"]);
    let file = |name: &Value, fallback: &str| {
        name.as_str()
            .filter(|n| !n.is_empty())
            .unwrap_or(fallback)
            .to_string()
    };
    let with_caption = |label: &str, c: &Value, files: Vec<String>| {
        let (text, mentions) = caption(c);
        let text = if text.is_empty() {
            format!("[{label}]")
        } else {
            text
        };
        (text, mentions, files)
    };
    match kind(c) {
        "messageText" => {
            let (text, mentions) = formatted(&c["text"]);
            (text, mentions, Vec::new())
        }
        "messagePhoto" => with_caption("Photo", c, vec!["photo".into()]),
        "messageVideo" => with_caption("Video", c, vec![file(&c["video"]["file_name"], "video")]),
        "messageDocument" => with_caption(
            "File",
            c,
            vec![file(&c["document"]["file_name"], "document")],
        ),
        "messageAudio" => with_caption("Audio", c, vec![file(&c["audio"]["file_name"], "audio")]),
        "messageAnimation" => with_caption("GIF", c, Vec::new()),
        "messageVoiceNote" => with_caption("Voice message", c, Vec::new()),
        "messageVideoNote" => ("[Video message]".into(), Vec::new(), Vec::new()),
        "messageSticker" => {
            let emoji = c["sticker"]["emoji"].as_str().unwrap_or("");
            (
                format!("[Sticker {emoji}]").replace(" ]", "]"),
                Vec::new(),
                Vec::new(),
            )
        }
        "messageLocation" | "messageVenue" => ("[Location]".into(), Vec::new(), Vec::new()),
        "messageContact" => ("[Contact]".into(), Vec::new(), Vec::new()),
        "messagePoll" => {
            let q = c["poll"]["question"]["text"]
                .as_str()
                .or_else(|| c["poll"]["question"].as_str())
                .unwrap_or("");
            (format!("[Poll] {q}"), Vec::new(), Vec::new())
        }
        _ => ("[Unsupported message]".into(), Vec::new(), Vec::new()),
    }
}

fn short(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(PREVIEW_CHARS)
        .collect();
    flat.trim().to_string()
}

// ---- reactions, messages, chats ----

/// The reactions of a message's `interaction_info`: TDLib 1.8.2x writes
/// `reactions.reactions`, older versions `reactions` as the list itself.
pub fn reactions(info: &Value) -> Vec<Reaction> {
    let list = info["reactions"]["reactions"]
        .as_array()
        .or_else(|| info["reactions"].as_array());
    let mut out = Vec::new();
    for r in list.into_iter().flatten() {
        let t = &r["type"];
        let emoji = if kind(t) == "reactionTypeEmoji" {
            t["emoji"].as_str()
        } else if t.is_null() {
            r["reaction"].as_str()
        } else {
            None // custom emoji: no plain text to show
        };
        let (Some(emoji), Some(count)) = (emoji, r["total_count"].as_u64()) else {
            continue;
        };
        out.push(Reaction {
            emoji: emoji.to_string(),
            count: u32::try_from(count).unwrap_or(u32::MAX),
            mine: r["is_chosen"].as_bool().unwrap_or(false),
        });
    }
    out
}

/// The sender of a message as `(user id, chat id)`.
fn sender_ids(sender: &Value) -> (Option<i64>, Option<i64>) {
    match kind(sender) {
        "messageSenderUser" => (num(&sender["user_id"]), None),
        "messageSenderChat" => (None, num(&sender["chat_id"])),
        _ => (None, None),
    }
}

/// A message object as a [`Message`]. `name_of(user, chat)` says the display
/// name of a sender from what the caller knows; `me` is the signed-in user.
pub fn message(
    m: &Value,
    me: Option<i64>,
    name_of: &dyn Fn(Option<i64>, Option<i64>) -> String,
) -> Option<Message> {
    let id = num(&m["id"])?;
    let chat = num(&m["chat_id"])?;
    let (user, sender_chat) = sender_ids(&m["sender_id"]);
    let (text, mentions, attachments) = content(&m["content"]);
    // The quoted message: a reply in the same chat (TDLib 1.8.21 and later
    // `reply_to`, before that `reply_to_message_id`).
    let reply = {
        let r = &m["reply_to"];
        let quoted = if kind(r) == "messageReplyToMessage" {
            num(&r["message_id"])
        } else {
            num(&m["reply_to_message_id"])
        };
        quoted.filter(|q| *q > 0).map(|q| ReplyRef {
            id: MessageId(q.to_string()),
            sender_name: None,
            preview: None,
        })
    };
    Some(Message {
        id: MessageId(id.to_string()),
        conversation: ConversationId(chat.to_string()),
        sender: Sender {
            id: user.map(|u| AccountId(u.to_string())),
            name: name_of(user, sender_chat),
        },
        text,
        sent_at_ms: num(&m["date"])
            .filter(|d| *d > 0)
            .and_then(|d| d.checked_mul(1000)),
        attachments,
        from_me: m["is_outgoing"].as_bool().unwrap_or(false) || user.is_some_and(|u| Some(u) == me),
        attachment_info: Vec::new(),
        reactions: reactions(&m["interaction_info"]),
        edited: num(&m["edit_date"]).is_some_and(|d| d > 0),
        deleted: false,
        reply_to: reply,
        mentions,
    })
}

/// Whether a chat is a secret (end-to-end) chat.
pub fn is_secret(chat: &Value) -> bool {
    kind(&chat["type"]) == "chatTypeSecret"
}

/// A chat object as a [`Conversation`].
pub fn conversation(chat: &Value, me: Option<i64>) -> Option<Conversation> {
    let id = num(&chat["id"])?;
    let t = &chat["type"];
    let kind = match self::kind(t) {
        "chatTypePrivate" if me.is_some() && num(&t["user_id"]) == me => ConversationKind::Notes,
        "chatTypePrivate" | "chatTypeSecret" => ConversationKind::Direct,
        "chatTypeSupergroup" if t["is_channel"].as_bool().unwrap_or(false) => {
            ConversationKind::Channel
        }
        _ => ConversationKind::Group,
    };
    let last = &chat["last_message"];
    let preview = (!last.is_null())
        .then(|| short(&content(&last["content"]).0))
        .filter(|p| !p.is_empty());
    Some(Conversation {
        id: ConversationId(id.to_string()),
        title: chat["title"].as_str().unwrap_or("").to_string(),
        kind,
        last_activity_ms: num(&last["date"])
            .filter(|d| *d > 0)
            .and_then(|d| d.checked_mul(1000)),
        preview,
        muted: num(&chat["notification_settings"]["mute_for"]).is_some_and(|m| m > 0),
        unread: u32::try_from(num(&chat["unread_count"]).unwrap_or(0).max(0)).unwrap_or(u32::MAX),
    })
}

/// A user's display name: first and last name, else the user name.
pub fn user_name(u: &Value) -> String {
    let full = format!(
        "{} {}",
        u["first_name"].as_str().unwrap_or(""),
        u["last_name"].as_str().unwrap_or("")
    );
    let full = full.trim();
    if !full.is_empty() {
        return full.to_string();
    }
    u["usernames"]["active_usernames"][0]
        .as_str()
        .or_else(|| u["username"].as_str())
        .unwrap_or("")
        .to_string()
}

/// An `updateUserStatus` status as a presence.
pub fn presence(status: &Value) -> Presence {
    match kind(status) {
        "userStatusOnline" => Presence::Available,
        "userStatusOffline" => Presence::Offline,
        "userStatusRecently" | "userStatusLastWeek" | "userStatusLastMonth" => Presence::Away,
        _ => Presence::Unknown,
    }
}

/// A phone number as TDLib wants it: `+` and digits only, 5 to 20 digits.
/// Spaces, dashes and brackets a person types are dropped.
pub fn clean_phone(input: &str) -> Option<String> {
    let digits: String = input
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '(' | ')' | '.'))
        .collect();
    let body = digits.strip_prefix('+').unwrap_or(&digits);
    ((5..=20).contains(&body.len()) && body.chars().all(|c| c.is_ascii_digit()))
        .then(|| format!("+{body}"))
}

/// The login code: digits only, at most 12 (spaces are dropped).
pub fn clean_code(input: &str) -> Option<String> {
    let c: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    ((1..=12).contains(&c.len()) && c.chars().all(|c| c.is_ascii_digit())).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names(user: Option<i64>, chat: Option<i64>) -> String {
        match (user, chat) {
            (Some(7), _) => "Alice Example".into(),
            (_, Some(c)) => format!("chat {c}"),
            _ => String::new(),
        }
    }

    #[test]
    fn numbers_come_as_numbers_or_strings() {
        assert_eq!(num(&json!(5)), Some(5));
        assert_eq!(num(&json!("123456789012")), Some(123_456_789_012));
        assert_eq!(num(&json!("x")), None);
        assert_eq!(num(&Value::Null), None);
    }

    #[test]
    fn utf16_offsets_map_both_ways() {
        let t = "a😀b";
        assert_eq!(utf16_of_scalar(t, 0), Some(0));
        assert_eq!(utf16_of_scalar(t, 2), Some(3));
        assert_eq!(utf16_of_scalar(t, 3), Some(4));
        assert_eq!(utf16_of_scalar(t, 4), None);
        assert_eq!(scalar_of_utf16(t, 3), Some(2));
        assert_eq!(scalar_of_utf16(t, 2), None, "inside the surrogate pair");
        assert_eq!(scalar_of_utf16(t, 4), Some(3));
        assert_eq!(scalar_of_utf16(t, 5), None);
    }

    #[test]
    fn mentions_round_trip_with_astral_characters() {
        let text = "😀 hi @Bob!";
        let m = [Mention {
            start: 5,
            len: 4,
            account_or_user_id: AccountId("42".into()),
        }];
        let f = to_formatted(text, &m).unwrap();
        // The emoji is two UTF-16 units: the entity starts at 6.
        assert_eq!(f["entities"][0]["offset"], 6);
        assert_eq!(f["entities"][0]["length"], 4);
        let (back_text, back) = formatted(&f);
        assert_eq!(back_text, text);
        assert_eq!(back, m);
    }

    #[test]
    fn a_mention_that_does_not_fit_is_refused() {
        let bad = |start, len, id: &str| {
            to_formatted(
                "hello",
                &[Mention {
                    start,
                    len,
                    account_or_user_id: AccountId(id.into()),
                }],
            )
        };
        assert!(bad(0, 5, "1").is_some());
        assert!(bad(3, 3, "1").is_none());
        assert!(bad(usize::MAX, 2, "1").is_none());
        assert!(bad(0, 0, "1").is_none());
        assert!(bad(0, 2, "bob").is_none());
        assert!(bad(0, 2, "-5").is_none());
    }

    #[test]
    fn a_text_message_is_read() {
        let m = json!({
            "@type": "message", "id": 1048576, "chat_id": 99, "date": 1_700_000_000,
            "is_outgoing": false, "sender_id": {"@type": "messageSenderUser", "user_id": 7},
            "content": {"@type": "messageText", "text": {"@type": "formattedText", "text": "Hello",
                "entities": []}},
            "reply_to": {"@type": "messageReplyToMessage", "chat_id": 99, "message_id": 524288},
            "edit_date": 1_700_000_100,
            "interaction_info": {"reactions": {"reactions": [
                {"type": {"@type": "reactionTypeEmoji", "emoji": "👍"}, "total_count": 2, "is_chosen": true},
                {"type": {"@type": "reactionTypeCustomEmoji", "custom_emoji_id": "5"}, "total_count": 1}
            ]}}
        });
        let got = message(&m, Some(1), &names).unwrap();
        assert_eq!(got.id.0, "1048576");
        assert_eq!(got.conversation.0, "99");
        assert_eq!(got.sender.name, "Alice Example");
        assert_eq!(got.text, "Hello");
        assert_eq!(got.sent_at_ms, Some(1_700_000_000_000));
        assert!(got.edited && !got.from_me);
        assert_eq!(got.reply_to.unwrap().id.0, "524288");
        assert_eq!(
            got.reactions,
            vec![Reaction {
                emoji: "👍".into(),
                count: 2,
                mine: true
            }]
        );
    }

    #[test]
    fn older_tdlib_shapes_are_read_too() {
        let m = json!({
            "id": "5", "chat_id": 1, "reply_to_message_id": 3,
            "sender_id": {"@type": "messageSenderChat", "chat_id": 1},
            "content": {"@type": "messageText", "text": {"text": "x"}},
            "interaction_info": {"reactions": [{"reaction": "❤", "total_count": 1, "is_chosen": false}]}
        });
        let got = message(&m, None, &names).unwrap();
        assert_eq!(got.sender.name, "chat 1");
        assert_eq!(got.reply_to.unwrap().id.0, "3");
        assert_eq!(got.reactions[0].emoji, "❤");
    }

    #[test]
    fn media_shows_a_label_and_the_file_name() {
        let (text, _, files) = content(&json!({"@type": "messageDocument",
            "document": {"file_name": "a.pdf"}, "caption": {"text": ""}}));
        assert_eq!(
            (text.as_str(), files),
            ("[File]", vec!["a.pdf".to_string()])
        );
        let (text, _, _) = content(&json!({"@type": "messagePhoto", "caption": {"text": "Look"}}));
        assert_eq!(text, "Look");
        let (text, _, _) = content(&json!({"@type": "messageSticker", "sticker": {"emoji": "🙂"}}));
        assert_eq!(text, "[Sticker 🙂]");
        let (text, _, _) = content(&json!({"@type": "messageChatAddMembers"}));
        assert_eq!(text, "[Unsupported message]");
    }

    #[test]
    fn chats_become_conversations() {
        let chat = |t: Value| {
            json!({"id": -100, "title": "T", "type": t, "unread_count": 3,
                "notification_settings": {"mute_for": 60},
                "last_message": {"date": 10, "content": {"@type": "messageText",
                    "text": {"text": "line one\nline two"}}}})
        };
        let c = conversation(
            &chat(json!({"@type": "chatTypePrivate", "user_id": 5})),
            Some(1),
        )
        .unwrap();
        assert_eq!(c.kind, ConversationKind::Direct);
        assert_eq!(
            (c.unread, c.muted, c.last_activity_ms),
            (3, true, Some(10_000))
        );
        assert_eq!(c.preview.as_deref(), Some("line one line two"));
        let own = conversation(
            &chat(json!({"@type": "chatTypePrivate", "user_id": 1})),
            Some(1),
        )
        .unwrap();
        assert_eq!(own.kind, ConversationKind::Notes);
        let ch = conversation(
            &chat(json!({"@type": "chatTypeSupergroup", "is_channel": true})),
            None,
        )
        .unwrap();
        assert_eq!(ch.kind, ConversationKind::Channel);
        let sec = chat(json!({"@type": "chatTypeSecret", "user_id": 5}));
        assert!(is_secret(&sec));
        assert_eq!(
            conversation(&sec, None).unwrap().kind,
            ConversationKind::Direct
        );
        assert!(conversation(&json!({"title": "no id"}), None).is_none());
    }

    #[test]
    fn errors_are_classified_and_never_echo_text() {
        let e = |code: i64, msg: &str| {
            td_error(&json!({"@type": "error", "code": code, "message": msg}))
        };
        assert_eq!(
            e(400, "PHONE_NUMBER_INVALID").kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(e(400, "PHONE_CODE_INVALID").kind(), ErrorKind::InvalidInput);
        assert_eq!(
            e(400, "PHONE_CODE_EXPIRED").kind(),
            ErrorKind::SignInExpired
        );
        assert_eq!(
            e(400, "PASSWORD_HASH_INVALID").kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            e(400, "PHONE_NUMBER_BANNED").kind(),
            ErrorKind::SignInBlocked
        );
        assert_eq!(e(420, "FLOOD_WAIT_30").kind(), ErrorKind::RateLimited);
        assert!(e(420, "FLOOD_WAIT_30").message().contains("30 seconds"));
        assert_eq!(
            e(401, "AUTH_KEY_UNREGISTERED").kind(),
            ErrorKind::SessionExpired
        );
        assert_eq!(
            e(403, "CHAT_WRITE_FORBIDDEN").kind(),
            ErrorKind::PermissionDenied
        );
        assert_eq!(e(400, "MESSAGE_ID_INVALID").kind(), ErrorKind::NotFound);
        assert_eq!(e(500, "Timeout").kind(), ErrorKind::Network);
        // Text that is not a code is not repeated.
        let odd = e(400, "wrong number +49 170 0000000");
        assert!(!odd.message().contains("49"));
        assert_eq!(td_error(&Value::Null).kind(), ErrorKind::Service);
    }

    #[test]
    fn input_is_cleaned_before_it_is_sent() {
        assert_eq!(
            clean_phone("+49 (170) 000-0000").as_deref(),
            Some("+491700000000")
        );
        assert_eq!(clean_phone("0049170").as_deref(), Some("+0049170"));
        assert!(clean_phone("+12").is_none() && clean_phone("abc12345").is_none());
        assert!(clean_phone(&"1".repeat(30)).is_none());
        assert_eq!(clean_code(" 12 345 ").as_deref(), Some("12345"));
        assert!(clean_code("").is_none() && clean_code("12a").is_none());
    }

    #[test]
    fn the_authorization_states_map() {
        let s = |t: &str| auth_state(&json!({"@type": t}));
        assert_eq!(s("authorizationStateWaitPhoneNumber"), AuthState::WaitPhone);
        assert_eq!(s("authorizationStateWaitCode"), AuthState::WaitCode);
        assert_eq!(s("authorizationStateWaitPassword"), AuthState::WaitPassword);
        assert_eq!(s("authorizationStateReady"), AuthState::Ready);
        assert!(matches!(
            s("authorizationStateWaitRegistration"),
            AuthState::Unsupported(_)
        ));
        assert!(matches!(
            s("authorizationStateWaitEmailCode"),
            AuthState::Unsupported(_)
        ));
        assert_eq!(s("something new"), AuthState::Unknown);
        assert!(AuthState::WaitCode.is_settled() && !AuthState::WaitParameters.is_settled());
    }
}
