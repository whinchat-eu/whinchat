//! The hub's side of the local AI features (EXPERIMENTAL): translation of single messages with a
//! sandboxed engine, and the summary of a conversation by a model server on this machine.
//!
//! The rules, which the code and its tests keep:
//!
//! - Off until the person switches a feature on, and refused whenever the policy forbids AI.
//! - Nothing leaves the machine except a model download, which starts only with the person's
//!   click on the confirmed dialog, and requests to the model server the person named (this
//!   machine; another machine of the local network only when they confirmed it). No telemetry.
//! - Message text goes to the translation worker only for a message the person asked for, or
//!   in a conversation whose toggle is on; to the model server only after the person saw how
//!   many messages and characters go to which address. The core reads the text itself from the
//!   conversation that is open; it does not trust text from the interface.
//! - Translations and summaries live in memory only (never on disk, never in the cache) and
//!   are forgotten on `AiCommand::Forget` (lock, panic lock, wipe).
//! - What the model server answers is untrusted text: plain text only, never markup.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::task::JoinHandle;
use whinchat_ai::registry::{self, Model};
use whinchat_ai::settings::{self, Settings};
use whinchat_ai::summary::{self, Item};
use whinchat_ai::{
    Endpoint, EndpointError, Fetch, HttpsFetcher, InstallError, ModelStore, Prepared, Progress,
    Registry, SummaryClient, SummaryError,
};
use whinchat_protocol::{DataCategory, TrafficRecord};
use whinchat_translate::proto::MAX_TEXT_BYTES;
use whinchat_translate::{Translate, TranslateError, Worker, WorkerConfig};

use super::{Inner, lock};
use crate::core::rows::SheetRow;
use crate::core::state::{State, conv_key, now_ms};
use crate::core::{AiCommand, AiConfig, AiView, SecretStore, fsutil};

/// The key of the flow of the model download in the data sheet and the connection log.
pub const FEATURE_MODELS: &str = "translation-models-download";
/// The key of the flow of the summary in the data sheet and the connection log.
pub const FEATURE_SUMMARY: &str = "summary-local-server";
/// The most translations kept in memory.
const MAX_TRANSLATIONS: usize = 2000;
/// Seconds the engine may take for one text.
const ENGINE_SECONDS: u64 = 60;
/// The languages of the interface; the target of a translation defaults to the current one.
const UI_LANGUAGES: [&str; 3] = ["en", "de", "fr"];

#[derive(Clone)]
enum Tr {
    Pending,
    Done {
        text: String,
        from: String,
        to: String,
    },
    /// A reason as a text key suffix (`ai-error-<reason>`).
    Error(&'static str),
    /// The language could not be detected; these source languages have a model.
    NeedsSource(Vec<String>),
}

#[derive(Clone, Default)]
enum Stage {
    #[default]
    Idle,
    Ready,
    Running,
    Done(String),
    Error(&'static str),
}

#[derive(Default)]
struct Sum {
    stage: Stage,
    prepared: Option<Prepared>,
    host: String,
    mode: String,
}

#[derive(Default)]
struct Run {
    translations: HashMap<String, Tr>,
    order: VecDeque<String>,
    progress: HashMap<String, Progress>,
    model_errors: HashMap<String, &'static str>,
    summary: Sum,
    /// `ready`, `missing-engine`, `missing-worker`.
    engine: &'static str,
    engine_path: Option<PathBuf>,
}

pub(super) struct AiHub {
    cfg: AiConfig,
    forbidden: AtomicBool,
    settings: Mutex<Settings>,
    registry: Registry,
    store: Option<ModelStore>,
    state_path: Option<PathBuf>,
    run: Mutex<Run>,
    worker: Mutex<Option<Arc<dyn Translate>>>,
    /// Models whose files were checked since the worker last started.
    verified: Mutex<HashSet<String>>,
    downloads: Mutex<HashMap<String, JoinHandle<()>>>,
    summary_task: Mutex<Option<JoinHandle<()>>>,
    https: Arc<HttpsFetcher>,
    fetch: Arc<dyn Fetch>,
    client: Arc<SummaryClient>,
    secrets: Arc<dyn SecretStore>,
    /// Counts the forgets: a result that began before one is dropped.
    generation: AtomicU64,
}

/// The token in the system keyring (entry `whinchat:ai-summary-token`).
struct SystemSecret;

impl SystemSecret {
    fn entry() -> Option<keyring_core::Entry> {
        if !crate::core::cache::init_store() {
            return None;
        }
        keyring_core::Entry::new("whinchat", "ai-summary-token").ok()
    }
}

impl SecretStore for SystemSecret {
    fn get(&self) -> Option<String> {
        Self::entry()?.get_password().ok()
    }

