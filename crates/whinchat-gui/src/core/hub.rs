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
    Account, AccountId, Backend, BackendFactory, ConnectionState, ErrorKind, Event, Presence,
    SignInMethod, SignInOutcome, SignInPrompt, option,
};

mod ai;
mod backupenc;
mod calendar;
mod calls;
pub(in crate::core) mod calls_net;
mod comfort;
mod contactbook;
mod convo;
mod crashreport;
mod focusmode;
mod keys;
mod linkpreview;
mod media;
mod messaging;
mod mls;
mod net;
mod notifications;
mod pgp;
mod policy;
mod privlock;
mod quick;
mod rules;
mod sched;
mod sso;
mod support;
mod windows;
mod wiring;

use super::backup::{self, Backup};
use super::focus;
use super::process::{Control, Phase, SandboxStatus};
use super::rows::{AccountRow, AreaRow, ConvRow, MsgRow, SheetRow, TrafficRow};
use super::settings::{self, Settings};
use super::state::{AccState, Init, SelectJob, State, now_ms, presence_from_name};
use super::statussync::{self, Guard, Origin};
use super::store::{self, AccountMeta, StoreData};
use super::traffic::{self, TrafficEntry, TrafficLog};
use super::ui;
use super::update::{self, FetchError, ReleaseProvider, Stored, Version};
use super::wipe;
use super::{
    BackendInfo, CalendarView, ComfortView, Command, ContactsView, CoreConfig, FocusView,
    KeyRotator, LocalPaths, LockHook, NotifyCommand, NotifyView, PrivacyCommand, PrivacyView,
    QuickView, Snapshot, WindowsView,
};

mod cachewire;
mod paging;
mod rotatewire;
mod searchwho;

/// How many conversations and messages are asked for.
const LIMIT: usize = 50;

/// How long a message waits for the account's process to run before it is marked as failed.
const PROCESS_WAIT: Duration = Duration::from_secs(30);

/// How long the service needs to show a new endpoint as online.
const PRESENCE_SETTLE: Duration = Duration::from_secs(2);

/// How often it is looked at whether the update check is due.
const UPDATE_POLL: Duration = Duration::from_secs(3600);

/// How often waiting notifications and the end of a pause are looked at.
const NOTIFY_EVERY: Duration = Duration::from_secs(5);

/// How often the real-time calendar mirroring is looked at.
const CALENDAR_EVERY: Duration = Duration::from_secs(60);

/// How often the traffic log is cut to 24 hours.
const PRUNE_EVERY: Duration = Duration::from_secs(600);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The process state a demo run shows for the `index`-th account (`--process`).
fn demo_phase(mode: &str, index: usize) -> Option<Phase> {
    let phase = |m: &str| match m {
        "starting" => Phase::Starting,
        "restarting" => Phase::Restarting {
            attempt: 2,
            next_in_secs: 4,
        },
        "failed" => Phase::Failed {
            reason: "too many restarts".into(),
        },
        "stopped" => Phase::Stopped,
        _ => Phase::Running,
    };
    Some(match mode {
        "mixed" => phase(["running", "restarting", "failed"][index % 3]),
        m => phase(m),
    })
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
    /// The stepwise sign-in that waits for the input of its current step.
    step: Option<(Arc<Fresh>, SignInPrompt)>,
    /// The watcher of each account's process state.
    watchers: HashMap<String, JoinHandle<()>>,
    /// The running transfers, by id; a cancel aborts the task.
    transfers: HashMap<u64, JoinHandle<()>>,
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
    /// The file the person chose for an import, read and checked, until
    /// applied or cancelled.
    pending_import: Mutex<Option<backup::Pending>>,
    /// An encrypted file that waits for its passphrase: the name and the bytes (still sealed).
    pending_age: Mutex<Option<(String, Vec<u8>)>>,
    /// The state before the last import, for one undo.
    undo: Mutex<Option<Backup>>,
    /// The placeholder the running sign-in fills.
    adopt: Mutex<Option<String>>,
    /// Asks for the releases; `None` never asks.
    update_provider: Option<Arc<dyn ReleaseProvider>>,
    /// What `update-state.json` holds.
    update_stored: Mutex<Stored>,
    /// `update_stored` changed since it was last written; queued writes of an
    /// unchanged state do nothing, so none can overwrite a later edit of the file.
    update_dirty: std::sync::atomic::AtomicBool,
    /// A request is under way.
    checking: std::sync::atomic::AtomicBool,
    /// The version of this program.
    app_version: Version,
    /// The encrypted message cache; `None` without a key store (demo, tests).
    cache: Option<Arc<cachewire::Wire>>,
    /// Notifications, the pause, the tray's unread number.
    notify: notifications::Notify,
    /// The supervisors of the backends that run in their own processes, by backend id.
    controls: HashMap<String, Control>,
    /// Demo only: the process state the accounts show.
    demo_process: Option<String>,
    /// The staging folder of a backend, see `CoreConfig::staging`.
    staging: Option<super::StagingResolver>,
    /// Turns previews into PNGs (the decoder process); `None` shows none.
    decoder: Option<Arc<dyn super::decode::ImageDecoder>>,
    /// The EXPERIMENTAL plugins; `None` has none.
    plugins: Option<super::plugins::Plugins>,
    /// Link previews on click (decoder-parsed); `None` has none (tests).
    link_previews: Option<Arc<super::linkpreview::LinkPreviews>>,
    /// Crash reports (opt-in); `None` has none (tests).
    crash_reports: Option<Arc<super::crashreport::CrashService>>,
    /// At most this many previews are fetched at a time.
    previews: tokio::sync::Semaphore,
    /// What the person typed and did not send, sealed on disk.
    drafts: Arc<super::vault::Drafts>,
    /// The calendar view, the mirroring engine and what they show.
    cal: calendar::Cal,
    /// What the organisation allows and fixes.
    policy: whinchat_policy::PolicyView,
    /// Own authorities and the proxy.
    net: net::Net,
    /// The local contact book (sealed on disk).
    contacts: contactbook::ContactBook,
    /// Focus profiles and the alarm mode.
    focus: focusmode::FocusMode,
    /// Reply later, bookmarks, snippets and the command palette (sealed on disk).
    quick: quick::Quick,
    /// The panic lock, its passphrase and the tracker remover.
    privlock: privlock::PrivLock,
    /// `OpenPGP` messages (EXPERIMENTAL, off by default): keys, reading, encrypting.
    pgp: Arc<super::pgp::Pgp>,
    /// Whinchat-to-Whinchat encryption with MLS (EXPERIMENTAL, off by default).
    mls: Arc<super::mls::Mls>,
    /// Scheduled messages: the sealed store and the timer's bookkeeping.
    sched: sched::Sched,
    /// The rules that filter incoming messages, and what they did to conversations.
    rules: rules::RulesHub,
    /// The local translation and summary (EXPERIMENTAL, off by default).
    ai: ai::AiHub,
    /// Chats in windows of their own.
    win: windows::WinHub,
    /// The "@ me" list, pins, threads and polls.
    convo: convo::Convo,
    /// Voice and video calls: the book of calls and the actor that moves them.
    calls: calls::CallsHub,
    /// The pages of the conversation lists under way.
    paging: Mutex<paging::Paging>,
}

