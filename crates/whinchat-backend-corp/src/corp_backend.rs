// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`CorpBackend`]: the [`whinchat_protocol::Backend`] of this crate.
//!
//! Each `CorpBackend` owns an [`Instance`]: its profile (the storage folder
//! of its stored sign-in), token caches, other caches, event hub and push
//! channel. Several run side by side in one process, each with one account,
//! and share nothing. [`CorpBackend::new`] is the process-wide default
//! instance (the profile `WHINCHAT_PROFILE` names), which the command line's
//! direct calls into this crate use too; [`CorpBackend::with_profile`] and
//! [`CorpFactory`] make instances of their own.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::{broadcast, watch};
use whinchat_protocol::{
    Account, AccountId, AccountKind, AttachmentChunk, AttachmentId, AttachmentUpload, Backend,
    BackendFactory, BoxFuture, BoxStream, Capabilities, ConnectionState, Conversation,
    ConversationId, ConversationKind, DataSheet, Error, ErrorKind, Event, Mention, Message,
    MessageId, MuteSetting, OutgoingMessage, Person, Presence, PrivacySettings, ReactionAction,
    Result, SecurityInfo, SecurityPolicy, Sender, SignInMethod, SignInPrompt, sanitize_filename,
};
use whinchat_protocol::{Calendar, CalendarEvent, CalendarEventId, CalendarId, TimeRange};

use whinchat_protocol::privacy::feature;

use crate::api::calendar_graph;
use crate::api::chat::{self, ChatInfo, MessageInfo};
use crate::api::client::{HttpError, TeamsClient};
use crate::api::presence::{self, UserPresence};
use crate::auth::spa::BrowserSignIn;
use crate::auth::{self, PendingSignIn};
use crate::config::Config;
use crate::event_hub::{self, EventKind};
use crate::instance::{self, Instance, Scoped};
use crate::security::{Guard, Refusal};
use crate::trouter::{self, ListenOptions};
use crate::unread::{self, UnreadTracker};

/// The sign-in that `begin_sign_in` started and `complete_sign_in` finishes.
enum Pending {
    Device(PendingSignIn),
    Browser(BrowserSignIn),
}

/// The push loop running for an instance (its number), if any: one for a
/// profile, whichever backends are made on it. A loop that ends by itself
/// (its sign-in ended) clears it, if it is still the one noted.
static LISTENING: Scoped<Mutex<Option<u64>>> = Scoped::new(|| Mutex::new(None));

/// The numbers of push loops.
static NEXT_LOOP: Scoped<AtomicU64> = Scoped::new(|| AtomicU64::new(1));

/// The backend for the corporate messaging service.
pub struct CorpBackend {
    instance: Arc<Instance>,
    pending: Mutex<HashMap<u64, Pending>>,
    next_prompt: AtomicU64,
    /// An event stream was asked for: the push loop is wanted whenever a
    /// sign-in exists.
    streaming: AtomicBool,
    stop: Mutex<watch::Sender<bool>>,
    /// The unread events of the one task that counts the pushed messages
    /// (see [`Self::unread_events`]); none until a stream is asked for and
    /// again after a sign-out.
    unread: Mutex<Option<broadcast::Sender<Event>>>,
    /// The traffic ring went to an event stream already (see
    /// [`traffic_stream`]).
    traffic_replayed: AtomicBool,
    /// The whole conversation list of the last first page, for the next pages.
    pages: whinchat_protocol::PageSnapshot,
}

impl Default for CorpBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CorpBackend {
    /// The process-wide default instance: the profile `WHINCHAT_PROFILE`
    /// names (the first account's when unset). All of these share their
    /// state; the command line's direct calls into this crate use it too.
    #[must_use]
    pub fn new() -> Self {
        Self::on(Instance::process())
    }

    /// A backend of its own for `profile` (empty: the first account's): its
    /// stored sign-in, caches and push channel are its own. Fails for a name
    /// that is not a profile name (letters, digits, `-` and `_`, at most
    /// [`instance::MAX_PROFILE_LEN`] long).
    pub fn with_profile(profile: &str) -> Result<Self> {
        let instance = Instance::new(Some(profile))
            .map_err(|e| Error::new(ErrorKind::InvalidInput, e.to_string()))?;
        Ok(Self::on(instance))
    }

    fn on(instance: Arc<Instance>) -> Self {
        Self {
            instance,
            pending: Mutex::new(HashMap::new()),
            next_prompt: AtomicU64::new(1),
            streaming: AtomicBool::new(false),
            stop: Mutex::new(watch::channel(false).0),
            unread: Mutex::new(None),
            traffic_replayed: AtomicBool::new(false),
            pages: whinchat_protocol::PageSnapshot::default(),
        }
    }

    /// Sets the language of this backend's texts from a tag such as `de`,
    /// `de-DE` or `en_GB` (English when it has no texts). The language is the
    /// backend's own: another backend in the process keeps its.
    pub fn set_language(&self, tag: &str) {
        self.instance.run(|| crate::i18n::install(tag));
    }

    /// The language tag set with [`Self::set_language`] (empty: English).
    #[must_use]
    pub fn language(&self) -> String {
        self.instance.run(crate::i18n::locale)
    }

    /// Reads the organization policy file again for this backend and returns
    /// whether anything is managed. Each backend keeps a snapshot of its own,
    /// taken on first use ([`crate::policy`]).
    pub fn reload_policy(&self) -> bool {
        !self.instance.run(crate::policy::reload).policy.is_empty()
    }

    /// The instance's network rules and records (policy, privacy settings,
    /// data sheet, traffic log).
    fn guard(&self) -> Guard {
        self.instance.run(Guard::current)
    }

    /// The folder an `AttachmentSource::Path` of `send_attachment` must lie
    /// in (made if missing, owner-only): the interface copies the file here
    /// first. See [`crate::attachments`].
    pub fn staging_dir(&self) -> Result<std::path::PathBuf> {
        self.instance.run(crate::attachments::staging_dir)
    }

    /// The instance this backend owns (tests).
    #[cfg(test)]
    pub(crate) fn instance(&self) -> &Arc<Instance> {
        &self.instance
    }

    /// `future`, run with this backend's instance as the current one.
    pub(crate) fn scoped<'a, T: Send + 'a>(
        &self,
        future: impl Future<Output = T> + Send + 'a,
    ) -> BoxFuture<'a, T> {
        Box::pin(instance::scope(self.instance.clone(), future))
    }

    /// What the stored Graph token allows for calendars.
    fn calendar_access(&self) -> calendar_graph::Access {
        self.instance.run(|| {
            Config::shared()
                .ok()
                .and_then(|c| c.get_graph_token())
                .map_or(calendar_graph::Access::None, |t| {
                    calendar_graph::access_of_token(&t.token)
                })
        })
    }

    /// The signed-in client for a calendar call, when the feature is on.
    /// Runs in the instance's scope.
    async fn calendar_client(account: &AccountId, sync: bool) -> Result<TeamsClient> {
        Self::holds(account)?;
        let key = if sync {
            feature::CALENDAR_SYNC
        } else {
            feature::CALENDAR
        };
        if !Guard::current().feature_allowed(key) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "The calendar is switched off in the privacy settings",
            ));
        }
        client().await
    }

    /// Fails with `NotFound` unless `account` is the one this instance
    /// holds (its stored sign-in's identity, also after the tokens ended).
    /// Runs in the instance's scope.
    pub(crate) fn holds(account: &AccountId) -> Result<()> {
        let config = Config::shared().map_err(|e| map_error(&e))?;
        let held = config.self_mri().into_iter().chain(config.object_id());
        if held.into_iter().any(|h| h.eq_ignore_ascii_case(&account.0)) {
            return Ok(());
        }
        Err(Error::new(
            ErrorKind::NotFound,
            "This backend does not hold that account",
        ))
    }
}

/// Makes [`CorpBackend`]s, one per profile.
#[derive(Debug, Default, Clone, Copy)]
pub struct CorpFactory;

impl BackendFactory for CorpFactory {
    fn id(&self) -> &'static str {
        "corp"
    }

    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(CorpBackend::with_profile(profile)?))
    }

    fn remove_profile(&self, profile: &str) -> Result<()> {
        if !instance::valid_profile_name(profile) {
            return Err(Error::new(ErrorKind::InvalidInput, "Not a profile name"));
        }
        crate::config::remove_profile(profile).map_err(|e| map_error(&e))
    }

    fn profiles(&self) -> Vec<String> {
        crate::config::existing_profiles()
    }
}

impl Drop for CorpBackend {
    fn drop(&mut self) {
        // Ends the push channel and with it the event streams.
        let _ = self.stop_sender().send(true);
        // The instance's values go with the instance (see
        // `crate::instance`), but another holder of it (a second backend of
        // the profile) may keep it alive: what it holds of the account goes
        // now: its tokens, the kept config (with its tokens), the names and
        // rosters. (The default instance serves the whole process and is
        // left as it is.)
        if !self.instance.is_default() {
            self.instance.run(|| {
                auth::oauth::forget_session_tokens();
                crate::config::invalidate_cache();
                crate::api::messages::forget_names();
            });
        }
    }
}