    fn set(&self, secret: &str) -> bool {
        Self::entry().is_some_and(|e| e.set_password(secret).is_ok())
    }

    fn delete(&self) -> bool {
        Self::entry().is_some_and(|e| {
            matches!(
                e.delete_credential(),
                Ok(()) | Err(keyring_core::Error::NoEntry)
            )
        })
    }
}

/// A secret store in memory (tests, and a run without a keyring: the token is kept for this run).
#[derive(Default)]
struct MemorySecret(Mutex<Option<String>>);

impl SecretStore for MemorySecret {
    fn get(&self) -> Option<String> {
        lock(&self.0).clone()
    }

    fn set(&self, secret: &str) -> bool {
        *lock(&self.0) = Some(secret.to_string());
        true
    }

    fn delete(&self) -> bool {
        *lock(&self.0) = None;
        true
    }
}

/// The key of one translation in the translations view.
pub fn translation_key(account: &str, conversation: &str, message: &str) -> String {
    format!("{account}\u{1f}{conversation}\u{1f}{message}")
}

impl AiHub {
    pub(super) fn new(paths: &crate::core::LocalPaths, cfg: Option<AiConfig>) -> Self {
        let test = cfg.is_some();
        let cfg = cfg.unwrap_or_default();
        let mut settings = paths
            .ai_state
            .as_deref()
            .and_then(|p| fsutil::read_bounded(p, settings::MAX_FILE_BYTES as u64))
            .map_or_default(|t| settings::parse(t.as_bytes()));
        let registry = cfg.registry.clone().unwrap_or_else(|| {
            // The registry that ships with the program, extended by the person's own file
            // (`ai-models.json` beside `ai.json`): their entries win.
            let own = paths
                .ai_state
                .as_deref()
                .and_then(|p| p.parent())
                .map(|d| d.join("ai-models.json"))
                .and_then(|p| fsutil::read_bytes_bounded(&p, registry::MAX_REGISTRY_BYTES as u64))
                .and_then(|b| registry::parse(&b).ok())
                .unwrap_or_default();
            registry::bundled().merged(own)
        });
        let https = Arc::new(HttpsFetcher::new());
        let fetch: Arc<dyn Fetch> = cfg.fetcher.clone().unwrap_or_else(|| https.clone());
        // The keyring only in a real run that keeps its settings (a demo, a test and a run with
        // `WHINCHAT_NO_KEYRING` keep the token in memory for this run, like the message cache).
        let memory_secret = cfg.secrets.is_none()
            && (test
                || paths.ai_state.is_none()
                || std::env::var_os("WHINCHAT_NO_KEYRING").is_some());
        let secrets: Arc<dyn SecretStore> = cfg.secrets.clone().unwrap_or_else(|| {
            if memory_secret {
                Arc::new(MemorySecret::default())
            } else {
                Arc::new(SystemSecret)
            }
        });
        if memory_secret {
            // A token from an earlier run is not in memory any more.
            settings.summary_token_set = false;
        }
        Self {
            forbidden: AtomicBool::new(false),
            settings: Mutex::new(settings),
            registry,
            store: paths.ai_models.clone().map(ModelStore::new),
            state_path: paths.ai_state.clone(),
            run: Mutex::new(Run::default()),
            worker: Mutex::new(None),
            verified: Mutex::new(HashSet::new()),
            downloads: Mutex::new(HashMap::new()),
            summary_task: Mutex::new(None),
            https,
            fetch,
            client: cfg
                .summary
                .clone()
                .unwrap_or_else(|| Arc::new(SummaryClient::new())),
            secrets,
            generation: AtomicU64::new(0),
            cfg,
        }
    }

    fn allowed(&self) -> bool {
        !self.forbidden.load(Ordering::SeqCst)
    }

    fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    /// Looks for the engine and the worker program.
    fn probe_engine(&self) -> (&'static str, Option<PathBuf>) {
        if self.cfg.translator.is_some() {
            return ("ready", None);
        }
        let engine = match self.cfg.engine_present {
            Some(true) => Some(PathBuf::from("/usr/bin/bergamot")),
            Some(false) => None,
            None => whinchat_translate::find_bergamot(
                std::env::var_os("PATH").as_deref(),
                std::env::var_os("HOME").map(PathBuf::from).as_deref(),
            ),
        };
        let worker_ok = self.cfg.engine_present.is_some()
            || whinchat_translate::default_exe().is_some_and(|p| p.is_file());
        match engine {
            None => ("missing-engine", None),
            Some(_) if !worker_ok => ("missing-worker", None),
            Some(p) => ("ready", Some(p)),
        }
    }

