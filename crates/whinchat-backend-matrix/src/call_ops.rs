// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Calls on the SDK: carries out what the pure state machine of [`crate::call`] decides (sends
//! the `m.call.*` events, tells the event stream), reads who is in a room, and asks the
//! homeserver for TURN credentials.

use std::sync::Arc;
use std::time::Duration;

use matrix_sdk::ruma::OwnedUserId;
use matrix_sdk::ruma::events::room::member::MembershipState;
use matrix_sdk::{Client, Room, RoomMemberships, RoomState};
use serde_json::Value;
use url::Url;
use whinchat_protocol::{
    CallId, CallInfo, CallKind, CallSignal, ConversationId, DataCategory, Error, ErrorKind, Event,
    IceServer, Result,
};

use crate::call::{Action, Calls, Facts};
use crate::client::{Inner, lock, map_err, map_http, now_ms};
use crate::decode::local_part;
use crate::ops::room_of;

/// How long candidates are collected before they are sent in one event (the homeserver limits
/// how fast events may be sent).
const CANDIDATE_BATCH: Duration = Duration::from_millis(150);
/// The longest `/voip/turnServer` answer that is read.
const MAX_TURN_BODY: usize = 64 * 1024;

/// The TURN servers handed out, until `refresh_at_ms` (80 % of their lifetime).
pub struct TurnCache {
    servers: Vec<IceServer>,
    refresh_at_ms: i64,
}

#[derive(Default)]
pub struct CallState {
    pub calls: std::sync::Mutex<Calls>,
    pub turn: std::sync::Mutex<Option<TurnCache>>,
}

