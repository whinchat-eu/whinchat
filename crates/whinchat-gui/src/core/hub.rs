//! The hub: runs the backends' async work on the tokio runtime and feeds the
//! results into the [`State`]. The state sits behind a `std::sync::Mutex`,
//! locked for short, synchronous sections only, never across an `await`.
//!
//! One backend instance runs per account, created by the factory of its
//! backend. Instances share nothing.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use futures::StreamExt;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use whinchat_protocol::{
    Account, Backend, BackendFactory, ConnectionState, ErrorKind, Event, Presence, SignInMethod,
    SignInPrompt, option,
};

use super::rows::{AccountRow, AreaRow, ConvRow, MsgRow, SheetRow, TrafficRow};
use super::settings::{self, Settings};
use super::state::{AccState, Init, State, now_ms, presence_from_name};
use super::statussync::{self, Guard, Origin};
use super::store::{self, AccountMeta, StoreData};
use super::traffic::{self, TrafficEntry, TrafficLog};
use super::wipe;
use super::{BackendInfo, Command, CoreConfig, LocalPaths, Snapshot};

/// How many conversations and messages are asked for.
const LIMIT: usize = 50;

/// How long the service needs to show a new endpoint as online.
const PRESENCE_SETTLE: Duration = Duration::from_secs(2);

/// How often the traffic log is cut to 24 hours.
const PRUNE_EVERY: Duration = Duration::from_secs(600);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A sign-in that is under way: its instance exists, its account does not.
struct Fresh {
    backend: String,
    profile: String,
    server: Option<String>,
    instance: Arc<dyn Backend>,
}

#[derive(Default)]
struct Tasks {
    /// The event reader of each account.
    events: HashMap<String, JoinHandle<()>>,
    /// The running sign-in (begin and device-code wait, or the completion).
    sign_in: Option<JoinHandle<()>>,
    /// The instance of the running sign-in.
    fresh: Option<Arc<Fresh>>,
    /// The browser sign-in that waits for the address.
    prompt: Option<(Arc<Fresh>, SignInPrompt)>,
}

struct Inner {
    rt: Handle,
    factories: Vec<Arc<dyn BackendFactory>>,
    state: Mutex<State>,
    /// The running instance of each account, by account id.
    instances: Mutex<HashMap<String, Arc<dyn Backend>>>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    paths: LocalPaths,
    /// What the settings file holds; command-line overrides are not part of it.
    saved: Mutex<Settings>,
    tasks: Mutex<Tasks>,
    /// One at a time per account: starting it, and what it is told (policy,
    /// privacy). Later changes never overtake earlier ones.
    gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Held while a file is written, so writes do not overlap.
    io: Mutex<()>,
    /// Counts the wipes of the local data. A write or a start that began
    /// before one is dropped, so nothing of the old data comes back.
    epoch: AtomicU64,
    lang_env: Option<String>,
    /// What the status sync remembers of the presences the core set.
    sync: Mutex<Guard>,
    /// The origin of the monotonic clock of `sync`.
    started: std::time::Instant,
}

/// Every path `delete_all` removes: the files of the paths, what the
/// directories of `contents` hold now, and the stored state of each profile.
fn doomed_paths(paths: &LocalPaths, profiles: &[(String, String)]) -> Vec<PathBuf> {
    let mut doomed: Vec<PathBuf> = [&paths.settings, &paths.store, &paths.traffic]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    doomed.extend(paths.extra.iter().cloned());
    for dir in &paths.contents {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        doomed.extend(entries.map(|e| e.path()));
    }
    if let Some(dir) = &paths.profile_dir {
        doomed.extend(profiles.iter().filter_map(|(b, p)| dir(b, p)));
    }
    doomed
}

/// Counts a running request as `busy` until dropped, also when the task is
/// aborted.
struct Busy(Arc<Inner>);

impl Busy {
    fn new(inner: &Arc<Inner>) -> Self {
        inner.update(|s| s.add_busy(1));
        Self(inner.clone())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.update(|s| s.add_busy(-1));
    }
}

