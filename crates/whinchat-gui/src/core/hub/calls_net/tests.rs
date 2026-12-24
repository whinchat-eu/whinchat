//! The network pump against loopback fakes: no test touches anything but 127.0.0.1, every port
//! comes from the system (port 0), and what a refusal must not do (open a socket, resolve a name,
//! send a packet) is checked by a dialer that records every attempt.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::mpsc;
use whinchat_media::proto::{NetFailure, NetTarget, NetTransport, SessionId, SocketId};
use whinchat_plugin_net::Egress;
use whinchat_protocol::IceServer;
use whinchat_stun::msg::{Kind, StreamDecoder, channel_data, kind_of};
use whinchat_stun::server::{FakeServer, Out};
use whinchat_tls::netconf::{NetConf, ProxyMode};

use super::io as netio;
use super::io::{BoxFut, Datagram, Dialer, Stream, Udp};
use super::*;

const S: SessionId = SessionId(1);

// ---- the dialer ----

/// Sockets on the loopback only; names under `example.com` resolve to 127.0.0.1. Every attempt is
/// written down.
#[derive(Debug, Default)]
struct Loopback {
    log: Mutex<Vec<String>>,
    /// The address each datagram socket was asked to sit toward (its interface).
    towards: Mutex<Vec<IpAddr>>,
}

impl Loopback {
    fn note(&self, what: String) {
        self.log.lock().unwrap().push(what);
    }
    fn attempts(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

impl Dialer for Loopback {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFut<'a, io::Result<Vec<IpAddr>>> {
        Box::pin(async move {
            self.note(format!("resolve {host}"));
            if host.ends_with(".example.com") {
                Ok(vec![[127, 0, 0, 1].into()])
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        })
    }
    fn udp_socket(&self, toward: IpAddr) -> BoxFut<'_, io::Result<Arc<dyn Datagram>>> {
        Box::pin(async move {
            self.note("udp".into());
            self.towards.lock().unwrap().push(toward);
            let s = UdpSocket::bind("127.0.0.1:0").await?;
            Ok(Arc::new(Udp(s)) as Arc<dyn Datagram>)
        })
    }
    fn tcp(&self, addr: SocketAddr) -> BoxFut<'_, io::Result<Box<dyn Stream>>> {
        Box::pin(async move {
            self.note("tcp".into());
            Ok(Box::new(tokio::net::TcpStream::connect(addr).await?) as Box<dyn Stream>)
        })
    }
    fn tls<'a>(
        &'a self,
        _: &'a str,
        _: Box<dyn Stream>,
    ) -> BoxFut<'a, io::Result<Box<dyn Stream>>> {
        Box::pin(async move { Err(io::Error::other("no TLS in this fake")) })
    }
}

fn egress(proxy: ProxyMode, require: bool, deny: &[&str]) -> Egress {
    Egress::new(
        NetConf {
            proxy,
            require_proxy: require,
            ..NetConf::default()
        },
        None,
        deny.iter().map(ToString::to_string).collect(),
    )
}

fn direct() -> Egress {
    egress(ProxyMode::Direct, false, &[])
}

fn proxy_at(port: u16) -> ProxyMode {
    ProxyMode::Manual {
        url: format!("http://127.0.0.1:{port}"),
        no_proxy: String::new(),
        auth: false,
    }
}

fn pump_with(
    egress: Egress,
    gather: bool,
    permissive: bool,
) -> (Pump, mpsc::Receiver<NetMsg>, Arc<Loopback>) {
    let dialer = Arc::new(Loopback::default());
    let (tx, rx) = mpsc::channel(512);
    let make: GateFactory = Arc::new(move |relay_only| {
        let g = Gate::with(egress.clone(), relay_only);
        if permissive { g.permissive() } else { g }
    });
    (Pump::new(dialer.clone(), make, tx, gather), rx, dialer)
}

fn ice(urls: &[&str], user: Option<&str>) -> IceServer {
    IceServer {
        urls: urls.iter().map(ToString::to_string).collect(),
        username: user.map(ToString::to_string),
        credential: user.map(|_| "pw".to_string()),
    }
}

async fn next(rx: &mut mpsc::Receiver<NetMsg>) -> NetMsg {
    tokio::time::timeout(Duration::from_secs(30), rx.recv())
        .await
        .expect("a message in time")
        .expect("the pump is alive")
}

/// The first message that `pick` takes; the others are skipped.
async fn expect<T>(rx: &mut mpsc::Receiver<NetMsg>, pick: impl Fn(&NetMsg) -> Option<T>) -> T {
    loop {
        let m = next(rx).await;
        if let Some(t) = pick(&m) {
            return t;
        }
    }
}

async fn silent(rx: &mut mpsc::Receiver<NetMsg>) {
    assert!(
        tokio::time::timeout(Duration::from_millis(300), rx.recv())
            .await
            .is_err(),
        "no message was expected"
    );
}

// ---- the fake TURN servers ----

/// A datagram the relay sent on: the peer and the bytes.
type Sent = (SocketAddr, Vec<u8>);

/// What the test sees of a fake server.
struct Turn {
    addr: SocketAddr,
    server: Arc<Mutex<FakeServer>>,
    /// Datagrams the relay sent on to peers.
    to_peers: Arc<Mutex<Vec<Sent>>>,
    ctl: mpsc::UnboundedSender<Ctl>,
    /// How many client datagrams to swallow (packet loss) before answering.
    lose: Arc<AtomicUsize>,
    _task: tokio::task::JoinHandle<()>,
}

enum Ctl {
    /// A peer sends this to the relayed address.
    FromPeer(SocketAddr, Vec<u8>),
    /// Drop the connection.
    Kill,
}

fn fake(user: &str) -> Arc<Mutex<FakeServer>> {
    Arc::new(Mutex::new(FakeServer::new(
        user,
        "pw",
        "203.0.113.9:40000".parse().unwrap(),
        "198.51.100.5:50000".parse().unwrap(),
    )))
}

impl Turn {
    async fn udp(user: &str) -> Self {
        let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr = sock.local_addr().unwrap();
        let server = fake(user);
        let to_peers = Arc::new(Mutex::new(Vec::new()));
        let lose = Arc::new(AtomicUsize::new(0));
        let (ctl, mut rx) = mpsc::unbounded_channel();
        let (s2, p2, l2) = (server.clone(), to_peers.clone(), lose.clone());
        let task = tokio::spawn(async move {
            let mut client: Option<SocketAddr> = None;
            let mut buf = vec![0u8; 70_000];
            loop {
                tokio::select! {
                    got = sock.recv_from(&mut buf) => {
                        let Ok((n, from)) = got else { return };
                        if l2.load(Ordering::SeqCst) > 0 {
                            l2.fetch_sub(1, Ordering::SeqCst);
                            continue;
                        }
                        client = Some(from);
                        let outs = s2.lock().unwrap().handle(&buf[..n]);
                        for o in outs {
                            match o {
                                Out::Client(b) => { let _ = sock.send_to(&b, from).await; }
                                Out::Peer(a, d) => p2.lock().unwrap().push((a, d)),
                            }
                        }
                    }
                    c = rx.recv() => match c {
                        Some(Ctl::FromPeer(peer, data)) => {
                            let outs = s2.lock().unwrap().peer_sent(peer, &data, false);
                            for o in outs {
                                if let (Out::Client(b), Some(c)) = (o, client) {
                                    let _ = sock.send_to(&b, c).await;
                                }
                            }
                        }
                        Some(Ctl::Kill) | None => return,
                    }
                }
            }
        });
        Self {
            addr,
            server,
            to_peers,
            ctl,
            lose,
            _task: task,
        }
    }