impl Inner {
    /// Carries out actions in order: events go to the stream, room events are sent. A send that
    /// fails does not stop the rest; the first error is returned.
    async fn run_call_actions(&self, client: &Client, actions: Vec<Action>) -> Result<()> {
        let mut failed = None;
        for action in actions {
            match action {
                Action::Emit(e) => self.emit(Event::Call(e)),
                Action::Send {
                    room,
                    kind,
                    content,
                } => {
                    if let Err(e) = send_call_event(client, &room, kind, content).await {
                        failed.get_or_insert(e);
                    } else {
                        self.record("calls", DataCategory::Metadata, 0, 0);
                    }
                }
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// The same for the sync loop: events are returned, sends go out in the background so a slow
    /// server cannot hold the sync.
    fn split_call_actions(self: &Arc<Self>, client: &Client, actions: Vec<Action>) -> Vec<Event> {
        let mut events = Vec::new();
        let mut sends = Vec::new();
        for action in actions {
            match action {
                Action::Emit(e) => events.push(Event::Call(e)),
                send @ Action::Send { .. } => sends.push(send),
            }
        }
        if !sends.is_empty() {
            let (this, client) = (self.clone(), client.clone());
            tokio::spawn(async move {
                let _ = this.run_call_actions(&client, sends).await;
            });
        }
        events
    }

    /// Time moves on: invitations that ran out. Called with every sync.
    pub fn calls_tick(self: &Arc<Self>, client: &Client) -> Vec<Event> {
        let actions = {
            let mut calls = lock(&self.call.calls);
            calls.expire(now_ms());
            calls.drain()
        };
        self.split_call_actions(client, actions)
    }

    /// One call event of a room's timeline, from the sync loop.
    pub async fn absorb_call_event(
        self: &Arc<Self>,
        client: &Client,
        room: &Room,
        own: &str,
        ev: &Value,
        encrypted: bool,
    ) -> Vec<Event> {
        let Some(sender) = ev.get("sender").and_then(Value::as_str) else {
            return Vec::new();
        };
        // With the switch "Calls" off nobody rings (a call that runs is not cut off by it).
        if ev.get("type").and_then(Value::as_str) == Some("m.call.invite")
            && !self.privacy().feature_enabled("calls")
        {
            return Vec::new();
        }
        let (sender_joined, name) = match sender.parse::<OwnedUserId>() {
            Ok(uid) => match room.get_member_no_sync(&uid).await.ok().flatten() {
                Some(m) => (
                    *m.membership() == MembershipState::Join,
                    m.display_name()
                        .map_or_else(|| local_part(sender), str::to_string),
                ),
                None => (false, String::new()),
            },
            Err(_) => (false, String::new()),
        };
        let room_id = room.room_id().to_string();
        // Who is in the room matters for an invitation only; the summary count of a room is
        // often not filled in (lazy loading), so the members are asked for.
        let joined = if ev.get("type").and_then(Value::as_str) == Some("m.call.invite") {
            room.members(RoomMemberships::JOIN)
                .await
                .map_or(0, |m| m.len() as u64)
        } else {
            room.joined_members_count()
        };
        let facts = Facts {
            room: &room_id,
            own,
            joined,
            sender_joined,
            encrypted_room: room.encryption_state().is_encrypted(),
            event_encrypted: encrypted,
            sender_name: &name,
            now_ms: now_ms(),
        };
        let actions = lock(&self.call.calls).on_event(ev, &facts);
        self.split_call_actions(client, actions)
    }

    // ---- the person ----

    pub async fn start_call(
        &self,
        client: &Client,
        own: &str,
        conversation: &ConversationId,
        kind: CallKind,
    ) -> Result<CallInfo> {
        let room = room_of(client, conversation)?;
        if room.state() != RoomState::Joined {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "You are not in this chat",
            ));
        }
        let members = room
            .members(RoomMemberships::JOIN)
            .await
            .map_err(|e| map_err(&e))?;
        let [a, b] = members.as_slice() else {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "Calls work only in chats with exactly two people",
            ));
        };
        let peer = if a.user_id().as_str() == own { b } else { a };
        if peer.user_id().as_str() == own {
            return Err(Error::new(ErrorKind::InvalidInput, "No one to call"));
        }
        let name = peer
            .display_name()
            .map_or_else(|| local_part(peer.user_id().as_str()), str::to_string);
        let (info, actions) = {
            let mut calls = lock(&self.call.calls);
            let info = calls.start(
                room.room_id().as_str(),
                peer.user_id().as_str(),
                &name,
                kind,
                now_ms(),
            );
            (info, calls.drain())
        };
        let _ = self.run_call_actions(client, actions).await;
        info
    }

    pub fn accept_call(&self, call: &CallId) -> Result<()> {
        lock(&self.call.calls).accept(&call.0, now_ms())
    }

    pub async fn end_call(&self, client: &Client, call: &CallId) -> Result<()> {
        let actions = {
            let mut calls = lock(&self.call.calls);
            let mut actions = calls.hangup(&call.0);
            actions.extend(calls.drain());
            actions
        };
        self.run_call_actions(client, actions).await
    }

    /// The offer, answer or candidate of the media process for `call`.
    pub async fn call_signal(
        self: &Arc<Self>,
        client: &Client,
        call: &CallId,
        signal: &CallSignal,
    ) -> Result<()> {
        let (local, mut actions) = {
            let mut calls = lock(&self.call.calls);
            let local = calls.local_signal(&call.0, signal, now_ms());
            (local, calls.drain())
        };
        let local = match local {
            Ok(l) => l,
            Err(e) => {
                let _ = self.run_call_actions(client, actions).await;
                return Err(e);
            }
        };
        actions.extend(local.actions);
        let sent = self.run_call_actions(client, actions).await;
        if local.arm_flush {
            let (this, client, id) = (self.clone(), client.clone(), call.0.clone());
            tokio::spawn(async move {
                tokio::time::sleep(CANDIDATE_BATCH).await;
                let actions = lock(&this.call.calls).flush(&id);
                let _ = this.run_call_actions(&client, actions).await;
            });
        }
        sent
    }

    // ---- TURN ----

    /// The STUN and TURN servers of the homeserver, kept until 80 % of their lifetime is over.
    /// A homeserver without TURN gives an empty list; no other server is ever added.
    pub async fn call_ice_servers(&self, client: &Client) -> Result<Vec<IceServer>> {
        let now = now_ms();
        if let Some(c) = lock(&self.call.turn).as_ref()
            && now < c.refresh_at_ms
        {
            return Ok(c.servers.clone());
        }
        let server = self.server()?;
        let token = client
            .access_token()
            .ok_or_else(|| Error::new(ErrorKind::NotSignedIn, "No account is signed in"))?;
        let mut url = Url::parse(server.as_str())
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "The server address is odd"))?;
        url.path_segments_mut()
            .map_err(|()| Error::new(ErrorKind::InvalidInput, "The server address is odd"))?
            .pop_if_empty()
            .extend(["_matrix", "client", "v3", "voip", "turnServer"]);
        let mut resp = self
            .http
            .get(url)
            .bearer_auth(&token)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| map_http(&matrix_sdk::HttpError::Reqwest(e)))?;
        let status = resp.status();
        let mut body = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| map_http(&matrix_sdk::HttpError::Reqwest(e)))?
        {
            if body.len() + chunk.len() > MAX_TURN_BODY {
                return Err(Error::new(
                    ErrorKind::Service,
                    "The server's answer is too long",
                ));
            }
            body.extend_from_slice(&chunk);
        }
        self.record("calls", DataCategory::Account, 0, body.len() as u64);
        match status.as_u16() {
            200..=299 => {}
            // The server has no TURN (or calls are off): no servers, not an error.
            403 | 404 => return Ok(Vec::new()),
            401 => {
                return Err(Error::new(
                    ErrorKind::SessionExpired,
                    "The sign-in is no longer valid; sign in again",
                ));
            }
            429 => {
                return Err(Error::new(
                    ErrorKind::RateLimited,
                    "The server is limiting requests",
                ));
            }
            _ => {
                return Err(Error::new(
                    ErrorKind::Service,
                    "The server reported an error",
                ));
            }
        }
        let (servers, ttl) = crate::call::turn_servers(&body)
            .ok_or_else(|| Error::new(ErrorKind::Service, "The server's answer is odd"))?;
        let ttl_ms = i64::try_from(ttl.saturating_mul(800)).unwrap_or(0);
        *lock(&self.call.turn) = Some(TurnCache {
            servers: servers.clone(),
            refresh_at_ms: now + ttl_ms,
        });
        Ok(servers)
    }
}

/// Sends one `m.call.*` event into a room (the SDK encrypts it in an encrypted room).
async fn send_call_event(
    client: &Client,
    room: &str,
    kind: &'static str,
    content: Value,
) -> Result<()> {
    let room = room_of(client, &ConversationId(room.to_string()))?;
    room.send_raw(kind, content)
        .await
        .map(|_| ())
        .map_err(|e| map_err(&e))
}