    fn translator(&self) -> Option<Arc<dyn Translate>> {
        if let Some(t) = self.cfg.translator.clone() {
            return Some(t);
        }
        let mut w = lock(&self.worker);
        if let Some(t) = w.clone() {
            return Some(t);
        }
        let engine = lock(&self.run).engine_path.clone()?;
        let cfg = WorkerConfig {
            exe: whinchat_translate::default_exe()?,
            models: self.store.as_ref()?.root().to_path_buf(),
            engine,
            engine_timeout_secs: ENGINE_SECONDS,
            fake: false,
        };
        let t: Arc<dyn Translate> = Arc::new(Worker::new(cfg));
        *w = Some(t.clone());
        Some(t)
    }
}

fn plain_error(e: TranslateError) -> &'static str {
    match e {
        TranslateError::Timeout => "timeout",
        TranslateError::Unavailable => "unavailable",
        TranslateError::BadArgument => "too-long",
        TranslateError::Refused(_) | TranslateError::Crashed => "failed",
    }
}

fn summary_error(e: SummaryError) -> &'static str {
    match e {
        SummaryError::Empty => "empty",
        SummaryError::Address => "address",
        SummaryError::Unreachable => "unreachable",
        SummaryError::Timeout => "timeout",
        SummaryError::TooLarge => "too-large",
        SummaryError::Unauthorized => "unauthorized",
        SummaryError::NotFound => "not-found",
        SummaryError::RateLimited => "rate-limited",
        SummaryError::Client(_) => "client",
        SummaryError::Server(_) => "server",
        SummaryError::Redirect => "redirect",
        SummaryError::Malformed => "malformed",
    }
}

fn install_error(e: InstallError) -> &'static str {
    match e {
        InstallError::Checksum => "checksum",
        InstallError::Size => "size",
        InstallError::Exists => "exists",
        InstallError::BadId => "failed",
        InstallError::Io => "disk",
        InstallError::Fetch(whinchat_ai::FetchError::TooLarge) => "size",
        InstallError::Fetch(whinchat_ai::FetchError::Blocked) => "blocked",
        InstallError::Fetch(whinchat_ai::FetchError::Proxy) => "proxy",
        InstallError::Fetch(whinchat_ai::FetchError::Status(_)) => "status",
        InstallError::Fetch(whinchat_ai::FetchError::Timeout) => "timeout",
        InstallError::Fetch(_) => "network",
    }
}

impl Inner {
    /// Wires the model download into the connection log and sweeps what an interrupted install
    /// left. Called once, right after the core was built.
    pub(super) fn ai_start(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.ai.https.set_log(Arc::new(move |c| {
            if let Some(inner) = weak.upgrade() {
                let entry = inner.update(|s| {
                    s.push_app_traffic(&TrafficRecord {
                        time_ms: now_ms(),
                        host: c.host,
                        feature: FEATURE_MODELS.into(),
                        category: DataCategory::Metadata,
                        bytes_out: 0,
                        bytes_in: c.bytes_in,
                    })
                });
                inner.append_traffic(entry);
            }
        }));
        if let Some(store) = &self.ai.store {
            store.sweep();
        }
        let (engine, path) = self.ai.probe_engine();
        {
            let mut run = lock(&self.ai.run);
            run.engine = engine;
            run.engine_path = path;
        }
        self.ai_sync_sheet();
    }

    /// Switches the AI features off for good (the policy forbids them) or back on.
    pub(super) fn ai_set_forbidden(self: &Arc<Self>, forbidden: bool) {
        self.ai.forbidden.store(forbidden, Ordering::SeqCst);
        if forbidden {
            self.ai_forget();
            for (_, t) in lock(&self.ai.downloads).drain() {
                t.abort();
            }
            lock(&self.ai.run).progress.clear();
        }
        self.ai_sync_sheet();
        (self.on_change)();
    }

    pub(super) fn ai_allowed(&self) -> bool {
        self.ai.allowed()
    }

