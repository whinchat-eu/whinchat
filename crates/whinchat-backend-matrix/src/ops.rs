// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The operations of the trait on top of the SDK client: sign-in, rooms,
//! history, sending, message actions, attachments, presence, people search
//! and the security report. Events (what the service tells on its own) are
//! in [`crate::sync`].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use matrix_sdk::attachment::{
    AttachmentConfig, AttachmentInfo, BaseAudioInfo, BaseFileInfo, BaseImageInfo, BaseVideoInfo,
};
use matrix_sdk::config::SyncSettings;
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::notification_settings::RoomNotificationMode;
use matrix_sdk::room::{MessagesOptions, Receipts};
use matrix_sdk::ruma::api::client::config::set_room_account_data;
use matrix_sdk::ruma::api::client::presence::get_presence;
use matrix_sdk::ruma::api::client::uiaa::{
    AuthData, MatrixUserIdentifier, Password, UserIdentifier,
};
use matrix_sdk::ruma::events::marked_unread::MarkedUnreadEventContent;
use matrix_sdk::ruma::presence::PresenceState;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, OwnedUserId, UInt};
use matrix_sdk::{Client, EncryptionState, Room, RoomMemberships};
use serde_json::{Value, json};
use whinchat_protocol::{
    Account, AccountId, AccountKind, AttachmentChunk, AttachmentSource, AttachmentUpload,
    CHUNK_BYTES, Conversation, ConversationId, ConversationKind, DataCategory, EndToEndInfo, Error,
    ErrorKind, KeyBackupState, Member, Message, MessageId, MuteSetting, OutgoingMessage, Person,
    Presence, ReactionAction, RecoveryKey, Result, SecurityInfo, TransportInfo, Verification,
};

use crate::client::{Inner, Session, lock, map_err, map_http};
use crate::decode::{Change, Ctx, Decoded, decode, edit_content, preview_of};
use crate::secret::Secret;

/// The largest file this backend sends or fetches: below the 50 MiB that
/// Synapse accepts by default, so a refused upload is rare.
pub const MAX_ATTACHMENT: u64 = 50 * 1024 * 1024;
/// The longest text of one message (the event limit is 64 KiB with its frame).
const MAX_TEXT_BYTES: usize = 32 * 1024;
/// The largest event a server takes: canonical JSON with its frame and signatures.
const MAX_EVENT_BYTES: usize = 64 * 1024;
/// Room for what the server puts around the content of an event: ids, hashes, signatures.
const EVENT_FRAME_BYTES: usize = 4 * 1024;
/// How long a first call waits for the running event stream's first sync.
const SYNC_WAIT: Duration = Duration::from_secs(60);
/// The most rooms looked at for the list of conversations.
const MAX_ROOMS: usize = 500;
/// The most rooms the pages of the conversation list cover.
const MAX_PAGED_ROOMS: usize = 5_000;
/// The most members `list_members` returns.
const MAX_MEMBERS: usize = 500;
/// The most bytes of names and ids the member list carries. It crosses to the interface in
/// one IPC frame of at most 4 MiB, and anybody picks their own name.
const MAX_MEMBER_BYTES: usize = 1024 * 1024;

/// A fresh random passphrase for the SDK's encrypted store.
pub fn new_store_passphrase() -> Result<Secret> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw)
        .map_err(|_| Error::new(ErrorKind::Service, "No randomness for the store key"))?;
    Ok(Secret::new(raw.iter().fold(String::new(), |mut s, b| {
        s.push_str(&format!("{b:02x}"));
        s
    })))
}

fn invalid(text: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, text)
}

fn not_found(text: &str) -> Error {
    Error::new(ErrorKind::NotFound, text)
}

/// The event as JSON, as the decoder wants it.
pub fn json_of(ev: &matrix_sdk::deserialized_responses::TimelineEvent) -> Option<Value> {
    serde_json::from_str(ev.raw().json().get()).ok()
}

/// Display names of the room's known members by Matrix id.
async fn load_names(room: &Room, sync: bool) -> HashMap<String, String> {
    let members = if sync {
        room.members(RoomMemberships::JOIN).await
    } else {
        room.members_no_sync(RoomMemberships::JOIN).await
    };
    members
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| Some((m.user_id().to_string(), m.display_name()?.to_string())))
        .collect()
}

/// The unread count of a room: the larger of the server's and the SDK's.
/// A room the person marked as unread (`m.marked_unread`) counts as one.
pub fn unread_of(room: &Room) -> u32 {
    let server = room.unread_notification_counts().notification_count;
    let n = u32::try_from(server.max(room.num_unread_messages())).unwrap_or(u32::MAX);
    if room.is_marked_unread() { n.max(1) } else { n }
}

tokio::task_local! {
    /// The member names of each room loaded while one sync response is taken in.
    static SYNC_NAMES: std::cell::RefCell<HashMap<String, Arc<HashMap<String, String>>>>;
}

/// Runs `f`, the taking in of one sync response, with the member names of each room
/// loaded once: each event and typing notice asks for them, and loading reads every
/// member of the room from the store.
pub async fn names_cached<F: std::future::Future>(f: F) -> F::Output {
    SYNC_NAMES.scope(std::cell::RefCell::default(), f).await
}

/// Display names of the room's known members by Matrix id; `sync` asks the server
/// for the full list first. Inside [`names_cached`] the store is read once per room.
pub async fn names_of(room: &Room, sync: bool) -> Arc<HashMap<String, String>> {
    if sync {
        return Arc::new(load_names(room, true).await);
    }
    remembered(room.room_id().as_str(), load_names(room, false)).await
}

async fn remembered(
    room: &str,
    load: impl std::future::Future<Output = HashMap<String, String>>,
) -> Arc<HashMap<String, String>> {
    if let Ok(Some(names)) = SYNC_NAMES.try_with(|c| c.borrow().get(room).cloned()) {
        return names;
    }
    let names = Arc::new(load.await);
    // Outside a sync nothing is kept.
    let _ = SYNC_NAMES.try_with(|c| c.borrow_mut().insert(room.to_string(), names.clone()));
    names
}

/// The newest `n` events of a room, newest first.
fn back(n: u32) -> MessagesOptions {
    let mut o = MessagesOptions::backward();
    o.limit = UInt::from(n);
    o
}

fn presence_of(state: &PresenceState) -> Presence {
    match state {
        PresenceState::Online => Presence::Available,
        PresenceState::Unavailable => Presence::Away,
        PresenceState::Offline => Presence::Offline,
        _ => Presence::Unknown,
    }
}

