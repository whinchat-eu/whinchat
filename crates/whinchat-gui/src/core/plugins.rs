//! Plugins (EXPERIMENTAL, off by default) as the interface sees them: the master switch, the
//! plugins in the user's plugin folder, the user's permission decisions, one sandboxed
//! process per plugin (`whinchat-plugin-host`, through `whinchat_ipc::plugin`), and the
//! broker that answers the plugin's `http_get` requests.
//!
//! The plugin process has no network. When a plugin asks for a URL, [`PluginBroker`] (this
//! side) checks the permission the user granted, the host allowlist of the manifest, the
//! URL rules and the size limit, and only then does the HTTPS request ([`Fetch`], really
//! `whinchat-plugin-net`: addresses checked and pinned, redirects re-checked, limits). See
//! `docs/plugins.md`.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};
use whinchat_ipc::plugin::{
    Broker, LoadSpec, PluginConfig, PluginError, PluginProcess, PluginState,
};
use whinchat_plugin_net::{Contact, Fail, PluginHttp, Request};
use whinchat_plugins::host::{
    ERR_DENIED, ERR_LIMIT, ERR_PROVIDER, ERR_TOO_LARGE, ERR_URL, check_url,
};
use whinchat_plugins::manager::PluginManager;
use whinchat_plugins::{LoadedPlugin, Permission, gif};
use whinchat_protocol::BoxFuture;

/// The key of the flow in the data sheet.
pub const FEATURE: &str = "plugins";

/// Why a fetch failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchFail {
    TooLarge,
    /// The URL, or a redirect it led to, breaks the rules.
    Url,
    /// The plugin asks too often.
    Limit,
    Failed,
}

/// A line of the connection log: one request that reached a server (host only).
pub type LogFn = Arc<dyn Fn(Contact) + Send + Sync>;

/// The HTTPS GET behind the broker. The URL has passed `check_url` already; the fetch checks
/// it again (and every redirect) against `hosts`.
pub trait Fetch: Send + Sync {
    fn get<'a>(
        &'a self,
        plugin: &'a str,
        hosts: &'a [String],
        url: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, FetchFail>>;

    /// Where the lines of the connection log go (the interface sets it once).
    fn set_log(&self, _log: LogFn) {}
}

/// The real thing: `whinchat_plugin_net::PluginHttp` (HTTPS only, TLS 1.2 or newer, granted
/// hosts only, every resolved address public and pinned, redirects re-checked, size, time and
/// rate limits).
pub struct HttpsFetch(PluginHttp);

impl HttpsFetch {
    pub fn new() -> Self {
        Self(PluginHttp::new())
    }
}

impl Fetch for HttpsFetch {
    fn get<'a>(
        &'a self,
        plugin: &'a str,
        hosts: &'a [String],
        url: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, FetchFail>> {
        Box::pin(async move {
            self.0
                .get(Request {
                    plugin,
                    hosts,
                    url: url.as_bytes(),
                    max_bytes,
                })
                .await
                .map_err(|f| match f {
                    Fail::Url => FetchFail::Url,
                    Fail::Limit => FetchFail::Limit,
                    Fail::TooLarge => FetchFail::TooLarge,
                    Fail::Blocked | Fail::Proxy | Fail::Failed => FetchFail::Failed,
                })
        })
    }

    fn set_log(&self, log: LogFn) {
        self.0.set_log(log);
    }
}

/// Answers every `.invalid` host with a canned GIF search result and refuses everything
/// else: the "Test plugin" action runs a mock plugin through the whole broker without a
/// network.
pub struct MockFetch;

impl Fetch for MockFetch {
    fn get<'a>(
        &'a self,
        _plugin: &'a str,
        _hosts: &'a [String],
        url: &'a str,
        _max: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, FetchFail>> {
        Box::pin(async move {
            let host = url
                .strip_prefix("https://")
                .and_then(|r| r.split(['/', '?', ':']).next())
                .filter(|h| h.ends_with(".invalid"))
                .ok_or(FetchFail::Failed)?;
            Ok(json!({"results": [{
                "title": "Mock cat",
                "url": format!("https://{host}/cat.gif"),
                "preview_url": format!("https://{host}/cat.png"),
            }]})
            .to_string()
            .into_bytes())
        })
    }
}