    pub(super) fn ai_view(&self) -> AiView {
        let ai = &self.ai;
        let st = ai.settings();
        let run = lock(&ai.run);
        let installed: HashMap<String, u64> = ai
            .store
            .as_ref()
            .map_or_default(|s| s.installed(&ai.registry))
            .into_iter()
            .map(|i| (i.id, i.bytes))
            .collect();
        let models: Vec<Value> = ai
            .registry
            .models
            .iter()
            .map(|m| {
                json!({
                    "id": m.id, "from": m.from, "to": m.to, "version": m.version,
                    "licence": m.licence, "host": m.host(), "size": m.total_size(),
                    "files": m.files.iter().map(|f| json!({"name": f.name, "sha256": f.sha256, "size": f.size})).collect::<Vec<_>>(),
                    "installed": installed.contains_key(&m.id),
                    "bytes": installed.get(&m.id).copied().unwrap_or(0),
                    "progress": run.progress.get(&m.id).map(|p| json!({"done": p.done, "total": p.total})),
                    "error": run.model_errors.get(&m.id).copied().unwrap_or(""),
                })
            })
            .collect();
        let mut languages: Vec<String> = UI_LANGUAGES.iter().map(ToString::to_string).collect();
        for m in &ai.registry.models {
            for l in [&m.from, &m.to] {
                if !languages.contains(l) {
                    languages.push(l.clone());
                }
            }
        }
        let endpoint_error = if st.summary_url.is_empty() {
            ""
        } else {
            match Endpoint::parse(&st.summary_url, st.summary_allow_lan) {
                Ok(_) => "",
                Err(EndpointError::Syntax) => "syntax",
                Err(EndpointError::NotLocal) => "not-local",
            }
        };
        let state = json!({
            "allowed": ai.allowed(),
            "installable": ai.store.is_some(),
            "languages": languages,
            "translation": {
                "enabled": st.translation_enabled, "target": st.target,
                "engine": run.engine, "usageBytes": ai.store.as_ref().map_or(0, ModelStore::usage),
                "models": models, "auto": st.auto,
            },
            "summary": {
                "enabled": st.summary_enabled, "url": st.summary_url, "allowLan": st.summary_allow_lan,
                "model": st.summary_model, "tokenSet": st.summary_token_set, "endpointError": endpoint_error,
                "maxMessages": summary::MAX_MESSAGES, "maxChars": summary::MAX_PROMPT_CHARS,
            },
        });
        let translations: BTreeMap<&String, Value> = run
            .translations
            .iter()
            .map(|(k, t)| {
                let v = match t {
                    Tr::Pending => json!({"state": "pending"}),
                    Tr::Done { text, from, to } => {
                        json!({"state": "done", "text": text, "from": from, "to": to})
                    }
                    Tr::Error(e) => json!({"state": "error", "error": e}),
                    Tr::NeedsSource(s) => json!({"state": "needs-source", "sources": s}),
                };
                (k, v)
            })
            .collect();
        let sum = &run.summary;
        let prepared = sum.prepared.as_ref().map(|p| {
            json!({"url": p.url, "messages": p.messages, "chars": p.chars, "truncated": p.truncated, "host": sum.host, "mode": sum.mode})
        });
        let (stage, text, error) = match &sum.stage {
            Stage::Idle => ("idle", "", ""),
            Stage::Ready => ("ready", "", ""),
            Stage::Running => ("running", "", ""),
            Stage::Done(t) => ("done", t.as_str(), ""),
            Stage::Error(e) => ("error", "", *e),
        };
        AiView {
            state_json: state.to_string(),
            translations_json: serde_json::to_string(&translations).unwrap_or_default(),
            summary_json:
                json!({"stage": stage, "prepared": prepared, "text": text, "error": error})
                    .to_string(),
        }
    }

    fn ai_save(&self) {
        let Some(path) = self.ai.state_path.clone() else {
            return;
        };
        let text = self.ai.settings().to_json();
        let _io = lock(&self.io);
        if fsutil::write_private_atomic(&path, text.as_bytes()).is_err() {
            tracing::warn!("the AI settings could not be written");
        }
    }

    fn ai_sync_sheet(self: &Arc<Self>) {
        let st = self.ai.settings();
        let mut hosts: Vec<String> = self.ai.registry.models.iter().map(Model::host).collect();
        hosts.sort();
        hosts.dedup();
        let host = if st.summary_url.is_empty() {
            "localhost".to_string()
        } else {
            Endpoint::parse(&st.summary_url, st.summary_allow_lan)
                .map_or_else(|_| "localhost".to_string(), |e| e.host)
        };
        let mut rows = vec![
            SheetRow {
                feature: FEATURE_MODELS.into(),
                hosts: if hosts.is_empty() {
                    "-".into()
                } else {
                    hosts.join(", ")
                },
                categories: crate::core::traffic::category_name(DataCategory::Metadata).into(),
                third_party: true,
                optional: true,
                enabled: st.translation_enabled && self.ai.allowed(),
                note: "",
            },
            SheetRow {
                feature: FEATURE_SUMMARY.into(),
                hosts: host,
                categories: crate::core::traffic::category_name(DataCategory::Messages).into(),
                third_party: false,
                optional: true,
                enabled: st.summary_enabled && self.ai.allowed(),
                note: "",
            },
        ];
        // Like the plugins' row: a flow is listed while its switch is on (and the policy leaves it).
        rows.retain(|r| r.enabled);
        self.update(|s| s.set_ai_sheet(rows));
    }

