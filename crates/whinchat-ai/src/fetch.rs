//! The HTTPS download behind the "Download model" button. It runs only after the person
//! clicked and saw the host, the size and the checksums.
//!
//! What a request must pass:
//!
//! 1. The address: `https`, the default port, a host name (no address literal), no
//!    credentials, and exactly the host of the registry entry (`origin`).
//! 2. The name is resolved here and **every** address of the answer must be a public one
//!    (`whinchat_plugin_net::addr::is_public`); the connection goes to those addresses only
//!    (pinned), with the name as TLS server name. TLS 1.2 or newer, the application's trust
//!    store, no way to switch the check off.
//! 3. A redirect is followed only to the same host (same checks again), at most
//!    [`MAX_REDIRECTS`] times. No cookies, no proxy, no referrer.
//! 4. Status 200, no `Content-Encoding`, at most `max` bytes (a longer body ends the transfer
//!    before it is stored), and a total time limit.

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use url::{Host, Url};
use whinchat_plugin_net::addr::is_public;
use whinchat_plugin_net::{Resolve, SystemResolver};

pub const MAX_REDIRECTS: usize = 3;
const MAX_HEADER_COUNT: usize = 64;
const MAX_ADDRS: usize = 16;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// One file with its redirects.
const TOTAL_TIMEOUT: Duration = Duration::from_mins(20);
const USER_AGENT: &str = "whinchat-model-download";

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Where the bytes go.
pub type Sink<'a> = &'a mut (dyn FnMut(&[u8]) -> io::Result<()> + Send);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchError {
    /// The address (or a redirect) breaks the rules.
    Url,
    /// The name resolves to an address that may not be contacted.
    Blocked,
    /// The server answered with more than `max` bytes.
    TooLarge,
    /// The server answered something else than 200.
    Status(u16),
    /// A redirect to another host, too many redirects, or a bad redirect.
    Redirect,
    /// No connection, bad certificate, the transfer ended early, a compressed answer.
    Network,
    Timeout,
    /// The sink failed (disk).
    Io,
}

/// One request that reached a server (for the connection log): the host, never the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub host: String,
    pub bytes_in: u64,
}

pub type LogFn = Arc<dyn Fn(Contact) + Send + Sync>;

/// A source of bytes. The model manager works with this trait, so its tests can use a fake.
pub trait Fetch: Send + Sync {
    /// Streams the body of `url` into `sink`; the host of `url` is the only host that is
    /// contacted. Returns the number of bytes.
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        max: u64,
        sink: Sink<'a>,
    ) -> BoxFuture<'a, Result<u64, FetchError>>;
}

pub struct HttpsFetcher {
    resolver: Arc<dyn Resolve>,
    log: OnceLock<LogFn>,
    pub(crate) total: Duration,
    #[cfg(test)]
    pub(crate) knobs: Option<Knobs>,
}

/// Test builds only: a loopback server instead of port 443, the test authority as a trusted
/// root, and a map from the (public) address that was checked to the address dialled.
#[cfg(test)]
pub(crate) struct Knobs {
    pub port: u16,
    pub ca_der: Vec<u8>,
    pub dial: std::collections::HashMap<IpAddr, IpAddr>,
}

enum Hop {
    Done(u64),
    Redirect(String),
}

impl HttpsFetcher {
    pub fn new() -> Self {
        Self::with(Arc::new(SystemResolver))
    }

    pub fn with(resolver: Arc<dyn Resolve>) -> Self {
        Self {
            resolver,
            log: OnceLock::new(),
            total: TOTAL_TIMEOUT,
            #[cfg(test)]
            knobs: None,
        }
    }

    /// Where the connection log lines go (set once).
    pub fn set_log(&self, f: LogFn) {
        let _ = self.log.set(f);
    }

    async fn run(&self, url: &str, max: u64, sink: Sink<'_>) -> Result<u64, FetchError> {
        let first = checked(url, None)?;
        let origin = first
            .host_str()
            .ok_or(FetchError::Url)?
            .to_ascii_lowercase();
        let mut url = first;
        for _ in 0..=MAX_REDIRECTS {
            match self.hop(&url, max, sink).await? {
                Hop::Done(n) => return Ok(n),
                Hop::Redirect(location) => {
                    let next = url.join(&location).map_err(|_| FetchError::Redirect)?;
                    // Only the host of the registry entry; the same rules again.
                    url = checked(next.as_str(), Some(&origin)).map_err(|e| match e {
                        FetchError::Url => FetchError::Redirect,
                        other => other,
                    })?;
                }
            }
        }
        Err(FetchError::Redirect)
    }

    async fn hop(&self, url: &Url, max: u64, sink: Sink<'_>) -> Result<Hop, FetchError> {
        let host = url.host_str().ok_or(FetchError::Url)?;
        let found = self
            .resolver
            .resolve(host)
            .await
            .map_err(|_| FetchError::Network)?;
        if found.is_empty() {
            return Err(FetchError::Network);
        }
        // Every address is checked: a name that mixes public and private addresses is refused.
        if !found.iter().all(|a| is_public(*a)) {
            return Err(FetchError::Blocked);
        }
        let pinned: Vec<SocketAddr> = found
            .iter()
            .take(MAX_ADDRS)
            .map(|ip| SocketAddr::new(self.dial(*ip), 443))
            .collect();
        let mut bytes_in = 0u64;
        let result = self
            .request(url, host, &pinned, max, sink, &mut bytes_in)
            .await;
        if let Some(log) = self.log.get() {
            log(Contact {
                host: host.to_string(),
                bytes_in,
            });
        }
        result
    }

