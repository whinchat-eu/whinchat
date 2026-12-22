// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The message actions of the trait for Talk: quotes (`replyTo`), mentions,
//! edit, delete, reactions, and people search for mention completion.
//!
//! Endpoints (OCS v2): chat `PUT|DELETE /ocs/v2.php/apps/spreed/api/v1/chat/{token}/{id}`
//! (edit, delete), reactions `POST|DELETE .../api/v1/reaction/{token}/{id}`,
//! people `GET /ocs/v2.php/core/autocomplete/get`, and the server's
//! capabilities `GET /ocs/v2.php/cloud/capabilities`, which say what the
//! server's Talk can do (`chat-replies`, `edit-messages`, `delete-messages`,
//! `reactions`). The capabilities are asked once and kept for an hour
//! ([`TalkCaps`]); an action the server does not offer fails with
//! `Unsupported` before any request, and so does one the person switched off
//! (`PermissionDenied`).
//!
//! Mentions go out as Talk reads them: the range of the text that shows the
//! mention is replaced by `@"<user id>"`, and the server turns that into its
//! `{mention-user1}` placeholder and `messageParameters` (read back in
//! [`crate::talk`]). Ids are checked for the characters Nextcloud allows in
//! them, so a crafted id cannot add text of its own.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    AccountId, ConversationId, DataCategory, Error, ErrorKind, Mention, MessageId, MuteSetting,
    OutgoingMessage, Person, ReactionAction, Result,
};

use crate::client::{Inner, Req, Session, lock};
use crate::ops::token;

const CAPABILITIES: &str = "/ocs/v2.php/cloud/capabilities";
const AUTOCOMPLETE: &str = "/ocs/v2.php/core/autocomplete/get";
const CHAT: &str = "/ocs/v2.php/apps/spreed/api/v1/chat";
const REACTION: &str = "/ocs/v2.php/apps/spreed/api/v1/reaction";
const ROOMS: &str = "/ocs/v2.php/apps/spreed/api/v4/room";
/// Talk's limit for one message, in characters.
const MAX_TEXT: usize = 32_000;
/// The most mentions in one message.
const MAX_MENTIONS: usize = 100;
/// The longest user id Nextcloud has.
const MAX_ID: usize = 255;
/// The most people one search returns.
const MAX_PEOPLE: usize = 25;
/// How long the capabilities are trusted.
const CAPS_TTL: Duration = Duration::from_hours(1);
/// The most feature names read from a server's answer.
const MAX_FEATURES: usize = 2_000;

/// What the server's Talk offers, from its capabilities.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TalkCaps {
    features: HashSet<String>,
    /// The emojis the server takes as reactions (empty: it did not say).
    pub reactions: Vec<String>,
    /// `config.call.enabled` is `false`: the administrator switched calls off.
    pub calls_disabled: bool,
    /// `config.signaling.mode` is `external`: the server has a signaling server.
    pub external_signaling: bool,
}

impl TalkCaps {
    #[must_use]
    pub fn has(&self, feature: &str) -> bool {
        self.features.contains(feature)
    }

    /// Whether the server has Talk at all.
    #[must_use]
    pub fn talk(&self) -> bool {
        self.has("chat-v2")
    }
}

/// The capabilities from the body of the server's answer.
pub fn parse_caps(body: &[u8]) -> Result<TalkCaps> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| Error::new(ErrorKind::Service, "The server's answer was not understood"))?;
    let strings = |p: &str| -> Vec<String> {
        v.pointer(p)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(MAX_FEATURES)
            .map(str::to_string)
            .collect()
    };
    if v.pointer("/ocs/data/capabilities").is_none() {
        return Err(Error::new(
            ErrorKind::Service,
            "The server's answer was not understood",
        ));
    }
    Ok(TalkCaps {
        features: strings("/ocs/data/capabilities/spreed/features")
            .into_iter()
            .collect(),
        reactions: strings("/ocs/data/capabilities/spreed/config/call/supported-reactions"),
        calls_disabled: v
            .pointer("/ocs/data/capabilities/spreed/config/call/enabled")
            .and_then(Value::as_bool)
            == Some(false),
        external_signaling: v
            .pointer("/ocs/data/capabilities/spreed/config/signaling/mode")
            .and_then(Value::as_str)
            == Some("external"),
    })
}