    /// Forgets every translation and summary, ends the worker and the running requests.
    pub(super) fn ai_forget(self: &Arc<Self>) {
        self.ai.generation.fetch_add(1, Ordering::SeqCst);
        {
            let mut run = lock(&self.ai.run);
            run.translations.clear();
            run.order.clear();
            run.summary = Sum::default();
        }
        if let Some(t) = lock(&self.ai.summary_task).take() {
            t.abort();
        }
        lock(&self.ai.verified).clear();
        // A worker that was started here ends with its handle (the process is killed when it is
        // dropped, and the engine dies with it); the next use starts a new one.
        drop(lock(&self.ai.worker).take());
        (self.on_change)();
    }

    /// Delete all local data: what `ai_forget` clears, plus the settings (switches, server
    /// address, the keys of auto-translated conversations), the downloads under way and the
    /// token in the keyring. The files themselves are removed by the caller.
    pub(super) fn ai_wipe(self: &Arc<Self>) {
        for (_, h) in lock(&self.ai.downloads).drain() {
            h.abort();
        }
        {
            let mut run = lock(&self.ai.run);
            run.progress.clear();
            run.model_errors.clear();
        }
        *lock(&self.ai.settings) = Settings::default();
        self.ai.secrets.delete();
        self.ai_forget();
        self.ai_sync_sheet();
    }

    pub(super) fn ai_command(self: &Arc<Self>, c: AiCommand) {
        match c {
            AiCommand::Forget => return self.ai_forget(),
            AiCommand::Refresh => return self.ai_refresh(),
            AiCommand::ClearTranslation(key) => {
                let mut run = lock(&self.ai.run);
                run.translations.remove(&key);
                run.order.retain(|k| *k != key);
                drop(run);
                return (self.on_change)();
            }
            AiCommand::CancelDownload(id) => return self.ai_cancel_download(&id),
            AiCommand::CancelSummary | AiCommand::CloseSummary => {
                self.ai_abort_summary();
                lock(&self.ai.run).summary = Sum::default();
                return (self.on_change)();
            }
            _ => {}
        }
        // Everything else needs the policy's leave and its switch.
        if !self.ai.allowed() {
            return;
        }
        match c {
            AiCommand::SetTranslationEnabled(on) => {
                lock(&self.ai.settings).translation_enabled = on;
                if !on {
                    self.ai_forget();
                    for (_, t) in lock(&self.ai.downloads).drain() {
                        t.abort();
                    }
                    lock(&self.ai.run).progress.clear();
                }
                self.ai_changed();
            }
            AiCommand::SetTarget(t) => {
                if t.is_empty() || registry::language_code(&t) {
                    lock(&self.ai.settings).target = t;
                    // The shown translations are into the old language, and the ones that are
                    // still running would arrive in it.
                    self.ai.generation.fetch_add(1, Ordering::SeqCst);
                    let mut run = lock(&self.ai.run);
                    run.translations.clear();
                    run.order.clear();
                    drop(run);
                    self.ai_changed();
                }
            }
            AiCommand::SetAuto {
                account,
                conversation,
                on,
            } => {
                let key = conv_key(&account, &conversation);
                {
                    let mut st = lock(&self.ai.settings);
                    if on
                        && st.translation_enabled
                        && st.auto.len() < settings::MAX_AUTO
                        && settings::auto_key(&key)
                    {
                        st.auto.insert(key);
                    } else if !on {
                        st.auto.remove(&key);
                    }
                }
                self.ai_changed();
            }
            AiCommand::Translate {
                account,
                conversation,
                message,
                source,
                auto,
                ..
            } => self.ai_translate(&account, &conversation, &message, &source, auto),
            AiCommand::DownloadModel(id) => self.ai_download(&id),
            AiCommand::DeleteModel(id) => {
                if let Some(store) = &self.ai.store
                    && registry::plain_name(&id, 64)
                {
                    let _ = store.delete(&id);
                    lock(&self.ai.verified).remove(&id);
                    lock(&self.ai.run).model_errors.remove(&id);
                    (self.on_change)();
                }
            }
            AiCommand::SetSummaryEnabled(on) => {
                lock(&self.ai.settings).summary_enabled = on;
                if !on {
                    self.ai_abort_summary();
                    lock(&self.ai.run).summary = Sum::default();
                }
                self.ai_changed();
            }
            AiCommand::SetSummaryServer {
                url,
                allow_lan,
                model,
            } => {
                {
                    let mut st = lock(&self.ai.settings);
                    // Like the model name: the file reader drops an address with a control
                    // character, so a pasted tab would lose the address at the next start.
                    st.summary_url = url
                        .trim()
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(512)
                        .collect();
                    st.summary_allow_lan = allow_lan;
                    st.summary_model = model
                        .trim()
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(128)
                        .collect();
                }
                // A prepared summary was for the old address.
                self.ai_abort_summary();
                lock(&self.ai.run).summary = Sum::default();
                self.ai_changed();
            }
            AiCommand::SetSummaryToken(token) => {
                let t = token.0.trim().to_string();
                if !t.is_empty() && t.len() <= 1024 && self.ai.secrets.set(&t) {
                    lock(&self.ai.settings).summary_token_set = true;
                    self.ai_changed();
                } else {
                    (self.on_change)();
                }
            }
            AiCommand::ClearSummaryToken => {
                if self.ai.secrets.delete() {
                    lock(&self.ai.settings).summary_token_set = false;
                }
                self.ai_changed();
            }
            AiCommand::PrepareSummary {
                account,
                conversation,
                mode,
                count,
                since_ms,
            } => self.ai_prepare_summary(&account, &conversation, &mode, count, since_ms),
            AiCommand::RunSummary => self.ai_run_summary(),
            AiCommand::Forget
            | AiCommand::Refresh
            | AiCommand::ClearTranslation(_)
            | AiCommand::CancelDownload(_)
            | AiCommand::CancelSummary
            | AiCommand::CloseSummary => {}
        }
    }