/// An error for people: classified, and without anything secret in it.
pub(crate) fn map_error(e: &anyhow::Error) -> Error {
    // A connection the account's security policy, its privacy settings or the
    // data sheet refused (also when reqwest wrapped the refusal).
    let refusal = e.chain().find_map(|c| c.downcast_ref::<Refusal>());
    let kind = if let Some(r) = refusal {
        r.error_kind()
    } else if let Some(h) = e.downcast_ref::<HttpError>() {
        match h.status {
            401 => ErrorKind::SessionExpired,
            403 => ErrorKind::PermissionDenied,
            404 => ErrorKind::NotFound,
            429 => ErrorKind::RateLimited,
            // (413: too large; 507: no room left at the service, which
            // trying again does not change.)
            400 | 413 | 422 => ErrorKind::InvalidInput,
            507 => ErrorKind::Service,
            // A stale `If-Match` (calendar events).
            412 => ErrorKind::Conflict,
            500..=599 => ErrorKind::Network,
            _ => ErrorKind::Service,
        }
    } else if e.is::<calendar_graph::ScopeMissing>() {
        ErrorKind::PermissionDenied
    } else if e.is::<calendar_graph::InvalidRange>()
        || e.is::<calendar_graph::TooManyEvents>()
        || e.is::<calendar_graph::BadEvent>()
    {
        ErrorKind::InvalidInput
    } else if e
        .chain()
        .any(<dyn std::error::Error + 'static>::is::<serde_json::Error>)
    {
        // An answer that arrived but is not what the service sends (reqwest wraps the parse
        // error of `json()`): not the connection's fault, trying again does not change it.
        ErrorKind::Service
    } else if e
        .chain()
        .any(<dyn std::error::Error + 'static>::is::<reqwest::Error>)
    {
        ErrorKind::Network
    } else {
        ErrorKind::Service
    };
    // Only the status line of an HTTP error: its body and address can hold
    // identifiers and are not for display.
    let text = match (refusal, e.downcast_ref::<HttpError>()) {
        (Some(r), _) => r.to_string(),
        (None, Some(h)) => format!("The service answered with HTTP status {}", h.status),
        (None, None) => crate::redact::scrub_secrets(&format!("{e:#}")),
    };
    Error::new(kind, text)
}

pub(crate) fn not_signed_in() -> Error {
    Error::new(ErrorKind::NotSignedIn, "No account is signed in")
}

/// A client with fresh tokens, or `NotSignedIn`.
pub(crate) async fn client() -> Result<TeamsClient> {
    if !auth::has_credentials() {
        return Err(not_signed_in());
    }
    TeamsClient::new().await.map_err(|e| map_error(&e))
}

pub(crate) fn iso_to_ms(s: &str) -> Option<i64> {
    s.parse::<jiff::Timestamp>()
        .ok()
        .map(jiff::Timestamp::as_millisecond)
}

pub(crate) fn is_me(mri: &str, me: Option<&str>) -> bool {
    !mri.is_empty() && me.is_some_and(|m| m.eq_ignore_ascii_case(mri))
}

/// Who sent something. `name` (a message's `imdisplayname`) is what the
/// sender's client put there, so a person's name from the directory wins;
/// bots keep theirs (one bot speaks as several apps).
pub(crate) fn sender_of(name: &str, mri: &str) -> Sender {
    let known = (!mri.is_empty() && !mri.starts_with("28:"))
        .then(|| chat::known_person_name(mri).or_else(|| crate::api::messages::cached_name(mri)))
        .flatten();
    Sender {
        id: (!mri.is_empty()).then(|| AccountId(mri.to_string())),
        name: crate::call_hint::clean_name(known.as_deref().unwrap_or(name)),
    }
}

fn conversation_from(c: ChatInfo, unread: u32) -> Conversation {
    let kind = if c.id == "48:notes" {
        ConversationKind::Notes
    } else if c.is_group {
        ConversationKind::Group
    } else {
        ConversationKind::Direct
    };
    Conversation {
        id: ConversationId(c.id),
        title: c.name,
        kind,
        last_activity_ms: (c.activity_ms > 0).then_some(c.activity_ms),
        preview: c.last_message_preview,
        muted: c.muted,
        unread,
    }
}

/// How many chats at most get their messages read to count the unread
/// ones; the other unread chats show 1 (the list only says "unread").
const COUNTED_CHATS: usize = 12;
/// How many of a chat's latest messages are read for that.
const COUNTED_MESSAGES: usize = 30;

/// The unread count of each unread chat in `chats`: the messages of others
/// after the read horizon ([`unread::count_after`]), for the first
/// [`COUNTED_CHATS`] of them; 1 for the rest (and when the messages can't
/// be read).
async fn unread_counts(
    client: &TeamsClient,
    chats: &[ChatInfo],
    tracker: &UnreadTracker,
) -> HashMap<String, u32> {
    let me = client.self_mri();
    // (What `mark_read` read without telling the server counts as read: a
    // chat with nothing newer is not unread, one with newer messages counts
    // only those.)
    let read_here = |c: &ChatInfo| tracker.read_until_of(&c.id);
    let unread: Vec<&ChatInfo> = chats
        .iter()
        .filter(|c| c.unread && read_here(c).is_none_or(|t| c.activity_ms > t))
        .collect();
    let counted = futures::future::join_all(unread.iter().take(COUNTED_CHATS).map(|c| async {
        let list = chat::read_messages_data(client, &c.id, COUNTED_MESSAGES)
            .await
            .ok()?;
        let list: Vec<(String, Option<i64>)> = list
            .into_iter()
            .map(|m| (m.sender_mri, iso_to_ms(&m.timestamp)))
            .collect();
        let horizon = c.horizon_ms.max(read_here(c).unwrap_or(0));
        Some(unread::count_after(&list, horizon, me.as_deref()))
    }))
    .await;
    unread
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.clone(), counted.get(i).copied().flatten().unwrap_or(1)))
        .collect()
}

fn message_from(conversation: &ConversationId, m: MessageInfo, me: Option<&str>) -> Message {
    Message {
        id: MessageId(m.id),
        conversation: conversation.clone(),
        from_me: is_me(&m.sender_mri, me),
        sender: sender_of(&m.sender, &m.sender_mri),
        text: crate::rich_out::display_text(&m.html, &m.content),
        sent_at_ms: iso_to_ms(&m.timestamp),
        attachments: m.files.iter().map(|n| sanitize_filename(n)).collect(),
        attachment_info: crate::attachments::infos(&m.file_records),
        reactions: m.actions.reactions,
        edited: m.actions.edited,
        reply_to: m.actions.reply_to,
        mentions: m.actions.mentions,
        mentions_me: m.actions.mentions_me,
        ..Default::default()
    }
}

/// The time of the newest message of `conversation` as the service gives it,
/// else now: what a conversation was read up to, when the server is not told.
/// shortcut: only text messages are looked at, so a card newer than the last
/// text counts as unread again; the chat list would need to be asked for it.
async fn latest_message_ms(conversation: &str) -> i64 {
    let latest = async {
        let client = client().await.ok()?;
        let list = chat::read_messages_data(&client, conversation, 1)
            .await
            .ok()?;
        list.iter().filter_map(|m| iso_to_ms(&m.timestamp)).max()
    };
    latest
        .await
        .unwrap_or_else(|| jiff::Timestamp::now().as_millisecond())
}

/// The conversation id of the notes chat.
const NOTES_ID: &str = "48:notes";

fn presence_from(availability: &str) -> Presence {
    match availability {
        "Available" | "AvailableIdle" => Presence::Available,
        "Busy" | "BusyIdle" => Presence::Busy,
        "DoNotDisturb" => Presence::DoNotDisturb,
        "Away" => Presence::Away,
        "BeRightBack" => Presence::BeRightBack,
        "Offline" => Presence::Offline,
        _ => Presence::Unknown,
    }
}

fn presence_name(p: Presence) -> Result<&'static str> {
    Ok(match p {
        Presence::Available => "Available",
        Presence::Busy => "Busy",
        Presence::DoNotDisturb => "DoNotDisturb",
        Presence::Away => "Away",
        Presence::BeRightBack => "BeRightBack",
        Presence::Offline => "Offline",
        _ => {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "This availability cannot be set",
            ));
        }
    })
}

