// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The state of one backend instance and its HTTP requests: every request goes
//! through [`Inner::send`], which enforces the security policy and the network
//! settings, authenticates, waits when the server limits the rate, records the
//! traffic and maps failures to error kinds without leaking secrets.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use whinchat_protocol::{
    DataCategory, Error, ErrorKind, Event, PrivacySettings, Result, SecurityPolicy, TrafficRecord,
};
use whinchat_tls::Handshake;
use whinchat_tls::netconf::NetConf;
use whinchat_tls::route::{Route, RouteError};

use crate::observe::{ObserveLayer, Refused, refused};
use crate::secret::{Secret, SecretStore, Stored};
use crate::server::Server;

/// The program's name without its version: the server needs no version to tell it apart.
const USER_AGENT: &str = "Whinchat";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// The largest answer body read; a page of 200 posts is far below it.
const MAX_BODY: usize = 16 << 20;
const BACKLOG: usize = 256;

/// Waits and intervals; the tests shorten them.
#[derive(Clone, Debug)]
pub struct Timing {
    /// First and largest wait after a failed connection of the event stream.
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// One second of the server's rate-limit answers (`Retry-After: 2` is two of these).
    pub rate_unit: Duration,
    /// The longest a request waits for the server's rate limit; a longer wait fails the
    /// request with `RateLimited` at once.
    pub rate_wait_max: Duration,
    /// How often a request that the server answered with 429 is sent again.
    pub rate_retries: u32,
    /// The WebSocket is taken as dead when the server sent nothing (not even a ping) for this long.
    pub ws_idle: Duration,
    /// How long a failed handshake-only connection ([`Inner::handshake`]) is not repeated.
    pub probe_retry: Duration,
    /// A send is repeated after a failed connection only while the repeat goes out within this
    /// long of the first try: the server takes a repeated `pending_post_id` as the same post for
    /// 30 seconds only.
    pub send_window: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            rate_unit: Duration::from_secs(1),
            rate_wait_max: Duration::from_secs(60),
            rate_retries: 3,
            ws_idle: Duration::from_secs(100),
            probe_retry: Duration::from_secs(30),
            send_window: Duration::from_secs(25),
        }
    }
}

/// What the instance depends on outside itself (replaced in tests).
pub struct Env {
    pub secrets: Arc<dyn SecretStore>,
    /// Where the profile file lives; `None` keeps the server in memory.
    pub state_dir: Option<PathBuf>,
    /// Extra trusted root certificates (DER).
    pub extra_roots: Vec<Vec<u8>>,
    /// Ignore the system proxy settings (tests).
    pub direct: bool,
    /// The network settings of the person and the policy (`require_proxy`).
    pub net: NetConf,
    pub timing: Timing,
}

/// The signed-in account of this instance.
#[derive(Clone, Debug)]
pub struct Session {
    pub user_id: String,
    pub display_name: String,
    pub token: Secret,
    /// A personal access token: sign-out does not revoke it.
    pub personal: bool,
}

/// What is known about a channel of the account, kept for the event stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelInfo {
    pub kind: whinchat_protocol::ConversationKind,
    pub unread: u32,
    pub last_post_at: i64,
    /// The team of the channel; empty for a direct or group channel.
    pub team_id: String,
}

/// What the instance remembers between calls.
#[derive(Default)]
pub struct Cache {
    /// Display name by user id.
    pub names: HashMap<String, String>,
    /// User name (without `@`) by user id.
    pub usernames: HashMap<String, String>,
    pub channels: HashMap<String, ChannelInfo>,
    /// The pinned posts per channel as last reported.
    pub pins: HashMap<String, Vec<String>>,
    /// Teams by id: display name.
    pub teams: Vec<(String, String)>,
}

