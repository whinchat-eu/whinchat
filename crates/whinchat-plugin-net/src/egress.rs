// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one way these crates open a connection to a URL under the network policy: plugin HTTP,
//! link previews, model downloads, the PGP key lookup, the crash report upload and the update
//! check call [`Egress::connect`]; Telegram asks
//! [`Egress::telegram`] (its library connects itself).
//!
//! * **Direct** (no proxy applies): the name is resolved here, **every** address must be
//!   public ([`crate::addr::is_public`]) and the connection is pinned to those addresses.
//! * **Through a proxy** (`whinchat_tls::route`): the proxy resolves the name, so nothing can
//!   be pinned and no address can be checked. The check moves in front: the host must be a
//!   plain public-looking DNS name ([`check_host`]: no address in any spelling, no
//!   `localhost`, `*.local`, `*.internal` and so on, no address embedded in the name), it must
//!   not be on the policy's deny list, and the URL is `https` on port 443 without a login
//!   ([`check_target`]). The callers run this again for every redirect hop.
//! * No route (a broken proxy setting, a policy that demands a proxy while none applies) is a
//!   refusal, never a direct connection. A proxy that fails (no answer, `407`, a refused
//!   `CONNECT`) fails the request; there is no fallback.
//!
//! What stays open is in `docs/enterprise.md`, "Proxy and SSRF".

use std::net::{IpAddr, SocketAddr};
use std::sync::RwLock;

use url::{Host, Url};
use whinchat_tls::netconf::NetConf;
use whinchat_tls::route::{ProxyTarget, Route, RouteError};

use crate::addr::is_public;
use crate::provider::Resolve;

const MAX_ADDRS: usize = 16;

/// Why a connection was not made. None of these opens a socket to the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The URL or its host breaks the rules ([`check_target`]).
    Name,
    /// The policy's deny list names the host.
    Denied,
    /// The name did not resolve.
    Resolve,
    /// The name resolves to an address that may not be contacted (direct connections only).
    Address,
    /// The proxy setting does not check out.
    Setting,
    /// The policy demands a proxy and none applies.
    ProxyRequired,
}

/// How a connection is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Direct,
    Proxy,
}

/// What the policy says about connections (restrictions only).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    /// No direct connection at all.
    pub require_proxy: bool,
    /// Host names that are never contacted: an exact name or `*.suffix` (subdomains only).
    pub deny_hosts: Vec<String>,
}

static RULES: RwLock<Option<Rules>> = RwLock::new(None);

/// Sets the policy rules of this process (the hub does it when it applies the policy).
pub fn set_rules(rules: Rules) {
    *RULES
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(rules);
}

/// The rules of [`set_rules`]; before any call they restrict nothing.
#[must_use]
pub fn rules() -> Rules {
    RULES
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .unwrap_or_default()
}

/// Why a host is not accepted for a connection through a proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    Empty,
    /// An address, in whatever spelling (decimal, octal, hex, short, IPv6, IPv4-mapped).
    Literal,
    /// `localhost`, a single label, or a suffix that only exists inside a network.
    Local,
    /// An address is embedded in the name (`10.0.0.1.nip.io`, `a-10-0-0-1.sslip.io`).
    Embedded,
    /// Not a DNS name (characters, label lengths, empty labels, too long).
    Syntax,
}

/// Names that only mean something inside a network (last label).
const LOCAL_TLDS: &[&str] = &[
    "localhost",
    "local",
    "internal",
    "lan",
    "intranet",
    "corp",
    "home",
    "private",
    "localdomain",
    "arpa",
    // Kubernetes services, the reserved test name, and the usual names of a home or office
    // network. (`example` and `invalid` are reserved too, but the tests of this workspace
    // use them for names that stand for public hosts.)
    "svc",
    "test",
    "intra",
    "domain",
    "localnet",
];