/// Events from one pushed event of the hub (an event can hold several).
pub(crate) fn events_from(e: &event_hub::Event, me: Option<&str>, personal: bool) -> Vec<Event> {
    match e.kind {
        EventKind::Connected => vec![Event::Connection(ConnectionState::Connected)],
        EventKind::Disconnected => vec![Event::Connection(ConnectionState::Reconnecting)],
        EventKind::Chat => event_hub::message_events(&e.json)
            .into_iter()
            .map(|p| {
                let conversation = ConversationId(p.conversation_id);
                let mentions = crate::teams_mentions::locate(&p.text, &p.mention_marks);
                Event::Message(Message {
                    id: MessageId(p.message_id),
                    conversation,
                    from_me: is_me(&p.sender_mri, me),
                    sender: sender_of(&p.sender_name, &p.sender_mri),
                    text: p.text,
                    sent_at_ms: iso_to_ms(&p.time),
                    attachments: p.files.iter().map(|f| sanitize_filename(&f.name)).collect(),
                    attachment_info: crate::attachments::infos(&p.files),
                    reply_to: p.quote.as_ref().map(crate::trait_actions::reply_of),
                    mentions,
                    mentions_me: p.mentions.iter().any(|x| is_me(x, me)),
                    ..Default::default()
                })
            })
            .chain(
                event_hub::typing_events(&e.json)
                    .into_iter()
                    .filter(|t| !is_me(&t.sender_mri, me))
                    .map(|t| Event::Typing {
                        conversation: ConversationId(t.conversation_id),
                        sender: sender_of(&t.sender_name, &t.sender_mri),
                        active: !t.stopped,
                    }),
            )
            // Edits, deletions and reactions (`crate::trait_actions`).
            .chain(crate::trait_actions::change_events(&e.json, me))
            // Calls in the chat (a hint only: this program takes no part in Teams calls).
            .chain(
                crate::call_hint::notices(&e.json, me)
                    .into_iter()
                    .map(|n| Event::Call(whinchat_protocol::CallEvent::Notice(n))),
            )
            .collect(),
        EventKind::Presence => presence::parse_push(&e.json, personal)
            .into_iter()
            .map(|p: UserPresence| Event::Presence {
                // (The account's own id as `accounts` gives it, whatever the
                // case the push spells it in.)
                account: AccountId(match me {
                    Some(m) if is_me(&p.mri, me) => m.to_string(),
                    _ => p.mri,
                }),
                presence: presence_from(&p.availability),
            })
            .collect(),
        _ => Vec::new(),
    }
}

impl CorpBackend {
    /// The signed-in account, if any.
    async fn active_account(&self) -> Result<Option<Account>> {
        if !auth::has_credentials() {
            return Ok(None);
        }
        let client = client().await?;
        let info = crate::api::me::whoami_data(&client)
            .await
            .map_err(|e| map_error(&e))?;
        Ok(Some(Account {
            // The MRI, as message senders and presence events name people.
            id: AccountId(client.self_mri().unwrap_or(info.id)),
            display_name: info.display_name,
            kind: if client.is_personal() {
                AccountKind::Personal
            } else {
                AccountKind::Work
            },
            active: true,
        }))
    }

    fn take_pending(&self, id: u64) -> Option<Pending> {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id)
    }

    fn stop_sender(&self) -> std::sync::MutexGuard<'_, watch::Sender<bool>> {
        self.stop.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// End the push channel of the account signed out: a sign-in after it
    /// starts a new one (the old one would keep delivering the old
    /// account's events).
    fn stop_listening(&self) {
        let mut stop = self.stop_sender();
        let _ = stop.send(true);
        *stop = watch::channel(false).0;
        drop(stop);
        // (The counting task ends with the old stop signal.)
        *self.unread.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.instance.run(UnreadTracker::current).forget_read();
        *self
            .instance
            .run(|| &*LISTENING)
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        self.streaming.store(false, Ordering::SeqCst);
    }

    /// The unread events of this backend's pushed messages. Each pushed
    /// message must count once, however many event streams are open (every
    /// `events` call makes one), so one task per sign-in evaluates the
    /// pushes against the instance's tracker and the streams only pass its
    /// events on.
    fn unread_events(&self, me: Option<String>) -> broadcast::Receiver<Event> {
        let mut slot = self.unread.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(tx) = &*slot {
            return tx.subscribe();
        }
        let (tx, out) = broadcast::channel(256);
        *slot = Some(tx.clone());
        drop(slot);
        let (mut hub, mut stop) = (event_hub::subscribe(), self.stop_sender().subscribe());
        let tracker = UnreadTracker::current();
        instance::spawn(async move {
            loop {
                tokio::select! {
                    r = hub.recv() => match r {
                        Ok(raw) if matches!(raw.kind, EventKind::Chat) => {
                            for e in unread::events_from_push(&raw.json, me.as_deref(), &tracker) {
                                // (No stream open: nobody to tell.)
                                let _ = tx.send(e);
                            }
                        }
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => return,
                    },
                    _ = stop.wait_for(|s| *s) => return,
                }
            }
        });
        out
    }

    /// Hands `event` to the open event streams, if there are any.
    fn tell_unread(&self, event: Event) {
        if let Some(tx) = &*self.unread.lock().unwrap_or_else(PoisonError::into_inner) {
            let _ = tx.send(event);
        }
    }

    /// Starts the push loop unless one runs. It ends by itself when its
    /// sign-in does ([`trouter::listen`]), and then a later
    /// [`Self::restart_after_sign_in`] can start the next.
    fn start_listening(&self) {
        let listening: &'static Mutex<Option<u64>> = self.instance.run(|| &*LISTENING);
        let mut running = listening.lock().unwrap_or_else(PoisonError::into_inner);
        if running.is_some() {
            return;
        }
        let id = self
            .instance
            .run(|| NEXT_LOOP.fetch_add(1, Ordering::Relaxed));
        *running = Some(id);
        drop(running);
        let stop = self.stop_sender().subscribe();
        instance::spawn(async move {
            let shutdown = move || {
                let mut stop = stop.clone();
                async move {
                    while !*stop.borrow() {
                        if stop.changed().await.is_err() {
                            break;
                        }
                    }
                }
            };
            if let Err(e) = trouter::listen(ListenOptions::CHAT_ONLY, shutdown).await {
                tracing::warn!(
                    "push channel ended: {}",
                    crate::redact::scrub_secrets(&format!("{e:#}"))
                );
            }
            // (Only this loop's own mark: a newer loop's stays.)
            let mut running = listening.lock().unwrap_or_else(PoisonError::into_inner);
            if *running == Some(id) {
                *running = None;
            }
        });
    }

    /// Whether a push loop runs for this backend.
    #[cfg(test)]
    pub(crate) fn push_loop_running(&self) -> bool {
        self.instance
            .run(|| &*LISTENING)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// A sign-in finished: an event stream that was opened before gets its
    /// push loop again if the earlier one ended with the earlier sign-in.
    pub(crate) fn restart_after_sign_in(&self) {
        if self.streaming.load(Ordering::SeqCst) {
            self.start_listening();
        }
    }
}