pub struct State {
    pub server: Option<Server>,
    pub policy: SecurityPolicy,
    pub privacy: PrivacySettings,
    pub session: Option<Session>,
    /// The keyring was read.
    pub loaded: bool,
    /// What the latest real connection negotiated, and with which host and port.
    pub handshake: Option<((String, u16), Handshake)>,
    /// When a handshake-only connection last failed.
    pub handshake_failed: Option<Instant>,
    /// The keyring refused the sign-in: it lives in memory only.
    pub memory_only: bool,
    pub cache: Cache,
    /// The server asked for a pause (rate limit): no request before this moment.
    pub pause_until: Option<Instant>,
}

#[derive(Default)]
struct TrafficSink {
    tx: Option<mpsc::UnboundedSender<Event>>,
    backlog: VecDeque<TrafficRecord>,
}

/// How a request authenticates.
pub enum Auth {
    None,
    /// The instance's account.
    Session,
    /// A token that is not stored yet (the sign-in's last step).
    Explicit(Secret),
}

/// One request.
pub struct Req {
    method: Method,
    /// Below `/api/v4`, starting with `/`.
    path: String,
    query: Vec<(&'static str, String)>,
    json: Option<Value>,
    pub feature: &'static str,
    pub category: DataCategory,
    auth: Auth,
    timeout: Duration,
}

impl Req {
    fn new(method: Method, path: &str, feature: &'static str, category: DataCategory) -> Self {
        Self {
            method,
            path: path.to_string(),
            query: Vec::new(),
            json: None,
            feature,
            category,
            auth: Auth::Session,
            timeout: REQUEST_TIMEOUT,
        }
    }
    pub fn get(path: &str, feature: &'static str, category: DataCategory) -> Self {
        Self::new(Method::GET, path, feature, category)
    }
    pub fn post(path: &str, feature: &'static str, category: DataCategory) -> Self {
        Self::new(Method::POST, path, feature, category)
    }
    pub fn put(path: &str, feature: &'static str, category: DataCategory) -> Self {
        Self::new(Method::PUT, path, feature, category)
    }
    pub fn delete(path: &str, feature: &'static str, category: DataCategory) -> Self {
        Self::new(Method::DELETE, path, feature, category)
    }
    pub fn query(mut self, k: &'static str, v: impl ToString) -> Self {
        self.query.push((k, v.to_string()));
        self
    }
    pub fn json(mut self, v: Value) -> Self {
        self.json = Some(v);
        self
    }
    pub fn auth(mut self, a: Auth) -> Self {
        self.auth = a;
        self
    }
    pub fn timeout(mut self, t: Duration) -> Self {
        self.timeout = t;
        self
    }
}

/// An answer, whatever its status.
pub struct Resp {
    pub status: u16,
    pub body: Vec<u8>,
    /// The `Token` header (the session token a login hands out).
    pub token: Option<Secret>,
    /// Seconds to wait: `Retry-After`, else `X-Ratelimit-Reset`.
    pub wait_secs: Option<u64>,
    /// `X-Ratelimit-Remaining`.
    pub remaining: Option<u64>,
}

impl Resp {
    /// The answer when it is a success (2xx), else the matching error.
    pub fn ok(self) -> Result<Self> {
        if (200..300).contains(&self.status) {
            Ok(self)
        } else {
            Err(status_error(self.status))
        }
    }

    /// The body as `T`.
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).map_err(|_| unexpected())
    }

    /// The server's own error id (`api.user.login.invalid_credentials...`), when the body is
    /// one of its error objects.
    pub fn error_id(&self) -> Option<String> {
        let v: Value = serde_json::from_slice(&self.body).ok()?;
        v.get("id")?.as_str().map(str::to_string)
    }
}

pub fn unexpected() -> Error {
    Error::new(
        ErrorKind::Service,
        "The server sent an answer that was not understood",
    )
}

/// An error kind for an HTTP status; the text only names the status (the body and address can
/// hold identifiers).
pub fn status_error(status: u16) -> Error {
    let kind = match status {
        401 => ErrorKind::SessionExpired,
        403 => ErrorKind::PermissionDenied,
        404 => ErrorKind::NotFound,
        409 => ErrorKind::Conflict,
        429 => ErrorKind::RateLimited,
        400 | 405 | 413 | 422 | 501 => ErrorKind::InvalidInput,
        500..=599 => ErrorKind::Network,
        _ => ErrorKind::Service,
    };
    Error::new(
        kind,
        format!("The server answered with HTTP status {status}"),
    )
}

