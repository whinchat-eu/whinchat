// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The state of one backend instance and its HTTP requests: every request
//! goes through [`Inner::send`], which enforces the security policy,
//! authenticates, records the traffic and maps failures to error kinds
//! without leaking secrets.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::Method;
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use whinchat_protocol::{
    AccountKind, DataCategory, Error, ErrorKind, Event, PrivacySettings, Result, SecurityPolicy,
    TrafficRecord,
};
use whinchat_tls::Handshake;

use crate::observe::{ObserveLayer, Refused, refused};
use crate::secret::{Secret, SecretStore, Stored};
use crate::server::Server;

/// The program's name without its version: the server needs no version to tell it apart.
const USER_AGENT: &str = "Whinchat";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// The largest answer body read; Talk's pages are far below it.
const MAX_BODY: usize = 16 << 20;
const BACKLOG: usize = 256;

/// Waits and intervals; the tests shorten them.
#[derive(Clone, Debug)]
pub struct Timing {
    /// Between polls of the login flow.
    pub login_poll: Duration,
    /// How long the login flow stays valid (the server's is 20 minutes).
    pub login_ttl: Duration,
    /// Between two refreshes of the room list.
    pub refresh: Duration,
    /// First and largest wait after a failed connection.
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// The `timeout` of a chat long poll, in seconds.
    pub long_poll_secs: u32,
    /// A long poll that returns sooner than this waits for the rest.
    pub min_cycle: Duration,
    /// How long a failed handshake-only connection ([`Inner::handshake`]) is
    /// not repeated.
    pub probe_retry: Duration,
    /// How long a call waits for the other side to join before it gives up.
    pub call_ring: Duration,
    /// Failed pulls of the call signaling in a row before the call ends.
    pub call_pull_fails: u32,
    /// The `timeout` of a pull of the call signaling the server is asked for, in seconds.
    pub call_wait: Duration,
    /// How often a missing offer of a participant is asked for again (signaling server).
    pub call_retry: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            login_poll: Duration::from_secs(2),
            login_ttl: Duration::from_mins(20),
            refresh: Duration::from_secs(20),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            long_poll_secs: 30,
            min_cycle: Duration::from_millis(250),
            probe_retry: Duration::from_secs(30),
            call_ring: Duration::from_secs(90),
            call_pull_fails: 8,
            call_wait: Duration::from_secs(40),
            call_retry: Duration::from_secs(10),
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
    /// Ignore the system proxy settings.
    pub direct: bool,
    pub timing: Timing,
}

/// The signed-in account of this instance.
#[derive(Clone)]
pub struct Session {
    pub user: String,
    pub display_name: String,
    pub kind: AccountKind,
    pub password: Secret,
}

pub struct State {
    pub server: Option<Server>,
    pub policy: SecurityPolicy,
    pub privacy: PrivacySettings,
    pub session: Option<Session>,
    /// The keyring was read.
    pub loaded: bool,
    /// What the latest real connection negotiated, and with which host and
    /// port.
    pub handshake: Option<((String, u16), Handshake)>,
    /// When a handshake-only connection last failed.
    pub handshake_failed: Option<Instant>,
    /// The keyring refused the sign-in: it lives in memory only.
    pub memory_only: bool,
    /// What the server's capabilities say Talk can do (see
    /// [`crate::actions`]); `None` until asked.
    pub talk: Option<(Instant, crate::actions::TalkCaps)>,
    /// When asking for the capabilities last failed.
    pub talk_failed: Option<Instant>,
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
    /// A user that is not stored yet (the sign-in's last step).
    Explicit(String, Secret),
}