pub(crate) fn room_of(client: &Client, conversation: &ConversationId) -> Result<Room> {
    let id: OwnedRoomId = conversation
        .0
        .parse()
        .map_err(|_| invalid("Not a Matrix room id"))?;
    client
        .get_room(&id)
        .ok_or_else(|| not_found("The conversation does not exist"))
}

pub(crate) fn event_id(id: &str) -> Result<OwnedEventId> {
    id.parse().map_err(|_| invalid("Not a Matrix event id"))
}

impl Inner {
    // ----- sign-in -----

    /// Signs in with a user name and password; the password is used for this
    /// call (and the one request that sets up the cross-signing keys) only.
    pub async fn sign_in_password(
        self: &Arc<Self>,
        user: &str,
        password: &str,
        kind: AccountKind,
    ) -> Result<Account> {
        let user = user.trim();
        if user.is_empty() || user.chars().any(char::is_control) || password.is_empty() {
            return Err(invalid("The user name or the password is empty"));
        }
        if self.client.get().is_some() {
            return Err(Error::new(
                ErrorKind::Conflict,
                "An account is signed in on this instance; sign out first",
            ));
        }
        let server = self.server()?;
        self.check_transport(&server, self.policy()).await?;
        // A fresh sign-in starts from a fresh store; one left by an earlier
        // attempt may be encrypted with a passphrase that is gone.
        if let Some(data) = &self.env.data_dir {
            crate::profile::remove_store(data, &self.profile);
        }
        let passphrase = new_store_passphrase()?;
        let client = self.build_client(&server, Some(&passphrase)).await?;
        self.record("sign-in", DataCategory::Account, 0, 0);
        client
            .matrix_auth()
            .login_username(user, password)
            .initial_device_display_name(crate::client::DEVICE_NAME)
            .send()
            .await
            .map_err(|e| {
                let e = map_err(&e);
                if e.kind() == ErrorKind::PermissionDenied {
                    Error::new(
                        ErrorKind::PermissionDenied,
                        "The user name or the password is wrong",
                    )
                } else {
                    e
                }
            })?;
        let session = client
            .matrix_auth()
            .session()
            .ok_or_else(|| Error::new(ErrorKind::Service, "The server sent no session"))?;
        let me = session.meta.user_id.to_string();
        let display_name = client
            .account()
            .get_display_name()
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| crate::decode::local_part(&me));
        self.store_sign_in(&server, &me, &display_name, kind, &session, &passphrase)
            .await?;
        // Keys for verification: set up the account's cross-signing
        // identity when it has none yet (the password proves who we are).
        bootstrap_cross_signing(&client, &me, password).await;
        let _ = self.client.set(client);
        Ok(Account {
            id: AccountId(me),
            display_name,
            kind,
            active: true,
        })
    }

    /// Signs out at the server and forgets everything stored.
    pub async fn sign_out(&self) -> Result<()> {
        self.stop_stream();
        if let Some(client) = self.client.get() {
            // Best effort: the token is dropped locally either way.
            let _ = client.logout().await;
        }
        self.forget().await;
        Ok(())
    }

    // ----- first sync -----

    /// Makes sure the SDK has synced at least once, so rooms and their
    /// state exist. With an event stream running, waits for its first sync.
    pub async fn ensure_synced(self: &Arc<Self>, client: &Client, own: &str) -> Result<()> {
        if lock(&self.state).synced {
            return Ok(());
        }
        if self.streaming() {
            let start = std::time::Instant::now();
            while !lock(&self.state).synced {
                if start.elapsed() > SYNC_WAIT {
                    return Err(Error::new(
                        ErrorKind::Network,
                        "The first sync did not finish",
                    ));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            return Ok(());
        }
        let _guard = self.first_sync.lock().await;
        if lock(&self.state).synced {
            return Ok(());
        }
        let resp = client
            .sync_once(SyncSettings::new())
            .await
            .map_err(|e| map_err(&e))?;
        names_cached(self.absorb(client, own, &resp, true)).await;
        lock(&self.state).synced = true;
        self.record("messages", DataCategory::Messages, 0, 0);
        Ok(())
    }

    // ----- rooms and history -----

    pub async fn conversations(
        self: &Arc<Self>,
        client: &Client,
        s: &Session,
        limit: usize,
    ) -> Result<Vec<Conversation>> {
        self.rooms_listed(client, s, limit, MAX_ROOMS).await
    }

    /// Every joined room (at most `MAX_PAGED_ROOMS`), newest first: the pages of
    /// `conversations_page` and the title search are cut out of the local store's list, which
    /// sync keeps; listing them sends no request.
    pub async fn all_conversations(
        self: &Arc<Self>,
        client: &Client,
        s: &Session,
    ) -> Result<Vec<Conversation>> {
        self.rooms_listed(client, s, usize::MAX, MAX_PAGED_ROOMS)
            .await
    }

    async fn rooms_listed(
        self: &Arc<Self>,
        client: &Client,
        s: &Session,
        limit: usize,
        max_rooms: usize,
    ) -> Result<Vec<Conversation>> {
        self.ensure_synced(client, &s.user).await?;
        // (A space is not a conversation: it is listed by `list_spaces`.)
        let rooms: Vec<Room> = client
            .joined_rooms()
            .into_iter()
            .filter(|r| !r.is_space())
            .take(max_rooms)
            .collect();
        // A room whose latest message is not known yet costs a request; at most `MAX_ROOMS`
        // of them per listing (as before paging), the others wait for sync to tell.
        let list =
            futures::stream::iter(rooms.into_iter().enumerate())
                .map(|(i, room)| async move {
                    self.conversation_of(&room, &s.user, i < MAX_ROOMS).await
                })
                .buffer_unordered(8)
                .collect::<Vec<_>>()
                .await;
        let mut list: Vec<Conversation> = list;
        newest_first(&mut list);
        list.truncate(limit);
        self.record("messages", DataCategory::Contacts, 0, 0);
        Ok(list)
    }

    async fn conversation_of(&self, room: &Room, own: &str, fetch: bool) -> Conversation {
        let id = room.room_id().to_string();
        let title = room
            .display_name()
            .await
            .map_or_else(|_| id.clone(), |n| n.to_string());
        let kind = if room.is_direct().await.unwrap_or(false) {
            ConversationKind::Direct
        } else {
            ConversationKind::Group
        };
        let cached = lock(&self.state).activity.get(&id).cloned();
        let (last, preview) = match cached {
            Some((t, p)) => (Some(t), Some(p)),
            None if !fetch => (None, None),
            None => match self.latest_message(room, own).await {
                Some((t, p)) => {
                    lock(&self.state)
                        .activity
                        .insert(id.clone(), (t, p.clone()));
                    (Some(t), Some(p))
                }
                None => (None, None),
            },
        };
        Conversation {
            id: ConversationId(id),
            title,
            kind,
            last_activity_ms: last,
            preview,
            muted: room.notification_mode().await == Some(RoomNotificationMode::Mute),
            unread: unread_of(room),
        }
    }

    /// The time and preview of a room's newest message, from the server.
    async fn latest_message(&self, room: &Room, own: &str) -> Option<(i64, String)> {
        let page = room.messages(back(10)).await.ok()?;
        let names = names_of(room, false).await;
        let ctx = Ctx {
            own,
            room: room.room_id().as_str(),
            names: &names,
        };
        page.chunk
            .iter()
            .find_map(|ev| match decode(&json_of(ev)?, &ctx) {
                Decoded::Message(m) if !m.deleted => {
                    Some((m.sent_at_ms.unwrap_or_default(), preview_of(&m.text)))
                }
                _ => None,
            })
    }

    pub async fn messages(
        self: &Arc<Self>,
        client: &Client,
        s: &Session,
        conversation: &ConversationId,
        limit: usize,
    ) -> Result<Vec<Message>> {
        self.ensure_synced(client, &s.user).await?;
        let room = room_of(client, conversation)?;
        let names = names_of(&room, true).await;
        let ctx = Ctx {
            own: &s.user,
            room: room.room_id().as_str(),
            names: &names,
        };
        // Edits, reactions and redactions count as events too: fetch more
        // than asked for and keep the newest `limit` messages.
        let ask = u32::try_from(limit.saturating_mul(3).clamp(20, 500)).unwrap_or(500);
        let page = room.messages(back(ask)).await.map_err(|e| map_err(&e))?;
        let events: Vec<Value> = page.chunk.iter().rev().filter_map(json_of).collect();
        let mut ids = Vec::new();
        for ev in &events {
            if let Decoded::Message(m) = decode(ev, &ctx) {
                ids.push(m.id.0);
            }
            // An edit or a reaction of a message beyond the window is dropped.
            lock(&self.timeline).apply(ev, &ctx);
        }
        let skip = ids.len().saturating_sub(limit);
        let out = lock(&self.timeline).messages(&ids[skip..]);
        self.record("messages", DataCategory::Messages, 0, 0);
        Ok(out)
    }

    // ----- sending -----

    async fn send_content(&self, room: &Room, content: Value) -> Result<()> {
        room.send_raw("m.room.message", content)
            .await
            .map(|_| ())
            .map_err(|e| map_err(&e))?;
        self.record("messages", DataCategory::Messages, 0, 0);
        Ok(())
    }

    pub async fn send_message(
        &self,
        client: &Client,
        conversation: &ConversationId,
        msg: &OutgoingMessage,
    ) -> Result<()> {
        let room = room_of(client, conversation)?;
        let content = message_content(msg, may_encrypt(&room))?;
        self.send_content(&room, content).await
    }

    pub async fn edit_message(
        &self,
        client: &Client,
        s: &Session,
        conversation: &ConversationId,
        message: &MessageId,
        edit: &OutgoingMessage,
    ) -> Result<()> {
        let text = edit.text.as_str();
        if text.trim().is_empty() {
            return Err(invalid("The message is empty"));
        }
        if text.len() > MAX_TEXT_BYTES {
            return Err(invalid("The message is too long"));
        }
        let room = room_of(client, conversation)?;
        self.know_event(&room, s, &message.0).await?;
        let (own, text_event) = lock(&self.timeline)
            .get(&message.0)
            .map_or((false, false), |m| {
                (m.from_me && !m.deleted, text_message(m))
            });
        if !own {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "Only your own messages can be edited",
            ));
        }
        if !text_event {
            // A replacement text on a poll or a file event would show nowhere, and our
            // own copy would differ from the room's.
            return Err(Error::new(
                ErrorKind::Unsupported,
                "Only text messages can be edited",
            ));
        }
        let content = edit_event(&message.0, edit, may_encrypt(&room))?;
        self.send_content(&room, content).await
    }

    pub async fn delete_message(
        &self,
        client: &Client,
        conversation: &ConversationId,
        message: &MessageId,
    ) -> Result<()> {
        let room = room_of(client, conversation)?;
        room.redact(&event_id(&message.0)?, None, None)
            .await
            .map_err(|e| map_http(&e))?;
        self.record("messages", DataCategory::Messages, 0, 0);
        Ok(())
    }

    pub async fn react(
        &self,
        client: &Client,
        s: &Session,
        conversation: &ConversationId,
        message: &MessageId,
        emoji: &str,
        action: ReactionAction,
    ) -> Result<()> {
        if emoji.is_empty() || emoji.len() > 64 || emoji.chars().any(char::is_control) {
            return Err(invalid("Not an emoji"));
        }
        let room = room_of(client, conversation)?;
        let target = event_id(&message.0)?;
        self.know_event(&room, s, &message.0).await?;
        let mine = lock(&self.timeline).own_reaction(&s.user, &message.0, emoji);
        match (action, mine) {
            (ReactionAction::Add, Some(_)) | (ReactionAction::Remove, None) => Ok(()),
            (ReactionAction::Add, None) => {
                let content = json!({ "m.relates_to": {
                    "rel_type": "m.annotation", "event_id": target, "key": emoji } });
                room.send_raw("m.reaction", content)
                    .await
                    .map(|_| ())
                    .map_err(|e| map_err(&e))
            }
            (ReactionAction::Remove, Some(id)) => room
                .redact(&event_id(&id)?, None, None)
                .await
                .map(|_| ())
                .map_err(|e| map_http(&e)),
            _ => Err(invalid("Unknown reaction action")),
        }
    }

    /// Loads an event into the timeline when it is not there (an old message
    /// an action refers to), with the reactions on it.
    pub(crate) async fn know_event(&self, room: &Room, s: &Session, id: &str) -> Result<()> {
        if lock(&self.timeline).get(id).is_some() {
            return Ok(());
        }
        let names = names_of(room, false).await;
        let ctx = Ctx {
            own: &s.user,
            room: room.room_id().as_str(),
            names: &names,
        };
        let ev = room
            .event(&event_id(id)?, None)
            .await
            .map_err(|e| map_err(&e))?;
        if let Some(v) = json_of(&ev) {
            lock(&self.timeline).apply(&v, &ctx);
        }
        Ok(())
    }

    /// Applies an event; an edit, reaction or redaction of a message the
    /// timeline has not seen fetches that message first.
    pub async fn apply_event(&self, room: &Room, own: &str, ev: &Value) -> Vec<Change> {
        let names = names_of(room, false).await;
        let ctx = Ctx {
            own,
            room: room.room_id().as_str(),
            names: &names,
        };
        let mut changes = lock(&self.timeline).apply(ev, &ctx);
        if let Some(Change::NeedsTarget(t)) = changes.first().cloned() {
            if let Ok(id) = t.parse::<OwnedEventId>()
                && let Ok(target) = room.event(&id, None).await
                && let Some(v) = json_of(&target)
            {
                let mut tl = lock(&self.timeline);
                tl.apply(&v, &ctx);
                changes = tl.apply(ev, &ctx);
            } else {
                changes.clear();
            }
            changes.retain(|c| !matches!(c, Change::NeedsTarget(_)));
        }
        changes
    }

    // ----- read state, presence, people -----

    pub async fn mark_read(&self, client: &Client, conversation: &ConversationId) -> Result<()> {
        let room = room_of(client, conversation)?;
        let page = room.messages(back(1)).await.map_err(|e| map_err(&e))?;
        let Some(id) = page
            .chunk
            .first()
            .and_then(|e| e.event_id().map(ToOwned::to_owned))
        else {
            return Ok(());
        };
        // Read receipts off: a private receipt still clears the unread count
        // on the server, but tells nobody else.
        let mut receipts = Receipts::new().fully_read_marker(id.clone());
        receipts = if self.privacy().read_receipts {
            receipts.public_read_receipt(id)
        } else {
            receipts.private_read_receipt(id)
        };
        room.send_multiple_receipts(receipts)
            .await
            .map_err(|e| map_err(&e))?;
        // Reading it also takes back "marked as unread" (a no-op when it is not set).
        // shortcut: the SDK asks its copy of the flag, so a mark set by `mark_unread` and not
        // yet seen by a sync stays; send it like `mark_unread` does if that ever shows.
        room.set_unread_flag(false).await.map_err(|e| map_err(&e))?;
        self.record("read-receipts", DataCategory::Presence, 0, 0);
        Ok(())
    }

    /// Sets or clears the room's `m.marked_unread` account data, which other clients show
    /// as an unread dot. The same homeserver as for everything else; no read receipt.
    pub async fn mark_unread(
        &self,
        client: &Client,
        conversation: &ConversationId,
        unread: bool,
    ) -> Result<()> {
        let room = room_of(client, conversation)?;
        // Not `Room::set_unread_flag`: that sends nothing when the SDK's copy of the flag
        // (only as new as the last sync) already says so, and a mark taken back right after
        // it was set then stayed on the server.
        let user = client
            .user_id()
            .ok_or_else(|| Error::new(ErrorKind::NotSignedIn, "No account is signed in"))?;
        let request = set_room_account_data::v3::Request::new(
            user.to_owned(),
            room.room_id().to_owned(),
            &MarkedUnreadEventContent::new(unread),
        )
        .map_err(|_| invalid("The unread mark could not be written"))?;
        client
            .send(request)
            .await
            .map(drop)
            .map_err(|e| map_err(&e.into()))
    }

    /// Mutes the room with a push rule of the account (`Override`, no notify) or removes
    /// that rule. Matrix has no time for a mute: `Until` mutes for good and the caller
    /// takes the mute back at the time.
    pub async fn set_muted(
        &self,
        client: &Client,
        conversation: &ConversationId,
        mute: MuteSetting,
    ) -> Result<()> {
        let room = room_of(client, conversation)?;
        let settings = client.notification_settings().await;
        let failed = |_| {
            Error::new(
                ErrorKind::Service,
                "The server refused the notification rule",
            )
        };
        match mute {
            MuteSetting::Off => {
                // Only a mute is taken back; other choices of the person stay.
                if settings
                    .get_user_defined_room_notification_mode(room.room_id())
                    .await
                    == Some(RoomNotificationMode::Mute)
                {
                    settings
                        .delete_user_defined_room_rules(room.room_id())
                        .await
                        .map_err(failed)?;
                }
                Ok(())
            }
            _ => settings
                .set_room_notification_mode(room.room_id(), RoomNotificationMode::Mute)
                .await
                .map_err(failed),
        }
    }

    pub async fn presence(&self, client: &Client, s: &Session) -> Result<Presence> {
        let me: OwnedUserId = s
            .user
            .parse()
            .map_err(|_| invalid("Not a Matrix user id"))?;
        let r = client
            .send(get_presence::v3::Request::new(me))
            .await
            .map_err(|e| map_err(&e.into()))?;
        self.record("presence", DataCategory::Presence, 0, 0);
        Ok(presence_of(&r.presence))
    }

    pub async fn set_presence(&self, client: &Client, presence: Option<Presence>) -> Result<()> {
        let state = match presence {
            None | Some(Presence::Available) => PresenceState::Online,
            Some(Presence::Offline) => PresenceState::Offline,
            // Matrix knows three states; busy and the like show as away.
            Some(_) => PresenceState::Unavailable,
        };
        client
            .set_presence(state, None, true)
            .await
            .map_err(|e| map_err(&e))?;
        self.record("presence", DataCategory::Presence, 0, 0);
        Ok(())
    }

    pub async fn search_people(
        &self,
        client: &Client,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Person>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let r = client
            .search_users(query, limit as u64)
            .await
            .map_err(|e| map_http(&e))?;
        self.record(
            "people-search",
            DataCategory::Contacts,
            query.len() as u64,
            0,
        );
        Ok(r.results
            .into_iter()
            .take(limit)
            .map(|u| Person {
                detail: Some(u.user_id.to_string()),
                display_name: u
                    .display_name
                    .unwrap_or_else(|| crate::decode::local_part(u.user_id.as_str())),
                id: AccountId(u.user_id.to_string()),
            })
            .collect())
    }

    // ----- members and key backup -----

    /// The joined members of a room except the own account, each with the
    /// verification state of their keys (`NotApplicable` in a room without
    /// encryption).
    pub async fn list_members(
        &self,
        client: &Client,
        conversation: &ConversationId,
    ) -> Result<Vec<Member>> {
        let room = room_of(client, conversation)?;
        let encrypted = matches!(room.encryption_state(), EncryptionState::Encrypted);
        let me = client.user_id().map(ToOwned::to_owned);
        let members = room
            .members_no_sync(RoomMemberships::JOIN)
            .await
            .map_err(|e| map_err(&e))?;
        let mut out = Vec::new();
        for m in members
            .iter()
            .filter(|m| Some(m.user_id()) != me.as_deref())
            .take(MAX_MEMBERS)
        {
            let verification = if !encrypted {
                Verification::NotApplicable
            } else if let Ok(Some(identity)) =
                client.encryption().get_user_identity(m.user_id()).await
                && identity.is_verified()
            {
                Verification::Verified
            } else {
                Verification::Unverified
            };
            out.push(Member {
                person: Person {
                    id: AccountId(m.user_id().to_string()),
                    display_name: m.display_name().map_or_else(
                        || crate::decode::local_part(m.user_id().as_str()),
                        str::to_string,
                    ),
                    detail: Some(m.user_id().to_string()),
                },
                verification,
            });
        }
        fit_members(&mut out);
        Ok(out)
    }

    pub async fn key_backup_state(&self, client: &Client) -> Result<KeyBackupState> {
        use matrix_sdk::encryption::recovery::RecoveryState;
        let enc = client.encryption();
        Ok(match enc.recovery().state() {
            RecoveryState::Enabled => KeyBackupState::Enabled,
            RecoveryState::Disabled => KeyBackupState::Disabled,
            RecoveryState::Incomplete => KeyBackupState::Incomplete,
            // Not looked at yet: a recovery set up on another device means
            // this one still lacks the secrets.
            RecoveryState::Unknown => {
                if enc
                    .secret_storage()
                    .is_enabled()
                    .await
                    .map_err(|e| map_err(&e))?
                {
                    KeyBackupState::Incomplete
                } else {
                    KeyBackupState::Disabled
                }
            }
        })
    }

    /// Sets up the backup and secret storage. The recovery key is returned
    /// to the caller and nowhere else: not stored, not logged, not recorded.
    pub async fn enable_key_backup(&self, client: &Client) -> Result<RecoveryKey> {
        use matrix_sdk::encryption::recovery::RecoveryError;
        // Enabling again would silently replace the recovery key the person
        // wrote down; the SDK does not stop that.
        if self.key_backup_state(client).await? != KeyBackupState::Disabled {
            return Err(Error::new(
                ErrorKind::Conflict,
                "A key backup exists already: restore it with its recovery key",
            ));
        }
        let key = client
            .encryption()
            .recovery()
            .enable()
            .await
            .map_err(|e| match e {
                RecoveryError::BackupExistsOnServer => Error::new(
                    ErrorKind::Conflict,
                    "A key backup exists already: restore it with its recovery key",
                ),
                RecoveryError::Sdk(e) => map_err(&e),
                RecoveryError::SecretStorage(_) => {
                    Error::new(ErrorKind::Service, "The key backup could not be set up")
                }
            })?;
        self.record("key-backup", DataCategory::Account, 0, 0);
        Ok(RecoveryKey::new(key))
    }

    /// Restores the secrets with the recovery key, then asks for the room
    /// keys of the encrypted rooms.
    pub async fn restore_key_backup(&self, client: &Client, key: &RecoveryKey) -> Result<()> {
        use matrix_sdk::encryption::recovery::RecoveryError;
        use matrix_sdk::encryption::secret_storage::SecretStorageError;
        if key.expose().trim().is_empty() {
            return Err(invalid("The recovery key is empty"));
        }
        client
            .encryption()
            .recovery()
            .recover(key.expose().trim())
            .await
            .map_err(|e| match e {
                RecoveryError::SecretStorage(
                    SecretStorageError::SecretStorageKey(_)
                    | SecretStorageError::MissingKeyInfo { .. },
                ) => Error::new(
                    ErrorKind::PermissionDenied,
                    "The recovery key does not fit this account",
                ),
                RecoveryError::Sdk(e) => map_err(&e),
                _ => Error::new(ErrorKind::Service, "The keys could not be restored"),
            })?;
        self.record("key-backup", DataCategory::Account, 0, 0);
        let backups = client.encryption().backups();
        for room in client.rooms() {
            if matches!(room.encryption_state(), EncryptionState::Encrypted) {
                // Best effort: a room without keys in the backup is not an error.
                let _ = backups.download_room_keys_for_room(room.room_id()).await;
            }
        }
        Ok(())
    }

    // ----- attachments -----

    pub async fn send_attachment(
        &self,
        client: &Client,
        conversation: &ConversationId,
        upload: &AttachmentUpload,
    ) -> Result<()> {
        if upload.size > MAX_ATTACHMENT {
            return Err(invalid("The file is larger than this backend sends"));
        }
        if upload.name.is_empty()
            || upload.name.contains(['/', '\\'])
            || upload.name.chars().any(char::is_control)
        {
            return Err(invalid("The file name is not valid"));
        }
        let room = room_of(client, conversation)?;
        let data = match &upload.bytes_source {
            AttachmentSource::Inline(b) => {
                if b.len() as u64 > upload.size.max(whinchat_protocol::MAX_INLINE_BYTES as u64) {
                    return Err(invalid("The inline data is larger than announced"));
                }
                b.clone()
            }
            AttachmentSource::Path(p) => self.read_staged(p).await?,
            _ => {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "Unknown attachment source",
                ));
            }
        };
        if data.len() as u64 > MAX_ATTACHMENT {
            return Err(invalid("The file is larger than this backend sends"));
        }
        let mime: mime::Mime = upload
            .mime
            .parse()
            .unwrap_or(mime::APPLICATION_OCTET_STREAM);
        let len = data.len() as u64;
        let size = UInt::try_from(len).ok();
        let info = attachment_info(&mime, size, upload.voice.as_ref());
        room.send_attachment(
            upload.name.clone(),
            &mime,
            data,
            AttachmentConfig::new().info(info),
        )
        .await
        .map_err(|e| map_err(&e))?;
        self.record("attachments", DataCategory::Files, len, 0);
        Ok(())
    }

    /// The folder the interface may hand files over in.
    pub fn staging_dir(&self) -> Option<std::path::PathBuf> {
        whinchat_protocol::paths::matrix_staging_in(self.env.data_dir.as_deref()?, &self.profile)
    }

    /// Reads a file below the staging folder: the path is resolved first and
    /// must lie inside it (a link out of it is refused); the size is checked
    /// before and while reading.
    async fn read_staged(&self, path: &str) -> Result<Vec<u8>> {
        let denied = || {
            Error::new(
                ErrorKind::PermissionDenied,
                "The file is not in the folder this backend may read",
            )
        };
        let root = self.staging_dir().ok_or_else(denied)?;
        tokio::task::spawn_blocking({
            let path = path.to_string();
            move || {
                use std::io::Read;
                let root = root.canonicalize().map_err(|_| denied())?;
                let file = std::path::Path::new(&path)
                    .canonicalize()
                    .map_err(|_| denied())?;
                if !file.starts_with(&root) {
                    return Err(denied());
                }
                let f = std::fs::File::open(&file).map_err(|_| denied())?;
                if !f
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() <= MAX_ATTACHMENT)
                {
                    return Err(invalid("The file is larger than this backend sends"));
                }
                let mut buf = Vec::new();
                f.take(MAX_ATTACHMENT + 1)
                    .read_to_end(&mut buf)
                    .map_err(|_| denied())?;
                if buf.len() as u64 > MAX_ATTACHMENT {
                    return Err(invalid("The file is larger than this backend sends"));
                }
                Ok(buf)
            }
        })
        .await
        .map_err(|_| Error::new(ErrorKind::Service, "The file could not be read"))?
    }

    /// The bytes of an attachment (or its thumbnail) as chunks. The declared
    /// size is checked before anything is fetched and the real size after.
    /// Shortcut: the SDK holds the whole file in memory while it downloads
    /// and decrypts; the limit keeps that bounded for an honest homeserver.
    pub async fn fetch_attachment(
        &self,
        client: &Client,
        s: &Session,
        conversation: &ConversationId,
        attachment: &whinchat_protocol::AttachmentId,
        max_bytes: u64,
        thumbnail: bool,
    ) -> Result<Vec<AttachmentChunk>> {
        let limit = max_bytes.min(MAX_ATTACHMENT);
        let room = room_of(client, conversation)?;
        let _ = s;
        let ev = room
            .event(&event_id(&attachment.0)?, None)
            .await
            .map_err(|e| map_err(&e))?;
        let v = json_of(&ev).ok_or_else(|| not_found("The message does not exist"))?;
        let content = v.get("content").unwrap_or(&Value::Null);
        let info = content.get("info").unwrap_or(&Value::Null);
        let (file_key, url_key) = if thumbnail {
            ("thumbnail_file", "thumbnail_url")
        } else {
            ("file", "url")
        };
        let holder = if thumbnail { info } else { content };
        let source = if let Some(f) = holder.get(file_key) {
            serde_json::from_value::<Box<matrix_sdk::ruma::events::room::EncryptedFile>>(f.clone())
                .map(matrix_sdk::ruma::events::room::MediaSource::Encrypted)
                .map_err(|_| not_found("The attachment has no readable source"))?
        } else if let Some(u) = holder.get(url_key).and_then(Value::as_str) {
            matrix_sdk::ruma::events::room::MediaSource::Plain(u.into())
        } else {
            return Err(not_found("The message has no attachment"));
        };
        if !thumbnail
            && let Some(size) = info.get("size").and_then(Value::as_u64)
            && size > limit
        {
            return Err(invalid("The file is larger than the allowed size"));
        }
        let bytes = client
            .media()
            .get_media_content(
                &MediaRequestParameters {
                    source,
                    format: MediaFormat::File,
                },
                false,
            )
            .await
            .map_err(|e| map_err(&e))?;
        if bytes.len() as u64 > limit {
            return Err(invalid("The file is larger than the allowed size"));
        }
        self.record("attachments", DataCategory::Files, 0, bytes.len() as u64);
        Ok(bytes
            .chunks(CHUNK_BYTES)
            .scan(0u64, |offset, c| {
                let chunk = AttachmentChunk {
                    offset: *offset,
                    data: c.to_vec(),
                };
                *offset += c.len() as u64;
                Some(chunk)
            })
            .collect())
    }

    // ----- security -----

    pub async fn security(
        &self,
        client: &Client,
        conversation: Option<&ConversationId>,
    ) -> Result<SecurityInfo> {
        let server = self.server()?;
        // The latest real connection's handshake (or one made now).
        let hs = self.handshake(&server).await;
        let end_to_end = match conversation {
            None => EndToEndInfo {
                enabled: false,
                method: None,
                post_quantum: false,
                verification: Verification::NotApplicable,
            },
            Some(c) => {
                let room = room_of(client, c)?;
                if matches!(room.encryption_state(), EncryptionState::Encrypted) {
                    EndToEndInfo {
                        enabled: true,
                        method: Some("Megolm/Olm".to_string()),
                        post_quantum: false,
                        verification: self.members_verification(client, &room).await,
                    }
                } else {
                    EndToEndInfo {
                        enabled: false,
                        method: None,
                        post_quantum: false,
                        verification: Verification::NotApplicable,
                    }
                }
            }
        };
        Ok(SecurityInfo {
            transport: TransportInfo {
                secure: server.is_https(),
                tls_version: hs.as_ref().map(|h| h.version.clone()),
                key_exchange: hs
                    .as_ref()
                    .map(|h| h.group.clone())
                    .filter(|g| !g.is_empty()),
                post_quantum: hs
                    .as_ref()
                    .is_some_and(whinchat_tls::Handshake::post_quantum),
                host: server.host(),
            },
            end_to_end,
        })
    }

    /// Whether the person has verified the other members of the room:
    /// `Verified` when all, `Unverified` when none, else `Partial`.
    async fn members_verification(&self, client: &Client, room: &Room) -> Verification {
        let me = client.user_id().map(ToOwned::to_owned);
        let members = room
            .members_no_sync(RoomMemberships::JOIN)
            .await
            .unwrap_or_default();
        let (mut verified, mut total) = (0usize, 0usize);
        for m in members
            .iter()
            .filter(|m| Some(m.user_id()) != me.as_deref())
        {
            total += 1;
            if let Ok(Some(identity)) = client.encryption().get_user_identity(m.user_id()).await
                && identity.is_verified()
            {
                verified += 1;
            }
        }
        match (verified, total) {
            (_, 0) | (0, _) => Verification::Unverified,
            (v, t) if v == t => Verification::Verified,
            _ => Verification::Partial,
        }
    }
}

