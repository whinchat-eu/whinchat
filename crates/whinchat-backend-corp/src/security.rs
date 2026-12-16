// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the connections of an account are allowed to be, and what they
//! actually are.
//!
//! A [`Guard`] holds the inputs of one account's network layer: the data
//! sheet, the person's [`SecurityPolicy`] and [`PrivacySettings`], the
//! traffic log and a short-lived cache of TLS handshakes. The net layer
//! ([`crate::net::GuardLayer`], the WebSocket connect) asks it before every
//! new connection; the backend asks it for [`SecurityInfo`].
//!
//! # Where the TLS facts come from
//!
//! The crate's TLS is the system's OpenSSL through native-tls (reqwest and
//! tokio-tungstenite), which hides the session of a connection. So the
//! version and the key-exchange group are read by [`crate::tls::probe_at`]:
//! one handshake of its own per host (no request data goes over it), made
//! with the same minimum version, trust store and defaults as the real
//! connections, and cached for [`PROBE_TTL`]. Its result is what the
//! backend reports, and what `require_quantum_safe` is checked against
//! before the real connection is opened.
//!
//! What that does not prove: the probe is a handshake of its own, not the
//! real connection's. It resolves the host itself (the real connection may
//! be given another address by DNS), asks without ALPN, and goes straight
//! to the host. Behind a proxy (`HTTPS_PROXY`, `ALL_PROXY`) the real
//! connection is a tunnel or an intercepted one, and the probe says nothing
//! about it: then the key exchange is reported as unknown and
//! `require_quantum_safe` refuses, instead of vouching for a connection that
//! was not looked at. A proxy set only in the system's settings (not the
//! environment) is not seen. shortcut: pinning the real connector to the
//! hybrid group needs a TLS connector of our own under reqwest, which
//! native-tls does not allow; move to one if the probe's gaps matter.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::watch;

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    DataCategory, DataSheet, EndToEndInfo, ErrorKind, PrivacySettings, SecurityInfo,
    SecurityPolicy, TrafficRecord, TransportInfo, Verification,
};

use crate::datasheet::{self, flow_of};
use crate::instance::Scoped;
use crate::tls::{self, Handshake};
use crate::traffic::TrafficLog;

/// How long a handshake result is reused.
pub const PROBE_TTL: Duration = Duration::from_secs(300);
/// How long a failed probe is remembered (so a down host isn't probed per
/// request).
const FAILED_TTL: Duration = Duration::from_secs(30);

/// Why a connection was refused. Names the host at most, never an address
/// with a path or query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// No TLS, and the policy does not allow that.
    Unprotected(String),
    /// The policy asks for a post-quantum key exchange and the host does
    /// not negotiate one.
    NotQuantumSafe(String),
    /// The policy asks for a post-quantum key exchange and it could not be
    /// found out.
    KeyExchangeUnknown(String),
    /// The host is not in the data sheet.
    NotInSheet(String),
    /// The feature the host belongs to is switched off.
    FeatureOff(String, String),
    /// The connection target could not be read, so it can't be checked.
    Unreadable,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unprotected(h) => write!(f, "Refused an unprotected connection to {h}"),
            Self::NotQuantumSafe(h) => {
                write!(f, "Refused {h}: its key exchange is not post-quantum")
            }
            Self::KeyExchangeUnknown(h) => {
                write!(f, "Refused {h}: its key exchange could not be checked")
            }
            Self::NotInSheet(h) => write!(f, "Refused {h}: not a host of the data sheet"),
            Self::FeatureOff(h, k) => write!(f, "Refused {h}: the feature {k} is switched off"),
            Self::Unreadable => f.write_str("Refused a connection to an unreadable address"),
        }
    }
}

impl std::error::Error for Refusal {}

impl Refusal {
    /// What an interface is told.
    #[must_use]
    pub fn error_kind(&self) -> ErrorKind {
        match self {
            Self::Unprotected(_) | Self::NotQuantumSafe(_) | Self::KeyExchangeUnknown(_) => {
                ErrorKind::InsecureConnection
            }
            Self::FeatureOff(..) => ErrorKind::PermissionDenied,
            Self::NotInSheet(_) | Self::Unreadable => ErrorKind::Service,
        }
    }
}

