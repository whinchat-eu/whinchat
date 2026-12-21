// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the connections of an account are allowed to be, and what they
//! actually are.
//!
//! A [`Guard`] holds the inputs of one account's network layer: the data
//! sheet, the person's [`SecurityPolicy`] and [`PrivacySettings`], the
//! traffic log and the latest TLS handshake of each host. The net layer
//! ([`crate::net::GuardLayer`], the WebSocket connect) asks it before every
//! new connection; the backend asks it for [`SecurityInfo`].
//!
//! # Where the TLS facts come from
//!
//! From the real connections. The crate's TLS is rustls (see
//! [`whinchat_tls`]); the connector layer ([`crate::net::GuardLayer`]) runs
//! each new connection inside [`whinchat_tls::observed`] and gets the
//! version and key-exchange group that connection's handshake settled on,
//! before hyper writes anything to it. [`Guard::connected`] refuses it there
//! when the policy asks for a post-quantum key exchange and the group is not
//! one (or was not seen: fail closed), and keeps the result as the latest
//! for that host and port. The WebSocket does the same with the handshake it
//! made itself. Through an HTTP proxy the tunnel carries the TLS session to
//! the origin, so what is observed is the origin's handshake. A proxy that
//! intercepts TLS ends the session itself: the client then negotiates with
//! the proxy and reports that (the certificate must still chain to a root
//! the system trusts, so the administrator installed the proxy's CA); the
//! report cannot tell the two apart. shortcut: the issuer of the
//! certificate is not compared with the expected one; do it when an
//! interception needs to be named.
//!
//! [`Guard::security_info`] reports the latest handshakes of the account's
//! hosts. A host without one (no request has gone there yet) gets a
//! handshake-only connection through the same connector, kept as its latest.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use tokio::sync::watch;

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    DataCategory, DataSheet, EndToEndInfo, ErrorKind, PrivacySettings, SecurityInfo,
    SecurityPolicy, TrafficRecord, TransportInfo, Verification,
};

use crate::datasheet::{self, flow_of};
use crate::instance::Scoped;
use crate::traffic::TrafficLog;
use whinchat_tls::Handshake;

