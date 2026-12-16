//! The hub: runs the backends' async work on the tokio runtime and feeds the
//! results into the [`State`]. The state sits behind a `std::sync::Mutex`,
//! locked for short, synchronous sections only, never across an `await`.

use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::StreamExt;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use whinchat_protocol::{Account, AccountId, Backend, ErrorKind, SignInMethod, SignInPrompt};

use super::state::{SendJob, State, presence_from_name};
use super::{Command, SettingsStore, Snapshot, ids, settings};

/// How many conversations and messages are asked for.
const LIMIT: usize = 50;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Tasks {
    /// The event reader of each backend, by backend index.
    events: Vec<Option<JoinHandle<()>>>,
    /// The running sign-in (begin and device-code wait, or the completion).
    sign_in: Option<JoinHandle<()>>,
    /// The browser sign-in that waits for the address.
    prompt: Option<(usize, SignInPrompt)>,
}

struct Inner {
    rt: Handle,
    backends: Vec<Arc<dyn Backend>>,
    state: Mutex<State>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    settings_path: Option<PathBuf>,
    /// What the file holds; command-line overrides are not part of it.
    saved: Mutex<settings::Settings>,
    tasks: Mutex<Tasks>,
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

/// How long the service needs to show a new endpoint as online.
const PRESENCE_SETTLE: std::time::Duration = std::time::Duration::from_secs(2);

impl Inner {
    /// Changes the state, then tells the UI (after the lock is released).
    fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let r = f(&mut lock(&self.state));
        (self.on_change)();
        r
    }

    fn spawn(self: &Arc<Self>, task: impl Future<Output = ()> + Send + 'static) -> JoinHandle<()> {
        self.rt.spawn(task)
    }

    /// Accounts, conversations, event stream, presence of one backend.
    async fn load_backend(self: &Arc<Self>, idx: usize) {
        let _busy = Busy::new(self);
        let backend = &self.backends[idx];
        match backend.accounts().await {
            Ok(accounts) => self.update(|s| s.set_accounts(idx, accounts)),
            Err(e) => {
                self.forget_backend(idx);
                if e.kind() != ErrorKind::NotSignedIn {
                    self.update(|s| s.set_error(e.kind()));
                }
                return;
            }
        }
        if !lock(&self.state).has_accounts(idx) {
            self.forget_backend(idx);
            return;
        }
        let Some(account) = self.account_of(idx) else {
            return;
        };
        self.reload_conversations(idx).await;
        match backend.events(&account).await {
            Ok(stream) => self.start_events(idx, stream),
            Err(e) if e.kind() == ErrorKind::NotSignedIn => {}
            Err(e) => self.update(|s| s.set_error(e.kind())),
        }
        if let Ok(p) = backend.presence(&account).await {
            self.update(|s| s.set_presence(idx, p));
        }
    }

    /// The account the backend instance works with.
    fn account_of(&self, idx: usize) -> Option<AccountId> {
        lock(&self.state).active_account(idx)
    }

    fn forget_backend(&self, idx: usize) {
        self.stop_events(idx);
        self.update(|s| s.clear_backend(idx));
    }

    async fn reload_conversations(&self, idx: usize) {
        let Some(account) = self.account_of(idx) else {
            return;
        };
        match self.backends[idx].conversations(&account, LIMIT).await {
            Ok(list) => self.update(|s| s.set_conversations(idx, list)),
            Err(e) => self.update(|s| s.set_error(e.kind())),
        }
    }

    fn stop_events(&self, idx: usize) {
        if let Some(h) = lock(&self.tasks).events.get_mut(idx).and_then(Option::take) {
            h.abort();
        }
    }

    fn start_events(
        self: &Arc<Self>,
        idx: usize,
        mut stream: whinchat_protocol::BoxStream<'static, whinchat_protocol::Event>,
    ) {
        self.stop_events(idx);
        let inner = self.clone();
        let handle = self.spawn(async move {
            while let Some(event) = stream.next().await {
                // The service shows us as online only once the endpoint is
                // registered, so read the presence again after (re)connecting.
                if matches!(
                    event,
                    whinchat_protocol::Event::Connection(
                        whinchat_protocol::ConnectionState::Connected
                    )
                ) {
                    let again = inner.clone();
                    inner.spawn(async move {
                        tokio::time::sleep(PRESENCE_SETTLE).await;
                        let Some(account) = again.account_of(idx) else {
                            return;
                        };
                        if let Ok(p) = again.backends[idx].presence(&account).await {
                            again.update(|s| s.set_presence(idx, p));
                        }
                    });
                }
                if inner.update(|s| s.apply_event(idx, event)) {
                    inner.reload_conversations(idx).await;
                }
            }
            inner.update(|s| s.set_connection(idx, None));
        });
        if let Some(slot) = lock(&self.tasks).events.get_mut(idx) {
            *slot = Some(handle);
        }
    }

