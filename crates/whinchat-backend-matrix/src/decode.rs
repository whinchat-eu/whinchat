// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Matrix room events as Whinchat messages, without the SDK and without a
//! server: every function takes the event as JSON (as `/sync` and
//! `/messages` deliver it, already decrypted by the SDK) and is tested with
//! fixtures. The SDK parses and decrypts the wire format; this module only
//! decides what the interface shows.
//!
//! [`Timeline`] keeps the state of the messages it has seen (text, edits,
//! reactions, deletion) so that an edit, a reaction or a redaction arriving
//! alone can be turned into the new full state the `Event`s of the contract
//! carry. It is bounded ([`MAX_ENTRIES`]).

use std::collections::{HashMap, VecDeque};

use serde_json::Value;
use whinchat_protocol::{
    AccountId, Attachment, AttachmentId, AttachmentKind, ConversationId, Mention, Message,
    MessageId, Reaction, ReplyRef, Sender,
};

/// The text shown for a message that could not be decrypted (no keys yet).
pub const UNDECRYPTABLE: &str = "[This message could not be decrypted]";
/// The mark before the text of a message that came in plain into an encrypted room.
pub const NOT_ENCRYPTED: &str = "[Not encrypted] ";
/// The most messages a [`Timeline`] remembers.
pub const MAX_ENTRIES: usize = 4000;
/// The longest text kept in a preview of a quoted message.
const PREVIEW_CHARS: usize = 80;
/// The most people a message mentions, as the other backends keep.
const MAX_MENTIONS: usize = 100;
/// The most different reaction keys a message keeps; a new key past them is dropped.
const MAX_REACTION_KEYS: usize = 100;
/// The longest reaction key taken in (an emoji or a short text; ours sends at most 64
/// bytes): with [`MAX_REACTION_KEYS`] a message stays far within a frame.
const MAX_REACTION_KEY_BYTES: usize = 1024;
/// The most reactions a message keeps, as many as a poll keeps voters.
const MAX_REACTIONS: usize = 10_000;
/// The most events of one person with the same key a message keeps; they count once.
const MAX_REACTION_COPIES: usize = 4;

/// What the decoder needs to know about the account and the room.
pub struct Ctx<'a> {
    /// The signed-in account's Matrix id.
    pub own: &'a str,
    pub room: &'a str,
    /// Display names by Matrix id; unknown ids show their local part.
    pub names: &'a HashMap<String, String>,
    /// The event came in plain into an encrypted room: its text is marked with
    /// [`NOT_ENCRYPTED`]. Set by the caller per event, never from the event itself.
    pub plain: bool,
}

impl Ctx<'_> {
    fn name_of(&self, user: &str) -> String {
        self.names
            .get(user)
            .filter(|n| !n.is_empty())
            .cloned()
            .unwrap_or_else(|| local_part(user))
    }
}

/// `@alice:example.org` becomes `alice`.
#[must_use]
pub fn local_part(user: &str) -> String {
    user.trim_start_matches('@')
        .split(':')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn s<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    v.get(key).and_then(Value::as_str)
}

/// The kind of a media message, from its `msgtype`.
fn kind_of(msgtype: &str, mime: &str) -> AttachmentKind {
    match msgtype {
        "m.image" => AttachmentKind::Image,
        "m.video" => AttachmentKind::Video,
        "m.audio" => AttachmentKind::Audio,
        _ if mime.starts_with("image/") => AttachmentKind::Image,
        _ if mime == "application/pdf" || mime.starts_with("text/") => AttachmentKind::Document,
        _ => AttachmentKind::Other,
    }
}

/// Drops the quoted lines (`> <@user> text`) and the blank line after them
/// that older clients put in front of an answer's text.
#[must_use]
pub fn strip_reply_fallback(body: &str) -> String {
    if !body.starts_with("> ") {
        return body.to_string();
    }
    let mut lines = body.lines().peekable();
    while lines.peek().is_some_and(|l| l.starts_with('>')) {
        lines.next();
    }
    // The blank separator line.
    if lines.peek().is_some_and(|l| l.trim().is_empty()) {
        lines.next();
    }
    lines.collect::<Vec<_>>().join("\n")
}