    async fn request(
        &self,
        url: &Url,
        host: &str,
        pinned: &[SocketAddr],
        max: u64,
        sink: Sink<'_>,
        bytes_in: &mut u64,
    ) -> Result<Hop, FetchError> {
        whinchat_tls::install_default();
        let builder = reqwest::Client::builder()
            .no_proxy()
            .resolve_to_addrs(host, pinned)
            .http1_only()
            .http1_max_headers(MAX_HEADER_COUNT)
            .no_gzip()
            .user_agent(USER_AGENT)
            .https_only(true)
            .tls_version_min(reqwest::tls::Version::TLS_1_2)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(self.total)
            .pool_max_idle_per_host(0);
        let (builder, target) = self.test_hooks(builder, url);
        let client = builder.build().map_err(|_| FetchError::Network)?;
        let mut response = client
            .get(target)
            .header("Accept-Encoding", "identity")
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    FetchError::Timeout
                } else {
                    FetchError::Network
                }
            })?;
        if response
            .headers()
            .get_all("content-encoding")
            .iter()
            .any(|v| !v.as_bytes().is_empty() && !v.as_bytes().eq_ignore_ascii_case(b"identity"))
        {
            return Err(FetchError::Network);
        }
        let status = response.status().as_u16();
        match status {
            200 => {}
            301 | 302 | 303 | 307 | 308 => {
                let mut all = response.headers().get_all("location").iter();
                return match (all.next(), all.next()) {
                    (Some(one), None) => one
                        .to_str()
                        .map(|s| Hop::Redirect(s.to_string()))
                        .map_err(|_| FetchError::Redirect),
                    _ => Err(FetchError::Redirect),
                };
            }
            other => return Err(FetchError::Status(other)),
        }
        if response.content_length().is_some_and(|n| n > max) {
            return Err(FetchError::TooLarge);
        }
        let mut total = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(|e| {
            if e.is_timeout() {
                FetchError::Timeout
            } else {
                FetchError::Network
            }
        })? {
            *bytes_in += chunk.len() as u64;
            total += chunk.len() as u64;
            if total > max {
                return Err(FetchError::TooLarge);
            }
            sink(&chunk).map_err(|_| FetchError::Io)?;
        }
        Ok(Hop::Done(total))
    }

    #[cfg(not(test))]
    #[allow(clippy::unused_self)]
    fn dial(&self, ip: IpAddr) -> IpAddr {
        ip
    }

    #[cfg(test)]
    fn dial(&self, ip: IpAddr) -> IpAddr {
        self.knobs
            .as_ref()
            .and_then(|k| k.dial.get(&ip).copied())
            .unwrap_or(ip)
    }

    #[cfg(not(test))]
    #[allow(clippy::unused_self)]
    fn test_hooks(&self, b: reqwest::ClientBuilder, url: &Url) -> (reqwest::ClientBuilder, Url) {
        (b, url.clone())
    }

    #[cfg(test)]
    fn test_hooks(&self, b: reqwest::ClientBuilder, url: &Url) -> (reqwest::ClientBuilder, Url) {
        let mut target = url.clone();
        let Some(k) = &self.knobs else {
            return (b, target);
        };
        target.set_port(Some(k.port)).unwrap();
        let ca = reqwest::Certificate::from_der(&k.ca_der).unwrap();
        (b.add_root_certificate(ca), target)
    }
}

impl Default for HttpsFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Fetch for HttpsFetcher {
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        max: u64,
        sink: Sink<'a>,
    ) -> BoxFuture<'a, Result<u64, FetchError>> {
        Box::pin(async move {
            tokio::time::timeout(self.total, self.run(url, max, sink))
                .await
                .unwrap_or(Err(FetchError::Timeout))
        })
    }
}

/// The rules for an address; `origin` is the one host a redirect may lead to.
///
/// FUZZ: entry point (`ai_url`, together with the registry).
pub fn checked(url: &str, origin: Option<&str>) -> Result<Url, FetchError> {
    let u = Url::parse(url).map_err(|_| FetchError::Url)?;
    let ok = u.scheme() == "https"
        && u.username().is_empty()
        && u.password().is_none()
        && u.port().is_none()
        && u.fragment().is_none()
        && matches!(u.host(), Some(Host::Domain(d)) if d.contains('.'))
        && url.len() <= 2048;
    if !ok {
        return Err(FetchError::Url);
    }
    let host = u.host_str().ok_or(FetchError::Url)?;
    if origin.is_some_and(|o| !host.eq_ignore_ascii_case(o)) {
        return Err(FetchError::Url);
    }
    Ok(u)
}

#[cfg(test)]
mod rules {
    use super::*;

    #[test]
    fn the_address_rules() {
        assert!(checked("https://models.example.invalid/a/b.bin", None).is_ok());
        for bad in [
            "http://models.example.invalid/a",
            "https://127.0.0.1/a",
            "https://[::1]/a",
            "https://user:pw@models.example.invalid/a",
            "https://models.example.invalid:8443/a",
            "https://models.example.invalid/a#x",
            "ftp://models.example.invalid/a",
            "file:///etc/passwd",
            "https:///a",
            "https://2130706433/a",
            "",
        ] {
            assert_eq!(checked(bad, None), Err(FetchError::Url), "{bad}");
        }
        assert!(
            checked(
                "https://MODELS.example.invalid/a",
                Some("models.example.invalid")
            )
            .is_ok()
        );
        assert_eq!(
            checked(
                "https://other.example.invalid/a",
                Some("models.example.invalid")
            ),
            Err(FetchError::Url)
        );
    }
}