    async fn tcp(user: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = fake(user);
        let to_peers = Arc::new(Mutex::new(Vec::new()));
        let (ctl, mut rx) = mpsc::unbounded_channel();
        let (s2, p2) = (server.clone(), to_peers.clone());
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut conn, _)) = listener.accept().await else {
                    return;
                };
                let mut dec = StreamDecoder::new();
                let mut buf = vec![0u8; 16_384];
                loop {
                    tokio::select! {
                        n = conn.read(&mut buf) => {
                            let Ok(n) = n else { break };
                            if n == 0 || dec.push(&buf[..n]).is_err() { break; }
                            while let Ok(Some(frame)) = dec.next_frame() {
                                let outs = s2.lock().unwrap().handle(&frame);
                                for o in outs {
                                    match o {
                                        Out::Client(b) => {
                                            let b = pad(b);
                                            let _ = conn.write_all(&b).await;
                                        }
                                        Out::Peer(a, d) => p2.lock().unwrap().push((a, d)),
                                    }
                                }
                            }
                        }
                        c = rx.recv() => match c {
                            Some(Ctl::FromPeer(peer, data)) => {
                                let outs = s2.lock().unwrap().peer_sent(peer, &data, true);
                                for o in outs {
                                    if let Out::Client(b) = o {
                                        let _ = conn.write_all(&pad(b)).await;
                                    }
                                }
                            }
                            Some(Ctl::Kill) => break,
                            None => return,
                        }
                    }
                }
            }
        });
        Self {
            addr,
            server,
            to_peers,
            ctl,
            lose: Arc::new(AtomicUsize::new(0)),
            _task: task,
        }
    }

    fn seen(&self) -> Vec<String> {
        self.server.lock().unwrap().seen.clone()
    }
}

/// A frame for a stream: `ChannelData` is padded to four bytes.
fn pad(mut b: Vec<u8>) -> Vec<u8> {
    if kind_of(&b) == Kind::ChannelData {
        while !b.len().is_multiple_of(4) {
            b.push(0);
        }
    }
    b
}

/// A fake HTTP proxy: answers `CONNECT` by connecting to `backend` and copying both ways, or
/// refuses with `status`.
struct Proxy {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    _task: tokio::task::JoinHandle<()>,
}

impl Proxy {
    async fn new(backend: SocketAddr, status: Option<u16>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = listener.accept().await else {
                    return;
                };
                let seen = seen2.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut b = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if c.read(&mut b).await.unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(b[0]);
                    }
                    let text = String::from_utf8_lossy(&head).to_string();
                    seen.lock()
                        .unwrap()
                        .push(text.lines().next().unwrap_or("").to_string());
                    for l in text.lines().skip(1) {
                        if l.starts_with("Proxy-Authorization") {
                            seen.lock().unwrap().push("auth".into());
                        }
                    }
                    if let Some(code) = status {
                        let _ = c
                            .write_all(format!("HTTP/1.1 {code} No\r\n\r\n").as_bytes())
                            .await;
                        return;
                    }
                    let Ok(mut up) = tokio::net::TcpStream::connect(backend).await else {
                        let _ = c.write_all(b"HTTP/1.1 502 Bad\r\n\r\n").await;
                        return;
                    };
                    let _ = c
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .await;
                    let _ = tokio::io::copy_bidirectional(&mut c, &mut up).await;
                });
            }
        });
        Self {
            port,
            seen,
            _task: task,
        }
    }
}

fn peer_addr() -> SocketAddr {
    "192.0.2.10:6000".parse().unwrap()
}

// ---- the rules at the start of a session ----

#[tokio::test]
async fn all_allowed_leaves_direct_and_relays() {
    let (mut p, _rx, d) = pump_with(direct(), false, false);
    let plan = p
        .open_session(
            S,
            &[
                ice(&["stun:stun.example.com"], None),
                ice(
                    &["turn:turn.example.com", "turns:turn.example.com"],
                    Some("u"),
                ),
            ],
            false,
        )
        .unwrap();
    assert_eq!(
        plan,
        SessionPlan {
            direct_possible: true,
            relays: 2,
            note: None
        }
    );
    // Opening a session contacts nothing: no name is resolved, no socket opened.
    assert!(d.attempts().is_empty(), "{:?}", d.attempts());
}

#[tokio::test]
async fn a_denied_server_is_left_out_and_noted() {
    let (mut p, _rx, d) = pump_with(
        egress(ProxyMode::Direct, false, &["*.bad.example.com"]),
        false,
        false,
    );
    let plan = p
        .open_session(
            S,
            &[
                ice(&["turn:t.bad.example.com"], Some("u")),
                ice(&["turn:good.example.com"], Some("u")),
            ],
            false,
        )
        .unwrap();
    assert_eq!((plan.relays, plan.note), (1, Some(NetBlock::DeniedHost)));
    // Only denied servers and "hide my address": the call cannot start, with that reason.
    let (mut p, _rx, d2) = pump_with(
        egress(ProxyMode::Direct, false, &["*.bad.example.com"]),
        false,
        false,
    );
    assert_eq!(
        p.open_session(S, &[ice(&["turn:t.bad.example.com"], Some("u"))], true),
        Err(NetBlock::DeniedHost)
    );
    assert!(d.attempts().is_empty() && d2.attempts().is_empty());
}

#[tokio::test]
async fn require_proxy_without_a_proxy_blocks_the_call() {
    let (mut p, _rx, d) = pump_with(egress(ProxyMode::Direct, true, &[]), false, false);
    assert_eq!(
        p.open_session(
            S,
            &[ice(
                &["turn:t.example.com", "turns:t.example.com"],
                Some("u")
            )],
            false
        ),
        Err(NetBlock::ProxyRequired)
    );
    assert_eq!(p.open_session(S, &[], false), Err(NetBlock::ProxyRequired));
    assert!(d.attempts().is_empty());
}

