// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The state of one backend instance: the stored sign-in, the SDK client
//! built from it, the security policy checks, the traffic records and the
//! event stream's start and stop. Every operation of [`crate::ops`] starts
//! with [`Inner::ready`], which refuses a connection the policy forbids.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::{Client, ClientBuildError, reqwest};
use tokio::sync::{OnceCell, mpsc, watch};
use whinchat_protocol::{
    AccountId, AccountKind, DataCategory, Error, ErrorKind, Event, PrivacySettings, Result,
    SecurityPolicy, TrafficRecord,
};

use crate::decode::Timeline;
use crate::profile;
use crate::secret::{Secret, SecretStore, Stored};
use crate::server::Server;
use crate::tls::{self, Handshake};
use crate::verify::Verifications;

const USER_AGENT: &str = concat!("Whinchat/", env!("CARGO_PKG_VERSION"));
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const BACKLOG: usize = 256;
/// The device name other devices of the account see in their device list.
pub const DEVICE_NAME: &str = "Whinchat";

/// Waits and intervals; the tests shorten them.
#[derive(Clone, Debug)]
pub struct Timing {
    /// The `timeout` of a sync long poll.
    pub sync_timeout: Duration,
    /// First and largest wait after a failed sync.
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// How long a TLS probe is valid, and how long a failed one is not
    /// repeated.
    pub probe_ttl: Duration,
    pub probe_retry: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            sync_timeout: Duration::from_secs(30),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            probe_ttl: Duration::from_mins(5),
            probe_retry: Duration::from_secs(30),
        }
    }
}

/// What the instance depends on outside itself (replaced in tests).
pub struct Env {
    pub secrets: Arc<dyn SecretStore>,
    /// Where the profile file lives; `None` keeps the server in memory.
    pub state_dir: Option<PathBuf>,
    /// Where the SDK's encrypted stores and the staging folder live; `None`
    /// keeps everything in memory (nothing survives the process).
    pub data_dir: Option<PathBuf>,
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
}

pub struct State {
    pub server: Option<Server>,
    pub policy: SecurityPolicy,
    pub privacy: PrivacySettings,
    pub session: Option<Session>,
    /// The keyring was read.
    pub loaded: bool,
    /// The last TLS probe: when, and what it negotiated (`None`: it failed).
    pub probe: Option<(Instant, Option<Handshake>)>,
    /// The keyring refused the sign-in: it lives in memory only.
    pub memory_only: bool,
    /// The first sync of this process is done.
    pub synced: bool,
    /// The newest (time, preview) of each room, from the syncs and fetches.
    pub activity: HashMap<String, (i64, String)>,
    /// The unread count last reported per room.
    pub unread: HashMap<String, u32>,
    /// Who is typing per room, as last reported.
    pub typing: HashMap<String, std::collections::BTreeSet<String>>,
}

#[derive(Default)]
struct TrafficSink {
    tx: Option<mpsc::UnboundedSender<Event>>,
    backlog: VecDeque<TrafficRecord>,
}

