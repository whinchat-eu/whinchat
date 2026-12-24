// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Network plumbing shared by the app's HTTP requests: timing logs for
//! requests, new connections and token mints (TASK-0458).
//!
//! Everything here logs at debug level under the `ost_net` target
//! (`RUST_LOG=warn,ost_net=debug`), and never a token: a request is named
//! by its method, host and the first segments of its path (no query), a
//! token mint by its scope.

use std::future::Future;
use std::pin::Pin;
use std::sync::PoisonError;
use std::task::{Context, Poll};
use std::time::Instant;

/// The log target of every timing line here.
pub const TARGET: &str = "ost_net";

/// How many connections the counted clients of the current instance have
/// opened so far (the counters belong to its
/// [`Guard`](crate::security::Guard)).
pub fn connections() -> u64 {
    crate::security::Guard::current().connections()
}

/// Whether the timing logs are on (debug level for [`TARGET`]).
pub fn timing() -> bool {
    tracing::enabled!(target: TARGET, tracing::Level::DEBUG)
}

/// A request named for the log: method, host and up to six path
/// segments, with ids (anything with `:`, `@` or `%`, or long) as `…`;
/// never the query (it can carry a token).
pub fn describe(method: &reqwest::Method, url: &reqwest::Url) -> String {
    let path: Vec<&str> = url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .take(6)
        .map(|s| {
            if s.len() > 24 || s.contains([':', '@', '%']) {
                "…"
            } else {
                s
            }
        })
        .collect();
    format!(
        "{method} {}/{}",
        url.host_str().unwrap_or_default(),
        path.join("/")
    )
}

/// The connector layer that counts and times new connections
/// (`reqwest::ClientBuilder::connector_layer`). A request that opens no
/// connection went over one kept from before. It counts for the guard its
/// [`GuardLayer`] asks, so the number is the account's own.
#[derive(Clone)]
pub struct ConnectionLog {
    source: Source,
}

impl ConnectionLog {
    /// The log of the guard that `layer` asks.
    #[must_use]
    pub fn of(layer: &GuardLayer) -> Self {
        Self {
            source: layer.source.clone(),
        }
    }
}

impl<S> tower_layer::Layer<S> for ConnectionLog {
    type Service = ConnectionLogService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ConnectionLogService {
            inner,
            source: self.source.clone(),
        }
    }
}

#[derive(Clone)]
pub struct ConnectionLogService<S> {
    inner: S,
    source: Source,
}

impl<S, R> tower_service::Service<R> for ConnectionLogService<S>
where
    S: tower_service::Service<R>,
    S::Future: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: R) -> Self::Future {
        let started = Instant::now();
        let fut = self.inner.call(req);
        let source = self.source.clone();
        Box::pin(async move {
            let r = fut.await;
            if r.is_ok() {
                let n = source.guard().map_or(0, |g| g.count_connection());
                tracing::debug!(
                    target: TARGET,
                    connection = n,
                    ms = started.elapsed().as_millis() as u64,
                    "new connection (TCP and TLS)"
                );
            } else {
                tracing::debug!(
                    target: TARGET,
                    ms = started.elapsed().as_millis() as u64,
                    "connection failed"
                );
            }
            r
        })
    }
}

/// The connector layer that holds every new connection to the
/// [`Guard`](crate::security::Guard) of the instance it was made for: a
/// connection without TLS (unless the policy allows it), to a host that is
/// not in the data sheet or to a host of a feature that is switched off is
/// refused with a [`Refusal`](crate::security::Refusal) before it is opened.
/// A connection that is open but whose TLS handshake did not negotiate the
/// post-quantum key exchange the policy asks for is refused right after the
/// handshake, before hyper writes any request to it: the layer runs the
/// inner connector inside [`whinchat_tls::observed`] and hands what the
/// handshake negotiated to [`Guard::connected`](crate::security::Guard::connected),
/// which also keeps it as the host's latest. Any other is
/// logged as [`TrafficRecord`](whinchat_protocol::TrafficRecord)s: one when
/// it opens (0 bytes) and one when it closes, with the bytes it carried
/// (see [`crate::tcp_stats`] for where the counts come from). This is the
/// one place HTTP connections are decided and logged (the WebSocket's is
/// [`crate::trouter::websocket::connect_with_timeout`], which asks the same
/// guard).
///
/// The guard is resolved when a connection is made, from the instance the
/// layer was made for, not from the task that happens to run it: hyper
/// finishes some connections on tasks of its own, which carry no instance.
#[derive(Clone)]
pub struct GuardLayer {
    source: Source,
    /// Close the connection once its handshake is checked and seen (see
    /// [`Self::handshake_only`]).
    handshake_only: bool,
}