type Probed = (Instant, Result<Handshake, String>);

/// Held while a host is probed.
type ProbeTurn = Arc<tokio::sync::Mutex<()>>;

struct Shared {
    sheet: DataSheet,
    /// Refuse hosts that are not in the sheet. Always on, except for the
    /// process-wide guard of test builds (whose tests talk to made-up
    /// hosts that a local server answers).
    enforce_sheet: bool,
    policy: RwLock<SecurityPolicy>,
    privacy: RwLock<PrivacySettings>,
    /// Counts the changes of the policy and the privacy settings: a shared
    /// client is built again when it moved, because a kept connection was
    /// checked under the old rules and is not asked again.
    generation: AtomicU64,
    /// Counts the changes that a push socket that is up must see to
    /// reconnect: a new policy, or presence switched on or off.
    socket_rules: watch::Sender<u64>,
    traffic: TrafficLog,
    probes: Mutex<HashMap<(String, u16), Probed>>,
    /// One probe per host at a time: connections that open together ask
    /// once, the others wait for its answer.
    probing: Mutex<HashMap<(String, u16), ProbeTurn>>,
    /// A test's say on whether a proxy is in use (the environment decides
    /// otherwise, in the builds that are not tests).
    #[cfg(test)]
    proxied: std::sync::atomic::AtomicBool,
    /// The host of the push socket last connected to.
    socket_host: Mutex<Option<(String, u16)>>,
    /// Certificates a test trusts for its local server's handshakes.
    #[cfg(test)]
    roots: Mutex<Vec<openssl::x509::X509>>,
}

/// The network rules and records of one account. A clone shares them.
#[derive(Clone)]
pub struct Guard(Arc<Shared>);

/// The guard of each instance. Test builds talk to made-up hosts that a
/// local server answers, so they don't enforce the sheet here and start with
/// everything allowed; the tests of this module do enforce, on guards of
/// their own.
static GUARD: Scoped<Guard> =
    Scoped::new(|| instance_guard(!cfg!(any(test, feature = "test-support"))));

/// The guard of a new instance. A real one (`enforce`) starts with the
/// restrictive privacy settings of [`until_told`]: the person's choices come
/// with `set_privacy` and are not known before, so nothing they may have
/// switched off goes out in the meantime.
fn instance_guard(enforce: bool) -> Guard {
    let guard = Guard::with_enforcement(datasheet::corp_sheet(), TrafficLog::new(), enforce);
    if enforce {
        *guard
            .0
            .privacy
            .write()
            .unwrap_or_else(PoisonError::into_inner) = until_told();
    }
    guard
}

/// The privacy settings of an instance whose person has not been heard yet:
/// no read receipts, no typing indicators, and the features that send
/// content to a service the chat provider does not run (link previews, GIFs,
/// external pictures) off. Presence stays on, as signing in shows it too.
fn until_told() -> PrivacySettings {
    PrivacySettings {
        read_receipts: false,
        typing_indicator: false,
        disabled_features: [
            feature::LINK_PREVIEWS,
            feature::GIFS,
            feature::EXTERNAL_IMAGES,
        ]
        .map(String::from)
        .into(),
    }
}

impl Guard {
    /// A guard for `sheet`, logging to `traffic`, with the default policy
    /// (TLS only) and privacy settings (everything on).
    #[must_use]
    pub fn new(sheet: DataSheet, traffic: TrafficLog) -> Self {
        Self::with_enforcement(sheet, traffic, true)
    }

    fn with_enforcement(sheet: DataSheet, traffic: TrafficLog, enforce_sheet: bool) -> Self {
        Self(Arc::new(Shared {
            sheet,
            enforce_sheet,
            policy: RwLock::new(SecurityPolicy::default()),
            privacy: RwLock::new(PrivacySettings::default()),
            generation: AtomicU64::new(0),
            socket_rules: watch::channel(0).0,
            traffic,
            probes: Mutex::new(HashMap::new()),
            probing: Mutex::new(HashMap::new()),
            #[cfg(test)]
            proxied: std::sync::atomic::AtomicBool::new(false),
            socket_host: Mutex::new(None),
            #[cfg(test)]
            roots: Mutex::new(Vec::new()),
        }))
    }