/// Why a connection was refused. Names the host at most, never an address
/// with a path or query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// No TLS, and the policy does not allow that.
    Unprotected(String),
    /// The policy asks for a post-quantum key exchange and the host does
    /// not negotiate one.
    NotQuantumSafe(String),
    /// The policy asks for a post-quantum key exchange and the connection's
    /// handshake was not seen.
    KeyExchangeUnknown(String),
    /// The host is not in the data sheet.
    NotInSheet(String),
    /// The feature the host belongs to is switched off.
    FeatureOff(String, String),
    /// The connection target could not be read, so it can't be checked.
    Unreadable,
    /// An attachment names a host that is not one the service stores
    /// attachments on (a third party's address in a message).
    NotAttachmentHost(String),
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
            Self::NotAttachmentHost(h) => {
                write!(
                    f,
                    "Refused {h}: not a host the service keeps attachments on"
                )
            }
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
            Self::FeatureOff(..) | Self::NotAttachmentHost(_) => ErrorKind::PermissionDenied,
            Self::NotInSheet(_) | Self::Unreadable => ErrorKind::Service,
        }
    }
}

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
    /// What the latest real connection to each host and port negotiated.
    latest: Mutex<HashMap<(String, u16), Handshake>>,
    /// The host of the push socket last connected to.
    socket_host: Mutex<Option<(String, u16)>>,
    /// Connections opened (TCP and TLS) by this account's clients that
    /// count them ([`crate::net::ConnectionLog`]).
    connections: AtomicU64,
    /// Requests this account sent through [`crate::net::TimedSend`].
    requests: AtomicU64,
    /// This account's open connections that wait for their closing record.
    watching: Mutex<crate::net::Watching>,
    /// Certificates (DER) a test trusts for its local server.
    #[cfg(test)]
    roots: Mutex<Vec<Vec<u8>>>,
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
            latest: Mutex::new(HashMap::new()),
            socket_host: Mutex::new(None),
            connections: AtomicU64::new(0),
            requests: AtomicU64::new(0),
            watching: Mutex::new(crate::net::Watching::default()),
            #[cfg(test)]
            roots: Mutex::new(Vec::new()),
        }))
    }

    /// The guard of the current instance (see [`crate::instance`]): each
    /// instance has its own policy, privacy settings, traffic log and
    /// connection facts.
    #[must_use]
    pub fn current() -> Guard {
        GUARD.clone()
    }

    /// How many connections this account's counted clients have opened so
    /// far.
    #[must_use]
    pub fn connections(&self) -> u64 {
        self.0.connections.load(Ordering::Relaxed)
    }

    /// Counts a new connection; its number.
    pub(crate) fn count_connection(&self) -> u64 {
        self.0.connections.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Counts a request sent with timing logs on; its number.
    pub(crate) fn count_request(&self) -> u64 {
        self.0.requests.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Requests counted so far (tests).
    #[cfg(test)]
    pub(crate) fn requests(&self) -> u64 {
        self.0.requests.load(Ordering::Relaxed)
    }

    pub(crate) fn watching(&self) -> &Mutex<crate::net::Watching> {
        &self.0.watching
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

    /// [`Self::check_target`], then the part of the post-quantum requirement
    /// that needs no connection: without TLS there is no such key exchange.
    /// What the TLS handshake negotiated is checked by [`Self::connected`],
    /// once it exists.
    pub fn check_connect(&self, scheme: &str, host: &str) -> Result<(), Refusal> {
        self.check_target(scheme, host)?;
        if self.policy().require_quantum_safe && !is_secure(scheme) {
            tracing::warn!(target: crate::net::TARGET, host, "connection refused: no TLS, so no post-quantum key exchange");
            return Err(Refusal::NotQuantumSafe(host.into()));
        }
        Ok(())
    }

    /// A connection to `host:port` is open and its TLS handshake finished
    /// (`seen`: what it negotiated, `None` when that was not seen), but no
    /// request data has gone over it. Refuses it when the policy asks for a
    /// post-quantum key exchange and it has none (or it is not known:
    /// fail closed); otherwise keeps `seen` as the latest result for the
    /// host and port. Connections without TLS are not asked about.
    pub fn connected(
        &self,
        scheme: &str,
        host: &str,
        port: u16,
        seen: Option<Handshake>,
    ) -> Result<(), Refusal> {
        if !is_secure(scheme) {
            return Ok(());
        }
        let required = self.policy().require_quantum_safe;
        let refused = match seen {
            Some(hs) => {
                let pq = hs.post_quantum();
                self.0
                    .latest
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert((host.to_ascii_lowercase(), port), hs);
                (required && !pq).then(|| Refusal::NotQuantumSafe(host.into()))
            }
            None => required.then(|| Refusal::KeyExchangeUnknown(host.into())),
        };
        match refused {
            Some(r) => {
                tracing::warn!(target: crate::net::TARGET, host, "connection refused: {r}");
                Err(r)
            }
            None => Ok(()),
        }
    }

    /// What the latest connection to `host:port` negotiated.
    #[must_use]
    pub fn latest_handshake(&self, host: &str, port: u16) -> Option<Handshake> {
        self.0
            .latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(host.to_ascii_lowercase(), port))
            .cloned()
    }

    /// The latest handshake of `host:port`, or, when there is none yet, one
    /// made now: a connection through the same connector (proxy, trust
    /// store and guard included) that ends once its TLS handshake is done,
    /// before any request is written.
    async fn handshake(&self, host: &str, port: u16) -> Result<Handshake, String> {
        if let Some(h) = self.latest_handshake(host, port) {
            return Ok(h);
        }
        let client = self.handshake_client()?;
        let target = if host.contains(':') {
            format!("https://[{host}]:{port}/")
        } else {
            format!("https://{host}:{port}/")
        };
        // The layer refuses the connection once it has seen the handshake, so
        // the request itself never goes out and always fails.
        let _ = client.head(target).send().await;
        self.latest_handshake(host, port)
            .ok_or_else(|| format!("{host}: no TLS handshake could be made"))
    }

    /// Roots a test trusts besides the system's (none in a real build).
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    pub(crate) fn extra_roots(&self) -> Vec<Vec<u8>> {
        #[cfg(test)]
        {
            self.0
                .roots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
        #[cfg(not(test))]
        {
            Vec::new()
        }
    }

    fn handshake_client(&self) -> Result<reqwest::Client, String> {
        let mut b = crate::auth::token_hosts::shared_builder_with(
            crate::net::GuardLayer::handshake_only(self.clone()),
        )
        .timeout(std::time::Duration::from_secs(20));
        for der in self.extra_roots() {
            b = b.add_root_certificate(
                reqwest::Certificate::from_der(&der).map_err(|e| e.to_string())?,
            );
        }
        b.build().map_err(|e| e.to_string())
    }

    /// Trusts the certificate `der` for this guard's handshake-only
    /// connections (a test's local server). Test builds only.
    #[cfg(test)]
    pub(crate) fn trust_for_tests(&self, der: Vec<u8>) {
        self.0
            .roots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(der);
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

fn is_secure(scheme: &str) -> bool {
    scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("wss")
}

/// The transport of the weakest connection: the lowest TLS version, then a
/// classical key exchange before a post-quantum one.
fn weakest(list: Vec<(String, Handshake)>) -> Option<TransportInfo> {
    let rank = |h: &Handshake| {
        let v: f32 = h
            .version
            .strip_prefix("TLS ")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);
        ((v * 10.0) as u32, h.post_quantum())
    };
    let (host, h) = list.into_iter().min_by_key(|(_, h)| rank(h))?;
    Some(TransportInfo {
        secure: true,
        tls_version: Some(h.version.clone()),
        key_exchange: (!h.group.is_empty()).then(|| h.group.clone()),
        post_quantum: h.post_quantum(),
        host,
    })
}

#[cfg(test)]
#[path = "security_tests.rs"]
mod tests;