/// The ranges of `user_ids` in `body`, found by id, `@local part` or display
/// name (Matrix carries only the ids; the text is the client's own). Each id
/// counts once, and only the first [`MAX_MENTIONS`] ids are looked for: the
/// list comes from the sender and may repeat one id thousands of times.
#[must_use]
pub fn find_mentions(
    body: &str,
    user_ids: &[&str],
    names: &HashMap<String, String>,
) -> Vec<Mention> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in user_ids
        .iter()
        .filter(|id| seen.insert(**id))
        .take(MAX_MENTIONS)
    {
        let at_local = format!("@{}", local_part(id));
        let mut candidates = vec![(*id).to_string(), at_local];
        if let Some(n) = names.get(*id).filter(|n| !n.is_empty()) {
            candidates.push(format!("@{n}"));
            candidates.push(n.clone());
            // A name two members share is shown with the id; the text has the bare name.
            if let Some(bare) = n
                .strip_suffix(&format!(" ({id})"))
                .filter(|b| !b.is_empty())
            {
                candidates.push(format!("@{bare}"));
                candidates.push(bare.to_string());
            }
        }
        for c in candidates {
            if let Some(byte) = body.find(&c) {
                out.push(Mention {
                    start: body[..byte].chars().count(),
                    len: c.chars().count(),
                    account_or_user_id: AccountId((*id).to_string()),
                });
                break;
            }
        }
    }
    out.sort_by_key(|m| m.start);
    out
}

