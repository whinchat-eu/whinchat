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
use whinchat_protocol::content::kind_of;
use whinchat_protocol::{
    AccountId, Attachment, AttachmentId, ConnectionState, Conversation, ConversationId,
    ConversationKind, Error, ErrorKind, Mention, Message, MessageId, Poll, PollOption, Presence,
    Reaction, ReplyRef, Sender, sanitize_filename,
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
/// The most reactions a message keeps, as the Matrix backend keeps; each one is a list
/// element of every frame that carries the message.
const MAX_REACTIONS: usize = 100;
/// The longest reaction emoji kept, in bytes.
const MAX_EMOJI_BYTES: usize = 64;

/// Where the authorization of the TDLib client stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthState {
    /// Nothing seen yet.
    Unknown,
    WaitParameters,
    /// TDLib before 1.8.6 asks for the database key as a separate step.
    WaitEncryptionKey,
    WaitPhone,
    /// `timeout`: seconds until Telegram allows another code (0: unknown).
    /// `serial` tells two states apart that look alike (a code sent again);
    /// the engine numbers them, [`auth_state`] leaves it 0.
    WaitCode {
        timeout: u32,
        serial: u64,
    },
    /// `hint`: the hint the person set for the password (made safe).
    WaitPassword {
        hint: String,
    },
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

/// The longest wait for a new code that is believed (a day).
const MAX_CODE_TIMEOUT: u64 = 86_400;

/// The longest flood wait that is believed (30 days).
const MAX_FLOOD_WAIT: u64 = 86_400 * 30;

/// The longest password hint shown, in characters.
const MAX_HINT_CHARS: usize = 128;

/// A password hint as plain text: no control or bidirectional characters, cut
/// short. It is the person's own text; it is shown, never logged.
pub fn clean_hint(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !matches!(*c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(MAX_HINT_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

/// The state in an `updateAuthorizationState` (`authorization_state`).
pub fn auth_state(v: &Value) -> AuthState {
    match kind(v) {
        "authorizationStateWaitTdlibParameters" => AuthState::WaitParameters,
        "authorizationStateWaitEncryptionKey" => AuthState::WaitEncryptionKey,
        "authorizationStateWaitPhoneNumber" => AuthState::WaitPhone,
        "authorizationStateWaitCode" => AuthState::WaitCode {
            timeout: v["code_info"]["timeout"]
                .as_u64()
                .map_or(0, |t| u32::try_from(t.min(MAX_CODE_TIMEOUT)).unwrap_or(0)),
            serial: 0,
        },
        "authorizationStateWaitPassword" => AuthState::WaitPassword {
            hint: clean_hint(v["password_hint"].as_str().unwrap_or("")),
        },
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
    // TDLib words a flood wait three ways: `FLOOD_WAIT_<n>`, the text
    // `Too Many Requests: retry after <n>` (code 429) and a `retry_after` field.
    let wait = tag
        .strip_prefix("FLOOD_WAIT_")
        .or_else(|| tag.strip_prefix("SLOWMODE_WAIT_"))
        .and_then(|s| s.parse::<u64>().ok())
        .or_else(|| {
            raw.split_once("retry after ")
                .and_then(|(_, n)| n.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        })
        .or_else(|| v["retry_after"].as_u64())
        .map(|s| s.min(MAX_FLOOD_WAIT));
    let starts = |p: &[&str]| p.iter().any(|p| tag.starts_with(p));
    let kind = if wait.is_some()
        || code == 420
        || code == 429
        || starts(&["PHONE_PASSWORD_FLOOD", "PHONE_NUMBER_FLOOD"])
    {
        ErrorKind::RateLimited
    } else if starts(&["PHONE_CODE_EXPIRED", "CODE_EXPIRED"]) {
        ErrorKind::SignInExpired
    } else if starts(&["PHONE_NUMBER_BANNED", "USER_DEACTIVATED"]) {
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
    // With formatting entities the text is shown as source syntax; the mentions are found
    // again in it. A mention that is not found keeps the text plain, so none is lost.
    if let Some(entities) = v["entities"].as_array()
        && let Some(source) = crate::rich::source_of(&text, entities)
    {
        let found = crate::rich::relocate(&source, &text, &mentions);
        if found.len() == mentions.len() {
            return (source, found);
        }
    }
    (text, mentions)
}

/// The `formattedText` that sends `text` with `mentions`; `None` when a
/// mention does not fit the text or its user id is not a Telegram user id.
#[cfg(any(test, fuzzing))]
pub fn to_formatted(text: &str, mentions: &[Mention]) -> Option<Value> {
    to_formatted_message(&whinchat_protocol::OutgoingMessage {
        text: text.to_string(),
        mentions: mentions.to_vec(),
        ..Default::default()
    })
    .ok()
}

/// As [`to_formatted`], for a message that may carry formatting.
pub fn to_formatted_message(
    msg: &whinchat_protocol::OutgoingMessage,
) -> Result<Value, crate::rich::Refused> {
    if let Some(doc) = &msg.format {
        return crate::rich::formatted(doc);
    }
    mentions_formatted(msg).ok_or(crate::rich::Refused::Mention)
}

fn mentions_formatted(msg: &whinchat_protocol::OutgoingMessage) -> Option<Value> {
    let (text, mentions) = (msg.text.as_str(), msg.mentions.as_slice());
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
        "messagePoll" => (
            format!("[Poll] {}", text_of(&c["poll"]["question"])),
            Vec::new(),
            Vec::new(),
        ),
        _ => ("[Unsupported message]".into(), Vec::new(), Vec::new()),
    }
}

/// A text that is a plain string (TDLib before 1.8.46) or a `formattedText`.
fn text_of(v: &Value) -> &str {
    v["text"].as_str().or_else(|| v.as_str()).unwrap_or("")
}

/// The most options of a poll read from TDLib.
const MAX_POLL_OPTIONS: usize = 20;
/// The longest question or option read, in characters.
const MAX_POLL_TEXT: usize = 1_000;

fn clip(s: &str) -> String {
    s.chars().take(MAX_POLL_TEXT).collect()
}

/// A TDLib `poll` object as a [`Poll`]. The options are named by their position (what
/// `setPollAnswer` takes). `None` for a poll without question or options.
pub fn poll(p: &Value) -> Option<Poll> {
    let question = clip(text_of(&p["question"]));
    let options: Vec<PollOption> = p["options"]
        .as_array()?
        .iter()
        .take(MAX_POLL_OPTIONS)
        .enumerate()
        .map(|(i, o)| PollOption {
            id: i.to_string(),
            text: clip(text_of(&o["text"])),
            votes: num(&o["voter_count"])
                .map_or(0, |n| u32::try_from(n.max(0)).unwrap_or(u32::MAX)),
            mine: o["is_chosen"].as_bool().unwrap_or(false),
        })
        .collect();
    if question.trim().is_empty() || options.is_empty() {
        return None;
    }
    Some(Poll {
        question,
        options,
        multiple: kind(&p["type"]) == "pollTypeRegular"
            && p["type"]["allow_multiple_answers"]
                .as_bool()
                .unwrap_or(false),
        closed: p["is_closed"].as_bool().unwrap_or(false),
    })
}

/// The id TDLib gives a poll (what `updatePoll` names it by).
pub fn poll_id(content: &Value) -> Option<i64> {
    (kind(content) == "messagePoll")
        .then(|| num(&content["poll"]["id"]))
        .flatten()
}

/// The file a message carries, as TDLib describes it: the `file` objects of
/// the full file and of its preview (if there is a bitmap one), and what the
/// sender says about it.
pub struct Media<'a> {
    pub file: &'a Value,
    pub thumb: Option<&'a Value>,
    /// Sanitised.
    pub name: String,
    /// The sender's claim, empty when none or not plain.
    pub mime: String,
    pub size: Option<u64>,
}

/// The id of the attachment of message `id`: a Telegram message carries one
/// file, so the message names it.
pub fn attachment_id(message: i64) -> AttachmentId {
    AttachmentId(format!("m{message}"))
}

/// The message an attachment id names.
pub fn attachment_message(id: &AttachmentId) -> Option<i64> {
    let digits = id.0.strip_prefix('m')?;
    if digits.is_empty() || digits.len() > 19 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|m| *m > 0)
}

/// `file` when it is a TDLib file object (it has an id).
fn file_of(v: &Value) -> Option<&Value> {
    num(&v["id"]).map(|_| v)
}

/// The preview of a `thumbnail` object, when it is a bitmap TDLib can give.
fn bitmap_thumb(t: &Value) -> Option<&Value> {
    matches!(
        kind(&t["format"]),
        "thumbnailFormatJpeg" | "thumbnailFormatPng" | "thumbnailFormatWebp"
    )
    .then(|| file_of(&t["file"]))
    .flatten()
}

/// The size of a TDLib `file` object (the real one, else the expected one);
/// `None` when unknown.
pub fn file_size(file: &Value) -> Option<u64> {
    [&file["size"], &file["expected_size"]]
        .into_iter()
        .filter_map(num)
        .find(|s| *s > 0)
        .and_then(|s| u64::try_from(s).ok())
}

/// The file of a media message; `None` for text and for media without a file
/// (a location, a poll). Nothing is fetched.
pub fn media(c: &Value) -> Option<Media<'_>> {
    // The object that describes the file, the field of the file in it, the
    // field of its preview, a name and a type for when the sender gave none.
    let (key, file_key, thumb_key, name, mime) = match kind(c) {
        "messagePhoto" => ("photo", "", "", "photo.jpg", "image/jpeg"),
        "messageDocument" => ("document", "document", "thumbnail", "document", ""),
        "messageVideo" => ("video", "video", "thumbnail", "video", ""),
        "messageAudio" => ("audio", "audio", "album_cover_thumbnail", "audio", ""),
        "messageAnimation" => ("animation", "animation", "thumbnail", "animation", ""),
        "messageVoiceNote" => ("voice_note", "voice", "", "voice-note.ogg", "audio/ogg"),
        "messageVideoNote" => (
            "video_note",
            "video",
            "thumbnail",
            "video-note.mp4",
            "video/mp4",
        ),
        _ => return None,
    };
    let o = &c[key];
    let (file, thumb) = if key == "photo" {
        // The largest size is the photo, the smallest its preview.
        let sizes = o["sizes"].as_array()?;
        let area = |s: &&Value| {
            num(&s["width"])
                .unwrap_or(0)
                .saturating_mul(num(&s["height"]).unwrap_or(0))
        };
        let full = sizes.iter().max_by_key(area)?;
        let small = sizes
            .iter()
            .min_by_key(area)
            .filter(|s| !std::ptr::eq(*s, full));
        (
            file_of(&full["photo"])?,
            small.and_then(|s| file_of(&s["photo"])),
        )
    } else {
        (file_of(&o[file_key])?, bitmap_thumb(&o[thumb_key]))
    };
    let given = o["file_name"].as_str().unwrap_or("").trim();
    let claim = match o["mime_type"].as_str() {
        Some(m) if !m.is_empty() => m,
        _ => mime,
    };
    let claim = if claim.len() > 127 || claim.chars().any(char::is_control) {
        ""
    } else {
        claim
    };
    Some(Media {
        file,
        thumb,
        name: sanitize_filename(if given.is_empty() { name } else { given }),
        mime: claim.to_string(),
        size: file_size(file),
    })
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
        let emoji = emoji.filter(|e| e.len() <= MAX_EMOJI_BYTES);
        let (Some(emoji), Some(count)) = (emoji, r["total_count"].as_u64()) else {
            continue;
        };
        if out.len() >= MAX_REACTIONS {
            break;
        }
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
    let (text, mentions, _) = content(&m["content"]);
    let poll = (kind(&m["content"]) == "messagePoll")
        .then(|| poll(&m["content"]["poll"]))
        .flatten();
    // A poll shows as its card; the text is the question.
    let text = poll.as_ref().map_or(text, |p| p.question.clone());
    let attachment_info: Vec<Attachment> = media(&m["content"])
        .map(|f| Attachment {
            id: attachment_id(id),
            kind: kind_of(&f.mime, &f.name),
            thumbnail_available: f.thumb.is_some(),
            size: f.size,
            mime: f.mime,
            name: f.name,
        })
        .into_iter()
        .collect();
    // (The names of the list are the safe ones.)
    let attachments = attachment_info.iter().map(|a| a.name.clone()).collect();
    // The quoted message: a reply in the same chat (TDLib 1.8.21 and later
    // `reply_to`, before that `reply_to_message_id`).
    let reply = {
        let r = &m["reply_to"];
        let quoted = if kind(r) == "messageReplyToMessage" {
            // An answer to a message of another chat has no quote here.
            num(&r["message_id"]).filter(|_| num(&r["chat_id"]) == Some(chat))
        } else {
            num(&m["reply_to_message_id"])
        };
        quoted.filter(|q| *q > 0).map(|q| ReplyRef {
            id: MessageId(q.to_string()),
            sender_name: None,
            preview: None,
        })
    };
    // Telegram's own data: a mention entity naming the signed-in user, or the flag TDLib
    // sets on a message that mentions the user by `@username`. Never the plain text.
    let mentions_me = me.is_some_and(|me| {
        mentions
            .iter()
            .any(|x| x.account_or_user_id.0.parse::<i64>().ok() == Some(me))
    }) || m["contains_unread_mention"].as_bool().unwrap_or(false);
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
        attachment_info,
        reactions: reactions(&m["interaction_info"]),
        edited: num(&m["edit_date"]).is_some_and(|d| d > 0),
        deleted: false,
        reply_to: reply,
        mentions,
        mentions_me,
        poll,
        failed: kind(&m["sending_state"]) == "messageSendingStateFailed",
        ..Message::default()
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
        unread: unread_count(chat),
    })
}

/// The unread messages of a chat; a chat the person marked as unread counts at least one.
pub fn unread_count(chat: &Value) -> u32 {
    let n = u32::try_from(num(&chat["unread_count"]).unwrap_or(0).max(0)).unwrap_or(u32::MAX);
    if chat["is_marked_as_unread"].as_bool().unwrap_or(false) {
        n.max(1)
    } else {
        n
    }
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
    fn a_mention_the_source_escapes_is_kept() {
        let v = json!({"@type": "formattedText", "text": "x [Bob]", "entities": [
            {"@type": "textEntity", "offset": 0, "length": 1, "type": {"@type": "textEntityTypeBold"}},
            {"@type": "textEntity", "offset": 2, "length": 5,
                "type": {"@type": "textEntityTypeMentionName", "user_id": 1}}
        ]});
        let (text, mentions) = formatted(&v);
        assert_eq!(text, "x [Bob]");
        assert_eq!((mentions.len(), mentions[0].start), (1, 2));
    }

    #[test]
    fn a_message_telegram_refused_is_failed_not_sent() {
        let mut m = json!({
            "@type": "message", "id": 1048576, "chat_id": 99, "date": 1_700_000_000,
            "is_outgoing": true, "sender_id": {"@type": "messageSenderUser", "user_id": 1},
            "content": {"@type": "messageText", "text": {"@type": "formattedText", "text": "x",
                "entities": []}}
        });
        assert!(!message(&m, Some(1), &names).unwrap().failed);
        m["sending_state"] = json!({"@type": "messageSendingStateFailed"});
        assert!(message(&m, Some(1), &names).unwrap().failed);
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
        let mut elsewhere = m.clone();
        elsewhere["reply_to"]["chat_id"] = json!(42);
        assert!(
            message(&elsewhere, Some(1), &names)
                .unwrap()
                .reply_to
                .is_none()
        );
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
    fn a_mention_of_the_signed_in_user_is_flagged_from_service_data_only() {
        let with = |entities: Value, flag: Option<bool>, text: &str| {
            let mut m = json!({
                "@type": "message", "id": 1, "chat_id": 99, "date": 1_700_000_000,
                "sender_id": {"@type": "messageSenderUser", "user_id": 7},
                "content": {"@type": "messageText", "text": {"@type": "formattedText",
                    "text": text, "entities": entities}}
            });
            if let Some(f) = flag {
                m["contains_unread_mention"] = json!(f);
            }
            message(&m, Some(1000), &names).unwrap().mentions_me
        };
        let by = |user: i64, len: i64| {
            json!([{"offset": 3, "length": len, "type":
                {"@type": "textEntityTypeMentionName", "user_id": user}}])
        };
        assert!(with(by(1000, 5), None, "hi @Anna"));
        assert!(!with(by(2000, 5), None, "hi @Anna"));
        // TDLib's own flag for a mention by `@username`.
        assert!(with(json!([]), Some(true), "hi @anna"));
        assert!(!with(json!([]), Some(false), "hi @anna"));
        // The text alone is no reason.
        assert!(!with(json!([]), None, "hi @1000 and Anna"));
        // Hostile: a user id that is no number, an entity out of range.
        assert!(!with(
            json!([{"offset": 99, "length": 5, "type": {"@type": "textEntityTypeMentionName", "user_id": "x"}}]),
            None,
            "hi"
        ));
        // Without an own id only the flag counts.
        let m = json!({"id": 1, "chat_id": 9, "content": {"@type": "messageText",
            "text": {"text": "x", "entities": by(1000, 1)}}});
        assert!(!message(&m, None, &names).unwrap().mentions_me);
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
    fn files_of_media_are_found_without_fetching_anything() {
        let file = |id: i64, size: i64| json!({"@type": "file", "id": id, "size": size});
        let jpeg = |id| json!({"format": {"@type": "thumbnailFormatJpeg"}, "file": file(id, 10)});
        let v = json!({"@type": "messageVideo", "video": {"file_name": "c\u{202e}lip.mp4",
            "mime_type": "video/mp4", "thumbnail": jpeg(2), "video": file(1, 900)}});
        let video = media(&v).unwrap();
        assert_eq!(
            (video.name.as_str(), video.mime.as_str(), video.size),
            ("clip.mp4", "video/mp4", Some(900))
        );
        assert_eq!(num(&video.thumb.unwrap()["id"]), Some(2));
        // A preview that is not a bitmap is not offered; unknown sizes are None.
        let tgs = json!({"format": {"@type": "thumbnailFormatTgs"}, "file": file(3, 5)});
        let v = json!({"@type": "messageAudio", "audio": {"album_cover_thumbnail": tgs,
            "audio": file(4, 0)}});
        let audio = media(&v).unwrap();
        assert!(audio.thumb.is_none() && audio.size.is_none() && audio.name == "audio");
        let v = json!({"@type": "messageVoiceNote", "voice_note": {"voice": file(5, 7)}});
        let voice = media(&v).unwrap();
        assert_eq!(
            (voice.name.as_str(), voice.mime.as_str()),
            ("voice-note.ogg", "audio/ogg")
        );
        let v = json!({"@type": "messageVideoNote", "video_note": {"video": file(6, 7)}});
        assert_eq!(media(&v).unwrap().name, "video-note.mp4");
        // The photo is its largest size, the preview its smallest; one size has no preview.
        let size = |id, w, h| json!({"photo": file(id, 1), "width": w, "height": h});
        let v = json!({"@type": "messagePhoto", "photo": {"sizes": [
            size(7, 90, 60), size(8, 1280, 853), size(9, 320, 213)]}});
        let photo = media(&v).unwrap();
        assert_eq!(
            (num(&photo.file["id"]), num(&photo.thumb.unwrap()["id"])),
            (Some(8), Some(7))
        );
        let v = json!({"@type": "messagePhoto", "photo": {"sizes": [size(7, 90, 60)]}});
        assert!(media(&v).unwrap().thumb.is_none());
        // Without a file, or of another kind: nothing.
        for v in [
            json!({"@type": "messageDocument", "document": {"file_name": "a"}}),
            json!({"@type": "messagePhoto", "photo": {"sizes": []}}),
            json!({"@type": "messageText"}),
            json!(null),
        ] {
            assert!(media(&v).is_none());
        }
    }

    #[test]
    fn attachment_ids_name_their_message_and_nothing_else() {
        assert_eq!(
            attachment_message(&attachment_id(4_194_304)),
            Some(4_194_304)
        );
        for bad in [
            "",
            "m",
            "m0",
            "m-1",
            "m+1",
            "m 1",
            "1",
            "M1",
            "m1.0",
            "m99999999999999999999",
        ] {
            assert_eq!(attachment_message(&AttachmentId(bad.into())), None, "{bad}");
        }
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
    fn real_tdlib_wordings_of_flood_waits_and_wrong_inputs() {
        let wait = |v: Value| td_error(&v);
        // The text TDLib uses for a flood wait, with and without the field.
        let e = wait(
            json!({"@type": "error", "code": 429, "message": "Too Many Requests: retry after 17"}),
        );
        assert_eq!(e.kind(), ErrorKind::RateLimited);
        assert!(e.message().contains("17 seconds"), "{}", e.message());
        let e = wait(
            json!({"@type": "error", "code": 429, "message": "Too Many Requests", "retry_after": 9}),
        );
        assert!(e.message().contains("9 seconds"));
        // A huge or hostile value is capped, not trusted.
        let e = wait(
            json!({"@type": "error", "code": 429, "message": "retry after 99999999999999999999"}),
        );
        assert_eq!(e.kind(), ErrorKind::RateLimited);
        assert_eq!(
            wait(json!({"code": 400, "message": "PHONE_CODE_INVALID"})).kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            wait(json!({"code": 400, "message": "PASSWORD_HASH_INVALID"})).kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            wait(json!({"code": 400, "message": "PHONE_PASSWORD_FLOOD"})).kind(),
            ErrorKind::RateLimited
        );
    }

    #[test]
    fn code_timeout_and_password_hint_are_read_and_made_safe() {
        let code = auth_state(&json!({"@type": "authorizationStateWaitCode",
            "code_info": {"phone_number": "x", "timeout": 60}}));
        assert_eq!(
            code,
            AuthState::WaitCode {
                timeout: 60,
                serial: 0
            }
        );
        let huge = auth_state(&json!({"@type": "authorizationStateWaitCode",
            "code_info": {"timeout": u64::MAX}}));
        assert_eq!(
            huge,
            AuthState::WaitCode {
                timeout: 86_400,
                serial: 0
            }
        );
        let hint = auth_state(&json!({"@type": "authorizationStateWaitPassword",
            "password_hint": format!("pet\u{202e}name\n{}", "x".repeat(500))}));
        let AuthState::WaitPassword { hint } = hint else {
            panic!("not a password state");
        };
        assert!(
            hint.starts_with("petnamex") && hint.chars().count() <= 128,
            "{hint}"
        );
        assert_eq!(clean_hint("  \t "), "");
    }

    #[test]
    fn the_authorization_states_map() {
        let s = |t: &str| auth_state(&json!({"@type": t}));
        assert_eq!(s("authorizationStateWaitPhoneNumber"), AuthState::WaitPhone);
        assert_eq!(
            s("authorizationStateWaitCode"),
            AuthState::WaitCode {
                timeout: 0,
                serial: 0
            }
        );
        assert_eq!(
            s("authorizationStateWaitPassword"),
            AuthState::WaitPassword {
                hint: String::new()
            }
        );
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
        assert!(
            AuthState::WaitCode {
                timeout: 0,
                serial: 0
            }
            .is_settled()
                && !AuthState::WaitParameters.is_settled()
        );
    }
}

#[cfg(test)]
mod poll_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hostile_polls_are_bounded_or_refused() {
        let many: Vec<Value> = (0..500)
            .map(|i| json!({"text": format!("o{i}"), "voter_count": -5, "is_chosen": "yes"}))
            .collect();
        let p = poll(&json!({"question": "x".repeat(50_000), "options": many,
            "type": {"@type": "pollTypeRegular", "allow_multiple_answers": 1}}))
        .unwrap();
        assert_eq!(p.options.len(), MAX_POLL_OPTIONS);
        assert_eq!(p.question.chars().count(), MAX_POLL_TEXT);
        assert!(p.options.iter().all(|o| o.votes == 0 && !o.mine));
        assert!(!p.multiple, "only a real boolean counts");
        let big =
            poll(&json!({"question": "q", "options": [{"text": "a", "voter_count": u64::MAX}]}));
        assert_eq!(big.unwrap().options[0].votes, 0);
        for bad in [
            json!(null),
            json!([]),
            json!({"question": "q"}),
            json!({"question": "q", "options": []}),
            json!({"question": "", "options": [{"text": "a"}]}),
            json!({"question": "q", "options": "abc"}),
        ] {
            assert!(poll(&bad).is_none(), "{bad}");
        }
        assert_eq!(
            poll_id(&json!({"@type": "messagePoll", "poll": {"id": "77"}})),
            Some(77)
        );
        assert_eq!(
            poll_id(&json!({"@type": "messageText", "poll": {"id": 7}})),
            None
        );
    }
}

#[cfg(test)]
mod reaction_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reactions_are_read_from_both_shapes_and_odd_entries_are_skipped() {
        let new = json!({"reactions": {"reactions": [
            {"type": {"@type": "reactionTypeEmoji", "emoji": "👍"}, "total_count": 3, "is_chosen": true},
            {"type": {"@type": "reactionTypeCustomEmoji", "custom_emoji_id": "5"}, "total_count": 2},
            {"type": {"@type": "reactionTypeEmoji"}, "total_count": 1},
            {"type": {"@type": "reactionTypeEmoji", "emoji": "🎉"}, "total_count": -4},
            {"type": {"@type": "reactionTypeEmoji", "emoji": "😀"}, "total_count": u64::MAX},
        ]}});
        let got: Vec<_> = reactions(&new)
            .into_iter()
            .map(|r| (r.emoji, r.count, r.mine))
            .collect();
        assert_eq!(
            got,
            [
                ("👍".to_string(), 3, true),
                ("😀".to_string(), u32::MAX, false)
            ]
        );
        let old = json!({"reactions": [{"reaction": "❤", "total_count": 1}]});
        assert_eq!(reactions(&old)[0].emoji, "❤");
        for odd in [
            json!(null),
            json!([]),
            json!({"reactions": "x"}),
            json!({"reactions": {"reactions": 5}}),
        ] {
            assert!(reactions(&odd).is_empty(), "{odd}");
        }
    }

    #[test]
    fn reactions_are_bounded_in_number_and_length() {
        let mut list = vec![
            json!({"type": {"@type": "reactionTypeEmoji", "emoji": "x".repeat(1 << 20)}, "total_count": 1}),
        ];
        list.extend((0..200).map(|i| json!({"type": {"@type": "reactionTypeCustomEmoji", "custom_emoji_id": i.to_string()}, "total_count": 1})));
        list.extend((0..20_001).map(|i| json!({"type": {"@type": "reactionTypeEmoji", "emoji": format!("e{i}")}, "total_count": 1})));
        let got = reactions(&json!({"reactions": {"reactions": list}}));
        assert_eq!(got.len(), MAX_REACTIONS);
        // The long emoji and the custom ones take no place.
        assert_eq!(got[0].emoji, "e0");
    }
}