/// What a probe of the TLS handshake found.
pub enum Transport {
    Known(Handshake),
    /// Not https, or the probe failed.
    Unknown,
    /// A proxy is configured: nothing was probed.
    ViaProxy,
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
    pub http: reqwest::Client,
    pub state: Mutex<State>,
    /// The SDK client, built once from the stored or the new sign-in.
    pub client: OnceCell<Client>,
    /// Serialises the first sync when no event stream runs.
    pub first_sync: tokio::sync::Mutex<()>,
    pub timeline: Mutex<Timeline>,
    pub verifications: Mutex<Verifications>,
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

/// A failure without the address, the user or any detail that could hold an
/// identifier.
pub fn map_err(e: &matrix_sdk::Error) -> Error {
    match e {
        matrix_sdk::Error::Http(h) => map_http(h),
        _ => map_kind(e.client_api_error_kind(), false),
    }
}

/// Like [`map_err`], for an error of a plain request.
pub fn map_http(e: &matrix_sdk::HttpError) -> Error {
    map_kind(
        e.client_api_error_kind(),
        matches!(e, matrix_sdk::HttpError::Reqwest(_)),
    )
}

fn map_kind(kind: Option<&matrix_sdk::ruma::api::error::ErrorKind>, network: bool) -> Error {
    use matrix_sdk::ruma::api::error::ErrorKind as K;
    match kind {
        Some(K::Forbidden | K::InvalidUsername | K::UserDeactivated) => Error::new(
            ErrorKind::PermissionDenied,
            "The server refused the request",
        ),
        Some(K::UnknownToken { .. } | K::MissingToken) => Error::new(
            ErrorKind::SessionExpired,
            "The sign-in is no longer valid; sign in again",
        ),
        Some(K::LimitExceeded { .. }) => {
            Error::new(ErrorKind::RateLimited, "The server is limiting requests")
        }
        Some(K::NotFound) => Error::new(ErrorKind::NotFound, "The server does not have it"),
        Some(K::TooLarge) => Error::new(
            ErrorKind::InvalidInput,
            "The file is too large for the server",
        ),
        Some(_) => Error::new(ErrorKind::Service, "The server reported an error"),
        None if network => Error::new(ErrorKind::Network, "The server could not be reached"),
        None => Error::new(ErrorKind::Service, "The request failed"),
    }
}

fn build_error(e: &ClientBuildError) -> Error {
    match e {
        ClientBuildError::Http(_) => {
            Error::new(ErrorKind::Network, "The server could not be reached")
        }
        _ => Error::new(ErrorKind::Service, "The Matrix client could not be set up"),
    }
}

impl Inner {
    pub fn new(profile: &str, env: Env, server: Option<Server>) -> Result<Self> {
        let mut b = reqwest::Client::builder()
            .tls_version_min(reqwest::tls::Version::TLS_1_2)
            .connect_timeout(CONNECT_TIMEOUT)
            // A redirect could carry the token to another host.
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
                // Until the interface says otherwise: the restrictive settings.
                policy: SecurityPolicy::default(),
                privacy: PrivacySettings {
                    read_receipts: false,
                    typing_indicator: false,
                    disabled_features: ["presence".to_string()].into(),
                },
                session: None,
                loaded: false,
                probe: None,
                memory_only: false,
                synced: false,
                activity: HashMap::new(),
                unread: HashMap::new(),
                typing: HashMap::new(),
            }),
            client: OnceCell::new(),
            first_sync: tokio::sync::Mutex::new(()),
            timeline: Mutex::new(Timeline::new()),
            verifications: Mutex::new(Verifications::default()),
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

    pub fn privacy(&self) -> PrivacySettings {
        lock(&self.state).privacy.clone()
    }

    /// The SDK's store of this profile, when the sign-in can be kept (a
    /// keyring and a data directory); else the store is in memory.
    fn store_dir(&self) -> Option<PathBuf> {
        let data = self.env.data_dir.as_deref()?;
        self.env
            .secrets
            .is_keyring()
            .then(|| profile::store_dir(data, &self.profile))
    }

    /// Reads the stored sign-in once and builds the client from it.
    async fn load(&self) -> Result<()> {
        if lock(&self.state).loaded {
            return Ok(());
        }
        let store = self.env.secrets.clone();
        let json = tokio::task::spawn_blocking(move || store.get())
            .await
            .map_err(|_| Error::new(ErrorKind::Service, "The keyring could not be read"))?
            .map_err(|_| Error::new(ErrorKind::Service, "The keyring could not be read"))?;
        let here = lock(&self.state)
            .server
            .as_ref()
            .map(|s| s.as_str().to_string());
        // A token stored for another server is never used on this one.
        let stored = json
            .and_then(|j| serde_json::from_str::<Stored>(&j).ok())
            .filter(|s| here.as_deref() == Some(s.server.as_str()));
        if let Some(s) = stored
            && let Ok(session) = serde_json::from_str::<MatrixSession>(s.session.expose())
        {
            let server = self.server()?;
            let client = self.build_client(&server, Some(&s.passphrase)).await?;
            client
                .restore_session(session)
                .await
                .map_err(|e| map_err(&e))?;
            let _ = self.client.set(client);
            lock(&self.state).session = Some(Session {
                user: s.user,
                display_name: s.display_name,
                kind: if s.work {
                    AccountKind::Work
                } else {
                    AccountKind::Personal
                },
            });
        }
        lock(&self.state).loaded = true;
        Ok(())
    }