/// The content of a text message: the text, the quote and the mentions. Checks that something
/// is there and the size of the text and of the event (`encrypted`: the room encrypts it).
pub(crate) fn message_content(msg: &OutgoingMessage, encrypted: bool) -> Result<Value> {
    if msg.text.trim().is_empty() {
        return Err(invalid("The message is empty"));
    }
    if msg.text.len() > MAX_TEXT_BYTES {
        return Err(invalid("The message is too long"));
    }
    let mut content = json!({ "msgtype": "m.text", "body": msg.text });
    if let Some(q) = &msg.reply_to {
        let q = event_id(&q.0)?;
        content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": q } });
    }
    let ids = mention_ids(msg)?;
    if !ids.is_empty() {
        content["m.mentions"] = json!({ "user_ids": ids });
    }
    crate::rich::apply(&mut content, msg)?;
    fits_event(&content, encrypted)?;
    Ok(content)
}

/// The content of an edit of `target`, checked against the event limit like a new message.
fn edit_event(target: &str, edit: &OutgoingMessage, encrypted: bool) -> Result<Value> {
    let ids = mention_ids(edit)?;
    let html = crate::rich::formatted_body(edit)?;
    let content = edit_content(target, &edit.text, &ids, html.as_deref());
    fits_event(&content, encrypted)?;
    Ok(content)
}