impl Backend for CorpBackend {
    fn id(&self) -> &'static str {
        "corp"
    }

    fn capabilities(&self) -> Capabilities {
        // What the backend does through this trait: chat, attachments by
        // name, read markers (sent unless the person turned them off),
        // typing (received only: no call of the trait sends it), presence
        // and link previews (Microsoft's preview service). The crate has
        // calendar, call and reaction code that the trait doesn't offer.
        // Message actions (see `crate::trait_actions`): quotes and mentions
        // on send, people search, and edit, delete and reactions unless the
        // person switched them off (then they fail closed and the interface
        // hides them).
        let guard = self.guard();
        // The calendar is offered as far as the Graph token says it may be
        // (see `calendar_graph`); without a token it is not.
        // Every switch of the data sheet that is off hides its function.
        let access = self.calendar_access();
        let calendar = guard.feature_allowed(feature::CALENDAR);
        let files = guard.feature_allowed(feature::ATTACHMENTS);
        Capabilities {
            calendar: calendar && access.can_read(),
            calendar_read: calendar && access.can_read(),
            calendar_write: calendar && access.can_write(),
            calls: false,
            reactions: guard.feature_allowed(feature::REACTIONS),
            attachments: files,
            max_attachment_bytes: if files {
                crate::attachments::MAX_SEND_BYTES
            } else {
                0
            },
            conversation_paging: true,
            conversation_search: true,
            // The switch itself: with it off, read markers stay here.
            read_receipts: true,
            typing_indicator: false,
            presence: guard.feature_allowed(feature::PRESENCE),
            link_previews: guard.feature_allowed(feature::LINK_PREVIEWS),
            replies: true,
            mentions: true,
            people_search: true,
            edit_messages: guard.feature_allowed(feature::EDIT),
            delete_messages: guard.feature_allowed(feature::EDIT),
            // The chat property `alerts`; "marked as unread" stays local (its service form is
            // a per-message bookmark, not a flag of the chat).
            mute_chats: true,
            password_sign_in: false,
            device_verification: false,
            key_backup: false,
            rich_text: whinchat_protocol::RichText::all(),
            ..Capabilities::default()
        }
    }

    fn data_sheet(&self) -> DataSheet {
        self.guard().sheet().clone()
    }

    fn security<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>> {
        // (Every conversation travels over the same connections.) The
        // handshakes are read from the hosts that carry messages: the chat
        // service, and the push socket once one was opened.
        self.scoped(async move {
            Self::holds(account)?;
            if !auth::has_credentials() {
                return Err(not_signed_in());
            }
            let client = TeamsClient::from_stored().map_err(|e| map_error(&e))?;
            let chat = url::Url::parse(&client.chat_service_url())
                .ok()
                .and_then(|u| Some((u.host_str()?.to_string(), u.port_or_known_default()?)))
                .ok_or_else(|| Error::new(ErrorKind::Service, "No chat service address"))?;
            let guard = Guard::current();
            let hosts: Vec<(String, u16)> =
                std::iter::once(chat).chain(guard.socket_host()).collect();
            guard
                .security_info(&hosts)
                .await
                .map_err(|e| Error::new(ErrorKind::Network, crate::redact::scrub_secrets(&e)))
        })
    }

    fn set_security_policy<'a>(
        &'a self,
        account: &'a AccountId,
        policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>> {
        // (The policy decides every new connection. A change makes the
        // shared clients start new ones and the push socket reconnect, see
        // [`Guard::set_policy`]; a client someone still holds keeps its old
        // connections until it is dropped.)
        self.scoped(async move {
            Self::holds(account)?;
            Guard::current().set_policy(*policy);
            Ok(())
        })
    }

    fn set_privacy<'a>(
        &'a self,
        account: &'a AccountId,
        settings: &'a PrivacySettings,
    ) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            Self::holds(account)?;
            Guard::current().set_privacy(settings.clone());
            Ok(())
        })
    }

    fn mark_read<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            Self::holds(account)?;
            // The read marker is what other people see as a read receipt, so
            // it is not sent when the person turned receipts off; the count
            // here drops either way, and stays down when the list is read
            // again (the server's read position did not move).
            if Guard::current().sends_read_receipts() {
                let client = client().await?;
                crate::api::messages::mark_chat_read_to_latest(&client, &conversation.0)
                    .await
                    .map_err(|e| map_error(&e))?;
            } else {
                let until = latest_message_ms(&conversation.0).await;
                UnreadTracker::current().read_until(&conversation.0, until);
            }
            UnreadTracker::current().clear(&conversation.0);
            // (The server's own push of the moved horizon finds the count
            // cleared already and says nothing.)
            self.tell_unread(Event::Unread {
                conversation: conversation.clone(),
                count: 0,
            });
            Ok(())
        })
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
        self.scoped(async move { Ok(self.active_account().await?.into_iter().collect()) })
    }

    fn begin_sign_in(
        &self,
        method: SignInMethod,
        kind: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>> {
        self.scoped(async move {
            let id = self.next_prompt.fetch_add(1, Ordering::Relaxed);
            let personal = kind == AccountKind::Personal;
            let (prompt, pending) = match method {
                SignInMethod::DeviceCode => {
                    let p = if personal {
                        auth::begin_personal_sign_in().await
                    } else {
                        auth::begin_sign_in().await
                    }
                    .map_err(|e| map_sign_in_error(&e))?;
                    let prompt = SignInPrompt {
                        id,
                        method,
                        url: p.verification_uri().to_string(),
                        user_code: Some(p.user_code().to_string()),
                        expires_in_secs: p.expires_in_secs(),
                        needs_response: false,
                        hint: String::new(),
                    };
                    (prompt, Pending::Device(p))
                }
                SignInMethod::Browser => {
                    let b = if personal {
                        BrowserSignIn::personal(None, false)
                    } else {
                        BrowserSignIn::new(None, false)
                    };
                    let prompt = SignInPrompt {
                        id,
                        method,
                        url: b.url.clone(),
                        user_code: None,
                        expires_in_secs: None,
                        needs_response: true,
                        hint: String::new(),
                    };
                    (prompt, Pending::Browser(b))
                }
                _ => {
                    return Err(Error::new(
                        ErrorKind::Unsupported,
                        "This sign-in method is not supported",
                    ));
                }
            };
            self.pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(id, pending);
            Ok(prompt)
        })
    }

    fn complete_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>> {
        self.scoped(async move {
            let pending = self.take_pending(prompt.id).ok_or_else(|| {
                Error::new(ErrorKind::InvalidInput, "This sign-in is not pending")
            })?;
            match pending {
                Pending::Device(p) => {
                    auth::finish_sign_in(p)
                        .await
                        .map_err(|e| map_sign_in_error(&e))?;
                }
                Pending::Browser(b) => {
                    let address = response.ok_or_else(|| {
                        Error::new(
                            ErrorKind::InvalidInput,
                            "The address the browser ended on is needed",
                        )
                    })?;
                    let code = b.code_from(address).map_err(|e| map_sign_in_error(&e))?;
                    auth::finish_browser_sign_in(&b, &code)
                        .await
                        .map_err(|e| map_sign_in_error(&e))?;
                }
            }
            self.restart_after_sign_in();
            self.active_account().await?.ok_or_else(not_signed_in)
        })
    }

    fn sign_out<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            Self::holds(account)?;
            self.stop_listening();
            self.pages.clear();
            auth::sign_out().map_err(|e| map_error(&e))
        })
    }

    fn conversations<'a>(
        &'a self,
        account: &'a AccountId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        self.scoped(async move {
            Self::holds(account)?;
            let client = client().await?;
            let me = crate::api::me::whoami_data(&client)
                .await
                .map_or_default(|i| i.display_name);
            let chats = chat::list_chats_data(&client, limit)
                .await
                .map_err(|e| map_error(&e))?;
            let chats = chat::listed_chats(chats, &me);
            let counts = unread_counts(&client, &chats, &UnreadTracker::current()).await;
            let mut list: Vec<Conversation> = chats
                .into_iter()
                .map(|c| {
                    let n = counts.get(&c.id).copied().unwrap_or(0);
                    conversation_from(c, n)
                })
                .collect();
            // Channels of the teams the account belongs to (work accounts).
            if !client.is_personal()
                && let Ok(teams) = crate::api::teams::list_teams_data(&client).await
            {
                for t in teams {
                    for c in t.channels {
                        list.push(Conversation {
                            id: ConversationId(c.id),
                            title: format!("{} / {}", t.name, c.name),
                            kind: ConversationKind::Channel,
                            last_activity_ms: None,
                            preview: None,
                            muted: false,
                            unread: 0,
                        });
                    }
                }
            }
            // The notes chat (messages to yourself) exists for every account but
            // may be missing from the list.
            if !list.iter().any(|c| c.id.0 == NOTES_ID) {
                list.push(Conversation {
                    id: ConversationId(NOTES_ID.to_string()),
                    title: String::new(),
                    kind: ConversationKind::Notes,
                    last_activity_ms: None,
                    preview: None,
                    muted: false,
                    unread: 0,
                });
            }
            UnreadTracker::current().replace_all(
                list.iter()
                    .map(|c| (c.id.0.clone(), c.unread))
                    .collect::<Vec<_>>(),
            );
            Ok(list)
        })
    }

    fn conversations_page<'a>(
        &'a self,
        account: &'a AccountId,
        cursor: Option<&'a str>,
        limit: usize,
    ) -> BoxFuture<'a, Result<whinchat_protocol::ConversationPage>> {
        self.scoped(async move {
            whinchat_protocol::paging::check_cursor(cursor)?;
            Self::holds(account)?;
            // The chat service hands out the whole list already (its older time slices are
            // read and kept for ten minutes, see `list_chats_data`): the next pages are cut
            // from the list of the first one and cost no request.
            let all = if let Some(all) = self.pages.kept(account, cursor) {
                all
            } else {
                let all = self
                    .conversations(account, whinchat_protocol::MAX_PAGE)
                    .await?;
                self.pages.keep(account, &all);
                all
            };
            whinchat_protocol::page_of(all, cursor, limit)
        })
    }

    fn search_conversations<'a>(
        &'a self,
        account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        self.scoped(async move {
            let all = self
                .conversations(account, whinchat_protocol::MAX_PAGE)
                .await?;
            Ok(whinchat_protocol::search_titles(all, query, limit))
        })
    }

    fn messages<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        self.scoped(async move {
            Self::holds(account)?;
            let client = client().await?;
            let me = client.self_mri();
            let list = chat::read_messages_data(&client, &conversation.0, limit)
                .await
                .map_err(|e| map_error(&e))?;
            Ok(list
                .into_iter()
                .map(|m| message_from(conversation, m, me.as_deref()))
                .collect())
        })
    }

    fn send_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            if text.trim().is_empty() {
                return Err(Error::new(ErrorKind::InvalidInput, "The message is empty"));
            }
            Self::holds(account)?;
            let client = client().await?;
            chat::send_message_with_client(&client, &conversation.0, text)
                .await
                .map_err(|e| map_error(&e))
        })
    }

    fn send_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        upload: &'a AttachmentUpload,
    ) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            Self::holds(account)?;
            let client = client().await?;
            crate::attachments::send(&client, &self.guard(), &conversation.0, upload).await
        })
    }

    fn fetch_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        self.scoped(async move {
            Self::holds(account)?;
            let client = client().await?;
            crate::attachments::fetch(&client, &self.guard(), attachment, max_bytes).await
        })
    }

    fn fetch_thumbnail<'a>(
        &'a self,
        account: &'a AccountId,
        _conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        self.scoped(async move {
            Self::holds(account)?;
            let client = client().await?;
            crate::attachments::fetch_thumbnail(&client, &self.guard(), attachment, max_bytes).await
        })
    }

    fn presence<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        self.scoped(async move {
            Self::holds(account)?;
            // (Switched off: the presence service is not asked.)
            if !Guard::current().feature_allowed(feature::PRESENCE) {
                return Ok(Presence::Unknown);
            }
            let client = client().await?;
            let mri = client.self_mri().ok_or_else(not_signed_in)?;
            let list = presence::get_presences(client.http(), &[mri])
                .await
                .map_err(|e| map_error(&e))?;
            Ok(list
                .first()
                .map_or(Presence::Unknown, |p| presence_from(&p.availability)))
        })
    }

    fn set_presence<'a>(
        &'a self,
        account: &'a AccountId,
        presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            let name = presence.map(presence_name).transpose()?;
            Self::holds(account)?;
            if !Guard::current().feature_allowed(feature::PRESENCE) {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "Presence is switched off",
                ));
            }
            let client = client().await?;
            presence::force_availability(client.http(), name)
                .await
                .map_err(|e| map_error(&e))
        })
    }

    fn send_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        self.act_send_with(account, conversation, message)
    }

    fn edit_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        text: &'a str,
        mentions: &'a [Mention],
    ) -> BoxFuture<'a, Result<()>> {
        self.act_edit(account, conversation, message, text, mentions)
    }

    fn edit_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        edit: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        self.act_edit_with(account, conversation, message, edit)
    }

    fn delete_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        self.act_delete(account, conversation, message)
    }

    fn react<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        emoji: &'a str,
        action: ReactionAction,
    ) -> BoxFuture<'a, Result<()>> {
        self.act_react(account, conversation, message, emoji, action)
    }

    fn set_muted<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        mute: MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        self.act_set_muted(account, conversation, mute)
    }

    fn search_people<'a>(
        &'a self,
        account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Person>>> {
        self.act_search_people(account, query, limit)
    }

    fn list_calendars<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<Calendar>>> {
        self.scoped(async move {
            let client = Self::calendar_client(account, false).await?;
            calendar_graph::calendars(&client)
                .await
                .map_err(|e| map_error(&e))
        })
    }

    fn list_events<'a>(
        &'a self,
        account: &'a AccountId,
        range: TimeRange,
    ) -> BoxFuture<'a, Result<Vec<CalendarEvent>>> {
        self.scoped(async move {
            let client = Self::calendar_client(account, false).await?;
            calendar_graph::events(&client, range)
                .await
                .map_err(|e| map_error(&e))
        })
    }

    fn create_event<'a>(
        &'a self,
        account: &'a AccountId,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        self.scoped(async move {
            let client = Self::calendar_client(account, event.origin_marker.is_some()).await?;
            calendar_graph::create(&client, event)
                .await
                .map_err(|e| map_error(&e))
        })
    }

    fn update_event<'a>(
        &'a self,
        account: &'a AccountId,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        self.scoped(async move {
            let client = Self::calendar_client(account, event.origin_marker.is_some()).await?;
            calendar_graph::update(&client, event)
                .await
                .map_err(|e| map_error(&e))
        })
    }

    fn delete_event<'a>(
        &'a self,
        account: &'a AccountId,
        _calendar: &'a CalendarId,
        event: &'a CalendarEventId,
        etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            // (A delete may remove a mirrored block; it needs the same switch.)
            let client = Self::calendar_client(account, false).await?;
            calendar_graph::delete(&client, event, etag)
                .await
                .map_err(|e| map_error(&e))
        })
    }

    fn events<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
        self.scoped(async move {
            Self::holds(account)?;
            let client = client().await?;
            let me = client.self_mri();
            let personal = client.is_personal();
            let rx = event_hub::subscribe();
            let stop = self.stop_sender().subscribe();
            let unread = self.unread_events(me.clone());
            let traffic = traffic_stream(
                &Guard::current(),
                self.stop_sender().subscribe(),
                !self.traffic_replayed.swap(true, Ordering::SeqCst),
            );
            self.streaming.store(true, Ordering::SeqCst);
            self.start_listening();
            // (the stream is polled by its reader's task: it runs in this
            // backend's instance too)
            let events = event_stream(rx, unread, stop, me, personal);
            let merged: BoxStream<'static, Event> =
                Box::pin(futures::stream::select(events, traffic));
            let stream: BoxStream<'static, Event> =
                Box::pin(instance::scope(self.instance.clone(), merged));
            Ok(stream)
        })
    }
}