/// A started event stream.
pub struct NewStream {
    pub generation: u64,
    pub tx: mpsc::UnboundedSender<Event>,
    pub rx: mpsc::UnboundedReceiver<Event>,
    pub stop: watch::Receiver<bool>,
}

pub struct Inner {
    pub profile: String,
    pub env: Env,
    http: reqwest::Client,
    /// Like `http`, but every connection ends after its TLS handshake.
    handshake_http: reqwest::Client,
    pub state: Arc<Mutex<State>>,
    traffic: Mutex<TrafficSink>,
    /// The running event stream: its generation and stop switch.
    stream: Mutex<Option<(u64, watch::Sender<bool>)>>,
    next_stream: std::sync::atomic::AtomicU64,
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

impl Inner {
    pub fn new(profile: &str, env: Env, server: Option<Server>) -> Result<Self> {
        let state = Arc::new(Mutex::new(State {
            server,
            policy: SecurityPolicy::default(),
            privacy: PrivacySettings::default(),
            session: None,
            loaded: false,
            handshake: None,
            handshake_failed: None,
            memory_only: false,
            cache: Cache::default(),
            pause_until: None,
        }));
        // (reqwest builds its TLS from the process default: ours, which reports each handshake
        // to the layer. Without it nothing is seen and a policy that needs the key exchange
        // refuses.)
        whinchat_tls::install_default();
        let client = |layer: ObserveLayer| -> Result<reqwest::Client> {
            let mut b = reqwest::Client::builder()
                // No automatic decompression, whichever crate of the build turns reqwest's
                // `gzip` feature on: answers are read as sent.
                .no_gzip()
                .tls_version_min(reqwest::tls::Version::TLS_1_2)
                .connect_timeout(CONNECT_TIMEOUT)
                // A redirect could carry the token to another host.
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(USER_AGENT)
                .connector_layer(layer);
            if env.direct {
                b = b.no_proxy();
            }
            let own = whinchat_tls::netconf::extra_roots();
            for der in env.extra_roots.iter().chain(&own) {
                let cert = reqwest::Certificate::from_der(der).map_err(|_| {
                    Error::new(ErrorKind::InvalidInput, "A root certificate is invalid")
                })?;
                b = b.add_root_certificate(cert);
            }
            b.build()
                .map_err(|_| Error::new(ErrorKind::Service, "The HTTP client could not be set up"))
        };
        let http = client(ObserveLayer::new(state.clone()))?;
        let handshake_http = client(ObserveLayer::handshake_only(state.clone()))?;
        Ok(Self {
            profile: profile.to_string(),
            env,
            http,
            handshake_http,
            state,
            traffic: Mutex::new(TrafficSink::default()),
            stream: Mutex::new(None),
            next_stream: std::sync::atomic::AtomicU64::new(1),
        })
    }