/// Answers the `http_get` requests of one call of one plugin. Whatever the plugin process
/// sends is untrusted: the permission and the hosts are the interface's own record.
pub struct PluginBroker {
    /// What the user granted (never more than declared).
    pub granted: BTreeSet<Permission>,
    /// The hosts of the manifest.
    pub hosts: Vec<String>,
    /// The plugin's name (the rate limit and the connection log are per plugin).
    pub plugin: String,
    pub fetch: Arc<dyn Fetch>,
}

impl Broker for PluginBroker {
    fn http_get<'a>(
        &'a self,
        url: &'a [u8],
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, i32>> {
        Box::pin(async move {
            if !self.granted.contains(&Permission::HttpGet) {
                return Err(ERR_DENIED);
            }
            let url = check_url(url, &self.hosts)?;
            match self
                .fetch
                .get(&self.plugin, &self.hosts, url.as_str(), max_bytes)
                .await
            {
                Ok(body) if body.len() <= max_bytes => Ok(body),
                Ok(_) | Err(FetchFail::TooLarge) => Err(ERR_TOO_LARGE),
                Err(FetchFail::Url) => Err(ERR_URL),
                Err(FetchFail::Limit) => Err(ERR_LIMIT),
                Err(FetchFail::Failed) => Err(ERR_PROVIDER),
            }
        })
    }
}

/// Where the plugins live and how they run.
#[derive(Clone)]
pub struct PluginsConfig {
    pub plugin_dir: PathBuf,
    /// `settings.json` and `permissions.json`.
    pub state_dir: PathBuf,
    /// `whinchat-plugin-host`; `None` when it is not installed.
    pub host_exe: Option<PathBuf>,
    /// The real HTTPS fetch for plugin calls.
    pub fetch: Arc<dyn Fetch>,
    pub process: PluginConfig,
}

/// The result of the last "Test plugin" action of a plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestResult {
    /// `running`, `ok` or `error`.
    pub state: &'static str,
    pub count: usize,
    pub first: String,
    pub error: String,
}

/// What one call of a plugin needs.
struct CallParts {
    process: Arc<PluginProcess>,
    spec: LoadSpec,
    granted: BTreeSet<Permission>,
    hosts: Vec<String>,
}

struct Parts {
    mgr: PluginManager,
    procs: HashMap<String, Arc<PluginProcess>>,
    tests: HashMap<String, TestResult>,
}