/// What a [`GuardLayer::handshake_only`] connection fails with: nothing was
/// sent over it.
#[derive(Debug)]
pub struct HandshakeOnly;

impl std::fmt::Display for HandshakeOnly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the connection was closed after its TLS handshake")
    }
}

impl std::error::Error for HandshakeOnly {}

/// Where a layer finds its guard.
#[derive(Clone)]
enum Source {
    Guard(crate::security::Guard),
    Instance(std::sync::Weak<crate::instance::Instance>),
}

impl Source {
    /// The guard now; `None` when the instance is gone (nothing is
    /// connected then).
    fn guard(&self) -> Option<crate::security::Guard> {
        match self {
            Self::Guard(g) => Some(g.clone()),
            Self::Instance(i) => i.upgrade().map(|i| i.run(crate::security::Guard::current)),
        }
    }
}

impl GuardLayer {
    /// A layer that asks `guard` (tests).
    #[must_use]
    pub fn fixed(guard: crate::security::Guard) -> Self {
        Self {
            source: Source::Guard(guard),
            handshake_only: false,
        }
    }

    /// A layer that asks `guard` like [`Self::fixed`] and then closes every
    /// connection it opened, after the TLS handshake and before the
    /// request: the client's request fails with [`HandshakeOnly`] and the
    /// guard holds what the handshake negotiated
    /// ([`Guard::latest_handshake`](crate::security::Guard::latest_handshake)).
    #[must_use]
    pub fn handshake_only(guard: crate::security::Guard) -> Self {
        Self {
            handshake_only: true,
            ..Self::fixed(guard)
        }
    }

    /// A layer that asks the guard of the current instance (see
    /// [`crate::instance`]), whichever task connects.
    #[must_use]
    pub fn for_current_instance() -> Self {
        Self {
            source: Source::Instance(std::sync::Arc::downgrade(
                &crate::instance::Instance::current(),
            )),
            handshake_only: false,
        }
    }
}

impl<S> tower_layer::Layer<S> for GuardLayer {
    type Service = GuardService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        GuardService {
            inner,
            source: self.source.clone(),
            handshake_only: self.handshake_only,
        }
    }
}

#[derive(Clone)]
pub struct GuardService<S> {
    inner: S,
    source: Source,
    handshake_only: bool,
}

/// How often the open connections' counters are read for their closing
/// records.
#[cfg(not(test))]
const WATCH_EVERY: std::time::Duration = std::time::Duration::from_millis(250);
#[cfg(test)]
const WATCH_EVERY: std::time::Duration = std::time::Duration::from_millis(20);

/// A connection that waits for its closing record.
struct Watched {
    guard: crate::security::Guard,
    host: String,
    local: std::net::SocketAddr,
    remote: std::net::SocketAddr,
    /// The counts at the last look (sent, received).
    last: (u64, u64),
}

/// The connections of one account's guard that wait for their closing
/// record, and whether its watcher thread runs.
#[derive(Default)]
pub(crate) struct Watching {
    list: Vec<Watched>,
    /// A watcher thread is running.
    running: bool,
}

#[cfg(test)]
impl Watching {
    /// How many connections wait, and whether the watcher thread runs.
    pub(crate) fn state(&self) -> (usize, bool) {
        (self.list.len(), self.running)
    }
}

/// Logs the opening of the connection `local` to `remote` (0 bytes) and,
/// when the kernel says it is over, its closing with the bytes it last
/// counted. One thread looks at all open connections together every
/// [`WATCH_EVERY`] (one pass over the process's descriptors, off the async
/// runtime), so the cost does not grow with the number of connections times
/// the number of descriptors. A connection that lives less than one round
/// closes with the counts of its last look, which may be 0.
pub(crate) fn watch_until_closed(
    guard: crate::security::Guard,
    host: String,
    local: std::net::SocketAddr,
    remote: std::net::SocketAddr,
) {
    guard.record(&host, 0, 0);
    let watcher = guard.clone();
    let mut w = watcher
        .watching()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    w.list.push(Watched {
        guard,
        host,
        local,
        remote,
        last: (0, 0),
    });
    if !w.running {
        w.running = std::thread::Builder::new()
            .name("whinchat-connection-watch".into())
            .spawn({
                let watcher = watcher.clone();
                move || watch_loop(&watcher)
            })
            .is_ok();
    }
}

