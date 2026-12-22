// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which way a connection to a host takes: direct, or through the proxy of the network
//! settings. One decision for every path that makes its own connections (plugin HTTP,
//! link previews, model downloads, Telegram), see `docs/enterprise.md` "Proxy and SSRF".
//!
//! The decision is made here and nowhere else:
//!
//! * `Direct` setting: direct. `Blocked` setting (a stored value that does not check out):
//!   [`RouteError::Setting`], never a direct connection.
//! * `Manual`: the proxy, unless the host is on the exception list.
//! * `System`: the proxy of the environment (`HTTPS_PROXY`, `ALL_PROXY`), unless the host is
//!   on `NO_PROXY`; no variable means direct. A variable that is set but unusable (a SOCKS
//!   address, no host) is [`RouteError::Setting`]: it must not turn into a direct connection.
//! * The policy `require_proxy` turns every "direct" into [`RouteError::ProxyRequired`].
//!
//! There is no fallback: a route that says proxy is a proxy connection, and when the proxy
//! does not answer the request fails.

use std::net::IpAddr;
use std::sync::RwLock;

use url::Url;

use crate::netconf::{NetConf, ProxyMode};

/// Where the environment is read from (a closure, so tests need no real variables).
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A proxy to connect through.
#[derive(Clone, PartialEq, Eq)]
pub struct ProxyTarget {
    /// `scheme://host:port`, no credentials.
    pub url: String,
    /// User name and password, when the proxy needs a login.
    pub credentials: Option<(String, String)>,
}

impl ProxyTarget {
    /// The host (an IPv6 address without brackets) and the port of the proxy, for a transport
    /// that wants them apart. `None` when the address does not parse: the caller must not
    /// connect then.
    #[must_use]
    pub fn host_port(&self) -> Option<(String, u16)> {
        let url = Url::parse(&self.url).ok()?;
        let host = match url.host()? {
            url::Host::Domain(d) => d.to_string(),
            url::Host::Ipv4(a) => a.to_string(),
            url::Host::Ipv6(a) => a.to_string(),
        };
        Some((host, url.port_or_known_default()?))
    }
}

impl std::fmt::Debug for ProxyTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the credentials, never in a log.
        f.debug_struct("ProxyTarget")
            .field("url", &self.url)
            .field("credentials", &self.credentials.is_some())
            .finish()
    }
}

/// How one connection is made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Direct,
    Proxy(ProxyTarget),
}

/// Why no route exists. The connection must not be made at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteError {
    /// The proxy setting (or the proxy variable of the environment) does not check out.
    Setting,
    /// The policy demands a proxy and none applies.
    ProxyRequired,
}

/// Percent-decoding of a user name or password of a proxy address.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |k: usize| b.get(k).and_then(|c| char::from(*c).to_digit(16));
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (hex(i + 1), hex(i + 2))
        {
            out.push(u8::try_from(h * 16 + l).unwrap_or(b'%'));
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The proxy of the environment, as most programs read it. An address without a scheme is
/// `http://`. Only `http` and `https` proxies are served; anything else is
/// [`RouteError::Setting`].
fn env_proxy(env: Env) -> Result<Option<ProxyTarget>, RouteError> {
    let Some(raw) = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .find_map(|n| env(n).filter(|v| !v.trim().is_empty()))
    else {
        return Ok(None);
    };
    let raw = raw.trim();
    let text = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let url = Url::parse(&text).map_err(|_| RouteError::Setting)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none_or(str::is_empty)
        || !matches!(url.path(), "" | "/")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(RouteError::Setting);
    }
    let port = url.port_or_known_default().ok_or(RouteError::Setting)?;
    let credentials = (!url.username().is_empty()).then(|| {
        (
            decode(url.username()),
            decode(url.password().unwrap_or_default()),
        )
    });
    Ok(Some(ProxyTarget {
        url: format!(
            "{}://{}:{port}",
            url.scheme(),
            url.host_str().unwrap_or_default()
        ),
        credentials,
    }))
}

/// A host in the form the exception list is compared in: lower case, no brackets, no
/// trailing dot.
fn normal(host: &str) -> String {
    let h = host.trim().to_ascii_lowercase();
    let h = h
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(&h);
    h.trim_end_matches('.').to_string()
}

fn in_network(ip: IpAddr, net: IpAddr, prefix: u32) -> bool {
    let (a, b, bits) = match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => (u128::from(u32::from(a)), u128::from(u32::from(b)), 32),
        (IpAddr::V6(a), IpAddr::V6(b)) => (u128::from(a), u128::from(b), 128),
        _ => return false,
    };
    if prefix > bits {
        return false;
    }
    let shift = bits - prefix;
    shift == bits || (a >> shift) == (b >> shift)
}

