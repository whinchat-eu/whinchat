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
/// The most messages a [`Timeline`] remembers.
pub const MAX_ENTRIES: usize = 4000;
/// The longest text kept in a preview of a quoted message.
const PREVIEW_CHARS: usize = 80;

/// What the decoder needs to know about the account and the room.
pub struct Ctx<'a> {
    /// The signed-in account's Matrix id.
    pub own: &'a str,
    pub room: &'a str,
    /// Display names by Matrix id; unknown ids show their local part.
    pub names: &'a HashMap<String, String>,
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
/// name (Matrix carries only the ids; the text is the client's own).
#[must_use]
pub fn find_mentions(
    body: &str,
    user_ids: &[&str],
    names: &HashMap<String, String>,
) -> Vec<Mention> {
    let mut out = Vec::new();
    for id in user_ids {
        let at_local = format!("@{}", local_part(id));
        let mut candidates = vec![(*id).to_string(), at_local];
        if let Some(n) = names.get(*id).filter(|n| !n.is_empty()) {
            candidates.push(format!("@{n}"));
            candidates.push(n.clone());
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
}

/// The `m.new_content` of an edit, as (text, mentions).
fn edit_of(ev: &Value, ctx: &Ctx<'_>) -> Option<(String, Vec<Mention>)> {
    let c = ev.get("content")?;
    let rel = c.get("m.relates_to")?;
    if s(rel, "rel_type") != Some("m.replace") {
        return None;
    }
    let new = c.get("m.new_content")?;
    let text = crate::rich::text_of(new)?;
    let ids = mention_ids(new);
    let mentions = find_mentions(&text, &ids, ctx.names);
    Some((text, mentions))
}

/// Whether the text of an event comes from its HTML body.
fn is_html(c: &Value) -> bool {
    s(c, "format") == Some(crate::rich::HTML_FORMAT) && s(c, "formatted_body").is_some()
}

fn media_of(c: &Value, msgtype: &str, event_id: &str) -> Option<Attachment> {
    if !matches!(msgtype, "m.image" | "m.file" | "m.audio" | "m.video") {
        return None;
    }
    let info = c.get("info").unwrap_or(&Value::Null);
    let mime = s(info, "mimetype").unwrap_or_default().to_string();
    let name = s(c, "filename")
        .or_else(|| s(c, "body"))
        .unwrap_or("file")
        .to_string();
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
                (Some("m.annotation"), Some(target), Some(key)) if !key.is_empty() => {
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
        "m.room.message" => {
            if let Some((text, mentions)) = edit_of(ev, ctx) {
                let target = s(&content["m.relates_to"], "event_id").unwrap_or_default();
                return Decoded::Edit {
                    id,
                    target: target.to_string(),
                    sender,
                    text,
                    mentions,
                };
            }
            if ev.pointer("/unsigned/redacted_because").is_some() || content.is_null() {
                return Decoded::Message(Message {
                    deleted: true,
                    ..base(ev, ctx, String::new())
                });
            }
            let msgtype = s(content, "msgtype").unwrap_or("m.text");
            if msgtype == "m.key.verification.request" {
                return Decoded::Other;
            }
            let reply_id = content
                .pointer("/m.relates_to/m.in_reply_to/event_id")
                .and_then(Value::as_str);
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
                Some(m) if s(content, "filename").is_none_or(|f| f == body) && m.name == body => {
                    String::new()
                }
                _ => body,
            };
            let mut m = base(ev, ctx, text);
            if let Some(media) = media {
                m.attachments = vec![media.name.clone()];
                m.attachment_info = vec![media];
            }
            m.reply_to = reply_id.map(|r| ReplyRef {
                id: MessageId(r.to_string()),
                sender_name: None,
                preview: None,
            });
            let ids = mention_ids(content);
            m.mentions = find_mentions(&m.text, &ids, ctx.names);
            // An edit the server bundled with the original.
            if let Some(rep) = ev.pointer("/unsigned/m.relations/m.replace")
                && s(rep, "sender") == Some(sender.as_str())
                && let Some((text, mentions)) = edit_of(rep, ctx)
            {
                m.text = text;
                m.mentions = mentions;
                m.edited = true;
            }
            Decoded::Message(m)
        }
        _ => Decoded::Other,
    }
}

fn base(ev: &Value, ctx: &Ctx<'_>, text: String) -> Message {
    let sender = s(ev, "sender").unwrap_or_default();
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
    /// The event refers to a message the timeline has not seen: the caller
    /// fetches the event `target` and applies it, then this event again.
    NeedsTarget(String),
}

struct Entry {
    msg: Message,
    sender: String,
    /// (reaction event id, sender, key), in the order they arrived.
    reactions: Vec<(String, String, String)>,
}

/// The state of the messages seen so far.
#[derive(Default)]
pub struct Timeline {
    entries: HashMap<String, Entry>,
    order: VecDeque<String>,
    /// Reaction event id to the message it belongs to.
    reaction_target: HashMap<String, String>,
}

fn reaction_list(own: &str, rs: &[(String, String, String)]) -> Vec<Reaction> {
    let mut out: Vec<Reaction> = Vec::new();
    for (_, sender, key) in rs {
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

    /// The messages of `ids` in that order (unknown ids are skipped).
    #[must_use]
    pub fn messages(&self, ids: &[String]) -> Vec<Message> {
        ids.iter().filter_map(|i| self.get(i).cloned()).collect()
    }

    fn insert(&mut self, id: String, e: Entry) {
        if self.entries.insert(id.clone(), e).is_none() {
            self.order.push_back(id);
            while self.order.len() > MAX_ENTRIES {
                if let Some(old) = self.order.pop_front() {
                    self.entries.remove(&old);
                    self.reaction_target.retain(|_, t| t != &old);
                }
            }
        }
    }

    fn fill_reply(&self, m: &mut Message) {
        if let Some(r) = &mut m.reply_to
            && let Some(q) = self.entries.get(&r.id.0)
        {
            r.sender_name = Some(q.msg.sender.name.clone());
            r.preview = Some(preview_of(&q.msg.text));
        }
    }

    /// Applies an event and tells what changed. Applying an event twice
    /// changes no stored message the second time: no `New`, `Edited` or
    /// `Reactions` follows (an event whose target is unknown is reported as
    /// `NeedsTarget`, or a `Deleted` of an unknown id, again).
    pub fn apply(&mut self, ev: &Value, ctx: &Ctx<'_>) -> Vec<Change> {
        match decode(ev, ctx) {
            Decoded::Message(mut m) => {
                if self.entries.contains_key(&m.id.0) {
                    return Vec::new();
                }
                self.fill_reply(&mut m);
                let sender = m.sender.id.clone().map_or_else(String::new, |a| a.0);
                self.insert(
                    m.id.0.clone(),
                    Entry {
                        msg: m.clone(),
                        sender,
                        reactions: Vec::new(),
                    },
                );
                vec![Change::New(m)]
            }
            Decoded::Edit {
                target,
                sender,
                text,
                mentions,
                ..
            } => {
                let Some(e) = self.entries.get_mut(&target) else {
                    return vec![Change::NeedsTarget(target)];
                };
                // Only the author may edit; anything else is ignored.
                if e.sender != sender || e.msg.deleted {
                    return Vec::new();
                }
                if e.msg.text == text && e.msg.edited {
                    return Vec::new();
                }
                e.msg.text = text;
                e.msg.mentions = mentions;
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
                if e.reactions.iter().any(|(i, ..)| i == &id) {
                    return Vec::new();
                }
                e.reactions.push((id.clone(), sender, key));
                e.msg.reactions = reaction_list(ctx.own, &e.reactions);
                let change = Change::Reactions {
                    conversation: e.msg.conversation.clone(),
                    message: e.msg.id.clone(),
                    reactions: e.msg.reactions.clone(),
                };
                self.reaction_target.insert(id, target);
                vec![change]
            }
            Decoded::Redaction { target } => {
                if let Some(owner) = self.reaction_target.remove(&target)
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
                    Some(e) if !e.msg.deleted => {
                        e.msg.deleted = true;
                        e.msg.text.clear();
                        e.msg.reactions.clear();
                        e.msg.attachments.clear();
                        e.msg.attachment_info.clear();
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