    // ---- commands ----

    fn select(self: &Arc<Self>, id: &str) {
        let Some((idx, conv)) = self.update(|s| s.select(id)) else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            let Some(account) = inner.account_of(idx) else {
                return;
            };
            match inner.backends[idx].messages(&account, &conv, LIMIT).await {
                Ok(list) => inner.update(|s| s.set_history(idx, &conv, &list)),
                Err(e) => inner.update(|s| s.set_error(e.kind())),
            }
        });
    }

    fn send(self: &Arc<Self>, text: &str) {
        let Some(SendJob {
            local_id,
            backend,
            conversation,
            text,
        }) = self.update(|s| s.begin_send(text))
        else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let Some(account) = inner.account_of(backend) else {
                return;
            };
            let result = inner.backends[backend]
                .send_message(&account, &conversation, &text)
                .await
                .map_err(|e| e.kind());
            inner.update(|s| s.finish_send(&local_id, result));
        });
    }

    fn set_presence(self: &Arc<Self>, name: Option<&str>) {
        let wanted = match name {
            Some(n) => match presence_from_name(n) {
                Some(p) => Some(p),
                None => return,
            },
            None => None,
        };
        let inner = self.clone();
        self.spawn(async move {
            for idx in 0..inner.backends.len() {
                if !lock(&inner.state).has_accounts(idx) {
                    continue;
                }
                let backend = &inner.backends[idx];
                let Some(account) = inner.account_of(idx) else {
                    continue;
                };
                if let Err(e) = backend.set_presence(&account, wanted).await {
                    inner.update(|s| s.set_error(e.kind()));
                    continue;
                }
                if let Ok(p) = backend.presence(&account).await {
                    inner.update(|s| s.set_presence(idx, p));
                }
            }
        });
    }

    fn begin_sign_in(self: &Arc<Self>, kind: whinchat_protocol::AccountKind, browser: bool) {
        self.cancel_sign_in();
        if self.backends.is_empty() {
            self.update(|s| s.sign_in_failed(ErrorKind::Unsupported));
            return;
        }
        let inner = self.clone();
        let handle = self.spawn(async move {
            let method = if browser {
                SignInMethod::Browser
            } else {
                SignInMethod::DeviceCode
            };
            let begun = {
                let _busy = Busy::new(&inner);
                inner.backends[0].begin_sign_in(method, kind).await
            };
            let prompt = match begun {
                Ok(p) => p,
                Err(e) => return inner.update(|s| s.sign_in_failed(e.kind())),
            };
            if prompt.needs_response {
                lock(&inner.tasks).prompt = Some((0, prompt.clone()));
                inner.update(|s| s.sign_in_prompt(true, &prompt.url, None));
                return;
            }
            inner.update(|s| s.sign_in_prompt(false, &prompt.url, prompt.user_code.as_deref()));
            let done = inner.backends[0].complete_sign_in(&prompt, None).await;
            inner.finish_sign_in(0, done).await;
        });
        lock(&self.tasks).sign_in = Some(handle);
    }

    /// Browser flow: the person pasted the address the browser ended on.
    fn complete_sign_in(self: &Arc<Self>, address: Option<String>) {
        let Some(address) = address else { return };
        // Taken, not copied: a second address (double submit, a repeated
        // redirect) must not abort the running exchange and redo it.
        let Some((idx, prompt)) = lock(&self.tasks).prompt.take() else {
            return;
        };
        let inner = self.clone();
        let handle = self.spawn(async move {
            let done = {
                let _busy = Busy::new(&inner);
                inner.backends[idx]
                    .complete_sign_in(&prompt, Some(&address))
                    .await
            };
            inner.finish_sign_in(idx, done).await;
        });
        if let Some(old) = lock(&self.tasks).sign_in.replace(handle) {
            old.abort();
        }
    }

    async fn finish_sign_in(
        self: &Arc<Self>,
        idx: usize,
        done: whinchat_protocol::Result<Account>,
    ) {
        lock(&self.tasks).prompt = None;
        match done {
            Ok(_) => {
                self.update(State::sign_in_done);
                self.load_backend(idx).await;
            }
            Err(e) => self.update(|s| s.sign_in_failed(e.kind())),
        }
    }

    fn cancel_sign_in(&self) {
        {
            let mut tasks = lock(&self.tasks);
            tasks.prompt = None;
            if let Some(h) = tasks.sign_in.take() {
                h.abort();
            }
        }
        self.update(State::sign_in_cancel);
    }

    fn sign_out(self: &Arc<Self>, account_id: &str) {
        let Some((idx, _)) = ids::decode(account_id) else {
            return;
        };
        if idx >= self.backends.len() {
            return;
        }
        let Some(account) = self.account_of(idx) else {
            return;
        };
        let inner = self.clone();
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            match inner.backends[idx].sign_out(&account).await {
                Ok(()) => {
                    inner.forget_backend(idx);
                    inner.update(State::sign_in_reset);
                    // Another account of the backend may remain.
                    inner.load_backend(idx).await;
                }
                Err(e) => inner.update(|s| s.set_error(e.kind())),
            }
        });
    }

    /// Writes the file on the blocking pool; never on the caller's thread.
    fn save_settings(self: &Arc<Self>, change: impl FnOnce(&mut settings::Settings)) {
        change(&mut lock(&self.saved));
        let Some(path) = self.settings_path.clone() else {
            return;
        };
        let inner = self.clone();
        self.rt.spawn_blocking(move || {
            // Hold the lock while writing, so the last write has the last value.
            let saved = lock(&inner.saved);
            if saved.save(&path).is_err() {
                tracing::warn!("the settings file could not be written");
            }
        });
    }
}