    fn ai_changed(self: &Arc<Self>) {
        self.ai_save();
        self.ai_sync_sheet();
        (self.on_change)();
    }

    fn ai_refresh(self: &Arc<Self>) {
        let (engine, path) = self.ai.probe_engine();
        {
            let mut run = lock(&self.ai.run);
            run.engine = engine;
            run.engine_path = path;
        }
        (self.on_change)();
    }

    // ---- translation ----

    /// Stops a summary that is running (its answer would overwrite the state that came after).
    fn ai_abort_summary(&self) {
        if let Some(t) = lock(&self.ai.summary_task).take() {
            t.abort();
        }
    }

    fn ai_set_tr(&self, key: &str, t: Tr, generation: u64) {
        if self.ai.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        {
            let mut run = lock(&self.ai.run);
            if run.translations.insert(key.to_string(), t).is_none() {
                run.order.push_back(key.to_string());
                while run.order.len() > MAX_TRANSLATIONS {
                    if let Some(old) = run.order.pop_front() {
                        run.translations.remove(&old);
                    }
                }
            }
        }
        (self.on_change)();
    }

    fn ai_translate(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        message: &str,
        source: &str,
        auto: bool,
    ) {
        let st = self.ai.settings();
        if !st.translation_enabled {
            return;
        }
        if auto && !st.auto.contains(&conv_key(account, conversation)) {
            return;
        }
        let key = translation_key(account, conversation, message);
        // The text comes from the conversation that is open, not from the interface; a message
        // that is not shown is not translated.
        let Some(text) = self
            .read(|s| s.ai_messages(account, conversation))
            .and_then(|m| m.into_iter().find(|m| m.id == message))
            .map(|m| m.text)
        else {
            return;
        };
        {
            let run = lock(&self.ai.run);
            // A finished or running translation is not asked for again (the person clears it first);
            // one that needs a source language or failed may be asked again.
            if matches!(
                run.translations.get(&key),
                Some(Tr::Pending | Tr::Done { .. })
            ) {
                return;
            }
        }
        let generation = self.ai.generation.load(Ordering::SeqCst);
        if text.len() > MAX_TEXT_BYTES {
            return self.ai_set_tr(&key, Tr::Error("too-long"), generation);
        }
        self.ai_set_tr(&key, Tr::Pending, generation);
        let target = if st.target.is_empty() {
            self.read(State::ai_language)
        } else {
            st.target.clone()
        };
        let source = source.to_string();
        let inner = self.clone();
        self.spawn(async move {
            let t = inner.ai_do_translate(&text, &source, &target).await;
            // An automatic translation says nothing when there is nothing to show: a message in
            // the target language, one too short to tell, or no model yet.
            let quiet = auto
                && matches!(
                    t,
                    Tr::NeedsSource(_) | Tr::Error("same-language" | "no-model" | "not-installed")
                );
            if quiet {
                if inner.ai.generation.load(Ordering::SeqCst) == generation {
                    let mut run = lock(&inner.ai.run);
                    run.translations.remove(&key);
                    run.order.retain(|k| *k != key);
                    drop(run);
                    (inner.on_change)();
                }
            } else {
                inner.ai_set_tr(&key, t, generation);
            }
        });
    }