/// Whether `host` is on a `NO_PROXY` list: `*` (all), a name (it and every subdomain; a
/// leading `.` or `*.` is the same), an address, or a network (`10.0.0.0/8`). A `:port` is
/// ignored. Total: any text is a list.
#[must_use]
pub fn no_proxy_matches(list: &str, host: &str) -> bool {
    let host = normal(host);
    if host.is_empty() {
        return false;
    }
    let ip: Option<IpAddr> = host.parse().ok();
    list.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .any(|t| {
            if t == "*" {
                return true;
            }
            if let Some((net, prefix)) = t.split_once('/') {
                return match (
                    ip,
                    normal(net).parse::<IpAddr>(),
                    prefix.trim().parse::<u32>(),
                ) {
                    (Some(ip), Ok(net), Ok(p)) => in_network(ip, net, p),
                    _ => false,
                };
            }
            // `name:port` (a bare IPv6 address has more colons and no port).
            let t = match t.rsplit_once(':') {
                Some((name, port))
                    if !name.contains(':') && port.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    name
                }
                _ => t,
            };
            let t = normal(t);
            if let (Some(ip), Ok(other)) = (ip, t.parse::<IpAddr>()) {
                return ip == other;
            }
            let name = t
                .strip_prefix("*.")
                .or_else(|| t.strip_prefix('.'))
                .unwrap_or(&t);
            !name.is_empty()
                && ip.is_none()
                && (host == name
                    || host
                        .strip_suffix(name)
                        .is_some_and(|rest| rest.ends_with('.')))
        })
}

impl NetConf {
    /// The proxy for everything the settings name, no exceptions: for a transport that
    /// does its own name handling and cannot apply a `NO_PROXY` list (`TDLib` dials data
    /// centre addresses). `None`: the setting says direct.
    ///
    /// # Errors
    /// [`RouteError::Setting`] for a blocked setting or an unusable proxy variable.
    pub fn proxy_for_all(
        &self,
        credentials: Option<&str>,
        env: Env,
    ) -> Result<Option<ProxyTarget>, RouteError> {
        match &self.proxy {
            ProxyMode::Direct => Ok(None),
            ProxyMode::Blocked => Err(RouteError::Setting),
            ProxyMode::System => env_proxy(env),
            ProxyMode::Manual { url, auth, .. } => Ok(Some(ProxyTarget {
                url: url.clone(),
                credentials: credentials
                    .filter(|_| *auth)
                    .and_then(|c| c.split_once(':'))
                    .map(|(u, p)| (u.to_string(), p.to_string())),
            })),
        }
    }

    /// The route to `host` (a name or an address).
    ///
    /// # Errors
    /// [`RouteError`]: the connection must not be made.
    pub fn route(
        &self,
        host: &str,
        credentials: Option<&str>,
        env: Env,
    ) -> Result<Route, RouteError> {
        let excluded = match &self.proxy {
            ProxyMode::Manual { no_proxy, .. } => no_proxy_matches(no_proxy, host),
            ProxyMode::System => {
                let list = env("NO_PROXY")
                    .filter(|v| !v.is_empty())
                    .or_else(|| env("no_proxy"))
                    .unwrap_or_default();
                no_proxy_matches(&list, host)
            }
            _ => false,
        };
        let target = if excluded {
            None
        } else {
            self.proxy_for_all(credentials, env)?
        };
        match target {
            Some(t) => Ok(Route::Proxy(t)),
            None if self.require_proxy => Err(RouteError::ProxyRequired),
            None => Ok(Route::Direct),
        }
    }

    /// The proxy for a transport with its own connections (Telegram's TDLib): see
    /// [`proxy_for_all`](Self::proxy_for_all). `Ok(None)`: connect directly. The policy
    /// `require_proxy` makes "direct" an error. `TDLib` speaks plain HTTP to its proxy, so a
    /// proxy with the scheme `https` cannot be served: [`RouteError::Setting`], the
    /// account does not connect.
    ///
    /// # Errors
    /// [`RouteError`]: the transport must not connect.
    pub fn transport_proxy(
        &self,
        credentials: Option<&str>,
        env: Env,
    ) -> Result<Option<ProxyTarget>, RouteError> {
        match self.proxy_for_all(credentials, env)? {
            Some(t) if t.url.starts_with("https://") => Err(RouteError::Setting),
            Some(t) => Ok(Some(t)),
            None if self.require_proxy => Err(RouteError::ProxyRequired),
            None => Ok(None),
        }
    }
}

/// Whether the Telegram backend hands [`NetConf::transport_proxy`] to its library (the host
/// does, see `whinchat-host`). If it were `false`, a policy `require_proxy` would keep
/// Telegram accounts from connecting, and Settings would show Telegram as "direct".
pub const TELEGRAM_APPLIES_PROXY: bool = true;

static PROCESS: RwLock<Option<(NetConf, Option<String>)>> = RwLock::new(None);

/// Sets the settings the connections of this process (plugin HTTP, link previews, model
/// downloads) are made under. `credentials` is `user:password` from the secret store.
pub fn set_process(conf: &NetConf, credentials: Option<String>) {
    *PROCESS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((conf.clone(), credentials));
}

/// The settings of [`set_process`]; before any call the defaults (`System`).
#[must_use]
pub fn process() -> (NetConf, Option<String>) {
    PROCESS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .unwrap_or_default()
}

static DENY_HOSTS: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// Sets the host names of the policy's `network.deny_hosts` for the connections this process
/// makes by itself (exact names, or `*.suffix` for subdomains only).
pub fn set_deny_hosts(list: Vec<String>) {
    *DENY_HOSTS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = list;
}

/// Whether the policy's deny list ([`set_deny_hosts`]) names `host`.
#[must_use]
pub fn host_denied(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    DENY_HOSTS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|p| match p.strip_prefix("*.") {
            Some(suffix) => host
                .strip_suffix(&suffix.to_ascii_lowercase())
                .is_some_and(|rest| rest.ends_with('.')),
            None => host == p.to_ascii_lowercase(),
        })
}