/// Whether `id` can be a Nextcloud user id (or a guest's, `guest/<hash>`):
/// letters, digits, space and `_ . @ - ' /`; nothing that could end the
/// quotes around it or start a line of its own.
#[must_use]
pub fn valid_user_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_ID
        && id.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | '@' | '-' | '\'' | '/')
        })
        && !id.starts_with(' ')
        && !id.ends_with(' ')
}

/// The text Talk is sent for `text` with `mentions`: each mention's range
/// replaced by `@"<id>"`. Ranges count scalar values; they must lie in the
/// text, not touch each other's characters, and name valid ids.
pub fn wire_text(text: &str, mentions: &[Mention]) -> Result<String> {
    let invalid = |t: &str| Error::new(ErrorKind::InvalidInput, t.to_string());
    if mentions.len() > MAX_MENTIONS {
        return Err(invalid("Too many mentions in one message"));
    }
    let chars: Vec<char> = text.chars().collect();
    let mut order: Vec<&Mention> = mentions.iter().collect();
    order.sort_by_key(|m| m.start);
    let mut out = String::with_capacity(text.len() + 16 * order.len());
    let mut at = 0usize;
    for m in order {
        let end = m
            .start
            .checked_add(m.len)
            .filter(|e| m.len > 0 && *e <= chars.len())
            .ok_or_else(|| invalid("A mention does not lie inside the text"))?;
        if m.start < at {
            return Err(invalid("Two mentions overlap"));
        }
        if !valid_user_id(&m.account_or_user_id.0) {
            return Err(invalid("A mention names no valid person"));
        }
        out.extend(&chars[at..m.start]);
        out.push_str("@\"");
        out.push_str(&m.account_or_user_id.0);
        out.push('"');
        at = end;
    }
    out.extend(&chars[at..]);
    Ok(out)
}

/// A message id as a number, as Talk's paths want it.
fn message_number(id: &MessageId) -> Result<i64> {
    id.0.parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "No such message"))
}

fn unsupported(what: &str) -> Error {
    Error::new(
        ErrorKind::Unsupported,
        format!("This server's Talk does not offer: {what}"),
    )
}

fn off(what: &str) -> Error {
    Error::new(
        ErrorKind::PermissionDenied,
        format!("{what} is switched off"),
    )
}

/// The same emoji with and without the variation selector.
fn bare(s: &str) -> String {
    s.chars().filter(|c| *c != '\u{FE0F}').collect()
}

#[derive(Deserialize)]
struct Candidate {
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    subline: String,
    #[serde(rename = "shareWithDisplayNameUnique", default)]
    unique: String,
}

impl Inner {
    /// What the server's Talk offers: kept for an hour, asked again after
    /// that. A failure is not kept as an answer, but is not repeated at once
    /// either.
    pub async fn talk_caps(&self) -> Result<TalkCaps> {
        {
            let st = lock(&self.state);
            if let Some((at, caps)) = &st.talk
                && at.elapsed() < CAPS_TTL
            {
                return Ok(caps.clone());
            }
            if st
                .talk_failed
                .is_some_and(|at| at.elapsed() < self.env.timing.probe_retry)
            {
                return Err(Error::new(
                    ErrorKind::Network,
                    "The server's capabilities could not be read",
                ));
            }
        }
        let asked = async {
            let r = self
                .send(Req::get(CAPABILITIES, "messages", DataCategory::Metadata))
                .await?
                .ok()?;
            parse_caps(&r.body)
        }
        .await;
        let mut st = lock(&self.state);
        match asked {
            Ok(caps) => {
                st.talk = Some((Instant::now(), caps.clone()));
                st.talk_failed = None;
                Ok(caps)
            }
            Err(e) => {
                // (A failure of the sign-in is told as it is; the rest waits.)
                if !e.needs_sign_in() {
                    st.talk_failed = Some(Instant::now());
                }
                Err(e)
            }
        }
    }