impl Inner {
    /// Changes the state, then tells the UI (after the lock is released).
    fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let r = f(&mut lock(&self.state));
        (self.on_change)();
        r
    }

    fn read<R>(&self, f: impl FnOnce(&State) -> R) -> R {
        f(&lock(&self.state))
    }

    fn spawn(self: &Arc<Self>, task: impl Future<Output = ()> + Send + 'static) -> JoinHandle<()> {
        self.rt.spawn(task)
    }

    fn instance(&self, key: &str) -> Option<Arc<dyn Backend>> {
        lock(&self.instances).get(key).cloned()
    }

    fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    fn factory(&self, backend: &str) -> Option<Arc<dyn BackendFactory>> {
        self.factories.iter().find(|f| f.id() == backend).cloned()
    }

    fn gate(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.gates)
            .entry(key.to_string())
            .or_default()
            .clone()
    }

    // ---- files ----

    /// Writes the account store on the blocking pool. The data is read when
    /// the write starts, so the last write has the latest state.
    fn persist_store(self: &Arc<Self>) {
        let Some(path) = self.paths.store.clone() else {
            return;
        };
        let (inner, epoch) = (self.clone(), self.epoch());
        self.rt.spawn_blocking(move || {
            let _io = lock(&inner.io);
            if inner.epoch() != epoch {
                return;
            }
            let data = inner.read(State::store_data);
            if data.save(&path).is_err() {
                tracing::warn!("the account store could not be written");
            }
        });
    }

    fn append_traffic(self: &Arc<Self>, entry: TrafficEntry) {
        let Some(path) = self.paths.traffic.clone() else {
            return;
        };
        let (inner, epoch) = (self.clone(), self.epoch());
        self.rt.spawn_blocking(move || {
            let _io = lock(&inner.io);
            if inner.epoch() != epoch {
                return;
            }
            if traffic::append(&path, &entry).is_err() {
                tracing::warn!("the traffic log could not be written");
            }
        });
    }

    fn rewrite_traffic(self: &Arc<Self>) {
        let Some(path) = self.paths.traffic.clone() else {
            return;
        };
        let (inner, epoch) = (self.clone(), self.epoch());
        self.rt.spawn_blocking(move || {
            let _io = lock(&inner.io);
            if inner.epoch() != epoch {
                return;
            }
            let text = inner.read(State::traffic_file_text);
            if traffic::rewrite(&path, &text).is_err() {
                tracing::warn!("the traffic log could not be written");
            }
        });
    }

    /// Writes the settings file on the blocking pool; never on the caller's
    /// thread.
    fn save_settings(self: &Arc<Self>, change: impl FnOnce(&mut Settings)) {
        change(&mut lock(&self.saved));
        let Some(path) = self.paths.settings.clone() else {
            return;
        };
        let (inner, epoch) = (self.clone(), self.epoch());
        self.rt.spawn_blocking(move || {
            let _io = lock(&inner.io);
            if inner.epoch() != epoch {
                return;
            }
            // Hold the lock while writing, so the last write has the last value.
            let saved = lock(&inner.saved);
            if saved.save(&path).is_err() {
                tracing::warn!("the settings file could not be written");
            }
        });
    }

    /// Stores a change of a global switch, in the state and in the file.
    fn save_switches(self: &Arc<Self>) {
        let (q, e, n) = self.read(|s| {
            (
                s.require_quantum_safe,
                s.load_external_on_click,
                s.notification_hide_content,
            )
        });
        self.save_settings(|f| {
            f.require_quantum_safe = q;
            f.load_external_on_click = e;
            f.notification_hide_content = n;
        });
    }

    // ---- accounts: start, connect ----

    /// Brings up the instance of a stored profile.
    async fn restore(self: &Arc<Self>, backend: String, profile: String) {
        let Some(factory) = self.factory(&backend) else {
            return;
        };
        let epoch = self.epoch();
        let meta = self
            .update(|s| s.take_stored(&backend, &profile))
            .unwrap_or_else(|| AccountMeta::new(&backend, &profile));
        // The policy holds from the first request of the instance on.
        let mut options = BTreeMap::new();
        let policy = self.read(|s| s.policy_for(meta.allow_unprotected));
        option::set_policy(&mut options, &policy);
        let instance = match factory.create_with(&profile, &options) {
            Ok(i) => i,
            Err(e) => {
                self.update(|s| {
                    if self.epoch() == epoch {
                        s.park_meta(meta);
                    }
                    s.set_error(e.kind());
                });
                return;
            }
        };
        let fresh = Fresh {
            backend,
            profile,
            server: None,
            instance,
        };
        if let Some(key) = self.register(&fresh, meta, true).await {
            self.connect(&key).await;
        }
    }

    /// Reads the account of a new instance and adds it to the state. `None`
    /// when it has no account, or when that account exists already.
    async fn register(
        self: &Arc<Self>,
        fresh: &Fresh,
        mut meta: AccountMeta,
        restoring: bool,
    ) -> Option<String> {
        let _busy = Busy::new(self);
        let epoch = self.epoch();
        let accounts = match fresh.instance.accounts().await {
            Ok(a) => a,
            Err(e) => {
                self.update(|s| {
                    if restoring && self.epoch() == epoch {
                        s.park_meta(meta);
                    }
                    if e.kind() != ErrorKind::NotSignedIn {
                        s.set_error(e.kind());
                    }
                });
                return None;
            }
        };
        let Some(account) = accounts
            .iter()
            .find(|a| a.active)
            .or(accounts.first())
            .cloned()
        else {
            if restoring {
                self.update(|s| {
                    if self.epoch() == epoch {
                        s.park_meta(meta);
                    }
                });
            }
            return None;
        };
        let (caps, sheet) = (fresh.instance.capabilities(), fresh.instance.data_sheet());
        let key = meta.id.clone();
        let added = self.update(|s| {
            // The local data was deleted while the account came up.
            if self.epoch() != epoch {
                return false;
            }
            s.complete_meta(&mut meta, fresh.server.as_deref(), &account.display_name);
            s.add_slot(meta.clone(), account, caps, sheet)
        });
        if !added {
            if self.epoch() != epoch {
                self.discard(fresh).await;
            } else if restoring {
                self.update(|s| s.park_meta(meta));
            }
            return None;
        }
        lock(&self.instances).insert(key.clone(), fresh.instance.clone());
        self.persist_store();
        Some(key)
    }

    /// Policy, privacy, security info, conversations, event stream, presence.
    /// Also the restart after the person changed a policy.
    async fn connect(self: &Arc<Self>, key: &str) {
        let _busy = Busy::new(self);
        // Policy and privacy are read when it is this start's turn, so the
        // last change is the last one the backend hears.
        let gate = self.gate(key);
        let _turn = gate.lock().await;
        let Some(instance) = self.instance(key) else {
            return;
        };
        let (Some(account), Some(policy)) = self.read(|s| (s.account_of(key), s.policy(key)))
        else {
            return;
        };
        self.stop_events(key);
        self.update(|s| s.begin_connect(key));
        if let Err(e) = instance.set_security_policy(&account, &policy).await {
            self.update(|s| s.account_failed(key, e.kind()));
        }
        self.send_privacy(key).await;
        self.refresh_security(key).await;
        if self.read(|s| s.is_blocked(key)) {
            return;
        }
        self.reload_conversations(key).await;
        if self.read(|s| s.is_blocked(key)) {
            return;
        }
        match instance.events(&account).await {
            Ok(stream) => self.start_events(key, stream),
            Err(e) => self.update(|s| s.account_failed(key, e.kind())),
        }
        if let Ok(p) = instance.presence(&account).await {
            self.update(|s| s.set_presence(key, p));
        }
    }

    /// Hands the account's privacy settings to its backend; a failure is shown.
    async fn send_privacy(&self, key: &str) {
        let (Some(instance), Some(account), Some(privacy)) = (
            self.instance(key),
            self.read(|s| s.account_of(key)),
            self.read(|s| s.privacy(key)),
        ) else {
            return;
        };
        // A backend without privacy settings ignores them.
        if let Err(e) = instance.set_privacy(&account, &privacy).await {
            self.update(|s| s.set_error(e.kind()));
        }
    }

    /// Asks the backend what protects the account's connection and the selected
    /// conversation. What it does not report stays unknown.
    async fn refresh_security(self: &Arc<Self>, key: &str) {
        let Some(instance) = self.instance(key) else {
            return;
        };
        let Some(account) = self.read(|s| s.account_of(key)) else {
            return;
        };
        match instance.security(&account, None).await {
            Ok(info) => self.update(|s| s.set_security(key, None, info)),
            Err(e) if e.kind() == ErrorKind::InsecureConnection => {
                self.update(|s| s.account_failed(key, e.kind()));
                return;
            }
            Err(_) => {}
        }
        let selected = self
            .read(State::selected_conversation)
            .filter(|(a, _)| a == key);
        if let Some((_, conv)) = selected {
            self.refresh_conversation_security(key, &conv).await;
        }
    }

    async fn refresh_conversation_security(
        self: &Arc<Self>,
        key: &str,
        conv: &whinchat_protocol::ConversationId,
    ) {
        let (Some(instance), Some(account)) =
            (self.instance(key), self.read(|s| s.account_of(key)))
        else {
            return;
        };
        match instance.security(&account, Some(conv)).await {
            Ok(info) => self.update(|s| s.set_security(key, Some(&conv.0), info)),
            Err(e) if e.kind() == ErrorKind::InsecureConnection => {
                self.update(|s| s.account_failed(key, e.kind()));
            }
            Err(_) => {}
        }
    }

    async fn reload_conversations(&self, key: &str) {
        let (Some(instance), Some(account)) =
            (self.instance(key), self.read(|s| s.account_of(key)))
        else {
            return;
        };
        match instance.conversations(&account, LIMIT).await {
            Ok(list) => self.update(|s| s.set_conversations(key, list)),
            Err(e) => self.update(|s| s.account_failed(key, e.kind())),
        }
    }

    fn stop_events(&self, key: &str) {
        if let Some(h) = lock(&self.tasks).events.remove(key) {
            h.abort();
        }
    }

    fn start_events(
        self: &Arc<Self>,
        key: &str,
        mut stream: whinchat_protocol::BoxStream<'static, Event>,
    ) {
        // Checked under the lock `stop_events` takes: an account that was
        // removed meanwhile gets no reader that nothing would stop.
        let mut tasks = lock(&self.tasks);
        if self.read(|s| s.slot(key).is_none()) {
            return;
        }
        if let Some(old) = tasks.events.remove(key) {
            old.abort();
        }
        let inner = self.clone();
        let k = key.to_string();
        let handle = self.spawn(async move {
            while let Some(event) = stream.next().await {
                if matches!(event, Event::Connection(ConnectionState::Connected)) {
                    // The service shows us as online only once the endpoint is
                    // registered, so read the presence again after
                    // (re)connecting; the protection may have changed too.
                    inner.update(|s| s.clear_security(&k));
                    let again = inner.clone();
                    let k2 = k.clone();
                    inner.spawn(async move {
                        if again.read(|s| s.is_blocked(&k2)) {
                            return;
                        }
                        again.refresh_security(&k2).await;
                        tokio::time::sleep(PRESENCE_SETTLE).await;
                        let (Some(i), Some(a)) =
                            (again.instance(&k2), again.read(|s| s.account_of(&k2)))
                        else {
                            return;
                        };
                        if let Ok(p) = i.presence(&a).await {
                            again.update(|s| s.set_presence(&k2, p));
                        }
                    });
                }
                // The service's echo of a presence the core set is not news.
                if matches!(event, Event::Presence { .. })
                    && lock(&inner.sync).is_echo(&k, inner.mono_ms())
                {
                    continue;
                }
                let applied = inner.update(|s| s.apply_event(&k, event));
                if applied.reload {
                    inner.reload_conversations(&k).await;
                }
                if let Some(entry) = applied.traffic {
                    inner.append_traffic(entry);
                }
            }
            inner.update(|s| s.set_accounts_state(&k, AccState::Offline));
        });
        tasks.events.insert(key.to_string(), handle);
    }

    // ---- commands ----

    fn select(self: &Arc<Self>, account: &str, conversation: &str) {
        let Some(job) = self.update(|s| s.select(account, conversation)) else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let Some(instance) = inner.instance(&job.account_key) else {
                return;
            };
            let shown = {
                let _busy = Busy::new(&inner);
                match instance
                    .messages(&job.account, &job.conversation, LIMIT)
                    .await
                {
                    Ok(list) => {
                        inner.update(|s| s.set_history(&job.account_key, &job.conversation, &list))
                    }
                    Err(e) => {
                        inner.update(|s| s.account_failed(&job.account_key, e.kind()));
                        false
                    }
                }
            };
            // Nothing was shown (the load failed, or another conversation was
            // selected meanwhile): no read receipt for what nobody saw.
            if !shown {
                return;
            }
            // Whether a read receipt goes out is the backend's decision.
            let _ = instance.mark_read(&job.account, &job.conversation).await;
            inner
                .refresh_conversation_security(&job.account_key, &job.conversation)
                .await;
        });
    }

    fn send(self: &Arc<Self>, account: &str, conversation: &str, text: &str) {
        let Some(job) = self.update(|s| s.begin_send(account, conversation, text)) else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let Some(instance) = inner.instance(&job.account_key) else {
                return;
            };
            let result = instance
                .send_message(&job.account, &job.conversation, &job.text)
                .await
                .map_err(|e| e.kind());
            inner.update(|s| s.finish_send(&job.local_id, result));
        });
    }

    fn mono_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Sets the presence of one account and reads it back. The core notes
    /// what it set (and where it came from) so the service's echo is ignored.
    async fn write_presence(
        self: &Arc<Self>,
        key: &str,
        wanted: Option<Presence>,
        origin: Origin,
    ) -> Result<(), ErrorKind> {
        let (Some(instance), Some(acct)) = (self.instance(key), self.read(|s| s.account_of(key)))
        else {
            return Err(ErrorKind::NotSignedIn);
        };
        lock(&self.sync).note_set(key, origin, self.mono_ms());
        instance
            .set_presence(&acct, wanted)
            .await
            .map_err(|e| e.kind())?;
        if let Ok(p) = instance.presence(&acct).await {
            self.update(|s| s.set_presence(key, p));
        }
        lock(&self.sync).note_set(key, origin, self.mono_ms());
        Ok(())
    }

    /// Hands a presence the person set on `source` to the accounts that follow
    /// it (status sync). The writes are marked [`Origin::Sync`]: they are not
    /// propagated again. A failure is quiet, the person did not ask for it.
    async fn propagate_presence(self: &Arc<Self>, source: &str, wanted: Option<Presence>) {
        let peers = self.read(State::sync_peers);
        for target in statussync::targets(source, Origin::User, &peers) {
            if !lock(&self.sync).allow_sync_write(&target, self.mono_ms()) {
                tracing::debug!("status sync: rate limit reached for one account");
                continue;
            }
            if self
                .write_presence(&target, wanted, Origin::Sync)
                .await
                .is_err()
            {
                tracing::debug!("status sync: an account could not be set");
            }
        }
    }

    fn set_presence(self: &Arc<Self>, account: &str, name: Option<&str>) {
        let wanted = match name {
            Some(n) => match presence_from_name(n) {
                Some(p) => Some(p),
                None => return,
            },
            None => None,
        };
        let keys = if account.is_empty() {
            self.read(State::keys)
        } else {
            vec![account.to_string()]
        };
        // For every account at once there is nothing left to share.
        let share = !account.is_empty();
        let inner = self.clone();
        let busy = Busy::new(self);
        self.spawn(async move {
            let _busy = busy;
            for key in keys {
                match inner.write_presence(&key, wanted, Origin::User).await {
                    Ok(()) if share => inner.propagate_presence(&key, wanted).await,
                    Ok(()) => {}
                    Err(ErrorKind::NotSignedIn) => {}
                    Err(kind) => inner.update(|s| s.set_error(kind)),
                }
            }
        });
    }

    /// Pushes the account's privacy settings to its backend.
    fn push_privacy(self: &Arc<Self>, key: &str) {
        let (inner, key) = (self.clone(), key.to_string());
        self.spawn(async move {
            let gate = inner.gate(&key);
            let _turn = gate.lock().await;
            inner.send_privacy(&key).await;
        });
    }

    /// The policy changed: tell every backend; a changed policy may unblock or
    /// block a connection, so the account starts again.
    fn policy_changed(self: &Arc<Self>, keys: Vec<String>) {
        for key in keys {
            let inner = self.clone();
            self.spawn(async move { inner.connect(&key).await });
        }
    }

    // ---- sign-in ----

    fn begin_sign_in(
        self: &Arc<Self>,
        backend: &str,
        kind: whinchat_protocol::AccountKind,
        browser: bool,
        server: &str,
    ) {
        self.cancel_sign_in();
        let info = self.read(|s| s.backend_info(backend).cloned());
        let (Some(factory), Some(info)) = (self.factory(backend), info) else {
            self.update(|s| s.sign_in_failed(ErrorKind::Unsupported));
            return;
        };
        let server = server.trim();
        if info.needs_server && server.is_empty() {
            self.update(|s| s.sign_in_failed(ErrorKind::InvalidInput));
            return;
        }
        let profile = loop {
            let p = format!("acct-{}", store::random_hex(12));
            if !self.read(|s| s.profile_in_use(&p)) {
                break p;
            }
        };
        let mut options = BTreeMap::new();
        if !server.is_empty() {
            options.insert(option::SERVER.to_string(), server.to_string());
        }
        // The account does not exist yet: the global policy, and nothing
        // unprotected, holds for the sign-in's own connections.
        option::set_policy(&mut options, &self.read(|s| s.policy_for(false)));
        let instance = match factory.create_with(&profile, &options) {
            Ok(i) => i,
            Err(e) => return self.update(|s| s.sign_in_failed(e.kind())),
        };
        let fresh = Arc::new(Fresh {
            backend: backend.to_string(),
            profile,
            server: (!server.is_empty()).then(|| server.to_string()),
            instance,
        });
        lock(&self.tasks).fresh = Some(fresh.clone());
        self.update(|s| s.sign_in_started(backend));
        let inner = self.clone();
        let handle = self.spawn(async move {
            let method = if browser {
                SignInMethod::Browser
            } else {
                SignInMethod::DeviceCode
            };
            let begun = {
                let _busy = Busy::new(&inner);
                fresh.instance.begin_sign_in(method, kind).await
            };
            let prompt = match begun {
                Ok(p) => p,
                Err(e) => return inner.sign_in_failed(&fresh, e.kind()).await,
            };
            if prompt.needs_response {
                lock(&inner.tasks).prompt = Some((fresh.clone(), prompt.clone()));
                inner.update(|s| s.sign_in_prompt(true, &prompt.url, None));
                return;
            }
            inner.update(|s| s.sign_in_prompt(false, &prompt.url, prompt.user_code.as_deref()));
            let done = fresh.instance.complete_sign_in(&prompt, None).await;
            inner.finish_sign_in(&fresh, done).await;
        });
        lock(&self.tasks).sign_in = Some(handle);
    }

    /// Browser flow: the person pasted the address the browser ended on.
    fn complete_sign_in(self: &Arc<Self>, address: Option<String>) {
        let Some(address) = address else { return };
        // Taken, not copied: a second address (double submit, a repeated
        // redirect) must not abort the running exchange and redo it.
        let Some((fresh, prompt)) = lock(&self.tasks).prompt.take() else {
            return;
        };
        let inner = self.clone();
        let handle = self.spawn(async move {
            let done = {
                let _busy = Busy::new(&inner);
                fresh
                    .instance
                    .complete_sign_in(&prompt, Some(&address))
                    .await
            };
            inner.finish_sign_in(&fresh, done).await;
        });
        if let Some(old) = lock(&self.tasks).sign_in.replace(handle) {
            old.abort();
        }
    }

    async fn finish_sign_in(
        self: &Arc<Self>,
        fresh: &Arc<Fresh>,
        done: whinchat_protocol::Result<Account>,
    ) {
        {
            let mut tasks = lock(&self.tasks);
            tasks.prompt = None;
            tasks.fresh = None;
        }
        match done {
            Ok(_) => {
                let meta = AccountMeta::new(&fresh.backend, &fresh.profile);
                if let Some(key) = self.register(fresh, meta, false).await {
                    self.update(|s| s.sign_in_done(&key));
                    self.connect(&key).await;
                } else {
                    self.update(State::sign_in_duplicate);
                    self.discard(fresh).await;
                }
            }
            Err(e) => self.sign_in_failed(fresh, e.kind()).await,
        }
    }

    async fn sign_in_failed(self: &Arc<Self>, fresh: &Fresh, kind: ErrorKind) {
        lock(&self.tasks).fresh = None;
        self.update(|s| s.sign_in_failed(kind));
        self.discard(fresh).await;
    }

    /// Drops an instance that did not become an account: signs out what it
    /// signed in (a sign-in that finished while it was being cancelled) and
    /// removes its profile. Nothing happens when the profile runs as an
    /// account already.
    async fn discard(&self, fresh: &Fresh) {
        if self.read(|s| s.profile_in_use(&fresh.profile)) {
            return;
        }
        for a in fresh.instance.accounts().await.unwrap_or_default() {
            let _ = fresh.instance.sign_out(&a.id).await;
        }
        // A failure is not shown: the profile only holds what was left over.
        self.remove_profile(&fresh.backend, &fresh.profile).await;
    }

    /// Removes what a backend stored for a profile (its sign-in, folder,
    /// files) for good. Never the first account's profile (`""`). `false`
    /// when it could not be removed.
    async fn remove_profile(&self, backend: &str, profile: &str) -> bool {
        let Some(factory) = self.factory(backend) else {
            return true;
        };
        if profile.is_empty() {
            return true;
        }
        let profile = profile.to_string();
        matches!(
            self.rt
                .spawn_blocking(move || factory.remove_profile(&profile))
                .await,
            Ok(Ok(()))
        )
    }

    /// Stops the running sign-in; the instance it built so far is returned.
    fn stop_sign_in(&self) -> Option<Arc<Fresh>> {
        let mut tasks = lock(&self.tasks);
        tasks.prompt = None;
        if let Some(h) = tasks.sign_in.take() {
            h.abort();
        }
        tasks.fresh.take()
    }

    fn cancel_sign_in(self: &Arc<Self>) {
        if let Some(fresh) = self.stop_sign_in() {
            let inner = self.clone();
            self.spawn(async move { inner.discard(&fresh).await });
        }
        self.update(State::sign_in_cancel);
    }

    fn sign_out(self: &Arc<Self>, key: &str) {
        let (Some(instance), Some(account), Some(meta)) = (
            self.instance(key),
            self.read(|s| s.account_of(key)),
            self.read(|s| s.slot(key).map(|s| s.meta.clone())),
        ) else {
            return;
        };
        let (inner, key) = (self.clone(), key.to_string());
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            match instance.sign_out(&account).await {
                Ok(()) => {
                    // The slot goes first: a start that is under way finds
                    // no account and starts no event reader.
                    lock(&inner.instances).remove(&key);
                    lock(&inner.sync).forget(&key);
                    inner.update(|s| {
                        s.remove_slot(&key);
                        s.sign_in_reset();
                    });
                    inner.stop_events(&key);
                    inner.persist_store();
                    inner.rewrite_traffic();
                    if !inner.remove_profile(&meta.backend, &meta.profile).await {
                        inner.update(|s| s.set_error(ErrorKind::Service));
                    }
                }
                Err(e) => inner.update(|s| s.set_error(e.kind())),
            }
        });
    }

    /// Signs every account out, deletes every local file Whinchat wrote and
    /// returns to the first-run state. Nothing happens when a path is outside
    /// the roots. An account that cannot be signed out (or a profile that
    /// cannot be removed) stops it with an error before any file is deleted:
    /// what is left still belongs to a working account.
    fn delete_all(self: &Arc<Self>) {
        let inner = self.clone();
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            let profiles = inner.read(State::all_profiles);
            let allowed = {
                let (paths, profiles) = (inner.paths.clone(), profiles.clone());
                inner
                    .rt
                    .spawn_blocking(move || {
                        wipe::validate(&paths.roots, &doomed_paths(&paths, &profiles))
                    })
                    .await
            };
            if !matches!(allowed, Ok(Ok(()))) {
                return inner.update(|s| s.set_error(ErrorKind::Service));
            }
            // A sign-in under way would keep its token and profile, and could
            // still add its account afterwards.
            if let Some(fresh) = inner.stop_sign_in() {
                inner.discard(&fresh).await;
            }
            inner.update(State::sign_in_reset);
            let running: Vec<(String, Arc<dyn Backend>)> = lock(&inner.instances)
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let mut failed = Vec::new();
            for (key, instance) in running {
                inner.stop_events(&key);
                let Some(account) = inner.read(|s| s.account_of(&key)) else {
                    continue;
                };
                if instance.sign_out(&account).await.is_ok() {
                    lock(&inner.instances).remove(&key);
                    inner.update(|s| s.remove_slot(&key));
                } else {
                    failed.push(key);
                }
            }
            let mut all_removed = true;
            for (backend, profile) in &profiles {
                if !failed.contains(&store::account_id(backend, profile)) {
                    all_removed &= inner.remove_profile(backend, profile).await;
                }
            }
            if !failed.is_empty() || !all_removed {
                for key in failed {
                    let again = inner.clone();
                    inner.spawn(async move { again.connect(&key).await });
                }
                inner.persist_store();
                inner.rewrite_traffic();
                return inner.update(|s| s.set_error(ErrorKind::Service));
            }
            let io = inner.clone();
            let _ = inner
                .rt
                .spawn_blocking(move || {
                    let _io = lock(&io.io);
                    // Writes and starts that began earlier now drop their work.
                    io.epoch.fetch_add(1, Ordering::SeqCst);
                    let wiped =
                        wipe::remove_all(&io.paths.roots, &doomed_paths(&io.paths, &profiles));
                    // Still under the lock: no write sees the old state, and
                    // none can bring a file back.
                    let defaults = Settings::defaults(io.lang_env.as_deref());
                    *lock(&io.saved) = defaults.clone();
                    io.update(|s| {
                        s.reset(&defaults);
                        if wiped.is_err() {
                            s.set_error(ErrorKind::Service);
                        }
                    });
                })
                .await;
        });
    }

    fn create_area(self: &Arc<Self>, name: &str) -> String {
        let id = loop {
            let id = format!("area-{}", store::random_hex(8));
            if !self.read(|s| s.area_id_in_use(&id)) {
                break id;
            }
        };
        let made = self.update(|s| s.create_area(name, id));
        if made.is_some() {
            self.persist_store();
        }
        made.unwrap_or_default()
    }

    fn dispatch(self: &Arc<Self>, command: Command) {
        // Changes of the stored per-account choices, then saved.
        let stored = |inner: &Arc<Self>, changed: bool| {
            if changed {
                inner.persist_store();
            }
        };
        match command {
            Command::BeginSignIn {
                backend,
                kind,
                browser,
                server,
            } => self.begin_sign_in(&backend, kind, browser, &server),
            Command::CompleteSignIn(address) => self.complete_sign_in(address),
            Command::CancelSignIn => self.cancel_sign_in(),
            Command::SignOut(key) => self.sign_out(&key),
            Command::RenameAccount(key, label) => {
                let c = self.update(|s| s.rename_account(&key, &label));
                stored(self, c);
            }
            Command::SetAccountColor(key, color) => {
                let c = self.update(|s| s.set_account_color(&key, &color));
                stored(self, c);
            }
            Command::SetAccountAbbr(key, abbr) => {
                let c = self.update(|s| s.set_account_abbr(&key, &abbr));
                stored(self, c);
            }
            Command::SetAccountArea(key, area) => {
                let c = self.update(|s| s.set_account_area(&key, &area));
                stored(self, c);
            }
            Command::SetAllowUnprotected(key, allowed) => {
                let c = self.update(|s| s.set_allow_unprotected(&key, allowed));
                stored(self, c);
                if c {
                    self.policy_changed(vec![key]);
                }
            }
            Command::SetReadReceipts(key, on) => {
                let c = self.update(|s| s.set_read_receipts(&key, on));
                stored(self, c);
                if c {
                    self.push_privacy(&key);
                }
            }
            Command::SetTypingIndicator(key, on) => {
                let c = self.update(|s| s.set_typing_indicator(&key, on));
                stored(self, c);
                if c {
                    self.push_privacy(&key);
                }
            }
            Command::SetPresence { account, name } => self.set_presence(&account, name.as_deref()),
            Command::SetSyncOut(key, on) => {
                let c = self.update(|s| s.set_sync_out(&key, on));
                stored(self, c);
            }
            Command::SetSyncIn(key, on) => {
                let c = self.update(|s| s.set_sync_in(&key, on));
                stored(self, c);
            }
            Command::RenameArea(id, name) => {
                let c = self.update(|s| s.rename_area(&id, &name));
                stored(self, c);
            }
            Command::DeleteArea(id) => {
                let c = self.update(|s| s.delete_area(&id));
                stored(self, c);
            }
            Command::SelectArea(id) => self.update(|s| s.select_area(&id)),
            Command::Select {
                account,
                conversation,
            } => self.select(&account, &conversation),
            Command::Send {
                account,
                conversation,
                text,
            } => self.send(&account, &conversation, &text),
            Command::UnlockExternal {
                account,
                conversation,
                message,
            } => self.update(|s| s.unlock_external(&account, &conversation, &message)),
            Command::LoadDataSheet(key) => self.update(|s| s.set_sheet_account(&key)),
            Command::SetFeatureEnabled {
                account,
                feature,
                enabled,
            } => {
                let pushed = self.update(|s| s.set_feature_enabled(&account, &feature, enabled));
                if pushed.is_some() {
                    self.persist_store();
                    self.push_privacy(&account);
                }
            }
            Command::ClearTraffic => {
                self.update(State::clear_traffic);
                self.rewrite_traffic();
            }
            Command::DeleteAllLocalData => self.delete_all(),
            Command::SetRequireQuantumSafe(on) => {
                self.update(|s| s.require_quantum_safe = on);
                self.save_switches();
                let keys = self.read(State::keys);
                self.policy_changed(keys);
            }
            Command::SetLoadExternalOnClick(on) => {
                self.update(|s| s.load_external_on_click = on);
                self.save_switches();
            }
            Command::SetNotificationHideContent(on) => {
                self.update(|s| s.notification_hide_content = on);
                self.save_switches();
            }
            Command::SetLanguage(code) => {
                if settings::valid_language(&code) {
                    self.update(|s| s.set_language(&code));
                    self.save_settings(|f| f.language = code);
                }
            }
            Command::SetTheme(name) => {
                if settings::valid_theme(&name) {
                    self.update(|s| s.set_theme(&name));
                    self.save_settings(|f| f.theme = name);
                }
            }
            Command::SetAccent(color) => {
                if let Some(color) = settings::normalize_accent(&color) {
                    self.update(|s| s.set_accent(&color));
                    self.save_settings(|f| f.accent = color);
                }
            }
            Command::ClearError => self.update(State::clear_error),
        }
    }
}