/// The application core: one per process.
pub struct Core {
    inner: Arc<Inner>,
}

impl Core {
    /// Starts the work: loads the settings, then for every backend the accounts,
    /// the conversations and the event stream (this registers the endpoint, so
    /// the presence is right). `on_change` is called from any thread.
    pub fn start(
        rt: &Handle,
        backends: Vec<Arc<dyn Backend>>,
        store: SettingsStore,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        let lang_env = std::env::var("LANG").ok();
        let path = store.path.or_else(|| {
            settings::default_path(
                std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
                std::env::var("HOME").ok().as_deref(),
            )
        });
        let saved = path.as_deref().map_or_else(
            || settings::Settings::defaults(lang_env.as_deref()),
            |p| settings::Settings::load(p, lang_env.as_deref()),
        );
        let language = store
            .language_override
            .filter(|l| settings::valid_language(l))
            .unwrap_or_else(|| saved.language.clone());
        let theme = store
            .theme_override
            .filter(|t| settings::valid_theme(t))
            .unwrap_or_else(|| saved.theme.clone());
        let ids: Vec<&str> = backends.iter().map(|b| b.id()).collect();
        let count = backends.len();
        let inner = Arc::new(Inner {
            rt: rt.clone(),
            state: Mutex::new(State::new(&ids, &language, &theme)),
            backends,
            on_change,
            settings_path: path,
            saved: Mutex::new(saved),
            tasks: Mutex::new(Tasks {
                events: (0..count).map(|_| None).collect(),
                ..Tasks::default()
            }),
        });
        for idx in 0..count {
            let i = inner.clone();
            inner.spawn(async move { i.load_backend(idx).await });
        }
        Arc::new(Self { inner })
    }

    /// A user action. Never blocks; the work runs on the tokio runtime.
    pub fn dispatch(&self, command: Command) {
        let inner = &self.inner;
        match command {
            Command::BeginSignIn { kind, browser } => inner.begin_sign_in(kind, browser),
            Command::CompleteSignIn(address) => inner.complete_sign_in(address),
            Command::CancelSignIn => inner.cancel_sign_in(),
            Command::SignOut(id) => inner.sign_out(&id),
            Command::Select(id) => inner.select(&id),
            Command::Send(text) => inner.send(&text),
            Command::SetPresence(name) => inner.set_presence(name.as_deref()),
            Command::SetLanguage(code) => {
                if settings::valid_language(&code) {
                    inner.update(|s| s.set_language(&code));
                    inner.save_settings(|f| f.language = code);
                }
            }
            Command::SetTheme(name) => {
                if settings::valid_theme(&name) {
                    inner.update(|s| s.set_theme(&name));
                    inner.save_settings(|f| f.theme = name);
                }
            }
            Command::ClearError => inner.update(State::clear_error),
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        lock(&self.inner.state).snapshot()
    }

    /// Fluent text of the GUI in the current language; the key itself when missing.
    pub fn tr(&self, key: &str, args_json: Option<&str>) -> String {
        lock(&self.inner.state).tr(key, args_json)
    }
}