fn watch_loop(guard: &crate::security::Guard) {
    loop {
        std::thread::sleep(WATCH_EVERY);
        let wanted: Vec<_> = {
            let mut w = guard
                .watching()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if w.list.is_empty() {
                w.running = false;
                return;
            }
            w.list.iter().map(|c| (c.local, c.remote)).collect()
        };
        let counts = crate::tcp_stats::bytes_of(&wanted);
        let mut w = guard
            .watching()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // (Connections are only added meanwhile, at the end: the first ones
        // are the ones that were looked at.)
        let mut done = Vec::new();
        for (c, b) in w.list.iter_mut().zip(counts) {
            match b {
                Some(b) => {
                    c.last = (b.sent, b.received);
                    if !b.established {
                        done.push((c.local, c.remote));
                    }
                }
                None => done.push((c.local, c.remote)),
            }
        }
        let (closed, open): (Vec<_>, Vec<_>) = std::mem::take(&mut w.list)
            .into_iter()
            .partition(|c| done.contains(&(c.local, c.remote)));
        w.list = open;
        drop(w);
        for c in closed {
            c.guard.record(&c.host, c.last.0, c.last.1);
        }
    }
}

/// The address readers of the connection guard, for the fuzzers in `fuzz/` only.
#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing {
    pub fn target(printed: &str) {
        let _ = super::target_of(printed);
    }

    pub fn url(raw: &str) {
        if let Ok(u) = url::Url::parse(raw) {
            let _ = super::public_https_url(&u);
            let _ = super::describe(&reqwest::Method::GET, &u);
        }
    }

    pub fn ip(ip: std::net::IpAddr) {
        let _ = super::public_ip(ip);
    }
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The scheme, host and port a connector request names. reqwest's request
/// type for connector layers can't be named or read, only printed
/// (`Unnameable(https://host:443/)`). The text is split strictly (prefix,
/// then everything up to the last parenthesis), parsed as a URI, and a host
/// with anything but letters, digits, `.` and `-` (or an IPv6 literal) is
/// not connected to: `)` is a valid URI host character, and a lenient cut
/// there would check one host while the connector dials another.
fn target_of(printed: &str) -> Option<(String, String, u16)> {
    let inner = printed.strip_prefix("Unnameable(")?.strip_suffix(')')?;
    let uri: http::Uri = inner.parse().ok()?;
    let scheme = uri.scheme_str()?.to_ascii_lowercase();
    let host = uri.host()?.to_ascii_lowercase();
    let literal = host.starts_with('[') && host.ends_with(']');
    let plain = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    if !(plain
        || literal
            && host[1..host.len() - 1]
                .parse::<std::net::Ipv6Addr>()
                .is_ok())
    {
        return None;
    }
    let port = match (uri.port_u16(), scheme.as_str()) {
        (Some(p), _) => p,
        (None, "http" | "ws") => 80,
        (None, "https" | "wss") => 443,
        _ => return None,
    };
    // `url` and `http` name an IPv6 host with its brackets; hosts are checked
    // and dialled without them.
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    Some((scheme, host, port))
}

