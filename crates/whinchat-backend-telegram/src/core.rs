// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The engine of one account: a TDLib client, its request/answer matching,
//! the caches that TDLib's updates fill, and the events that come out.
//!
//! One reader thread takes JSON objects from the [`TdClient`] and hands them
//! to one task, which answers pending requests (by `@extra`) and applies the
//! updates in order. Nothing here blocks the async runtime and no lock is
//! held across an await.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use whinchat_protocol::{
    Account, AccountId, AccountKind, ConnectionState, Conversation, ConversationId,
    ConversationPage, EndToEndInfo, Error, ErrorKind, Event, Message, MessageId, MuteSetting,
    OutgoingMessage, Presence, PrivacySettings, ReactionAction, Result, SecurityInfo,
    SecurityPolicy, SignInMethod, SignInOutcome, SignInPrompt, TransportInfo, Verification,
    privacy::feature,
};

use crate::decode::{self, AuthState, kind, num};
use crate::proxy::{ProxyPolicy, apply_proxy};
use crate::secret::{CredentialSource, SecretStore};
use crate::td::{TdClient, TdFactory};

mod attachments;
mod calls;
mod pins;
mod polls;
#[cfg(test)]
pub use attachments::staging_path;

/// The oldest TDLib whose JSON interface this code was written for
/// (1.8.21 introduced `reply_to` as an object and flat `setTdlibParameters`
/// was in place since 1.8.6).
const MIN_VERSION: (u32, u32, u32) = (1, 8, 21);

/// The longest text Telegram takes in one message, in characters.
const MAX_TEXT_CHARS: usize = 4096;

/// The most chats read in one call.
const MAX_CHATS: usize = 200;
/// The most chats the pages of the chat list reach.
const MAX_PAGED_CHATS: usize = 10_000;
/// The longest title query sent to the service.
const MAX_QUERY: usize = 200;

/// The most messages read in one call.
const MAX_MESSAGES: usize = 200;
/// TDLib reads a mute of more than 366 days as "for good"; this is the largest value it takes.
const MUTE_FOREVER_SECS: i64 = i32::MAX as i64;

/// The most pinned messages read for one chat.
const MAX_PINS: usize = 50;
/// The polls remembered for `updatePoll`.
const MAX_POLLS: usize = 1_000;

/// Waiting times; tests shorten them.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// One request to TDLib.
    pub request: Duration,
    /// A step of the sign-in (TDLib talks to Telegram in it).
    pub step: Duration,
    /// How long a sent message is awaited before it counts as queued.
    pub confirm: Duration,
    /// How long the reader thread blocks in one `receive`.
    pub poll: Duration,
    /// A file going up (until Telegram confirmed it) or coming down.
    pub transfer: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            request: Duration::from_secs(30),
            step: Duration::from_secs(60),
            confirm: Duration::from_secs(20),
            poll: Duration::from_millis(250),
            transfer: Duration::from_mins(30),
        }
    }
}

/// What an account needs from its surroundings.
#[derive(Clone)]
pub struct Env {
    pub td: TdFactory,
    pub credentials: Arc<dyn CredentialSource>,
    pub key_store: Arc<dyn SecretStore>,
    /// `<data dir>/whinchat`: the account's database lives below it.
    pub root: Option<PathBuf>,
    pub timing: Timing,
    /// TDLib's proxy; `None`: leave TDLib's setting alone (see [`crate::proxy`]).
    pub proxy: Option<ProxyPolicy>,
}

/// A running TDLib client.
struct Run {
    td: Arc<dyn TdClient>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    stop: Arc<AtomicBool>,
}

impl Run {
    fn pending(&self) -> MutexGuard<'_, HashMap<u64, oneshot::Sender<Value>>> {
        lock(&self.pending)
    }

    async fn call(&self, seq: &AtomicU64, mut request: Value, wait: Duration) -> Result<Value> {
        let extra = seq.fetch_add(1, Ordering::Relaxed);
        request["@extra"] = json!(extra);
        let (tx, rx) = oneshot::channel();
        {
            // Checked under the lock that `stop` clears the map under, so a
            // request is never left waiting on a client that was closed.
            let mut pending = self.pending();
            if self.stop.load(Ordering::Relaxed) {
                return Err(closed());
            }
            pending.insert(extra, tx);
        }
        self.td.send(&request.to_string());
        match tokio::time::timeout(wait, rx).await {
            Ok(Ok(v)) if kind(&v) == "error" => Err(decode::td_error(&v)),
            Ok(Ok(v)) => Ok(v),
            Ok(Err(_)) => Err(closed()),
            Err(_) => {
                self.pending().remove(&extra);
                Err(Error::new(
                    ErrorKind::Network,
                    "Telegram did not answer in time",
                ))
            }
        }
    }

    /// Stops the reader and fails every request that waits for an answer.
    fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.pending().clear();
    }

    fn close(&self) {
        self.stop();
        self.td.send(r#"{"@type":"close"}"#);
    }
}