/// The application core: one per process.
pub struct Core {
    inner: Arc<Inner>,
}

impl Core {
    /// Starts the work: loads the settings and the account store, then for
    /// every stored profile (and every profile a factory lists) brings up an
    /// instance with its accounts, conversations and event stream. `on_change`
    /// is called from any thread.
    pub fn start(
        rt: &Handle,
        config: CoreConfig,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        let lang_env = std::env::var("LANG").ok();
        let paths = config.paths;
        let saved = paths.settings.as_deref().map_or_else(
            || Settings::defaults(lang_env.as_deref()),
            |p| Settings::load(p, lang_env.as_deref()),
        );
        let language = config
            .language_override
            .filter(|l| settings::valid_language(l))
            .unwrap_or_else(|| saved.language.clone());
        let theme = config
            .theme_override
            .filter(|t| settings::valid_theme(t))
            .unwrap_or_else(|| saved.theme.clone());
        let accent = config
            .accent_override
            .and_then(|a| settings::normalize_accent(&a))
            .unwrap_or_else(|| saved.accent.clone());
        let stored = config.initial_store.unwrap_or_else(|| {
            paths
                .store
                .as_deref()
                .map_or_else(StoreData::default, StoreData::load)
        });
        let log = paths
            .traffic
            .as_deref()
            .map_or_else(TrafficLog::default, |p| TrafficLog::load(p, now_ms()));
        let backends = config
            .factories
            .iter()
            .map(|f| BackendInfo::of(f.id()))
            .collect();
        let state = State::new(Init {
            backends,
            store: stored,
            settings: &saved,
            language: &language,
            theme: &theme,
            accent: &accent,
            traffic: log,
        });
        let inner = Arc::new(Inner {
            rt: rt.clone(),
            factories: config.factories,
            state: Mutex::new(state),
            instances: Mutex::new(HashMap::new()),
            on_change,
            paths,
            saved: Mutex::new(saved),
            tasks: Mutex::new(Tasks::default()),
            gates: Mutex::new(HashMap::new()),
            io: Mutex::new(()),
            epoch: AtomicU64::new(0),
            lang_env,
            sync: Mutex::new(Guard::default()),
            started: std::time::Instant::now(),
        });
        // Instances of every stored profile and of those the factories list.
        for factory in inner.factories.clone() {
            let backend = factory.id().to_string();
            let mut profiles = inner.read(|s| s.stored_profiles(&backend));
            for p in factory.profiles() {
                if store::valid_profile(&p) && !profiles.contains(&p) {
                    profiles.push(p);
                }
            }
            for profile in profiles {
                let (i, backend) = (inner.clone(), backend.clone());
                inner.spawn(async move { i.restore(backend, profile).await });
            }
        }
        inner.rewrite_traffic();
        Self::prune_periodically(&inner);
        Arc::new(Self { inner })
    }