    pub fn server(&self) -> Result<Server> {
        lock(&self.state).server.clone().ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidInput,
                "No server address is set for this account",
            )
        })
    }

    pub fn policy(&self) -> SecurityPolicy {
        lock(&self.state).policy
    }

    /// Reads the stored sign-in once.
    async fn load(&self) -> Result<()> {
        if lock(&self.state).loaded {
            return Ok(());
        }
        let store = self.env.secrets.clone();
        let json = tokio::task::spawn_blocking(move || store.get())
            .await
            .map_err(|_| Error::new(ErrorKind::Service, "The keyring could not be read"))?
            .map_err(|_| Error::new(ErrorKind::Service, "The keyring could not be read"))?;
        let mut st = lock(&self.state);
        if !st.loaded {
            st.loaded = true;
            // A token stored for another server is never used on this one.
            let here = st.server.as_ref().map(|s| s.as_str().to_string());
            if st.session.is_none()
                && let Some(s) = json
                    .and_then(|j| serde_json::from_str::<Stored>(&j).ok())
                    .filter(|s| here.as_deref() == Some(s.server.as_str()))
            {
                st.session = Some(Session {
                    user_id: s.user_id,
                    display_name: s.display_name,
                    token: s.token,
                    personal: s.personal_token,
                });
            }
        }
        Ok(())
    }

    /// The signed-in account, or `NotSignedIn`.
    pub async fn session(&self) -> Result<Session> {
        self.load().await?;
        lock(&self.state)
            .session
            .clone()
            .ok_or_else(|| Error::new(ErrorKind::NotSignedIn, "No account is signed in"))
    }

    /// Like [`Self::session`], for a call that names `account`.
    pub async fn session_for(&self, account: &whinchat_protocol::AccountId) -> Result<Session> {
        let s = self.session().await?;
        if s.user_id == account.0 {
            Ok(s)
        } else {
            Err(Error::new(
                ErrorKind::NotFound,
                "This instance does not hold that account",
            ))
        }
    }

    pub fn privacy(&self) -> PrivacySettings {
        lock(&self.state).privacy.clone()
    }

    /// Hands a traffic record to the event stream, or keeps it until one starts.
    pub(crate) fn record(
        &self,
        server: &Server,
        feature: &str,
        category: DataCategory,
        bytes_out: u64,
        bytes_in: u64,
    ) {
        let rec = TrafficRecord {
            time_ms: now_ms(),
            host: server.host(),
            feature: feature.to_string(),
            category,
            bytes_out,
            bytes_in,
        };
        let mut sink = lock(&self.traffic);
        if let Some(tx) = &sink.tx
            && tx.send(Event::Traffic(rec.clone())).is_ok()
        {
            return;
        }
        sink.tx = None;
        sink.backlog.push_back(rec);
        if sink.backlog.len() > BACKLOG {
            sink.backlog.pop_front();
        }
    }

    /// Starts a new event stream: the old one stops, the backlog of traffic records goes to the
    /// new one.
    pub fn start_stream(&self) -> NewStream {
        let (tx, rx) = mpsc::unbounded_channel();
        let (stop_tx, stop) = watch::channel(false);
        let generation = self
            .next_stream
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some((_, old)) = lock(&self.stream).replace((generation, stop_tx)) {
            let _ = old.send(true);
        }
        let mut sink = lock(&self.traffic);
        for rec in sink.backlog.drain(..) {
            let _ = tx.send(Event::Traffic(rec));
        }
        sink.tx = Some(tx.clone());
        NewStream {
            generation,
            tx,
            rx,
            stop,
        }
    }

    /// Ends the event stream, if one runs.
    pub fn stop_stream(&self) {
        if let Some((_, s)) = lock(&self.stream).take() {
            let _ = s.send(true);
        }
        lock(&self.traffic).tx = None;
    }

    /// Ends the stream of `generation`, unless a newer one replaced it meanwhile.
    pub fn stop_stream_of(&self, generation: u64) {
        let mut cur = lock(&self.stream);
        if cur.as_ref().is_some_and(|(g, _)| *g == generation)
            && let Some((_, s)) = cur.take()
        {
            let _ = s.send(true);
            lock(&self.traffic).tx = None;
        }
    }

    /// What the latest connection to `server` negotiated. Without one yet, a connection is
    /// made that ends once its TLS handshake is done, through the same connector and before
    /// any request is written; a failed attempt is not repeated for `probe_retry`. `None` for
    /// a server without TLS, or when no handshake could be made.
    pub async fn handshake(&self, server: &Server) -> Option<Handshake> {
        if !server.is_https() {
            return None;
        }
        let key = (
            server.host().trim_matches(['[', ']']).to_ascii_lowercase(),
            server.port(),
        );
        let latest = |st: &State| {
            st.handshake
                .as_ref()
                .filter(|(k, _)| *k == key)
                .map(|(_, h)| h.clone())
        };
        {
            let st = lock(&self.state);
            if let Some(h) = latest(&st) {
                return Some(h);
            }
            let wait = self.env.timing.probe_retry;
            if st.handshake_failed.is_some_and(|at| at.elapsed() < wait) {
                return None;
            }
        }
        if self.check_route(server).is_err() {
            return None;
        }
        // The request never goes out: the layer ends the connection first.
        let _ = self
            .handshake_http
            .head(server.endpoint("/"))
            .timeout(CONNECT_TIMEOUT * 2)
            .send()
            .await;
        self.record(server, "messages", DataCategory::Metadata, 0, 0);
        let mut st = lock(&self.state);
        let found = latest(&st);
        st.handshake_failed = found.is_none().then(Instant::now);
        found
    }

    /// Checks the connection against the policy before a request: https unless the policy
    /// allows otherwise. The post-quantum requirement is checked by [`ObserveLayer`] on the
    /// connection itself, after its TLS handshake and before the request is written to it.
    pub fn check_transport(server: &Server, policy: SecurityPolicy) -> Result<()> {
        if !server.is_https() {
            return if !policy.allow_unprotected {
                Err(Error::new(
                    ErrorKind::InsecureConnection,
                    "The server uses http://; the security policy requires https://",
                ))
            } else if policy.require_quantum_safe {
                Err(Error::new(
                    ErrorKind::InsecureConnection,
                    "The connection to the server does not use post-quantum key exchange",
                ))
            } else {
                Ok(())
            };
        }
        Ok(())
    }

    /// The way to the server under the network settings: direct or through the proxy. A setting
    /// that does not check out, or a policy that requires a proxy while none applies, forbids
    /// the connection (no silent direct connection).
    pub fn check_route(&self, server: &Server) -> Result<Route> {
        let env = |n: &str| std::env::var(n).ok();
        let creds = proxy_credentials(&self.env.net);
        self.env
            .net
            .route(
                server.host().trim_matches(['[', ']']),
                creds.as_deref(),
                &env,
            )
            .map_err(|e| {
                Error::new(
                    ErrorKind::InsecureConnection,
                    match e {
                        RouteError::ProxyRequired => {
                            "The policy requires a proxy and none is set for this server"
                        }
                        RouteError::Setting => "The proxy setting is not usable",
                    },
                )
            })
    }

    /// Sends a request and returns the answer, whatever its status. A 429 is waited out as the
    /// server says (`Retry-After`, `X-Ratelimit-Reset`) and sent again a few times; a pause the
    /// server asked for with an exhausted `X-Ratelimit-Remaining` is kept by the next request.
    pub async fn send(&self, r: Req) -> Result<Resp> {
        let mut tries = 0;
        loop {
            self.wait_for_limit().await?;
            let (req, server, bytes_out) = self.prepare(&r).await?;
            let result = read(req).await;
            self.record(
                &server,
                r.feature,
                r.category,
                bytes_out,
                result.as_ref().map_or(0, |x| x.body.len() as u64),
            );
            let resp = result?;
            if resp.remaining == Some(0) {
                self.pause_for(resp.wait_secs.unwrap_or(1));
            }
            if resp.status != 429 {
                return Ok(resp);
            }
            tries += 1;
            let wait = self.env.timing.rate_unit
                * u32::try_from(resp.wait_secs.unwrap_or(1).clamp(1, 3600)).unwrap_or(1);
            if tries > self.env.timing.rate_retries || wait > self.env.timing.rate_wait_max {
                return Err(Error::new(
                    ErrorKind::RateLimited,
                    "The server limits the rate of requests; try again later",
                ));
            }
            tokio::time::sleep(wait).await;
        }
    }

    /// Sends a request and reads its success answer as `T`.
    pub async fn fetch<T: DeserializeOwned>(&self, r: Req) -> Result<T> {
        self.send(r).await?.ok()?.parse()
    }

    fn pause_for(&self, secs: u64) {
        let until =
            Instant::now() + self.env.timing.rate_unit * u32::try_from(secs.min(3600)).unwrap_or(1);
        let mut st = lock(&self.state);
        if st.pause_until.is_none_or(|p| p < until) {
            st.pause_until = Some(until);
        }
    }

    async fn wait_for_limit(&self) -> Result<()> {
        let until = lock(&self.state).pause_until;
        let Some(until) = until else { return Ok(()) };
        let wait = until.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            lock(&self.state).pause_until = None;
            return Ok(());
        }
        if wait > self.env.timing.rate_wait_max {
            return Err(Error::new(
                ErrorKind::RateLimited,
                "The server limits the rate of requests; try again later",
            ));
        }
        tokio::time::sleep(wait).await;
        Ok(())
    }

    /// Everything [`Self::send`] does before it sends: the address, the transport policy, the
    /// network settings, the token and the headers. The builder is for a caller that streams a
    /// body or reads the answer piece by piece; it then counts the traffic itself
    /// ([`Self::record`]). Also the number of bytes the request line and body account for.
    pub(crate) async fn prepare(&self, r: &Req) -> Result<(reqwest::RequestBuilder, Server, u64)> {
        let server = self.server()?;
        let policy = self.policy();
        let token = match &r.auth {
            Auth::None => None,
            Auth::Explicit(t) => Some(t.clone()),
            Auth::Session => Some(self.session().await?.token),
        };
        Self::check_transport(&server, policy)?;
        self.check_route(&server)?;
        let mut req = self
            .http
            .request(r.method.clone(), server.api(&r.path))
            .header("Accept", "application/json")
            .timeout(r.timeout);
        if let Some(t) = &token {
            req = req.bearer_auth(t.expose());
        }
        if !r.query.is_empty() {
            req = req.query(&r.query);
        }
        let mut bytes_out = r.path.len() as u64;
        if let Some(j) = &r.json {
            bytes_out += j.to_string().len() as u64;
            req = req.json(j);
        }
        Ok((req, server, bytes_out))
    }
}