impl<S, R> tower_service::Service<R> for GuardService<S>
where
    S: tower_service::Service<R, Error = BoxError> + Clone + Send + 'static,
    S::Future: Send + 'static,
    S::Response: hyper_util::client::legacy::connect::Connection + Send + 'static,
    R: std::fmt::Debug + Send + 'static,
{
    type Response = S::Response;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, BoxError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: R) -> Self::Future {
        let target = target_of(&format!("{req:?}"));
        let source = self.source.clone();
        let handshake_only = self.handshake_only;
        // (The service that was polled ready is the one that is called.)
        let spare = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, spare);
        Box::pin(async move {
            let (Some((scheme, host, port)), Some(guard)) = (target, source.guard()) else {
                return Err(crate::security::Refusal::Unreadable.into());
            };
            guard.check_connect(&scheme, &host)?;
            // (The handshake runs inside this future, so it is seen here
            // even when hyper finishes the connection on a task of its own.)
            let (conn, seen) = whinchat_tls::observed(inner.call(req)).await;
            let conn = conn?;
            guard.connected(&scheme, &host, port, seen)?;
            if handshake_only {
                guard.record(&host, 0, 0);
                return Err(HandshakeOnly.into());
            }
            let mut extras = http::Extensions::new();
            use hyper_util::client::legacy::connect::Connection as _;
            conn.connected().get_extras(&mut extras);
            match extras.get::<hyper_util::client::legacy::connect::HttpInfo>() {
                Some(info) => {
                    watch_until_closed(guard, host, info.local_addr(), info.remote_addr());
                }
                // (No addresses to look the connection up by: only its opening.)
                None => guard.record(&host, 0, 0),
            }
            Ok(conn)
        })
    }
}

/// `send()` with a timing line: what was asked, the answer's status and
/// HTTP version, how long it took, and how many connections were opened
/// meanwhile (0: it went over a kept one, unless another request opened
/// one at the same time).
pub trait TimedSend {
    fn send_timed(self) -> impl Future<Output = reqwest::Result<reqwest::Response>> + Send;
}

impl TimedSend for reqwest::RequestBuilder {
    async fn send_timed(self) -> reqwest::Result<reqwest::Response> {
        if !timing() {
            return self.send().await;
        }
        let (client, request) = self.build_split();
        let request = request?;
        let what = describe(request.method(), request.url());
        let n = crate::security::Guard::current().count_request();
        let conns = connections();
        let started = Instant::now();
        let r = client.execute(request).await;
        let ms = started.elapsed().as_millis() as u64;
        let opened = connections().saturating_sub(conns);
        match &r {
            Ok(resp) => tracing::debug!(
                target: TARGET,
                request = n,
                status = resp.status().as_u16(),
                version = ?resp.version(),
                ms,
                opened,
                "{what}"
            ),
            Err(e) => tracing::debug!(
                target: TARGET,
                request = n,
                timeout = e.is_timeout(),
                connect = e.is_connect(),
                ms,
                opened,
                "{what} failed"
            ),
        }
        r
    }
}

/// Times `f` and logs `what` with how long it took (debug, [`TARGET`]).
pub async fn timed<T, F: Future<Output = T>>(what: &str, f: F) -> T {
    if !timing() {
        return f.await;
    }
    let started = Instant::now();
    let r = f.await;
    tracing::debug!(
        target: TARGET,
        ms = started.elapsed().as_millis() as u64,
        "{what}"
    );
    r
}

/// A response's body, read piece by piece and given up as soon as it
/// passes `max` bytes (a declared `Content-Length` over `max` is refused
/// before anything is read), so a server can't make the app buffer, or write
/// to disk, more than the caller expects; a chunked body without a length
/// is counted as it comes.
pub async fn read_capped(mut resp: reqwest::Response, max: usize) -> anyhow::Result<Vec<u8>> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        anyhow::bail!("The answer is larger than {max} bytes");
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if out.len() + chunk.len() > max {
            anyhow::bail!("The answer is larger than {max} bytes");
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Whether a response says its body is gzip-encoded (`content-encoding:
/// gzip`). The app's HTTP clients don't decompress, and don't ask for it, but
/// Teams' CDN sends some files gzip-encoded whatever was asked (the
/// reactions' sprite sheets, the backgrounds catalog).
pub fn is_gzip_encoded(resp: &reqwest::Response) -> bool {
    resp.headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("gzip"))
}

/// Whether `bytes` start as gzip does (1f 8b).
pub fn looks_gzipped(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

/// A gzip body inflated, up to `max` bytes (more is refused).
pub fn gunzip_capped(bytes: &[u8], max: usize) -> anyhow::Result<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(max as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| anyhow::anyhow!("A gzip answer that doesn't inflate: {e}"))?;
    anyhow::ensure!(out.len() <= max, "The answer is larger than {max} bytes");
    Ok(out)
}