/// Refuses a content whose event would be larger than the server takes: a text within
/// `MAX_TEXT_BYTES` can still outgrow it once escaped, formatted or, in an edit, written twice.
/// Encryption sends the content as base64, a third larger.
fn fits_event(content: &Value, encrypted: bool) -> Result<()> {
    let mut len = content.to_string().len();
    if encrypted {
        len = len.div_ceil(3) * 4;
    }
    if len + EVENT_FRAME_BYTES > MAX_EVENT_BYTES {
        return Err(invalid("The message is too long"));
    }
    Ok(())
}

/// Whether a room's events may go out encrypted: an unknown state counts, as the SDK then asks
/// the server before it sends.
pub(crate) fn may_encrypt(room: &Room) -> bool {
    !matches!(room.encryption_state(), EncryptionState::NotEncrypted)
}

/// Whether the event is a text one: a poll or a file (a voice note too) is not edited.
fn text_message(m: &whinchat_protocol::Message) -> bool {
    m.poll.is_none() && m.attachments.is_empty() && m.attachment_info.is_empty()
}

/// The Matrix ids of the mentions of a message, checked against its text.
fn mention_ids(msg: &OutgoingMessage) -> Result<Vec<String>> {
    let chars = msg.text.chars().count();
    let mut ids = Vec::new();
    for m in &msg.mentions {
        if m.len == 0 || m.start.saturating_add(m.len) > chars {
            return Err(invalid("A mention lies outside the text"));
        }
        let id: OwnedUserId = m
            .account_or_user_id
            .0
            .parse()
            .map_err(|_| invalid("A mention is not a Matrix user id"))?;
        if !ids.contains(&id.to_string()) {
            ids.push(id.to_string());
        }
    }
    Ok(ids)
}

