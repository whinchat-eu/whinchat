// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pinned messages and threads on the Matrix wire: what the events look like, read defensively
//! (the homeserver and other users write them), and what this backend writes. The I/O around
//! them (state events, fetching a pinned event) is in the `impl Inner` block at the end.

use std::sync::Arc;

use matrix_sdk::Client;
use serde_json::{Value, json};
use whinchat_protocol::{
    ConversationId, Error, ErrorKind, Message, MessageId, NewPoll, OutgoingMessage, Result,
};

use crate::client::{Inner, Session, lock, map_err};
use crate::decode::{Ctx, Decoded, decode};
use crate::ops::{event_id, names_of, room_of, trusted_json_of};

/// The most pinned messages one room list keeps (the event itself has no limit; clients should
/// not be made to fetch hundreds).
pub const MAX_PINS: usize = 50;

/// The longest event id looked at (the spec allows 255 bytes).
const MAX_ID: usize = 255;

fn plausible_id(id: &str) -> bool {
    id.starts_with('$') && id.len() > 1 && id.len() <= MAX_ID && !id.chars().any(char::is_control)
}

fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// The event ids an `m.room.pinned_events` content lists: only strings that look like event
/// ids, in order, without doubles, at most [`MAX_PINS`]. Anything else is ignored.
#[must_use]
pub fn pinned_ids(content: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(list) = content.get("pinned").and_then(Value::as_array) {
        for id in list.iter().filter_map(Value::as_str) {
            if plausible_id(id) && !out.iter().any(|o| o == id) {
                out.push(id.to_string());
                if out.len() == MAX_PINS {
                    break;
                }
            }
        }
    }
    out
}

/// The content of an `m.room.pinned_events` state event for these ids.
#[must_use]
pub fn pinned_content(ids: &[String]) -> Value {
    json!({ "pinned": ids })
}

/// The list after pinning (`pin`) or unpinning `id`; `None` when nothing changes (already
/// pinned, not pinned, or the list is full).
#[must_use]
pub fn pins_after(ids: &[String], id: &str, pin: bool) -> Option<Vec<String>> {
    let at = ids.iter().position(|i| i == id);
    match (pin, at) {
        (true, None) if ids.len() < MAX_PINS => {
            let mut out = ids.to_vec();
            out.push(id.to_string());
            Some(out)
        }
        (false, Some(i)) => {
            let mut out = ids.to_vec();
            out.remove(i);
            Some(out)
        }
        _ => None,
    }
}

/// The new pin list when a sync event is the state event of the room's pins.
#[must_use]
pub fn pins_of_event(ev: &Value) -> Option<Vec<String>> {
    if str_at(ev, "type") != Some("m.room.pinned_events") || str_at(ev, "state_key") != Some("") {
        return None;
    }
    Some(pinned_ids(ev.get("content")?))
}

/// The root of the thread a message content belongs to (`m.relates_to` of type `m.thread`).
#[must_use]
pub fn thread_root_of(content: &Value) -> Option<&str> {
    let rel = content.get("m.relates_to")?;
    if str_at(rel, "rel_type") != Some("m.thread") {
        return None;
    }
    str_at(rel, "event_id").filter(|id| plausible_id(id))
}

/// The message a content quotes. A reply that only repeats the thread (`is_falling_back`, which
/// is what clients without thread support quote) is not a quote.
#[must_use]
pub fn quoted_id(content: &Value) -> Option<&str> {
    let rel = content.get("m.relates_to")?;
    if rel.get("is_falling_back").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    rel.pointer("/m.in_reply_to/event_id")
        .and_then(Value::as_str)
}

/// The relation of a reply in a thread: the thread root, with the root as the fallback quote
/// for clients that show no threads.
#[must_use]
pub fn thread_relation(root: &str) -> Value {
    json!({
        "rel_type": "m.thread",
        "event_id": root,
        "is_falling_back": true,
        "m.in_reply_to": { "event_id": root },
    })
}

impl Inner {
    /// The pinned event ids of the room now (the room state, else the server).
    async fn current_pins(&self, room: &matrix_sdk::Room) -> Result<Vec<String>> {
        let ids = match room.pinned_event_ids() {
            Some(ids) => ids,
            None => room
                .load_pinned_events()
                .await
                .map_err(|e| map_err(&e))?
                .unwrap_or_default(),
        };
        let raw = Value::from(ids.iter().map(ToString::to_string).collect::<Vec<_>>());
        Ok(pinned_ids(&json!({ "pinned": raw })))
    }