#[tokio::test]
async fn a_proxy_leaves_only_tcp_and_tls_relays() {
    let (mut p, _rx, d) = pump_with(egress(proxy_at(3128), true, &[]), false, false);
    // UDP only: nothing possible, and the reason says the proxy cannot carry it.
    assert_eq!(
        p.open_session(S, &[ice(&["turn:t.example.com"], Some("u"))], false),
        Err(NetBlock::ProxyNoUdp)
    );
    // With a TCP relay the call can go on, relayed only (no direct route past a proxy).
    let plan = p
        .open_session(
            S,
            &[ice(
                &["turn:t.example.com", "turn:t.example.com?transport=tcp"],
                Some("u"),
            )],
            false,
        )
        .unwrap();
    assert_eq!(
        plan,
        SessionPlan {
            direct_possible: false,
            relays: 1,
            note: Some(NetBlock::ProxyNoUdp)
        }
    );
    assert!(d.attempts().is_empty());
}

#[tokio::test]
async fn hide_my_address_needs_a_relay() {
    let (mut p, _rx, d) = pump_with(direct(), false, false);
    // No server at all, only STUN, or a TURN server without a login: no call.
    for servers in [
        vec![],
        vec![ice(&["stun:s.example.com"], None)],
        vec![ice(&["turn:t.example.com"], None)],
    ] {
        assert_eq!(p.open_session(S, &servers, true), Err(NetBlock::NoRelay));
    }
    // With one the call goes on; STUN is not used.
    let plan = p
        .open_session(
            S,
            &[
                ice(&["stun:s.example.com"], None),
                ice(&["turns:t.example.com"], Some("u")),
            ],
            true,
        )
        .unwrap();
    assert!(!plan.direct_possible && plan.relays == 1);
    assert!(d.attempts().is_empty());
}

#[tokio::test]
async fn a_broken_proxy_setting_blocks_the_call() {
    let (mut p, _rx, _d) = pump_with(egress(ProxyMode::Blocked, false, &[]), false, false);
    assert_eq!(
        p.open_session(S, &[ice(&["turns:t.example.com"], Some("u"))], false),
        Err(NetBlock::ProxySetting)
    );
}

// ---- what the media process asks for ----

#[tokio::test]
async fn a_direct_socket_is_refused_where_the_rules_say_no_and_nothing_is_opened() {
    let cases: Vec<(Egress, bool, NetBlock)> = vec![
        (direct(), true, NetBlock::DirectForbidden),
        (
            egress(proxy_at(3128), false, &[]),
            false,
            NetBlock::ProxyNoUdp,
        ),
    ];
    for (e, relay_only, why) in cases {
        let (mut p, mut rx, d) = pump_with(e, false, false);
        p.open_session(S, &[ice(&["turns:t.example.com"], Some("u"))], relay_only)
            .unwrap();
        p.net_open(S, SocketId(1), NetTransport::Udp, None);
        assert_eq!(
            next(&mut rx).await,
            NetMsg::Failed {
                session: S,
                socket: SocketId(1),
                failure: NetFailure::Blocked,
                block: Some(why)
            }
        );
        assert!(d.attempts().is_empty(), "{why:?}: {:?}", d.attempts());
        assert_eq!(p.socket_count(S), 0);
    }
}

#[tokio::test]
async fn a_target_that_is_not_an_ice_server_is_refused() {
    let (mut p, mut rx, d) = pump_with(direct(), false, true);
    p.open_session(
        S,
        &[ice(&["turn:t.example.com:3478?transport=tcp"], Some("u"))],
        false,
    )
    .unwrap();
    for (host, port) in [
        ("evil.example.com", 3478),
        ("t.example.com", 22),
        ("127.0.0.1", 3478),
    ] {
        p.net_open(
            S,
            SocketId(2),
            NetTransport::Tcp,
            Some(NetTarget {
                host: host.into(),
                port,
            }),
        );
        assert!(matches!(
            next(&mut rx).await,
            NetMsg::Failed {
                failure: NetFailure::Blocked,
                block: Some(NetBlock::Address),
                ..
            }
        ));
    }
    assert!(d.attempts().is_empty());
    // A socket id twice, an id of the pump's own, a stream without a target, an unknown session.
    p.net_open(S, SocketId(OWN_SOCKET_BASE), NetTransport::Udp, None);
    p.net_open(S, SocketId(3), NetTransport::Tcp, None);
    p.net_open(SessionId(9), SocketId(3), NetTransport::Udp, None);
    for _ in 0..3 {
        assert!(matches!(
            next(&mut rx).await,
            NetMsg::Failed {
                failure: NetFailure::Refused,
                ..
            }
        ));
    }
}

async fn open_host(p: &mut Pump, rx: &mut mpsc::Receiver<NetMsg>, id: u32) -> SocketAddr {
    p.net_open(S, SocketId(id), NetTransport::Udp, None);
    expect(rx, |m| match m {
        NetMsg::Opened {
            socket,
            local: Some(l),
            ..
        } if socket.0 == id => Some(*l),
        _ => None,
    })
    .await
}

#[tokio::test]
async fn datagrams_are_checked_per_destination_both_ways() {
    // The gate that the program uses (not the permissive one): the loopback is no destination.
    let (mut p, mut rx, _d) = pump_with(
        egress(ProxyMode::Direct, false, &["198.51.100.99"]),
        false,
        false,
    );
    p.open_session(S, &[], false).unwrap();
    // (A real socket on the loopback: the dialer is the fake, the gate is the real one for peers.)
    let local = open_host(&mut p, &mut rx, 1).await;
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let to = peer.local_addr().unwrap();
    assert_eq!(
        p.net_send(S, SocketId(1), Some(to), b"x".to_vec()),
        Err(NetBlock::Address)
    );
    let mut buf = [0u8; 16];
    assert!(
        tokio::time::timeout(Duration::from_millis(300), peer.recv_from(&mut buf))
            .await
            .is_err(),
        "nothing was sent"
    );
    // A denied address, and a link-local one.
    for (ip, why) in [
        ("198.51.100.99", NetBlock::DeniedHost),
        ("169.254.169.254", NetBlock::Address),
    ] {
        assert_eq!(
            p.net_send(
                S,
                SocketId(1),
                Some(SocketAddr::new(ip.parse().unwrap(), 9)),
                b"x".to_vec()
            ),
            Err(why)
        );
    }
    // And what arrives from the loopback is dropped before the engine sees it.
    peer.send_to(b"hello", local).await.unwrap();
    silent(&mut rx).await;
}