fn mention_ids(content: &Value) -> Vec<&str> {
    content
        .pointer("/m.mentions/user_ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// What an event is, for the [`Timeline`].
#[allow(clippy::large_enum_variant)] // short-lived values, one per event
#[derive(Clone, Debug, PartialEq)]
pub enum Decoded {
    /// A message (text, notice, emote, file) or a tombstone of a deleted one.
    Message(Message),
    /// A replacement of `target`'s text by the sender of this event.
    Edit {
        id: String,
        target: String,
        sender: String,
        text: String,
        mentions: Vec<Mention>,
        mentions_me: bool,
    },
    /// An emoji reaction to `target`.
    Reaction {
        id: String,
        target: String,
        sender: String,
        key: String,
    },
    /// The deletion of the event `target` (a message or a reaction).
    Redaction { target: String },
    /// Anything the interface does not show (state events, receipts, ...).
    Other,
    /// A response to the poll `target`: the answers `selected` (see `poll.rs`).
    PollVote {
        id: String,
        target: String,
        sender: String,
        at: i64,
        selected: Vec<String>,
    },
    /// The end of the poll `target`.
    PollEnd {
        target: String,
        sender: String,
        at: i64,
    },
}

/// Whether the content's `m.mentions` names the own account: the only source of
/// `mentions_me` (the text is never searched).
fn mentions_own_id(content: &Value, ctx: &Ctx<'_>) -> bool {
    !ctx.own.is_empty() && mention_ids(content).contains(&ctx.own)
}

/// The `m.new_content` of an edit, as (`text`, `mentions`, `mentions_me`).
fn edit_of(ev: &Value, ctx: &Ctx<'_>) -> Option<(String, Vec<Mention>, bool)> {
    let c = ev.get("content")?;
    let rel = c.get("m.relates_to")?;
    if s(rel, "rel_type") != Some("m.replace") {
        return None;
    }
    let new = c.get("m.new_content")?;
    let text = marked(ctx, crate::rich::text_of(new)?);
    let ids = mention_ids(new);
    let mentions = find_mentions(&text, &ids, ctx.names);
    Some((text, mentions, mentions_own_id(new, ctx)))
}

/// Whether the text of an event comes from its HTML body.
fn is_html(c: &Value) -> bool {
    s(c, "format") == Some(crate::rich::HTML_FORMAT) && s(c, "formatted_body").is_some()
}

/// The file name of a media event as the sender wrote it.
fn raw_file_name(c: &Value) -> &str {
    s(c, "filename").or_else(|| s(c, "body")).unwrap_or("file")
}

fn media_of(c: &Value, msgtype: &str, event_id: &str) -> Option<Attachment> {
    if !matches!(msgtype, "m.image" | "m.file" | "m.audio" | "m.video") {
        return None;
    }
    let info = c.get("info").unwrap_or(&Value::Null);
    let mime = s(info, "mimetype").unwrap_or_default().to_string();
    let name = whinchat_protocol::sanitize_filename(raw_file_name(c));
    Some(Attachment {
        id: AttachmentId(event_id.to_string()),
        name,
        kind: kind_of(msgtype, &mime),
        mime,
        size: info.get("size").and_then(Value::as_u64),
        thumbnail_available: info.get("thumbnail_url").is_some()
            || info.get("thumbnail_file").is_some(),
    })
}

/// Decodes one event.
#[must_use]
pub fn decode(ev: &Value, ctx: &Ctx<'_>) -> Decoded {
    let Some(kind) = s(ev, "type") else {
        return Decoded::Other;
    };
    let id = s(ev, "event_id").unwrap_or_default().to_string();
    let sender = s(ev, "sender").unwrap_or_default().to_string();
    let content = ev.get("content").unwrap_or(&Value::Null);
    match kind {
        "m.room.redaction" => {
            // Room versions before 11 carry `redacts` outside the content.
            match s(ev, "redacts").or_else(|| s(content, "redacts")) {
                Some(t) => Decoded::Redaction {
                    target: t.to_string(),
                },
                None => Decoded::Other,
            }
        }
        "m.reaction" => {
            let rel = content.get("m.relates_to").unwrap_or(&Value::Null);
            match (s(rel, "rel_type"), s(rel, "event_id"), s(rel, "key")) {
                (Some("m.annotation"), Some(target), Some(key))
                    if !key.is_empty() && key.len() <= MAX_REACTION_KEY_BYTES =>
                {
                    Decoded::Reaction {
                        id,
                        target: target.to_string(),
                        sender,
                        key: key.to_string(),
                    }
                }
                _ => Decoded::Other,
            }
        }
        "m.room.encrypted" => Decoded::Message(base(ev, ctx, UNDECRYPTABLE.to_string())),
        k if crate::poll::is_start(k) => {
            if ev.pointer("/unsigned/redacted_because").is_some() {
                return Decoded::Message(Message {
                    deleted: true,
                    text: String::new(),
                    ..base(ev, ctx, String::new())
                });
            }
            let Some(spec) = crate::poll::parse_start(content) else {
                return Decoded::Other;
            };
            let text = crate::poll::fallback_text(content).unwrap_or_else(|| spec.question.clone());
            let mut m = base(ev, ctx, text);
            m.poll = Some(crate::poll::State::new(spec, &sender).poll(ctx.own));
            m.thread_root = crate::convo::thread_root_of(content).map(|t| MessageId(t.to_string()));
            Decoded::Message(m)
        }
        k if crate::poll::is_response(k) => match crate::poll::target_of(content) {
            Some(target) => Decoded::PollVote {
                id,
                target: target.to_string(),
                sender,
                at: ev
                    .get("origin_server_ts")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
                selected: crate::poll::parse_response(content),
            },
            None => Decoded::Other,
        },
        k if crate::poll::is_end(k) => match crate::poll::target_of(content) {
            Some(target) => Decoded::PollEnd {
                target: target.to_string(),
                sender,
                at: ev
                    .get("origin_server_ts")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
            },
            None => Decoded::Other,
        },
        "m.room.message" => {
            if let Some((text, mentions, mentions_me)) = edit_of(ev, ctx) {
                let target = s(&content["m.relates_to"], "event_id").unwrap_or_default();
                return Decoded::Edit {
                    id,
                    target: target.to_string(),
                    sender,
                    text,
                    mentions,
                    mentions_me,
                };
            }
            if ev.pointer("/unsigned/redacted_because").is_some() || content.is_null() {
                return Decoded::Message(Message {
                    deleted: true,
                    text: String::new(),
                    ..base(ev, ctx, String::new())
                });
            }
            let msgtype = s(content, "msgtype").unwrap_or("m.text");
            if msgtype == "m.key.verification.request" {
                return Decoded::Other;
            }
            let thread = crate::convo::thread_root_of(content);
            let reply_id = crate::convo::quoted_id(content);
            // A body with HTML is read through the allowlist (the reply fallback is
            // dropped there); the plain one has its quoted lines cut off.
            let mut body = crate::rich::text_of(content).unwrap_or_default();
            if reply_id.is_some() && !is_html(content) {
                body = strip_reply_fallback(&body);
            }
            let media = media_of(content, msgtype, &id);
            // A media message's body is its file name unless a caption is
            // given as well (`filename` differs from `body`).
            let text = match &media {
                Some(_)
                    if s(content, "filename").is_none_or(|f| f == body)
                        && raw_file_name(content) == body =>
                {
                    String::new()
                }
                _ => body,
            };
            let mut m = base(ev, ctx, text);
            if let Some(media) = media {
                m.attachments = vec![media.name.clone()];
                m.attachment_info = vec![media];
            }
            m.thread_root = thread.map(|t| MessageId(t.to_string()));
            m.reply_to = reply_id.map(|r| ReplyRef {
                id: MessageId(r.to_string()),
                sender_name: None,
                preview: None,
            });
            let ids = mention_ids(content);
            m.mentions = find_mentions(&m.text, &ids, ctx.names);
            m.mentions_me = mentions_own_id(content, ctx);
            // An edit the server bundled with the original.
            if let Some(rep) = ev.pointer("/unsigned/m.relations/m.replace")
                && s(rep, "sender") == Some(sender.as_str())
                && let Some((text, mentions, mentions_me)) = edit_of(rep, ctx)
            {
                m.text = text;
                m.mentions = mentions;
                m.mentions_me = mentions_me;
                m.edited = true;
            }
            Decoded::Message(m)
        }
        _ => Decoded::Other,
    }
}

/// `text` with the mark of a plain event in an encrypted room.
fn marked(ctx: &Ctx<'_>, text: String) -> String {
    if ctx.plain {
        format!("{NOT_ENCRYPTED}{text}")
    } else {
        text
    }
}

fn base(ev: &Value, ctx: &Ctx<'_>, text: String) -> Message {
    let sender = s(ev, "sender").unwrap_or_default();
    let text = marked(ctx, text);
    Message {
        id: MessageId(s(ev, "event_id").unwrap_or_default().to_string()),
        conversation: ConversationId(ctx.room.to_string()),
        sender: Sender {
            id: Some(AccountId(sender.to_string())),
            name: ctx.name_of(sender),
        },
        text,
        sent_at_ms: ev.get("origin_server_ts").and_then(Value::as_i64),
        from_me: sender == ctx.own,
        ..Message::default()
    }
}

/// A short, single-line text for quotes and previews.
#[must_use]
pub fn preview_of(text: &str) -> String {
    let one: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(PREVIEW_CHARS)
        .collect();
    one.trim().to_string()
}

/// One change a [`Timeline`] found in an event.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    New(Message),
    Edited(Message),
    Deleted {
        conversation: ConversationId,
        message: MessageId,
    },
    Reactions {
        conversation: ConversationId,
        message: MessageId,
        reactions: Vec<Reaction>,
    },
    /// The counts or the state of a poll changed.
    Poll {
        conversation: ConversationId,
        message: MessageId,
        poll: whinchat_protocol::Poll,
    },
    /// The event refers to a message the timeline has not seen: the caller
    /// fetches the event `target` and applies it, then this event again.
    NeedsTarget(String),
}

struct Entry {
    msg: Message,
    sender: String,
    /// (reaction event id, sender, key), in the order they arrived.
    reactions: Vec<(String, String, String)>,
    /// The votes of a poll message.
    poll: Option<crate::poll::State>,
    /// Stored as the placeholder of an event that could not be decrypted.
    undecryptable: bool,
}

/// The state of the messages seen so far.
#[derive(Default)]
pub struct Timeline {
    entries: HashMap<String, Entry>,
    order: VecDeque<String>,
    /// Reaction event id to the message it belongs to.
    reaction_target: HashMap<String, String>,
    /// Poll response event id to the poll message it belongs to.
    vote_target: HashMap<String, String>,
}

fn reaction_list(own: &str, rs: &[(String, String, String)]) -> Vec<Reaction> {
    let mut out: Vec<Reaction> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (_, sender, key) in rs {
        // A person counts once per key.
        if !seen.insert((sender, key)) {
            continue;
        }
        let mine = sender == own;
        match out.iter_mut().find(|r| &r.emoji == key) {
            Some(r) => {
                r.count += 1;
                r.mine |= mine;
            }
            None => out.push(Reaction {
                emoji: key.clone(),
                count: 1,
                mine,
            }),
        }
    }
    out
}

impl Timeline {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The current state of a message, if seen.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Message> {
        self.entries.get(id).map(|e| &e.msg)
    }

    /// The messages of `ids` in `room`, in that order (unknown ids are skipped). The timeline
    /// is shared by all rooms: a message stored for another room under the same id is skipped
    /// too, or a server could show it, unmarked, in an encrypted room.
    #[must_use]
    pub fn messages(&self, ids: &[String], room: &str) -> Vec<Message> {
        ids.iter()
            .filter(|i| self.in_room(i, room))
            .filter_map(|i| self.get(i).cloned())
            .collect()
    }

    fn insert(&mut self, id: String, e: Entry) {
        if self.entries.insert(id.clone(), e).is_none() {
            self.order.push_back(id);
            while self.order.len() > MAX_ENTRIES {
                if let Some(old) = self.order.pop_front() {
                    self.entries.remove(&old);
                    self.reaction_target.retain(|_, t| t != &old);
                    self.vote_target.retain(|_, t| t != &old);
                }
            }
        }
    }

    /// Whether the message `id` is known and belongs to `room`. The timeline is
    /// shared by all rooms; an event of another room that names it is ignored.
    fn in_room(&self, id: &str, room: &str) -> bool {
        self.entries
            .get(id)
            .is_some_and(|e| e.msg.conversation.0 == room)
    }

    fn fill_reply(&self, m: &mut Message) {
        if let Some(r) = &mut m.reply_to
            && let Some(q) = self.entries.get(&r.id.0)
            && q.msg.conversation == m.conversation
        {
            r.sender_name = Some(q.msg.sender.name.clone());
            r.preview = Some(preview_of(&q.msg.text));
        }
    }

    /// A message seen before as an undecryptable placeholder that now came
    /// decrypted (its key arrived later) takes the placeholder's place; the
    /// reactions stay. Anything else seen before changes nothing.
    fn decrypted_later(&mut self, mut m: Message, ev: &Value, undecryptable: bool) -> Vec<Change> {
        let sender = m.sender.id.clone().map_or_else(String::new, |a| a.0);
        let placeholder = self.entries.get(&m.id.0).is_some_and(|e| {
            e.undecryptable
                && !e.msg.deleted
                && !e.msg.edited
                && e.sender == sender
                && e.msg.conversation == m.conversation
        });
        if undecryptable || !placeholder {
            return Vec::new();
        }
        self.fill_reply(&mut m);
        let Some(e) = self.entries.get_mut(&m.id.0) else {
            return Vec::new();
        };
        m.reactions = std::mem::take(&mut e.msg.reactions);
        e.poll = m
            .poll
            .is_some()
            .then(|| {
                crate::poll::parse_start(ev.get("content").unwrap_or(&Value::Null))
                    .map(|spec| crate::poll::State::new(spec, &sender))
            })
            .flatten();
        e.msg = m;
        e.undecryptable = false;
        vec![Change::Edited(e.msg.clone())]
    }

    /// Applies an event and tells what changed. Applying an event twice
    /// changes no stored message the second time: no `New`, `Edited` or
    /// `Reactions` follows (an event whose target is unknown is reported as
    /// `NeedsTarget`, or a `Deleted` of an unknown id, again).
    pub fn apply(&mut self, ev: &Value, ctx: &Ctx<'_>) -> Vec<Change> {
        match decode(ev, ctx) {
            Decoded::Message(mut m) => {
                let undecryptable = s(ev, "type") == Some("m.room.encrypted");
                if self.entries.contains_key(&m.id.0) {
                    return self.decrypted_later(m, ev, undecryptable);
                }
                self.fill_reply(&mut m);
                let sender = m.sender.id.clone().map_or_else(String::new, |a| a.0);
                let author = sender.clone();
                self.insert(
                    m.id.0.clone(),
                    Entry {
                        msg: m.clone(),
                        sender,
                        reactions: Vec::new(),
                        poll: m
                            .poll
                            .is_some()
                            .then(|| {
                                crate::poll::parse_start(ev.get("content").unwrap_or(&Value::Null))
                                    .map(|spec| crate::poll::State::new(spec, &author))
                            })
                            .flatten(),
                        undecryptable,
                    },
                );
                vec![Change::New(m)]
            }
            Decoded::Edit {
                target,
                sender,
                text,
                mentions,
                mentions_me,
                ..
            } => {
                let Some(e) = self.entries.get_mut(&target) else {
                    return vec![Change::NeedsTarget(target)];
                };
                if e.msg.conversation.0 != ctx.room {
                    return Vec::new();
                }
                // Only the author may edit; anything else is ignored.
                if e.sender != sender || e.msg.deleted {
                    return Vec::new();
                }
                if e.msg.text == text && e.msg.edited {
                    return Vec::new();
                }
                e.msg.text = text;
                e.msg.mentions = mentions;
                e.msg.mentions_me = mentions_me;
                e.msg.edited = true;
                vec![Change::Edited(e.msg.clone())]
            }
            Decoded::Reaction {
                id,
                target,
                sender,
                key,
            } => {
                let Some(e) = self.entries.get_mut(&target) else {
                    return vec![Change::NeedsTarget(target)];
                };
                if e.msg.conversation.0 != ctx.room {
                    return Vec::new();
                }
                if e.reactions.len() >= MAX_REACTIONS || e.reactions.iter().any(|(i, ..)| i == &id)
                {
                    return Vec::new();
                }
                // A person counts once per key, however many events their server sends; a
                // few copies are kept, so taking one back leaves the reaction counted.
                let copies = e
                    .reactions
                    .iter()
                    .filter(|(_, s, k)| s == &sender && k == &key)
                    .count();
                if copies > 0 {
                    if copies < MAX_REACTION_COPIES {
                        e.reactions.push((id.clone(), sender, key));
                        self.reaction_target.insert(id, target);
                    }
                    return Vec::new();
                }
                // Anybody in the room picks the keys, and each one is a list element of
                // every frame that carries the message.
                let (mine, keys) = (sender == ctx.own, e.msg.reactions.len());
                match e.msg.reactions.iter_mut().find(|r| r.emoji == key) {
                    Some(r) => {
                        r.count += 1;
                        r.mine |= mine;
                    }
                    None if keys >= MAX_REACTION_KEYS => return Vec::new(),
                    None => e.msg.reactions.push(Reaction {
                        emoji: key.clone(),
                        count: 1,
                        mine,
                    }),
                }
                e.reactions.push((id.clone(), sender, key));
                let change = Change::Reactions {
                    conversation: e.msg.conversation.clone(),
                    message: e.msg.id.clone(),
                    reactions: e.msg.reactions.clone(),
                };
                self.reaction_target.insert(id, target);
                vec![change]
            }
            Decoded::PollVote {
                id,
                target,
                sender,
                at,
                selected,
            } => {
                let Some(e) = self.entries.get_mut(&target) else {
                    return vec![Change::NeedsTarget(target)];
                };
                if e.msg.conversation.0 != ctx.room {
                    return Vec::new();
                }
                let Some(p) = e.poll.as_mut() else {
                    return Vec::new();
                };
                let replaced = p.vote_of(&sender).map(str::to_string);
                if !p.vote(&sender, at, &id, &selected) {
                    return Vec::new();
                }
                if let Some(old) = replaced {
                    self.vote_target.remove(&old);
                }
                let poll = p.poll(ctx.own);
                e.msg.poll = Some(poll.clone());
                let change = Change::Poll {
                    conversation: e.msg.conversation.clone(),
                    message: e.msg.id.clone(),
                    poll,
                };
                self.vote_target.insert(id, target);
                vec![change]
            }
            Decoded::PollEnd { target, sender, at } => {
                let Some(e) = self.entries.get_mut(&target) else {
                    return vec![Change::NeedsTarget(target)];
                };
                if e.msg.conversation.0 != ctx.room {
                    return Vec::new();
                }
                let Some(p) = e.poll.as_mut() else {
                    return Vec::new();
                };
                if !p.end(&sender, at) {
                    return Vec::new();
                }
                let poll = p.poll(ctx.own);
                e.msg.poll = Some(poll.clone());
                vec![Change::Poll {
                    conversation: e.msg.conversation.clone(),
                    message: e.msg.id.clone(),
                    poll,
                }]
            }
            Decoded::Redaction { target } => {
                let here = |owners: &HashMap<String, String>| {
                    owners
                        .get(&target)
                        .is_some_and(|o| self.in_room(o, ctx.room))
                };
                let (vote_here, reaction_here) =
                    (here(&self.vote_target), here(&self.reaction_target));
                if vote_here
                    && let Some(owner) = self.vote_target.remove(&target)
                    && let Some(e) = self.entries.get_mut(&owner)
                    && let Some(p) = e.poll.as_mut()
                    && p.retract(&target)
                {
                    let poll = p.poll(ctx.own);
                    e.msg.poll = Some(poll.clone());
                    return vec![Change::Poll {
                        conversation: e.msg.conversation.clone(),
                        message: e.msg.id.clone(),
                        poll,
                    }];
                }
                if reaction_here
                    && let Some(owner) = self.reaction_target.remove(&target)
                    && let Some(e) = self.entries.get_mut(&owner)
                {
                    e.reactions.retain(|(i, ..)| i != &target);
                    e.msg.reactions = reaction_list(ctx.own, &e.reactions);
                    return vec![Change::Reactions {
                        conversation: e.msg.conversation.clone(),
                        message: e.msg.id.clone(),
                        reactions: e.msg.reactions.clone(),
                    }];
                }
                match self.entries.get_mut(&target) {
                    Some(e) if e.msg.conversation.0 != ctx.room => Vec::new(),
                    Some(e) if !e.msg.deleted => {
                        e.msg.deleted = true;
                        e.msg.text.clear();
                        e.msg.reactions.clear();
                        e.msg.attachments.clear();
                        e.msg.attachment_info.clear();
                        e.msg.poll = None;
                        e.poll = None;
                        e.reactions.clear();
                        vec![Change::Deleted {
                            conversation: e.msg.conversation.clone(),
                            message: e.msg.id.clone(),
                        }]
                    }
                    Some(_) => Vec::new(),
                    // Unknown: a deleted message of an old window or a
                    // reaction not seen. The interface ignores unknown ids.
                    None => vec![Change::Deleted {
                        conversation: ConversationId(ctx.room.to_string()),
                        message: MessageId(target),
                    }],
                }
            }
            Decoded::Other => Vec::new(),
        }
    }

    /// The poll `id` is, if it is one (the answers and the limit).
    #[must_use]
    pub fn poll_spec(&self, id: &str) -> Option<crate::poll::Spec> {
        Some(self.entries.get(id)?.poll.as_ref()?.spec.clone())
    }

    /// Whether the poll `id` is known to be closed.
    #[must_use]
    pub fn poll_closed(&self, id: &str) -> bool {
        self.entries
            .get(id)
            .and_then(|e| e.poll.as_ref())
            .is_some_and(crate::poll::State::closed)
    }

    /// Whether `user` created the poll `id`.
    #[must_use]
    pub fn poll_is_by(&self, id: &str, user: &str) -> bool {
        self.entries
            .get(id)
            .and_then(|e| e.poll.as_ref())
            .is_some_and(|p| p.author == user)
    }

    /// The id of the own reaction `key` on `target`, to take it back.
    #[must_use]
    pub fn own_reaction(&self, own: &str, target: &str, key: &str) -> Option<String> {
        self.entries
            .get(target)?
            .reactions
            .iter()
            .find(|(_, s, k)| s == own && k == key)
            .map(|(i, ..)| i.clone())
    }
}

/// The content of an outgoing edit: `m.replace` of `target` with the new text
/// (the fallback `body` carries a `* ` as the specification asks).
#[must_use]
pub fn edit_content(target: &str, text: &str, mention_ids: &[String], html: Option<&str>) -> Value {
    let mut new = serde_json::json!({ "msgtype": "m.text", "body": text });
    let mut c = serde_json::json!({
        "msgtype": "m.text",
        "body": format!("* {text}"),
        "m.relates_to": { "rel_type": "m.replace", "event_id": target },
    });
    if let Some(html) = html {
        new["format"] = crate::rich::HTML_FORMAT.into();
        new["formatted_body"] = html.into();
        c["format"] = crate::rich::HTML_FORMAT.into();
        c["formatted_body"] = format!("* {html}").into();
    }
    if !mention_ids.is_empty() {
        let m = serde_json::json!({ "user_ids": mention_ids });
        new["m.mentions"] = m.clone();
        // The mentions of an edit notify only people mentioned anew; the
        // outer copy stays empty so nobody is notified twice.
        c["m.mentions"] = serde_json::json!({});
    }
    c["m.new_content"] = new;
    c
}

#[cfg(test)]
#[allow(clippy::needless_pass_by_value)]
mod tests;
