//! The sockets of the network pump, behind traits so that the tests run on the loopback only, and
//! the code that gets from a [`Plan`] to an open connection: resolving and pinning for a direct
//! connection, `CONNECT` through a proxy, TLS for `turns:`.
//!
//! A connection is made only for a target that passed the [`Gate`]; this file never decides policy,
//! except that it checks the addresses a name resolved to before it connects to one of them.

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use whinchat_tls::route::ProxyTarget;

use super::gate::{Gate, Plan, Target, Wire};
use crate::core::calls::NetBlock;

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A byte stream (TCP, TLS, a proxy tunnel).
pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// A datagram socket.
pub trait Datagram: Send + Sync {
    fn local_addr(&self) -> io::Result<SocketAddr>;
    fn send_to<'a>(&'a self, data: &'a [u8], to: SocketAddr) -> BoxFut<'a, io::Result<usize>>;
    fn recv_from<'a>(&'a self, buf: &'a mut [u8]) -> BoxFut<'a, io::Result<(usize, SocketAddr)>>;
}

/// Where sockets come from. The program uses [`SystemDialer`].
pub trait Dialer: Send + Sync + std::fmt::Debug {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFut<'a, io::Result<Vec<IpAddr>>>;
    /// A datagram socket on the local address that would be used to reach `toward`, with an
    /// ephemeral port.
    fn udp_socket(&self, toward: IpAddr) -> BoxFut<'_, io::Result<Arc<dyn Datagram>>>;
    fn tcp(&self, addr: SocketAddr) -> BoxFut<'_, io::Result<Box<dyn Stream>>>;
    /// TLS over `io`, verified against `host` and the trust of the program.
    fn tls<'a>(
        &'a self,
        host: &'a str,
        io: Box<dyn Stream>,
    ) -> BoxFut<'a, io::Result<Box<dyn Stream>>>;
}

/// The longest wait for a connection (or a handshake) to come up.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The most addresses of one name that are tried.
const MAX_TRIES: usize = 4;

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "timed out")
}

async fn within<T>(f: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    tokio::time::timeout(CONNECT_TIMEOUT, f)
        .await
        .map_err(|_| timed_out())?
}

/// A real datagram socket.
pub struct Udp(pub tokio::net::UdpSocket);

impl Datagram for Udp {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }
    fn send_to<'a>(&'a self, data: &'a [u8], to: SocketAddr) -> BoxFut<'a, io::Result<usize>> {
        Box::pin(self.0.send_to(data, to))
    }
    fn recv_from<'a>(&'a self, buf: &'a mut [u8]) -> BoxFut<'a, io::Result<(usize, SocketAddr)>> {
        Box::pin(self.0.recv_from(buf))
    }
}

/// The real sockets.
#[derive(Debug, Default)]
pub struct SystemDialer;

impl Dialer for SystemDialer {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFut<'a, io::Result<Vec<IpAddr>>> {
        Box::pin(async move {
            let found = within(tokio::net::lookup_host((host, 0))).await?;
            Ok(found.map(|a| a.ip()).take(16).collect())
        })
    }

    fn udp_socket(&self, toward: IpAddr) -> BoxFut<'_, io::Result<Arc<dyn Datagram>>> {
        Box::pin(async move {
            let any: SocketAddr = if toward.is_ipv4() {
                ([0, 0, 0, 0], 0).into()
            } else {
                ([0u16; 8], 0).into()
            };
            // Which local address reaches `toward`: connecting a datagram socket sends nothing.
            let probe = tokio::net::UdpSocket::bind(any).await?;
            probe.connect(SocketAddr::new(toward, 9)).await?;
            let local = probe.local_addr()?.ip();
            drop(probe);
            let sock = tokio::net::UdpSocket::bind(SocketAddr::new(local, 0)).await?;
            Ok(Arc::new(Udp(sock)) as Arc<dyn Datagram>)
        })
    }

    fn tcp(&self, addr: SocketAddr) -> BoxFut<'_, io::Result<Box<dyn Stream>>> {
        Box::pin(async move {
            let s = within(tokio::net::TcpStream::connect(addr)).await?;
            s.set_nodelay(true)?;
            Ok(Box::new(s) as Box<dyn Stream>)
        })
    }

    fn tls<'a>(
        &'a self,
        host: &'a str,
        io: Box<dyn Stream>,
    ) -> BoxFut<'a, io::Result<Box<dyn Stream>>> {
        Box::pin(async move {
            let config = whinchat_tls::client_config(&[]).map_err(io::Error::other)?;
            let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host.to_string())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "server name"))?;
            let connector = tokio_rustls::TlsConnector::from(config);
            let tls = within(connector.connect(name, io)).await?;
            Ok(Box::new(tls) as Box<dyn Stream>)
        })
    }
}

/// Why a connection did not come up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectError {
    /// The rules refused it; nothing was contacted (or the name resolved to an address the rules
    /// refuse).
    Blocked(NetBlock),
    /// The host, the proxy or the tunnel could not be reached or refused.
    Unreachable,
}

impl From<NetBlock> for ConnectError {
    fn from(b: NetBlock) -> Self {
        Self::Blocked(b)
    }
}

/// The addresses of `host`: the literal itself, or what the dialer resolves; checked by the gate.
async fn addresses(
    dialer: &dyn Dialer,
    gate: &Gate,
    host: &str,
) -> Result<Vec<IpAddr>, ConnectError> {
    let ips = match host.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => dialer
            .resolve(host)
            .await
            .map_err(|_| ConnectError::Unreachable)?,
    };
    gate.addresses(&ips)?;
    Ok(ips)
}