fn closed() -> Error {
    Error::new(ErrorKind::Network, "The Telegram client was closed")
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Me {
    id: i64,
    name: String,
}

#[derive(Default)]
struct State {
    run: Option<Arc<Run>>,
    /// The `setTdlibParameters` request, ready to send (holds the API hash).
    params: Option<Value>,
    /// The database key, for TDLib before 1.8.6 (a step of its own).
    db_key: Option<String>,
    policy: SecurityPolicy,
    privacy: PrivacySettings,
    me: Option<Me>,
    users: HashMap<i64, String>,
    chats: HashMap<i64, Value>,
    subs: Vec<mpsc::UnboundedSender<Event>>,
    connection: Option<ConnectionState>,
    /// Messages being sent, by their temporary id.
    sends: HashMap<i64, oneshot::Sender<Result<()>>>,
    /// Outcomes of sends that finished before anyone waited (bounded).
    done: VecDeque<(i64, Result<()>)>,
    /// The sign-in that is under way and the number of its prompts.
    sign_in: u64,
    /// The database key is only in memory: nothing is kept for the next start.
    memory_only: bool,
    /// A start-up failure the sign-in must report.
    failure: Option<Error>,
    /// The proxy request, until it was sent (holds the proxy's credentials).
    proxy: Option<Value>,
    /// The proxy request is not answered yet: no state that asks for the
    /// person (or says ready) is shown, so nothing is sent before it.
    proxy_pending: bool,
    /// The state held back meanwhile.
    held: Option<AuthState>,
    /// The chat and message of the polls seen, by TDLib's poll id (bounded).
    polls: HashMap<i64, (i64, i64)>,
    /// The calls that were shown as a hint (see `calls.rs`).
    calls: calls::Seen,
}

/// One account.
pub struct Core {
    profile: String,
    env: Env,
    state: Mutex<State>,
    auth: watch::Sender<AuthState>,
    seq: AtomicU64,
    /// Numbers the `WaitCode` states: a code sent again looks like the one before.
    code_serial: AtomicU64,
    /// Serialises starting the client.
    start_gate: tokio::sync::Mutex<()>,
}

fn word(kind: ErrorKind, text: &str) -> Error {
    Error::new(kind, text)
}

impl Core {
    pub fn new(profile: &str, env: Env) -> Result<Arc<Self>> {
        if !crate::profile::valid_name(profile) {
            return Err(word(
                ErrorKind::InvalidInput,
                "Telegram needs a profile name of letters, digits, - and _",
            ));
        }
        Ok(Arc::new(Self {
            profile: profile.to_string(),
            env,
            state: Mutex::new(State::default()),
            auth: watch::channel(AuthState::Unknown).0,
            seq: AtomicU64::new(1),
            code_serial: AtomicU64::new(1),
            start_gate: tokio::sync::Mutex::new(()),
        }))
    }

    fn st(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    pub fn set_policy(&self, policy: SecurityPolicy) {
        let mut st = self.st();
        st.policy = policy;
        // Fail closed: a connection that is up when the rule changes is closed.
        if policy.require_quantum_safe
            && let Some(run) = st.run.take()
        {
            run.close();
        }
    }

    pub fn set_privacy(&self, settings: &PrivacySettings) {
        self.st().privacy = settings.clone();
    }

    pub fn privacy(&self) -> PrivacySettings {
        self.st().privacy.clone()
    }

    /// Telegram's MTProto is not post-quantum: a person who requires that
    /// gets no connection at all.
    fn check_policy(&self) -> Result<()> {
        if self.st().policy.require_quantum_safe {
            return Err(word(
                ErrorKind::InsecureConnection,
                "Telegram does not use post-quantum key exchange, which your security settings require",
            ));
        }
        Ok(())
    }

    // ---- the client ----

    fn db_dir(&self) -> Option<PathBuf> {
        self.env
            .root
            .as_deref()
            .map(|r| profile_data(r, &self.profile))
    }

    /// Whether a sign-in was stored for this profile.
    pub fn has_stored_sign_in(&self) -> bool {
        self.env
            .root
            .as_deref()
            .is_some_and(|r| crate::profile::marker(r, &self.profile).is_file())
    }

    /// Starts the TDLib client if it does not run. Reads the credentials and
    /// prepares the encrypted database first; nothing touches TDLib when
    /// either fails.
    async fn start(self: &Arc<Self>) -> Result<Arc<Run>> {
        self.check_policy()?;
        let _gate = self.start_gate.lock().await;
        if let Some(run) = self.st().run.clone() {
            return Ok(run);
        }
        let credentials = self.env.credentials.credentials()?;
        // A proxy setting that does not check out stops everything here.
        let proxy = self.env.proxy.as_ref().map(apply_proxy).transpose()?;
        let dir = self.db_dir().ok_or_else(|| {
            word(
                ErrorKind::Unsupported,
                "There is no data directory for Telegram",
            )
        })?;
        let (key, memory_only) = self.database_key(&dir)?;
        crate::profile::private_dir(&dir)?;
        let files = dir.join("files");
        let params = json!({
            "@type": "setTdlibParameters",
            "use_test_dc": false,
            "database_directory": dir,
            "files_directory": files,
            "database_encryption_key": key,
            "use_file_database": true,
            "use_chat_info_database": true,
            "use_message_database": true,
            "use_secret_chats": true,
            "api_id": credentials.api_id,
            "api_hash": credentials.api_hash.expose(),
            "system_language_code": "en",
            "device_model": "Desktop",
            "system_version": "",
            // TDLib refuses an empty version: major and minor only, not the exact release.
            "application_version": concat!(
                env!("CARGO_PKG_VERSION_MAJOR"),
                ".",
                env!("CARGO_PKG_VERSION_MINOR")
            ),
        });
        let td = (self.env.td)()?;
        let stop = Arc::new(AtomicBool::new(false));
        let run = Arc::new(Run {
            td: td.clone(),
            pending: Mutex::new(HashMap::new()),
            stop: stop.clone(),
        });
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let poll = self.env.timing.poll;
        let reader_stop = stop;
        std::thread::Builder::new()
            .name("telegram-td".into())
            .spawn(move || {
                while !reader_stop.load(Ordering::Relaxed) {
                    if let Some(text) = td.receive(poll)
                        && tx.send(text).is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|_| word(ErrorKind::Service, "Cannot start the Telegram reader"))?;
        {
            let mut st = self.st();
            st.params = Some(params);
            st.db_key = Some(key);
            st.memory_only = memory_only;
            st.failure = None;
            st.proxy_pending = proxy.is_some();
            st.proxy = proxy;
            st.held = None;
            st.run = Some(run.clone());
        }
        self.auth.send_replace(AuthState::Unknown);
        let weak: Weak<Self> = Arc::downgrade(self);
        let task_run = run.clone();
        tokio::spawn(async move {
            while let Some(text) = rx.recv().await {
                let Some(core) = weak.upgrade() else { break };
                core.dispatch(&task_run, &text);
            }
        });
        Ok(run)
    }

    /// The database key of this profile and whether it is memory only. With a
    /// key in the keyring the database is reused; without one nothing can be
    /// opened, so what is on disk is removed and a new key is made. A stored
    /// sign-in without a reachable keyring keeps the database closed.
    fn database_key(&self, dir: &Path) -> Result<(String, bool)> {
        let store = &self.env.key_store;
        match store.get() {
            Ok(Some(key)) if store.is_keyring() && dir.is_dir() => return Ok((key, false)),
            // A marker is written only with the key in the keyring: the key is
            // there, the keyring is just not reachable now.
            Ok(_) if !store.is_keyring() && self.has_stored_sign_in() => {
                return Err(word(
                    ErrorKind::Service,
                    "The keyring is not available; the Telegram database stays closed",
                ));
            }
            Ok(_) => {}
            Err(_) => {
                return Err(word(
                    ErrorKind::Service,
                    "The keyring could not be read; the Telegram database stays closed",
                ));
            }
        }
        // A database whose key is gone cannot be opened.
        let _ = std::fs::remove_dir_all(dir);
        let key = crate::secret::new_database_key()?;
        let keep = store.is_keyring() && store.set(&key).is_ok();
        Ok((key, !keep))
    }

    /// Stops the client (the backend was dropped or the policy changed).
    pub fn shutdown(&self) {
        if let Some(run) = self.st().run.take() {
            run.close();
        }
    }

    async fn call(&self, request: Value) -> Result<Value> {
        self.call_for(request, self.env.timing.request).await
    }

    /// Like [`call`](Self::call), waiting up to `wait` for the answer.
    async fn call_for(&self, request: Value, wait: Duration) -> Result<Value> {
        let run = self
            .st()
            .run
            .clone()
            .ok_or_else(|| word(ErrorKind::NotSignedIn, "Telegram is not running"))?;
        run.call(&self.seq, request, wait).await
    }

    // ---- what comes in ----

    fn dispatch(self: &Arc<Self>, run: &Arc<Run>, text: &str) {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if let Some(extra) = v["@extra"].as_u64() {
            if let Some(tx) = run.pending().remove(&extra) {
                let _ = tx.send(v);
            }
            return;
        }
        self.update(run, &v);
    }

    fn emit(st: &mut State, event: &Event) {
        st.subs.retain(|s| s.send(event.clone()).is_ok());
    }

    fn name_of(st: &State, user: Option<i64>, chat: Option<i64>) -> String {
        user.and_then(|u| st.users.get(&u).cloned())
            .or_else(|| {
                chat.and_then(|c| {
                    st.chats
                        .get(&c)
                        .and_then(|c| c["title"].as_str().map(str::to_string))
                })
            })
            .unwrap_or_default()
    }

    fn convert(st: &mut State, m: &Value) -> Option<Message> {
        // `updatePoll` names a poll by its own id: remember whose message it is.
        if let (Some(poll), Some(chat), Some(id)) = (
            decode::poll_id(&m["content"]),
            num(&m["chat_id"]),
            num(&m["id"]),
        ) {
            if st.polls.len() >= MAX_POLLS {
                st.polls.clear();
            }
            st.polls.insert(poll, (chat, id));
        }
        let st = &*st;
        decode::message(m, st.me.as_ref().map(|m| m.id), &|u, c| {
            Self::name_of(st, u, c)
        })
    }

    #[allow(clippy::too_many_lines)] // one arm per update TDLib sends
    fn update(self: &Arc<Self>, run: &Arc<Run>, v: &Value) {
        // What a client says after it was replaced or closed by us is stale.
        if !self.st().run.as_ref().is_some_and(|r| Arc::ptr_eq(r, run)) {
            return;
        }
        match kind(v) {
            "updateAuthorizationState" => {
                let mut state = decode::auth_state(&v["authorization_state"]);
                if let AuthState::WaitCode { serial, .. } = &mut state {
                    *serial = self.code_serial.fetch_add(1, Ordering::Relaxed);
                }
                match state {
                    AuthState::WaitParameters | AuthState::WaitEncryptionKey => {
                        let core = self.clone();
                        let run = run.clone();
                        let first = state == AuthState::WaitParameters;
                        tokio::spawn(async move { core.init(&run, first).await });
                    }
                    AuthState::Ready => {
                        let core = self.clone();
                        tokio::spawn(async move { core.no_auto_download().await });
                    }
                    AuthState::Closed => {
                        self.st().run = None;
                        run.stop();
                    }
                    _ => {}
                }
                self.publish(state);
            }
            "updateConnectionState" => {
                if let Some(c) = decode::connection_state(&v["state"]) {
                    let mut st = self.st();
                    if st.connection != Some(c) {
                        st.connection = Some(c);
                        Self::emit(&mut st, &Event::Connection(c));
                    }
                }
            }
            "updateUser" => {
                let u = &v["user"];
                if let Some(id) = num(&u["id"]) {
                    self.st().users.insert(id, decode::user_name(u));
                }
            }
            "updateUserStatus" => {
                let Some(id) = num(&v["user_id"]) else { return };
                let mut st = self.st();
                if st.privacy.feature_enabled(feature::PRESENCE) {
                    let event = Event::Presence {
                        account: AccountId(id.to_string()),
                        presence: decode::presence(&v["status"]),
                    };
                    Self::emit(&mut st, &event);
                }
            }
            "updateNewChat" => {
                if let Some(id) = num(&v["chat"]["id"]) {
                    self.st().chats.insert(id, v["chat"].clone());
                }
            }
            "updateChatTitle" => self.patch_chat(v, "title", "title"),
            "updateChatNotificationSettings" => {
                self.patch_chat(v, "notification_settings", "notification_settings");
            }
            "updateChatIsMarkedAsUnread" => {
                let Some(chat) = num(&v["chat_id"]) else {
                    return;
                };
                self.patch_chat(v, "is_marked_as_unread", "is_marked_as_unread");
                let mut st = self.st();
                let count = st.chats.get(&chat).map(decode::unread_count);
                if let Some(count) = count {
                    let event = Event::Unread {
                        conversation: ConversationId(chat.to_string()),
                        count,
                    };
                    Self::emit(&mut st, &event);
                }
            }
            "updateChatLastMessage" => self.patch_chat(v, "last_message", "last_message"),
            "updateChatReadInbox" => {
                let (Some(chat), Some(count)) = (num(&v["chat_id"]), num(&v["unread_count"]))
                else {
                    return;
                };
                let mut st = self.st();
                if let Some(c) = st.chats.get_mut(&chat) {
                    c["unread_count"] = json!(count);
                    c["last_read_inbox_message_id"] = v["last_read_inbox_message_id"].clone();
                }
                let event = Event::Unread {
                    conversation: ConversationId(chat.to_string()),
                    count: st.chats.get(&chat).map_or_else(
                        || u32::try_from(count.max(0)).unwrap_or(u32::MAX),
                        decode::unread_count,
                    ),
                };
                Self::emit(&mut st, &event);
            }
            // A call is only a hint: this program takes no part in Telegram calls (nothing of
            // TDLib's call API is used).
            "updateNewCall" | "updateCall" => {
                let mut st = self.st();
                let names = st.users.clone();
                let name = |u: i64| names.get(&u).cloned().unwrap_or_default();
                if let Some(n) = calls::from_update(v, &mut st.calls, &name) {
                    Self::emit(
                        &mut st,
                        &Event::Call(whinchat_protocol::CallEvent::Notice(n)),
                    );
                }
            }
            "updateNewMessage" => {
                // A message that is still being sent shows up when it is sent.
                if !v["message"]["sending_state"].is_null() {
                    return;
                }
                let mut st = self.st();
                let name = |u: i64| st.users.get(&u).cloned().unwrap_or_default();
                if let Some(n) = calls::from_message(&v["message"], &name) {
                    Self::emit(
                        &mut st,
                        &Event::Call(whinchat_protocol::CallEvent::Notice(n)),
                    );
                }
                if let Some(m) = Self::convert(&mut st, &v["message"]) {
                    Self::emit(&mut st, &Event::Message(m));
                }
            }
            "updateMessageSendSucceeded" => {
                let Some(old) = num(&v["old_message_id"]) else {
                    return;
                };
                let mut st = self.st();
                Self::finish_send(&mut st, old, Ok(()));
                if let Some(m) = Self::convert(&mut st, &v["message"]) {
                    Self::emit(&mut st, &Event::Message(m));
                }
            }
            "updateMessageSendFailed" => {
                let Some(old) = num(&v["old_message_id"]) else {
                    return;
                };
                let err = decode::td_error(&v["error"]);
                let mut st = self.st();
                // Nobody waits any more (the call returned it as queued): the person
                // sees the message as failed, not as sent.
                if !Self::finish_send(&mut st, old, Err(err))
                    && let Some(mut m) = Self::convert(&mut st, &v["message"])
                {
                    m.failed = true;
                    Self::emit(&mut st, &Event::Message(m));
                }
            }
            "updateMessageEdited" => {
                let (Some(chat), Some(msg)) = (num(&v["chat_id"]), num(&v["message_id"])) else {
                    return;
                };
                // The update carries no content: fetch the message.
                let core = self.clone();
                tokio::spawn(async move { core.announce_edit(chat, msg).await });
            }
            "updateDeleteMessages" => {
                if !v["is_permanent"].as_bool().unwrap_or(false)
                    || v["from_cache"].as_bool().unwrap_or(false)
                {
                    return;
                }
                let Some(chat) = num(&v["chat_id"]) else {
                    return;
                };
                let mut st = self.st();
                for id in v["message_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(num)
                {
                    let event = Event::MessageDeleted {
                        conversation: ConversationId(chat.to_string()),
                        message: MessageId(id.to_string()),
                    };
                    Self::emit(&mut st, &event);
                }
            }
            "updatePoll" => {
                let mut st = self.st();
                let known = num(&v["poll"]["id"]).and_then(|id| st.polls.get(&id).copied());
                if let (Some((chat, msg)), Some(poll)) = (known, decode::poll(&v["poll"])) {
                    let event = Event::PollChanged {
                        conversation: ConversationId(chat.to_string()),
                        message: MessageId(msg.to_string()),
                        poll,
                    };
                    Self::emit(&mut st, &event);
                }
            }
            "updateMessageInteractionInfo" => {
                let (Some(chat), Some(msg)) = (num(&v["chat_id"]), num(&v["message_id"])) else {
                    return;
                };
                let mut st = self.st();
                if st.privacy.feature_enabled(feature::REACTIONS) {
                    let event = Event::ReactionsChanged {
                        conversation: ConversationId(chat.to_string()),
                        message: MessageId(msg.to_string()),
                        reactions: decode::reactions(&v["interaction_info"]),
                    };
                    Self::emit(&mut st, &event);
                }
            }
            _ => {}
        }
    }

    /// Shows an authorization state, unless the proxy is still being set.
    fn publish(&self, state: AuthState) {
        if state.is_settled() && state != AuthState::Closed {
            let mut st = self.st();
            if st.proxy_pending {
                st.held = Some(state);
                return;
            }
        }
        self.auth.send_replace(state);
    }

    fn patch_chat(&self, v: &Value, from: &str, to: &str) {
        if let Some(chat) = num(&v["chat_id"])
            && let Some(c) = self.st().chats.get_mut(&chat)
        {
            c[to] = v[from].clone();
        }
    }

    /// Hands the outcome of a send to its waiting call; `false` when nobody waits.
    fn finish_send(st: &mut State, old: i64, result: Result<()>) -> bool {
        if let Some(tx) = st.sends.remove(&old) {
            let _ = tx.send(result);
            true
        } else {
            st.done.push_back((old, result));
            while st.done.len() > 256 {
                st.done.pop_front();
            }
            false
        }
    }

    async fn announce_edit(self: Arc<Self>, chat: i64, msg: i64) {
        let Ok(m) = self
            .call(json!({"@type": "getMessage", "chat_id": chat, "message_id": msg}))
            .await
        else {
            return;
        };
        let mut st = self.st();
        if let Some(mut m) = Self::convert(&mut st, &m) {
            m.edited = true;
            Self::emit(&mut st, &Event::MessageEdited(m));
        }
    }

    /// Answers the two set-up steps of TDLib's authorization.
    async fn init(self: Arc<Self>, run: &Arc<Run>, first: bool) {
        let request = {
            let mut st = self.st();
            if first {
                // Sent once; the API hash does not stay in memory longer.
                st.params.take()
            } else {
                st.db_key
                    .as_ref()
                    .map(|k| json!({"@type": "checkDatabaseEncryptionKey", "encryption_key": k}))
            }
        };
        let Some(request) = request else { return };
        if first && let Err(e) = self.check_version(run).await {
            return self.fail(e);
        }
        let sent = run.call(&self.seq, request, self.env.timing.request).await;
        let sent = match sent {
            // The proxy goes first of everything, before the person is asked for anything.
            Ok(_) if first => self.set_proxy(run).await,
            other => other.map(|_| ()),
        };
        if let Err(e) = sent {
            // TDLib refuses a wrong API id or hash here (and a wrong database key).
            self.fail(if first && e.kind() == ErrorKind::InvalidInput {
                word(
                    ErrorKind::SignInBlocked,
                    "Telegram refused the API id or the API hash (see docs/telegram.md)",
                )
            } else {
                e
            });
        }
    }

    /// Sends the proxy request, if there is one, and lets the held state through.
    async fn set_proxy(&self, run: &Arc<Run>) -> Result<()> {
        let request = self.st().proxy.take();
        if let Some(request) = request {
            run.call(&self.seq, request, self.env.timing.request)
                .await?;
        }
        let held = {
            let mut st = self.st();
            st.proxy_pending = false;
            st.held.take()
        };
        if let Some(state) = held {
            self.auth.send_replace(state);
        }
        Ok(())
    }

    async fn check_version(&self, run: &Arc<Run>) -> Result<()> {
        let v = run
            .call(
                &self.seq,
                json!({"@type": "getOption", "name": "version"}),
                self.env.timing.request,
            )
            .await?;
        if let Some(found) = v["value"].as_str().and_then(parse_version)
            && found < MIN_VERSION
        {
            return Err(word(
                ErrorKind::Unsupported,
                "The installed TDLib is too old (1.8.21 or newer is needed)",
            ));
        }
        Ok(())
    }

    /// A failure while the client starts: the waiting sign-in reports it.
    fn fail(&self, e: Error) {
        {
            let mut st = self.st();
            st.failure = Some(e);
            if let Some(run) = st.run.take() {
                run.close();
            }
        }
        self.auth.send_replace(AuthState::Closed);
    }

    // ---- authorization ----

    async fn wait_for(
        &self,
        wait: Duration,
        pred: impl Fn(&AuthState) -> bool,
    ) -> Result<AuthState> {
        let mut rx = self.auth.subscribe();
        let r = tokio::time::timeout(wait, rx.wait_for(|s| pred(s))).await;
        let state = match r {
            Ok(Ok(s)) => s.clone(),
            Ok(Err(_)) => AuthState::Closed,
            Err(_) => {
                return Err(word(ErrorKind::Network, "Telegram did not answer in time"));
            }
        };
        if state == AuthState::Closed {
            return Err(self
                .st()
                .failure
                .take()
                .unwrap_or_else(|| word(ErrorKind::Service, "The Telegram client was closed")));
        }
        Ok(state)
    }

    fn prompt(&self, step: &str, wait: u32, hint: &str) -> SignInPrompt {
        SignInPrompt {
            id: self.st().sign_in,
            method: SignInMethod::DeviceCode,
            url: String::new(),
            user_code: Some(step.to_string()),
            // The code step: seconds until Telegram sends another code.
            expires_in_secs: (wait > 0).then_some(u64::from(wait)),
            needs_response: true,
            hint: hint.to_string(),
        }
    }

    /// The prompt for what TDLib waits for.
    fn prompt_for(&self, state: &AuthState) -> Result<SignInPrompt> {
        match state {
            AuthState::WaitPhone => Ok(self.prompt("phone", 0, "")),
            AuthState::WaitCode { timeout, .. } => Ok(self.prompt("code", *timeout, "")),
            AuthState::WaitPassword { hint } => Ok(self.prompt("password", 0, hint)),
            AuthState::Unsupported(why) => Err(word(ErrorKind::SignInBlocked, why)),
            AuthState::Ready => Err(word(ErrorKind::InvalidInput, "Already signed in")),
            _ => Err(word(ErrorKind::Service, "Telegram is not ready to sign in")),
        }
    }

    pub async fn begin_sign_in(self: &Arc<Self>) -> Result<SignInPrompt> {
        self.start().await?;
        self.st().sign_in += 1;
        let state = self
            .wait_for(self.env.timing.step, AuthState::is_settled)
            .await?;
        self.prompt_for(&state)
    }

    pub async fn continue_sign_in(
        self: &Arc<Self>,
        prompt: &SignInPrompt,
        input: &str,
    ) -> Result<SignInOutcome> {
        self.check_policy()?;
        let before = self.auth.borrow().clone();
        let step = prompt.user_code.as_deref().unwrap_or("");
        if prompt.id != self.st().sign_in {
            return Err(word(
                ErrorKind::InvalidInput,
                "This sign-in is no longer current",
            ));
        }
        let request = match (&before, step) {
            (AuthState::WaitPhone, "phone") => {
                let phone = decode::clean_phone(input).ok_or_else(|| {
                    word(
                        ErrorKind::InvalidInput,
                        "That is not a phone number (with country code, for example +49...)",
                    )
                })?;
                json!({"@type": "setAuthenticationPhoneNumber", "phone_number": phone,
                    "settings": {"@type": "phoneNumberAuthenticationSettings",
                        "allow_flash_call": false, "allow_missed_call": false,
                        "is_current_phone_number": false, "allow_sms_retriever_api": false}})
            }
            // Not digits, so never a code: asks Telegram to send the code again.
            (AuthState::WaitCode { .. }, "code") if input.trim().eq_ignore_ascii_case("resend") => {
                json!({"@type": "resendAuthenticationCode"})
            }
            (AuthState::WaitCode { .. }, "code") => {
                let code = decode::clean_code(input)
                    .ok_or_else(|| word(ErrorKind::InvalidInput, "The code is digits only"))?;
                json!({"@type": "checkAuthenticationCode", "code": code})
            }
            (AuthState::WaitPassword { .. }, "password") => {
                if input.is_empty() {
                    return Err(word(ErrorKind::InvalidInput, "The password is empty"));
                }
                json!({"@type": "checkAuthenticationPassword", "password": input})
            }
            _ => {
                return Err(word(
                    ErrorKind::InvalidInput,
                    "The sign-in is not at this step",
                ));
            }
        };
        self.call(request).await?;
        let next = self
            .wait_for(self.env.timing.step, |s| s.is_settled() && *s != before)
            .await?;
        match next {
            AuthState::Ready => Ok(SignInOutcome::Done(self.finish_sign_in().await?)),
            AuthState::WaitPhone => Err(word(
                ErrorKind::SignInExpired,
                "Telegram started the sign-in over; enter the phone number again",
            )),
            other => Ok(SignInOutcome::Next(self.prompt_for(&other)?)),
        }
    }

    /// The signed-in account; remembers that this profile is signed in.
    async fn finish_sign_in(&self) -> Result<Account> {
        let me = self.load_me().await?;
        if !self.st().memory_only
            && let Some(root) = &self.env.root
        {
            crate::profile::write_marker(root, &self.profile)?;
        }
        Ok(me)
    }

    async fn load_me(&self) -> Result<Account> {
        let known = self.st().me.as_ref().map(|m| (m.id, m.name.clone()));
        let (id, name) = if let Some(k) = known {
            k
        } else {
            let u = self.call(json!({"@type": "getMe"})).await?;
            let id = num(&u["id"])
                .ok_or_else(|| word(ErrorKind::Service, "Telegram sent no account"))?;
            let name = decode::user_name(&u);
            let mut st = self.st();
            st.users.insert(id, name.clone());
            st.me = Some(Me {
                id,
                name: name.clone(),
            });
            (id, name)
        };
        Ok(Account {
            id: AccountId(id.to_string()),
            display_name: name,
            kind: AccountKind::Personal,
            active: true,
        })
    }

    /// The signed-in accounts: the stored one, once TDLib opened its database.
    pub async fn accounts(self: &Arc<Self>) -> Result<Vec<Account>> {
        if !self.has_stored_sign_in() && self.auth.borrow().clone() != AuthState::Ready {
            return Ok(Vec::new());
        }
        self.start().await?;
        match self
            .wait_for(self.env.timing.step, AuthState::is_settled)
            .await?
        {
            AuthState::Ready => Ok(vec![self.load_me().await?]),
            // The database asks for the phone number: the session is gone.
            AuthState::WaitPhone | AuthState::WaitCode { .. } | AuthState::WaitPassword { .. } => {
                Err(word(
                    ErrorKind::SessionExpired,
                    "The Telegram sign-in ended; sign in again",
                ))
            }
            _ => Ok(Vec::new()),
        }
    }

    /// The client is signed in as `account`.
    pub async fn ready(self: &Arc<Self>, account: &AccountId) -> Result<()> {
        self.check_policy()?;
        let me = self.accounts().await?;
        match me.first() {
            None => Err(word(ErrorKind::NotSignedIn, "Not signed in to Telegram")),
            Some(a) if a.id != *account => {
                Err(word(ErrorKind::NotFound, "That account is not signed in"))
            }
            Some(_) => Ok(()),
        }
    }

    pub async fn sign_out(self: &Arc<Self>, account: &AccountId) -> Result<()> {
        self.ready(account).await?;
        // The server session ends with `logOut`; offline it may fail, and the
        // local data goes in any case.
        let _ = self.call(json!({"@type": "logOut"})).await;
        let _ = self
            .wait_for(Duration::from_secs(5), |s| *s == AuthState::Closed)
            .await;
        self.shutdown();
        self.forget();
        Ok(())
    }

    /// Removes what is stored for this profile.
    pub fn forget(&self) {
        if let Some(root) = &self.env.root {
            // The database, the marker and the staging folder.
            crate::profile::remove_profile(root, &self.profile);
        }
        let _ = self.env.key_store.delete();
        let mut st = self.st();
        st.me = None;
        st.chats.clear();
        st.users.clear();
    }

    // ---- reading ----

    pub async fn conversations(
        self: &Arc<Self>,
        account: &AccountId,
        limit: usize,
    ) -> Result<Vec<Conversation>> {
        self.ready(account).await?;
        let limit = limit.clamp(1, MAX_CHATS);
        // `getChats` lists what TDLib has loaded: ask it to load the first page
        // (404 says every chat is loaded already).
        match self
            .call(json!({"@type": "loadChats", "chat_list": {"@type": "chatListMain"}, "limit": limit}))
            .await
        {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let list = self
            .call(json!({"@type": "getChats", "chat_list": {"@type": "chatListMain"}, "limit": limit}))
            .await?;
        self.chats_of(&list).await
    }

    /// One page of the main chat list. TDLib hands out the first `n` chats it has loaded
    /// (`getChats`) and loads the next ones on request (`loadChats`, which keeps to the
    /// service's limits): a page at offset `o` loads up to `o + limit` and cuts from there.
    /// The cursor is the offset.
    pub async fn conversations_page(
        self: &Arc<Self>,
        account: &AccountId,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<ConversationPage> {
        self.ready(account).await?;
        let limit = limit.clamp(1, MAX_CHATS);
        // The cursor check of the protocol (offset text) with an empty list: only the offset.
        let start = match cursor {
            None => 0,
            Some(c) => c
                .parse::<usize>()
                .ok()
                .filter(|o| c.bytes().all(|b| b.is_ascii_digit()) && *o <= MAX_PAGED_CHATS)
                .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "not a page cursor"))?,
        };
        let want = (start + limit).min(MAX_PAGED_CHATS);
        // 404: every chat is loaded already. TDLib may load fewer than asked for.
        let all_loaded = match self
            .call(json!({"@type": "loadChats", "chat_list": {"@type": "chatListMain"}, "limit": limit}))
            .await
        {
            Err(e) if e.kind() == ErrorKind::NotFound => true,
            Err(e) => return Err(e),
            Ok(_) => false,
        };
        let list = self
            .call(
                json!({"@type": "getChats", "chat_list": {"@type": "chatListMain"}, "limit": want}),
            )
            .await?;
        let ids: Vec<i64> = list["chat_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(num)
            .collect();
        let got = ids.len();
        let page = json!({"chat_ids": ids.into_iter().skip(start).collect::<Vec<_>>()});
        let conversations = self.chats_of(&page).await?;
        // Full: there may be more (TDLib loads them on the next call). Short: the end only when
        // TDLib says all are loaded, else it goes on after what came (no false end).
        let next = if got >= want {
            (want < MAX_PAGED_CHATS).then(|| want.to_string())
        } else if !all_loaded && got > start {
            Some(got.to_string())
        } else {
            None
        };
        Ok(ConversationPage {
            conversations,
            next,
        })
    }

    /// The chats whose title matches `query`, found by the service among the account's chats
    /// (`searchChatsOnServer`; the query goes to Telegram).
    pub async fn search_conversations(
        self: &Arc<Self>,
        account: &AccountId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Conversation>> {
        self.ready(account).await?;
        let query: String = query.chars().take(MAX_QUERY).collect();
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let list = self
            .call(json!({"@type": "searchChatsOnServer", "query": query, "limit": limit.clamp(1, MAX_CHATS)}))
            .await?;
        self.chats_of(&list).await
    }

    /// The chats a `chats` object names, decoded (`getChat` for those not known yet).
    async fn chats_of(self: &Arc<Self>, list: &Value) -> Result<Vec<Conversation>> {
        let mut out = Vec::new();
        for id in list["chat_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(num)
        {
            let cached = self.st().chats.get(&id).cloned();
            let chat = if let Some(c) = cached {
                c
            } else {
                let c = self
                    .call(json!({"@type": "getChat", "chat_id": id}))
                    .await?;
                self.st().chats.insert(id, c.clone());
                c
            };
            let me = self.st().me.as_ref().map(|m| m.id);
            out.extend(decode::conversation(&chat, me));
        }
        Ok(out)
    }

    pub async fn messages(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        limit: usize,
    ) -> Result<Vec<Message>> {
        self.ready(account).await?;
        let chat = chat_id(conversation)?;
        let limit = limit.clamp(1, MAX_MESSAGES);
        let mut raw: Vec<Value> = Vec::new();
        let mut from = 0_i64;
        // TDLib may answer with fewer messages than asked while it loads the
        // rest, so ask again from the oldest one until the window is full.
        for _ in 0..10 {
            let want = limit - raw.len();
            let batch = self
                .call(
                    json!({"@type": "getChatHistory", "chat_id": chat, "from_message_id": from,
                    "offset": 0, "limit": want, "only_local": false}),
                )
                .await?;
            let list = batch["messages"].as_array().cloned().unwrap_or_default();
            let Some(oldest) = list.last().and_then(|m| num(&m["id"])) else {
                break;
            };
            // With `offset` 0 TDLib includes `from_message_id` itself: drop what is known.
            let known = raw.len();
            raw.extend(
                list.into_iter()
                    .filter(|m| from == 0 || num(&m["id"]).is_some_and(|id| id < from))
                    .take(want),
            );
            if raw.len() >= limit || raw.len() == known {
                break;
            }
            from = oldest;
        }
        let mut st = self.st();
        let mut out: Vec<Message> = raw
            .iter()
            .filter_map(|m| Self::convert(&mut st, m))
            .collect();
        out.reverse();
        Ok(out)
    }

    pub async fn mark_read(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
    ) -> Result<()> {
        self.ready(account).await?;
        if !self.privacy().read_receipts {
            return Ok(());
        }
        let chat = chat_id(conversation)?;
        let last = self
            .st()
            .chats
            .get(&chat)
            .and_then(|c| num(&c["last_message"]["id"]));
        let Some(last) = last else { return Ok(()) };
        self.call(
            json!({"@type": "viewMessages", "chat_id": chat, "message_ids": [last],
            "source": {"@type": "messageSourceChatHistory"}, "force_read": true}),
        )
        .await?;
        Ok(())
    }

    /// Marks the chat as unread, or as read again (`toggleChatIsMarkedAsUnread`): the flag
    /// every Telegram app shows as a dot. No read receipt.
    pub async fn mark_unread(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        unread: bool,
    ) -> Result<()> {
        self.ready(account).await?;
        self.call(json!({"@type": "toggleChatIsMarkedAsUnread",
            "chat_id": chat_id(conversation)?, "is_marked_as_unread": unread}))
            .await?;
        Ok(())
    }

    /// Mutes the chat for a time (`setChatNotificationSettings` with `mute_for` in seconds;
    /// TDLib takes more than a year as "for good"), or unmutes it. The other notification
    /// choices of the chat stay as they are.
    pub async fn set_muted(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        mute: MuteSetting,
    ) -> Result<()> {
        self.ready(account).await?;
        let chat = chat_id(conversation)?;
        let seconds = match mute {
            MuteSetting::Off => 0,
            MuteSetting::Forever => MUTE_FOREVER_SECS,
            MuteSetting::Until(ms) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
                // At least a second, so that a mute that is about to end is still one.
                i64::try_from(ms.saturating_sub(now) / 1000)
                    .unwrap_or(MUTE_FOREVER_SECS)
                    .clamp(1, MUTE_FOREVER_SECS)
            }
            _ => return Err(word(ErrorKind::Unsupported, "Unknown mute setting")),
        };
        let mut settings = self
            .st()
            .chats
            .get(&chat)
            .map(|c| c["notification_settings"].clone())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        settings["@type"] = json!("chatNotificationSettings");
        settings["use_default_mute_for"] = json!(false);
        settings["mute_for"] = json!(seconds);
        self.call(
            json!({"@type": "setChatNotificationSettings", "chat_id": chat,
            "notification_settings": settings}),
        )
        .await?;
        Ok(())
    }

    pub async fn events(
        self: &Arc<Self>,
        account: &AccountId,
    ) -> Result<mpsc::UnboundedReceiver<Event>> {
        self.ready(account).await?;
        // shortcut: unbounded queue per subscriber; the host's IPC server
        // drains it and resyncs a stalled client, so it stays small. Bound it if
        // another consumer than the IPC server ever subscribes.
        let (tx, rx) = mpsc::unbounded_channel();
        let mut st = self.st();
        if let Some(c) = st.connection {
            let _ = tx.send(Event::Connection(c));
        }
        st.subs.push(tx);
        Ok(rx)
    }

    // ---- writing ----

    fn check_text(text: &str) -> Result<()> {
        if text.trim().is_empty() {
            return Err(word(ErrorKind::InvalidInput, "The message is empty"));
        }
        if text.chars().count() > MAX_TEXT_CHARS {
            return Err(word(
                ErrorKind::InvalidInput,
                "The message is too long for Telegram",
            ));
        }
        Ok(())
    }

    fn content(msg: &OutgoingMessage) -> Result<Value> {
        let formatted = decode::to_formatted_message(msg).map_err(|e| match e {
            crate::rich::Refused::Mention => {
                word(ErrorKind::InvalidInput, "A mention does not fit the text")
            }
            crate::rich::Refused::TooMuchFormatting => word(
                ErrorKind::InvalidInput,
                "The message has too much formatting for Telegram",
            ),
        })?;
        Self::check_text(formatted["text"].as_str().unwrap_or_default())?;
        Ok(json!({"@type": "inputMessageText", "text": formatted}))
    }

    pub async fn send(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        message: &OutgoingMessage,
    ) -> Result<()> {
        self.ready(account).await?;
        let chat = chat_id(conversation)?;
        let content = Self::content(message)?;
        let mut request = json!({"@type": "sendMessage", "chat_id": chat,
            "input_message_content": content});
        if let Some(reply) = &message.reply_to {
            request["reply_to"] = json!({"@type": "inputMessageReplyToMessage",
                "message_id": message_id(reply)?});
        }
        self.deliver(request, self.env.timing.confirm).await?;
        Ok(())
    }

    /// Hands a `sendMessage` to TDLib and waits up to `wait` for Telegram to
    /// confirm it. `Ok(true)`: sent. `Ok(false)`: not confirmed yet (offline):
    /// TDLib keeps the message and sends it as soon as it can, and it then
    /// arrives as an event.
    async fn deliver(&self, request: Value, wait: Duration) -> Result<bool> {
        let sent = self.call(request).await?;
        if kind(&sent["sending_state"]) == "messageSendingStateFailed" {
            return Err(decode::td_error(&sent["sending_state"]["error"]));
        }
        let (Some(temp), true) = (
            num(&sent["id"]),
            kind(&sent["sending_state"]) == "messageSendingStatePending",
        ) else {
            return Ok(true);
        };
        let rx = {
            let mut st = self.st();
            if let Some(i) = st.done.iter().position(|(id, _)| *id == temp) {
                return st
                    .done
                    .remove(i)
                    .map_or(Ok(true), |(_, r)| r.map(|()| true));
            }
            let (tx, rx) = oneshot::channel();
            st.sends.insert(temp, tx);
            rx
        };
        if let Ok(Ok(result)) = tokio::time::timeout(wait, rx).await {
            return result.map(|()| true);
        }
        self.st().sends.remove(&temp);
        Ok(false)
    }

    fn allow(&self, key: &str) -> Result<()> {
        if self.st().privacy.feature_enabled(key) {
            Ok(())
        } else {
            Err(word(
                ErrorKind::PermissionDenied,
                "This feature is switched off in the privacy settings",
            ))
        }
    }

    pub async fn edit(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        message: &MessageId,
        edit: &OutgoingMessage,
    ) -> Result<()> {
        self.allow(feature::EDIT)?;
        self.ready(account).await?;
        let content = Self::content(edit)?;
        self.call(
            json!({"@type": "editMessageText", "chat_id": chat_id(conversation)?,
            "message_id": message_id(message)?, "input_message_content": content}),
        )
        .await?;
        Ok(())
    }

    pub async fn delete(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        message: &MessageId,
    ) -> Result<()> {
        self.allow(feature::EDIT)?;
        self.ready(account).await?;
        self.call(
            json!({"@type": "deleteMessages", "chat_id": chat_id(conversation)?,
            "message_ids": [message_id(message)?], "revoke": true}),
        )
        .await?;
        Ok(())
    }

    pub async fn react(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        message: &MessageId,
        emoji: &str,
        action: ReactionAction,
    ) -> Result<()> {
        self.allow(feature::REACTIONS)?;
        if emoji.is_empty() || emoji.chars().count() > 16 || emoji.chars().any(char::is_control) {
            return Err(word(ErrorKind::InvalidInput, "That is not an emoji"));
        }
        self.ready(account).await?;
        let reaction = json!({"@type": "reactionTypeEmoji", "emoji": emoji});
        let mut request = match action {
            ReactionAction::Add => json!({"@type": "addMessageReaction", "reaction_type": reaction,
                "is_big": false, "update_recent_reactions": true}),
            ReactionAction::Remove => {
                json!({"@type": "removeMessageReaction", "reaction_type": reaction})
            }
            _ => return Err(word(ErrorKind::Unsupported, "Unknown reaction action")),
        };
        request["chat_id"] = json!(chat_id(conversation)?);
        request["message_id"] = json!(message_id(message)?);
        self.call(request).await?;
        Ok(())
    }

    // ---- security ----

    pub fn security(
        &self,
        account: &AccountId,
        conversation: Option<&ConversationId>,
    ) -> Result<SecurityInfo> {
        let st = self.st();
        match &st.me {
            None => return Err(word(ErrorKind::NotSignedIn, "Not signed in to Telegram")),
            Some(m) if m.id.to_string() != account.0 => {
                return Err(word(ErrorKind::NotFound, "That account is not signed in"));
            }
            Some(_) => {}
        }
        let secret = conversation
            .and_then(|c| chat_id(c).ok())
            .and_then(|c| st.chats.get(&c))
            .is_some_and(decode::is_secret);
        Ok(SecurityInfo {
            transport: TransportInfo {
                // MTProto 2.0 is Telegram's own encrypted transport (not TLS):
                // it is authenticated with the data center's built-in public keys.
                secure: true,
                tls_version: Some("MTProto 2.0".into()),
                key_exchange: Some("Diffie-Hellman 2048 bit".into()),
                post_quantum: false,
                host: "Telegram data centers".into(),
            },
            end_to_end: if secret {
                EndToEndInfo {
                    enabled: true,
                    method: Some("MTProto 2.0 secret chat".into()),
                    post_quantum: false,
                    verification: Verification::Unverified,
                }
            } else {
                // A cloud chat is encrypted to Telegram, which can read it.
                EndToEndInfo {
                    enabled: false,
                    method: None,
                    post_quantum: false,
                    verification: Verification::NotApplicable,
                }
            },
        })
    }

    pub fn presence() -> Presence {
        Presence::Unknown
    }
}

fn chat_id(c: &ConversationId) -> Result<i64> {
    c.0.parse()
        .map_err(|_| word(ErrorKind::InvalidInput, "Not a Telegram conversation"))
}

fn message_id(m: &MessageId) -> Result<i64> {
    m.0.parse::<i64>()
        .ok()
        .filter(|i| *i > 0)
        .ok_or_else(|| word(ErrorKind::InvalidInput, "Not a Telegram message"))
}

/// `1.8.21` and `1.8.21-abcdef` as numbers.
pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let mut it = s.split(['.', '-']);
    let mut next = || it.next()?.parse().ok();
    Some((next()?, next()?, next()?))
}

/// `<root>/telegram/<profile>/db`: below the folder the host's sandbox gives to
/// the profile (and to nobody else).
pub fn profile_data(root: &Path, profile: &str) -> PathBuf {
    crate::profile::folder(root, profile).join("db")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse() {
        assert_eq!(parse_version("1.8.21"), Some((1, 8, 21)));
        assert_eq!(parse_version("1.8.50-abc"), Some((1, 8, 50)));
        assert_eq!(parse_version("1.8"), None);
        assert_eq!(parse_version("x.y.z"), None);
        assert!((1, 8, 5) < MIN_VERSION && (1, 8, 21) >= MIN_VERSION && (1, 9, 0) > MIN_VERSION);
    }
}