#[tokio::test]
async fn direct_datagrams_flow_when_the_rules_allow_them() {
    let (mut p, mut rx, _d) = pump_with(direct(), false, true);
    p.open_session(S, &[], false).unwrap();
    let local = open_host(&mut p, &mut rx, 1).await;
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let to = peer.local_addr().unwrap();
    assert!(p.allow_peer(S, to));
    p.net_send(S, SocketId(1), Some(to), b"to the peer".to_vec())
        .unwrap();
    let mut buf = [0u8; 64];
    let (n, from) = tokio::time::timeout(Duration::from_secs(5), peer.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((&buf[..n], from), (&b"to the peer"[..], local));
    peer.send_to(b"back", local).await.unwrap();
    let got = expect(&mut rx, |m| match m {
        NetMsg::Recv { from, data, .. } => Some((*from, data.clone())),
        _ => None,
    })
    .await;
    assert_eq!(got, (Some(to), b"back".to_vec()));
    // Closing the socket frees it.
    p.net_close(S, SocketId(1));
    assert_eq!(p.socket_count(S), 0);
    p.close_session(S);
    assert!(!p.has_session(S));
}

// ---- TURN allocations ----

fn turn_url(host_port: SocketAddr, tcp: bool) -> String {
    format!(
        "turn:t.example.com:{}{}",
        host_port.port(),
        if tcp { "?transport=tcp" } else { "" }
    )
}

async fn candidate_of(rx: &mut mpsc::Receiver<NetMsg>) -> (SocketId, String) {
    expect(rx, |m| match m {
        NetMsg::Candidate { socket, line, .. } => Some((*socket, line.clone())),
        _ => None,
    })
    .await
}

#[tokio::test]
async fn a_relay_is_tried_over_udp_tcp_and_tls() {
    // A server that names all three ways: each gets its allocation (a `turns:` after a TCP one
    // was never tried while only two were gathered). Port 9 of the loopback: nothing answers.
    let (mut p, _rx, d) = pump_with(direct(), true, true);
    p.open_session(
        S,
        &[ice(
            &[
                "turn:t.example.com:9?transport=udp",
                "turn:t.example.com:9?transport=tcp",
                "turns:t.example.com:9",
            ],
            Some("u"),
        )],
        true,
    )
    .unwrap();
    wait_for(|| {
        let a = d.attempts();
        a.iter().any(|x| x == "udp") && a.iter().filter(|x| *x == "tcp").count() == 2
    })
    .await;
}

#[test]
fn a_relay_over_udp_is_preferred_to_one_over_a_stream() {
    let at: SocketAddr = "198.51.100.5:50000".parse().unwrap();
    let priority = |w| {
        relay::relay_candidate(at, 1, w)
            .split(' ')
            .nth(3)
            .unwrap()
            .parse::<u32>()
            .unwrap()
    };
    let (udp, tcp, tls) = (
        priority(gate::Wire::Udp),
        priority(gate::Wire::Tcp),
        priority(gate::Wire::Tls),
    );
    assert_eq!(udp, 16_777_215);
    assert!(udp > tcp && tcp > tls, "{udp} {tcp} {tls}");
    // Still the type preference of a relayed candidate (0) and component 1.
    assert_eq!(tls >> 24, 0);
    assert_eq!(tls & 0xff, 255);
}

#[tokio::test]
async fn a_relay_over_udp_allocates_carries_data_and_is_released() {
    let turn = Turn::udp("u").await;
    let (mut p, mut rx, _d) = pump_with(direct(), true, true);
    p.open_session(S, &[ice(&[&turn_url(turn.addr, false)], Some("u"))], true)
        .unwrap();
    assert!(p.allow_peer(S, peer_addr()));
    let (socket, line) = candidate_of(&mut rx).await;
    assert!(socket.0 >= OWN_SOCKET_BASE);
    // A relayed candidate that names no base address: the peer never learns this one's.
    assert!(
        line.contains("198.51.100.5 50000 typ relay raddr 0.0.0.0 rport 0"),
        "{line}"
    );
    assert!(!line.contains("203.0.113.9"), "{line}");
    expect(&mut rx, |m| {
        matches!(m, NetMsg::GatherDone { .. }).then_some(())
    })
    .await;
    // Not to an address that is no peer, also not through the relay.
    p.net_send(
        S,
        socket,
        Some("198.51.100.77:9".parse().unwrap()),
        b"no".to_vec(),
    )
    .unwrap();
    assert_eq!(p.dropped(S).stranger, 1);
    // To a peer through the relay (two datagrams: the first waits for the permission).
    p.net_send(S, socket, Some(peer_addr()), b"one".to_vec())
        .unwrap();
    p.net_send(S, socket, Some(peer_addr()), b"two".to_vec())
        .unwrap();
    wait_for(|| turn.to_peers.lock().unwrap().len() >= 2).await;
    let got: Vec<Vec<u8>> = turn
        .to_peers
        .lock()
        .unwrap()
        .iter()
        .map(|(_, d)| d.clone())
        .collect();
    assert_eq!(got, [b"one".to_vec(), b"two".to_vec()]);
    // From the peer, back to the engine as a datagram from the peer's address.
    turn.ctl
        .send(Ctl::FromPeer(peer_addr(), b"answer".to_vec()))
        .unwrap();
    let back = expect(&mut rx, |m| match m {
        NetMsg::Recv {
            socket: s,
            from,
            data,
            ..
        } if *s == socket => Some((*from, data.clone())),
        _ => None,
    })
    .await;
    assert_eq!(back, (Some(peer_addr()), b"answer".to_vec()));
    // The call ends: the allocation is released (a Refresh with lifetime 0).
    assert!(turn.server.lock().unwrap().is_allocated());
    p.close_session(S);
    wait_for(|| !turn.server.lock().unwrap().is_allocated()).await;
}

#[tokio::test]
async fn an_ice_restart_releases_the_old_allocation_and_gathers_anew_under_the_same_rules() {
    let turn = Turn::udp("u").await;
    let (mut p, mut rx, _d) = pump_with(direct(), true, true);
    // "Hide my address": relays only.
    p.open_session(S, &[ice(&[&turn_url(turn.addr, false)], Some("u"))], true)
        .unwrap();
    let (first, _) = candidate_of(&mut rx).await;
    expect(&mut rx, |m| {
        matches!(m, NetMsg::GatherDone { .. }).then_some(())
    })
    .await;
    assert!(turn.server.lock().unwrap().is_allocated());
    // The restart: the old allocation goes (and the process is told which socket), a new one is
    // asked for with a socket id that was never used.
    assert_eq!(p.regather(S), vec![first]);
    assert!(!p.has_socket(S, first));
    let (second, line) = candidate_of(&mut rx).await;
    assert!(second.0 > first.0 && second.0 >= OWN_SOCKET_BASE);
    assert!(line.contains("typ relay"), "{line}");
    expect(&mut rx, |m| {
        matches!(m, NetMsg::GatherDone { .. }).then_some(())
    })
    .await;
    assert!(p.has_socket(S, second));
    assert_eq!(p.socket_count(S), 1);
    // A session that does not exist has nothing to gather.
    assert!(p.regather(SessionId(99)).is_empty());
    p.close_session(S);
    wait_for(|| !turn.server.lock().unwrap().is_allocated()).await;
}

async fn wait_for(cond: impl Fn() -> bool) {
    for _ in 0..200 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the condition did not come true");
}

#[tokio::test]
async fn a_relay_over_tcp_through_a_proxy_uses_connect_and_the_login() {
    let turn = Turn::tcp("u").await;
    let proxy = Proxy::new(turn.addr, None).await;
    // The proxy is required, so the only way is the tunnel.
    let (mut p, mut rx, d) = pump_with(egress(proxy_at(proxy.port), true, &[]), true, true);
    p.open_session(
        S,
        &[ice(&["turn:t.example.com:3478?transport=tcp"], Some("u"))],
        true,
    )
    .unwrap();
    assert!(p.allow_peer(S, peer_addr()));
    let (socket, line) = candidate_of(&mut rx).await;
    assert!(line.contains("typ relay"));
    assert_eq!(
        proxy.seen.lock().unwrap().first().map(String::as_str),
        Some("CONNECT t.example.com:3478 HTTP/1.1")
    );
    // Only the proxy was dialled: the TURN server's own name was never resolved here.
    assert!(
        !d.attempts()
            .iter()
            .any(|a| a.starts_with("resolve t.example.com")),
        "{:?}",
        d.attempts()
    );
    // Data flows over the tunnel as ChannelData, padded.
    p.net_send(S, socket, Some(peer_addr()), b"abc".to_vec())
        .unwrap();
    p.net_send(S, socket, Some(peer_addr()), b"abcde".to_vec())
        .unwrap();
    wait_for(|| turn.to_peers.lock().unwrap().len() >= 2).await;
    turn.ctl
        .send(Ctl::FromPeer(peer_addr(), b"zz".to_vec()))
        .unwrap();
    expect(&mut rx, |m| {
        matches!(m, NetMsg::Recv { data, .. } if data == b"zz").then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_proxy_that_refuses_gives_no_candidate_and_no_direct_connection() {
    let turn = Turn::tcp("u").await;
    for status in [403u16, 407, 502] {
        let proxy = Proxy::new(turn.addr, Some(status)).await;
        let (mut p, mut rx, d) = pump_with(egress(proxy_at(proxy.port), true, &[]), true, true);
        p.open_session(
            S,
            &[ice(&["turn:t.example.com:3478?transport=tcp"], Some("u"))],
            true,
        )
        .unwrap();
        expect(&mut rx, |m| {
            matches!(m, NetMsg::GatherDone { .. }).then_some(())
        })
        .await;
        // The TURN server itself was never reached around the proxy.
        assert!(turn.seen().is_empty(), "{status}");
        assert!(
            !d.attempts()
                .iter()
                .any(|a| a.starts_with("resolve t.example.com"))
        );
        // One dial: the proxy.
        assert_eq!(
            d.attempts().iter().filter(|a| *a == "tcp").count(),
            1,
            "{:?}",
            d.attempts()
        );
    }
}

#[tokio::test]
async fn the_proxy_login_goes_as_basic_auth() {
    let turn = Turn::tcp("u").await;
    let proxy = Proxy::new(turn.addr, None).await;
    // The login of the proxy is part of the route (`ProxyTarget::credentials`).
    let dialer = Loopback::default();
    let target = gate::Target::parse("turn:t.example.com:3478?transport=tcp").unwrap();
    let plan = gate::Plan::Proxy(whinchat_tls::route::ProxyTarget {
        url: format!("http://127.0.0.1:{}", proxy.port),
        credentials: Some(("pu".into(), "pp".into())),
    });
    let g = Gate::with(direct(), false).permissive();
    let mut s = netio::stream_to(&dialer, &g, &target, &plan).await.unwrap();
    s.write_all(
        &whinchat_stun::msg::Builder::new(
            whinchat_stun::Method::Binding,
            whinchat_stun::Class::Request,
            [1; 12],
        )
        .finish(None, false),
    )
    .await
    .unwrap();
    wait_for(|| proxy.seen.lock().unwrap().iter().any(|l| l == "auth")).await;
}

#[tokio::test]
async fn http_connect_is_strict_about_the_answer() {
    async fn run(reply: &'static [u8]) -> Result<(), ()> {
        let (mut a, mut b) = tokio::io::duplex(4096);
        let t = tokio::spawn(async move {
            let mut buf = [0u8; 512];
            let _ = b.read(&mut buf).await;
            let _ = b.write_all(reply).await;
        });
        let r = netio::http_connect(&mut a, "t.example.com", 3478, None).await;
        t.await.unwrap();
        r
    }
    assert!(run(b"HTTP/1.1 200 OK\r\n\r\n").await.is_ok());
    assert!(
        run(b"HTTP/1.0 200 Connection established\r\nVia: x\r\n\r\n")
            .await
            .is_ok()
    );
    assert!(
        run(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
            .await
            .is_err()
    );
    assert!(
        run(b"HTTP/1.1 302 Found\r\nLocation: http://x\r\n\r\n")
            .await
            .is_err()
    );
    assert!(run(b"HTTP/1.1 2000 OK\r\n\r\n").await.is_err());
    assert!(run(b"garbage\r\n\r\n").await.is_err());
    // Bytes of the tunnel before it was used: a proxy that does not behave.
    assert!(run(b"HTTP/1.1 200 OK\r\n\r\nSTUN").await.is_err());
    // A header that never ends.
    let (mut a, mut b) = tokio::io::duplex(64 * 1024);
    let t = tokio::spawn(async move {
        let mut buf = [0u8; 512];
        let _ = b.read(&mut buf).await;
        let _ = b.write_all(&vec![b'a'; 20_000]).await;
    });
    assert!(
        netio::http_connect(&mut a, "t.example.com", 3478, None)
            .await
            .is_err()
    );
    let _ = t.await;
    // A host that could split the request.
    let (mut a, _b) = tokio::io::duplex(64);
    assert!(
        netio::http_connect(&mut a, "x\r\nHost: evil", 1, None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn lost_packets_are_repeated_until_the_allocation_comes_up() {
    let turn = Turn::udp("u").await;
    // The first two datagrams of the client are lost: the first request, and its repetition.
    turn.lose.store(2, Ordering::SeqCst);
    let (mut p, mut rx, _d) = pump_with(direct(), true, true);
    p.open_session(S, &[ice(&[&turn_url(turn.addr, false)], Some("u"))], true)
        .unwrap();
    let (_, line) = candidate_of(&mut rx).await;
    assert!(line.contains("typ relay"));
}

#[tokio::test]
async fn a_server_that_never_answers_ends_the_gathering_without_a_candidate() {
    let turn = Turn::udp("u").await;
    turn.lose.store(usize::MAX / 2, Ordering::SeqCst);
    let (mut p, mut rx, _d) = pump_with(direct(), true, true);
    p.open_session(S, &[ice(&[&turn_url(turn.addr, false)], Some("u"))], true)
        .unwrap();
    // The allocation deadline (15 s) is the longest the pump waits.
    let done = tokio::time::timeout(Duration::from_secs(25), async {
        expect(&mut rx, |m| {
            matches!(m, NetMsg::GatherDone { .. }).then_some(())
        })
        .await;
    })
    .await;
    assert!(done.is_ok(), "gathering ended");
}

#[tokio::test]
async fn a_connection_lost_in_the_middle_of_a_call_closes_the_relay_socket() {
    let turn = Turn::tcp("u").await;
    let (mut p, mut rx, _d) = pump_with(direct(), true, true);
    p.open_session(S, &[ice(&[&turn_url(turn.addr, true)], Some("u"))], true)
        .unwrap();
    assert!(p.allow_peer(S, peer_addr()));
    let (socket, _) = candidate_of(&mut rx).await;
    p.net_send(S, socket, Some(peer_addr()), b"x".to_vec())
        .unwrap();
    wait_for(|| !turn.to_peers.lock().unwrap().is_empty()).await;
    turn.ctl.send(Ctl::Kill).unwrap();
    // The engine hears that the socket is gone (its pair fails, it may try another route).
    expect(&mut rx, |m| {
        matches!(m, NetMsg::Closed { socket: s, .. } if *s == socket).then_some(())
    })
    .await;
    // Sending into a dead relay is harmless.
    let _ = p.net_send(S, socket, Some(peer_addr()), b"x".to_vec());
    p.close_session(S);
}

#[tokio::test]
async fn wrong_credentials_end_the_allocation_not_the_pump() {
    let turn = Turn::udp("someone-else").await;
    let (mut p, mut rx, _d) = pump_with(direct(), true, true);
    p.open_session(S, &[ice(&[&turn_url(turn.addr, false)], Some("u"))], true)
        .unwrap();
    expect(&mut rx, |m| {
        matches!(m, NetMsg::GatherDone { .. }).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_peer_on_the_deny_list_gets_no_permission_and_nothing_is_relayed() {
    let turn = Turn::udp("u").await;
    let (mut p, mut rx, _d) = pump_with(
        egress(ProxyMode::Direct, false, &["192.0.2.10"]),
        true,
        true,
    );
    p.open_session(S, &[ice(&[&turn_url(turn.addr, false)], Some("u"))], false)
        .unwrap();
    let (socket, _) = candidate_of(&mut rx).await;
    assert_eq!(
        p.net_send(S, socket, Some(peer_addr()), b"x".to_vec()),
        Err(NetBlock::DeniedHost)
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(turn.to_peers.lock().unwrap().is_empty());
    assert!(!turn.seen().contains(&"CreatePermission".to_string()));
}

#[tokio::test]
async fn a_reflexive_address_is_learnt_from_a_stun_server_on_the_direct_socket() {
    // A STUN server on the loopback that answers a Binding request with the sender's address.
    let stun = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let stun_addr = stun.local_addr().unwrap();
    let t = tokio::spawn(async move {
        let mut buf = [0u8; 1500];
        loop {
            let Ok((n, from)) = stun.recv_from(&mut buf).await else {
                return;
            };
            if let Ok(m) = whinchat_stun::Message::parse(&buf[..n]) {
                let mut b =
                    whinchat_stun::Builder::new(m.method, whinchat_stun::Class::Success, m.txid);
                // (Pretend the sender has a public address.)
                b.attr(&whinchat_stun::Attr::XorMappedAddress(SocketAddr::new(
                    [93, 184, 216, 34].into(),
                    from.port(),
                )));
                let _ = stun.send_to(&b.finish(None, true), from).await;
            }
        }
    });
    let (mut p, mut rx, _d) = pump_with(direct(), true, true);
    p.open_session(
        S,
        &[ice(
            &[&format!("stun:s.example.com:{}", stun_addr.port())],
            None,
        )],
        false,
    )
    .unwrap();
    let local = open_host(&mut p, &mut rx, 1).await;
    let (socket, line) = candidate_of(&mut rx).await;
    assert_eq!(socket, SocketId(1));
    assert!(
        line.contains("93.184.216.34") && line.contains("typ srflx"),
        "{line}"
    );
    assert!(
        line.contains(&format!("raddr 127.0.0.1 rport {}", local.port())),
        "{line}"
    );
    t.abort();
}

#[tokio::test]
async fn the_direct_socket_sits_on_the_default_route_not_on_the_way_to_the_stun_server() {
    // A STUN server reached through another interface (here the loopback; in life a container
    // bridge or a VPN) must not choose the local address the peer is offered.
    for (url, probe) in [
        ("stun:127.0.0.1:9", "192.0.2.1"),
        ("stun:[::1]:9", "2001:db8::1"),
    ] {
        let (mut p, mut rx, d) = pump_with(direct(), true, true);
        p.open_session(S, &[ice(&[url], None)], false).unwrap();
        open_host(&mut p, &mut rx, 1).await;
        let towards = d.towards.lock().unwrap().clone();
        assert_eq!(towards, [probe.parse::<IpAddr>().unwrap()], "{url}");
    }
}

#[tokio::test]
async fn a_private_account_server_lets_its_relay_be_in_the_private_network() {
    // The gate of the program: the address classes count. Literals, so nothing is resolved.
    let (mut p, _rx, d) = pump_with(direct(), false, false);
    let lan = [ice(&["turns:10.0.0.5:5349"], Some("u"))];
    assert_eq!(p.open_session(S, &lan, true), Err(NetBlock::Address));
    let plan = p.open_session_with(S, &lan, true, true).unwrap();
    assert!(plan.relays == 1 && plan.note.is_none(), "{plan:?}");
    // Loopback and link-local never, and the deny list holds.
    for url in ["turns:127.0.0.1:5349", "turns:[fe80::1]:5349"] {
        assert_eq!(
            p.open_session_with(S, &[ice(&[url], Some("u"))], true, true),
            Err(NetBlock::Address),
            "{url}"
        );
    }
    let (mut p, _rx, _d) = pump_with(
        egress(ProxyMode::Direct, false, &["10.0.0.5"]),
        false,
        false,
    );
    assert_eq!(
        p.open_session_with(S, &lan, true, true),
        Err(NetBlock::DeniedHost)
    );
    assert!(d.attempts().is_empty(), "{:?}", d.attempts());
}

#[tokio::test]
async fn hide_my_address_never_contacts_a_stun_server() {
    let (mut p, mut rx, d) = pump_with(direct(), true, true);
    p.open_session(
        S,
        &[
            ice(&["stun:s.example.com"], None),
            ice(&["turn:t.example.com:9?transport=tcp"], Some("u")),
        ],
        true,
    )
    .unwrap();
    // The relay server is tried (and fails: nothing listens), the STUN server never.
    expect(&mut rx, |m| {
        matches!(m, NetMsg::GatherDone { .. }).then_some(())
    })
    .await;
    assert!(
        !d.attempts().iter().any(|a| a.contains("s.example.com")),
        "{:?}",
        d.attempts()
    );
    p.net_open(S, SocketId(1), NetTransport::Udp, None);
    assert!(matches!(
        next(&mut rx).await,
        NetMsg::Failed {
            block: Some(NetBlock::DirectForbidden),
            ..
        }
    ));
}

#[tokio::test]
async fn limits_hold() {
    let (mut p, mut rx, _d) = pump_with(direct(), false, true);
    p.open_session(S, &[], false).unwrap();
    for id in 1..=MAX_SOCKETS as u32 {
        p.net_open(S, SocketId(id), NetTransport::Udp, None);
    }
    p.net_open(S, SocketId(100), NetTransport::Udp, None);
    let mut refused = 0;
    let mut opened = 0;
    while opened < MAX_SOCKETS || refused < 1 {
        match next(&mut rx).await {
            NetMsg::Opened { .. } => opened += 1,
            NetMsg::Failed {
                failure: NetFailure::Refused,
                ..
            } => refused += 1,
            m => panic!("{m:?}"),
        }
    }
    assert_eq!(p.socket_count(S), MAX_SOCKETS);
    // An oversized datagram is dropped, not queued.
    assert_eq!(
        p.net_send(
            S,
            SocketId(1),
            Some("127.0.0.1:9".parse().unwrap()),
            vec![0; 40_000]
        ),
        Ok(())
    );
    let _ = channel_data(0x4000, b"", false);
}

/// "Hide my IP address": the media process may ask for a socket to a STUN server that the call
/// was given (the server is in the ICE list), but under the rule nothing but relays is used: no
/// datagram goes to a server that would learn this device's address.
#[tokio::test]
async fn hide_my_address_refuses_a_socket_to_a_stun_server_asked_for_by_the_media_process() {
    let (mut p, mut rx, d) = pump_with(direct(), false, true);
    p.open_session(
        S,
        &[
            ice(&["stun:s.example.com:3478"], None),
            ice(&["turn:t.example.com:3478?transport=tcp"], Some("u")),
        ],
        true,
    )
    .unwrap();
    p.net_open(
        S,
        SocketId(1),
        NetTransport::Udp,
        Some(NetTarget {
            host: "s.example.com".into(),
            port: 3478,
        }),
    );
    assert!(matches!(
        next(&mut rx).await,
        NetMsg::Failed {
            failure: NetFailure::Blocked,
            ..
        }
    ));
    assert!(d.attempts().is_empty(), "{:?}", d.attempts());
    assert_eq!(p.socket_count(S), 0);
}

// ---- a media process that was taken over ----

/// What a hostile media process may ask for: datagrams to any address of its choosing. Only the
/// peers of the call (the candidates the interface accepted) get them; the rest is dropped and
/// counted, and nothing arrives anywhere else.
#[tokio::test]
async fn a_hostile_media_process_reaches_only_the_peers_of_the_call() {
    let (mut p, mut rx, _d) = pump_with(direct(), false, true);
    p.open_session(S, &[], false).unwrap();
    let _local = open_host(&mut p, &mut rx, 1).await;
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    assert!(p.allow_peer(S, peer.local_addr().unwrap()));
    let targets = [
        stranger.local_addr().unwrap(),
        "203.0.113.50:443".parse().unwrap(),
        "[2001:db8::5]:443".parse().unwrap(),
        // The peer's address, on another port.
        SocketAddr::new(peer.local_addr().unwrap().ip(), 9),
    ];
    for to in targets {
        assert_eq!(p.net_send(S, SocketId(1), Some(to), b"x".to_vec()), Ok(()));
    }
    assert_eq!(
        p.dropped(S),
        Dropped {
            stranger: targets.len() as u64,
            over_budget: 0
        }
    );
    // The peer gets its datagram; the stranger nothing.
    p.net_send(
        S,
        SocketId(1),
        Some(peer.local_addr().unwrap()),
        b"to the peer".to_vec(),
    )
    .unwrap();
    let mut buf = [0u8; 64];
    let (n, _) = tokio::time::timeout(Duration::from_secs(5), peer.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf[..n], b"to the peer");
    assert!(
        tokio::time::timeout(Duration::from_millis(300), stranger.recv_from(&mut buf))
            .await
            .is_err()
    );
    // An IPv4-mapped spelling of the peer is the peer.
    let mapped = match peer.local_addr().unwrap() {
        SocketAddr::V4(a) => SocketAddr::new(IpAddr::V6(a.ip().to_ipv6_mapped()), a.port()),
        a @ SocketAddr::V6(_) => a,
    };
    p.net_send(S, SocketId(1), Some(mapped), b"again".to_vec())
        .unwrap();
    assert_eq!(p.dropped(S).stranger, targets.len() as u64);
    // A session of its own holds at most `MAX_PEERS` addresses.
    for port in 1..=MAX_PEERS as u16 {
        let _ = p.allow_peer(S, SocketAddr::new("198.51.100.1".parse().unwrap(), port));
    }
    assert!(!p.allow_peer(S, "198.51.100.2:1".parse().unwrap()));
    assert!(!p.allow_peer(SessionId(99), peer.local_addr().unwrap()));
}

/// Each ICE restart brings new candidates of the other side. They count against `MAX_PEERS` per
/// round, so five restarts of 60 candidates still give a new route; the round before stays a peer
/// until the next restart (the old route carries the call meanwhile), older ones do not.
#[tokio::test]
async fn the_peer_limit_starts_again_with_each_ice_restart() {
    let (mut p, mut rx, _d) = pump_with(direct(), false, true);
    p.open_session(S, &[], false).unwrap();
    let _local = open_host(&mut p, &mut rx, 1).await;
    let first = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let first_addr = first.local_addr().unwrap();
    let mut buf = [0u8; 64];
    for round in 0..5u8 {
        p.peer_round(S, &format!("v=0\r\na=ice-ufrag:round{round}\r\n"));
        // A second SDP of the same round (no restart) changes nothing.
        p.peer_round(S, &format!("v=0\r\na=ice-ufrag:round{round}\r\n"));
        if round == 0 {
            assert!(p.allow_peer(S, first_addr));
        }
        for port in 1..=60u16 {
            let addr = SocketAddr::new(IpAddr::V4([198, 51, 100, round].into()), port);
            assert!(p.allow_peer(S, addr), "round {round}, port {port}");
        }
        match round {
            // The round before the restart still gets its datagrams.
            1 => {
                p.net_send(S, SocketId(1), Some(first_addr), b"old".to_vec())
                    .unwrap();
                let (n, _) =
                    tokio::time::timeout(Duration::from_secs(5), first.recv_from(&mut buf))
                        .await
                        .unwrap()
                        .unwrap();
                assert_eq!(&buf[..n], b"old");
                assert_eq!(p.dropped(S).stranger, 0);
            }
            // Two restarts later it is no peer any more.
            2 => {
                p.net_send(S, SocketId(1), Some(first_addr), b"gone".to_vec())
                    .unwrap();
                assert_eq!(p.dropped(S).stranger, 1);
            }
            _ => {}
        }
    }
}

/// A peer that restarts ICE again and again: after `MAX_ICE_ROUNDS` rounds new credentials start
/// no new round, the peers stay and count on against `MAX_PEERS`, so the targets end.
#[tokio::test]
async fn the_ice_rounds_of_a_session_are_limited() {
    let (mut p, _rx, _d) = pump_with(direct(), false, true);
    p.open_session(S, &[], false).unwrap();
    let round = |p: &mut Pump, n: usize| {
        p.peer_round(S, &format!("v=0\r\na=ice-ufrag:round{n}\r\n"));
        (1..=60u16)
            .filter(|&port| {
                p.allow_peer(
                    S,
                    SocketAddr::new(IpAddr::V4([198, 51, 100, n as u8].into()), port),
                )
            })
            .count()
    };
    for n in 0..MAX_ICE_ROUNDS {
        assert_eq!(round(&mut p, n), 60, "round {n}");
    }
    // One more restart: the 60 of the last round still count.
    let more = round(&mut p, MAX_ICE_ROUNDS);
    let rest = (1..=MAX_PEERS as u16)
        .filter(|&port| p.allow_peer(S, SocketAddr::new([203, 0, 113, 1].into(), port)))
        .count();
    assert_eq!(more + rest, MAX_PEERS - 60);
}

/// A peer that sends an ICE check from an address it never announced (behind a NAT that maps
/// anew per destination) becomes a peer: the answer must go there. Anything else it sends does
/// not make an address a peer.
#[tokio::test]
async fn an_ice_check_from_an_unannounced_address_makes_it_a_peer() {
    let (mut p, mut rx, _d) = pump_with(direct(), false, true);
    p.open_session(S, &[], false).unwrap();
    let _local = open_host(&mut p, &mut rx, 1).await;
    let noise: SocketAddr = "198.51.100.20:4000".parse().unwrap();
    let checker: SocketAddr = "198.51.100.21:4000".parse().unwrap();
    p.note_recv(
        S,
        Some(noise),
        b"not a check at all, longer than twenty",
        false,
    );
    let (_, check) = whinchat_stun::binding_request();
    // A Binding success response is no check either.
    let mut response = check.clone();
    response[..2].copy_from_slice(&[0x01, 0x01]);
    p.note_recv(S, Some(noise), &response, false);
    p.note_recv(S, Some(checker), &check, false);
    p.net_send(S, SocketId(1), Some(noise), b"x".to_vec())
        .unwrap();
    assert_eq!(p.dropped(S).stranger, 1);
    p.net_send(S, SocketId(1), Some(checker), b"x".to_vec())
        .unwrap();
    assert_eq!(p.dropped(S).stranger, 1);
}

/// An ICE check from a private network makes no peer unless the call accepts private candidates:
/// otherwise a participant who gets one check through (or a forged sender address) would make
/// this device send into its own network, which the candidate rule forbids.
#[tokio::test]
async fn an_ice_check_from_a_private_network_needs_the_consent_of_the_call() {
    // The gate of the program: a private address passes it, only the peer list holds it back.
    let (mut p, mut rx, _d) = pump_with(direct(), false, false);
    p.open_session(S, &[], false).unwrap();
    let _local = open_host(&mut p, &mut rx, 1).await;
    let (_, check) = whinchat_stun::binding_request();
    for lan in [
        "192.168.1.20:4000",
        "10.0.0.7:4000",
        "[fd12::7]:4000",
        "100.64.1.2:4000",
    ] {
        let lan: SocketAddr = lan.parse().unwrap();
        p.note_recv(S, Some(lan), &check, false);
        assert!(p.peers_of(S).is_empty(), "{lan}");
    }
    // With consent (a server in a private network, or the person's switch) it is a peer.
    let lan: SocketAddr = "192.168.1.20:4000".parse().unwrap();
    p.note_recv(S, Some(lan), &check, true);
    assert_eq!(p.peers_of(S), [lan]);
}

/// The send budget of a call: a burst beyond it is dropped, the sessions of one call share it,
/// another call has its own.
#[tokio::test]
async fn the_send_budget_of_a_call_holds() {
    let (mut p, mut rx, _d) = pump_with(direct(), false, true);
    let s2 = SessionId(2);
    let other = SessionId(3);
    for s in [S, s2, other] {
        p.open_session(s, &[], false).unwrap();
    }
    p.share_limit(s2, S);
    let _ = open_host(&mut p, &mut rx, 1).await;
    for s in [s2, other] {
        p.net_open(s, SocketId(1), NetTransport::Udp, None);
        expect(&mut rx, |m| {
            matches!(m, NetMsg::Opened { session, .. } if *session == s).then_some(())
        })
        .await;
    }
    let sink = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let to = sink.local_addr().unwrap();
    for s in [S, s2, other] {
        assert!(p.allow_peer(s, to));
    }
    // The clock of the buckets stands still from here on (no `.await` follows), so a slow
    // runner cannot refill them between two sends.
    tokio::time::pause();
    // Packets: twice the budget at once.
    let tries = 2 * u64::from(MAX_PACKETS_PER_SECOND);
    for _ in 0..tries {
        p.net_send(S, SocketId(1), Some(to), vec![0; 100]).unwrap();
    }
    assert_eq!(p.dropped(S).over_budget, tries / 2);
    // The second session of the call finds the budget spent; another call does not.
    p.net_send(s2, SocketId(1), Some(to), vec![0; 100]).unwrap();
    assert_eq!(p.dropped(s2).over_budget, 1);
    p.net_send(other, SocketId(1), Some(to), vec![0; 100])
        .unwrap();
    assert_eq!(p.dropped(other).over_budget, 0);
    // Bytes: large datagrams spend the byte budget before the packet budget.
    let big = super::MAX_NET_BYTES;
    // (Less the 100 bytes `other` sent above.)
    let fit = (MAX_BYTES_PER_SECOND as usize - 100) / big;
    for _ in 0..2 * fit {
        p.net_send(other, SocketId(1), Some(to), vec![0; big])
            .unwrap();
    }
    assert_eq!(p.dropped(other).over_budget, fit as u64);
}

/// The bucket refills with the time: half a second gives half the budget back.
#[test]
fn the_send_budget_refills_with_time() {
    let mut l = Limit::new();
    let t0 = l.at;
    let drain = |l: &mut Limit, at| {
        let mut n = 0u32;
        while l.take_at(at, 10) {
            n += 1;
        }
        n
    };
    assert_eq!(drain(&mut l, t0), MAX_PACKETS_PER_SECOND);
    let half = drain(&mut l, t0 + Duration::from_millis(500));
    assert!(
        (MAX_PACKETS_PER_SECOND / 2 - 1..=MAX_PACKETS_PER_SECOND / 2).contains(&half),
        "{half}"
    );
    assert_eq!(
        drain(&mut l, t0 + Duration::from_secs(10)),
        MAX_PACKETS_PER_SECOND,
        "never more than one second"
    );
}