/// Sets up the cross-signing keys of an account that has none (the password
/// answers the server's one-time authentication). Best effort: a server
/// that refuses leaves the account as it was.
async fn bootstrap_cross_signing(client: &Client, user_id: &str, password: &str) {
    let enc = client.encryption();
    let Err(e) = enc.bootstrap_cross_signing_if_needed(None).await else {
        return;
    };
    if let Some(info) = e.as_uiaa_response() {
        let local = crate::decode::local_part(user_id);
        let mut p = Password::new(
            UserIdentifier::Matrix(MatrixUserIdentifier::new(local)),
            password.to_owned(),
        );
        p.session = info.session.clone();
        let _ = enc
            .bootstrap_cross_signing(Some(AuthData::Password(p)))
            .await;
    }
}

/// Newest first, rooms without any message last. The listing comes out of
/// `buffer_unordered`, so equal times are ordered by the room id: the list and its pages agree.
fn newest_first(list: &mut [Conversation]) {
    list.sort_by(|a, b| {
        b.last_activity_ms
            .cmp(&a.last_activity_ms)
            .then_with(|| a.id.0.cmp(&b.id.0))
    });
}

/// Cuts `members` where their names and ids pass [`MAX_MEMBER_BYTES`].
fn fit_members(members: &mut Vec<Member>) {
    let mut used = 0usize;
    let keep = members
        .iter()
        .take_while(|m| {
            let p = &m.person;
            used += p.id.0.len() + p.display_name.len() + p.detail.as_ref().map_or(0, String::len);
            used <= MAX_MEMBER_BYTES
        })
        .count();
    members.truncate(keep);
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::{AccountId, Mention};

    #[test]
    fn equal_activity_is_ordered_by_room_id() {
        let room = |id: &str, t: Option<i64>| Conversation {
            id: ConversationId(id.into()),
            title: String::new(),
            kind: whinchat_protocol::ConversationKind::Group,
            last_activity_ms: t,
            preview: None,
            muted: false,
            unread: 0,
        };
        let a = vec![
            room("!b:x", Some(5)),
            room("!a:x", Some(5)),
            room("!n:x", None),
            room("!m:x", None),
            room("!c:x", Some(9)),
        ];
        let mut b = a.clone();
        b.reverse();
        let mut a = a;
        newest_first(&mut a);
        newest_first(&mut b);
        let ids = |l: &[Conversation]| l.iter().map(|c| c.id.0.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&a), ["!c:x", "!a:x", "!b:x", "!m:x", "!n:x"]);
        assert_eq!(ids(&a), ids(&b));
    }

    /// Names of 64 KB (a server of its own sets any) keep the member list within a frame.
    #[test]
    fn the_member_list_stays_within_its_byte_bound() {
        let member = |i: usize, name: String| Member {
            person: Person {
                id: AccountId(format!("@u{i}:example.invalid")),
                display_name: name,
                detail: Some(format!("@u{i}:example.invalid")),
            },
            verification: Verification::NotApplicable,
        };
        let mut big: Vec<Member> = (0..MAX_MEMBERS)
            .map(|i| member(i, "x".repeat(64 * 1024)))
            .collect();
        fit_members(&mut big);
        let bytes: usize = big
            .iter()
            .map(|m| 2 * m.person.id.0.len() + m.person.display_name.len())
            .sum();
        assert!(
            !big.is_empty() && bytes <= MAX_MEMBER_BYTES,
            "{}",
            big.len()
        );
        assert!(big.len() + 1 >= MAX_MEMBER_BYTES / (64 * 1024 + 50));
        let mut small: Vec<Member> = (0..MAX_MEMBERS)
            .map(|i| member(i, format!("U {i}")))
            .collect();
        fit_members(&mut small);
        assert_eq!(small.len(), MAX_MEMBERS);
    }

    /// A sync response with many events in one room reads its members once.
    #[tokio::test]
    async fn member_names_are_loaded_once_per_room_while_a_sync_is_taken_in() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let loads = AtomicUsize::new(0);
        let load = || async {
            loads.fetch_add(1, Ordering::SeqCst);
            HashMap::from([("@b:x".to_string(), "Bob".to_string())])
        };
        names_cached(async {
            for _ in 0..100 {
                assert_eq!(remembered("!a:x", load()).await["@b:x"], "Bob");
            }
            remembered("!b:x", load()).await;
        })
        .await;
        assert_eq!(loads.load(Ordering::SeqCst), 2);
        // Outside a sync every call reads the store, so nothing goes stale.
        remembered("!a:x", load()).await;
        remembered("!a:x", load()).await;
        assert_eq!(loads.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn only_text_events_are_edited() {
        use whinchat_protocol::{Attachment, Message, Poll};
        assert!(text_message(&Message::default()));
        let poll = Message {
            poll: Some(Poll::default()),
            ..Message::default()
        };
        let file = Message {
            attachment_info: vec![Attachment::default()],
            ..Message::default()
        };
        let names = Message {
            attachments: vec!["voice.ogg".into()],
            ..Message::default()
        };
        assert!(![poll, file, names].iter().any(text_message));
    }

    fn msg(text: &str, mentions: Vec<(usize, usize, &str)>) -> OutgoingMessage {
        OutgoingMessage {
            format: None,
            text: text.into(),
            reply_to: None,
            mentions: mentions
                .into_iter()
                .map(|(start, len, id)| Mention {
                    start,
                    len,
                    account_or_user_id: AccountId(id.into()),
                })
                .collect(),
        }
    }

    #[test]
    fn mentions_become_unique_user_ids() {
        let m = msg(
            "@bob @bob",
            vec![
                (0, 4, "@bob:example.invalid"),
                (5, 4, "@bob:example.invalid"),
            ],
        );
        assert_eq!(mention_ids(&m).unwrap(), ["@bob:example.invalid"]);
        assert!(mention_ids(&msg("hi", vec![])).unwrap().is_empty());
    }

    #[test]
    fn a_mention_must_lie_inside_the_text_and_name_a_user() {
        // Counted in characters, not bytes.
        assert!(mention_ids(&msg("äö @x", vec![(3, 2, "@x:example.invalid")])).is_ok());
        for m in [
            msg("hi", vec![(0, 0, "@x:example.invalid")]),
            msg("hi", vec![(1, 2, "@x:example.invalid")]),
            msg("hi", vec![(usize::MAX, 2, "@x:example.invalid")]),
            msg("hi", vec![(0, 2, "bob")]),
            msg("hi", vec![(0, 2, "@x")]),
        ] {
            assert_eq!(mention_ids(&m).unwrap_err().kind(), ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn a_text_whose_event_outgrows_the_limit_is_refused_as_too_long() {
        const TOO_LONG: &str = "The message is too long";
        let long = msg(&"x".repeat(MAX_TEXT_BYTES), vec![]);
        // An edit carries the text twice.
        assert_eq!(
            edit_event("$1", &long, false).unwrap_err().message(),
            TOO_LONG
        );
        // Escaping doubles every quote.
        let quotes = msg(&"\"".repeat(MAX_TEXT_BYTES), vec![]);
        assert_eq!(
            message_content(&quotes, false).unwrap_err().message(),
            TOO_LONG
        );
        // A long plain text still goes out, in an encrypted room too.
        assert!(message_content(&long, true).is_ok());
        // Encryption makes the event a third larger.
        let edit = msg(&"x".repeat(24 * 1024), vec![]);
        assert!(edit_event("$1", &edit, false).is_ok());
        assert_eq!(
            edit_event("$1", &edit, true).unwrap_err().message(),
            TOO_LONG
        );
    }
}

/// What the room event says about the file. A recording that carries voice details goes out as a
/// voice message (`m.audio` with the voice marker, the length and the waveform, values 0 to 1);
/// the length and waveform of anything that is not audio are ignored.
fn attachment_info(
    mime: &mime::Mime,
    size: Option<UInt>,
    voice: Option<&whinchat_protocol::VoiceMeta>,
) -> AttachmentInfo {
    match mime.type_() {
        mime::IMAGE => AttachmentInfo::Image(BaseImageInfo {
            size,
            ..Default::default()
        }),
        mime::VIDEO => AttachmentInfo::Video(BaseVideoInfo {
            size,
            ..Default::default()
        }),
        mime::AUDIO => {
            let audio = BaseAudioInfo {
                size,
                ..Default::default()
            };
            match voice {
                Some(v) => AttachmentInfo::Voice(BaseAudioInfo {
                    duration: Some(std::time::Duration::from_millis(u64::from(v.duration_ms))),
                    waveform: Some(
                        v.waveform
                            .iter()
                            .take(whinchat_protocol::MAX_WAVEFORM_VALUES)
                            .map(|b| f32::from(*b) / 255.0)
                            .collect(),
                    ),
                    ..audio
                }),
                None => AttachmentInfo::Audio(audio),
            }
        }
        _ => AttachmentInfo::File(BaseFileInfo { size }),
    }
}

#[cfg(test)]
mod voice_tests {
    use super::*;
    use whinchat_protocol::VoiceMeta;

    fn voice() -> VoiceMeta {
        VoiceMeta {
            duration_ms: 2500,
            waveform: vec![0, 128, 255],
        }
    }

    #[test]
    fn a_recording_goes_out_as_a_voice_message_with_length_and_waveform() {
        let m: mime::Mime = "audio/ogg".parse().unwrap();
        let AttachmentInfo::Voice(i) = attachment_info(&m, Some(UInt::from(10u32)), Some(&voice()))
        else {
            panic!("not a voice message");
        };
        assert_eq!(i.duration, Some(std::time::Duration::from_millis(2500)));
        assert_eq!(i.size, Some(UInt::from(10u32)));
        let w = i.waveform.unwrap();
        assert_eq!(w.len(), 3);
        assert!(w.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!((w[1] - 128.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn audio_without_voice_details_stays_a_plain_audio_file() {
        let m: mime::Mime = "audio/ogg".parse().unwrap();
        assert!(matches!(
            attachment_info(&m, None, None),
            AttachmentInfo::Audio(_)
        ));
    }

    #[test]
    fn voice_details_on_something_else_are_ignored() {
        let m: mime::Mime = "application/pdf".parse().unwrap();
        assert!(matches!(
            attachment_info(&m, None, Some(&voice())),
            AttachmentInfo::File(_)
        ));
    }
}