pub struct Plugins {
    rt: tokio::runtime::Handle,
    cfg: PluginsConfig,
    parts: Mutex<Parts>,
    /// The organisation forbids plugins: nothing starts, whatever the switch says.
    forbidden: std::sync::atomic::AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Why an action of the user did not work.
#[derive(Debug, PartialEq, Eq)]
pub enum ActionError {
    Unknown,
    /// The hosts changed after the dialog showed them; ask again.
    Changed,
    Refused(String),
}

impl Plugins {
    pub fn open(rt: tokio::runtime::Handle, cfg: PluginsConfig) -> Self {
        let mgr = PluginManager::open(&cfg.plugin_dir, &cfg.state_dir);
        Self {
            rt,
            cfg,
            parts: Mutex::new(Parts {
                mgr,
                procs: HashMap::new(),
                tests: HashMap::new(),
            }),
            forbidden: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Forbids (or allows again) every plugin; a forbidden one ends all processes.
    pub fn set_forbidden(&self, on: bool) {
        self.forbidden
            .store(on, std::sync::atomic::Ordering::SeqCst);
        if on {
            self.stop_all(&mut lock(&self.parts));
        }
    }

    fn is_forbidden(&self) -> bool {
        self.forbidden.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn enabled(&self) -> bool {
        !self.is_forbidden() && lock(&self.parts).mgr.enabled()
    }

    /// Hands every request a plugin makes to the connection log (once, at start).
    pub fn on_traffic(&self, sink: Arc<dyn Fn(whinchat_protocol::TrafficRecord) + Send + Sync>) {
        self.cfg.fetch.set_log(Arc::new(move |c: Contact| {
            let time_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
            sink(whinchat_protocol::TrafficRecord {
                time_ms,
                host: c.host,
                // The plugin's name follows the feature key; the log line shows both.
                feature: format!("{FEATURE}:{}", c.plugin),
                category: whinchat_protocol::DataCategory::Messages,
                bytes_out: c.bytes_out,
                bytes_in: c.bytes_in,
            });
        }));
    }

    /// The master switch. Off ends every plugin process at once.
    pub fn set_enabled(&self, on: bool) -> Result<(), ActionError> {
        if on && self.is_forbidden() {
            return Err(ActionError::Refused("forbidden by policy".into()));
        }
        let mut p = lock(&self.parts);
        p.mgr
            .set_enabled(on)
            .map_err(|e| ActionError::Refused(e.to_string()))?;
        p.tests.clear();
        if !on {
            self.stop_all(&mut p);
        }
        Ok(())
    }

    fn stop_all(&self, p: &mut Parts) {
        for (_, proc) in p.procs.drain() {
            self.rt.spawn(async move { proc.stop().await });
        }
    }

    /// Reads the plugin folder again; a plugin whose module changed gets a new process.
    pub fn rescan(&self) {
        let mut p = lock(&self.parts);
        p.mgr.rescan();
        self.stop_all(&mut p);
        p.tests.clear();
    }

    /// Switches one plugin on or off; the process of a plugin that is switched off ends, and
    /// the failures of one that is switched on are forgotten.
    pub fn set_plugin_enabled(&self, name: &str, on: bool) -> Result<(), ActionError> {
        let mut p = lock(&self.parts);
        p.mgr
            .set_plugin_enabled(name, on)
            .map_err(|_| ActionError::Unknown)?;
        p.tests.remove(name);
        if let Some(proc) = p.procs.remove(name) {
            self.rt.spawn(async move { proc.reset().await });
        }
        Ok(())
    }

    /// The user said yes to `permission` after seeing `hosts_seen` (the hosts as the dialog
    /// listed them, joined by a comma). Refused when the manifest's hosts are other now.
    pub fn grant(&self, name: &str, permission: &str, hosts_seen: &str) -> Result<(), ActionError> {
        let permission = Permission::parse(permission).ok_or(ActionError::Unknown)?;
        let mut p = lock(&self.parts);
        let hosts = p
            .mgr
            .plugin(name)
            .map_err(|_| ActionError::Unknown)?
            .manifest
            .hosts
            .join(",");
        if permission == Permission::HttpGet && hosts != hosts_seen {
            return Err(ActionError::Changed);
        }
        p.mgr
            .grant(name, permission)
            .map_err(|e| ActionError::Refused(e.to_string()))
    }

    pub fn revoke(&self, name: &str, permission: &str) -> Result<(), ActionError> {
        let permission = Permission::parse(permission).ok_or(ActionError::Unknown)?;
        lock(&self.parts)
            .mgr
            .revoke(name, permission)
            .map_err(|_| ActionError::Unknown)
    }

    /// Forgets the failures of a plugin and ends its process (the user pressed "retry").
    pub fn retry(&self, name: &str) {
        let proc = lock(&self.parts).procs.get(name).cloned();
        if let Some(proc) = proc {
            self.rt.spawn(async move { proc.reset().await });
        }
    }

    /// Hosts of every enabled plugin that holds `net.http_get`, for the data sheet (empty
    /// while off).
    pub fn granted_hosts(&self) -> Vec<String> {
        let p = lock(&self.parts);
        let mut hosts: Vec<String> = p
            .mgr
            .plugins()
            .into_iter()
            .filter(|i| i.enabled && i.granted.contains(&Permission::HttpGet))
            .flat_map(|i| i.hosts)
            .collect();
        hosts.sort();
        hosts.dedup();
        hosts
    }

    fn process_of(&self, p: &mut Parts, name: &str) -> Arc<PluginProcess> {
        p.procs
            .entry(name.to_string())
            .or_insert_with(|| {
                let exe = self
                    .cfg
                    .host_exe
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("/nonexistent/whinchat-plugin-host"));
                PluginProcess::with_config(exe, self.cfg.process.clone())
            })
            .clone()
    }

    /// What a call of an enabled, found plugin: everything a call needs. `None` when the plugin
    /// is not found, not switched on, or the feature is off.
    fn call_parts(&self, name: &str) -> Option<CallParts> {
        if self.is_forbidden() {
            return None;
        }
        let mut p = lock(&self.parts);
        let granted = p.mgr.granted_for_call(name).ok()?;
        let info = p.mgr.plugins().into_iter().find(|i| i.name == name)?;
        if !info.enabled {
            return None;
        }
        let spec = spec_of(p.mgr.plugin(name).ok()?);
        let hosts = spec.hosts.clone();
        Some(CallParts {
            process: self.process_of(&mut p, name),
            spec,
            granted,
            hosts,
        })
    }

    /// GIF search through the named plugin (what a composer button would call).
    ///
    /// # Errors
    /// A text for the user's log, not for the screen.
    #[cfg_attr(not(test), allow(dead_code))] // the composer button comes later
    pub async fn search_gifs(&self, name: &str, query: &str) -> Result<Vec<gif::GifHit>, String> {
        self.search_with(name, query, self.cfg.fetch.clone()).await
    }

    async fn search_with(
        &self,
        name: &str,
        query: &str,
        fetch: Arc<dyn Fetch>,
    ) -> Result<Vec<gif::GifHit>, String> {
        let CallParts {
            process: proc,
            spec,
            granted,
            hosts,
        } = self
            .call_parts(name)
            .ok_or_else(|| "the plugin is off".to_string())?;
        let request = gif::request(query).map_err(|e| e.to_string())?;
        let names: Vec<String> = granted.iter().map(|g| g.as_str().to_string()).collect();
        let broker = PluginBroker {
            granted,
            hosts,
            plugin: name.to_string(),
            fetch,
        };
        let out = proc
            .call(&spec, &names, &request, &broker)
            .await
            .map_err(|e: PluginError| {
                super::crashreport::note_plugin(&e);
                e.to_string()
            })?;
        gif::parse_response(&out.response).map_err(|e| e.to_string())
    }

    /// Whether the plugin may be tested with the mock provider: every host is a `.invalid`
    /// name, so nothing can leave the computer.
    fn mock_only(hosts: &[String]) -> bool {
        !hosts.is_empty() && hosts.iter().all(|h| h.ends_with(".invalid"))
    }

    /// Shows "running" for the test of `name` (the page reads it before the call ends).
    pub fn mark_testing(&self, name: &str) {
        lock(&self.parts).tests.insert(
            name.to_string(),
            TestResult {
                state: "running",
                count: 0,
                first: String::new(),
                error: String::new(),
            },
        );
    }

    /// "Test plugin": a search for "cat" through the whole path (process, broker) with the
    /// mock provider. Only for plugins whose hosts are all `.invalid` names.
    pub async fn test(&self, name: &str) -> TestResult {
        let mock = lock(&self.parts)
            .mgr
            .plugin(name)
            .is_ok_and(|p| Self::mock_only(&p.manifest.hosts));
        let result = if mock {
            match self.search_with(name, "cat", Arc::new(MockFetch)).await {
                Ok(hits) => TestResult {
                    state: "ok",
                    count: hits.len(),
                    first: hits.first().map_or_else(String::new, |h| h.title.clone()),
                    error: String::new(),
                },
                Err(e) => TestResult {
                    state: "error",
                    count: 0,
                    first: String::new(),
                    error: e,
                },
            }
        } else {
            TestResult {
                state: "error",
                count: 0,
                first: String::new(),
                error: "only plugins of the mock provider can be tested".into(),
            }
        };
        lock(&self.parts)
            .tests
            .insert(name.to_string(), result.clone());
        result
    }

    /// `[{name, version, description, declared: [{id, granted}], hosts, enabled, state,
    /// reason, retryIn, canTest, test: {state, count, first, error}}]` and the problems; see
    /// `docs/gui-contract.md`.
    pub fn view_json(&self) -> String {
        let p = lock(&self.parts);
        let list: Vec<Value> = p
            .mgr
            .plugins()
            .into_iter()
            .map(|i| {
                let (state, reason, retry_in) = if i.enabled {
                    match p.procs.get(&i.name).map(|x| x.state()) {
                        None | Some(PluginState::Idle) => ("idle", String::new(), Value::Null),
                        Some(PluginState::Running) => ("running", String::new(), Value::Null),
                        Some(PluginState::Failed { reason, retry_in }) => (
                            "failed",
                            reason,
                            retry_in.map_or(Value::Null, |d| json!(d.as_secs())),
                        ),
                    }
                } else {
                    ("off", String::new(), Value::Null)
                };
                let test = p.tests.get(&i.name).map_or_else(
                    || json!({"state": "", "count": 0, "first": "", "error": ""}),
                    |t| json!({"state": t.state, "count": t.count, "first": t.first, "error": t.error}),
                );
                json!({
                    "name": i.name,
                    "version": i.version,
                    "description": i.description,
                    "declared": i.declared.iter().map(|d| json!({
                        "id": d.as_str(),
                        "granted": i.granted.contains(d),
                    })).collect::<Vec<_>>(),
                    "hosts": i.hosts,
                    "enabled": i.enabled,
                    "state": state,
                    "reason": reason,
                    "retryIn": retry_in,
                    "canTest": Self::mock_only(&i.hosts),
                    "test": test,
                })
            })
            .collect();
        json!({
            "available": self.cfg.host_exe.is_some(),
            "plugins": list,
            "problems": p.mgr.problems(),
        })
        .to_string()
    }
}

fn spec_of(p: &LoadedPlugin) -> LoadSpec {
    LoadSpec {
        name: p.manifest.name.clone(),
        version: p.manifest.version.clone(),
        sha256: p.manifest.sha256,
        permissions: p
            .manifest
            .permissions
            .iter()
            .map(|x| x.as_str().to_string())
            .collect(),
        hosts: p.manifest.hosts.clone(),
        module: p.module.clone(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    const HOST: &str = "gifs.example.invalid";

    /// Counts the requests that reach the fetch and answers a fixed body.
    struct Counting {
        hits: AtomicUsize,
        answer: Result<Vec<u8>, FetchFail>,
    }

    impl Fetch for Counting {
        fn get<'a>(
            &'a self,
            _: &'a str,
            _: &'a [String],
            _: &'a str,
            _: usize,
        ) -> BoxFuture<'a, Result<Vec<u8>, FetchFail>> {
            self.hits.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { self.answer.clone() })
        }
    }

    fn counting(answer: Result<Vec<u8>, FetchFail>) -> Arc<Counting> {
        Arc::new(Counting {
            hits: AtomicUsize::new(0),
            answer,
        })
    }

    fn broker(granted: &[Permission], fetch: Arc<dyn Fetch>) -> PluginBroker {
        PluginBroker {
            granted: granted.iter().copied().collect(),
            hosts: vec![HOST.into()],
            plugin: "mock".into(),
            fetch,
        }
    }

    // ---- the broker's decisions ----

    #[tokio::test]
    async fn a_request_without_the_grant_is_denied_and_never_fetched() {
        let f = counting(Ok(b"x".to_vec()));
        let b = broker(&[Permission::Log], f.clone());
        assert_eq!(
            b.http_get(b"https://gifs.example.invalid/x", 100).await,
            Err(ERR_DENIED)
        );
        assert_eq!(f.hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn only_the_hosts_of_the_manifest_over_https_are_fetched() {
        let f = counting(Ok(b"ok".to_vec()));
        let b = broker(&[Permission::HttpGet], f.clone());
        assert_eq!(
            b.http_get(b"https://gifs.example.invalid/x", 100).await,
            Ok(b"ok".to_vec())
        );
        assert_eq!(f.hits.load(Ordering::SeqCst), 1);
        for bad in [
            "https://other.example.invalid/x",
            "https://gifs.example.invalid.evil.invalid/x",
            "http://gifs.example.invalid/x",
            "https://gifs.example.invalid:8443/x",
            "https://user@gifs.example.invalid/x",
            "https://127.0.0.1/x",
            "https://[::1]/x",
            "file:///etc/passwd",
            "",
        ] {
            assert_eq!(
                b.http_get(bad.as_bytes(), 100).await,
                Err(whinchat_plugins::host::ERR_URL),
                "{bad}"
            );
        }
        assert_eq!(
            f.hits.load(Ordering::SeqCst),
            1,
            "no bad URL reached the fetch"
        );
    }

    #[tokio::test]
    async fn a_failure_an_oversize_answer_and_a_greedy_fetch_are_codes() {
        let url = b"https://gifs.example.invalid/x";
        let g = [Permission::HttpGet];
        assert_eq!(
            broker(&g, counting(Err(FetchFail::Failed)))
                .http_get(url, 10)
                .await,
            Err(ERR_PROVIDER)
        );
        assert_eq!(
            broker(&g, counting(Err(FetchFail::TooLarge)))
                .http_get(url, 10)
                .await,
            Err(ERR_TOO_LARGE)
        );
        // The fetch's own refusals keep their codes.
        for (fail, code) in [(FetchFail::Url, ERR_URL), (FetchFail::Limit, ERR_LIMIT)] {
            assert_eq!(
                broker(&g, counting(Err(fail))).http_get(url, 10).await,
                Err(code)
            );
        }
        // A fetch that ignores the limit is cut by the broker.
        assert_eq!(
            broker(&g, counting(Ok(vec![0; 11])))
                .http_get(url, 10)
                .await,
            Err(ERR_TOO_LARGE)
        );
    }

    #[tokio::test]
    async fn the_mock_fetch_answers_invalid_names_only() {
        let ok = MockFetch
            .get(
                "mock",
                &[],
                "https://gifs.example.invalid/v1/search?q=cat",
                1000,
            )
            .await;
        let hits = gif::parse_response(&ok.unwrap()).unwrap();
        assert_eq!(hits[0].url, "https://gifs.example.invalid/cat.gif");
        for bad in [
            "https://example.com/",
            "http://gifs.example.invalid/",
            "https://invalid.example/",
        ] {
            assert_eq!(
                MockFetch.get("mock", &[], bad, 1000).await,
                Err(FetchFail::Failed),
                "{bad}"
            );
        }
    }

    /// Keeps the log function the interface hands over, so a test can fire a request line.
    struct Logging(Mutex<Option<LogFn>>);

    impl Fetch for Logging {
        fn get<'a>(
            &'a self,
            _: &'a str,
            _: &'a [String],
            _: &'a str,
            _: usize,
        ) -> BoxFuture<'a, Result<Vec<u8>, FetchFail>> {
            Box::pin(async { Err(FetchFail::Failed) })
        }

        fn set_log(&self, log: LogFn) {
            *lock(&self.0) = Some(log);
        }
    }

    #[tokio::test]
    async fn a_request_of_a_plugin_becomes_a_line_of_the_connection_log_without_the_url() {
        let dir = tempfile::tempdir().unwrap();
        let fetch = Arc::new(Logging(Mutex::new(None)));
        let p = Plugins::open(
            tokio::runtime::Handle::current(),
            PluginsConfig {
                plugin_dir: dir.path().join("plugins"),
                state_dir: dir.path().join("state"),
                host_exe: None,
                fetch: fetch.clone(),
                process: PluginConfig::default(),
            },
        );
        let lines: Arc<Mutex<Vec<whinchat_protocol::TrafficRecord>>> = Arc::default();
        let l = lines.clone();
        p.on_traffic(Arc::new(move |r| lock(&l).push(r)));
        let log = lock(&fetch.0)
            .clone()
            .expect("the fetch got the log function");
        log(Contact {
            plugin: "gifs".into(),
            host: HOST.into(),
            bytes_out: 40,
            bytes_in: 5,
        });
        let lines = lock(&lines);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].host, HOST);
        assert_eq!(lines[0].feature, "plugins:gifs");
        assert_eq!((lines[0].bytes_out, lines[0].bytes_in), (40, 5));
        assert!(lines[0].time_ms > 0);
    }