/// [`read_capped`], inflated when the response says it's gzip-encoded
/// (`max` capping what's read and what it inflates to).
pub async fn read_capped_decoded(resp: reqwest::Response, max: usize) -> anyhow::Result<Vec<u8>> {
    let gzipped = is_gzip_encoded(&resp);
    let body = read_capped(resp, max).await?;
    if gzipped {
        gunzip_capped(&body, max)
    } else {
        Ok(body)
    }
}

/// The first `max` bytes of a response's body (all of it when shorter);
/// the rest isn't read.
pub async fn read_head(mut resp: reqwest::Response, max: usize) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    while out.len() < max {
        let Some(chunk) = resp.chunk().await? else {
            break;
        };
        let take = chunk.len().min(max - out.len());
        out.extend_from_slice(&chunk[..take]);
    }
    Ok(out)
}

/// The most an API answer may hold (16 MiB, as in the other backends).
pub const MAX_BODY: usize = 16 << 20;

/// A response's body read with [`read_capped`] up to [`MAX_BODY`], in place
/// of reqwest's `json`, `text` and `bytes`, which buffer whatever a server
/// (or a proxy in the way) sends.
pub trait Capped {
    /// The body parsed as JSON.
    fn json_capped<T: serde::de::DeserializeOwned>(
        self,
    ) -> impl Future<Output = anyhow::Result<T>> + Send;
    /// The body as text (invalid UTF-8 replaced).
    fn text_capped(self) -> impl Future<Output = anyhow::Result<String>> + Send;
    /// The body's bytes.
    fn bytes_capped(self) -> impl Future<Output = anyhow::Result<Vec<u8>>> + Send;
}

impl Capped for reqwest::Response {
    async fn json_capped<T: serde::de::DeserializeOwned>(self) -> anyhow::Result<T> {
        Ok(serde_json::from_slice(&read_capped(self, MAX_BODY).await?)?)
    }

    async fn text_capped(self) -> anyhow::Result<String> {
        Ok(String::from_utf8_lossy(&read_capped(self, MAX_BODY).await?).into_owned())
    }

    async fn bytes_capped(self) -> anyhow::Result<Vec<u8>> {
        read_capped(self, MAX_BODY).await
    }
}

/// Whether an address is on the public internet: not loopback, private,
/// link-local, carrier-grade NAT, multicast, documentation or reserved.
pub(crate) fn public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(a) => {
            let [b0, b1, ..] = a.octets();
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_documentation()
                || a.is_multicast()
                || b0 == 0
                || (b0 == 100 && (64..128).contains(&b1))
                || (b0 == 192 && b1 == 0 && a.octets()[2] == 0)
                || (b0 == 198 && (b1 == 18 || b1 == 19))
                || b0 >= 240)
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let s0 = a.segments()[0];
            !(a.is_loopback()
                || a.is_unspecified()
                || a.is_multicast()
                || (s0 & 0xfe00) == 0xfc00
                || (s0 & 0xffc0) == 0xfe80
                || (s0 == 0x2001 && a.segments()[1] == 0x0db8)
                || (s0 == 0x0064 && a.segments()[1] == 0xff9b))
        }
    }
}

/// Whether `url` is https with no user info, to a named host (checked
/// again once resolved, see [`PublicDns`]) or a public IP address. An IP
/// address in the URL is connected to without any name resolution, so the
/// resolver alone doesn't cover it.
pub(crate) fn public_https_url(url: &url::Url) -> bool {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.host() {
        Some(url::Host::Domain(d)) => !d.is_empty(),
        Some(url::Host::Ipv4(a)) => public_ip(a.into()),
        Some(url::Host::Ipv6(a)) => public_ip(a.into()),
        None => false,
    }
}

/// Name resolution that keeps only public addresses: a host that resolves
/// only to loopback or a private network is not connected to. For clients
/// that fetch addresses a third party chose (a live stream's playlist, a
/// card's pictures).
pub(crate) struct PublicDns;