/// The outgoing connections logged so far (only when `replay`: the first
/// stream of a backend, so a later `events` call doesn't hand an interface
/// that kept the records the same ones again), then the ones that follow, as
/// events; ends on the stop signal like [`event_stream`].
fn traffic_stream(
    guard: &Guard,
    stop: watch::Receiver<bool>,
    replay: bool,
) -> BoxStream<'static, Event> {
    use futures::StreamExt;
    let (recent, rx) = guard.traffic().subscribe();
    let live = futures::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(r) => return Some((Event::Traffic(r), rx)),
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    let mut stop = stop;
    let stopped = async move {
        let _ = stop.wait_for(|s| *s).await;
    };
    Box::pin(
        futures::stream::iter(
            recent
                .into_iter()
                .filter(move |_| replay)
                .map(Event::Traffic),
        )
        .chain(live)
        .take_until(stopped),
    )
}

/// The backend's events from the hub's, and the unread events `unread`
/// brings (computed once per backend, not here: each stream would count
/// every message again). The hub outlives the backend, so the stream ends on
/// the stop signal (sign-out or drop) instead.
fn event_stream(
    rx: broadcast::Receiver<event_hub::Event>,
    unread: broadcast::Receiver<Event>,
    stop: watch::Receiver<bool>,
    me: Option<String>,
    personal: bool,
) -> BoxStream<'static, Event> {
    Box::pin(futures::stream::unfold(
        (rx, unread, VecDeque::<Event>::new(), me, stop),
        move |(mut rx, mut unread, mut queue, me, mut stop)| async move {
            loop {
                if let Some(e) = queue.pop_front() {
                    return Some((e, (rx, unread, queue, me, stop)));
                }
                tokio::select! {
                    r = rx.recv() => match r {
                        Ok(raw) => queue.extend(events_from(&raw, me.as_deref(), personal)),
                        // Events were lost (this reader fell behind): as after
                        // a dropped connection, the interface reads again.
                        Err(broadcast::error::RecvError::Lagged(_)) => queue.extend([
                            Event::Connection(ConnectionState::Reconnecting),
                            Event::Connection(ConnectionState::Connected),
                        ]),
                        Err(broadcast::error::RecvError::Closed) => return None,
                    },
                    r = unread.recv() => match r {
                        Ok(e) => queue.push_back(e),
                        // (The counts are absolute: the next one makes up.)
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => return None,
                    },
                    _ = stop.wait_for(|s| *s) => return None,
                }
            }
        },
    ))
}