/// One request.
pub struct Req {
    method: Method,
    path: String,
    /// Absolute address; must lie on the server's origin.
    url: Option<String>,
    query: Vec<(&'static str, String)>,
    json: Option<Value>,
    form: Vec<(&'static str, String)>,
    pub feature: &'static str,
    pub category: DataCategory,
    auth: Auth,
    timeout: Duration,
    /// Request headers beyond the standard ones (the calendar's `Depth`, `If-Match`).
    headers: Vec<(&'static str, String)>,
    /// A raw body with its content type (`WebDAV` XML, iCalendar).
    raw: Option<(Vec<u8>, &'static str)>,
    /// An `Accept` other than JSON.
    accept: Option<&'static str>,
    /// Send the cookies the server set when the conversation was joined (the call API keeps the
    /// session of the conversation in one).
    cookies: bool,
}

impl Req {
    pub(crate) fn new(
        method: Method,
        path: &str,
        feature: &'static str,
        category: DataCategory,
    ) -> Self {
        Self {
            method,
            path: path.to_string(),
            url: None,
            query: Vec::new(),
            json: None,
            form: Vec::new(),
            feature,
            category,
            auth: Auth::Session,
            timeout: REQUEST_TIMEOUT,
            headers: Vec::new(),
            raw: None,
            accept: None,
            cookies: false,
        }
    }
    /// Sends the session cookies of the conversation along.
    pub fn with_cookies(mut self) -> Self {
        self.cookies = true;
        self
    }
    /// A `WebDAV` method (`PROPFIND`, `REPORT`, ...).
    pub fn dav(
        method: &'static str,
        path: &str,
        feature: &'static str,
        category: DataCategory,
    ) -> Self {
        let m = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
        Self::new(m, path, feature, category)
    }
    pub fn header(mut self, name: &'static str, value: impl ToString) -> Self {
        self.headers.push((name, value.to_string()));
        self
    }
    pub fn raw_body(mut self, body: Vec<u8>, content_type: &'static str) -> Self {
        self.raw = Some((body, content_type));
        self
    }
    pub fn accept(mut self, value: &'static str) -> Self {
        self.accept = Some(value);
        self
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
    pub fn form(mut self, k: &'static str, v: impl ToString) -> Self {
        self.form.push((k, v.to_string()));
        self
    }
    pub fn at_url(mut self, url: &str) -> Self {
        self.url = Some(url.to_string());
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
    /// The `ETag` header, quotes as the server sent them.
    pub etag: Option<String>,
    /// The `name=value` pairs of the `Set-Cookie` headers (attributes dropped).
    pub set_cookies: Vec<String>,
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
}

/// An error kind for an HTTP status; the text only names the status (the
/// body and address can hold identifiers).
pub fn status_error(status: u16) -> Error {
    let kind = match status {
        401 => ErrorKind::SessionExpired,
        403 => ErrorKind::PermissionDenied,
        404 => ErrorKind::NotFound,
        409 => ErrorKind::Conflict,
        429 => ErrorKind::RateLimited,
        400 | 405 | 412 | 413 | 422 => ErrorKind::InvalidInput,
        // 507: the account or the server has no room left; waiting does not help.
        507 => ErrorKind::Service,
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
    pub pending: Mutex<std::collections::HashMap<u64, crate::login::Pending>>,
    pub next_prompt: std::sync::atomic::AtomicU64,
    /// The calendar home found by discovery (path on the server).
    pub calendar_home: Mutex<Option<String>>,
    /// Calls (see [`crate::calls`]).
    pub calls: Mutex<crate::calls::Calls>,
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now_ms() -> i64 {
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
            talk: None,
            talk_failed: None,
        }));
        // (reqwest builds its TLS from the process default: ours, which
        // reports each handshake to the layer. Without it nothing is seen
        // and a policy that needs the key exchange refuses.)
        whinchat_tls::install_default();
        let client = |layer: ObserveLayer| -> Result<reqwest::Client> {
            let mut b = reqwest::Client::builder()
                // No automatic decompression, whichever crate of the build turns
                // reqwest's `gzip` feature on: answers are read as sent.
                .no_gzip()
                .tls_version_min(reqwest::tls::Version::TLS_1_2)
                .connect_timeout(CONNECT_TIMEOUT)
                // A redirect could carry the password to another host.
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
            pending: Mutex::new(std::collections::HashMap::new()),
            next_prompt: std::sync::atomic::AtomicU64::new(1),
            calendar_home: Mutex::new(None),
            calls: Mutex::new(crate::calls::Calls::default()),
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
            // A password stored for another server is never used on this one.
            let here = st.server.as_ref().map(|s| s.as_str().to_string());
            if st.session.is_none()
                && let Some(s) = json
                    .and_then(|j| serde_json::from_str::<Stored>(&j).ok())
                    .filter(|s| here.as_deref() == Some(s.server.as_str()))
            {
                st.session = Some(Session {
                    user: s.user,
                    display_name: s.display_name,
                    kind: if s.work {
                        AccountKind::Work
                    } else {
                        AccountKind::Personal
                    },
                    password: s.app_password,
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
        if s.user == account.0 {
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
        self.record_host(&server.host(), feature, category, bytes_out, bytes_in);
    }

    /// Like [`Self::record`], for a connection to a host the server announced (the signaling
    /// server).
    pub(crate) fn record_host(
        &self,
        host: &str,
        feature: &str,
        category: DataCategory,
        bytes_out: u64,
        bytes_in: u64,
    ) {
        let rec = TrafficRecord {
            time_ms: now_ms(),
            host: host.to_string(),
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

    /// Hands an event to the running event stream; `false` when none runs (the event is lost: a
    /// call event that nobody can see is of no use later).
    pub fn emit(&self, event: Event) -> bool {
        lock(&self.traffic)
            .tx
            .as_ref()
            .is_some_and(|tx| tx.send(event).is_ok())
    }

    /// Starts a new event stream: the old one stops, the backlog of traffic
    /// records goes to the new one.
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

    /// Ends the stream of `generation`, unless a newer one replaced it
    /// meanwhile (that one is not touched).
    pub fn stop_stream_of(&self, generation: u64) {
        let mut cur = lock(&self.stream);
        if cur.as_ref().is_some_and(|(g, _)| *g == generation)
            && let Some((_, s)) = cur.take()
        {
            let _ = s.send(true);
            lock(&self.traffic).tx = None;
        }
    }

    /// What the latest connection to `server` negotiated. Without one yet
    /// (no request has gone there), a connection is made that ends once its
    /// TLS handshake is done, through the same connector (proxy settings,
    /// trust store and policy included) and before any request is written;
    /// its result is kept like a real connection's. A failed attempt is not
    /// repeated for `probe_retry`. `None` for a server without TLS, or when
    /// no handshake could be made.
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

    /// Checks the connection against the policy before a request: https
    /// unless the policy allows otherwise. The post-quantum requirement is
    /// checked by [`ObserveLayer`] on the connection itself, after its TLS
    /// handshake and before the request is written to it.
    fn check_transport(server: &Server, policy: SecurityPolicy) -> Result<()> {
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

    /// Sends a request and returns the answer, whatever its status.
    pub async fn send(&self, r: Req) -> Result<Resp> {
        let (req, server, bytes_out) = self.prepare(&r).await?;
        let result = read(req).await;
        self.record(
            &server,
            r.feature,
            r.category,
            bytes_out,
            result.as_ref().map_or(0, |x| x.body.len() as u64),
        );
        result
    }

    /// Everything [`Self::send`] does before it sends: the address (on the
    /// server's origin), the transport policy, the credentials and the
    /// headers. The request builder is for a caller that streams a body or
    /// reads the answer piece by piece; it then counts the traffic itself
    /// ([`Self::record`]). Also the number of bytes the request line and
    /// body of `r` account for.
    pub(crate) async fn prepare(&self, r: &Req) -> Result<(reqwest::RequestBuilder, Server, u64)> {
        let server = self.server()?;
        let policy = self.policy();
        let creds = match &r.auth {
            Auth::None => None,
            Auth::Explicit(u, p) => Some((u.clone(), p.clone())),
            Auth::Session => {
                let s = self.session().await?;
                Some((s.user, s.password))
            }
        };
        let url = match &r.url {
            Some(u) => {
                let parsed = url::Url::parse(u).map_err(|_| {
                    Error::new(ErrorKind::Service, "The server sent an invalid address")
                })?;
                if !server.same_origin(&parsed) {
                    return Err(Error::new(
                        ErrorKind::Service,
                        "The server pointed to another address; not followed",
                    ));
                }
                u.clone()
            }
            None => server.endpoint(&r.path),
        };
        Self::check_transport(&server, policy)?;

        let mut req = self
            .http
            .request(r.method.clone(), &url)
            .header("OCS-APIRequest", "true")
            .header("Accept", r.accept.unwrap_or("application/json"))
            .timeout(r.timeout);
        for (k, v) in &r.headers {
            req = req.header(*k, v);
        }
        if r.cookies
            && let Some(c) = lock(&self.calls).cookie_header()
        {
            req = req.header("Cookie", c);
        }
        if let Some((user, pw)) = &creds {
            req = req.basic_auth(user, Some(pw.expose()));
        }
        if !r.query.is_empty() {
            req = req.query(&r.query);
        }
        let mut bytes_out = r.path.len() as u64;
        if let Some((body, ct)) = &r.raw {
            bytes_out += body.len() as u64;
            req = req.header("Content-Type", *ct).body(body.clone());
        } else if let Some(j) = &r.json {
            bytes_out += j.to_string().len() as u64;
            req = req.json(j);
        } else if !r.form.is_empty() {
            bytes_out += r
                .form
                .iter()
                .map(|(k, v)| (k.len() + v.len() + 2) as u64)
                .sum::<u64>();
            req = req.form(&r.form);
        }
        Ok((req, server, bytes_out))
    }
}

async fn read(req: reqwest::RequestBuilder) -> Result<Resp> {
    let mut resp = req.send().await.map_err(net_error)?;
    let status = resp.status().as_u16();
    let etag = resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let set_cookies = resp
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| v.split(';').next())
        .map(|v| v.trim().to_string())
        .filter(|v| v.contains('='))
        .take(16)
        .collect();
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
        etag,
        set_cookies,
    })
}

/// A transport failure without the address or any detail that could hold
/// an identifier.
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