    // ---- the plugin list and the user's decisions ----

    fn install(dir: &std::path::Path, name: &str, extra: &str) {
        let wasm = format!("\0asm module of {name}").into_bytes();
        let f = dir.join(name);
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("m.wasm"), &wasm).unwrap();
        std::fs::write(
            f.join("manifest.json"),
            format!(
                r#"{{"name":"{name}","version":"1","api_version":1,"module":"m.wasm","sha256":"{}"{extra}}}"#,
                whinchat_plugins::registry::sha256_hex(&wasm)
            ),
        )
        .unwrap();
    }

    fn plugins(dir: &std::path::Path, exe: Option<PathBuf>) -> Plugins {
        Plugins::open(
            tokio::runtime::Handle::current(),
            PluginsConfig {
                plugin_dir: dir.join("plugins"),
                state_dir: dir.join("state"),
                host_exe: exe,
                fetch: Arc::new(MockFetch),
                process: PluginConfig {
                    backoff_initial: Duration::from_millis(50),
                    ..PluginConfig::default()
                },
            },
        )
    }

    fn view(p: &Plugins) -> Value {
        serde_json::from_str(&p.view_json()).unwrap()
    }

    const MOCK: &str = r#","permissions":["net.http_get","log"],"hosts":["gifs.example.invalid","cdn.example.invalid"]"#;

    #[tokio::test]
    async fn off_by_default_nothing_listed_then_listed_off_and_not_granted() {
        let d = tempfile::tempdir().unwrap();
        install(&d.path().join("plugins"), "mock", MOCK);
        let p = plugins(d.path(), Some("/bin/true".into()));
        assert!(!p.enabled());
        assert_eq!(view(&p)["plugins"], json!([]));
        assert!(p.granted_hosts().is_empty());
        p.set_enabled(true).unwrap();
        let v = view(&p);
        let m = &v["plugins"][0];
        assert_eq!(m["name"], "mock");
        assert_eq!(m["enabled"], false);
        assert_eq!(m["state"], "off");
        assert_eq!(m["canTest"], true);
        assert_eq!(m["declared"][0]["id"], "log");
        assert_eq!(
            m["declared"][1],
            json!({"id": "net.http_get", "granted": false})
        );
        assert_eq!(
            m["hosts"],
            json!(["cdn.example.invalid", "gifs.example.invalid"])
        );
        assert_eq!(v["available"], true);
        // Back off: forgotten, and the switch is remembered across a restart.
        assert!(plugins(d.path(), None).enabled());
        p.set_enabled(false).unwrap();
        assert_eq!(view(&p)["plugins"], json!([]));
        assert!(!plugins(d.path(), None).enabled());
        assert_eq!(view(&plugins(d.path(), None))["available"], false);
    }

    #[tokio::test]
    async fn forbidden_plugins_never_start_whatever_the_switches_say() {
        let d = tempfile::tempdir().unwrap();
        install(&d.path().join("plugins"), "mock", MOCK);
        let p = plugins(d.path(), Some("/bin/true".into()));
        p.set_enabled(true).unwrap();
        p.grant("mock", "log", "").unwrap();
        p.set_plugin_enabled("mock", true).unwrap();
        assert!(p.enabled());
        p.set_forbidden(true);
        assert!(!p.enabled());
        assert!(matches!(p.set_enabled(true), Err(ActionError::Refused(_))));
        // No call reaches a process, not even one that is switched on and granted.
        assert!(p.search_gifs("mock", "cat").await.is_err());
        p.set_forbidden(false);
        assert!(p.enabled());
    }

    #[tokio::test]
    async fn a_grant_needs_the_hosts_the_dialog_showed_and_revoke_takes_it_back() {
        let d = tempfile::tempdir().unwrap();
        install(&d.path().join("plugins"), "mock", MOCK);
        let p = plugins(d.path(), None);
        p.set_enabled(true).unwrap();
        // Other hosts than the manifest's now: refused, nothing granted.
        assert_eq!(
            p.grant("mock", "net.http_get", "gifs.example.invalid"),
            Err(ActionError::Changed)
        );
        assert_eq!(p.grant("nope", "log", ""), Err(ActionError::Unknown));
        assert_eq!(p.grant("mock", "bogus", ""), Err(ActionError::Unknown));
        let granted = |p: &Plugins| view(p)["plugins"][0]["declared"][1]["granted"] == true;
        assert!(!granted(&p));
        p.grant(
            "mock",
            "net.http_get",
            "cdn.example.invalid,gifs.example.invalid",
        )
        .unwrap();
        assert!(granted(&p));
        // The data sheet lists the hosts only for a plugin that is switched on and granted.
        assert!(p.granted_hosts().is_empty());
        p.set_plugin_enabled("mock", true).unwrap();
        assert_eq!(
            p.granted_hosts(),
            ["cdn.example.invalid", "gifs.example.invalid"]
        );
        p.revoke("mock", "net.http_get").unwrap();
        assert!(!granted(&p));
        assert!(p.granted_hosts().is_empty());
        // A grant is remembered, bound to the module.
        p.grant("mock", "log", "").unwrap();
        assert_eq!(
            view(&plugins(d.path(), None))["plugins"][0]["declared"][0]["granted"],
            true
        );
    }

    #[tokio::test]
    async fn a_plugin_that_cannot_start_is_failed_with_a_countdown_and_retry_clears_it() {
        let d = tempfile::tempdir().unwrap();
        install(&d.path().join("plugins"), "mock", MOCK);
        let p = plugins(d.path(), Some("/nonexistent/whinchat-plugin-host".into()));
        p.set_enabled(true).unwrap();
        // Not switched on: no call at all.
        assert!(p.search_gifs("mock", "cat").await.is_err());
        assert_eq!(view(&p)["plugins"][0]["state"], "off");
        p.set_plugin_enabled("mock", true).unwrap();
        assert_eq!(view(&p)["plugins"][0]["state"], "idle");
        let e = p.search_gifs("mock", "cat").await.unwrap_err();
        assert!(e.contains("cannot be started"), "{e}");
        let v = view(&p);
        assert_eq!(v["plugins"][0]["state"], "failed");
        assert!(
            v["plugins"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("cannot be started")
        );
        assert!(v["plugins"][0]["retryIn"].is_number());
        // The mock test needs the process too: it fails the same way, shown as an error.
        let t = p.test("mock").await;
        assert_eq!(t.state, "error");
        // Retry forgets the failure.
        p.retry("mock");
        for _ in 0..100 {
            if view(&p)["plugins"][0]["state"] == "idle" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(view(&p)["plugins"][0]["state"], "idle");
        // Master off ends everything.
        p.set_enabled(false).unwrap();
        assert!(p.search_gifs("mock", "cat").await.is_err());
    }

    #[tokio::test]
    async fn only_a_mock_plugin_can_be_tested() {
        let d = tempfile::tempdir().unwrap();
        install(
            &d.path().join("plugins"),
            "real",
            r#","permissions":["net.http_get"],"hosts":["gifs.example.com"]"#,
        );
        let p = plugins(d.path(), Some("/bin/true".into()));
        p.set_enabled(true).unwrap();
        p.set_plugin_enabled("real", true).unwrap();
        assert_eq!(view(&p)["plugins"][0]["canTest"], false);
        let t = p.test("real").await;
        assert_eq!(t.state, "error");
        assert!(t.error.contains("mock"), "{}", t.error);
    }

    // ---- the whole path through the real plugin process, when it is built ----

    fn plugin_host() -> Option<PathBuf> {
        // Not `parent().parent()`: with cargo's newer build-dir layout the test binary is
        // below `<target>/debug/build/<package>/<hash>/out/`, not in `debug/deps/`.
        let exe = std::env::current_exe().ok()?;
        exe.ancestors()
            .map(|d| d.join("whinchat-plugin-host"))
            .find(|p| p.is_file())
    }

    /// The sample plugin's contract, in text form: one `http_get`, answer = what it got.
    const SEARCH: &str = r#"(module
  (import "whinchat" "http_get" (func $http (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 2)
  (data (i32.const 2048) "https://gifs.example.invalid/v1/search?q=cat")
  (func (export "alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "handle") (param i32 i32) (result i64) (local $n i32)
    (local.set $n (call $http (i32.const 2048) (i32.const 44) (i32.const 8192) (i32.const 60000)))
    (i64.or (i64.shl (i64.const 8192) (i64.const 32)) (i64.extend_i32_u (local.get $n)))))"#;

    #[tokio::test]
    async fn the_test_action_runs_a_plugin_through_the_process_and_the_broker() {
        let Some(exe) = plugin_host() else {
            eprintln!(
                "SKIPPED: whinchat-plugin-host is not built (cargo build -p whinchat-plugin-host)"
            );
            return;
        };
        if !whinchat_sandbox::seccomp_available() || whinchat_sandbox::landlock_abi() == 0 {
            assert!(std::env::var_os("WHINCHAT_REQUIRE_SANDBOX").is_none());
            eprintln!("SKIPPED: no sandbox here");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let wasm = wat::parse_str(SEARCH).unwrap();
        let f = d.path().join("plugins/mock");
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("m.wasm"), &wasm).unwrap();
        std::fs::write(
            f.join("manifest.json"),
            format!(
                r#"{{"name":"mock","version":"1","api_version":1,"module":"m.wasm","sha256":"{}"{MOCK}}}"#,
                whinchat_plugins::registry::sha256_hex(&wasm)
            ),
        )
        .unwrap();
        let p = plugins(d.path(), Some(exe));
        p.set_enabled(true).unwrap();
        p.set_plugin_enabled("mock", true).unwrap();
        // Not granted: the plugin's own `http_get` is denied and the answer is no JSON.
        let t = p.test("mock").await;
        assert_eq!(t.state, "error", "{t:?}");
        p.grant(
            "mock",
            "net.http_get",
            "cdn.example.invalid,gifs.example.invalid",
        )
        .unwrap();
        let t = p.test("mock").await;
        assert_eq!(
            (t.state, t.count, t.first.as_str()),
            ("ok", 1, "Mock cat"),
            "{t:?}"
        );
        assert_eq!(view(&p)["plugins"][0]["state"], "running");
        // Revoked: the next call is denied again, at once.
        p.revoke("mock", "net.http_get").unwrap();
        assert_eq!(p.test("mock").await.state, "error");
        p.set_enabled(false).unwrap();
    }
}
