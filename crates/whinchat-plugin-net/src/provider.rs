use std::future::Future;
use std::io;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use url::Url;
use whinchat_plugins::host::check_url;

use crate::egress::{Egress, Refusal};
use crate::limits::{Gate, Limits};
use crate::redirect::{MAX_REDIRECTS, next_hop};

/// Most body bytes ever returned, whatever the caller asks for.
pub const MAX_BODY: usize = 128 * 1024;
/// Most bytes of response headers accepted.
pub const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_HEADER_COUNT: usize = 64;
const DNS_TIMEOUT: Duration = Duration::from_secs(4);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// One request with all its redirects.
const TOTAL_TIMEOUT: Duration = Duration::from_secs(10);
const USER_AGENT: &str = "whinchat-plugin";

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Name to addresses. The tests plug in a fake; the application uses [`SystemResolver`].
pub trait Resolve: Send + Sync {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, io::Result<Vec<IpAddr>>>;
}

/// The operating system's resolver.
pub struct SystemResolver;

impl Resolve for SystemResolver {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, io::Result<Vec<IpAddr>>> {
        Box::pin(async move {
            let found = tokio::time::timeout(DNS_TIMEOUT, tokio::net::lookup_host((host, 443)))
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
            Ok(found.map(|a| a.ip()).collect())
        })
    }
}

/// One request that reached a server (for the connection log): the host, never the URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub plugin: String,
    pub host: String,
    /// Length of the request URL (path and query are what the plugin was handed to send).
    pub bytes_out: u64,
    pub bytes_in: u64,
}

pub type LogFn = Arc<dyn Fn(Contact) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fail {
    /// The URL (or a redirect) breaks the rules.
    Url,
    /// Rate limit or too many requests under way.
    Limit,
    /// The name resolves to an address that may not be contacted, or the policy names the host.
    Blocked,
    /// The proxy setting does not check out, or the policy demands a proxy and none applies:
    /// nothing was connected (never a direct connection instead).
    Proxy,
    TooLarge,
    /// Anything else: no answer, bad status, bad certificate, compression, time.
    Failed,
}

pub struct Request<'a> {
    pub plugin: &'a str,
    /// The hosts the user granted.
    pub hosts: &'a [String],
    pub url: &'a [u8],
    /// What the caller can take; capped at [`MAX_BODY`].
    pub max_bytes: usize,
}

pub struct PluginHttp {
    pub(crate) resolver: Arc<dyn Resolve>,
    pub(crate) gate: Arc<Gate>,
    log: OnceLock<LogFn>,
    /// The settings the connections are made under; `None`: those of the process.
    egress: Option<Egress>,
    /// The limit for one request with its redirects (shorter in tests).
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

/// Which URLs a request may visit: exactly the granted hosts (plugins), or any public
/// `https` host (link previews, see `open.rs`).
#[derive(Clone, Copy)]
pub(crate) enum Scope<'a> {
    Hosts(&'a [String]),
    Open,
}

/// What a request expects of its answer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Expect {
    Any,
    Html,
    Image,
}

/// How one request is made and read.
#[derive(Clone, Copy)]
pub(crate) struct Spec {
    pub max: usize,
    /// Read at most `max` bytes and stop (a page head) instead of refusing a longer answer.
    pub truncate: bool,
    pub expect: Expect,
    pub user_agent: &'static str,
    pub accept: Option<&'static str>,
}

pub(crate) struct Answer {
    pub body: Vec<u8>,
    /// The URL of the last hop.
    pub url: Url,
}

enum Hop {
    Body(Vec<u8>),
    Redirect(Vec<u8>),
}

impl PluginHttp {
    pub fn new() -> Self {
        Self::with(Arc::new(SystemResolver), Limits::default())
    }

    pub fn with(resolver: Arc<dyn Resolve>, limits: Limits) -> Self {
        Self {
            resolver,
            gate: Gate::new(limits),
            log: OnceLock::new(),
            egress: None,
            total: TOTAL_TIMEOUT,
            #[cfg(test)]
            knobs: None,
        }
    }

    /// Connections under these settings instead of the process's own (`Egress::current`).
    #[must_use]
    pub fn with_egress(mut self, egress: Egress) -> Self {
        self.egress = Some(egress);
        self
    }

    /// Where the connection log lines go (set once; a second call is ignored).
    pub fn set_log(&self, f: LogFn) {
        let _ = self.log.set(f);
    }

    /// One GET with the rules of the crate documentation.
    pub async fn get(&self, req: Request<'_>) -> Result<Vec<u8>, Fail> {
        let check = |url: &[u8]| check_url(url, req.hosts).map_err(|_| Fail::Url);
        let first = check(req.url)?;
        let _slot = self
            .gate
            .enter(req.plugin, Instant::now())
            .map_err(|_| Fail::Limit)?;
        let spec = Spec {
            max: req.max_bytes.min(MAX_BODY),
            truncate: false,
            expect: Expect::Any,
            user_agent: USER_AGENT,
            accept: None,
        };
        let run = self.follow(req.plugin, Scope::Hosts(req.hosts), spec, first);
        tokio::time::timeout(self.total, run)
            .await
            .unwrap_or(Err(Fail::Failed))
            .map(|a| a.body)
    }