/// A sign-in error: the reason the service gave, when it is one we know.
fn map_sign_in_error(e: &anyhow::Error) -> Error {
    let text = format!("{e:#}");
    let kind = match auth::device_sign_in_failure(&text) {
        auth::DeviceSignInFailure::Declined => ErrorKind::SignInDeclined,
        auth::DeviceSignInFailure::Expired => ErrorKind::SignInExpired,
        auth::DeviceSignInFailure::Blocked => ErrorKind::SignInBlocked,
        auth::DeviceSignInFailure::Failed => return map_error(e),
    };
    Error::new(kind, crate::redact::scrub_secrets(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expired_session_asks_for_a_sign_in_through_the_context() {
        let http = |status| HttpError {
            status,
            url: "https://example.com/x".into(),
            body: "hello".into(),
            retry_after: None,
        };
        let e = anyhow::Error::new(http(401)).context("Token rejected");
        let mapped = map_error(&e);
        assert_eq!(mapped.kind(), ErrorKind::SessionExpired);
        assert!(!mapped.to_string().contains("example.com"));
        assert_eq!(
            map_error(&anyhow::Error::new(http(429))).kind(),
            ErrorKind::RateLimited
        );
    }

    #[test]
    fn availability_names_map_both_ways() {
        for p in [
            Presence::Available,
            Presence::Busy,
            Presence::DoNotDisturb,
            Presence::Away,
            Presence::BeRightBack,
            Presence::Offline,
        ] {
            assert_eq!(presence_from(presence_name(p).unwrap()), p);
        }
        assert_eq!(presence_from("something new"), Presence::Unknown);
        assert_eq!(
            presence_name(Presence::Unknown).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }

    #[test]
    fn http_errors_are_classified_and_leave_out_their_body() {
        let e = anyhow::Error::new(HttpError {
            status: 429,
            url: "https://example.invalid/x?secret=1".into(),
            body: "token=abc".into(),
            retry_after: None,
        });
        let mapped = map_error(&e);
        assert_eq!(mapped.kind(), ErrorKind::RateLimited);
        assert!(!mapped.message().contains("secret") && !mapped.message().contains("abc"));
        let gone = map_error(&anyhow::Error::new(HttpError {
            status: 404,
            url: String::new(),
            body: String::new(),
            retry_after: None,
        }));
        assert_eq!(gone.kind(), ErrorKind::NotFound);
    }

    #[test]
    fn a_pushed_message_becomes_a_message_event() {
        let ev = event_hub::Event {
            kind: EventKind::Disconnected,
            json: String::new(),
        };
        assert_eq!(
            events_from(&ev, None, false),
            vec![Event::Connection(ConnectionState::Reconnecting)]
        );
    }

    #[test]
    fn signing_out_stops_the_push_channel_and_allows_a_new_one() {
        let b = CorpBackend::new();
        *b.instance().run(|| &*LISTENING).lock().unwrap() = Some(1);
        let old = b.stop_sender().subscribe();
        b.stop_listening();
        assert!(*old.borrow());
        assert!(!b.push_loop_running());
        // The next listener gets a channel that isn't stopped.
        assert!(!*b.stop_sender().subscribe().borrow());
    }

    #[test]
    fn a_call_message_of_the_chat_becomes_a_hint_and_never_a_call() {
        let started = event_hub::Event {
            kind: EventKind::Chat,
            json: r#"{"resourceType":"NewMessage","resource":{"id":"1","messagetype":"Event/Call","content":"<partlist type=\"started\" alt=\"\"></partlist><callEventType>callStarted</callEventType><callId>c1</callId>","from":"https://x/v1/users/ME/contacts/8:orgid:ann","imdisplayname":"Ann","conversationLink":"https://x/v1/users/ME/conversations/19:a@thread.v2"}}"#.into(),
        };
        let [Event::Call(whinchat_protocol::CallEvent::Notice(n))] =
            &events_from(&started, Some("8:orgid:me"), false)[..]
        else {
            panic!("one hint expected");
        };
        assert_eq!(n.what, whinchat_protocol::NoticeKind::InProgress);
        assert_eq!(n.peer, "Ann");
        // The same message from the account itself says nothing.
        assert!(events_from(&started, Some("8:orgid:ann"), false).is_empty());
        // The capabilities stay off: there is no call to place or answer.
        let c = backend().capabilities();
        assert!(!c.call_audio && !c.call_video && !c.call_group);
    }

    #[test]
    fn pushed_messages_keep_their_time_and_own_presence_its_account() {
        let chat = event_hub::Event {
            kind: EventKind::Chat,
            json: r#"{"resourceType":"NewMessage","resource":{"id":"1","messagetype":"Text","content":"hello","from":"https://x/v1/users/ME/contacts/8:orgid:me","originalarrivaltime":"2026-12-04T20:00:00.000Z","conversationLink":"https://x/v1/users/ME/conversations/19:a@thread.v2"}}"#.into(),
        };
        let [Event::Message(m)] = &events_from(&chat, Some("8:orgid:me"), false)[..] else {
            panic!("one message expected");
        };
        assert_eq!(m.sent_at_ms, Some(1_796_414_400_000));
        assert!(m.from_me);
        let presence = event_hub::Event {
            kind: EventKind::Presence,
            json: r#"{"presence":[{"mri":"8:orgid:ME","presence":{"availability":"Busy"}}]}"#
                .into(),
        };
        assert_eq!(
            events_from(&presence, Some("8:orgid:me"), false),
            vec![Event::Presence {
                account: AccountId("8:orgid:me".into()),
                presence: Presence::Busy
            }]
        );
    }

    #[tokio::test]
    async fn lost_live_events_make_the_interface_read_again() {
        use futures::StreamExt;
        let b = CorpBackend::new();
        let (tx, rx) = broadcast::channel(2);
        let (_unread_tx, unread) = broadcast::channel(1);
        let mut s = event_stream(rx, unread, b.stop_sender().subscribe(), None, false);
        let message = r#"{"eventMessages":[{"resourceType":"NewMessage","resource":{"id":"1",
            "messagetype":"Text","content":"hi","from":"https://x/contacts/8:orgid:a",
            "conversationLink":"https://x/v1/users/ME/conversations/19:a@thread.v2"}}]}"#;
        for _ in 0..3 {
            tx.send(event_hub::Event {
                kind: EventKind::Chat,
                json: message.to_string(),
            })
            .unwrap();
        }
        assert_eq!(
            s.next().await,
            Some(Event::Connection(ConnectionState::Reconnecting))
        );
        assert_eq!(
            s.next().await,
            Some(Event::Connection(ConnectionState::Connected))
        );
        assert!(matches!(s.next().await, Some(Event::Message(_))));
    }

    #[tokio::test]
    async fn signing_out_ends_the_event_stream() {
        use futures::StreamExt;
        let b = CorpBackend::new();
        let mut s = event_stream(
            event_hub::subscribe(),
            broadcast::channel(1).1,
            b.stop_sender().subscribe(),
            None,
            false,
        );
        b.stop_listening();
        assert!(s.next().await.is_none());
        let mut s = event_stream(
            event_hub::subscribe(),
            broadcast::channel(1).1,
            b.stop_sender().subscribe(),
            None,
            false,
        );
        drop(b);
        assert!(s.next().await.is_none());
    }

    #[tokio::test]
    async fn later_pages_come_from_the_kept_list_without_a_request() {
        let b = backend();
        assert!(b.capabilities().conversation_paging && b.capabilities().conversation_search);
        let list: Vec<Conversation> = (0..5)
            .map(|i| Conversation {
                id: ConversationId(format!("19:c{i}@thread.v2")),
                title: format!("Chat {i}"),
                kind: ConversationKind::Group,
                last_activity_ms: None,
                preview: None,
                muted: false,
                unread: 0,
            })
            .collect();
        b.pages.keep(&me(), &list);
        // No server is set up: a request would fail.
        let p = b.conversations_page(&me(), Some("2"), 2).await.unwrap();
        let ids: Vec<&str> = p.conversations.iter().map(|c| c.id.0.as_str()).collect();
        assert_eq!(ids, ["19:c2@thread.v2", "19:c3@thread.v2"]);
        assert_eq!(p.next.as_deref(), Some("4"));
        let p = b.conversations_page(&me(), Some("4"), 2).await.unwrap();
        assert_eq!((p.conversations.len(), p.next), (1, None));
        // A cursor this backend did not write, another account, a sign-out.
        let e = b.conversations_page(&me(), Some("x"), 2).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        let other = AccountId("8:orgid:someone-else".into());
        let e = b
            .conversations_page(&other, Some("2"), 2)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::NotFound);
        b.pages.clear();
        assert!(b.pages.kept(&me(), Some("2")).is_none());
    }

    /// A backend of an instance of its own (so tests don't share settings
    /// or unread counts), signed in to the test configuration.
    fn backend() -> CorpBackend {
        static N: AtomicU64 = AtomicU64::new(0);
        let b = CorpBackend::with_profile(&format!("unit-{}", N.fetch_add(1, Ordering::Relaxed)))
            .unwrap();
        b.instance().run(|| {
            crate::config::test_config::set(Some(crate::test_support::signed_in_config()));
        });
        b
    }

    /// The account [`backend`] holds.
    fn me() -> AccountId {
        AccountId(crate::test_support::ME_OID.into())
    }

    /// The backend's unread counts.
    fn unread(b: &CorpBackend) -> UnreadTracker {
        b.instance().run(UnreadTracker::current)
    }

    #[test]
    fn the_capabilities_are_what_the_trait_offers() {
        let c = backend().capabilities();
        assert!(c.attachments && c.read_receipts && !c.typing_indicator);
        assert!(c.presence && c.link_previews);
        assert!(!c.calls);
        assert!(c.reactions && c.replies && c.mentions && c.people_search);
        assert!(c.edit_messages && c.delete_messages);
        // (An opaque test token does not name its permissions: reading only.)
        assert!(c.calendar && c.calendar_read && !c.calendar_write);
        assert_eq!(
            c.max_attachment_bytes,
            whinchat_protocol::MAX_ATTACHMENT_BYTES
        );
        let sheet = backend().data_sheet();
        assert_eq!(sheet, crate::datasheet::corp_sheet());
        assert_eq!(sheet.backend, "corp");
    }

    #[test]
    fn a_refused_connection_is_told_as_such_even_inside_other_errors() {
        let e = anyhow::Error::new(Refusal::NotQuantumSafe("h.example".into())).context("Sending");
        let m = map_error(&e);
        assert_eq!(m.kind(), ErrorKind::InsecureConnection);
        assert!(m.message().contains("h.example"));
        let e = anyhow::Error::new(Refusal::Unprotected("h.example".into()));
        assert_eq!(map_error(&e).kind(), ErrorKind::InsecureConnection);
    }

    /// A backend whose Graph token names `scp` (None: an opaque token).
    fn backend_with_scopes(scp: Option<&str>) -> CorpBackend {
        use base64::Engine;
        let b = backend();
        if let Some(scp) = scp {
            let part = |v: serde_json::Value| {
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
            };
            let token = format!(
                "{}.{}.sig",
                part(serde_json::json!({"alg": "none"})),
                part(serde_json::json!({"scp": scp}))
            );
            b.instance().run(|| {
                let mut c = crate::test_support::signed_in_config();
                c.set_graph_token(token, Some(3600));
                crate::config::test_config::set(Some(c));
            });
        }
        b
    }

    #[test]
    fn the_calendar_capabilities_follow_the_permission_of_the_graph_token() {
        let caps = |scp| {
            let c = backend_with_scopes(scp).capabilities();
            (c.calendar, c.calendar_read, c.calendar_write)
        };
        assert_eq!(caps(None), (true, true, false));
        assert_eq!(caps(Some("User.Read")), (false, false, false));
        assert_eq!(caps(Some("User.Read Calendars.Read")), (true, true, false));
        assert_eq!(caps(Some("Calendars.ReadWrite")), (true, true, true));
        // No sign-in, no calendar.
        let b = backend();
        b.instance()
            .run(|| crate::config::test_config::set(Some(crate::config::Config::default())));
        assert!(!b.capabilities().calendar_read);
    }

    #[test]
    fn calendar_errors_map_to_their_kinds() {
        let http = |status| {
            anyhow::Error::new(HttpError {
                status,
                url: String::new(),
                body: String::new(),
                retry_after: None,
            })
        };
        assert_eq!(map_error(&http(412)).kind(), ErrorKind::Conflict);
        assert_eq!(map_error(&http(429)).kind(), ErrorKind::RateLimited);
        let missing = anyhow::Error::new(calendar_graph::ScopeMissing {
            needed: calendar_graph::SCOPE_WRITE,
        });
        let m = map_error(&missing);
        assert_eq!(m.kind(), ErrorKind::PermissionDenied);
        assert!(m.message().contains("Calendars.ReadWrite"));
        let bad = anyhow::Error::new(calendar_graph::BadEvent("no"));
        assert_eq!(map_error(&bad).kind(), ErrorKind::InvalidInput);
        let wide = anyhow::Error::new(calendar_graph::InvalidRange);
        assert_eq!(map_error(&wide).kind(), ErrorKind::InvalidInput);
    }

    /// The calendar through the trait, against the test server only: the
    /// privacy switches stop it before any request, a permission-less token
    /// is a clear error, and a stale etag is a conflict.
    #[tokio::test]
    async fn the_calendar_methods_honour_switches_permissions_and_etags() {
        use crate::test_support::{MockServer, Reply};
        let server = MockServer::start();
        let base = "https://graph.microsoft.com/v1.0";
        server.json(
            "GET",
            &format!("{base}/me/calendars?"),
            200,
            serde_json::json!({"value": [{"id": "C1", "name": "Calendar", "canEdit": true, "isDefaultCalendar": true}]}),
        );
        server.json(
            "GET",
            &format!("{base}/me/calendars/C1/calendarView"),
            200,
            serde_json::json!({"value": [{"id": "E1", "subject": "S",
                "start": {"dateTime": "2031-03-01T09:00:00.0000000"},
                "end": {"dateTime": "2031-03-01T10:00:00.0000000"}}]}),
        );
        server.on("PATCH", &format!("{base}/me/events/E1"), |_| {
            Reply::status(412)
        });
        let b = backend();
        let me = me();
        let range = TimeRange {
            start_ms: 1_930_089_600_000,
            end_ms: 1_930_694_400_000,
        };
        assert_eq!(b.list_calendars(&me).await.unwrap().len(), 1);
        let events = b.list_events(&me, range).await.unwrap();
        assert_eq!(events.len(), 1);
        let mut e = events[0].clone();
        e.etag = Some("W/\"stale\"".into());
        let err = b.update_event(&me, &e).await.unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Conflict);
        // Another account is not held.
        let other = AccountId("someone-else".into());
        assert_eq!(
            b.list_calendars(&other).await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        // The switch stops the call before a request.
        let before = server.requests().len();
        let off = PrivacySettings {
            disabled_features: ["calendar".to_string()].into(),
            ..PrivacySettings::default()
        };
        b.set_privacy(&me, &off).await.unwrap();
        let err = b.list_events(&me, range).await.unwrap_err();
        assert_eq!(err.kind(), ErrorKind::PermissionDenied);
        assert_eq!(server.requests().len(), before);
        // A mirrored block also needs the sync switch.
        let on = PrivacySettings {
            disabled_features: ["calendar-sync".to_string()].into(),
            ..PrivacySettings::default()
        };
        b.set_privacy(&me, &on).await.unwrap();
        assert!(b.list_events(&me, range).await.is_ok());
        let mut block = events[0].clone();
        block.id = CalendarEventId(String::new());
        block.origin_marker = Some("wcb1.00112233445566778899aabbccddeeff.0a1b2c3d".into());
        let err = b.create_event(&me, &block).await.unwrap_err();
        assert_eq!(err.kind(), ErrorKind::PermissionDenied);
        assert_eq!(server.requests().len(), before + 2);
    }

    #[tokio::test]
    async fn privacy_and_policy_reach_the_guard() {
        let b = backend();
        let me = me();
        let privacy = PrivacySettings {
            read_receipts: false,
            typing_indicator: false,
            disabled_features: ["gifs".to_string()].into(),
        };
        b.set_privacy(&me, &privacy).await.unwrap();
        let guard = b.guard();
        assert_eq!(guard.privacy(), privacy);
        assert!(!guard.sends_read_receipts() && !guard.sends_typing());
        let policy = SecurityPolicy {
            allow_unprotected: true,
            require_quantum_safe: true,
        };
        b.set_security_policy(&me, &policy).await.unwrap();
        assert_eq!(b.guard().policy(), policy);
    }

    /// Marking read goes to the test server only (the thread is signed in
    /// to it, so no stored sign-in is read and nothing leaves the machine).
    #[tokio::test]
    async fn the_read_marker_goes_out_only_with_receipts_on_and_the_count_drops_either_way() {
        use crate::test_support::MockServer;
        let server = MockServer::start();
        let conv =
            "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19%3Aa%40thread.v2";
        server.json(
            "GET",
            &format!("{conv}?view"),
            200,
            serde_json::json!({ "lastMessage": { "id": "1760", "clientmessageid": "cm_9" } }),
        );
        server.json("PUT", conv, 200, serde_json::json!({}));
        let marks = || {
            server
                .requests()
                .into_iter()
                .filter(|r| r.method == "PUT" && r.url.contains("name=consumptionhorizon"))
                .count()
        };
        let b = backend();
        let me = me();
        let c = ConversationId("19:a@thread.v2".into());
        let unread = unread(&b);
        unread.replace_all([(c.0.clone(), 4)]);
        b.mark_read(&me, &c).await.unwrap();
        assert_eq!((marks(), unread.get(&c.0)), (1, 0));
        unread.replace_all([(c.0.clone(), 2)]);
        let off = PrivacySettings {
            read_receipts: false,
            ..PrivacySettings::default()
        };
        b.set_privacy(&me, &off).await.unwrap();
        b.mark_read(&me, &c).await.unwrap();
        assert_eq!((marks(), unread.get(&c.0)), (1, 0), "no second marker");
    }

    /// With receipts off the server's read position stays where it was, so
    /// the list read again must not make the read messages unread again.
    #[tokio::test]
    async fn what_was_read_without_a_receipt_stays_read_in_the_next_list() {
        use crate::test_support::{MockServer, Reply};
        let server = MockServer::start();
        let conv =
            "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19%3Aa%40thread.v2";
        let message = |id: &str, at: &str| {
            serde_json::json!({"id": id, "messagetype": "Text", "content": id,
                "imdisplayname": "Demo Person", "from": "https://x/contacts/8:orgid:them",
                "originalarrivaltime": at})
        };
        let page = Arc::new(Mutex::new(vec![
            message("1", "2026-12-04T20:00:00.000Z"),
            message("2", "2026-12-04T20:05:00.000Z"),
        ]));
        let served = page.clone();
        server.on("GET", &format!("{conv}/messages"), move |_| {
            let mut newest_first = served.lock().unwrap().clone();
            newest_first.reverse();
            Reply::json(200, serde_json::json!({ "messages": newest_first }))
        });
        let b = backend();
        let me = me();
        let c = ConversationId("19:a@thread.v2".into());
        let off = PrivacySettings {
            read_receipts: false,
            ..PrivacySettings::default()
        };
        b.set_privacy(&me, &off).await.unwrap();
        let mut told = b.instance().run(|| b.unread_events(None));
        b.mark_read(&me, &c).await.unwrap();
        assert_eq!(
            told.recv().await.unwrap(),
            Event::Unread {
                conversation: c.clone(),
                count: 0
            }
        );
        let tracker = unread(&b);
        assert_eq!(
            tracker.read_until_of(&c.0),
            iso_to_ms("2026-12-04T20:05:00.000Z")
        );
        let chat = |activity: &str| ChatInfo {
            id: c.0.clone(),
            unread: true,
            activity_ms: iso_to_ms(activity).unwrap(),
            ..ChatInfo::default()
        };
        let counts = |chat: ChatInfo| {
            let (b, tracker) = (&b, tracker.clone());
            instance::scope(b.instance().clone(), async move {
                let client = client().await.unwrap();
                unread_counts(&client, &[chat], &tracker).await
            })
        };
        // Nothing newer: not unread, though the server still says so.
        assert!(counts(chat("2026-12-04T20:05:00.000Z")).await.is_empty());
        // One message more: only that one counts.
        page.lock()
            .unwrap()
            .push(message("3", "2026-12-04T20:10:00.000Z"));
        let counted = counts(chat("2026-12-04T20:10:00.000Z")).await;
        assert_eq!(counted.get(&c.0), Some(&1));
        // A sign-out forgets it.
        b.stop_listening();
        assert_eq!(tracker.read_until_of(&c.0), None);
    }

    #[test]
    fn pushed_typing_becomes_a_typing_event_and_own_typing_does_not() {
        let typing = |from: &str, kind: &str| event_hub::Event {
            kind: EventKind::Chat,
            json: format!(
                r#"{{"resourceType":"NewMessage","resource":{{"messagetype":"{kind}","imdisplayname":"Demo Person","from":"https://x/v1/users/ME/contacts/{from}","conversationLink":"https://x/v1/users/ME/conversations/19:a@thread.v2"}}}}"#
            ),
        };
        let started = events_from(
            &typing("8:orgid:them", "Control/Typing"),
            Some("8:orgid:me"),
            false,
        );
        let [
            Event::Typing {
                conversation,
                sender,
                active,
            },
        ] = &started[..]
        else {
            panic!("one typing event expected");
        };
        assert_eq!(conversation.0, "19:a@thread.v2");
        assert_eq!(sender.name, "Demo Person");
        assert!(*active);
        let stopped = events_from(&typing("8:orgid:them", "Control/ClearTyping"), None, false);
        assert!(matches!(
            &stopped[..],
            [Event::Typing { active: false, .. }]
        ));
        assert!(
            events_from(
                &typing("8:orgid:me", "Control/Typing"),
                Some("8:orgid:me"),
                false
            )
            .is_empty()
        );
    }

    #[tokio::test]
    async fn the_traffic_log_reaches_the_event_stream_and_ends_on_stop() {
        use futures::StreamExt;
        let b = backend();
        let guard = b.guard();
        guard.record("login.microsoftonline.com", 0, 0);
        let mut s = traffic_stream(&guard, b.stop_sender().subscribe(), true);
        let Some(Event::Traffic(old)) = s.next().await else {
            panic!("the recent record first");
        };
        assert_eq!(
            (old.host.as_str(), old.feature.as_str()),
            ("login.microsoftonline.com", "account")
        );
        guard.record("graph.microsoft.com", 0, 0);
        let Some(Event::Traffic(live)) = s.next().await else {
            panic!("then the live one");
        };
        assert_eq!(live.feature, "contacts");
        b.stop_listening();
        assert!(s.next().await.is_none());
    }

    #[tokio::test]
    async fn the_traffic_ring_is_replayed_only_to_the_stream_that_asks_for_it() {
        use futures::StreamExt;
        let b = backend();
        let guard = b.guard();
        guard.record("login.microsoftonline.com", 0, 0);
        let mut first = traffic_stream(&guard, b.stop_sender().subscribe(), true);
        let mut later = traffic_stream(&guard, b.stop_sender().subscribe(), false);
        assert!(matches!(first.next().await, Some(Event::Traffic(_))));
        guard.record("graph.microsoft.com", 0, 0);
        let Some(Event::Traffic(r)) = later.next().await else {
            panic!("only the live record");
        };
        assert_eq!(r.feature, "contacts");
    }

    /// The pushes of a chat service: one message of someone else.
    fn pushed_message(from: &str) -> String {
        format!(
            r#"{{"resourceType":"NewMessage","resource":{{"id":"1","messagetype":"Text","content":"hello","from":"https://x/v1/users/ME/contacts/{from}","originalarrivaltime":"2026-12-04T20:00:00.000Z","conversationLink":"https://x/v1/users/ME/conversations/19:a@thread.v2"}}}}"#
        )
    }

    #[tokio::test]
    async fn a_pushed_message_counts_once_however_many_streams_are_open() {
        let b = backend();
        let me = Some("8:orgid:me".to_string());
        let (mut one, mut two) = b
            .instance()
            .run(|| (b.unread_events(me.clone()), b.unread_events(me)));
        b.instance().run(|| {
            event_hub::publish(EventKind::Chat, pushed_message("8:orgid:them"));
            event_hub::publish(EventKind::Chat, pushed_message("8:orgid:me"));
        });
        let counted = |c| Event::Unread {
            conversation: ConversationId("19:a@thread.v2".into()),
            count: c,
        };
        for rx in [&mut one, &mut two] {
            assert_eq!(rx.recv().await.unwrap(), counted(1));
            assert!(rx.try_recv().is_err(), "nothing for the own message");
        }
        assert_eq!(unread(&b).get("19:a@thread.v2"), 1);
        // A sign-out ends the counting; the next sign-in counts afresh.
        b.stop_listening();
        assert!(matches!(
            one.recv().await,
            Err(broadcast::error::RecvError::Closed)
        ));
        let mut again = b.instance().run(|| b.unread_events(None));
        b.instance()
            .run(|| event_hub::publish(EventKind::Chat, pushed_message("8:orgid:them")));
        assert_eq!(again.recv().await.unwrap(), counted(2));
    }

    #[tokio::test]
    async fn the_attachment_calls_of_the_trait_reach_the_attachment_code() {
        use futures::StreamExt;
        use whinchat_protocol::{AttachmentSource, AttachmentUpload};
        let b = backend();
        let server = crate::test_support::MockServer::start();
        let mut body = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        body.resize(70_000, 1);
        let sent = body.clone();
        server.on(
            "GET",
            "https://graph.microsoft.com/v1.0/shares/u!",
            move |_| crate::test_support::Reply::bytes(200, "image/png", sent.clone()),
        );
        let c = ConversationId("19:a@thread.v2".into());
        let file = crate::api::files::FileAttachment {
            name: "../a\u{202E}.png".into(),
            file_type: "png".into(),
            object_url: "https://contoso-my.sharepoint.com/personal/x/Documents/a.png".into(),
            ..serde_json::from_str(r#"{"name":"","file_type":"","object_url":"","share_url":""}"#)
                .unwrap()
        };
        let m = message_from(
            &c,
            MessageInfo {
                id: "1".into(),
                files: vec![file.name.clone()],
                file_records: vec![file],
                ..MessageInfo::default()
            },
            None,
        );
        // The names are safe; the detail has an id and a claimed type.
        assert_eq!(m.attachments, ["_a.png"]);
        let info = &m.attachment_info[0];
        assert_eq!(
            (info.name.as_str(), info.mime.as_str()),
            ("_a.png", "image/png")
        );
        let mut got = Vec::new();
        let mut stream = b
            .fetch_attachment(&me(), &c, &info.id, u64::MAX)
            .await
            .unwrap();
        while let Some(chunk) = stream.next().await {
            got.extend(chunk.unwrap().data);
        }
        assert_eq!(got, body);
        // Another account is not this instance's.
        let other = AccountId("someone-else".into());
        let e = b
            .fetch_attachment(&other, &c, &info.id, 10)
            .await
            .err()
            .unwrap();
        assert_eq!(e.kind(), ErrorKind::NotFound);
        let e = b
            .fetch_thumbnail(&other, &c, &info.id, 10)
            .await
            .err()
            .unwrap();
        assert_eq!(e.kind(), ErrorKind::NotFound);
        let up = AttachmentUpload {
            voice: None,
            name: "a.txt".into(),
            mime: String::new(),
            size: 9,
            bytes_source: AttachmentSource::Inline(vec![0; 3]),
        };
        assert_eq!(
            b.send_attachment(&other, &c, &up).await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            b.send_attachment(&me(), &c, &up).await.unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }

    #[test]
    fn a_conversation_carries_its_unread_count() {
        let c = ChatInfo {
            id: "19:a@thread.v2".into(),
            is_group: true,
            ..ChatInfo::default()
        };
        assert_eq!(conversation_from(c, 3).unread, 3);
    }

    #[tokio::test]
    async fn without_a_sign_in_the_operations_say_so() {
        // (the test configuration holds no credentials)
        let b = CorpBackend::new();
        let c = ConversationId("c".into());
        let me = AccountId("me".into());
        assert_eq!(b.id(), "corp");
        assert_eq!(
            b.send_message(&me, &c, " ").await.unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
}
