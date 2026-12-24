// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The event stream: a sync loop that turns each sync response into
//! [`Event`]s (messages, edits, deletions, reactions, unread counts, typing,
//! presence, verification requests). The first sync of a process only fills
//! the caches (history is not news). A failed sync is retried with a growing
//! wait; the security policy is checked before every cycle.

use std::collections::BTreeSet;
use std::sync::Arc;

use matrix_sdk::config::SyncSettings;
use matrix_sdk::sync::SyncResponse;
use matrix_sdk::{Client, ruma::OwnedUserId};
use serde_json::Value;
use tokio::sync::watch;
use whinchat_protocol::{
    AccountId, ConnectionState, ConversationId, DataCategory, Event, MessageId, Presence, Sender,
};

use crate::client::{Inner, lock, map_err};
use crate::decode::{Change, local_part, preview_of};
use crate::ops::{event_json, sealed, shown_events, unread_of};
use crate::verify::incoming_requests;

/// The events one change of a timeline stands for.
fn event_of(change: Change) -> Option<Event> {
    Some(match change {
        Change::New(m) => Event::Message(m),
        Change::Edited(m) => Event::MessageEdited(m),
        Change::Deleted {
            conversation,
            message,
        } => Event::MessageDeleted {
            conversation,
            message,
        },
        Change::Reactions {
            conversation,
            message,
            reactions,
        } => Event::ReactionsChanged {
            conversation,
            message,
            reactions,
        },
        Change::Poll {
            conversation,
            message,
            poll,
        } => Event::PollChanged {
            conversation,
            message,
            poll,
        },
        Change::NeedsTarget(_) => return None,
    })
}

/// The members that are typing, from an `m.typing` event.
fn typing_users(ev: &Value) -> Option<BTreeSet<String>> {
    if ev.get("type")?.as_str()? != "m.typing" {
        return None;
    }
    Some(
        ev.pointer("/content/user_ids")?
            .as_array()?
            .iter()
            .filter_map(|u| u.as_str().map(str::to_string))
            .collect(),
    )
}

/// The (user, presence) of an `m.presence` event.
fn presence_event(ev: &Value) -> Option<(String, String)> {
    Some((
        ev.get("sender")?.as_str()?.to_string(),
        ev.pointer("/content/presence")?.as_str()?.to_string(),
    ))
}

fn presence_named(name: &str) -> Presence {
    match name {
        "online" => Presence::Available,
        "unavailable" => Presence::Away,
        "offline" => Presence::Offline,
        _ => Presence::Unknown,
    }
}

/// The time a new message counts for in the room list. The sending server sets any time,
/// and one far ahead would keep the room on top and its preview fixed: at most five
/// minutes ahead of the own clock are taken.
pub(crate) fn activity_time(sent: Option<i64>, now: i64) -> i64 {
    sent.map_or(now, |t| t.min(now.saturating_add(5 * 60 * 1000)))
}

impl Inner {
    /// Turns a sync response into events and fills the caches. With
    /// `silent` the events are dropped (the first sync of the process).
    pub async fn absorb(
        self: &Arc<Self>,
        client: &Client,
        own: &str,
        resp: &SyncResponse,
        silent: bool,
    ) -> Vec<Event> {
        let mut out = Vec::new();
        let mut room_events: Vec<Value> = Vec::new();
        let privacy = self.privacy();
        out.extend(self.calls_tick(client));
        for (room_id, update) in &resp.rooms.joined {
            let Some(room) = client.get_room(room_id) else {
                continue;
            };
            let conv = ConversationId(room_id.to_string());
            let room_encrypted = room.encryption_state().is_encrypted();
            let events = update
                .timeline
                .events
                .iter()
                .filter_map(|ev| Some((event_json(ev, room_encrypted)?, sealed(ev))))
                .collect();
            for (v, encrypted, plain) in shown_events(events, room_encrypted) {
                if v.get("type")
                    .and_then(Value::as_str)
                    .is_some_and(crate::call::is_call_type)
                {
                    out.extend(
                        self.absorb_call_event(client, &room, own, &v, encrypted)
                            .await,
                    );
                }
                if let Some(pinned) = crate::convo::pins_of_event(&v) {
                    out.push(Event::PinsChanged {
                        conversation: conv.clone(),
                        pinned: pinned.into_iter().map(MessageId).collect(),
                    });
                }
                for change in self.apply_event(&room, own, &v, plain).await {
                    if let Change::New(m) = &change
                        && !m.deleted
                    {
                        let at = activity_time(m.sent_at_ms, crate::client::now_ms());
                        let mut st = lock(&self.state);
                        let slot = st
                            .activity
                            .entry(conv.0.clone())
                            .or_insert((at, String::new()));
                        if at >= slot.0 {
                            *slot = (at, preview_of(&m.text));
                        }
                    }
                    out.extend(event_of(change));
                }
                room_events.push(v);
            }
            let count = unread_of(&room);
            let changed = lock(&self.state)
                .unread
                .insert(conv.0.clone(), count)
                .is_none_or(|old| old != count);
            if changed {
                out.push(Event::Unread {
                    conversation: conv.clone(),
                    count,
                });
            }
            for raw in &update.ephemeral {
                let Some(users) = serde_json::from_str::<Value>(raw.json().get())
                    .ok()
                    .as_ref()
                    .and_then(typing_users)
                else {
                    continue;
                };
                let old = lock(&self.state)
                    .typing
                    .insert(conv.0.clone(), users.clone())
                    .unwrap_or_default();
                let names = crate::ops::names_of(&room, false).await;
                for (user, active) in users
                    .difference(&old)
                    .map(|u| (u, true))
                    .chain(old.difference(&users).map(|u| (u, false)))
                    .filter(|(u, _)| u.as_str() != own)
                {
                    out.push(Event::Typing {
                        conversation: conv.clone(),
                        sender: Sender {
                            id: Some(AccountId(user.clone())),
                            name: names.get(user).cloned().unwrap_or_else(|| local_part(user)),
                        },
                        active,
                    });
                }
            }
        }
        if privacy.feature_enabled("presence") {
            for raw in &resp.presence {
                if let Some((user, state)) = serde_json::from_str::<Value>(raw.json().get())
                    .ok()
                    .as_ref()
                    .and_then(presence_event)
                {
                    out.push(Event::Presence {
                        account: AccountId(user),
                        presence: presence_named(&state),
                    });
                }
            }
        }
        let to_device: Vec<Value> = resp
            .to_device
            .iter()
            .filter_map(|e| serde_json::from_str(e.to_raw().json().get()).ok())
            .collect();
        for (user, flow) in incoming_requests(&to_device, &room_events) {
            let admitted = lock(&self.verifications).admits(&flow, user == own);
            if !admitted {
                continue;
            }
            if let Ok(uid) = user.parse::<OwnedUserId>()
                && let Some(request) = client
                    .encryption()
                    .get_verification_request(&uid, &flow)
                    .await
            {
                self.track_verification(request);
            }
        }
        if silent {
            // (A call that rings right now is news even on the first sync; the age of an
            // invitation is checked against its lifetime.)
            out.retain(|e| matches!(e, Event::Unread { .. } | Event::Call(_)));
        }
        out
    }
}

