//! Own certificate authorities and an HTTP(S) proxy, as an organisation or a
//! person sets them up.
//!
//! * **Extra roots** are *added* to the system's roots, never replacing them.
//!   There is no way to turn the verification of a certificate off: a root
//!   only makes the certificates of its authority valid, the host name check
//!   and the chain check stay.
//! * **A proxy** is used with `CONNECT`, so TLS to the server is end to end:
//!   the key exchange (and the post-quantum requirement) is the server's, the
//!   proxy only sees a host name and a port. Credentials are only accepted for
//!   an `https://` proxy: over plain HTTP the `Proxy-Authorization` header
//!   would cross the network in the clear.
//!
//! Hosts get the settings as options (`--option`), the credentials from the
//! secret store of their account ([`PROXY_SECRET_KEY`]), never from the
//! command line.

use std::collections::BTreeMap;
use std::sync::RwLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use sha2::{Digest, Sha256};

/// Most certificates the person can add.
pub const MAX_CA_CERTS: usize = 16;
/// The biggest certificate (DER) taken.
pub const MAX_CERT_DER: usize = 8 * 1024;
/// All extra roots together (DER); keeps the option below the size limit of an argument.
pub const MAX_CA_DER_TOTAL: usize = 48 * 1024;
/// The biggest PEM file looked at.
pub const MAX_PEM_BYTES: usize = 128 * 1024;
/// The key of the proxy credentials in the secret store (`user:password`).
pub const PROXY_SECRET_KEY: &str = "net-proxy-auth";

pub const OPT_EXTRA_CA: &str = "extra_ca";
pub const OPT_PROXY: &str = "proxy";
pub const OPT_NO_PROXY: &str = "no_proxy";
pub const OPT_PROXY_AUTH: &str = "proxy_auth";
/// The policy demands a proxy for the connections that go through [`crate::route`].
pub const OPT_REQUIRE_PROXY: &str = "require_proxy";
/// The policy's `network.deny_hosts`, comma separated: connections a host makes by itself (the
/// signaling WebSocket of calls) refuse these names ([`crate::route::host_denied`]).
pub const OPT_DENY_HOSTS: &str = "deny_hosts";

/// Why a certificate file was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaError {
    /// No certificate in it.
    Empty,
    TooBig,
    TooMany,
    /// It holds a private key: not a file to hand to a program.
    PrivateKey,
    /// Not a PEM certificate that can serve as a trust anchor.
    Invalid,
}

impl CaError {
    /// The Fluent key of the text.
    #[must_use]
    pub fn text_key(self) -> &'static str {
        match self {
            Self::Empty => "net-error-ca-empty",
            Self::TooBig => "net-error-ca-too-big",
            Self::TooMany => "net-error-ca-too-many",
            Self::PrivateKey => "net-error-ca-private-key",
            Self::Invalid => "net-error-ca-invalid",
        }
    }
}

/// The certificates (DER) of a PEM file or bundle. Anything that is not
/// exactly certificates is refused as a whole.
///
/// # Errors
/// See [`CaError`].
pub fn parse_ca_pem(pem: &[u8]) -> Result<Vec<Vec<u8>>, CaError> {
    if pem.len() > MAX_PEM_BYTES {
        return Err(CaError::TooBig);
    }
    if pem.windows(11).any(|w| w == b"PRIVATE KEY") {
        return Err(CaError::PrivateKey);
    }
    let mut out: Vec<Vec<u8>> = Vec::new();
    for item in CertificateDer::pem_slice_iter(pem) {
        let cert = item.map_err(|_| CaError::Invalid)?;
        if cert.len() > MAX_CERT_DER {
            return Err(CaError::TooBig);
        }
        if out.len() >= MAX_CA_CERTS {
            return Err(CaError::TooMany);
        }
        // A trust anchor must parse (subject, public key).
        RootCertStore::empty()
            .add(cert.clone())
            .map_err(|_| CaError::Invalid)?;
        out.push(cert.as_ref().to_vec());
    }
    if out.is_empty() {
        return Err(CaError::Empty);
    }
    Ok(out)
}