/// The credentials of a manual proxy with a login, from the secret store (`None` otherwise).
pub fn proxy_credentials(net: &NetConf) -> Option<String> {
    use whinchat_tls::netconf::{PROXY_SECRET_KEY, ProxyMode};
    if !matches!(net.proxy, ProxyMode::Manual { auth: true, .. }) {
        return None;
    }
    whinchat_protocol::secrets::Entry::open(PROXY_SECRET_KEY)
        .and_then(|e| e.get().ok().flatten())
        .map(whinchat_protocol::secrets::SecretValue::into_string)
}

fn header_u64(resp: &reqwest::Response, name: &str) -> Option<u64> {
    resp.headers()
        .get(name)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

pub(crate) async fn read(req: reqwest::RequestBuilder) -> Result<Resp> {
    let mut resp = req.send().await.map_err(net_error)?;
    let status = resp.status().as_u16();
    let token = resp
        .headers()
        .get("token")
        .and_then(|v| v.to_str().ok())
        .map(Secret::new);
    let wait_secs =
        header_u64(&resp, "retry-after").or_else(|| header_u64(&resp, "x-ratelimit-reset"));
    let remaining = header_u64(&resp, "x-ratelimit-remaining");
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(net_error)? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BODY {
            return Err(Error::new(
                ErrorKind::Service,
                "The server's answer is too large",
            ));
        }
    }
    Ok(Resp {
        status,
        body,
        token,
        wait_secs,
        remaining,
    })
}

/// A transport failure without the address or any detail that could hold an identifier.
pub(crate) fn net_error(e: reqwest::Error) -> Error {
    if let Some(r) = refused(&e) {
        let kind = match r {
            Refused::NotQuantumSafe | Refused::Unseen => ErrorKind::InsecureConnection,
            Refused::HandshakeOnly => ErrorKind::Network,
        };
        return Error::new(kind, r.to_string());
    }
    let text = if e.is_timeout() {
        "The server did not answer in time"
    } else if e.is_connect() {
        "The server could not be reached"
    } else {
        "The connection to the server failed"
    };
    Error::new(ErrorKind::Network, text)
}