    fn prune_periodically(inner: &Arc<Inner>) {
        let weak: Weak<Inner> = Arc::downgrade(inner);
        inner.rt.spawn(async move {
            loop {
                tokio::time::sleep(PRUNE_EVERY).await;
                let Some(inner) = weak.upgrade() else { return };
                if inner.update(|s| s.prune_traffic(now_ms())) {
                    inner.rewrite_traffic();
                }
            }
        });
    }

    /// A user action. Never blocks; the work runs on the tokio runtime.
    pub fn dispatch(&self, command: Command) {
        self.inner.dispatch(command);
    }

    pub fn snapshot(&self) -> Snapshot {
        self.inner.read(State::snapshot)
    }

    pub fn accounts_rows(&self) -> Vec<AccountRow> {
        self.inner.read(State::accounts_rows)
    }

    pub fn areas_rows(&self) -> Vec<AreaRow> {
        self.inner.read(State::areas_rows)
    }

    pub fn conversation_rows(&self) -> Vec<ConvRow> {
        self.inner.read(State::conversation_rows)
    }

    pub fn message_rows(&self) -> Vec<MsgRow> {
        self.inner.read(State::message_rows)
    }

    pub fn traffic_rows(&self) -> Vec<TrafficRow> {
        self.inner.read(State::traffic_rows)
    }

    pub fn sheet_rows(&self) -> Vec<SheetRow> {
        self.inner.read(State::sheet_rows)
    }

    /// Creates an area; its id, `""` for an unusable name.
    pub fn create_area(&self, name: &str) -> String {
        self.inner.create_area(name)
    }

    pub fn external_allowed(&self, account: &str, conversation: &str, message: &str) -> bool {
        self.inner
            .read(|s| s.external_allowed(account, conversation, message))
    }

    pub fn security_details(&self, account: &str, conversation: &str) -> String {
        self.inner
            .read(|s| s.security_details(account, conversation))
    }

    /// Fluent text of the GUI in the current language; the key itself when missing.
    pub fn tr(&self, key: &str, args_json: Option<&str>) -> String {
        self.inner.read(|s| s.tr(key, args_json))
    }
}