    /// Builds the SDK client for `server`: our own HTTP client (rustls, TLS
    /// 1.2 at least, no redirects), no `.well-known` lookup (the address is
    /// the homeserver's), and the encrypted sqlite store when it can be kept.
    pub async fn build_client(
        &self,
        server: &Server,
        passphrase: Option<&Secret>,
    ) -> Result<Client> {
        let mut b = Client::builder()
            .homeserver_url(server.as_str())
            .http_client(self.http.clone())
            .disable_well_known_lookup(true);
        if let (Some(dir), Some(pass)) = (self.store_dir(), passphrase) {
            create_private_dir(&dir)
                .map_err(|_| Error::new(ErrorKind::Service, "The store could not be created"))?;
            b = b.sqlite_store(dir, Some(pass.expose()));
        }
        b.build().await.map_err(|e| build_error(&e))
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
    pub async fn session_for(&self, account: &AccountId) -> Result<Session> {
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

    /// The client of the account, after the security policy allowed the
    /// connection. Every operation starts here.
    pub async fn ready(&self, account: &AccountId) -> Result<(Client, Session)> {
        let session = self.session_for(account).await?;
        let server = self.server()?;
        self.check_transport(&server, self.policy()).await?;
        let client = self
            .client
            .get()
            .cloned()
            .ok_or_else(|| Error::new(ErrorKind::NotSignedIn, "No account is signed in"))?;
        Ok((client, session))
    }

    /// Like [`Self::ready`], and the SDK has synced at least once, so the
    /// rooms the operation refers to exist.
    pub async fn ready_rooms(self: &Arc<Self>, account: &AccountId) -> Result<(Client, Session)> {
        let (client, session) = self.ready(account).await?;
        self.ensure_synced(&client, &session.user).await?;
        Ok((client, session))
    }

    /// Keeps a new sign-in: the keyring first, memory when it refuses.
    pub async fn store_sign_in(
        &self,
        server: &Server,
        user: &str,
        display_name: &str,
        kind: AccountKind,
        session: &MatrixSession,
        passphrase: &Secret,
    ) -> Result<()> {
        let stored =
            Stored {
                server: server.as_str().to_string(),
                user: user.to_string(),
                display_name: display_name.to_string(),
                work: kind == AccountKind::Work,
                session: Secret::new(serde_json::to_string(session).map_err(|_| {
                    Error::new(ErrorKind::Service, "The sign-in could not be stored")
                })?),
                passphrase: passphrase.clone(),
            };
        let json = serde_json::to_string(&stored)
            .map_err(|_| Error::new(ErrorKind::Service, "The sign-in could not be stored"))?;
        let store = self.env.secrets.clone();
        let kept = tokio::task::spawn_blocking(move || store.set(&json))
            .await
            .is_ok_and(|r| r.is_ok());
        let mut st = lock(&self.state);
        st.memory_only = !kept;
        st.session = Some(Session {
            user: user.to_string(),
            display_name: display_name.to_string(),
            kind,
        });
        st.loaded = true;
        drop(st);
        if let Some(dir) = &self.env.state_dir {
            let _ = profile::write(dir, &self.profile, server);
        }
        Ok(())
    }

    /// Forgets the sign-in: the keyring entry, the profile file, the store.
    pub async fn forget(&self) {
        let store = self.env.secrets.clone();
        let _ = tokio::task::spawn_blocking(move || store.delete()).await;
        if let Some(dir) = &self.env.state_dir {
            profile::remove_file(dir, &self.profile);
        }
        if let Some(data) = &self.env.data_dir {
            profile::remove_store(data, &self.profile);
        }
        let mut st = lock(&self.state);
        st.session = None;
        st.synced = false;
        st.activity.clear();
        st.unread.clear();
        st.typing.clear();
    }

    /// Hands a traffic record to the event stream, or keeps it until one starts.
    pub fn record(&self, feature: &str, category: DataCategory, bytes_out: u64, bytes_in: u64) {
        let Ok(server) = self.server() else {
            return;
        };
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

    /// Whether an event stream runs.
    pub fn streaming(&self) -> bool {
        lock(&self.stream).is_some()
    }

    /// Ends the event stream, if one runs.
    pub fn stop_stream(&self) {
        if let Some((_, s)) = lock(&self.stream).take() {
            let _ = s.send(true);
        }
        lock(&self.traffic).tx = None;
    }

    /// Ends the stream of `generation`, unless a newer one replaced it.
    pub fn stop_stream_of(&self, generation: u64) {
        let mut cur = lock(&self.stream);
        if cur.as_ref().is_some_and(|(g, _)| *g == generation)
            && let Some((_, s)) = cur.take()
        {
            let _ = s.send(true);
            lock(&self.traffic).tx = None;
        }
    }

    /// Whether the system proxy settings send requests to `server` through
    /// a proxy; the probe never connects around a proxy.
    fn proxy_applies(&self, server: &Server) -> bool {
        !self.env.direct && tls::proxy_applies(&|k| std::env::var(k).ok(), &server.host())
    }

    /// What the TLS handshake with the server negotiates: probed on a
    /// connection of its own, kept for `probe_ttl`; a failed probe is not
    /// repeated for `probe_retry`. Never probes through or around a proxy.
    pub async fn transport(&self, server: &Server) -> Transport {
        if !server.is_https() {
            return Transport::Unknown;
        }
        if self.proxy_applies(server) {
            return Transport::ViaProxy;
        }
        let cached = lock(&self.state).probe.clone();
        if let Some((at, hs)) = cached {
            let t = &self.env.timing;
            let ttl = if hs.is_some() {
                t.probe_ttl
            } else {
                t.probe_retry
            };
            if at.elapsed() < ttl {
                return hs.map_or(Transport::Unknown, Transport::Known);
            }
        }
        let host = server.host().trim_matches(['[', ']']).to_string();
        let hs = tls::probe(&host, server.port(), &self.env.extra_roots)
            .await
            .ok();
        lock(&self.state).probe = Some((Instant::now(), hs.clone()));
        self.record("messages", DataCategory::Metadata, 0, 0);
        hs.map_or(Transport::Unknown, Transport::Known)
    }

    /// Checks the connection against the policy. `http://` needs
    /// `allow_unprotected`; the post-quantum requirement is checked against
    /// [`Self::transport`], a probe of the same host at most `probe_ttl` old
    /// (the SDK's own connections hand out no TLS session to read).
    pub async fn check_transport(&self, server: &Server, policy: SecurityPolicy) -> Result<()> {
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
        if !policy.require_quantum_safe {
            return Ok(());
        }
        let why = match self.transport(server).await {
            Transport::Known(h) if h.post_quantum() => return Ok(()),
            Transport::Known(_) => {
                "The connection to the server does not use post-quantum key exchange"
            }
            Transport::ViaProxy => {
                "A proxy is configured; post-quantum key exchange cannot be checked through it"
            }
            Transport::Unknown => {
                "The key exchange with the server could not be checked; try again later"
            }
        };
        Err(Error::new(ErrorKind::InsecureConnection, why))
    }
}

/// Creates `dir` (and parents) readable by the owner only.
fn create_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

impl Inner {
    /// Hands an event to the running event stream, if any.
    pub fn emit(&self, e: Event) {
        if let Some(tx) = &lock(&self.traffic).tx {
            let _ = tx.send(e);
        }
    }
}
