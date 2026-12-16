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
    Account, AccountId, AccountKind, Backend, BackendFactory, BoxFuture, BoxStream, Capabilities,
    ConnectionState, Conversation, ConversationId, ConversationKind, DataSheet, Error, ErrorKind,
    Event, Message, MessageId, Presence, Result, SecurityInfo, SecurityPolicy, Sender,
    SignInMethod, SignInPrompt,
};

use crate::api::chat::{self, ChatInfo, MessageInfo};
use crate::api::client::{HttpError, TeamsClient};
use crate::api::presence::{self, UserPresence};
use crate::auth::spa::BrowserSignIn;
use crate::auth::{self, PendingSignIn};
use crate::config::Config;
use crate::event_hub::{self, EventKind};
use crate::instance::{self, Instance};
use crate::trouter::{self, ListenOptions};

/// The sign-in that `begin_sign_in` started and `complete_sign_in` finishes.
enum Pending {
    Device(PendingSignIn),
    Browser(BrowserSignIn),
}

/// The backend for the corporate messaging service.
pub struct CorpBackend {
    instance: Arc<Instance>,
    pending: Mutex<HashMap<u64, Pending>>,
    next_prompt: AtomicU64,
    listening: AtomicBool,
    stop: Mutex<watch::Sender<bool>>,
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
            listening: AtomicBool::new(false),
            stop: Mutex::new(watch::channel(false).0),
        }
    }

    /// The instance this backend owns (tests).
    #[cfg(test)]
    pub(crate) fn instance(&self) -> &Arc<Instance> {
        &self.instance
    }

    /// `future`, run with this backend's instance as the current one.
    fn scoped<'a, T: Send + 'a>(
        &self,
        future: impl Future<Output = T> + Send + 'a,
    ) -> BoxFuture<'a, T> {
        Box::pin(instance::scope(self.instance.clone(), future))
    }

    /// Fails with `NotFound` unless `account` is the one this instance
    /// holds (its stored sign-in's identity, also after the tokens ended).
    /// Runs in the instance's scope.
    fn holds(account: &AccountId) -> Result<()> {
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
    }
}

/// An error for people: classified, and without anything secret in it.
fn map_error(e: &anyhow::Error) -> Error {
    let kind = if let Some(h) = e.downcast_ref::<HttpError>() {
        match h.status {
            401 => ErrorKind::SessionExpired,
            403 => ErrorKind::PermissionDenied,
            404 => ErrorKind::NotFound,
            429 => ErrorKind::RateLimited,
            400 | 422 => ErrorKind::InvalidInput,
            500..=599 => ErrorKind::Network,
            _ => ErrorKind::Service,
        }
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
    let text = match e.downcast_ref::<HttpError>() {
        Some(h) => format!("The service answered with HTTP status {}", h.status),
        None => crate::redact::scrub_secrets(&format!("{e:#}")),
    };
    Error::new(kind, text)
}

fn not_signed_in() -> Error {
    Error::new(ErrorKind::NotSignedIn, "No account is signed in")
}

/// A client with fresh tokens, or `NotSignedIn`.
async fn client() -> Result<TeamsClient> {
    if !auth::has_credentials() {
        return Err(not_signed_in());
    }
    TeamsClient::new().await.map_err(|e| map_error(&e))
}

fn iso_to_ms(s: &str) -> Option<i64> {
    s.parse::<jiff::Timestamp>()
        .ok()
        .map(jiff::Timestamp::as_millisecond)
}

fn is_me(mri: &str, me: Option<&str>) -> bool {
    !mri.is_empty() && me.is_some_and(|m| m.eq_ignore_ascii_case(mri))
}

fn sender_of(name: &str, mri: &str) -> Sender {
    Sender {
        id: (!mri.is_empty()).then(|| AccountId(mri.to_string())),
        name: name.to_string(),
    }
}

fn conversation_from(c: ChatInfo) -> Conversation {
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
        unread: 0,
    }
}