/// Checks the host of a connection that a proxy will resolve. The host is the `host_str` of a
/// parsed URL (lower case, punycode), but any text is safe to pass. Returns it normalised
/// (no trailing dot).
///
/// FUZZ: entry point (`proxy_host`).
///
/// # Errors
/// [`HostError`].
pub fn check_host(host: &str) -> Result<String, HostError> {
    if host.is_empty() {
        return Err(HostError::Empty);
    }
    if host.starts_with('[') || host.contains(':') || host.contains('%') {
        return Err(HostError::Literal);
    }
    if host.len() > 253 + 2 || !host.is_ascii() {
        return Err(HostError::Syntax);
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    if name.is_empty() {
        return Err(HostError::Empty);
    }
    let labels: Vec<&str> = name.split('.').collect();
    if name.len() > 253
        || labels.iter().any(|l| {
            l.is_empty()
                || l.len() > 63
                || l.starts_with('-')
                || l.ends_with('-')
                || !l
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    {
        return Err(HostError::Syntax);
    }
    // A last label that is a number (`127.0.0.1`, `2130706433`, `0x7f.1`, `0177.0.0.1`) is
    // an address in some spelling; no top-level domain is numeric.
    let last = labels[labels.len() - 1];
    let hex = last
        .strip_prefix("0x")
        .is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
    if last.bytes().all(|b| b.is_ascii_digit()) || hex || name.parse::<IpAddr>().is_ok() {
        return Err(HostError::Literal);
    }
    if labels.len() < 2 || LOCAL_TLDS.contains(&last) {
        return Err(HostError::Local);
    }
    // Four numbers in a row (separated by dots or dashes) are an address spelled into a name
    // for a wildcard-DNS service.
    let numbers: Vec<bool> = name
        .split(['.', '-'])
        .map(|t| !t.is_empty() && t.len() <= 3 && t.bytes().all(|b| b.is_ascii_digit()))
        .collect();
    if numbers.windows(4).any(|w| w.iter().all(|n| *n)) {
        return Err(HostError::Embedded);
    }
    Ok(name)
}

/// The shape of every URL a connection is made for, with or without a proxy: `https`, the
/// default port, no login.
fn check_shape(url: &Url) -> Result<(), Refusal> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|p| p != 443)
    {
        return Err(Refusal::Name);
    }
    Ok(())
}

/// The checks of a URL that goes through a proxy: `https`, the default port, no login, and a
/// host that passes [`check_host`] (an address literal never does). Returns the host.
///
/// # Errors
/// [`Refusal::Name`].
pub fn check_target(url: &Url) -> Result<String, Refusal> {
    check_shape(url)?;
    match url.host() {
        Some(Host::Domain(d)) => check_host(d).map_err(|_| Refusal::Name),
        _ => Err(Refusal::Name),
    }
}

/// Whether `host` is named by one entry of a deny list (policy semantics: an exact name, or
/// `*.suffix` for subdomains of the suffix, not the suffix itself).
#[must_use]
pub fn denied(list: &[String], host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    list.iter().any(|p| match p.strip_prefix("*.") {
        Some(suffix) => host
            .strip_suffix(&suffix.to_ascii_lowercase())
            .is_some_and(|rest| rest.ends_with('.')),
        None => host == p.to_ascii_lowercase(),
    })
}

/// What the connections of this process are made under: the proxy settings and the rules.
#[derive(Clone)]
pub struct Egress {
    net: NetConf,
    credentials: Option<String>,
    deny_hosts: Vec<String>,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// What the Settings page shows per path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStatus {
    Proxy,
    Direct,
    /// Connections are refused (a broken setting, or the policy wants a proxy and none applies).
    Refused,
    /// A server on this machine or the local network: never through a proxy, by design.
    Local,
}

impl PathStatus {
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Proxy => "proxy",
            Self::Direct => "direct",
            Self::Refused => "refused",
            Self::Local => "local",
        }
    }
}

impl Egress {
    /// The settings and rules of this process (`whinchat_tls::route::set_process`, [`set_rules`]).
    #[must_use]
    pub fn current() -> Self {
        let (mut net, credentials) = whinchat_tls::route::process();
        let rules = rules();
        net.require_proxy |= rules.require_proxy;
        Self {
            net,
            credentials,
            deny_hosts: rules.deny_hosts,
        }
    }

    /// Explicit settings (tests, tools).
    #[must_use]
    pub fn new(net: NetConf, credentials: Option<String>, deny_hosts: Vec<String>) -> Self {
        Self {
            net,
            credentials,
            deny_hosts,
        }
    }

    /// Whether the policy's deny list names `host` (a host name or an address in text form).
    #[must_use]
    pub fn is_denied(&self, host: &str) -> bool {
        denied(&self.deny_hosts, host)
    }

    /// How a connection to `host` would be made, without making it.
    ///
    /// # Errors
    /// [`Refusal::Setting`], [`Refusal::ProxyRequired`].
    pub fn route(&self, host: &str) -> Result<Route, Refusal> {
        self.net
            .route(host, self.credentials.as_deref(), &env)
            .map_err(|e| match e {
                RouteError::Setting => Refusal::Setting,
                RouteError::ProxyRequired => Refusal::ProxyRequired,
            })
    }