impl reqwest::dns::Resolve for PublicDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| public_ip(a.ip()))
                .collect();
            if addrs.is_empty() {
                return Err("the host has no public address".into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// A local HTTP server for tests of capped and timed reads.
#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
pub(crate) mod mock {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Answers every connection with `head` (status line and headers,
    /// without the blank line) and then `body`, written in pieces with
    /// `gap` between them. Its `http://127.0.0.1:port/` address.
    pub(crate) async fn serve(
        head: &'static str,
        body: Vec<Vec<u8>>,
        gap: std::time::Duration,
    ) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let _ = s.read(&mut buf).await;
                    if s.write_all(format!("{head}\r\n\r\n").as_bytes())
                        .await
                        .is_err()
                    {
                        return;
                    }
                    for piece in body {
                        if s.write_all(&piece).await.is_err() {
                            return;
                        }
                        let _ = s.flush().await;
                        tokio::time::sleep(gap).await;
                    }
                });
            }
        });
        format!("http://{addr}/")
    }

    /// `piece` as one chunk of a chunked body.
    pub(crate) fn chunk(piece: &[u8]) -> Vec<u8> {
        let mut c = format!("{:x}\r\n", piece.len()).into_bytes();
        c.extend_from_slice(piece);
        c.extend_from_slice(b"\r\n");
        c
    }
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    fn gzip(b: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }

    #[tokio::test]
    async fn gzip_encoded_bodies_are_inflated_within_the_cap() {
        use mock::serve;
        let ms = std::time::Duration::from_millis(1);
        let json = br#"{"videoBackgroundImages":[{"id":"a","src":"/a.jpg"}]}"#.repeat(20);
        let gz = gzip(&json);
        // The app's clients do not decompress (`no_gzip`), whatever else the build turns on.
        let client = reqwest::Client::builder().no_gzip().build().unwrap();
        // Said to be gzip (Teams' CDN, whatever was asked): inflated.
        let url = serve(
            "HTTP/1.1 200 OK\r\ncontent-encoding: gzip\r\nconnection: close",
            vec![gz.clone()],
            ms,
        )
        .await;
        let r = client.get(&url).send().await.unwrap();
        assert!(is_gzip_encoded(&r));
        assert_eq!(read_capped_decoded(r, 4096).await.unwrap(), json);
        // Inflating past the cap is refused.
        let r = client.get(&url).send().await.unwrap();
        assert!(read_capped_decoded(r, json.len() - 1).await.is_err());
        // Not said to be: as it came.
        let url = serve("HTTP/1.1 200 OK\r\nconnection: close", vec![gz.clone()], ms).await;
        let r = client.get(&url).send().await.unwrap();
        assert_eq!(read_capped_decoded(r, 4096).await.unwrap(), gz);
        assert!(looks_gzipped(&gz) && !looks_gzipped(&json));
        assert!(gunzip_capped(b"not gzip", 1024).is_err());
    }

    #[tokio::test]
    async fn bodies_stop_at_the_cap() {
        use mock::{chunk, serve};
        let ms = std::time::Duration::from_millis(1);
        // A declared length over the cap is refused before the body.
        let url = serve(
            "HTTP/1.1 200 OK\r\ncontent-length: 1000000",
            vec![vec![b'x'; 10]],
            ms,
        )
        .await;
        let r = reqwest::get(&url).await.unwrap();
        assert!(read_capped(r, 1000).await.is_err());
        // A chunked body with no length is cut off once it passes the cap.
        let piece = vec![b'x'; 400];
        let url = serve(
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked",
            vec![chunk(&piece); 100],
            ms,
        )
        .await;
        let r = reqwest::get(&url).await.unwrap();
        let e = read_capped(r, 1000).await.unwrap_err();
        assert!(e.to_string().contains("larger than 1000"), "{e}");
        // Under the cap, the whole body.
        let url = serve(
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked",
            vec![chunk(&piece), chunk(&piece), b"0\r\n\r\n".to_vec()],
            ms,
        )
        .await;
        let r = reqwest::get(&url).await.unwrap();
        assert_eq!(read_capped(r, 1000).await.unwrap().len(), 800);
    }

    #[tokio::test]
    async fn a_head_is_read_without_the_rest() {
        use mock::{chunk, serve};
        let ms = std::time::Duration::from_millis(1);
        // A long body (and a length past any cap): only its head is read.
        let piece = vec![b'x'; 400];
        let url = serve(
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked",
            vec![chunk(&piece); 100],
            ms,
        )
        .await;
        let r = reqwest::get(&url).await.unwrap();
        assert_eq!(read_head(r, 1000).await.unwrap(), vec![b'x'; 1000]);
        let url = serve(
            "HTTP/1.1 200 OK\r\ncontent-length: 1000000",
            vec![vec![b'y'; 5000]],
            ms,
        )
        .await;
        let r = reqwest::get(&url).await.unwrap();
        assert_eq!(read_head(r, 4096).await.unwrap().len(), 4096);
        // A shorter body: all of it.
        let url = serve(
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked",
            vec![chunk(&piece), b"0\r\n\r\n".to_vec()],
            ms,
        )
        .await;
        let r = reqwest::get(&url).await.unwrap();
        assert_eq!(read_head(r, 1000).await.unwrap().len(), 400);
    }

    /// Loopback, private, link-local and the other non-public ranges are
    /// refused, by address in the URL and by a name that resolves only to
    /// one.
    #[tokio::test]
    async fn only_public_addresses_are_reached() {
        use reqwest::dns::Resolve;
        let ok = |u: &str| public_https_url(&url::Url::parse(u).unwrap());
        assert!(ok("https://cdn.example/a.png"));
        assert!(ok("https://52.113.194.132/a.png"));
        for u in [
            "http://cdn.example/a.png",
            "https://user:pw@cdn.example/a.png",
            "https://127.0.0.1/a.png",
            "https://10.0.0.1/a.png",
            "https://172.16.0.1/a.png",
            "https://192.168.1.1/a.png",
            "https://169.254.169.254/a.png",
            "https://100.64.0.1/a.png",
            "https://[::1]/a.png",
            "https://[fd00::1]/a.png",
            "https://[fe80::1]/a.png",
            "https://[::ffff:10.0.0.1]/a.png",
        ] {
            assert!(!ok(u), "{u}");
        }
        assert!(
            PublicDns
                .resolve("localhost".parse().unwrap())
                .await
                .is_err()
        );
    }

    #[test]
    fn a_connector_target_is_read_from_its_printed_form() {
        let t = |s: &str| target_of(s);
        assert_eq!(
            t("Unnameable(https://Host.Example:8443/)"),
            Some(("https".into(), "host.example".into(), 8443))
        );
        assert_eq!(
            t("Unnameable(http://h.example/)"),
            Some(("http".into(), "h.example".into(), 80))
        );
        assert_eq!(
            t("Unnameable(https://h.example)"),
            Some(("https".into(), "h.example".into(), 443))
        );
        assert_eq!(
            t("Unnameable(https://[::1]:8443/x)"),
            Some(("https".into(), "::1".into(), 8443))
        );
        // The printed form is required, not just any address.
        assert_eq!(t("https://h.example"), None);
        // Anything that isn't an address is not connected to.
        assert_eq!(t("Unnameable(nothing)"), None);
        assert_eq!(t("Unnameable(https:///)"), None);
        assert_eq!(t(""), None);
    }

    #[test]
    fn a_parenthesis_in_the_host_is_not_a_cut_point() {
        let t = |s: &str| target_of(s);
        // The connector would dial `teams.microsoft.com)evil.example` on 4443.
        assert_eq!(
            t("Unnameable(http://teams.microsoft.com)evil.example:4443/x)"),
            None
        );
        assert_eq!(t("Unnameable(https://a.example)b.example/)"), None);
        for bad in ["a_b.example", "a b.example", "a\"b.example", "a;b.example"] {
            assert_eq!(t(&format!("Unnameable(https://{bad}/)")), None, "{bad}");
        }
        assert_eq!(t("Unnameable(https://[zz::1]/)"), None);
        // Userinfo is not part of the host that is dialled.
        assert_eq!(
            t("Unnameable(https://user@h.example/)"),
            Some(("https".into(), "h.example".into(), 443))
        );
    }

    #[test]
    fn a_request_is_named_without_its_query() {
        let url = reqwest::Url::parse(
            "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19:abc@thread.v2/messages?pageSize=50&token=secret",
        )
        .unwrap();
        let d = describe(&reqwest::Method::GET, &url);
        assert_eq!(
            d,
            "GET amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/…/messages"
        );
        assert!(!d.contains("secret"));
    }

    #[test]
    fn long_segments_are_left_out() {
        let url =
            reqwest::Url::parse(&format!("https://h.example/v1/{}", "a".repeat(100))).unwrap();
        assert_eq!(
            describe(&reqwest::Method::POST, &url),
            "POST h.example/v1/…"
        );
    }
}

#[cfg(test)]
#[path = "net_timing_tests.rs"]
mod timing_tests;