    async fn ai_do_translate(self: &Arc<Self>, text: &str, source: &str, target: &str) -> Tr {
        let from = if registry::language_code(source) {
            source.to_string()
        } else if let Some(l) = whinchat_ai::detect::language_of(text) {
            l.to_string()
        } else {
            let sources = self
                .ai
                .registry
                .models
                .iter()
                .filter(|m| {
                    m.to == target
                        && self
                            .ai
                            .store
                            .as_ref()
                            .is_some_and(|s| s.dir_of(&m.id).is_some_and(|d| d.is_dir()))
                })
                .map(|m| m.from.clone())
                .collect();
            return Tr::NeedsSource(sources);
        };
        if from == target {
            return Tr::Error("same-language");
        }
        let Some(store) = &self.ai.store else {
            return Tr::Error("no-model");
        };
        // The newest entry of the pair that is installed (a newer one in the registry must not
        // hide the model that is on disk); else the newest, to say "not installed".
        let Some(model) = self
            .ai
            .registry
            .models
            .iter()
            .rev()
            .find(|m| {
                m.from == from && m.to == target && store.dir_of(&m.id).is_some_and(|d| d.is_dir())
            })
            .or_else(|| self.ai.registry.for_pair(&from, target))
            .cloned()
        else {
            return Tr::Error("no-model");
        };
        if !store.dir_of(&model.id).is_some_and(|d| d.is_dir()) {
            return Tr::Error("not-installed");
        }
        // The files are checked against the registry once per worker start, before the engine
        // is given the folder.
        if !lock(&self.ai.verified).contains(&model.id) {
            let inner = self.clone();
            let m = model.clone();
            let ok = self
                .rt
                .spawn_blocking(move || inner.ai.store.as_ref().is_some_and(|s| s.verify(&m)))
                .await
                .unwrap_or(false);
            if !ok {
                return Tr::Error("damaged");
            }
            lock(&self.ai.verified).insert(model.id.clone());
        }
        let Some(translator) = self.ai.translator() else {
            return Tr::Error(match lock(&self.ai.run).engine {
                "missing-worker" => "missing-worker",
                _ => "no-engine",
            });
        };
        match translator.translate(&model.id, text).await {
            Ok(t) => Tr::Done {
                text: t,
                from,
                to: target.to_string(),
            },
            Err(e) => Tr::Error(plain_error(e)),
        }
    }

    // ---- the models ----

    fn ai_download(self: &Arc<Self>, id: &str) {
        let Some(model) = self.ai.registry.get(id).cloned() else {
            return;
        };
        if !self.ai.settings().translation_enabled || self.ai.store.is_none() {
            return;
        }
        {
            let mut d = lock(&self.ai.downloads);
            if d.contains_key(id) {
                return;
            }
            lock(&self.ai.run).model_errors.remove(id);
            let inner = self.clone();
            let id = id.to_string();
            let task_id = id.clone();
            let task = self.spawn(async move {
                let Some(store) = &inner.ai.store else { return };
                let weak = Arc::downgrade(&inner);
                let step_id = task_id.clone();
                let last = AtomicU64::new(0);
                let progress = move |p: Progress| {
                    let Some(inner) = weak.upgrade() else { return };
                    lock(&inner.ai.run).progress.insert(step_id.clone(), p);
                    // About every percent, not every chunk.
                    let step = (p.total / 100).max(64 * 1024);
                    if p.done >= last.load(Ordering::Relaxed) + step || p.done == p.total {
                        last.store(p.done, Ordering::Relaxed);
                        (inner.on_change)();
                    }
                };
                let result = store.install(&model, &*inner.ai.fetch, &progress).await;
                lock(&inner.ai.run).progress.remove(&task_id);
                lock(&inner.ai.downloads).remove(&task_id);
                lock(&inner.ai.verified).remove(&task_id);
                match result {
                    Ok(()) => {
                        lock(&inner.ai.run).model_errors.remove(&task_id);
                    }
                    Err(e) => {
                        lock(&inner.ai.run)
                            .model_errors
                            .insert(task_id.clone(), install_error(e));
                    }
                }
                (inner.on_change)();
            });
            d.insert(id, task);
        }
        (self.on_change)();
    }

