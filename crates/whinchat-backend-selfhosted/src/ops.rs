// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Talk operations on top of [`Inner::send`].
//!
//! Endpoints (OCS v2, `OCS-APIRequest: true`, JSON):
//! rooms `GET /ocs/v2.php/apps/spreed/api/v4/room`, chat
//! `GET|POST /ocs/v2.php/apps/spreed/api/v1/chat/{token}`, read marker
//! `POST .../chat/{token}/read`, status
//! `GET /ocs/v2.php/apps/user_status/api/v1/user_status` and
//! `PUT .../user_status/status`.

use serde::Deserialize;
use serde_json::json;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    Conversation, ConversationId, DataCategory, Error, ErrorKind, Event, Message, Presence, Result,
};

use crate::client::{Inner, Req, Resp, Session};
use crate::talk::{
    ChatMessage, Room, change_event, conversation_from, message_from, ocs_data, presence_from,
    status_for,
};

const ROOMS: &str = "/ocs/v2.php/apps/spreed/api/v4/room";
const CHAT: &str = "/ocs/v2.php/apps/spreed/api/v1/chat";
const STATUS: &str = "/ocs/v2.php/apps/user_status/api/v1/user_status";
/// Talk's limit for one history request.
const MAX_HISTORY: usize = 200;
/// Talk's limit for one message.
const MAX_TEXT: usize = 32_000;