    /// Prepares `builder` for a connection to `url`: the checks of the module documentation,
    /// then either the proxy or the pinned addresses. `dial` maps a checked address to the
    /// one dialled (identity in a real build). The client is never given a second way to
    /// reach the host.
    ///
    /// # Errors
    /// [`Refusal`]: nothing was connected.
    pub async fn connect(
        &self,
        builder: reqwest::ClientBuilder,
        url: &Url,
        resolver: &dyn Resolve,
        dial: &(dyn Fn(IpAddr) -> IpAddr + Sync),
    ) -> Result<(reqwest::ClientBuilder, Via), Refusal> {
        let host = url.host_str().ok_or(Refusal::Name)?;
        // (Also without a proxy: the callers check their URLs, this does not rely on it.)
        check_shape(url)?;
        if denied(&self.deny_hosts, host) {
            return Err(Refusal::Denied);
        }
        // The environment is read by this crate (so the decision is one), never by the client.
        let builder = builder.no_proxy();
        match self.route(host)? {
            Route::Proxy(target) => {
                check_target(url)?;
                let proxy = proxy_of(&target).ok_or(Refusal::Setting)?;
                // A proxy that inspects TLS, or one with a company certificate, needs the
                // company roots of the network settings (added to the system's, never instead).
                let builder = whinchat_tls::netconf::extra_roots()
                    .iter()
                    .filter_map(|der| reqwest::Certificate::from_der(der).ok())
                    .fold(builder, reqwest::ClientBuilder::add_root_certificate);
                Ok((builder.proxy(proxy), Via::Proxy))
            }
            Route::Direct => {
                let found = resolver.resolve(host).await.map_err(|_| Refusal::Resolve)?;
                if found.is_empty() {
                    return Err(Refusal::Resolve);
                }
                // Every address is checked, not only the one that will be used: a name that
                // mixes public and private addresses is refused whole.
                if !found.iter().all(|a| is_public(*a)) {
                    return Err(Refusal::Address);
                }
                let pinned: Vec<SocketAddr> = found
                    .iter()
                    .take(MAX_ADDRS)
                    .map(|ip| SocketAddr::new(dial(*ip), 443))
                    .collect();
                Ok((builder.resolve_to_addrs(host, &pinned), Via::Direct))
            }
        }
    }

    /// The proxy for Telegram's library, which opens its own connections (to addresses of
    /// data centres, so no exception list applies): see
    /// `whinchat_tls::netconf::NetConf::transport_proxy`. `Ok(None)`: connect directly.
    ///
    /// # Errors
    /// [`Refusal::Setting`] (also for an `https` proxy, which the library cannot speak to) or
    /// [`Refusal::ProxyRequired`]: the account must not connect.
    pub fn telegram(&self) -> Result<Option<ProxyTarget>, Refusal> {
        self.net
            .transport_proxy(self.credentials.as_deref(), &env)
            .map_err(|e| match e {
                RouteError::Setting => Refusal::Setting,
                RouteError::ProxyRequired => Refusal::ProxyRequired,
            })
    }

    /// What each path of the Settings page does with the current settings. The paths that
    /// call [`connect`](Self::connect) (`plugins`, `previews`, `models`, `keys`,
    /// `crashreports`, `updates`) are asked about a typical public name.
    #[must_use]
    pub fn statuses(&self) -> [(&'static str, PathStatus); 8] {
        let of = |r: Result<Route, Refusal>| match r {
            Ok(Route::Proxy(_)) => PathStatus::Proxy,
            Ok(Route::Direct) => PathStatus::Direct,
            Err(_) => PathStatus::Refused,
        };
        let public = of(self.route("example.com"));
        let telegram = match self.telegram() {
            // Until the backend hands the proxy to its library it connects directly, and a
            // policy that demands a proxy keeps it from connecting at all.
            _ if !whinchat_tls::route::TELEGRAM_APPLIES_PROXY => {
                if self.net.require_proxy {
                    PathStatus::Refused
                } else {
                    PathStatus::Direct
                }
            }
            Ok(Some(_)) => PathStatus::Proxy,
            Ok(None) => PathStatus::Direct,
            Err(_) => PathStatus::Refused,
        };
        [
            ("plugins", public),
            ("previews", public),
            ("models", public),
            ("keys", public),
            ("crashreports", public),
            ("updates", public),
            ("telegram", telegram),
            ("summary", PathStatus::Local),
        ]
    }
}

/// The client's proxy for a target: the address, and the login when there is one.
fn proxy_of(target: &ProxyTarget) -> Option<reqwest::Proxy> {
    let mut p = reqwest::Proxy::all(&target.url).ok()?;
    if let Some((user, pass)) = &target.credentials {
        p = p.basic_auth(user, pass);
    }
    Some(p)
}