/// The SHA-256 of a certificate, as `AA:BB:..` (what a person compares).
#[must_use]
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// A certificate as a PEM block.
#[must_use]
pub fn pem_of(der: &[u8]) -> String {
    let b64 = STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

static EXTRA_ROOTS: RwLock<Vec<Vec<u8>>> = RwLock::new(Vec::new());

/// Sets the roots (DER) every TLS client of this process trusts besides the
/// system's. Beyond the caps the rest is dropped.
pub fn set_extra_roots(roots: Vec<Vec<u8>>) {
    let mut total = 0;
    let kept: Vec<Vec<u8>> = roots
        .into_iter()
        .filter(|d| d.len() <= MAX_CERT_DER)
        .take(MAX_CA_CERTS)
        .take_while(|d| {
            total += d.len();
            total <= MAX_CA_DER_TOTAL
        })
        .collect();
    *EXTRA_ROOTS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = kept;
}

/// The roots of [`set_extra_roots`].
#[must_use]
pub fn extra_roots() -> Vec<Vec<u8>> {
    EXTRA_ROOTS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// How connections find the proxy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProxyMode {
    /// The environment (`HTTPS_PROXY`, `NO_PROXY`), as every program does.
    #[default]
    System,
    /// No proxy, whatever the environment says.
    Direct,
    /// A setting that does not check out: every connection fails (it must
    /// never fall back to a direct connection).
    Blocked,
    /// This proxy (`scheme://host:port`, see [`check_proxy_url`]).
    Manual {
        url: String,
        no_proxy: String,
        /// Credentials are in the secret store.
        auth: bool,
    },
}

/// What the own CA and proxy settings come to for a process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetConf {
    pub extra_roots: Vec<Vec<u8>>,
    pub proxy: ProxyMode,
    /// The policy (`require_proxy`): a connection that would go direct is refused instead.
    pub require_proxy: bool,
}

/// Why a proxy setting is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyError {
    /// Not `http://` or `https://` with a host.
    Url,
    /// Credentials in the address, a path, a query: only `scheme://host:port`.
    Extra,
    /// Credentials over plain HTTP.
    CredentialsNeedHttps,
    /// The exception list has characters that do not belong in it.
    NoProxy,
}

impl ProxyError {
    #[must_use]
    pub fn text_key(self) -> &'static str {
        match self {
            Self::Url => "net-error-proxy-url",
            Self::Extra => "net-error-proxy-extra",
            Self::CredentialsNeedHttps => "net-error-proxy-https",
            Self::NoProxy => "net-error-proxy-no-proxy",
        }
    }
}

/// The proxy address in its stored form `scheme://host:port` (the port is
/// always explicit).
///
/// # Errors
/// See [`ProxyError`].
pub fn check_proxy_url(text: &str, with_credentials: bool) -> Result<String, ProxyError> {
    let t = text.trim();
    if t.len() > 300 {
        return Err(ProxyError::Url);
    }
    let url = url::Url::parse(t).map_err(|_| ProxyError::Url)?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return Err(ProxyError::Url);
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.path(), "" | "/")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ProxyError::Extra);
    }
    if with_credentials && url.scheme() != "https" {
        return Err(ProxyError::CredentialsNeedHttps);
    }
    let host = url.host_str().unwrap_or_default();
    let port = url.port_or_known_default().ok_or(ProxyError::Url)?;
    let normal = format!("{}://{host}:{port}", url.scheme());
    // The stored form is checked again on every read; punycode and the port can make it
    // longer than the text, and a form that fails then would block the proxy silently.
    if normal.len() > 300 {
        return Err(ProxyError::Url);
    }
    Ok(normal)
}

/// A `NO_PROXY` list: host names, suffixes, addresses and networks, comma
/// separated; at most 1000 characters.
///
/// # Errors
/// [`ProxyError::NoProxy`].
pub fn check_no_proxy(text: &str) -> Result<String, ProxyError> {
    let t = text.trim();
    let ok = t.len() <= 1000
        && t.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'.' | b'-' | b'_' | b':' | b'*' | b'/' | b',' | b' ' | b'[' | b']'
                )
        });
    if ok {
        Ok(t.to_string())
    } else {
        Err(ProxyError::NoProxy)
    }
}

impl NetConf {
    /// Puts the settings into the options of a host.
    pub fn to_options(&self, options: &mut BTreeMap<String, String>) {
        if !self.extra_roots.is_empty() {
            let list: Vec<String> = self
                .extra_roots
                .iter()
                .map(|d| STANDARD.encode(d))
                .collect();
            options.insert(OPT_EXTRA_CA.into(), list.join(","));
        }
        if self.require_proxy {
            options.insert(OPT_REQUIRE_PROXY.into(), "true".into());
        }
        match &self.proxy {
            ProxyMode::System => {}
            // A value that no proxy check accepts: `from_options` reads it back as blocked.
            ProxyMode::Blocked => {
                options.insert(OPT_PROXY.into(), "blocked".into());
            }
            ProxyMode::Direct => {
                options.insert(OPT_PROXY.into(), "direct".into());
            }
            ProxyMode::Manual {
                url,
                no_proxy,
                auth,
            } => {
                options.insert(OPT_PROXY.into(), url.clone());
                if !no_proxy.is_empty() {
                    options.insert(OPT_NO_PROXY.into(), no_proxy.clone());
                }
                if *auth {
                    options.insert(OPT_PROXY_AUTH.into(), "true".into());
                }
            }
        }
    }