    fn ai_cancel_download(self: &Arc<Self>, id: &str) {
        if let Some(t) = lock(&self.ai.downloads).remove(id) {
            // The staging folder goes with the dropped future.
            t.abort();
        }
        lock(&self.ai.run).progress.remove(id);
        (self.on_change)();
    }

    // ---- the summary ----

    fn ai_prepare_summary(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        mode: &str,
        count: u32,
        since_ms: i64,
    ) {
        let st = self.ai.settings();
        if !st.summary_enabled {
            return;
        }
        // A summary that is still running belongs to the old plan.
        self.ai_abort_summary();
        let set = |sum: Sum| {
            lock(&self.ai.run).summary = sum;
            (self.on_change)();
        };
        let fail = |why: &'static str| Sum {
            stage: Stage::Error(why),
            ..Sum::default()
        };
        let endpoint = match Endpoint::parse(&st.summary_url, st.summary_allow_lan) {
            Ok(e) if !st.summary_url.is_empty() => e,
            Err(EndpointError::NotLocal) => return set(fail("endpoint-not-local")),
            _ => return set(fail("endpoint")),
        };
        let Some(messages) = self.read(|s| s.ai_messages(account, conversation)) else {
            return set(fail("not-open"));
        };
        let chosen: Vec<_> = if mode == "since" {
            messages
                .into_iter()
                .filter(|m| m.sent_at_ms >= since_ms && since_ms > 0)
                .collect()
        } else {
            let n = (count as usize).clamp(1, summary::MAX_MESSAGES);
            let skip = messages.len().saturating_sub(n);
            messages.into_iter().skip(skip).collect()
        };
        // The label the model sees for the person's own messages (not a language code).
        let me = "Me".to_string();
        let items: Vec<Item> = chosen
            .into_iter()
            .map(|m| Item {
                sender: if m.from_me && m.sender.is_empty() {
                    me.clone()
                } else {
                    m.sender
                },
                text: m.text,
            })
            .collect();
        match summary::prepare(&endpoint, &st.summary_model, &items) {
            Ok(p) => set(Sum {
                stage: Stage::Ready,
                host: endpoint.host.clone(),
                mode: if mode == "since" {
                    "since".into()
                } else {
                    "last".into()
                },
                prepared: Some(p),
            }),
            Err(e) => set(fail(summary_error(e))),
        }
    }

    fn ai_run_summary(self: &Arc<Self>) {
        let st = self.ai.settings();
        let (prepared, host) = {
            let mut run = lock(&self.ai.run);
            let (Stage::Ready, Some(p)) = (&run.summary.stage, run.summary.prepared.clone()) else {
                return;
            };
            let host = run.summary.host.clone();
            run.summary.stage = Stage::Running;
            (p, host)
        };
        (self.on_change)();
        let Ok(endpoint) = Endpoint::parse(&st.summary_url, st.summary_allow_lan) else {
            lock(&self.ai.run).summary.stage = Stage::Error("endpoint");
            return (self.on_change)();
        };
        let generation = self.ai.generation.load(Ordering::SeqCst);
        let inner = self.clone();
        let task = self.spawn(async move {
            let token = if st.summary_token_set {
                let s = inner.ai.secrets.clone();
                inner
                    .rt
                    .spawn_blocking(move || s.get())
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };
            let result = inner
                .ai
                .client
                .summarize(&endpoint, token.as_deref(), &prepared)
                .await;
            let entry = inner.update(|s| {
                s.push_app_traffic(&TrafficRecord {
                    time_ms: now_ms(),
                    host,
                    feature: FEATURE_SUMMARY.into(),
                    category: DataCategory::Messages,
                    bytes_out: prepared.body.len() as u64,
                    bytes_in: result.as_ref().map_or(0, |t| t.len() as u64),
                })
            });
            inner.append_traffic(entry);
            if inner.ai.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            lock(&inner.ai.run).summary.stage = match result {
                Ok(t) => Stage::Done(t),
                Err(e) => Stage::Error(summary_error(e)),
            };
            (inner.on_change)();
        });
        *lock(&self.ai.summary_task) = Some(task);
    }
}