    pub async fn pin_message(
        &self,
        client: &Client,
        conversation: &ConversationId,
        message: &MessageId,
        pin: bool,
    ) -> Result<()> {
        let room = room_of(client, conversation)?;
        event_id(&message.0)?;
        let now = self.current_pins(&room).await?;
        let Some(next) = pins_after(&now, &message.0, pin) else {
            // Already as asked; a full list is the one case that is not fine.
            if pin && now.len() >= MAX_PINS && !now.contains(&message.0) {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "Too many pinned messages",
                ));
            }
            return Ok(());
        };
        room.send_state_event_raw("m.room.pinned_events", "", pinned_content(&next))
            .await
            .map(|_| ())
            .map_err(|e| map_err(&e))
    }

    pub async fn list_pinned(
        self: &Arc<Self>,
        client: &Client,
        s: &Session,
        conversation: &ConversationId,
    ) -> Result<Vec<Message>> {
        self.ensure_synced(client, &s.user).await?;
        let room = room_of(client, conversation)?;
        let ids = self.current_pins(&room).await?;
        let names = names_of(&room, false).await;
        let ctx = Ctx {
            own: &s.user,
            room: room.room_id().as_str(),
            names: &names,
            plain: false,
        };
        let mut out = Vec::new();
        for id in ids.into_iter().take(MAX_PINS) {
            // Only a message of this room: the timeline is shared by all rooms.
            let known = lock(&self.timeline)
                .get(&id)
                .filter(|m| m.conversation.0 == ctx.room)
                .cloned();
            let message = if known.is_some() {
                known
            } else {
                let Ok(ev) = room.event(&event_id(&id)?, None).await else {
                    continue;
                };
                trusted_json_of(&ev, &room).and_then(|(v, plain)| {
                    match decode(&v, &Ctx { plain, ..ctx }) {
                        Decoded::Message(m) => Some(m),
                        _ => None,
                    }
                })
            };
            if let Some(m) = message.filter(|m| !m.deleted) {
                out.push(m);
            }
        }
        self.record("messages", whinchat_protocol::DataCategory::Messages, 0, 0);
        Ok(out)
    }

    pub async fn send_in_thread(
        &self,
        client: &Client,
        conversation: &ConversationId,
        root: &MessageId,
        msg: &OutgoingMessage,
    ) -> Result<()> {
        let room = room_of(client, conversation)?;
        // The thread relation set below fits in the room left for the event's frame.
        let mut content = crate::ops::message_content(msg, crate::ops::may_encrypt(&room))?;
        event_id(&root.0)?;
        content["m.relates_to"] = thread_relation(&root.0);
        room.send_raw("m.room.message", content)
            .await
            .map(|_| ())
            .map_err(|e| map_err(&e))?;
        self.record("messages", whinchat_protocol::DataCategory::Messages, 0, 0);
        Ok(())
    }
    // ----- polls -----

    pub async fn create_poll(
        &self,
        client: &Client,
        conversation: &ConversationId,
        poll: &NewPoll,
    ) -> Result<()> {
        if !poll.is_valid() {
            return Err(Error::new(ErrorKind::InvalidInput, "Not a valid poll"));
        }
        let room = room_of(client, conversation)?;
        room.send_raw(
            "org.matrix.msc3381.poll.start",
            crate::poll::start_content(poll),
        )
        .await
        .map(|_| ())
        .map_err(|e| map_err(&e))?;
        self.record("messages", whinchat_protocol::DataCategory::Messages, 0, 0);
        Ok(())
    }

    /// The poll a message is, as far as the timeline knows it.
    async fn poll_of(
        &self,
        room: &matrix_sdk::Room,
        s: &Session,
        message: &MessageId,
    ) -> Result<crate::poll::Spec> {
        self.know_event(room, s, &message.0).await?;
        lock(&self.timeline)
            .poll_spec(&message.0)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "That message is not a poll"))
    }

    pub async fn vote_poll(
        &self,
        client: &Client,
        s: &Session,
        conversation: &ConversationId,
        message: &MessageId,
        options: &[String],
    ) -> Result<()> {
        let room = room_of(client, conversation)?;
        event_id(&message.0)?;
        let (spec, closed) = {
            let spec = self.poll_of(&room, s, message).await?;
            (spec, lock(&self.timeline).poll_closed(&message.0))
        };
        if closed {
            return Err(Error::new(ErrorKind::Conflict, "The poll is closed"));
        }
        let mut chosen: Vec<String> = Vec::new();
        for o in options {
            if !spec.answers.iter().any(|(id, _)| id == o) {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "Not an answer of the poll",
                ));
            }
            if !chosen.contains(o) {
                chosen.push(o.clone());
            }
        }
        if chosen.len() > spec.max_selections {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "Too many answers for this poll",
            ));
        }
        room.send_raw(
            "org.matrix.msc3381.poll.response",
            crate::poll::response_content(&message.0, &chosen),
        )
        .await
        .map(|_| ())
        .map_err(|e| map_err(&e))?;
        self.record("messages", whinchat_protocol::DataCategory::Messages, 0, 0);
        Ok(())
    }

    pub async fn close_poll(
        &self,
        client: &Client,
        s: &Session,
        conversation: &ConversationId,
        message: &MessageId,
    ) -> Result<()> {
        let room = room_of(client, conversation)?;
        event_id(&message.0)?;
        self.poll_of(&room, s, message).await?;
        if !lock(&self.timeline).poll_is_by(&message.0, &s.user) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "Only the creator can close a poll",
            ));
        }
        if lock(&self.timeline).poll_closed(&message.0) {
            return Ok(());
        }
        room.send_raw(
            "org.matrix.msc3381.poll.end",
            crate::poll::end_content(&message.0, "The poll has ended."),
        )
        .await
        .map(|_| ())
        .map_err(|e| map_err(&e))?;
        self.record("messages", whinchat_protocol::DataCategory::Messages, 0, 0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn the_pin_list_is_read_defensively() {
        let read = |v: Value| pinned_ids(&v);
        assert_eq!(
            read(json!({"pinned": ["$a", "$b", "$a"]})),
            ids(&["$a", "$b"])
        );
        // Hostile content: wrong types, odd ids, no list.
        for bad in [
            json!(null),
            json!("x"),
            json!({}),
            json!({"pinned": "$a"}),
            json!({"pinned": [1, null, {}, ["$a"]]}),
            json!({"pinned": ["", "$", "a", "no dollar", "$bad\u{0}id"]}),
        ] {
            assert!(read(bad).is_empty());
        }
        assert!(read(json!({"pinned": [format!("${}", "x".repeat(300))]})).is_empty());
        let many: Vec<String> = (0..500).map(|i| format!("$e{i}")).collect();
        assert_eq!(read(json!({ "pinned": many })).len(), MAX_PINS);
    }

    #[test]
    fn pinning_and_unpinning_change_the_list_once() {
        let now = ids(&["$a", "$b"]);
        assert_eq!(pins_after(&now, "$c", true), Some(ids(&["$a", "$b", "$c"])));
        assert_eq!(pins_after(&now, "$a", true), None, "already pinned");
        assert_eq!(pins_after(&now, "$a", false), Some(ids(&["$b"])));
        assert_eq!(pins_after(&now, "$z", false), None, "not pinned");
        let full: Vec<String> = (0..MAX_PINS).map(|i| format!("$e{i}")).collect();
        assert_eq!(pins_after(&full, "$new", true), None, "the list is full");
        assert_eq!(pinned_content(&now), json!({"pinned": ["$a", "$b"]}));
    }

    #[test]
    fn only_the_state_event_of_the_room_changes_the_pins() {
        let ev = |kind: &str, key: Value, content: Value| json!({"type": kind, "state_key": key, "event_id": "$s", "content": content});
        assert_eq!(
            pins_of_event(&ev(
                "m.room.pinned_events",
                json!(""),
                json!({"pinned": ["$a"]})
            )),
            Some(ids(&["$a"]))
        );
        assert_eq!(
            pins_of_event(&ev(
                "m.room.pinned_events",
                json!(""),
                json!({"pinned": []})
            )),
            Some(Vec::new()),
            "unpinning the last message empties the list"
        );
        assert!(pins_of_event(&ev("m.room.name", json!(""), json!({"name": "x"}))).is_none());
        assert!(
            pins_of_event(&ev(
                "m.room.pinned_events",
                json!("other"),
                json!({"pinned": ["$a"]})
            ))
            .is_none()
        );
        assert!(pins_of_event(&json!({"type": "m.room.pinned_events"})).is_none());
        assert!(pins_of_event(&json!(null)).is_none());
    }

    #[test]
    fn a_thread_reply_carries_the_relation_and_the_fallback() {
        let rel = thread_relation("$root");
        assert_eq!(rel["rel_type"], "m.thread");
        assert_eq!(rel["event_id"], "$root");
        assert_eq!(rel["is_falling_back"], true);
        assert_eq!(rel["m.in_reply_to"]["event_id"], "$root");
        let content = json!({"m.relates_to": rel});
        assert_eq!(thread_root_of(&content), Some("$root"));
        assert_eq!(quoted_id(&content), None);
        let quote = json!({"m.relates_to": {"m.in_reply_to": {"event_id": "$q"}}});
        assert_eq!(quoted_id(&quote), Some("$q"));
        assert_eq!(thread_root_of(&quote), None);
    }
}