/// Runs the sync loop of one event stream until it is stopped.
pub fn spawn_loop(
    inner: Arc<Inner>,
    client: Client,
    own: String,
    generation: u64,
    tx: tokio::sync::mpsc::UnboundedSender<Event>,
    mut stop: watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        let t = inner.env.timing.clone();
        let mut backoff = t.backoff_min;
        let mut state = None::<ConnectionState>;
        loop {
            if *stop.borrow() {
                break;
            }
            let server = inner.server();
            let allowed = match &server {
                Ok(s) => inner.check_transport(s, inner.policy()).await,
                Err(e) => Err(e.clone()),
            };
            let result = match allowed {
                Ok(()) => {
                    let first = !lock(&inner.state).synced;
                    let _serial = if first {
                        Some(inner.first_sync.lock().await)
                    } else {
                        None
                    };
                    // Another caller may have finished the first sync meanwhile.
                    let first = first && !lock(&inner.state).synced;
                    let settings = if first {
                        SyncSettings::new()
                    } else {
                        SyncSettings::new().timeout(t.sync_timeout)
                    };
                    tokio::select! {
                        () = wait_stop(&mut stop) => break,
                        r = client.sync_once(settings) => r.map_err(|e| map_err(&e)).map(|r| (r, first)),
                    }
                }
                Err(e) => Err(e),
            };
            match result {
                Ok((resp, first)) => {
                    backoff = t.backoff_min;
                    let events =
                        crate::ops::names_cached(inner.absorb(&client, &own, &resp, first)).await;
                    if first {
                        lock(&inner.state).synced = true;
                    }
                    inner.record("messages", DataCategory::Messages, 0, 0);
                    if state != Some(ConnectionState::Connected) {
                        state = Some(ConnectionState::Connected);
                        let _ = tx.send(Event::Connection(ConnectionState::Connected));
                    }
                    for e in events {
                        if tx.send(e).is_err() {
                            break;
                        }
                    }
                    if tx.is_closed() {
                        break;
                    }
                }
                Err(e) if e.needs_sign_in() => break,
                Err(_) => {
                    if state != Some(ConnectionState::Reconnecting) {
                        state = Some(ConnectionState::Reconnecting);
                        let _ = tx.send(Event::Connection(ConnectionState::Reconnecting));
                    }
                    tokio::select! {
                        () = wait_stop(&mut stop) => break,
                        () = tokio::time::sleep(backoff) => {}
                    }
                    backoff = (backoff * 2).min(t.backoff_max);
                }
            }
        }
        inner.stop_stream_of(generation);
    });
}

async fn wait_stop(stop: &mut watch::Receiver<bool>) {
    while !*stop.borrow() {
        if stop.changed().await.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_time_far_ahead_counts_as_five_minutes_ahead() {
        let now = 1_700_000_000_000;
        assert_eq!(activity_time(Some(i64::MAX), now), now + 300_000);
        assert_eq!(activity_time(Some(now + 1000), now), now + 1000);
        assert_eq!(activity_time(Some(5), now), 5);
        assert_eq!(activity_time(None, now), now);
    }
}