/// A datagram socket for a server reached directly, and the server's address.
///
/// # Errors
/// [`ConnectError`].
pub async fn udp_to(
    dialer: &dyn Dialer,
    gate: &Gate,
    target: &Target,
) -> Result<(Arc<dyn Datagram>, SocketAddr), ConnectError> {
    let ips = addresses(dialer, gate, &target.host).await?;
    let server = SocketAddr::new(ips[0], target.port);
    let sock = dialer
        .udp_socket(server.ip())
        .await
        .map_err(|_| ConnectError::Unreachable)?;
    Ok((sock, server))
}

/// A stream to a server (TCP, through the proxy when the plan says so, TLS for `turns:`).
///
/// # Errors
/// [`ConnectError`].
pub async fn stream_to(
    dialer: &dyn Dialer,
    gate: &Gate,
    target: &Target,
    plan: &Plan,
) -> Result<Box<dyn Stream>, ConnectError> {
    if target.wire == Wire::Udp {
        return Err(ConnectError::Blocked(NetBlock::ProxyNoUdp));
    }
    let raw: Box<dyn Stream> = match plan {
        Plan::Direct => {
            let ips = addresses(dialer, gate, &target.host).await?;
            let mut last = ConnectError::Unreachable;
            let mut found = None;
            for ip in ips.into_iter().take(MAX_TRIES) {
                match dialer.tcp(SocketAddr::new(ip, target.port)).await {
                    Ok(s) => {
                        found = Some(s);
                        break;
                    }
                    Err(_) => last = ConnectError::Unreachable,
                }
            }
            found.ok_or(last)?
        }
        Plan::Proxy(p) => tunnel(dialer, p, target).await?,
    };
    if target.wire == Wire::Tls {
        // The name is checked against the certificate; through a proxy it is still the server's
        // own name, not the proxy's.
        return dialer
            .tls(&target.host, raw)
            .await
            .map_err(|_| ConnectError::Unreachable);
    }
    Ok(raw)
}

/// A tunnel through the proxy to the target (`CONNECT`). The proxy's own address is the person's
/// or the organisation's setting: it may be on a private network.
async fn tunnel(
    dialer: &dyn Dialer,
    proxy: &ProxyTarget,
    target: &Target,
) -> Result<Box<dyn Stream>, ConnectError> {
    let (phost, pport) = proxy
        .host_port()
        .ok_or(ConnectError::Blocked(NetBlock::ProxySetting))?;
    let ips = match phost.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => dialer
            .resolve(&phost)
            .await
            .map_err(|_| ConnectError::Unreachable)?,
    };
    let mut raw: Option<Box<dyn Stream>> = None;
    for ip in ips.into_iter().take(MAX_TRIES) {
        if let Ok(s) = dialer.tcp(SocketAddr::new(ip, pport)).await {
            raw = Some(s);
            break;
        }
    }
    let mut io = raw.ok_or(ConnectError::Unreachable)?;
    if proxy.url.starts_with("https://") {
        io = dialer
            .tls(&phost, io)
            .await
            .map_err(|_| ConnectError::Unreachable)?;
    }
    tokio::time::timeout(
        CONNECT_TIMEOUT,
        http_connect(
            &mut io,
            &target.host,
            target.port,
            proxy.credentials.as_ref(),
        ),
    )
    .await
    .map_err(|_| ConnectError::Unreachable)?
    .map_err(|()| ConnectError::Unreachable)?;
    Ok(io)
}

/// The most bytes of the proxy's answer that are read.
const MAX_HEAD: usize = 8 * 1024;

/// `CONNECT host:port` over an open stream to a proxy. Succeeds only on a `200` answer that has no
/// bytes after its header (the tunnel starts clean). The credentials, if any, go as `Basic`.
///
/// # Errors
/// `()` for everything that is not a clean `200`.
pub async fn http_connect(
    io: &mut (impl AsyncRead + AsyncWrite + Unpin + ?Sized),
    host: &str,
    port: u16,
    credentials: Option<&(String, String)>,
) -> Result<(), ()> {
    // The host was checked by the gate; this keeps a header from being split all the same.
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
    {
        return Err(());
    }
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some((user, pass)) = credentials {
        let token = STANDARD.encode(format!("{user}:{pass}"));
        request.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
    }
    request.push_str("\r\n");
    io.write_all(request.as_bytes()).await.map_err(|_| ())?;
    io.flush().await.map_err(|_| ())?;
    let mut head = Vec::new();
    let mut chunk = [0u8; 512];
    let end = loop {
        if let Some(i) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if head.len() >= MAX_HEAD {
            return Err(());
        }
        let n = io.read(&mut chunk).await.map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        head.extend_from_slice(&chunk[..n]);
    };
    if head.len() != end {
        // Bytes of the tunnel before it was used: not a proxy that behaves.
        return Err(());
    }
    let line = head.split(|b| *b == b'\r').next().unwrap_or_default();
    let line = std::str::from_utf8(line).map_err(|_| ())?;
    let mut parts = line.split(' ');
    match (parts.next(), parts.next()) {
        (Some("HTTP/1.1" | "HTTP/1.0"), Some("200")) => Ok(()),
        _ => Err(()),
    }
}
