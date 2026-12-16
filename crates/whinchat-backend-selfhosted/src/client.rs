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
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::Method;
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use whinchat_protocol::{
    AccountKind, DataCategory, Error, ErrorKind, Event, PrivacySettings, Result, SecurityPolicy,
    TrafficRecord,
};

use crate::secret::{Secret, SecretStore, Stored};
use crate::server::Server;
use crate::tls::{self, Handshake};

const USER_AGENT: &str = concat!("Whinchat/", env!("CARGO_PKG_VERSION"));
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
    /// The negotiated TLS parameters, once probed (`probed`); `None` when
    /// the probe failed.
    pub transport: Option<Handshake>,
    pub probed: bool,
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
}

impl Req {
    fn new(method: Method, path: &str, feature: &'static str, category: DataCategory) -> Self {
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
        429 => ErrorKind::RateLimited,
        400 | 405 | 412 | 413 | 422 => ErrorKind::InvalidInput,
        500..=599 => ErrorKind::Network,
        _ => ErrorKind::Service,
    };
    Error::new(
        kind,
        format!("The server answered with HTTP status {status}"),
    )
}

pub struct Inner {
    pub profile: String,
    pub env: Env,
    http: reqwest::Client,
    pub state: Mutex<State>,
    traffic: Mutex<TrafficSink>,
    /// The running event stream's stop switch.
    stream_stop: Mutex<Option<watch::Sender<bool>>>,
    pub pending: Mutex<std::collections::HashMap<u64, crate::login::Pending>>,
    pub next_prompt: std::sync::atomic::AtomicU64,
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
        let mut b = reqwest::Client::builder()
            .tls_version_min(reqwest::tls::Version::TLS_1_2)
            .connect_timeout(CONNECT_TIMEOUT)
            // A redirect could carry the password to another host.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(USER_AGENT);
        if env.direct {
            b = b.no_proxy();
        }
        for der in &env.extra_roots {
            let cert = reqwest::Certificate::from_der(der).map_err(|_| {
                Error::new(ErrorKind::InvalidInput, "A root certificate is invalid")
            })?;
            b = b.add_root_certificate(cert);
        }
        let http = b
            .build()
            .map_err(|_| Error::new(ErrorKind::Service, "The HTTP client could not be set up"))?;
        Ok(Self {
            profile: profile.to_string(),
            env,
            http,
            state: Mutex::new(State {
                server,
                policy: SecurityPolicy::default(),
                privacy: PrivacySettings::default(),
                session: None,
                loaded: false,
                transport: None,
                probed: false,
            }),
            traffic: Mutex::new(TrafficSink::default()),
            stream_stop: Mutex::new(None),
            pending: Mutex::new(std::collections::HashMap::new()),
            next_prompt: std::sync::atomic::AtomicU64::new(1),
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
    fn record(&self, server: &Server, r: &Req, bytes_out: u64, bytes_in: u64) {
        let rec = TrafficRecord {
            time_ms: now_ms(),
            host: server.host(),
            feature: r.feature.to_string(),
            category: r.category,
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

    /// Starts a new event stream: the old one stops, the backlog of traffic
    /// records goes to the new one. Returns the sender and the stop switch.
    pub fn start_stream(
        &self,
    ) -> (
        mpsc::UnboundedSender<Event>,
        mpsc::UnboundedReceiver<Event>,
        watch::Receiver<bool>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = watch::channel(false);
        if let Some(old) = lock(&self.stream_stop).replace(stop_tx) {
            let _ = old.send(true);
        }
        let mut sink = lock(&self.traffic);
        for rec in sink.backlog.drain(..) {
            let _ = tx.send(Event::Traffic(rec));
        }
        sink.tx = Some(tx.clone());
        (tx, rx, stop_rx)
    }

    /// Ends the event stream, if one runs.
    pub fn stop_stream(&self) {
        if let Some(s) = lock(&self.stream_stop).take() {
            let _ = s.send(true);
        }
        lock(&self.traffic).tx = None;
    }

    /// Checks the connection against the policy, probing the TLS handshake
    /// once per instance.
    async fn check_transport(
        &self,
        server: &Server,
        policy: SecurityPolicy,
        r: &Req,
    ) -> Result<()> {
        if !server.is_https() {
            return if policy.allow_unprotected {
                Ok(())
            } else {
                Err(Error::new(
                    ErrorKind::InsecureConnection,
                    "The server uses http://; the security policy requires https://",
                ))
            };
        }
        let (probed, cached) = {
            let st = lock(&self.state);
            (st.probed, st.transport.clone())
        };
        let hs = if probed {
            cached
        } else {
            let host = server.host().trim_matches(['[', ']']).to_string();
            let (port, roots) = (server.port(), self.env.extra_roots.clone());
            let hs = tokio::task::spawn_blocking(move || tls::probe(&host, port, &roots))
                .await
                .ok()
                .and_then(std::result::Result::ok);
            {
                let mut st = lock(&self.state);
                st.transport.clone_from(&hs);
                st.probed = true;
            }
            self.record(server, r, 0, 0);
            hs
        };
        if policy.require_quantum_safe && !hs.as_ref().is_some_and(Handshake::post_quantum) {
            return Err(Error::new(
                ErrorKind::InsecureConnection,
                "The connection to the server does not use post-quantum key exchange",
            ));
        }
        Ok(())
    }

    /// Sends a request and returns the answer, whatever its status.
    pub async fn send(&self, r: Req) -> Result<Resp> {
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
        self.check_transport(&server, policy, &r).await?;

        let mut req = self
            .http
            .request(r.method.clone(), &url)
            .header("OCS-APIRequest", "true")
            .header("Accept", "application/json")
            .timeout(r.timeout);
        if let Some((user, pw)) = &creds {
            req = req.basic_auth(user, Some(pw.expose()));
        }
        if !r.query.is_empty() {
            req = req.query(&r.query);
        }
        let mut bytes_out = r.path.len() as u64;
        if let Some(j) = &r.json {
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
        let result = read(req).await;
        self.record(
            &server,
            &r,
            bytes_out,
            result.as_ref().map_or(0, |x| x.body.len() as u64),
        );
        result
    }
}

async fn read(req: reqwest::RequestBuilder) -> Result<Resp> {
    let mut resp = req.send().await.map_err(net_error)?;
    let status = resp.status().as_u16();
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
    Ok(Resp { status, body })
}

/// A transport failure without the address or any detail that could hold
/// an identifier.
fn net_error(e: reqwest::Error) -> Error {
    let text = if e.is_timeout() {
        "The server did not answer in time"
    } else if e.is_connect() {
        "The server could not be reached"
    } else {
        "The connection to the server failed"
    };
    Error::new(ErrorKind::Network, text)
}