/// Whether `t` can be a room token: it goes into a path, so nothing else.
/// Applies to tokens from the server as well as to the caller's.
pub fn valid_token(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= 64
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The room token of a conversation, checked so it cannot change the path.
pub fn token(c: &ConversationId) -> Result<&str> {
    if valid_token(&c.0) {
        Ok(&c.0)
    } else {
        Err(Error::new(ErrorKind::NotFound, "No such conversation"))
    }
}

#[derive(Deserialize)]
struct Status {
    #[serde(default)]
    status: String,
}

/// Messages ascending by id, bookkeeping dropped (304: none).
fn parse_messages(r: &Resp) -> Result<Vec<ChatMessage>> {
    if r.status == 304 || r.body.is_empty() {
        return Ok(Vec::new());
    }
    let mut v: Vec<ChatMessage> = ocs_data(&r.body)?;
    v.sort_by_key(|m| m.id);
    Ok(v)
}

impl Inner {
    pub async fn rooms(&self) -> Result<Vec<Room>> {
        let r = self
            .send(Req::get(ROOMS, "messages", DataCategory::Messages))
            .await?
            .ok()?;
        let mut rooms: Vec<Room> = ocs_data(&r.body)?;
        // A token from the server goes into request paths later.
        rooms.retain(|r| valid_token(&r.token));
        Ok(rooms)
    }

    pub async fn conversations(&self, limit: usize) -> Result<Vec<Conversation>> {
        let mut rooms = self.rooms().await?;
        rooms.sort_by_key(|r| std::cmp::Reverse(r.last_activity));
        rooms.truncate(limit);
        Ok(rooms.iter().map(conversation_from).collect())
    }

    pub async fn messages(
        &self,
        s: &Session,
        c: &ConversationId,
        limit: usize,
    ) -> Result<Vec<Message>> {
        let t = token(c)?;
        let r = self
            .send(
                Req::get(&format!("{CHAT}/{t}"), "messages", DataCategory::Messages)
                    .query("lookIntoFuture", 0)
                    .query("limit", limit.clamp(1, MAX_HISTORY))
                    .query("setReadMarker", 0)
                    .query("includeLastKnown", 0),
            )
            .await?;
        if r.status == 304 {
            return Ok(Vec::new());
        }
        Ok(parse_messages(&r.ok()?)?
            .iter()
            .filter(|m| !m.is_noise())
            .map(|m| message_from(m, t, &s.user))
            .collect())
    }

    pub async fn send_message(&self, c: &ConversationId, text: &str) -> Result<()> {
        let t = token(c)?;
        if text.trim().is_empty() {
            return Err(Error::new(ErrorKind::InvalidInput, "The message is empty"));
        }
        if text.chars().count() > MAX_TEXT {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "The message is too long",
            ));
        }
        self.send(
            Req::post(&format!("{CHAT}/{t}"), "messages", DataCategory::Messages)
                .json(json!({ "message": text })),
        )
        .await?
        .ok()?;
        Ok(())
    }

    /// Sets the read marker to the newest message, unless the person
    /// switched read receipts off: then nothing is sent (the conversation
    /// stays unread on the server).
    pub async fn mark_read(&self, c: &ConversationId) -> Result<()> {
        let t = token(c)?;
        if !self.privacy().read_receipts {
            return Ok(());
        }
        // `lastReadMessage` is required by older Talk versions.
        let r = self
            .send(
                Req::get(
                    &format!("{CHAT}/{t}"),
                    feature::READ_RECEIPTS,
                    DataCategory::Presence,
                )
                .query("lookIntoFuture", 0)
                .query("limit", 1)
                .query("setReadMarker", 0)
                .query("includeLastKnown", 0),
            )
            .await?;
        let Some(last) = (if r.status == 304 {
            Vec::new()
        } else {
            parse_messages(&r.ok()?)?
        })
        .pop() else {
            return Ok(());
        };
        self.send(
            Req::post(
                &format!("{CHAT}/{t}/read"),
                feature::READ_RECEIPTS,
                DataCategory::Presence,
            )
            .json(json!({ "lastReadMessage": last.id })),
        )
        .await?
        .ok()?;
        Ok(())
    }

    pub async fn presence(&self) -> Result<Presence> {
        if !self.privacy().feature_enabled(feature::PRESENCE) {
            return Ok(Presence::Unknown);
        }
        let r = self
            .send(Req::get(STATUS, feature::PRESENCE, DataCategory::Presence))
            .await?;
        // A person who never set a status gets an OCS 404 ("No status for the
        // current user"): the automatic state, which Talk calls online. Any
        // other 404 (the status app is switched off) says nothing.
        if r.status == 404 {
            let ocs_404 = serde_json::from_slice::<serde_json::Value>(&r.body)
                .is_ok_and(|v| v.pointer("/ocs/meta/statuscode").is_some());
            return Ok(if ocs_404 {
                Presence::Available
            } else {
                Presence::Unknown
            });
        }
        Ok(presence_from(&ocs_data::<Status>(&r.ok()?.body)?.status))
    }

    pub async fn set_presence(&self, presence: Option<Presence>) -> Result<()> {
        if !self.privacy().feature_enabled(feature::PRESENCE) {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "Presence is switched off",
            ));
        }
        // No presence means the automatic state, which Talk calls online.
        let status = match presence {
            None => "online",
            Some(p) => status_for(p).ok_or_else(|| {
                Error::new(ErrorKind::InvalidInput, "This presence cannot be set")
            })?,
        };
        self.send(
            Req::put(
                &format!("{STATUS}/status"),
                feature::PRESENCE,
                DataCategory::Presence,
            )
            .json(json!({ "statusType": status })),
        )
        .await?
        .ok()?;
        Ok(())
    }

    /// One long poll of a room: the messages after `last_known` (ascending)
    /// and the newest id seen, bookkeeping messages included, so the next
    /// poll starts behind them.
    pub async fn poll_room(
        &self,
        s: &Session,
        t: &str,
        last_known: i64,
    ) -> Result<(Vec<Event>, i64)> {
        if !valid_token(t) {
            return Err(Error::new(ErrorKind::NotFound, "No such conversation"));
        }
        let secs = self.env.timing.long_poll_secs;
        let r = self
            .send(
                Req::get(&format!("{CHAT}/{t}"), "messages", DataCategory::Messages)
                    .query("lookIntoFuture", 1)
                    .query("timeout", secs)
                    .query("lastKnownMessageId", last_known)
                    .query("setReadMarker", 0)
                    .query("includeLastKnown", 0)
                    .timeout(std::time::Duration::from_secs(u64::from(secs) + 20)),
            )
            .await?;
        if r.status == 304 {
            return Ok((Vec::new(), last_known));
        }
        let all = parse_messages(&r.ok()?)?;
        let newest = all.iter().map(|m| m.id).fold(last_known, i64::max);
        // New messages, and what the system messages say about older ones:
        // deletions, edits, reactions.
        let events = all
            .iter()
            .filter_map(|m| {
                if m.is_noise() {
                    change_event(m, t, &s.user)
                } else {
                    Some(Event::Message(message_from(m, t, &s.user)))
                }
            })
            .collect();
        Ok((events, newest))
    }
}
