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
/// Pages fetched beyond the first to make up for bookkeeping messages.
const MAX_EXTRA_PAGES: usize = 4;
/// Messages looked at by the catch-up after an idle poll.
const CATCH_UP: usize = 20;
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
        let mut rooms = self.all_conversations().await?;
        rooms.truncate(limit);
        Ok(rooms)
    }

    /// Every room, newest first. Talk lists them all in one answer: the pages of
    /// `conversations_page` and the title search are cut out of it (one request each).
    pub async fn all_conversations(&self) -> Result<Vec<Conversation>> {
        let mut rooms = self.rooms().await?;
        rooms.sort_by_key(|r| std::cmp::Reverse(r.last_activity));
        Ok(rooms.iter().map(conversation_from).collect())
    }

    pub async fn messages(
        &self,
        s: &Session,
        c: &ConversationId,
        limit: usize,
    ) -> Result<Vec<Message>> {
        let t = token(c)?;
        let page = limit.clamp(1, MAX_HISTORY);
        let mut kept: Vec<ChatMessage> = Vec::new();
        let mut before: Option<i64> = None;
        // Edits, deletions and reactions leave bookkeeping messages behind
        // that are not shown; look further back until the page is full.
        for _ in 0..=MAX_EXTRA_PAGES {
            let mut req = Req::get(&format!("{CHAT}/{t}"), "messages", DataCategory::Messages)
                .query("lookIntoFuture", 0)
                .query("limit", page)
                .query("setReadMarker", 0)
                .query("includeLastKnown", 0);
            if let Some(id) = before {
                req = req.query("lastKnownMessageId", id);
            }
            let r = self.send(req).await?;
            if r.status == 304 {
                break;
            }
            let raw = parse_messages(&r.ok()?)?;
            let full = raw.len() >= page;
            before = raw.first().map(|m| m.id);
            let mut older: Vec<ChatMessage> = raw.into_iter().filter(|m| !m.is_noise()).collect();
            older.append(&mut kept);
            kept = older;
            if kept.len() >= page || !full || before.is_none() {
                break;
            }
        }
        let skip = kept.len().saturating_sub(page);
        let mut out: Vec<Message> = Vec::new();
        let mut looked = 0;
        // The newest polls get their state; older ones show as text.
        for m in kept.iter().skip(skip).rev() {
            let mut msg = message_from(m, t, &s.user);
            if looked < crate::polls::MAX_LOOKUPS
                && let Some(id) = crate::polls::poll_id_of(m)
            {
                looked += 1;
                msg.poll = self.poll_now(t, id).await.ok();
            }
            out.push(msg);
        }
        out.reverse();
        Ok(out)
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
        let all = if r.status == 304 {
            self.catch_up(t, last_known).await?
        } else {
            parse_messages(&r.ok()?)?
        };
        let newest = all.iter().map(|m| m.id).fold(last_known, i64::max);
        // New messages, and what the system messages say about older ones:
        // deletions, edits, reactions.
        let mut events = Vec::new();
        for m in &all {
            if !m.is_noise() {
                let mut msg = message_from(m, t, &s.user);
                if let Some(id) = crate::polls::poll_id_of(m) {
                    msg.poll = self.poll_now(t, id).await.ok();
                }
                events.push(Event::Message(msg));
                continue;
            }
            if let Some(e) = self.poll_event(t, m).await {
                events.push(e);
                continue;
            }
            let fresh = if m.system_message.starts_with("reaction") {
                self.message_now(t, m.parent_id()).await
            } else {
                None
            };
            events.extend(change_event(m, t, &s.user, fresh.as_ref()));
        }
        Ok((events, newest))
    }

    /// What is newer than `last_known`, looked up without waiting. The
    /// server's long poll does not report bookkeeping messages (reactions,
    /// edits) that were posted between two polls until a regular message
    /// follows; a look at the newest few messages after each idle poll
    /// brings them in.
    async fn catch_up(&self, t: &str, last_known: i64) -> Result<Vec<ChatMessage>> {
        let r = self
            .send(
                Req::get(&format!("{CHAT}/{t}"), "messages", DataCategory::Messages)
                    .query("lookIntoFuture", 0)
                    .query("limit", CATCH_UP)
                    .query("setReadMarker", 0)
                    .query("includeLastKnown", 0),
            )
            .await?;
        if r.status == 304 {
            return Ok(Vec::new());
        }
        let mut all = parse_messages(&r.ok()?)?;
        all.retain(|m| m.id > last_known);
        Ok(all)
    }

    /// One message as the server holds it now, when it can be had.
    pub(crate) async fn message_now(&self, t: &str, id: Option<i64>) -> Option<ChatMessage> {
        let id = id?;
        let r = self
            .send(
                Req::get(&format!("{CHAT}/{t}"), "messages", DataCategory::Messages)
                    .query("lookIntoFuture", 0)
                    .query("limit", 1)
                    .query("setReadMarker", 0)
                    .query("lastKnownMessageId", id.checked_add(1)?)
                    .query("includeLastKnown", 0),
            )
            .await
            .ok()?;
        parse_messages(&r.ok().ok()?)
            .ok()?
            .into_iter()
            .find(|m| m.id == id)
    }
}