    /// All hops of one request: the URL and every redirect pass the rules of `scope`, and
    /// every hop is resolved, checked and pinned on its own.
    pub(crate) async fn follow(
        &self,
        client: &str,
        scope: Scope<'_>,
        spec: Spec,
        first: Url,
    ) -> Result<Answer, Fail> {
        let mut url = first;
        for _ in 0..=MAX_REDIRECTS {
            match self.hop(client, &url, spec).await? {
                Hop::Body(body) => return Ok(Answer { body, url }),
                Hop::Redirect(location) => {
                    url = match scope {
                        Scope::Hosts(hosts) => next_hop(&url, &location, hosts),
                        Scope::Open => crate::open::next_hop_open(&url, &location),
                    }
                    .ok_or(Fail::Url)?;
                }
            }
        }
        // The last allowed request was a redirect again.
        Err(Fail::Failed)
    }

    /// One request to one host: the checks and the way of the connection (`Egress`), then
    /// connect and read.
    async fn hop(&self, client: &str, url: &Url, spec: Spec) -> Result<Hop, Fail> {
        let host = url.host_str().ok_or(Fail::Url)?;
        let mut bytes_in = 0u64;
        let result = self.request(url, spec, &mut bytes_in).await;
        // A request the checks refused reached no server and is not logged.
        if !matches!(result, Err(Fail::Url | Fail::Blocked | Fail::Proxy))
            && let Some(log) = self.log.get()
        {
            log(Contact {
                plugin: client.to_string(),
                host: host.to_string(),
                bytes_out: url.as_str().len() as u64,
                bytes_in,
            });
        }
        result
    }

    async fn request(&self, url: &Url, spec: Spec, bytes_in: &mut u64) -> Result<Hop, Fail> {
        whinchat_tls::install_default();
        let builder = reqwest::Client::builder()
            .http1_only()
            .http1_max_headers(MAX_HEADER_COUNT)
            .no_gzip()
            .user_agent(spec.user_agent)
            .https_only(true)
            .tls_version_min(reqwest::tls::Version::TLS_1_2)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(self.total)
            .pool_max_idle_per_host(0);
        let (builder, target) = self.test_hooks(builder, url);
        // Direct: resolved, checked and pinned here. Through a proxy: the name is checked here
        // and the proxy resolves it. Either way the client has no other way to the host.
        let egress = self.egress.clone().unwrap_or_else(Egress::current);
        let (builder, _via) = egress
            .connect(builder, url, &*self.resolver, &|ip| self.dial(ip))
            .await
            .map_err(|r| match r {
                Refusal::Name => Fail::Url,
                Refusal::Denied | Refusal::Address => Fail::Blocked,
                Refusal::Resolve => Fail::Failed,
                Refusal::Setting | Refusal::ProxyRequired => Fail::Proxy,
            })?;
        let client = builder.build().map_err(|_| Fail::Failed)?;
        let mut get = client.get(target).header("Accept-Encoding", "identity");
        if let Some(accept) = spec.accept {
            get = get.header("Accept", accept);
        }
        let mut response = get.send().await.map_err(|_| Fail::Failed)?;
        let headers = response.headers();
        let header_bytes: usize = headers
            .iter()
            .map(|(k, v)| k.as_str().len() + v.len() + 4)
            .sum();
        if header_bytes > MAX_HEADER_BYTES {
            return Err(Fail::Failed);
        }
        if headers
            .get_all("content-encoding")
            .iter()
            .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity") && !v.as_bytes().is_empty())
        {
            return Err(Fail::Failed);
        }
        match response.status().as_u16() {
            200 => {}
            301 | 302 | 303 | 307 | 308 => {
                let mut all = headers.get_all("location").iter();
                return match (all.next(), all.next()) {
                    (Some(one), None) => Ok(Hop::Redirect(one.as_bytes().to_vec())),
                    _ => Err(Fail::Failed),
                };
            }
            _ => return Err(Fail::Failed),
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        if !crate::open::type_matches(spec.expect, content_type.as_deref()) {
            return Err(Fail::Failed);
        }
        let max = spec.max;
        if !spec.truncate && response.content_length().is_some_and(|n| n > max as u64) {
            return Err(Fail::TooLarge);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Fail::Failed)? {
            *bytes_in += chunk.len() as u64;
            if body.len() + chunk.len() > max {
                if spec.truncate {
                    // The rest of the page is not read; the connection ends with the client.
                    body.extend_from_slice(&chunk[..max - body.len()]);
                    break;
                }
                return Err(Fail::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Hop::Body(body))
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

impl Default for PluginHttp {
    fn default() -> Self {
        Self::new()
    }
}