/// The JSON files that are moved aside at the start when they do not read, with their bounds.
fn aside_checked(paths: &LocalPaths) -> Vec<(PathBuf, u64)> {
    let dir = paths.settings.as_deref().and_then(std::path::Path::parent);
    [
        paths.store.clone().map(|p| (p, super::store::MAX_FILE)),
        paths.settings.clone().map(|p| (p, settings::MAX_FILE)),
        privlock::priv_file(paths).map(|p| (p, super::privprefs::MAX_FILE)),
        dir.map(|d| (d.join(super::netconf::FILE), super::netconf::MAX_FILE)),
    ]
    .into_iter()
    .flatten()
    .collect()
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
    // The copies of a store or settings file that did not read.
    doomed.extend(
        aside_checked(paths)
            .into_iter()
            .map(|(p, _)| p)
            .chain(
                [&paths.drafts, &paths.contacts, &paths.quick]
                    .into_iter()
                    .flatten()
                    .cloned(),
            )
            .flat_map(|p| super::profilecheck::asides_of(&p)),
    );
    doomed.extend(paths.backup.iter().chain(&paths.update_state).cloned());
    doomed.extend(
        paths
            .cache_dir
            .iter()
            .chain(&paths.drafts)
            .chain(&paths.contacts)
            .chain(&paths.quick)
            .cloned(),
    );
    doomed.extend(privlock::priv_file(paths));
    doomed.extend(super::pgp::files_of(&paths.drafts));
    doomed.extend(super::mls::files_of(&paths.drafts));
    doomed.extend(super::convo::files_of(&paths.drafts));
    doomed.extend(paths.sched_doomed());
    doomed.extend(paths.ai_state.iter().chain(&paths.ai_models).cloned());
    for dir in &paths.contents {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        doomed.extend(entries.map(|e| e.path()));
    }
    if let Some(dir) = &paths.profile_dir {
        doomed.extend(profiles.iter().filter_map(|(b, p)| dir(b, p)));
    }
    // The copies of an old folder layout that the move to one folder per profile left.
    #[cfg(unix)]
    doomed.extend(whinchat_protocol::layout::copies_in(
        &paths.layout_copies_in,
    ));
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
        let (r, unread) = {
            let mut state = lock(&self.state);
            (f(&mut state), state.unread_total())
        };
        self.notify_unread(unread);
        self.notify_tray();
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
            let saved = data.save(&path);
            if saved.is_err() {
                tracing::warn!("the account store could not be written");
                inner.update(|s| s.set_error_key("error-storage"));
            }
            inner.note_storage(saved.is_ok());
        });
    }

    /// Tells the interface that the disk refused what was written, or takes it again. Nothing
    /// changes (and nobody is notified) while the answer stays the same.
    fn note_storage(&self, ok: bool) {
        if self.read(State::storage_failed) == ok {
            self.update(|s| s.set_storage_failed(!ok));
        }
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
                inner.note_storage(false);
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
            let written = saved.save(&path);
            drop(saved);
            if written.is_err() {
                tracing::warn!("the settings file could not be written");
                inner.update(|s| s.set_error_key("error-storage"));
            }
            inner.note_storage(written.is_ok());
        });
    }

    /// Stores a change of a global switch, in the state and in the file.
    fn save_switches(self: &Arc<Self>) {
        let (q, e, n, h) = self.read(|s| {
            (
                s.require_quantum_safe,
                s.load_external_on_click,
                s.notification_hide_content,
                s.calls_hide_ip,
            )
        });
        // A setting the organisation fixes is not written: the file keeps the person's choice.
        let p = self.policy.clone();
        self.save_settings(|f| {
            if p.forced("require_quantum_safe").is_none() {
                f.require_quantum_safe = q;
            }
            if p.forced("load_external_on_click").is_none() {
                f.load_external_on_click = e;
            }
            if p.forced("notification_hide_content").is_none() {
                f.notification_hide_content = n;
            }
            if p.forced("calls_hide_ip").is_none() {
                f.calls_hide_ip = h;
            }
        });
    }

    // ---- accounts: start, connect ----

    /// Brings up the instance of a stored profile. While it runs the account counts as
    /// starting, so the end of a focus run waits for it.
    async fn restore(self: &Arc<Self>, backend: String, profile: String) {
        let id = store::account_id(&backend, &profile);
        self.update(|s| s.set_starting(&id, true));
        self.restore_instance(backend, profile).await;
        self.update(|s| s.set_starting(&id, false));
    }

    async fn restore_instance(self: &Arc<Self>, backend: String, profile: String) {
        let Some(factory) = self.factory(&backend) else {
            return;
        };
        let epoch = self.epoch();
        let meta = self
            .update(|s| s.take_stored(&backend, &profile))
            .unwrap_or_else(|| AccountMeta::new(&backend, &profile));
        // An account the policy does not allow (any more) is kept, but not started.
        if let Err(why) = self
            .policy
            .check_account(&backend, meta.server.as_deref(), false)
            .and_then(|()| {
                self.policy
                    .check_transport_proxy(&backend, whinchat_tls::route::TELEGRAM_APPLIES_PROXY)
            })
        {
            self.update(|s| {
                if self.epoch() == epoch {
                    s.park_meta(meta);
                }
            });
            return self.policy_denied(&why);
        }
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
        loop {
            if let Some(key) = self.register(&fresh, meta.clone(), true).await {
                // The account is there now: what the cache holds of it joins the "@ me" list.
                self.convo_load_cached();
                self.connect(&key).await;
                return;
            }
            // The process was not up yet (or restarted): once it runs, try again.
            // register has parked the stored data; take it back first.
            if !self.wait_for_start(&fresh.backend, &fresh.profile).await {
                return;
            }
            self.update(|s| s.take_stored(&fresh.backend, &fresh.profile));
        }
    }

    /// `true` when the process of the profile was starting or restarting and runs
    /// now; `false` when it runs already (the failure had another reason), failed,
    /// stopped, did not come up in a minute, or the profile has no process.
    async fn wait_for_start(&self, backend: &str, profile: &str) -> bool {
        let Some(mut rx) = self
            .controls
            .get(backend)
            .and_then(|c| c.process_state(profile))
        else {
            return false;
        };
        let waiting = |st: &whinchat_ipc::ProcessState| {
            matches!(
                st,
                whinchat_ipc::ProcessState::Starting
                    | whinchat_ipc::ProcessState::Restarting { .. }
            )
        };
        if !waiting(&rx.borrow()) {
            return false;
        }
        let up =
            tokio::time::timeout(Duration::from_secs(60), rx.wait_for(|st| !waiting(st))).await;
        matches!(up, Ok(Ok(st)) if *st == whinchat_ipc::ProcessState::Running)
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
        self.watch_process(&key, &fresh.backend, &fresh.profile);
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
        self.windows_restore_pending(key);
        if self.read(|s| s.is_blocked(key)) {
            return;
        }
        self.refresh_caps(key).await;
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
        // Some abilities follow the privacy settings.
        self.refresh_caps(key).await;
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

    /// Loads the account's conversations. They arrive in chunks; when there is
    /// no list yet, each chunk is shown as it arrives, else the list is replaced
    /// once it is whole (nothing flickers away and back).
    async fn reload_conversations(self: &Arc<Self>, key: &str) {
        let (Some(instance), Some(account)) =
            (self.instance(key), self.read(|s| s.account_of(key)))
        else {
            return;
        };
        match self.reload_first_page(key).await {
            Some(Ok(())) => return self.reload_spaces(key).await,
            Some(Err(e)) => return self.conversations_failed(key, &e).await,
            None => {}
        }
        let progressive = self.read(|s| s.conversation_count(key)) == 0;
        let mut chunks = instance.conversations_stream(&account, LIMIT);
        let mut all = Vec::new();
        while let Some(chunk) = chunks.next().await {
            match chunk {
                Ok(list) => {
                    all.extend(list);
                    if progressive {
                        self.update(|s| s.set_conversations(key, all.clone()));
                    }
                }
                Err(e) => return self.conversations_failed(key, &e).await,
            }
        }
        self.cache_conversations(key, &all);
        if !progressive || all.is_empty() {
            self.update(|s| s.set_conversations(key, all));
        }
        self.reload_spaces(key).await;
    }

    async fn conversations_failed(&self, key: &str, e: &whinchat_protocol::Error) {
        self.update(|s| s.account_failed(key, e.kind()));
        // Not reachable: the list of the last time, from the cache.
        if e.kind() != ErrorKind::InsecureConnection {
            let cached = self.cached_conversations(key).await;
            self.update(|s| s.set_cached_conversations(key, cached));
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
                    let (caps, key) = (inner.clone(), k.clone());
                    inner.spawn(async move { caps.refresh_caps(&key).await });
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
                    && let Some(origin) = lock(&inner.sync).recent_origin(&k, inner.mono_ms())
                {
                    tracing::debug!("ignored the echo of a presence set by {origin:?}");
                    continue;
                }
                let resync = matches!(event, Event::Connection(ConnectionState::Connected))
                    && inner.was_down(&k);
                if let Event::Verification(info) = &event {
                    inner.verification_event(&k, info);
                }
                inner.cache_event(&k, &event);
                inner.convo_pins_event(&k, &event);
                inner.calls_event(&k, &event);
                // Read elsewhere: the notification of that conversation goes.
                if let Event::Unread {
                    conversation,
                    count: 0,
                } = &event
                {
                    inner.notify_read(&k, &conversation.0);
                }
                let applied = inner.update(|s| s.apply_event(&k, event));
                if let Some(incoming) = &applied.notify {
                    inner.notify_incoming(incoming);
                }
                if applied.reload {
                    inner.reload_conversations(&k).await;
                }
                // The account was down (the cache showed its history): fetch again.
                if applied.resync || resync {
                    inner.resync(&k).await;
                }
                if let Some(entry) = applied.traffic {
                    inner.append_traffic(entry);
                }
            }
            inner.update(|s| s.set_accounts_state(&k, AccState::Offline));
            // A backend ends the stream when the service refused the session (or the backend
            // went): one call tells the person why, else the account would only look offline.
            inner.reload_conversations(&k).await;
        });
        tasks.events.insert(key.to_string(), handle);
    }

    // ---- commands ----

    fn select(self: &Arc<Self>, account: &str, conversation: &str) {
        let Some(job) = self.update(|s| s.select(account, conversation)) else {
            return;
        };
        self.load_history(job);
    }

    /// Loads the history of a conversation that a pane shows now.
    fn load_history(self: &Arc<Self>, job: SelectJob) {
        // Loading is not reading: a chat in a window that nobody works in (restored at the
        // start, loaded again after a lock) keeps its mark and its notification until the
        // window is worked in.
        if !self.read(|s| s.in_unfocused_window(&job.account_key, &job.conversation)) {
            self.notify_read(&job.account_key, &job.conversation.0);
            self.comfort_read(&job.account_key, &job.conversation.0);
        }
        let inner = self.clone();
        self.spawn(async move {
            let Some(instance) = inner.instance(&job.account_key) else {
                return;
            };
            // An account that is not connected shows what the cache has at once.
            if inner.cache.is_some() && !inner.read(|s| s.is_connected(&job.account_key)) {
                let cached = inner
                    .cached_messages(&job.account_key, &job.conversation)
                    .await;
                inner
                    .update(|s| s.set_history_cached(&job.account_key, &job.conversation, &cached));
            }
            let shown = {
                let _busy = Busy::new(&inner);
                let mut chunks = instance.messages_stream(&job.account, &job.conversation, LIMIT);
                let mut list = Vec::new();
                let mut failed = None;
                while let Some(chunk) = chunks.next().await {
                    match chunk {
                        Ok(c) => list.extend(c),
                        Err(e) => {
                            failed = Some(e.kind());
                            break;
                        }
                    }
                }
                match failed {
                    None => {
                        inner.cache_messages(&job.account_key, &list);
                        inner.update(|s| {
                            let shown = s.set_history(&job.account_key, &job.conversation, &list);
                            s.older_loaded(&job.account_key, &job.conversation, LIMIT, list.len());
                            shown
                        })
                    }
                    Some(kind) => {
                        inner.update(|s| s.account_failed(&job.account_key, kind));
                        false
                    }
                }
            };
            // Nothing was shown (the load failed, or another conversation was
            // selected meanwhile): no read receipt for what nobody saw. Nor for a
            // conversation in the pane the person does not work in.
            if !shown || !inner.read(|s| s.is_reading(&job.account_key, &job.conversation)) {
                return;
            }
            // Whether a read receipt goes out is the backend's decision.
            let _ = instance.mark_read(&job.account, &job.conversation).await;
            inner
                .refresh_conversation_security(&job.account_key, &job.conversation)
                .await;
        });
    }

    fn select_second(self: &Arc<Self>, account: &str, conversation: &str) {
        if conversation.is_empty() {
            self.update(State::close_second);
            // The first pane's conversation is read now.
            self.focus_pane(0);
        } else if let Some(job) = self.update(|s| s.select_second(account, conversation)) {
            self.load_history(job);
        }
    }

    /// The person works in another pane: its conversation counts as read.
    fn focus_pane(self: &Arc<Self>, pane: u8) {
        let Some(job) = self.update(|s| s.set_focus(pane)) else {
            return;
        };
        self.notify_read(&job.account_key, &job.conversation.0);
        self.comfort_read(&job.account_key, &job.conversation.0);
        let inner = self.clone();
        self.spawn(async move {
            if let Some(instance) = inner.instance(&job.account_key) {
                let _ = instance.mark_read(&job.account, &job.conversation).await;
            }
        });
    }

    fn send(self: &Arc<Self>, account: &str, conversation: &str, text: &str) {
        let Some(job) = self.update(|s| s.begin_send_with(account, conversation, text, None, &[]))
        else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let Some(instance) = inner.instance(&job.account_key) else {
                return;
            };
            // A message for an account whose process restarts waits for it (it is
            // shown as pending); it is never dropped, at worst it is marked as failed.
            // The same rule as for the composer: a conversation set to OpenPGP never gets the
            // text in the clear.
            let key = crate::core::state::conv_key(&job.account_key, &job.conversation.0);
            let text = match inner.pgp_wire_text(&key, &job.text).await {
                Ok(t) => t,
                Err(reason) => return inner.pgp_send_failed(&job.local_id, reason),
            };
            let result = match inner.wait_for_process(&job.account_key).await {
                Ok(()) => instance
                    .send_message(&job.account, &job.conversation, &text)
                    .await
                    .map_err(|e| e.kind()),
                Err(kind) => Err(kind),
            };
            inner.update(|s| s.finish_send(&job.local_id, result));
        });
    }

    // ---- the processes of the accounts ----

    /// Follows the state of the account's process until the account goes.
    fn watch_process(self: &Arc<Self>, key: &str, backend: &str, profile: &str) {
        if let Some(mode) = self.demo_process.as_deref() {
            let index = self.read(|s| s.keys().iter().position(|k| k == key).unwrap_or(0));
            // A demo shows the count of restarts that goes with the state.
            let phase = demo_phase(mode, index);
            let runs = match phase {
                Some(Phase::Restarting { .. }) => 2,
                Some(Phase::Failed { .. }) => 8,
                _ => 0,
            };
            for attempt in 1..=runs {
                self.update(|s| {
                    s.set_process(
                        key,
                        Some(Phase::Restarting {
                            attempt,
                            next_in_secs: 1,
                        }),
                    );
                });
            }
            self.update(|s| s.set_process(key, phase));
            return;
        }
        let Some(control) = self.controls.get(backend).cloned() else {
            return;
        };
        let Some(mut rx) = control.process_state(profile) else {
            return;
        };
        let (inner, k, profile) = (self.clone(), key.to_string(), profile.to_string());
        let backend = backend.to_string();
        let handle = self.spawn(async move {
            loop {
                let phase = Phase::of(&rx.borrow_and_update());
                let running = matches!(phase, Phase::Running);
                inner.update(|s| s.set_process(&k, Some(phase.clone())));
                if inner.crash_reports.is_some() {
                    let ended = matches!(phase, Phase::Restarting { .. } | Phase::Failed { .. });
                    let log = if ended {
                        control.recent_log(&profile)
                    } else {
                        Vec::new()
                    };
                    inner.note_process_phase(&k, &backend, phase.name(), &log);
                }
                // The host reports its sandbox in the handshake, so a running
                // process has one to show.
                if running && let Some(report) = control.sandbox_report(&profile) {
                    let status = SandboxStatus::of(&report);
                    inner.update(|s| s.set_sandbox(&k, status));
                }
                if rx.changed().await.is_err() {
                    break;
                }
            }
        });
        if let Some(old) = lock(&self.tasks).watchers.insert(key.to_string(), handle) {
            old.abort();
        }
    }

    fn stop_watch(&self, key: &str) {
        if let Some(h) = lock(&self.tasks).watchers.remove(key) {
            h.abort();
        }
    }

    /// The control and the profile of an account's process, `None` without one.
    fn control_of(&self, key: &str) -> Option<(Control, String)> {
        let (backend, profile) = self.read(|s| {
            s.slot(key)
                .map(|s| (s.meta.backend.clone(), s.meta.profile.clone()))
        })?;
        Some((self.controls.get(&backend)?.clone(), profile))
    }

    /// Waits (a bounded time) until the account's process runs. Without a process
    /// it returns at once; a process that failed or was stopped does not recover
    /// by waiting, so that is an error at once.
    async fn wait_for_process(&self, key: &str) -> Result<(), ErrorKind> {
        let Some((control, profile)) = self.control_of(key) else {
            return Ok(());
        };
        let Some(mut rx) = control.process_state(&profile) else {
            return Ok(());
        };
        let ready = tokio::time::timeout(
            PROCESS_WAIT,
            rx.wait_for(|st| {
                !matches!(
                    st,
                    whinchat_ipc::ProcessState::Starting
                        | whinchat_ipc::ProcessState::Restarting { .. }
                )
            }),
        )
        .await;
        match ready {
            Ok(Ok(st)) if *st == whinchat_ipc::ProcessState::Running => Ok(()),
            _ => Err(ErrorKind::Network),
        }
    }

    /// Starts the process of an account again.
    fn restart_process(&self, key: &str) {
        if let Some((control, profile)) = self.control_of(key) {
            control.restart(&profile);
        }
    }

    /// The connection of an account came back after a loss: what was missed
    /// (conversations, unread counters, the open histories) is fetched again.
    async fn resync(self: &Arc<Self>, key: &str) {
        self.reload_conversations(key).await;
        for job in self.read(|s| s.history_jobs(key)) {
            self.load_history(job);
        }
    }

    // ---- older messages ----

    /// The upward scroll reached the top: asks for the messages held and one
    /// step more. The unknown ones of each chunk are shown as the chunk arrives.
    fn load_older(self: &Arc<Self>, account: &str, conversation: &str) {
        let Some(job) = self.update(|s| s.begin_older(account, conversation)) else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let Some(instance) = inner.instance(&job.account_key) else {
                return;
            };
            let limit = job.limit();
            let mut chunks = instance.messages_stream(&job.account, &job.conversation, limit);
            let mut window = Vec::new();
            while let Some(chunk) = chunks.next().await {
                match chunk {
                    Ok(c) => {
                        inner.cache_messages(&job.account_key, &c);
                        inner.update(|s| s.prepend_older(&job, &c));
                        window.extend(c);
                    }
                    Err(e) => {
                        return inner.update(|s| {
                            s.older_failed(&job);
                            s.account_failed(&job.account_key, e.kind());
                        });
                    }
                }
            }
            inner.update(|s| s.finish_older(&job, &window));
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
        // For every account at once: only those that can show a presence; the others would
        // only answer that they cannot.
        let keys = if account.is_empty() {
            focus::plan_any(&self.read(State::focus_peers)).0
        } else {
            vec![account.to_string()]
        };
        // For every account at once there is nothing left to share.
        let share = !account.is_empty();
        let name = name.map(str::to_string);
        let inner = self.clone();
        let busy = Busy::new(self);
        self.spawn(async move {
            let _busy = busy;
            // After a write of a focus run under way, so that none comes after this one; the run
            // lets go of an account only once its status is set.
            let _one = inner.focus.work.lock().await;
            for key in keys {
                let written = inner.write_presence(&key, wanted, Origin::User).await;
                if written.is_ok() {
                    inner.focus_note_manual(std::slice::from_ref(&key), name.as_deref());
                }
                match written {
                    Ok(()) if share => inner.propagate_presence(&key, wanted).await,
                    Ok(()) => {}
                    Err(ErrorKind::NotSignedIn) => {}
                    Err(kind) => inner.update(|s| s.set_error(kind)),
                }
            }
        });
    }

    // ---- settings export and import ----

    /// Tells the interface where the export or import stands.
    fn backup_view(
        &self,
        state: &str,
        error: Option<backup::Error>,
        file: &str,
        plan: Option<&backup::Plan>,
    ) {
        let can_undo = lock(&self.undo).is_some();
        let json = backup::view_json(state, error, file, plan, can_undo);
        self.update(|s| s.set_backup_json(json));
    }

    /// The last part of a path, for display.
    fn file_name(path: &str) -> String {
        std::path::Path::new(path)
            .file_name()
            .map_or_else(String::new, |n| {
                n.to_string_lossy()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(80)
                    .collect()
            })
    }

    fn fresh_placeholder_profile(&self) -> String {
        loop {
            let p = format!("ph-{}", store::random_hex(12));
            if !self.read(|s| s.profile_in_use(&p)) {
                return p;
            }
        }
    }

    fn import_plan(&self, parsed: &backup::Parsed) -> backup::Plan {
        let settings = lock(&self.saved).clone();
        let store = self.read(State::store_data);
        backup::plan((&settings, &store), parsed, &mut || {
            self.fresh_placeholder_profile()
        })
    }

    fn export_settings(self: &Arc<Self>, path: String) {
        let inner = self.clone();
        self.spawn(async move {
            let name = Self::file_name(&path);
            let target = PathBuf::from(&path);
            if !target.is_absolute() {
                return inner.backup_view("failed", Some(backup::Error::Write), &name, None);
            }
            let settings = lock(&inner.saved).clone();
            let text = backup::export(&settings, &inner.read(State::store_data));
            let done = inner
                .rt
                .spawn_blocking(move || {
                    super::fsutil::write_private_atomic(&target, text.as_bytes())
                })
                .await;
            match done {
                Ok(Ok(())) => inner.backup_view("exported", None, &name, None),
                _ => inner.backup_view("failed", Some(backup::Error::Write), &name, None),
            }
        });
    }

    fn preview_import(self: &Arc<Self>, path: String) {
        let inner = self.clone();
        self.spawn(async move {
            let name = Self::file_name(&path);
            *lock(&inner.pending_import) = None;
            *lock(&inner.pending_age) = None;
            let lang = inner.lang_env.clone();
            let read = inner
                .rt
                .spawn_blocking(move || {
                    let bytes = backup::read_bytes(std::path::Path::new(&path))?;
                    if backup::is_encrypted(&bytes) {
                        return Ok(Err(bytes));
                    }
                    backup::parse_bytes(&bytes, None, lang.as_deref()).map(Ok)
                })
                .await
                .unwrap_or(Err(backup::Error::Unreadable));
            match read {
                Ok(Ok((parsed, info))) => inner.show_preview(&name, parsed, info),
                // An encrypted file: the interface asks for the passphrase, unless the file asks
                // for more key work than an import ever does (refused before the passphrase).
                Ok(Err(bytes)) => match super::agefile::parse_header(&bytes) {
                    Err(e) => inner.backup_view("failed", Some(e.into()), &name, None),
                    Ok(h) if super::agefile::import_cost(h.log_n) < 0 => {
                        inner.backup_view("failed", Some(backup::Error::WorkFactor), &name, None);
                    }
                    Ok(_) => {
                        *lock(&inner.pending_age) = Some((name.clone(), bytes.clone()));
                        inner.passphrase_view(&name, &bytes, None);
                    }
                },
                Err(e) => inner.backup_view("failed", Some(e), &name, None),
            }
        });
    }

    fn apply_import(self: &Arc<Self>) {
        let Some(pending) = lock(&self.pending_import).take() else {
            return;
        };
        if !pending.sections.any() {
            *lock(&self.pending_import) = Some(pending.clone());
            return self.backup_view(
                "failed",
                Some(backup::Error::NothingSelected),
                &pending.name,
                None,
            );
        }
        let inner = self.clone();
        self.spawn(async move {
            // Worked out again: what the person saw may be a little old.
            let plan = inner.selected_plan(&pending);
            let backup = Backup {
                settings: lock(&inner.saved).clone(),
                store: inner.read(State::store_data),
            };
            match inner
                .commit(plan.settings.clone(), plan.store.clone(), Some(backup))
                .await
            {
                Ok(()) => inner.backup_view("applied", None, &pending.name, Some(&plan)),
                Err(e) => inner.backup_view("failed", Some(e), &pending.name, None),
            }
        });
    }

    fn undo_import(self: &Arc<Self>) {
        let inner = self.clone();
        self.spawn(async move {
            let Some(backup) = lock(&inner.undo).clone() else {
                return inner.backup_view("failed", Some(backup::Error::NoBackup), "", None);
            };
            let target = backup.undo_from(&inner.read(State::store_data));
            // The alarm and the focus profiles are never part of a backup: undoing keeps what
            // the person changed since, like the import itself does.
            let current = lock(&inner.saved).clone();
            let settings = Settings {
                ui: ui::Ui {
                    first_start_done: current.ui.first_start_done,
                    ..backup.settings.ui.clone()
                },
                alarm: current.alarm.clone(),
                focus: current.focus.clone(),
                comfort: current.comfort.clone(),
                windows: current.windows.clone(),
                calls: current.calls.clone(),
                ..backup.settings.clone()
            };
            match inner.commit(settings, target, None).await {
                Ok(()) => {
                    *lock(&inner.undo) = None;
                    if let Some(path) = inner.paths.backup.clone() {
                        let _ = inner
                            .rt
                            .spawn_blocking(move || std::fs::remove_file(path))
                            .await;
                    }
                    inner.backup_view("undone", None, "", None);
                }
                Err(e) => inner.backup_view("failed", Some(e), "", None),
            }
        });
    }

    /// Writes the settings file and the account store, the store first. When the second write
    /// fails the first file goes back to what it was. `false`: not written (or wiped meanwhile).
    async fn write_files(
        self: &Arc<Self>,
        settings: &Settings,
        store: &super::store::StoreData,
        before: &super::store::StoreData,
        epoch: u64,
    ) -> bool {
        let (inner, settings, store, before) = (
            self.clone(),
            settings.clone(),
            store.clone(),
            before.clone(),
        );
        let done = self
            .rt
            .spawn_blocking(move || {
                let _io = lock(&inner.io);
                if inner.epoch() != epoch {
                    return false;
                }
                let (spath, tpath) = (inner.paths.settings.clone(), inner.paths.store.clone());
                if let Some(t) = &tpath
                    && store.save(t).is_err()
                {
                    return false;
                }
                if let Some(sp) = &spath
                    && settings.save(sp).is_err()
                {
                    if let Some(t) = &tpath {
                        let _ = before.save(t);
                    }
                    return false;
                }
                true
            })
            .await;
        done.unwrap_or(false)
    }

    /// Makes `settings` and `store` the state, in one step. With a backup:
    /// that is written first, and nothing changes when it cannot be.
    async fn commit(
        self: &Arc<Self>,
        settings: Settings,
        store: super::store::StoreData,
        backup: Option<Backup>,
    ) -> Result<(), backup::Error> {
        let epoch = self.epoch();
        if let Some(b) = backup {
            if let Some(path) = self.paths.backup.clone() {
                let text = b.to_text();
                let written = self
                    .rt
                    .spawn_blocking(move || {
                        super::fsutil::write_private_atomic(&path, text.as_bytes())
                    })
                    .await;
                if !matches!(written, Ok(Ok(()))) {
                    return Err(backup::Error::Write);
                }
            }
            *lock(&self.undo) = Some(b);
        }
        if self.epoch() != epoch {
            return Err(backup::Error::Write);
        }
        let before = self.read(State::store_data);
        // Both files first: when one cannot be written nothing changes, and the way back stays.
        if !self.write_files(&settings, &store, &before, epoch).await {
            return Err(backup::Error::Write);
        }
        let before_quantum = self.read(|s| s.require_quantum_safe);
        // What the organisation fixes stays, whatever the file says.
        let shown = policy::shown(&self.policy, &settings);
        self.update(|s| s.apply_import(&shown, &store));
        self.notify_reload(&shown);
        let quantum = shown.require_quantum_safe;
        self.save_settings(|f| *f = settings);
        self.persist_store();
        // What the backends hear: a changed policy restarts the account, a
        // changed privacy choice is pushed.
        let running = self.read(State::keys);
        let mut restart = Vec::new();
        for key in running {
            let (Some(old), Some(new)) = (
                before.accounts.iter().find(|m| m.id == key),
                store.accounts.iter().find(|m| m.id == key),
            ) else {
                continue;
            };
            if old.allow_unprotected != new.allow_unprotected || before_quantum != quantum {
                restart.push(key);
            } else if old.read_receipts != new.read_receipts
                || old.typing_indicator != new.typing_indicator
                || old.disabled_features != new.disabled_features
            {
                self.push_privacy(&key);
            }
        }
        self.policy_changed(restart);
        Ok(())
    }

    // ---- the update check ----

    fn save_update_state(self: &Arc<Self>) {
        self.update_dirty.store(true, Ordering::SeqCst);
        let (inner, epoch) = (self.clone(), self.epoch());
        self.rt.spawn_blocking(move || {
            let _io = lock(&inner.io);
            if inner.epoch() == epoch {
                inner.write_update_state();
            } else {
                // The data was wiped meanwhile: nothing may bring the file back.
                inner.update_dirty.store(false, Ordering::SeqCst);
            }
        });
    }

    /// Hands the plugin page's state to the snapshot.
    fn sync_plugins_view(&self) {
        let Some(p) = &self.plugins else { return };
        let (on, json, hosts) = (p.enabled(), p.view_json(), p.granted_hosts());
        self.update(|s| s.set_plugins_view(on, json, hosts));
    }

    fn plugins_command(self: &Arc<Self>, c: Command) {
        let Some(p) = &self.plugins else { return };
        match c {
            Command::SetPluginsEnabled(on) => {
                let _ = p.set_enabled(on);
            }
            Command::SetPluginEnabled { name, on } => {
                let _ = p.set_plugin_enabled(&name, on);
            }
            Command::GrantPlugin {
                name,
                permission,
                hosts,
            } => {
                let _ = p.grant(&name, &permission, &hosts);
            }
            Command::RevokePlugin { name, permission } => {
                let _ = p.revoke(&name, &permission);
            }
            Command::RetryPlugin(name) => p.retry(&name),
            Command::RescanPlugins => p.rescan(),
            Command::TestPlugin(name) => {
                // The page shows "running" while the call is under way.
                p.mark_testing(&name);
                self.sync_plugins_view();
                let inner = self.clone();
                self.spawn(async move {
                    if let Some(p) = &inner.plugins {
                        p.test(&name).await;
                    }
                    inner.sync_plugins_view();
                });
                return;
            }
            _ => {}
        }
        self.sync_plugins_view();
    }

    /// Writes the state when it changed. The caller holds `io`.
    fn write_update_state(&self) {
        let Some(path) = &self.paths.update_state else {
            return;
        };
        if !self.update_dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let stored = lock(&self.update_stored).clone();
        if stored.save(path).is_err() {
            self.update_dirty.store(true, Ordering::SeqCst);
            tracing::warn!("the update state could not be written");
        }
    }

    fn sync_update_view(&self) {
        let (available, dismissed) = {
            let st = lock(&self.update_stored);
            (st.available.clone(), st.dismissed.clone())
        };
        self.update(|s| s.set_update_available(available, &dismissed));
    }

    fn set_check_updates(self: &Arc<Self>, on: bool) {
        {
            let mut st = lock(&self.update_stored);
            st.enabled = on;
            if !on {
                st.available = None;
            }
        }
        self.update(|s| s.set_update_enabled(on));
        self.sync_update_view();
        self.save_update_state();
        if on {
            let inner = self.clone();
            self.spawn(async move { inner.check_updates().await });
        }
    }

    /// Asks for the releases when the check is on and a day has passed since
    /// the last request. The attempt is counted and stored before the request
    /// is made; a failure is quiet and waits for the next day.
    async fn check_updates(self: &Arc<Self>) {
        let Some(provider) = self.update_provider.clone() else {
            return;
        };
        if self.checking.swap(true, Ordering::SeqCst) {
            return;
        }
        let now = now_ms();
        let due = {
            let mut st = lock(&self.update_stored);
            let due = st.due(now);
            if due {
                st.last_check_ms = now;
            }
            due
        };
        if due {
            self.save_update_state();
            let epoch = self.epoch();
            let answer = provider.releases(update::UPDATE_REPO).await;
            let bytes_in = answer.as_ref().map_or(0, String::len);
            let entry = self.update(|s| {
                s.push_app_traffic(&whinchat_protocol::TrafficRecord {
                    time_ms: now,
                    host: update::API_HOST.into(),
                    feature: update::FEATURE.into(),
                    category: whinchat_protocol::DataCategory::Metadata,
                    bytes_out: 0,
                    bytes_in: bytes_in as u64,
                })
            });
            self.append_traffic(entry);
            // Switched off, or the data wiped, while the request was under way.
            if self.epoch() == epoch && lock(&self.update_stored).enabled {
                match answer {
                    Ok(body) => {
                        let found =
                            update::newest_above(&self.app_version, &body, update::UPDATE_REPO);
                        lock(&self.update_stored).available = found;
                    }
                    Err(FetchError::NotFound) => lock(&self.update_stored).available = None,
                    Err(FetchError::Failed) => {}
                }
                self.sync_update_view();
                self.save_update_state();
            }
        }
        self.checking.store(false, Ordering::SeqCst);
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

    /// The instance of a new account's sign-in: validated against what the
    /// backend needs, created under a fresh profile with the global policy.
    /// `None` after the failure has been shown.
    fn fresh_instance(self: &Arc<Self>, backend: &str, server: &str) -> Option<Arc<Fresh>> {
        self.cancel_sign_in();
        let info = self.read(|s| s.backend_info(backend).cloned());
        let (Some(factory), Some(info)) = (self.factory(backend), info) else {
            self.update(|s| s.sign_in_failed(ErrorKind::Unsupported));
            return None;
        };
        let server = server.trim();
        if info.needs_server && server.is_empty() {
            self.update(|s| s.sign_in_failed(ErrorKind::InvalidInput));
            return None;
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
            Err(e) => {
                self.update(|s| s.sign_in_failed(e.kind()));
                return None;
            }
        };
        let fresh = Arc::new(Fresh {
            backend: backend.to_string(),
            profile,
            server: (!server.is_empty()).then(|| server.to_string()),
            instance,
        });
        lock(&self.tasks).fresh = Some(fresh.clone());
        self.update(|s| s.sign_in_started(backend));
        Some(fresh)
    }

    fn begin_sign_in(
        self: &Arc<Self>,
        backend: &str,
        kind: whinchat_protocol::AccountKind,
        browser: bool,
        server: &str,
    ) {
        let Some(fresh) = self.fresh_instance(backend, server) else {
            return;
        };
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

    /// A backend that signs in with a user name and a password (Matrix): the
    /// password goes to the backend once, in this call, and is dropped with it;
    /// it is neither kept in the state nor printed.
    fn begin_password_sign_in(
        self: &Arc<Self>,
        backend: &str,
        server: &str,
        user: String,
        password: super::Password,
    ) {
        let needs = self.read(|s| s.backend_info(backend).is_some_and(|b| b.needs_password));
        let user = user.trim().to_string();
        if !needs || user.is_empty() || password.0.is_empty() {
            self.cancel_sign_in();
            let kind = if needs {
                ErrorKind::InvalidInput
            } else {
                ErrorKind::Unsupported
            };
            self.update(|s| s.sign_in_failed(kind));
            return;
        }
        let Some(fresh) = self.fresh_instance(backend, server) else {
            return;
        };
        let inner = self.clone();
        let handle = self.spawn(async move {
            let done = {
                let _busy = Busy::new(&inner);
                fresh
                    .instance
                    .sign_in_with_password(
                        &user,
                        &password.0,
                        whinchat_protocol::AccountKind::Personal,
                    )
                    .await
            };
            drop(password);
            inner.finish_sign_in(&fresh, done).await;
        });
        lock(&self.tasks).sign_in = Some(handle);
    }

    // ---- device verification ----

    /// Asks the account's other devices to verify (emoji comparison).
    fn start_verification(self: &Arc<Self>, key: &str) {
        let (Some(instance), Some(account)) =
            (self.instance(key), self.read(|s| s.account_of(key)))
        else {
            return;
        };
        if !self.update(|s| s.verify_begin(key, "")) {
            return;
        }
        if !self.read(|s| s.slot(key).is_some_and(|x| x.caps.device_verification)) {
            self.update(|s| s.verify_failed(ErrorKind::Unsupported));
            return;
        }
        let inner = self.clone();
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            // The own account: another device of the same person.
            match instance.start_verification(&account, &account).await {
                Ok(id) => inner.update(|s| s.verify_started(id)),
                Err(e) => inner.update(|s| s.verify_failed(e.kind())),
            }
        });
    }

    /// The instance, the account and the verification a call is about; `None`
    /// when the dialog shows another account's.
    fn verify_target(
        &self,
        key: &str,
    ) -> Option<(
        Arc<dyn Backend>,
        AccountId,
        whinchat_protocol::VerificationId,
    )> {
        let id = self.read(|s| s.verify_id(key))?;
        Some((self.instance(key)?, self.read(|s| s.account_of(key))?, id))
    }

    fn accept_verification(self: &Arc<Self>, key: &str) {
        let Some((instance, account, id)) = self.verify_target(key) else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            inner.update(State::verify_clear_error);
            if let Err(e) = instance.accept_verification(&account, &id).await {
                inner.update(|s| s.verify_failed(e.kind()));
            }
        });
    }

    fn confirm_verification(self: &Arc<Self>, key: &str, matches: bool) {
        let Some((instance, account, id)) = self.verify_target(key) else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            inner.update(State::verify_clear_error);
            if let Err(e) = instance.confirm_verification(&account, &id, matches).await {
                inner.update(|s| s.verify_failed(e.kind()));
            }
        });
    }

    fn cancel_verification(self: &Arc<Self>, key: &str) {
        let Some((instance, account, id)) = self.verify_target(key) else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            let done = instance.cancel_verification(&account, &id).await;
            // The service's own `Cancelled` event may never come (the flow is gone).
            inner.update(|s| {
                s.verify_cancelled_here();
                if let Err(e) = &done {
                    s.verify_failed(e.kind());
                }
            });
        });
    }

    /// The dialog is closed: a verification that still runs is ended first.
    fn close_verification(self: &Arc<Self>) {
        let running = self.read(State::verify_running);
        self.update(State::verify_close);
        if let Some((key, id)) = running
            && let (Some(instance), Some(account)) =
                (self.instance(&key), self.read(|s| s.account_of(&key)))
        {
            self.spawn(async move {
                let _ = instance.cancel_verification(&account, &id).await;
            });
        }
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
            tasks.step = None;
            tasks.fresh = None;
        }
        match done {
            Ok(_) => {
                let mut meta = AccountMeta::new(&fresh.backend, &fresh.profile);
                meta.server = fresh.server.as_deref().and_then(store::clean_server);
                // An imported account that waits for this sign-in lends its
                // label, colour and choices.
                let adopted = lock(&self.adopt)
                    .take()
                    .filter(|id| self.read(|s| s.adopt_placeholder(id, &mut meta)));
                if let Some(key) = self.register(fresh, meta, false).await {
                    if let Some(id) = adopted {
                        self.update(|s| s.remove_placeholder(&id));
                        self.persist_store();
                    }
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

    /// The same for a stepwise sign-in, which has words of its own.
    async fn stepwise_failed(self: &Arc<Self>, fresh: &Fresh, kind: ErrorKind) {
        {
            let mut tasks = lock(&self.tasks);
            tasks.fresh = None;
            tasks.step = None;
        }
        self.update(|s| s.sign_in_failed_stepwise(kind));
        self.discard(fresh).await;
    }

    /// A backend that asks for one input after the other (Telegram): starts
    /// the sign-in; the first step arrives as `sign_in_state == "step"`.
    fn begin_stepwise_sign_in(self: &Arc<Self>, backend: &str) {
        let stepwise = self.read(|s| s.backend_info(backend).is_some_and(|b| b.stepwise));
        if !stepwise {
            self.cancel_sign_in();
            self.update(|s| s.sign_in_failed(ErrorKind::Unsupported));
            return;
        }
        let Some(fresh) = self.fresh_instance(backend, "") else {
            return;
        };
        let inner = self.clone();
        let handle = self.spawn(async move {
            let begun = {
                let _busy = Busy::new(&inner);
                // Neither the method nor the kind means anything to such a backend.
                fresh
                    .instance
                    .begin_sign_in(
                        SignInMethod::DeviceCode,
                        whinchat_protocol::AccountKind::Personal,
                    )
                    .await
            };
            match begun {
                Ok(prompt) => inner.show_step(&fresh, prompt, None).await,
                Err(e) => inner.stepwise_failed(&fresh, e.kind()).await,
            }
        });
        lock(&self.tasks).sign_in = Some(handle);
    }

    /// Shows the step `prompt` asks for and keeps the prompt for the input.
    async fn show_step(
        self: &Arc<Self>,
        fresh: &Arc<Fresh>,
        prompt: SignInPrompt,
        error: Option<ErrorKind>,
    ) {
        let known = self.update(|s| {
            let known = s.sign_in_step(prompt.user_code.as_deref().unwrap_or(""), error);
            // The same step after a wrong input keeps its countdown.
            if known && error.is_none() {
                s.sign_in_step_info(&prompt.hint, prompt.expires_in_secs.unwrap_or(0));
            }
            known
        });
        if known {
            lock(&self.tasks).step = Some((fresh.clone(), prompt));
        } else {
            self.stepwise_failed(fresh, ErrorKind::Unsupported).await;
        }
    }

    /// The person's input for the current step. It goes to the backend once
    /// and is dropped (and overwritten) with this call; it is never kept,
    /// printed or logged. A second input while one is under way is ignored.
    fn continue_sign_in(self: &Arc<Self>, input: super::Password) {
        let Some((fresh, prompt)) = lock(&self.tasks).step.take() else {
            return;
        };
        let inner = self.clone();
        let handle = self.spawn(async move {
            let outcome = {
                let _busy = Busy::new(&inner);
                fresh.instance.continue_sign_in(&prompt, &input.0).await
            };
            drop(input);
            match outcome {
                Ok(SignInOutcome::Next(next)) => inner.show_step(&fresh, next, None).await,
                Ok(SignInOutcome::Done(account)) => inner.finish_sign_in(&fresh, Ok(account)).await,
                // A wrong input, a flood wait, no network: the same step stays valid.
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::InvalidInput | ErrorKind::RateLimited | ErrorKind::Network
                    ) =>
                {
                    inner.show_step(&fresh, prompt, Some(e.kind())).await;
                }
                Err(e) => inner.stepwise_failed(&fresh, e.kind()).await,
            }
        });
        if let Some(old) = lock(&self.tasks).sign_in.replace(handle) {
            old.abort();
        }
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
        tasks.step = None;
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
                        s.verify_forget_account(&key);
                        s.kb_forget_account(&key);
                        s.sign_in_reset();
                    });
                    inner.stop_events(&key);
                    inner.cache_remove_account(&key);
                    inner.drafts.remove_account(&key);
                    inner.contacts_forget_account(&key);
                    inner.pgp.forget_account(&key);
                    inner.mls.forget_account(&key);
                    inner.quick_forget_account(&key);
                    inner.comfort_forget_account(&key);
                    inner.convo_forget_account(&key);
                    inner.calls_forget_account(&key);
                    inner.sched_account_gone(&key);
                    inner.windows_forget_account(&key);
                    inner.update(|s| s.forget_thumbs(&key));
                    inner.stop_watch(&key);
                    inner.calendar_forget(&key);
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
                    inner.stop_watch(&key);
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
            inner.calendar_clear();
            inner.ai_forget();
            let io = inner.clone();
            let _ = inner
                .rt
                .spawn_blocking(move || {
                    let _io = lock(&io.io);
                    // Writes and starts that began earlier now drop their work.
                    io.epoch.fetch_add(1, Ordering::SeqCst);
                    // Every message cache and every key of it, also of removed accounts.
                    let known: Vec<String> = profiles
                        .iter()
                        .map(|(b, p)| store::account_id(b, p))
                        .collect();
                    io.cache_wipe_everything(&known);
                    io.drafts.destroy();
                    io.contacts.destroy();
                    io.quick.store.destroy();
                    io.privlock.reset();
                    io.pgp.destroy();
                    io.mls.destroy();
                    io.sched_wipe();
                    // Before the files go: a write of the seen marks that comes later finds
                    // nothing of the old ones.
                    io.convo_wipe();
                    let wiped =
                        wipe::remove_all(&io.paths.roots, &doomed_paths(&io.paths, &profiles));
                    // Still under the lock: no write sees the old state, and
                    // none can bring a file back.
                    let defaults = Settings::defaults(io.lang_env.as_deref());
                    *lock(&io.saved) = defaults.clone();
                    // The check is off again; nothing may write its state back.
                    *lock(&io.update_stored) = Stored::default();
                    io.update_dirty.store(false, Ordering::SeqCst);
                    // What the organisation fixes stays fixed after a wipe, too.
                    let shown = policy::shown(&io.policy, &defaults);
                    io.notify_reload(&shown);
                    io.net_forget();
                    io.ai_wipe();
                    io.reset_link_previews();
                    io.reset_crash_reports();
                    io.windows_wipe();
                    io.calls_wipe();
                    io.update(|s| {
                        s.reset(&shown);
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
        // While the panic lock is on, almost nothing is accepted.
        let command = if self.is_locked() {
            let Some(c) = Self::locked_filter(command) else {
                return;
            };
            c
        } else {
            command
        };
        // Changes of the stored per-account choices, then saved.
        let stored = |inner: &Arc<Self>, changed: bool| {
            if changed {
                inner.persist_store();
            }
        };
        if let Err(why) = self.policy_gate(&command) {
            return self.policy_denied(&why);
        }
        match command {
            Command::BeginSignIn {
                backend,
                kind,
                browser,
                server,
            } => self.begin_sign_in(&backend, kind, browser, &server),
            Command::BeginPasswordSignIn {
                backend,
                server,
                user,
                password,
            } => self.begin_password_sign_in(&backend, &server, user, password),
            Command::CompleteSignIn(address) => self.complete_sign_in(address),
            Command::BeginStepwiseSignIn { backend } => self.begin_stepwise_sign_in(&backend),
            Command::ContinueSignIn(input) => self.continue_sign_in(input),
            Command::StartVerification(key) => self.start_verification(&key),
            Command::AcceptVerification(key) => self.accept_verification(&key),
            Command::ConfirmVerification(key, matches) => self.confirm_verification(&key, matches),
            Command::CancelVerification(key) => self.cancel_verification(&key),
            Command::CloseVerification => self.close_verification(),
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
            Command::SetCallsPrivatePeers(key, on) => {
                let c = self.update(|s| s.set_calls_private_peers(&key, on));
                stored(self, c);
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
                self.notify_forget_area(&id);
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
            } if account == super::state::APP_SHEET => {
                if feature == update::FEATURE {
                    self.set_check_updates(enabled);
                } else if feature == super::plugins::FEATURE {
                    self.plugins_command(Command::SetPluginsEnabled(enabled));
                } else if feature == super::linkpreview::FEATURE {
                    self.set_link_previews(enabled);
                } else if feature == super::crashreport::FEATURE {
                    self.set_crash_reports(enabled);
                } else if self.pgp.set_feature(&feature, enabled) {
                    // The switch is on the data sheet; the key page shows it too.
                }
            }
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
            Command::Notify(c) => self.notify_command(c),
            Command::SetNotificationHideContent(on) => {
                self.update(|s| s.notification_hide_content = on);
                self.save_switches();
            }
            Command::SetCallsHideIp(on) => {
                self.update(|s| s.calls_hide_ip = on);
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
            Command::SetUi(key, value) => {
                if self.update(|s| s.set_ui(&key, &value)) {
                    // Only this choice goes to the file, not a command-line override.
                    self.save_settings(|f| _ = f.ui.set(&key, &value));
                }
            }
            Command::SelectSecond {
                account,
                conversation,
            } => self.select_second(&account, &conversation),
            Command::FocusPane(n) => self.focus_pane(n),
            Command::ClearError => self.update(State::clear_error),
            Command::ExportSettings(path) => self.export_settings(path),
            Command::PreviewImport(path) => self.preview_import(path),
            Command::ApplyImport => self.apply_import(),
            Command::CancelImport => {
                *lock(&self.pending_import) = None;
                *lock(&self.pending_age) = None;
                self.backup_view("idle", None, "", None);
            }
            Command::ExportSettingsEncrypted { path, passphrase } => {
                self.export_settings_encrypted(path, passphrase);
            }
            Command::ImportPassphrase(passphrase, cost_agreed) => {
                self.import_passphrase(passphrase, cost_agreed);
            }
            Command::ImportSection { name, on } => self.set_import_section(&name, on),
            Command::UndoImport => self.undo_import(),
            Command::SignInAs(id) => {
                let exists = self.read(|s| s.placeholders_json().contains(&format!("\"{id}\"")));
                *lock(&self.adopt) = exists.then_some(id);
            }
            Command::RemovePlaceholder(id) => {
                let c = self.update(|s| s.remove_placeholder(&id));
                stored(self, c);
            }
            c @ (Command::SetCacheRetention(..)
            | Command::ClearCache(_)
            | Command::ClearAllCaches
            | Command::RefreshCache
            | Command::Search { .. }
            | Command::ClearSearch
            | Command::OpenMessage { .. }
            | Command::ClearJump) => self.cache_command(c),
            c @ (Command::RotateKeys | Command::RotateKeysOnNextStart) => self.rotation_command(c),
            Command::RestartProcess(key) => self.restart_process(&key),
            Command::Privacy(c) => self.privacy_command(c),
            Command::Message(c) => self.message_command(c),
            Command::Media(c) => self.media_command(c),
            Command::Keys(c) => self.keys_command(c),
            Command::Sso(c) => self.sso_command(c),
            Command::Spaces(c) => self.spaces_command(c),
            Command::Calendar(c) => self.calendar_command(c),
            Command::Contacts(c) => self.contacts_command(c),
            Command::Focus(c) => self.focus_command(c),
            Command::Window(c) => self.windows_command(c),
            Command::Quick(c) => self.quick_command(c),
            Command::Comfort(c) => self.comfort_command(c),
            Command::Convo(c) => self.convo_command(c),
            Command::Call(c) => self.calls_command(c),
            Command::Sched(c) => self.sched_command(c),
            Command::Rules(c) => self.rules_command(c),
            Command::Ai(c) => self.ai_command(c),
            Command::LoadMoreConversations => self.load_more_all(),
            Command::SearchConversationsOnServer(q) => self.conv_search(&q, true),
            Command::LoadOlder {
                account,
                conversation,
            } => self.load_older(&account, &conversation),
            Command::SetCheckUpdates(on) => self.set_check_updates(on),
            c @ (Command::SetProxy { .. } | Command::AddCaFile(_) | Command::RemoveCa(_)) => {
                self.net_command(c);
            }
            Command::WriteSupportBundle {
                folder,
                include_hosts,
            } => self.write_support_bundle(&folder, include_hosts),
            c @ (Command::SetPluginsEnabled(_)
            | Command::SetPluginEnabled { .. }
            | Command::GrantPlugin { .. }
            | Command::RevokePlugin { .. }
            | Command::TestPlugin(_)
            | Command::RetryPlugin(_)
            | Command::RescanPlugins) => self.plugins_command(c),
            Command::DismissUpdate => {
                lock(&self.update_stored).dismissed = self
                    .read(|s| s.update_notice().map(|a| a.version.clone()))
                    .unwrap_or_default();
                self.sync_update_view();
                self.save_update_state();
            }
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
        let settings_path = config.paths.settings.clone();
        let paths = config.paths;
        let convo = convo::Convo::new(&paths.drafts);
        // A store or settings file that does not read is moved aside first: the defaults used
        // instead must never be written over it. So are the privacy and network settings (an
        // app lock or a manual proxy must not vanish without a word).
        let set_aside = aside_checked(&paths)
            .into_iter()
            .filter(|(p, max)| super::profilecheck::set_aside_unreadable(p, *max))
            .count()
            > 0;
        let stored = config.initial_store.unwrap_or_else(|| {
            paths
                .store
                .as_deref()
                .map_or_else(StoreData::default, StoreData::load)
        });
        let mut saved = paths.settings.as_deref().map_or_else(
            || Settings::defaults(lang_env.as_deref()),
            |p| Settings::load(p, lang_env.as_deref()),
        );
        // A profile that has an account (or a file that had to be moved aside) is not new,
        // whatever its settings say: no first-start wizard for it (the flag is kept, so the
        // wizard never comes later).
        if !saved.ui.first_start_done && (!stored.accounts.is_empty() || set_aside) {
            saved.ui.first_start_done = true;
            if let Some(p) = settings_path.as_deref() {
                let _ = saved.save(p);
            }
        }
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
        // What is shown: the saved display choices, the desktop's wish for motion, and the
        // command-line overrides of this run.
        let mut ui = saved.ui.clone();
        ui.system_reduced_motion = ui::system_reduces_motion(&|n| std::env::var(n).ok());
        if let Some(n) = config.font_scale_override {
            ui.font_scale = ui::clamp_scale(i64::from(n));
        }
        ui.compact = config.compact_override.unwrap_or(ui.compact);
        ui.split = config.split_override.unwrap_or(ui.split);
        let shown = Settings {
            ui,
            ..saved.clone()
        };
        // What the organisation fixes replaces the saved choice (the file keeps the choice).
        let shown = policy::shown(&config.policy, &shown);
        let log = paths
            .traffic
            .as_deref()
            .map_or_else(TrafficLog::default, |p| TrafficLog::load(p, now_ms()));
        let backends = config
            .factories
            .iter()
            .map(|f| BackendInfo::of(f.id()))
            .collect();
        let mut state = State::new(Init {
            backends,
            store: stored,
            settings: &shown,
            language: &language,
            theme: &theme,
            accent: &accent,
            traffic: log,
        });
        if set_aside {
            state.set_error_key("error-profile-aside");
        }
        let stored_update = paths
            .update_state
            .as_deref()
            .map_or_else(Stored::default, Stored::load);
        let backup = paths
            .backup
            .as_deref()
            .and_then(|p| Backup::load(p, lang_env.as_deref()));
        let app_version = config
            .app_version
            .as_deref()
            .and_then(Version::parse)
            .or_else(|| Version::parse(env!("CARGO_PKG_VERSION")))
            .unwrap_or_else(|| Version::parse("0.0.0").expect("a valid version"));
        let ai_paths = paths.clone();
        let keys = config.key_store.clone();
        let contacts = contactbook::ContactBook::new(super::contacts::sealed::ContactStore::open(
            paths.contacts.clone(),
            keys.clone(),
        ));
        let quick_store = Arc::new(super::quick::QuickStore::open(
            paths.quick.clone(),
            keys.clone(),
        ));
        let pgp_demo = config.pgp.is_none();
        let pgp = super::pgp::Pgp::new(
            rt.clone(),
            super::pgp::path_beside(&paths.drafts),
            keys.clone(),
            config.pgp.unwrap_or_else(super::pgp::Wiring::none),
            on_change.clone(),
        );
        if pgp_demo {
            pgp.allow_demo();
        }
        state.set_pgp(pgp.clone());
        let mls = super::mls::Mls::new(
            super::mls::path_beside(&paths.drafts),
            keys.clone(),
            on_change.clone(),
        );
        state.set_mls(mls.clone());
        let sched_keys = keys.clone();
        let drafts = Arc::new(super::vault::Drafts::open(paths.drafts.clone(), keys));
        let cache = match (&paths.cache_dir, config.key_store) {
            (Some(dir), Some(keys)) => {
                let mut cfg = super::cache::Config::new(dir.clone(), keys);
                cfg.max_days = config.policy.retention_cap_days();
                Some(cachewire::Wire::start(super::cache::Cache::new(cfg)))
            }
            _ => None,
        };
        let saved_for_focus = saved.clone();
        let privlock = privlock::PrivLock::new(&paths);
        let sched = sched::Sched::new(
            Arc::new(super::schedvault::Scheduled::open(
                paths.sched_dir(),
                sched_keys,
            )),
            config
                .clock
                .clone()
                .unwrap_or_else(|| Arc::new(super::notify::SystemClock { offset: || 0 })),
        );
        let rules = rules::RulesHub::load(paths.rules_file());
        let notify =
            notifications::Notify::new(config.notify_sink, config.clock, config.tray, &shown);
        let link_previews = config.link_previews.map(|c| {
            Arc::new(super::linkpreview::LinkPreviews::start(
                rt,
                c,
                on_change.clone(),
            ))
        });
        // The devices of calls (docs/device-privacy.md): choices beside the settings file.
        let devices = super::devices::DeviceHost::new(
            config.calls.devices.factory.clone(),
            settings_path
                .as_deref()
                .and_then(|p| p.parent())
                .map(|d| d.join("devices.json")),
            on_change.clone(),
        );
        devices.set_policy(
            config.policy.calls_allowed(),
            config.policy.call_video_allowed(),
        );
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
            pending_import: Mutex::new(None),
            pending_age: Mutex::new(None),
            undo: Mutex::new(backup),
            adopt: Mutex::new(None),
            update_provider: config.release_provider,
            update_stored: Mutex::new(stored_update.clone()),
            update_dirty: std::sync::atomic::AtomicBool::new(false),
            checking: std::sync::atomic::AtomicBool::new(false),
            app_version,
            cache,
            notify,
            controls: config.controls.into_iter().collect(),
            demo_process: config.demo_process,
            staging: config.staging,
            decoder: config.decoder,
            plugins: config
                .plugins
                .map(|c| super::plugins::Plugins::open(rt.clone(), c)),
            link_previews,
            crash_reports: config.crash_reports,
            previews: tokio::sync::Semaphore::new(3),
            drafts,
            cal: calendar::Cal::new(),
            policy: config.policy,
            net: net::Net::open(settings_path.as_deref(), config.secrets),
            contacts,
            focus: focusmode::FocusMode::new(&saved_for_focus),
            quick: quick::Quick::new(quick_store),
            privlock,
            pgp,
            mls,
            sched,
            rules,
            ai: ai::AiHub::new(&ai_paths, config.ai),
            win: windows::WinHub::new(
                saved_for_focus.ui.restore_windows,
                saved_for_focus.windows.open_list(),
            ),
            convo,
            calls: calls::CallsHub::new(config.calls, devices),
            paging: Mutex::default(),
        });
        inner.calls_start_actor();
        let traffic = Arc::downgrade(&inner);
        inner
            .pgp
            .set_traffic_hook(Arc::new(move |host, feature, out, received| {
                if let Some(inner) = traffic.upgrade() {
                    inner.pgp_traffic(host, feature, out, received);
                }
            }));
        let activate = Arc::downgrade(&inner);
        inner
            .notify
            .sink()
            .on_activate(Arc::new(move |account, conversation| {
                if let Some(inner) = activate.upgrade() {
                    inner.notify_command(NotifyCommand::Open {
                        account: account.to_string(),
                        conversation: conversation.to_string(),
                    });
                }
            }));
        let events = Arc::downgrade(&inner);
        inner.notify.tray().on_event(Arc::new(move |event| {
            if let Some(inner) = events.upgrade() {
                inner.tray_event(event);
            }
        }));
        inner.update(|s| {
            s.set_update_enabled(stored_update.enabled);
            s.set_update_available(stored_update.available.clone(), &stored_update.dismissed);
        });
        inner.backup_view("idle", None, "", None);
        inner.apply_policy_at_start();
        inner.wire_network_rules();
        inner.net_apply(false);
        inner.sync_plugins_view();
        if let Some(p) = &inner.plugins {
            // Every request a plugin makes is a line of the connection log (host and size only).
            let weak = Arc::downgrade(&inner);
            p.on_traffic(Arc::new(move |rec| {
                if let Some(inner) = weak.upgrade() {
                    let entry = inner.update(|s| s.push_app_traffic(&rec));
                    inner.append_traffic(entry);
                }
            }));
        }
        inner.windows_init();
        inner.wire_link_previews();
        inner.wire_crash_reports();
        inner.wire_features();
        inner.ai_start();
        inner.start_cache();
        inner.rules_init();
        inner.rotate_if_requested();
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
                // Starting from now, not from the task's first step: a focus run's end waits.
                inner.update(|s| s.set_starting(&store::account_id(&backend, &profile), true));
                let (i, backend) = (inner.clone(), backend.clone());
                inner.spawn(async move { i.restore(backend, profile).await });
            }
        }
        inner.rewrite_traffic();
        Self::prune_periodically(&inner);
        Self::check_updates_periodically(&inner);
        inner.comfort_apply();
        Self::notify_periodically(&inner);
        inner.flush_drafts_periodically();
        inner.focus_resume();
        Self::focus_periodically(&inner);
        inner.quick_register_builtin();
        inner.quick_flush_periodically();
        Self::sched_periodically(&inner);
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

    /// Releases notices that waited for their turn and ends a pause on time.
    fn notify_periodically(inner: &Arc<Inner>) {
        let weak: Weak<Inner> = Arc::downgrade(inner);
        inner.rt.spawn(async move {
            loop {
                tokio::time::sleep(NOTIFY_EVERY).await;
                let Some(inner) = weak.upgrade() else { return };
                inner.notify_tick();
                inner.quick_tick();
                inner.comfort_tick();
            }
        });
    }

    /// The schedule and the timer of the focus profiles, and the presences that wait.
    fn focus_periodically(inner: &Arc<Inner>) {
        let weak: Weak<Inner> = Arc::downgrade(inner);
        inner.rt.spawn(async move {
            loop {
                tokio::time::sleep(NOTIFY_EVERY).await;
                let Some(inner) = weak.upgrade() else { return };
                inner.focus_tick();
            }
        });
    }

    /// Sends what is due and asks about what was missed, once a second.
    fn sched_periodically(inner: &Arc<Inner>) {
        let weak: Weak<Inner> = Arc::downgrade(inner);
        inner.rt.spawn(async move {
            loop {
                tokio::time::sleep(sched::SCHED_EVERY).await;
                let Some(inner) = weak.upgrade() else { return };
                inner.sched_tick().await;
            }
        });
    }

    /// Asks for a new version at the start and then every hour whether a
    /// day has passed since the last request (the rule is in `check_updates`).
    fn check_updates_periodically(inner: &Arc<Inner>) {
        let weak: Weak<Inner> = Arc::downgrade(inner);
        inner.rt.spawn(async move {
            loop {
                let Some(inner) = weak.upgrade() else { return };
                inner.check_updates().await;
                drop(inner);
                tokio::time::sleep(UPDATE_POLL).await;
            }
        });
    }

    /// Starts the scheduler of the real-time calendar mirroring: once a minute
    /// every pair that is switched on for it is looked at. A real run calls this;
    /// a demo run and the tests do not, so nothing is ever mirrored there by itself.
    pub fn start_calendar_scheduler(&self) {
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        self.inner.rt.spawn(async move {
            loop {
                tokio::time::sleep(CALENDAR_EVERY).await;
                let Some(inner) = weak.upgrade() else { return };
                inner.calendar_tick().await;
            }
        });
    }

    /// One step of the calendar scheduler (tests drive it by hand).
    #[cfg(test)]
    pub async fn calendar_tick(&self) {
        self.inner.calendar_tick().await;
    }

    /// What the `Ai` singleton shows.
    pub fn ai_view(&self) -> super::AiView {
        self.inner.ai_view()
    }

    /// The hook of the policy: `true` switches the local AI features off (they are refused and
    /// their memory is cleared); `false` gives them back to the person's own switches.
    #[allow(dead_code)] // called by the policy once merged
    pub fn set_ai_policy_forbidden(&self, forbidden: bool) {
        self.inner.ai_set_forbidden(forbidden);
    }

    /// Whether the local AI features may be used at all (the policy does not forbid them).
    pub fn ai_allowed(&self) -> bool {
        self.inner.ai_allowed()
    }

    /// What the `Calendar` singleton shows.
    pub fn calendar_view(&self) -> CalendarView {
        if self.inner.is_locked() {
            return CalendarView::default();
        }
        self.inner.calendar_view()
    }

    /// Writes what is pending (the message cache); call when the program ends.
    pub fn shutdown(&self) {
        self.inner.calls_hang_up_for_exit();
        self.inner.drafts.flush();
        self.inner.contacts.flush();
        self.inner.quick.store.flush();
        self.inner.sched.store.flush();
        {
            let _io = lock(&self.inner.io);
            self.inner.write_update_state();
            // The program ends with `exit`: a write of the account store still on the blocking
            // pool would be lost (an account removed just before quitting came back). After
            // "delete all data" (no file, no account) nothing is written back.
            if let Some(path) = &self.inner.paths.store {
                let data = self.inner.read(State::store_data);
                if (path.exists() || !data.accounts.is_empty() || !data.areas.is_empty())
                    && data.save(path).is_err()
                {
                    tracing::warn!("the account store could not be written");
                }
            }
        }
        if let Some(w) = &self.inner.cache {
            w.flush();
            w.cache.checkpoint();
        }
    }

    /// A user action. Never blocks; the work runs on the tokio runtime.
    pub fn dispatch(&self, command: Command) {
        self.inner.dispatch(command);
    }

    /// What the `Contacts` singleton shows.
    pub fn contacts_view(&self) -> ContactsView {
        self.inner.contacts_view()
    }

    /// The people the search can filter by, as JSON (see `hub/searchwho.rs`).
    pub fn search_who(&self, query: &str, accounts_json: &str) -> String {
        self.inner.search_who(query, accounts_json)
    }

    /// The entries that match a search text, as JSON.
    pub fn contacts_find(&self, query: &str) -> String {
        self.inner.contacts_find(query)
    }

    /// The contact of a writer of an account, as JSON; `""` for none.
    pub fn contacts_card(&self, account: &str, name: &str, sender_id: &str) -> String {
        self.inner.contacts_card(account, name, sender_id)
    }

    /// What the `Windows` singleton shows.
    pub fn windows_view(&self) -> WindowsView {
        self.inner.windows_view()
    }

    /// The rows of the window `id` (also empty while the panic lock is on).
    pub fn window_message_rows(&self, id: u32) -> Vec<MsgRow> {
        if self.inner.is_locked() {
            return Vec::new();
        }
        self.inner.read(|s| s.window_message_rows(id))
    }

    /// What the `Focus` singleton shows.
    pub fn focus_view(&self) -> FocusView {
        self.inner.focus_view()
    }

    /// One step of the timer of the focus profiles (tests drive it by hand).
    #[cfg(test)]
    pub fn focus_tick(&self) {
        self.inner.focus_tick();
    }

    /// Ends every call at once (the lock screen and the panic shortcut use this; `why` is what
    /// the log says).
    #[cfg(test)]
    pub fn end_all_calls(&self, why: whinchat_protocol::Block) {
        self.inner.calls_end_all(why);
    }

    /// The media process of calls runs (tests).
    #[cfg(test)]
    pub fn calls_media_running(&self) -> bool {
        self.inner.calls_media_running()
    }

    /// The runtime of the core's work (the QR scan sends its frames to the decoder on it).
    pub fn runtime(&self) -> Handle {
        self.inner.rt.clone()
    }

    /// The host of the devices of calls: lists, choices, the settings test, push-to-talk.
    pub fn call_devices(&self) -> std::sync::Arc<super::devices::DeviceHost> {
        self.inner.calls.devices.clone()
    }

    /// What the calls look like now: the calls that exist and the log.
    pub fn calls_view(&self) -> super::CallsView {
        self.inner.calls_view()
    }

    /// Test hook: an event as the media process would send it.
    #[cfg(test)]
    pub fn calls_inject_media(&self, event: whinchat_media::proto::Event) {
        self.inner.calls_inject_media(event);
    }

    /// Test hook: a message as the network pump of calls would send it.
    #[cfg(test)]
    pub(in crate::core) fn calls_inject_net(&self, msg: calls_net::NetMsg) {
        self.inner.calls_inject_net(msg);
    }

    /// Fills the call log with a few synthetic lines (the demo's `--view callList`).
    pub fn calls_seed_demo_log(&self) {
        self.inner.calls_seed_demo_log();
    }

    /// `direct`, `group` or `""`: whether a conversation can be called, and as what.
    pub fn call_conversation_kind(&self, account: &str, conversation: &str) -> &'static str {
        self.inner
            .read(|s| s.call_conversation_kind(account, conversation))
    }

    /// The newest remote picture of a call as a `data:image/bmp` URL (`""` for none).
    pub fn call_frame_url(&self, account: &str, call: &str) -> String {
        self.inner.calls_frame_url(account, call)
    }

    /// What the `Convo` singleton shows.
    pub fn convo_view(&self) -> super::ConvoView {
        self.inner.convo_view()
    }

    /// Writes the seen marks of the "@ me" list as they are in memory (tests only).
    #[cfg(test)]
    pub fn convo_save_seen(&self) {
        self.inner.convo.save_seen();
    }

    /// What the `Quick` singleton shows.
    pub fn quick_view(&self) -> QuickView {
        self.inner.quick_view()
    }

    /// The bookmarks that match, as JSON, newest first (see `docs/gui-contract.md`).
    pub fn quick_bookmarks(&self, query: &str, tag: &str, account: &str) -> String {
        self.inner.quick_bookmarks_json(query, tag, account)
    }

    /// The bookmark of a message (`message` empty: of the conversation); `""` for none.
    pub fn quick_bookmark_of(&self, account: &str, conversation: &str, message: &str) -> String {
        self.inner
            .quick_bookmark_of_json(account, conversation, message)
    }

    /// The reply-later mark of a conversation as JSON; `""` for none.
    pub fn quick_later_of(&self, account: &str, conversation: &str) -> String {
        self.inner.quick_later_of_json(account, conversation)
    }

    /// The commands of the palette that match `query`, `[{id, title}]`, best first.
    pub fn quick_commands(&self, query: &str, limit: usize) -> String {
        self.inner.quick_commands_json(query, limit)
    }

    /// A snippet with its placeholders filled in for a conversation; `""` for no snippet.
    pub fn quick_expand(&self, id: &str, account: &str, conversation: &str) -> String {
        self.inner.quick_expand(id, account, conversation)
    }

    /// Registers a command for the palette. `false` when the id is empty or taken. Features
    /// call this after `Core::start`; see `docs/quick-access.md`.
    #[allow(dead_code)] // the API for features that add commands
    pub fn register_command(&self, entry: super::quick::Entry) -> bool {
        self.inner.quick_register(entry)
    }

    /// Seals the quick-access data under a new key (for the store key rotation); `true`
    /// when the new key is in use.
    #[allow(dead_code)] // called by the key rotation
    pub fn quick_rotate_key(&self) -> bool {
        self.inner.quick.store.rotate_key()
    }

    /// One step of the timer that announces reminders (tests drive it by hand).
    #[cfg(test)]
    pub fn quick_tick(&self) {
        self.inner.quick_tick();
    }

    /// What the `Comfort` singleton shows.
    pub fn comfort_view(&self) -> ComfortView {
        self.inner.comfort_view()
    }

    /// One step of the timer that ends mutes (tests drive it by hand).
    #[cfg(test)]
    pub fn comfort_tick(&self) {
        self.inner.comfort_tick();
    }

    /// What the `Notifications` singleton shows.
    pub fn notify_view(&self) -> NotifyView {
        self.inner.notify_view()
    }

    /// One step of the timer that releases waiting notices (tests drive it by hand).
    #[cfg(test)]
    pub fn notify_tick(&self) {
        self.inner.notify_tick();
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut s = self.inner.read(State::snapshot);
        if self.inner.is_locked() {
            privlock::blank(&mut s);
        }
        s
    }

    pub fn accounts_rows(&self) -> Vec<AccountRow> {
        self.inner.read(State::accounts_rows)
    }

    pub fn areas_rows(&self) -> Vec<AreaRow> {
        self.inner.read(State::areas_rows)
    }

    /// Empty while the panic lock is on (also the two lists below).
    pub fn conversation_rows(&self) -> Vec<ConvRow> {
        if self.inner.is_locked() {
            return Vec::new();
        }
        self.inner.read(State::conversation_rows)
    }

    pub fn message_rows(&self) -> Vec<MsgRow> {
        if self.inner.is_locked() {
            return Vec::new();
        }
        self.inner.read(State::message_rows)
    }

    pub fn second_message_rows(&self) -> Vec<MsgRow> {
        if self.inner.is_locked() {
            return Vec::new();
        }
        self.inner.read(State::second_message_rows)
    }

    // ---- the panic lock and the tracker remover (`hub/privlock.rs`) ----

    /// Locks at once: the interface shows only the lock screen, the keys and the decrypted data
    /// leave the memory. The command palette and the shortcut call this too.
    pub fn panic_lock(&self) {
        self.inner
            .dispatch(Command::Privacy(PrivacyCommand::PanicLock));
    }

    #[allow(dead_code)] // for the interface and for stores that register a hook
    pub fn is_locked(&self) -> bool {
        self.inner.is_locked()
    }

    /// What the `Privacy` singleton shows.
    pub fn privacy_view(&self) -> PrivacyView {
        self.inner.privacy_view()
    }

    /// A link cleaned by the person's choices: `{"url","removed","unwrapped","changed"}`.
    pub fn clean_link(&self, url: &str) -> String {
        self.inner.clean_link_json(url)
    }

    /// The rich text of a message, its links cleaned when the person chose that display.
    pub fn display_html(&self, html: &str) -> String {
        self.inner.display_html(html)
    }

    /// Another store that keeps keys or decrypted data registers here to hear of the lock.
    #[allow(dead_code)] // the entry for the other stores (contacts); none registers yet
    pub fn add_lock_hook(&self, hook: LockHook) {
        self.inner.privlock.add_hook(hook);
    }

    /// Registers what changes the keys of the local stores (see [`KeyRotator`]).
    #[allow(dead_code)] // the entry for the key rotation; none registers yet
    pub fn set_key_rotator(&self, rotator: KeyRotator) {
        self.inner.privlock.set_rotator(rotator);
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