    /// The capabilities as last learnt, if still fresh.
    pub fn known_caps(&self) -> Option<TalkCaps> {
        lock(&self.state)
            .talk
            .as_ref()
            .filter(|(at, _)| at.elapsed() < CAPS_TTL)
            .map(|(_, c)| c.clone())
    }

    /// `Backend::send_message_with`.
    pub async fn send_with(&self, c: &ConversationId, m: &OutgoingMessage) -> Result<()> {
        if m.is_plain() && m.format.is_none() {
            return self.send_message(c, &m.text).await;
        }
        let t = token(c)?;
        if m.text.trim().is_empty() {
            return Err(Error::new(ErrorKind::InvalidInput, "The message is empty"));
        }
        let text = crate::rich::wire_message(m)?;
        if text.chars().count() > MAX_TEXT {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "The message is too long",
            ));
        }
        let mut body = json!({ "message": text });
        if let Some(id) = &m.reply_to {
            let reply = message_number(id)?;
            if !self.talk_caps().await?.has("chat-replies") {
                return Err(unsupported("replies"));
            }
            body["replyTo"] = json!(reply);
        }
        self.send(Req::post(&format!("{CHAT}/{t}"), "messages", DataCategory::Messages).json(body))
            .await?
            .ok()?;
        Ok(())
    }

    /// `Backend::edit_message`.
    pub async fn edit(
        &self,
        c: &ConversationId,
        id: &MessageId,
        text: &str,
        mentions: &[Mention],
    ) -> Result<()> {
        let edit = OutgoingMessage {
            text: text.to_string(),
            mentions: mentions.to_vec(),
            ..OutgoingMessage::default()
        };
        self.edit_with(c, id, &edit).await
    }

    /// `Backend::edit_message_with`.
    pub async fn edit_with(
        &self,
        c: &ConversationId,
        id: &MessageId,
        edit: &OutgoingMessage,
    ) -> Result<()> {
        let text = edit.text.as_str();
        if !self.privacy().feature_enabled(feature::EDIT) {
            return Err(off("Editing messages"));
        }
        let t = token(c)?;
        let n = message_number(id)?;
        if text.trim().is_empty() {
            return Err(Error::new(ErrorKind::InvalidInput, "The message is empty"));
        }
        let text = crate::rich::wire_message(edit)?;
        if text.chars().count() > MAX_TEXT {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "The message is too long",
            ));
        }
        if !self.talk_caps().await?.has("edit-messages") {
            return Err(unsupported("editing messages"));
        }
        self.send(
            Req::put(
                &format!("{CHAT}/{t}/{n}"),
                feature::EDIT,
                DataCategory::Messages,
            )
            .json(json!({ "message": text })),
        )
        .await?
        .ok()?;
        Ok(())
    }

    /// `Backend::delete_message`.
    pub async fn delete(&self, c: &ConversationId, id: &MessageId) -> Result<()> {
        if !self.privacy().feature_enabled(feature::EDIT) {
            return Err(off("Deleting messages"));
        }
        let t = token(c)?;
        let n = message_number(id)?;
        if !self.talk_caps().await?.has("delete-messages") {
            return Err(unsupported("deleting messages"));
        }
        // (200, or 202 when the server passes the deletion on to a bridge.)
        self.send(Req::delete(
            &format!("{CHAT}/{t}/{n}"),
            feature::EDIT,
            DataCategory::Messages,
        ))
        .await?
        .ok()?;
        Ok(())
    }

    /// `Backend::react`.
    pub async fn react(
        &self,
        c: &ConversationId,
        id: &MessageId,
        emoji: &str,
        action: ReactionAction,
    ) -> Result<()> {
        if !self.privacy().feature_enabled(feature::REACTIONS) {
            return Err(off("Reactions are"));
        }
        let t = token(c)?;
        let n = message_number(id)?;
        let emoji = emoji.trim();
        if emoji.is_empty()
            || emoji.chars().count() > 16
            || emoji
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "This is not a reaction",
            ));
        }
        let caps = self.talk_caps().await?;
        if !caps.has("reactions") {
            return Err(unsupported("reactions"));
        }
        // The server's own spelling of the emoji, when it lists them.
        let emoji = if caps.reactions.is_empty() {
            emoji.to_string()
        } else {
            caps.reactions
                .iter()
                .find(|r| bare(r) == bare(emoji))
                .cloned()
                .ok_or_else(|| {
                    Error::new(
                        ErrorKind::InvalidInput,
                        "The server does not take this reaction",
                    )
                })?
        };
        let path = format!("{REACTION}/{t}/{n}");
        match action {
            ReactionAction::Add => {
                let r = self
                    .send(
                        Req::post(&path, feature::REACTIONS, DataCategory::Messages)
                            .json(json!({ "reaction": emoji })),
                    )
                    .await?;
                // Reacted already: what was asked for is the case.
                if r.status != 409 {
                    r.ok()?;
                }
            }
            ReactionAction::Remove => {
                self.send(
                    Req::delete(&path, feature::REACTIONS, DataCategory::Messages)
                        .query("reaction", emoji),
                )
                .await?
                .ok()?;
            }
            _ => {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "This reaction action is not supported",
                ));
            }
        }
        Ok(())
    }

    /// `Backend::set_muted`: the room's notification level, "never" (3) for a mute and the
    /// person's default (0, or "always" (1) on a Talk that does not take 0) for no mute.
    /// Talk has no time for it: `Until` sets "never" and the caller sets it back at the time.
    pub async fn set_muted(&self, c: &ConversationId, mute: MuteSetting) -> Result<()> {
        let t = token(c)?;
        if !self.talk_caps().await?.has("notification-levels") {
            return Err(unsupported("muting a conversation"));
        }
        let level = if mute == MuteSetting::Off { 0 } else { 3 };
        let path = format!("{ROOMS}/{t}/notify");
        let post = |level: u8| {
            self.send(
                Req::post(&path, "messages", DataCategory::Metadata)
                    .json(json!({ "level": level })),
            )
        };
        let r = post(level).await?;
        if level == 0 && r.status == 400 {
            post(1).await?.ok()?;
        } else {
            r.ok()?;
        }
        Ok(())
    }

    /// `Backend::search_people`: the server's user autocomplete (what its
    /// own sharing dialog uses).
    pub async fn search_people(
        &self,
        s: &Session,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Person>> {
        let query = query.trim();
        if query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let limit = limit.min(MAX_PEOPLE);
        let r = self
            .send(
                Req::get(AUTOCOMPLETE, "messages", DataCategory::Contacts)
                    .query("search", query)
                    // (Users only: the share type of a person.)
                    .query("shareTypes[]", 0)
                    .query("limit", limit + 1),
            )
            .await?
            .ok()?;
        let list: Vec<Candidate> = crate::talk::ocs_data(&r.body)?;
        Ok(list
            .into_iter()
            .filter(|p| p.source == "users" && p.id != s.user && valid_user_id(&p.id))
            .map(|p| Person {
                display_name: if p.label.is_empty() {
                    p.id.clone()
                } else {
                    p.label
                },
                detail: [p.unique, p.subline].into_iter().find(|d| !d.is_empty()),
                id: AccountId(p.id),
            })
            .take(limit)
            .collect())
    }
}