fn message_from(conversation: &ConversationId, m: MessageInfo, me: Option<&str>) -> Message {
    Message {
        id: MessageId(m.id),
        conversation: conversation.clone(),
        from_me: is_me(&m.sender_mri, me),
        sender: sender_of(&m.sender, &m.sender_mri),
        text: m.content,
        sent_at_ms: iso_to_ms(&m.timestamp),
        attachments: m.files,
    }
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
fn events_from(e: &event_hub::Event, me: Option<&str>, personal: bool) -> Vec<Event> {
    match e.kind {
        EventKind::Connected => vec![Event::Connection(ConnectionState::Connected)],
        EventKind::Disconnected => vec![Event::Connection(ConnectionState::Reconnecting)],
        EventKind::Chat => event_hub::message_events(&e.json)
            .into_iter()
            .map(|p| {
                let conversation = ConversationId(p.conversation_id);
                Event::Message(Message {
                    id: MessageId(p.message_id),
                    conversation,
                    from_me: is_me(&p.sender_mri, me),
                    sender: sender_of(&p.sender_name, &p.sender_mri),
                    text: p.text,
                    sent_at_ms: iso_to_ms(&p.time),
                    attachments: Vec::new(),
                })
            })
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
        self.listening.store(false, Ordering::SeqCst);
    }

    fn start_listening(&self) {
        if self.listening.swap(true, Ordering::SeqCst) {
            return;
        }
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
        });
    }
}

impl Backend for CorpBackend {
    fn id(&self) -> &'static str {
        "corp"
    }

    // Placeholder of the contract commit: the backend agent fills capabilities,
    // data sheet, security and policy in.
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn data_sheet(&self) -> DataSheet {
        DataSheet {
            backend: self.id().into(),
            flows: Vec::new(),
        }
    }

    fn security<'a>(
        &'a self,
        _account: &'a AccountId,
        _conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "not implemented yet")) })
    }

    fn set_security_policy<'a>(
        &'a self,
        _account: &'a AccountId,
        _policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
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
            self.active_account().await?.ok_or_else(not_signed_in)
        })
    }

    fn sign_out<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            Self::holds(account)?;
            self.stop_listening();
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
            let mut list: Vec<Conversation> = chat::listed_chats(chats, &me)
                .into_iter()
                .map(conversation_from)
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
            Ok(list)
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

    fn presence<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        self.scoped(async move {
            Self::holds(account)?;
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
            let client = client().await?;
            presence::force_availability(client.http(), name)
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
            self.start_listening();
            // (the stream is polled by its reader's task: it runs in this
            // backend's instance too)
            let stream: BoxStream<'static, Event> = Box::pin(instance::scope(
                self.instance.clone(),
                event_stream(rx, stop, me, personal),
            ));
            Ok(stream)
        })
    }
}

/// The backend's events from the hub's. The hub outlives the backend, so
/// the stream ends on the stop signal (sign-out or drop) instead.
fn event_stream(
    rx: broadcast::Receiver<event_hub::Event>,
    stop: watch::Receiver<bool>,
    me: Option<String>,
    personal: bool,
) -> BoxStream<'static, Event> {
    Box::pin(futures::stream::unfold(
        (rx, VecDeque::<Event>::new(), me, stop),
        move |(mut rx, mut queue, me, mut stop)| async move {
            loop {
                if let Some(e) = queue.pop_front() {
                    return Some((e, (rx, queue, me, stop)));
                }
                tokio::select! {
                    r = rx.recv() => match r {
                        Ok(raw) => queue.extend(events_from(&raw, me.as_deref(), personal)),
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
        b.listening.store(true, Ordering::SeqCst);
        let old = b.stop_sender().subscribe();
        b.stop_listening();
        assert!(*old.borrow());
        assert!(!b.listening.load(Ordering::SeqCst));
        // The next listener gets a channel that isn't stopped.
        assert!(!*b.stop_sender().subscribe().borrow());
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
    async fn signing_out_ends_the_event_stream() {
        use futures::StreamExt;
        let b = CorpBackend::new();
        let mut s = event_stream(
            event_hub::subscribe(),
            b.stop_sender().subscribe(),
            None,
            false,
        );
        b.stop_listening();
        assert!(s.next().await.is_none());
        let mut s = event_stream(
            event_hub::subscribe(),
            b.stop_sender().subscribe(),
            None,
            false,
        );
        drop(b);
        assert!(s.next().await.is_none());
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