    /// The guard of the current instance (see [`crate::instance`]): each
    /// instance has its own policy, privacy settings, traffic log and probe
    /// cache.
    #[must_use]
    pub fn current() -> Guard {
        GUARD.clone()
    }

    #[must_use]
    pub fn sheet(&self) -> &DataSheet {
        &self.0.sheet
    }

    #[must_use]
    pub fn traffic(&self) -> &TrafficLog {
        &self.0.traffic
    }

    /// Replaces the policy. A real change makes shared clients start new
    /// connections ([`Self::generation`]) and a push socket reconnect.
    pub fn set_policy(&self, policy: SecurityPolicy) {
        let mut now = self
            .0
            .policy
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if *now == policy {
            return;
        }
        *now = policy;
        drop(now);
        self.0.generation.fetch_add(1, Ordering::SeqCst);
        self.0.socket_rules.send_modify(|g| *g += 1);
    }

    /// How often the policy or the privacy settings changed. Connections
    /// are checked when they are opened and then kept (90 s idle, longer
    /// while used), so what holds them (the shared clients, see
    /// [`crate::auth::token_hosts`]) is built again when this moved.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::SeqCst)
    }

    /// Moves when a push socket that is up has to reconnect to follow the
    /// rules (a new policy, presence switched on or off).
    #[must_use]
    pub fn socket_rules(&self) -> watch::Receiver<u64> {
        self.0.socket_rules.subscribe()
    }

    #[must_use]
    pub fn policy(&self) -> SecurityPolicy {
        *self.0.policy.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replaces the privacy settings. A real change makes shared clients
    /// start new connections ([`Self::generation`]), and a push socket
    /// reconnect when presence was switched on or off.
    pub fn set_privacy(&self, privacy: PrivacySettings) {
        let mut now = self
            .0
            .privacy
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if *now == privacy {
            return;
        }
        let presence =
            now.feature_enabled(feature::PRESENCE) != privacy.feature_enabled(feature::PRESENCE);
        *now = privacy;
        drop(now);
        self.0.generation.fetch_add(1, Ordering::SeqCst);
        if presence {
            self.0.socket_rules.send_modify(|g| *g += 1);
        }
    }

    #[must_use]
    pub fn privacy(&self) -> PrivacySettings {
        self.0
            .privacy
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether a feature may contact its hosts: the person has not switched
    /// it off and, for the optional connected experiences, the
    /// organization's policy allows it.
    #[must_use]
    pub fn feature_allowed(&self, key: &str) -> bool {
        let connected = matches!(key, feature::GIFS | feature::LINK_PREVIEWS);
        let org_allows = !connected || crate::policy::current().connected_experiences_allowed();
        self.privacy().feature_enabled(key) && org_allows
    }

    /// Whether read markers go to the service (the person allows read
    /// receipts and has not switched the feature off).
    #[must_use]
    pub fn sends_read_receipts(&self) -> bool {
        let p = self.privacy();
        p.read_receipts && p.feature_enabled(feature::READ_RECEIPTS)
    }

    /// Whether typing indicators go to the service.
    #[must_use]
    pub fn sends_typing(&self) -> bool {
        let p = self.privacy();
        p.typing_indicator && p.feature_enabled(feature::TYPING)
    }

    /// The first, synchronous checks of a new connection to `host` over
    /// `scheme` (`https`, `wss`, `http`, `ws`): TLS (unless the policy
    /// allows otherwise), the data sheet and the feature switches.
    pub fn check_target(&self, scheme: &str, host: &str) -> Result<(), Refusal> {
        let refuse = |r: Refusal| {
            // (The host and the reason; never an address or a body.)
            tracing::warn!(target: crate::net::TARGET, host, "connection refused: {r}");
            Err(r)
        };
        if !is_secure(scheme) && !self.policy().allow_unprotected {
            return refuse(Refusal::Unprotected(host.into()));
        }
        if self.0.enforce_sheet && !self.0.sheet.lists(host) {
            return refuse(Refusal::NotInSheet(host.into()));
        }
        if let Some(f) = flow_of(&self.0.sheet, host)
            && f.optional
            && !self.feature_allowed(&f.feature)
        {
            return refuse(Refusal::FeatureOff(host.into(), f.feature.clone()));
        }
        Ok(())
    }

    /// [`Self::check_target`], then the key exchange when the policy needs
    /// a post-quantum one: the host is probed (cached) and a connection is
    /// refused unless it negotiates one, before any request data is sent.
    pub async fn check_connect(&self, scheme: &str, host: &str, port: u16) -> Result<(), Refusal> {
        self.check_target(scheme, host)?;
        if !self.policy().require_quantum_safe {
            return Ok(());
        }
        let refused = if is_secure(scheme) {
            // (A proxied connection is not the one the probe would look at.)
            if self.behind_proxy() {
                tracing::warn!(target: crate::net::TARGET, host, "connection refused: a proxy hides its key exchange");
                return Err(Refusal::KeyExchangeUnknown(host.into()));
            }
            match self.handshake(host, port).await {
                Ok(h) if h.post_quantum() => return Ok(()),
                Ok(_) => Refusal::NotQuantumSafe(host.into()),
                Err(_) => Refusal::KeyExchangeUnknown(host.into()),
            }
        } else {
            Refusal::NotQuantumSafe(host.into())
        };
        tracing::warn!(target: crate::net::TARGET, host, "connection refused: {refused}");
        Err(refused)
    }

    /// What `host:port` negotiates, from one handshake of its own, cached
    /// for [`PROBE_TTL`].
    pub async fn handshake(&self, host: &str, port: u16) -> Result<Handshake, String> {
        let key = (host.to_ascii_lowercase(), port);
        if let Some(r) = self.probed(&key) {
            return r;
        }
        let turn = self
            .0
            .probing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key.clone())
            .or_default()
            .clone();
        let _turn = turn.lock().await;
        // (Another connection's probe may have finished while this waited.)
        if let Some(r) = self.probed(&key) {
            return r;
        }
        // The probe is a connection like the others: the host may come from
        // the service's own settings, so it is checked first, and the
        // attempt is logged.
        self.check_target("https", &key.0)
            .map_err(|r| r.to_string())?;
        let connector = self.connector().map_err(|e| format!("{e:#}"))?;
        let (h, p) = key.clone();
        let result = tokio::task::spawn_blocking(move || tls::probe_at(&h, p, &connector))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| format!("{e:#}")));
        self.record(&key.0, 0, 0);
        self.0
            .probes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, (Instant::now(), result.clone()));
        result
    }

    /// The answer of an earlier probe of `key`, while it holds.
    fn probed(&self, key: &(String, u16)) -> Option<Result<Handshake, String>> {
        let probes = self.0.probes.lock().unwrap_or_else(PoisonError::into_inner);
        let (at, r) = probes.get(key)?;
        let ttl = if r.is_ok() { PROBE_TTL } else { FAILED_TTL };
        (at.elapsed() < ttl).then(|| r.clone())
    }

    /// Whether the connections go through a proxy, as the environment says.
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    fn behind_proxy(&self) -> bool {
        #[cfg(test)]
        {
            self.0.proxied.load(Ordering::SeqCst)
        }
        #[cfg(not(test))]
        {
            proxy_in_environment(|k| std::env::var(k).ok())
        }
    }

    /// Makes the guard believe a proxy is (not) in use. Test builds only.
    #[cfg(test)]
    pub(crate) fn proxied_for_tests(&self, on: bool) {
        self.0.proxied.store(on, Ordering::SeqCst);
    }

    #[cfg_attr(not(test), allow(clippy::unused_self))]
    fn connector(&self) -> anyhow::Result<openssl::ssl::SslConnector> {
        #[cfg(test)]
        {
            let roots = self.0.roots.lock().unwrap_or_else(PoisonError::into_inner);
            if !roots.is_empty() {
                return tls::connector_trusting(&roots);
            }
        }
        tls::connector()
    }

    /// Trusts `cert` for this guard's handshakes (a test's local server).
    /// Test builds only.
    #[cfg(test)]
    pub(crate) fn trust_for_tests(&self, cert: openssl::x509::X509) {
        self.0
            .roots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(cert);
    }

    /// Notes the push socket's host and port: it carries received messages.
    pub fn note_socket_host(&self, host: &str, port: u16) {
        *self
            .0
            .socket_host
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((host.to_ascii_lowercase(), port));
    }

    #[must_use]
    pub fn socket_host(&self) -> Option<(String, u16)> {
        self.0
            .socket_host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Logs an opened connection to `host`, named after its data flow. The
    /// byte counts are what the caller knows (0 when it can't count).
    pub fn record(&self, host: &str, bytes_out: u64, bytes_in: u64) {
        let (feature, category) = flow_of(&self.0.sheet, host).map_or_else(
            || ("unlisted".to_string(), DataCategory::Metadata),
            |f| {
                (
                    f.feature.clone(),
                    f.categories
                        .first()
                        .copied()
                        .unwrap_or(DataCategory::Metadata),
                )
            },
        );
        self.0.traffic.push(TrafficRecord {
            time_ms: crate::clock::now_ms(),
            host: host.to_ascii_lowercase(),
            feature,
            category,
            bytes_out,
            bytes_in,
        });
    }

    /// The protection of the connections that carry messages through
    /// `hosts` (host and port): the transport of the weakest of them, and
    /// no end-to-end encryption (Teams chats have none).
    pub async fn security_info(&self, hosts: &[(String, u16)]) -> Result<SecurityInfo, String> {
        let end_to_end = EndToEndInfo {
            enabled: false,
            method: None,
            post_quantum: false,
            verification: Verification::NotApplicable,
        };
        if self.behind_proxy() {
            // Nothing is claimed about a connection the probe can't see.
            let host = hosts.first().map(|(h, _)| h.to_ascii_lowercase());
            return Ok(SecurityInfo {
                transport: TransportInfo {
                    secure: true,
                    tls_version: None,
                    key_exchange: None,
                    post_quantum: false,
                    host: host.ok_or("no host carries messages")?,
                },
                end_to_end,
            });
        }
        let mut seen: Vec<(String, u16)> = Vec::new();
        for (h, p) in hosts {
            let key = (h.to_ascii_lowercase(), *p);
            if !seen.contains(&key) {
                seen.push(key);
            }
        }
        let probes = seen.iter().map(|(h, p)| self.handshake(h, *p));
        let results = futures::future::join_all(probes).await;
        let mut found = Vec::new();
        for ((host, _), r) in seen.into_iter().zip(results) {
            found.push((host, r?));
        }
        let transport = weakest(found).ok_or("no host carries messages")?;
        Ok(SecurityInfo {
            transport,
            end_to_end,
        })
    }
}

/// Whether the environment names a proxy for https (`get` reads a variable).
fn proxy_in_environment(get: impl Fn(&str) -> Option<String>) -> bool {
    ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .into_iter()
        .any(|k| get(k).is_some_and(|v| !v.trim().is_empty()))
}

fn is_secure(scheme: &str) -> bool {
    scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("wss")
}

/// The transport of the weakest connection: the lowest TLS version, then a
/// classical key exchange before a post-quantum one.
fn weakest(list: Vec<(String, Handshake)>) -> Option<TransportInfo> {
    let rank = |h: &Handshake| {
        let v: f32 = h
            .version
            .strip_prefix("TLSv")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);
        ((v * 10.0) as u32, h.post_quantum())
    };
    let (host, h) = list.into_iter().min_by_key(|(_, h)| rank(h))?;
    Some(TransportInfo {
        secure: true,
        tls_version: Some(h.version_label()),
        key_exchange: (!h.group.is_empty()).then(|| h.group.clone()),
        post_quantum: h.post_quantum(),
        host,
    })
}

#[cfg(test)]
#[path = "security_tests.rs"]
mod tests;