    /// The settings in the options of a host. What does not check out is
    /// dropped (no proxy, no extra root), never half applied.
    #[must_use]
    pub fn from_options(options: &BTreeMap<String, String>) -> Self {
        let mut roots = Vec::new();
        if let Some(list) = options
            .get(OPT_EXTRA_CA)
            .filter(|l| l.len() <= MAX_CA_DER_TOTAL * 2)
        {
            for item in list.split(',').take(MAX_CA_CERTS) {
                let Ok(der) = STANDARD.decode(item) else {
                    break;
                };
                if der.len() > MAX_CERT_DER
                    || RootCertStore::empty()
                        .add(CertificateDer::from(der.clone()))
                        .is_err()
                {
                    break;
                }
                roots.push(der);
            }
        }
        let proxy = match options.get(OPT_PROXY).map(String::as_str) {
            None => ProxyMode::System,
            Some("direct") => ProxyMode::Direct,
            Some(url) => {
                let auth = options.get(OPT_PROXY_AUTH).is_some_and(|v| v == "true");
                match (
                    check_proxy_url(url, auth),
                    check_no_proxy(options.get(OPT_NO_PROXY).map_or("", String::as_str)),
                ) {
                    (Ok(url), Ok(no_proxy)) => ProxyMode::Manual {
                        url,
                        no_proxy,
                        auth,
                    },
                    // A broken setting must not let traffic bypass the proxy:
                    // the proxy of the setting stays, without the exceptions.
                    (Ok(url), Err(_)) => ProxyMode::Manual {
                        url,
                        no_proxy: String::new(),
                        auth,
                    },
                    _ => ProxyMode::Blocked,
                }
            }
        };
        Self {
            extra_roots: roots,
            proxy,
            require_proxy: options.get(OPT_REQUIRE_PROXY).is_some_and(|v| v == "true"),
        }
    }

    /// The port of the proxy the sandbox of a host has to allow.
    #[must_use]
    pub fn proxy_port(&self) -> Option<u16> {
        match &self.proxy {
            ProxyMode::Manual { url, .. } => url::Url::parse(url).ok()?.port_or_known_default(),
            _ => None,
        }
    }

    /// The environment variables the setting means (`None`: remove), for
    /// libraries that read the proxy from the environment. `credentials` is
    /// `user:password` from the secret store.
    #[must_use]
    pub fn env(&self, credentials: Option<&str>) -> Vec<(&'static str, Option<String>)> {
        const ALL: [&str; 8] = [
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
        ];
        match &self.proxy {
            ProxyMode::System => Vec::new(),
            // Every address goes to a proxy that does not exist; the exceptions and a
            // catch-all of the surroundings must not lead around it.
            ProxyMode::Blocked => ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]
                .iter()
                .map(|k| {
                    (
                        *k,
                        Some("http://proxy-setting-invalid.invalid:9".to_string()),
                    )
                })
                .chain(
                    ["ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy"]
                        .iter()
                        .map(|k| (*k, None)),
                )
                .collect(),
            ProxyMode::Direct => ALL.iter().map(|k| (*k, None)).collect(),
            ProxyMode::Manual {
                url,
                no_proxy,
                auth,
            } => {
                let with_credentials = match (auth, credentials, url::Url::parse(url)) {
                    (true, Some(c), Ok(mut u)) => {
                        let (user, pass) = c.split_once(':').unwrap_or((c, ""));
                        // The setters leave `%` as it is, yet every reader of the variable
                        // percent-decodes the user and password: `%` must go in as `%25`.
                        let _ = u.set_username(&user.replace('%', "%25"));
                        let _ = u.set_password(Some(&pass.replace('%', "%25")));
                        u.as_str().trim_end_matches('/').to_string()
                    }
                    _ => url.clone(),
                };
                let mut v: Vec<(&'static str, Option<String>)> = Vec::new();
                for k in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
                    v.push((k, Some(with_credentials.clone())));
                }
                for k in ["ALL_PROXY", "all_proxy"] {
                    v.push((k, None));
                }
                for k in ["NO_PROXY", "no_proxy"] {
                    v.push((k, (!no_proxy.is_empty()).then(|| no_proxy.clone())));
                }
                v
            }
        }
    }
}
