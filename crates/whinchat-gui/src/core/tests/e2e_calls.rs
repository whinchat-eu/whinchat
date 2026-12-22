//! Calls end to end: two instances of the program's core (each with its own profile folder, its
//! own sandboxed `whinchat-media` process, its own synthetic devices and its own network pump)
//! sign in to a local Synapse as two users, share a private room, and call each other. The
//! signalling goes through the real Matrix backend and the homeserver, the TURN server comes from
//! the homeserver's `/voip/turnServer` (a local coturn), and the media goes over real UDP on the
//! loopback. A synthetic 440 Hz tone is what the microphone of one side makes; what arrives is
//! measured at the other side's (fake) speaker.
//!
//! Ignored by default; they need the instances of `scripts/call-integration.sh`
//! (`WHINCHAT_MATRIX_ENV`, `WHINCHAT_CALL_TURN_PORT`) and a built `whinchat-media` next to the test
//! binary (the script builds it). Without the env file they skip. Nothing here opens a real
//! microphone, speaker, camera or screen; the sign-ins stay in memory and the profile files go to
//! a temporary folder.
//!
//! "Bad networks" are made in the pump's own socket layer: [`Rig`] gives each side a [`Dialer`]
//! whose datagram sockets drop, delay, reorder or swallow what is sent (no `tc`, no root).

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use whinchat_backend_matrix::test_support::TestFactory;
use whinchat_plugin_net::Egress;
use whinchat_protocol::{CallDirection, CallError, CallKind, CallState, EndReason};
use whinchat_tls::netconf::{NetConf, ProxyMode};

use super::*;
use crate::core::CallCommand;
use crate::core::calls::{CallRoute, CallRow, CallsConfig, LogOutcome, MediaMode, Timeouts};
use crate::core::devices::synthetic::{Probe, Signal, SyntheticDevices};
use crate::core::devices::{DevicesConfig, Slot};
use crate::core::hub::calls_net::NetSetup;
use crate::core::hub::calls_net::io::{BoxFut, Datagram, Dialer, Stream, SystemDialer};

// ---- the instances ----

struct Instance {
    url: String,
    ca: Vec<u8>,
    users: HashMap<String, (String, String)>,
    /// The port of the coturn that Synapse hands out (what is not it is "the peer"): UDP and
    /// TCP; and its TLS port (`turns:`), with the file of the authority that signed its
    /// certificate.
    turn_port: u16,
    turn_tls_port: u16,
    turn_ca: PathBuf,
}

/// Whether a missing instance fails the test (the script sets this) or skips it.
fn required() -> bool {
    std::env::var_os("WHINCHAT_CALL_REQUIRED").is_some()
}

/// The instances' settings, or `None` (the test skips) without them.
fn instance() -> Option<Instance> {
    let found = instance_from_env();
    assert!(
        found.is_some() || !required(),
        "the call test instances are required but not there"
    );
    found
}

fn instance_from_env() -> Option<Instance> {
    let path = std::env::var_os("WHINCHAT_MATRIX_ENV").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/matrix-instance/matrix.env"),
        Into::into,
    );
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("skipped: no Matrix test instance env file");
        return None;
    };
    let vars: HashMap<&str, &str> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .collect();
    let users = ["alice", "bob"]
        .into_iter()
        .map(|u| {
            let k = u.to_uppercase();
            let user = vars.get(format!("WHINCHAT_MATRIX_{k}_USER").as_str())?;
            let pw = vars.get(format!("WHINCHAT_MATRIX_{k}_PASSWORD").as_str())?;
            Some((u.to_string(), ((*user).to_string(), (*pw).to_string())))
        })
        .collect::<Option<_>>()?;
    let port = |name| std::env::var(name).ok()?.parse().ok();
    Some(Instance {
        url: (*vars.get("WHINCHAT_MATRIX_URL")?).to_string(),
        ca: std::fs::read(vars.get("WHINCHAT_MATRIX_CA")?).ok()?,
        users,
        turn_port: port("WHINCHAT_CALL_TURN_PORT")?,
        turn_tls_port: port("WHINCHAT_CALL_TURN_TLS_PORT")?,
        turn_ca: std::env::var_os("WHINCHAT_CALL_TURN_CA")?.into(),
    })
}

macro_rules! instance {
    () => {
        match instance() {
            Some(i) => i,
            None => return,
        }
    };
}

fn path_part(s: &str) -> String {
    s.replace('!', "%21")
        .replace('#', "%23")
        .replace(':', "%3A")
        .replace('@', "%40")
}

impl Instance {
    async fn api(
        &self,
        http: &reqwest::Client,
        method: reqwest::Method,
        path: &str,
        token: Option<&str>,
        body: &serde_json::Value,
    ) -> serde_json::Value {
        let mut r = http
            .request(method, format!("{}{path}", self.url))
            .header("Content-Type", "application/json")
            .body(body.to_string());
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        let bytes = r.send().await.unwrap().bytes().await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn login(&self, http: &reqwest::Client, name: &str) -> String {
        let (user, pw) = &self.users[name];
        let v = self
            .api(
                http,
                reqwest::Method::POST,
                "/_matrix/client/v3/login",
                None,
                &serde_json::json!({"type": "m.login.password",
                    "identifier": {"type": "m.id.user", "user": user}, "password": pw}),
            )
            .await;
        v["access_token"].as_str().expect("a login").to_string()
    }

    /// A new private room of two (Synapse refuses a call invitation in a public room): alice
    /// creates it and invites bob, bob joins. Both people are in it before the cores sign in.
    async fn room_of_two(&self) -> String {
        let http = reqwest::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_pem(&self.ca).unwrap())
            .no_proxy()
            .build()
            .unwrap();
        let (alice, bob) = (
            self.login(&http, "alice").await,
            self.login(&http, "bob").await,
        );
        let made = self
            .api(
                &http,
                reqwest::Method::POST,
                "/_matrix/client/v3/createRoom",
                Some(&alice),
                &serde_json::json!({"name": unique("Call room"), "preset": "private_chat",
                    "invite": [format!("@{}:localhost", self.users["bob"].0)]}),
            )
            .await;
        let room = made["room_id"].as_str().expect("a room").to_string();
        let joined = self
            .api(
                &http,
                reqwest::Method::POST,
                &format!("/_matrix/client/v3/join/{}", path_part(&room)),
                Some(&bob),
                &serde_json::json!({}),
            )
            .await;
        assert_eq!(joined["room_id"], room.as_str(), "{joined}");
        room
    }
}

fn unique(what: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!("{what} {}-{}", std::process::id(), t.as_nanos())
}

/// Polls `done` for `secs` seconds.
async fn within(secs: u64, what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(Instant::now() < end, "timeout waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---- the bad network ----

/// What the network between the two sides does to a datagram that leaves one of them. The same
/// knobs for both sides; the counters are per side.
struct Wire {
    /// Per mille of datagrams dropped.
    loss: AtomicU32,
    /// Per mille of datagrams held back 30 to 90 ms (so that later ones overtake them).
    reorder: AtomicU32,
    /// Every datagram is delayed this long (milliseconds).
    delay_ms: AtomicU32,
    /// Everything is dropped (a path that went away without a word).
    black: AtomicBool,
    /// Sockets opened before the socket with this number are dead (the address they sat on went
    /// away); the ones opened later work.
    dead_below: AtomicUsize,
    rng: AtomicU64,
    turn_port: u16,
    turn_tls_port: u16,
    /// The one way to the TURN server this side may use; the others are refused at once (the
    /// server names all three, so each test picks one).
    only: Way,
    /// Datagrams sent to the TURN server, to anything else (the peer), and dropped on purpose.
    to_turn: AtomicU64,
    to_peer: AtomicU64,
    dropped: AtomicU64,
    /// Datagram sockets that are open now.
    open: AtomicUsize,
    opened: AtomicUsize,
    /// Connections made to the TURN server's TCP or TLS port, and connections refused (another
    /// way than `only`, or anything that is not the TURN server).
    tcp_to_turn: AtomicU64,
    tcp_refused: AtomicU64,
    tcp_other: AtomicU64,
    /// Datagrams, connections and name lookups refused because they went neither to the loopback
    /// nor to [`FAKE_IP`]: a test must never reach a real service (a public STUN server, say).
    /// A side whose count is not 0 fails its test when it is dropped.
    escaped: AtomicU64,
}

/// How a side reaches the TURN server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Udp,
    Tcp,
    Tls,
}

impl Wire {
    fn new(turn: (u16, u16), only: Way, seed: u64) -> Arc<Self> {
        Arc::new(Self {
            loss: AtomicU32::new(0),
            reorder: AtomicU32::new(0),
            delay_ms: AtomicU32::new(0),
            black: AtomicBool::new(false),
            dead_below: AtomicUsize::new(0),
            rng: AtomicU64::new(seed | 1),
            turn_port: turn.0,
            turn_tls_port: turn.1,
            only,
            to_turn: AtomicU64::new(0),
            to_peer: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            open: AtomicUsize::new(0),
            opened: AtomicUsize::new(0),
            tcp_to_turn: AtomicU64::new(0),
            tcp_refused: AtomicU64::new(0),
            tcp_other: AtomicU64::new(0),
            escaped: AtomicU64::new(0),
        })
    }

    /// Whether a packet to `ip` stays on this machine (the loopback or [`FAKE_IP`]); counts the
    /// ones that would not.
    fn stays_here(&self, ip: IpAddr) -> bool {
        let here = ip == FAKE_IP || ip.is_loopback();
        if !here {
            self.escaped.fetch_add(1, Ordering::Relaxed);
        }
        here
    }

    fn roll(&self) -> u32 {
        // xorshift64: reproducible for one seed, which is all a test needs.
        let mut x = self.rng.load(Ordering::Relaxed);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng.store(x, Ordering::Relaxed);
        u32::try_from((x >> 32) % 1000).unwrap_or(0)
    }

    /// What happens to a datagram to `to`: `None` it is dropped, else it leaves after this long.
    fn fate(&self, to: SocketAddr) -> Option<Duration> {
        if to.port() == self.turn_port {
            self.to_turn.fetch_add(1, Ordering::Relaxed);
        } else {
            self.to_peer.fetch_add(1, Ordering::Relaxed);
        }
        if self.black.load(Ordering::Relaxed) || self.roll() < self.loss.load(Ordering::Relaxed) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let mut ms = u64::from(self.delay_ms.load(Ordering::Relaxed));
        if self.roll() < self.reorder.load(Ordering::Relaxed) {
            ms += 30 + u64::from(self.roll() % 60);
        }
        Some(Duration::from_millis(ms))
    }
}

/// The address the two sides and the TURN server announce for themselves. The media program
/// refuses loopback candidates on purpose (a peer must not make it send to its own host), so the
/// sockets, which really sit on 127.0.0.1, are *called* 192.0.2.10 (TEST-NET-1): the socket layer
/// below turns that address into 127.0.0.1 on the way out and back on the way in, and coturn does
/// the same for its relay addresses (`external-ip` in `scripts/call-integration.sh`). Nothing
/// leaves the machine and no real interface is needed.
const FAKE_IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 10));
const REAL_IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

/// A datagram socket on the loopback whose sends go through the [`Wire`].
struct BadUdp {
    sock: Arc<tokio::net::UdpSocket>,
    wire: Arc<Wire>,
    /// The number of this socket on its side (for `Wire::dead_below`).
    serial: usize,
}

impl BadUdp {
    fn dead(&self) -> bool {
        self.serial < self.wire.dead_below.load(Ordering::Relaxed)
    }
}

impl Drop for BadUdp {
    fn drop(&mut self) {
        self.wire.open.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Datagram for BadUdp {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(SocketAddr::new(FAKE_IP, self.sock.local_addr()?.port()))
    }

    fn send_to<'a>(&'a self, data: &'a [u8], named: SocketAddr) -> BoxFut<'a, io::Result<usize>> {
        Box::pin(async move {
            if !self.wire.stays_here(named.ip()) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let to = if named.ip() == FAKE_IP {
                SocketAddr::new(REAL_IP, named.port())
            } else {
                named
            };
            if self.dead() {
                self.wire.dropped.fetch_add(1, Ordering::Relaxed);
                return Ok(data.len());
            }
            match self.wire.fate(named) {
                None => Ok(data.len()),
                Some(d) if d.is_zero() => self.sock.send_to(data, to).await,
                Some(d) => {
                    let (sock, wire, bytes) = (self.sock.clone(), self.wire.clone(), data.to_vec());
                    tokio::spawn(async move {
                        tokio::time::sleep(d).await;
                        if !wire.black.load(Ordering::Relaxed) {
                            let _ = sock.send_to(&bytes, to).await;
                        }
                    });
                    Ok(data.len())
                }
            }
        })
    }

    fn recv_from<'a>(&'a self, buf: &'a mut [u8]) -> BoxFut<'a, io::Result<(usize, SocketAddr)>> {
        Box::pin(async move {
            loop {
                let (n, from) = self.sock.recv_from(buf).await?;
                // A path that is black delivers nothing in either direction.
                if !self.wire.black.load(Ordering::Relaxed) && !self.dead() {
                    let from = if from.ip() == REAL_IP {
                        SocketAddr::new(FAKE_IP, from.port())
                    } else {
                        from
                    };
                    return Ok((n, from));
                }
            }
        })
    }
}

/// The system's sockets, except that datagram sockets sit on 127.0.0.1 and go through the wire.
#[derive(Debug)]
struct BadDialer {
    wire: Arc<Wire>,
}

impl std::fmt::Debug for Wire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Wire")
    }
}

impl Dialer for BadDialer {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFut<'a, io::Result<Vec<IpAddr>>> {
        // Addresses only: a name lookup would already ask the resolver, maybe a real one.
        Box::pin(async move {
            match host.trim_matches(['[', ']']).parse::<IpAddr>() {
                Ok(ip) if self.wire.stays_here(ip) => Ok(vec![ip]),
                Ok(_) => Err(io::ErrorKind::PermissionDenied.into()),
                Err(_) => {
                    self.wire.escaped.fetch_add(1, Ordering::Relaxed);
                    Err(io::ErrorKind::PermissionDenied.into())
                }
            }
        })
    }

    fn udp_socket(&self, _toward: IpAddr) -> BoxFut<'_, io::Result<Arc<dyn Datagram>>> {
        Box::pin(async move {
            // A side that reaches the TURN server over a stream has no datagram socket at all.
            if self.wire.only != Way::Udp {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let sock = tokio::net::UdpSocket::bind(("127.0.0.1", 0)).await?;
            self.wire.open.fetch_add(1, Ordering::SeqCst);
            let serial = self.wire.opened.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(BadUdp {
                sock: Arc::new(sock),
                wire: self.wire.clone(),
                serial,
            }) as Arc<dyn Datagram>)
        })
    }

    fn tcp(&self, named: SocketAddr) -> BoxFut<'_, io::Result<Box<dyn Stream>>> {
        Box::pin(async move {
            let w = &self.wire;
            if !w.stays_here(named.ip()) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let way = if named.port() == w.turn_port {
                Way::Tcp
            } else if named.port() == w.turn_tls_port {
                Way::Tls
            } else {
                w.tcp_other.fetch_add(1, Ordering::Relaxed);
                return Err(io::ErrorKind::PermissionDenied.into());
            };
            if named.ip() != FAKE_IP || way != w.only {
                w.tcp_refused.fetch_add(1, Ordering::Relaxed);
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            w.tcp_to_turn.fetch_add(1, Ordering::Relaxed);
            SystemDialer
                .tcp(SocketAddr::new(REAL_IP, named.port()))
                .await
        })
    }

    fn tls<'a>(
        &'a self,
        host: &'a str,
        io: Box<dyn Stream>,
    ) -> BoxFut<'a, io::Result<Box<dyn Stream>>> {
        SystemDialer.tls(host, io)
    }
}

/// The socket layer of these tests sends nothing to a real address: a datagram, a connection and
/// a name lookup toward one are refused and counted (the count fails the test of a side); the
/// loopback and [`FAKE_IP`] work.
#[tokio::test]
async fn the_test_sockets_refuse_and_count_what_would_leave_the_machine() {
    let wire = Wire::new((0, 0), Way::Udp, 1);
    let dialer = BadDialer { wire: wire.clone() };
    let sock = dialer.udp_socket(FAKE_IP).await.unwrap();
    let echo = tokio::net::UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
    let port = echo.local_addr().unwrap().port();
    // A public STUN server's kind of address (TEST-NET-3 here, so it could not leave anyway).
    let public = SocketAddr::from(([203, 0, 113, 7], 3478));
    let refused = sock.send_to(b"x", public).await.unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    assert!(dialer.tcp(public).await.is_err());
    assert!(dialer.resolve("stun.example.com").await.is_err());
    assert!(dialer.resolve("203.0.113.7").await.is_err());
    assert_eq!(wire.escaped.load(Ordering::Relaxed), 4);
    // What stays here goes through, uncounted.
    sock.send_to(b"a", SocketAddr::new(FAKE_IP, port))
        .await
        .unwrap();
    sock.send_to(b"b", SocketAddr::new(REAL_IP, port))
        .await
        .unwrap();
    assert_eq!(dialer.resolve("192.0.2.10").await.unwrap(), vec![FAKE_IP]);
    let mut buf = [0u8; 8];
    for want in [b"a", b"b"] {
        let (n, _) = tokio::time::timeout(Duration::from_secs(5), echo.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&buf[..n], want);
    }
    assert_eq!(wire.escaped.load(Ordering::Relaxed), 4);
}

// ---- one side ----

struct Side {
    h: Harness,
    wire: Arc<Wire>,
    probe: Arc<Probe>,
    /// The fake network watcher of this side: the test says when its network changed.
    watch: Arc<crate::core::netwatch::Fake>,
    /// The link to the media program this side runs (its own path, so the process can be told
    /// from the other side's).
    exe: PathBuf,
    account: String,
    user: String,
}

/// The two sides of a test.
struct Rig {
    a: Side,
    b: Side,
    room: String,
}

fn media_exe() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("WHINCHAT_MEDIA_EXE") {
        return Some(p.into());
    }
    // The test binary lies somewhere below `target/debug`, the program in it.
    std::env::current_exe()
        .ok()?
        .ancestors()
        .skip(1)
        .take(6)
        .map(|d| d.join("whinchat-media"))
        .find(|p| p.is_file())
}

fn timeouts() -> Timeouts {
    Timeouts {
        ring: Duration::from_secs(120),
        calling: Duration::from_secs(120),
        connecting: Duration::from_secs(40),
        reconnecting: Duration::from_secs(40),
        ice_restart: Duration::from_secs(8),
    }
}

fn open_rules() -> Egress {
    Egress::new(
        NetConf {
            proxy: ProxyMode::Direct,
            ..NetConf::default()
        },
        None,
        Vec::new(),
    )
}

/// A core of its own: its profile folder, its backend factory, its media program, its devices and
/// its pump with the bad network. `backends` puts the real backend of the test into the config
/// (its factory and the place of its profile files).
fn start_side(
    name: &str,
    user: &str,
    exe: &Path,
    seed: u64,
    turn: (u16, u16),
    only: Way,
    backends: impl FnOnce(&mut CoreConfig, &Path),
) -> Side {
    let dir = temp_dir(name);
    let own_exe = dir.join("media").join("whinchat-media");
    std::fs::create_dir_all(own_exe.parent().unwrap()).unwrap();
    // A link of its own (the program is large): its path tells this side's process from the other's.
    std::os::unix::fs::symlink(exe, &own_exe).unwrap();
    let devices = Arc::new(SyntheticDevices::new());
    let probe = devices.probe();
    let wire = Wire::new(turn, only, seed);
    let watch = crate::core::netwatch::Fake::new(Duration::from_millis(300));
    let fake = FakeFactory::new(&[]);
    let h = {
        let (wire, run_exe, net_watch) = (wire.clone(), own_exe.clone(), watch.clone());
        start_in(dir, &fake, move |config, dir| {
            backends(config, dir);
            config.calls = CallsConfig {
                media: MediaMode::Process(run_exe),
                timeouts: timeouts(),
                net: NetSetup {
                    dialer: Some(Arc::new(BadDialer { wire })),
                    egress: Some(open_rules()),
                    gather: true,
                    // Loopback is not a public address; the tests run on it.
                    permissive: true,
                },
                devices: DevicesConfig { factory: devices },
                net_watch: Some(net_watch),
            };
        })
    };
    Side {
        h,
        wire,
        probe,
        watch,
        exe: own_exe,
        account: String::new(),
        user: user.to_string(),
    }
}

/// A core with the real Matrix backend.
fn matrix_side(name: &str, i: &Instance, user: &str, exe: &Path, seed: u64, only: Way) -> Side {
    let ca = i.ca.clone();
    let turn = (i.turn_port, i.turn_tls_port);
    start_side(name, user, exe, seed, turn, only, move |config, dir| {
        let matrix = Arc::new(TestFactory::new(dir.join("matrix"), Some(&ca)).unwrap());
        config.factories = vec![matrix.clone()];
        config.paths.profile_dir = Some(Arc::new(move |backend, profile| {
            (backend == "matrix" && !profile.is_empty()).then(|| matrix.profile_file(profile))
        }));
    })
}

async fn sign_in(side: &mut Side, i: &Instance) {
    let (user, pw) = &i.users[&side.user];
    side.h.send(Command::BeginPasswordSignIn {
        backend: "matrix".into(),
        server: i.url.clone(),
        user: user.clone(),
        password: Password(pw.clone()),
    });
    let h = &side.h;
    within(60, "sign-in", || {
        let s = h.core.snapshot();
        s.sign_in_state == "done" || s.sign_in_state == "failed"
    })
    .await;
    let s = h.core.snapshot();
    assert_eq!(s.sign_in_state, "done", "{}", s.error_text);
    side.account = s.last_added_account;
}

async fn rig(name: &str, i: &Instance, hide_ip: bool) -> Option<Rig> {
    rig_over(name, i, hide_ip, Way::Udp).await
}

/// Two sides that reach the TURN server only over `only`.
async fn rig_over(name: &str, i: &Instance, hide_ip: bool, only: Way) -> Option<Rig> {
    let Some(exe) = media_exe() else {
        assert!(
            !required(),
            "no whinchat-media below the test binary's folder"
        );
        eprintln!(
            "skipped: no whinchat-media next to the test binary (cargo build -p whinchat-media)"
        );
        return None;
    };
    let room = i.room_of_two().await;
    let seed = u64::from(std::process::id()) << 20;
    let mut a = matrix_side(&format!("{name}-a"), i, "alice", &exe, seed + 1, only);
    let mut b = matrix_side(&format!("{name}-b"), i, "bob", &exe, seed + 2, only);
    // The authority of coturn's certificate, as a person adds their own (network settings): the
    // `turns:` connection is verified as every other, against it and the system's.
    whinchat_tls::netconf::set_extra_roots(Vec::new());
    for s in [&a, &b] {
        s.h.send(Command::AddCaFile(i.turn_ca.display().to_string()));
    }
    within(10, "the own authority", || {
        !whinchat_tls::netconf::extra_roots().is_empty()
    })
    .await;
    sign_in(&mut a, i).await;
    sign_in(&mut b, i).await;
    for s in [&a, &b] {
        let (h, account, room) = (&s.h, s.account.clone(), room.clone());
        within(60, "the room", || {
            h.core
                .conversation_rows()
                .iter()
                .any(|c| c.account_id == account && c.conv_id == room)
        })
        .await;
        if hide_ip {
            h.send(Command::SetCallsHideIp(true));
        }
    }
    Some(Rig { a, b, room })
}

impl Drop for Side {
    fn drop(&mut self) {
        // The profile folder of the side (in the system's temporary folder).
        let _ = std::fs::remove_dir_all(&self.h.dir);
        let escaped = self.wire.escaped.load(Ordering::Relaxed);
        if escaped > 0 && !std::thread::panicking() {
            panic!(
                "{}: {escaped} datagrams, connections or lookups toward something else than the \
                 loopback and {FAKE_IP} were refused",
                self.user
            );
        }
    }
}

impl Side {
    /// What this side's speaker plays while `secs` pass (see [`Rig::hear`]).
    async fn hear(&self, secs: f64) -> Heard {
        let probe = &self.probe;
        let before = probe.written();
        tokio::time::sleep(Duration::from_secs_f64(secs)).await;
        let n = usize::try_from(probe.written() - before).unwrap();
        let played = probe.played();
        let take = n.min(played.len());
        Heard::of(&played[played.len() - take..], secs)
    }

    fn calls(&self, room: &str) -> Vec<CallRow> {
        self.h
            .core
            .calls_view()
            .calls
            .into_iter()
            .filter(|c| c.conversation == room)
            .collect()
    }

    fn state(&self, room: &str) -> Option<CallState> {
        self.calls(room).first().map(|c| c.state)
    }

    fn outcomes(&self, room: &str) -> Vec<LogOutcome> {
        self.h
            .core
            .calls_view()
            .log
            .iter()
            .filter(|l| l.conversation == room)
            .map(|l| l.outcome)
            .collect()
    }

    fn command(&self, c: CallCommand) {
        self.h.send(Command::Call(c));
    }

    /// The pid of this side's media process, if it runs (its program is this side's own link).
    fn media_pid(&self) -> Option<u32> {
        for e in std::fs::read_dir("/proc").ok()?.flatten() {
            let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            // `exe` of the sandboxed process is closed to us (it is not dumpable); its `cmdline` is not.
            let cmdline = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
            if cmdline.split(|b| *b == 0).next() == Some(self.exe.as_os_str().as_encoded_bytes()) {
                return Some(pid);
            }
        }
        None
    }
}

impl Rig {
    fn both(&self, f: impl Fn(&Wire)) {
        f(&self.a.wire);
        f(&self.b.wire);
    }

    /// `a` calls `b`; `b` accepts; both are `Active` (or the test fails).
    async fn connect(&self) {
        self.connect_as(CallKind::Audio).await;
    }

    /// The same as a voice or a video call.
    async fn connect_as(&self, kind: CallKind) {
        self.a.command(CallCommand::Start {
            account: self.a.account.clone(),
            conversation: self.room.clone(),
            kind,
        });
        within(30, "b rings", || {
            self.b.state(&self.room) == Some(CallState::Ringing)
        })
        .await;
        let ring = self.b.calls(&self.room).remove(0);
        assert_eq!(ring.direction, CallDirection::Incoming);
        assert_eq!(ring.kind, kind);
        // Nothing that listens or films opens for a call that only rings (the speaker plays the
        // ring tone).
        for slot in [Slot::Microphone, Slot::Camera, Slot::Screen] {
            assert_eq!(self.b.probe.open_now(slot), 0, "{slot:?} before the answer");
        }
        self.b.command(CallCommand::Accept {
            account: self.b.account.clone(),
            call: ring.call,
            kind,
        });
        let started = Instant::now();
        let end = started + Duration::from_secs(40);
        while !(self.a.state(&self.room) == Some(CallState::Active)
            && self.b.state(&self.room) == Some(CallState::Active))
        {
            assert!(
                Instant::now() < end,
                "timeout waiting for both sides to be active:\n{}",
                self.dump()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        eprintln!(
            "connected {:?} after the answer; datagrams a: turn {} peer {}, b: turn {} peer {}",
            started.elapsed(),
            self.a.wire.to_turn.load(Ordering::Relaxed),
            self.a.wire.to_peer.load(Ordering::Relaxed),
            self.b.wire.to_turn.load(Ordering::Relaxed),
            self.b.wire.to_peer.load(Ordering::Relaxed),
        );
    }

    /// What `listener` hears while `secs` pass: the share of the energy that is the 440 Hz tone
    /// (1.0 is a pure tone, 0 is silence or noise), the level, and the samples that came.
    async fn hear(&self, listener: &Side, secs: f64) -> Heard {
        listener.hear(secs).await
    }

    /// Ends the call from `a` and checks that both sides end with a hangup and hold nothing.
    async fn hang_up(&self) {
        let call = self.a.calls(&self.room).remove(0);
        self.a.command(CallCommand::Hangup {
            account: self.a.account.clone(),
            call: call.call,
        });
        within(30, "both calls are over", || {
            self.a.calls(&self.room).is_empty() && self.b.calls(&self.room).is_empty()
        })
        .await;
        for side in [&self.a, &self.b] {
            assert_eq!(
                side.outcomes(&self.room),
                vec![LogOutcome::Ended(EndReason::Hangup)],
                "{}",
                side.user
            );
        }
        self.assert_clean().await;
    }

    /// What the two sides know, for the message of a failed test.
    fn dump(&self) -> String {
        [&self.a, &self.b]
            .iter()
            .map(|s| {
                format!(
                    "{}: calls {:?}, log {:?}, datagrams turn {} peer {} dropped {}, sockets open {}",
                    s.user,
                    s.calls(&self.room).iter().map(|c| (c.state, c.route)).collect::<Vec<_>>(),
                    s.outcomes(&self.room),
                    s.wire.to_turn.load(Ordering::Relaxed),
                    s.wire.to_peer.load(Ordering::Relaxed),
                    s.wire.dropped.load(Ordering::Relaxed),
                    s.wire.open.load(Ordering::SeqCst),
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// No device and no socket is left.
    async fn assert_clean(&self) {
        for side in [&self.a, &self.b] {
            within(10, "devices and sockets are closed", || {
                !side.probe.any_open() && side.wire.open.load(Ordering::SeqCst) == 0
            })
            .await;
            for slot in [Slot::Microphone, Slot::Speaker, Slot::Camera, Slot::Screen] {
                assert_eq!(side.probe.open_now(slot), 0, "{} {slot:?}", side.user);
            }
        }
    }
}

// ---- the sound ----

#[derive(Debug, Clone, Copy)]
struct Heard {
    /// Share of the energy that is the tone.
    tone: f64,
    /// Root mean square of the samples (the microphone's tone has about 7071).
    rms: f64,
    /// Samples that came, against samples a call of this length carries.
    arrived: f64,
}

impl Heard {
    fn of(x: &[i16], secs: f64) -> Self {
        // The first 0.3 s of a window are skipped: what the jitter buffer still held from before.
        let skip = (0.3 * 48_000.0) as usize;
        let body = if x.len() > 2 * skip { &x[skip..] } else { x };
        let n = body.len().max(1) as f64;
        let energy: f64 = body.iter().map(|s| f64::from(*s).powi(2)).sum();
        let w = 2.0 * std::f64::consts::PI * 440.0 / 48_000.0;
        let (mut re, mut im) = (0.0, 0.0);
        for (i, s) in body.iter().enumerate() {
            let (sin, cos) = (w * i as f64).sin_cos();
            re += f64::from(*s) * cos;
            im += f64::from(*s) * sin;
        }
        let tone = if energy > 0.0 {
            2.0 * (re * re + im * im) / (n * energy)
        } else {
            0.0
        };
        Self {
            tone,
            rms: (energy / n).sqrt(),
            arrived: x.len() as f64 / (secs * 48_000.0),
        }
    }
}

fn tone_of(side: &Side, signal: Signal) {
    side.probe.set_signal(signal);
}

// ---- the tests ----

/// The call log of the hub on stderr (`RUST_LOG`, default: warnings of the calls).
fn logs() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "whinchat::calls=debug".into()),
        )
        .with_test_writer()
        .try_init();
}

/// A tone from `a` to `b`, then from `b` to `a`. The side that sends none is silent, so the
/// direction is proven: the listener of the silent side hears nothing but silence.
async fn tone_both_ways(r: &Rig) -> [Heard; 4] {
    tone_of(&r.a, Signal::Tone);
    tone_of(&r.b, Signal::Silence);
    let (ab, a_silent) = tokio::join!(r.hear(&r.b, 4.0), r.hear(&r.a, 4.0));
    eprintln!("a to b: {ab:?}; a hears meanwhile: {a_silent:?}");
    tone_of(&r.a, Signal::Silence);
    tone_of(&r.b, Signal::Tone);
    // The change of direction needs a moment to arrive; the window skips the start anyway.
    tokio::time::sleep(Duration::from_millis(800)).await;
    let (ba, b_silent) = tokio::join!(r.hear(&r.a, 4.0), r.hear(&r.b, 4.0));
    eprintln!("b to a: {ba:?}; b hears meanwhile: {b_silent:?}");
    [ab, ba, a_silent, b_silent]
}

fn assert_tones(h: &[Heard; 4]) {
    for (what, h) in [("a to b", h[0]), ("b to a", h[1])] {
        assert!(h.tone > 0.9, "{what}: tone share {h:?}");
        assert!(h.rms > 3000.0, "{what}: level {h:?}");
        assert!(h.arrived > 0.8, "{what}: arrived {h:?}");
    }
    for (what, h) in [
        ("a hears while only a talks", h[2]),
        ("b hears while only b talks", h[3]),
    ] {
        assert!(h.rms < 300.0, "{what}: nothing but silence expected {h:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the call test instances (scripts/call-integration.sh)"]
async fn a_matrix_call_carries_a_tone_both_ways_over_a_direct_route() {
    let i = instance!();
    logs();
    let Some(r) = rig("e2e-direct", &i, false).await else {
        return;
    };
    r.connect().await;
    let rows = (r.a.calls(&r.room).remove(0), r.b.calls(&r.room).remove(0));
    assert_eq!(rows.0.direction, CallDirection::Outgoing);
    assert_eq!(rows.1.direction, CallDirection::Incoming);
    assert_tones(&tone_both_ways(&r).await);
    // Both ends really are direct (the media process's own report), the peer is reached without
    // the relay, and the TURN server of the homeserver was used (allocations are datagrams to it).
    for side in [&r.a, &r.b] {
        let row = side.calls(&r.room).remove(0);
        assert_eq!(row.route, CallRoute::Direct, "{}", side.user);
        assert!(!row.hide_ip);
        assert_eq!(row.security, whinchat_protocol::CallSecurity::TransportOnly);
        assert!(
            side.wire.to_peer.load(Ordering::Relaxed) > 200,
            "{}",
            side.user
        );
        assert!(
            side.wire.to_turn.load(Ordering::Relaxed) > 0,
            "{}: no TURN request",
            side.user
        );
    }
    r.hang_up().await;
}

/// A video call through the homeserver's signalling and, with "hide my IP address", through
/// coturn: the synthetic cameras' pictures (VP8 in each side's sandboxed media process) arrive on
/// the other side, the tone goes both ways next to them, and the camera closes with the call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the call test instances (scripts/call-integration.sh)"]
async fn a_matrix_video_call_carries_pictures_both_ways_through_the_relay() {
    let i = instance!();
    logs();
    let Some(r) = rig("e2e-video", &i, true).await else {
        return;
    };
    r.connect_as(CallKind::Video).await;
    let ids = (
        r.a.calls(&r.room).remove(0).call,
        r.b.calls(&r.room).remove(0).call,
    );
    within(30, "pictures both ways", || {
        !r.a.h.core.call_frame_url(&r.a.account, &ids.0).is_empty()
            && !r.b.h.core.call_frame_url(&r.b.account, &ids.1).is_empty()
    })
    .await;
    for side in [&r.a, &r.b] {
        let row = side.calls(&r.room).remove(0);
        assert_eq!(row.kind, CallKind::Video, "{}", side.user);
        assert_eq!(row.route, CallRoute::Relayed, "{}", side.user);
        assert_eq!(side.probe.open_now(Slot::Camera), 1, "{}", side.user);
        assert_eq!(
            side.wire.to_peer.load(Ordering::Relaxed),
            0,
            "{}: a datagram straight to the peer",
            side.user
        );
    }
    assert_tones(&tone_both_ways(&r).await);
    // The pictures keep coming both ways: a new one replaces the one seen above (the test pattern
    // moves with every frame).
    let first = (
        r.a.h.core.call_frame_url(&r.a.account, &ids.0),
        r.b.h.core.call_frame_url(&r.b.account, &ids.1),
    );
    within(10, "a newer picture on both sides", || {
        r.a.h.core.call_frame_url(&r.a.account, &ids.0) != first.0
            && r.b.h.core.call_frame_url(&r.b.account, &ids.1) != first.1
    })
    .await;
    r.hang_up().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the call test instances (scripts/call-integration.sh)"]
async fn with_hide_my_address_all_media_goes_through_the_relay() {
    let i = instance!();
    let Some(r) = rig("e2e-hidden", &i, true).await else {
        return;
    };
    r.connect().await;
    assert_tones(&tone_both_ways(&r).await);
    // A bad network does not make the relay leak: 10 % loss on the way to the relay, still no
    // datagram to the peer, the tone still there.
    tone_of(&r.a, Signal::Tone);
    tone_of(&r.b, Signal::Silence);
    r.both(|w| w.loss.store(100, Ordering::Relaxed));
    let lossy = window(&r, "hidden address, 10 % loss", 6.0).await;
    r.both(|w| w.loss.store(0, Ordering::Relaxed));
    assert!(lossy.tone > 0.9 && lossy.arrived > 0.8, "{lossy:?}");
    for side in [&r.a, &r.b] {
        let row = side.calls(&r.room).remove(0);
        assert!(row.hide_ip, "{}", side.user);
        assert_eq!(row.route, CallRoute::Relayed, "{}", side.user);
        assert!(!row.direct_path);
        // Not a single datagram left for anything but the TURN server, and the media flowed
        // through it: this device's address never reached the peer.
        assert_eq!(
            side.wire.to_peer.load(Ordering::Relaxed),
            0,
            "{}",
            side.user
        );
        assert!(
            side.wire.to_turn.load(Ordering::Relaxed) > 400,
            "{}",
            side.user
        );
        // The streams to the TURN server were refused here (this test is the UDP one).
        assert_eq!(side.wire.tcp_to_turn.load(Ordering::Relaxed), 0);
        assert_eq!(side.wire.tcp_other.load(Ordering::Relaxed), 0);
    }
    r.hang_up().await;
}

/// "Hide my IP address" on both sides, the TURN server reached over a stream only (`way`, TCP or
/// TLS; no datagram socket is opened at all): the tone both ways, both routes relayed, and no
/// connection to anything but the TURN server's port. `scripts/call-integration.sh` with
/// `CALL_CAPTURE=1` proves the same with a packet capture.
async fn hidden_over_a_stream(name: &str, way: Way) {
    let i = instance!();
    logs();
    let Some(r) = rig_over(name, &i, true, way).await else {
        return;
    };
    r.connect().await;
    assert_tones(&tone_both_ways(&r).await);
    for side in [&r.a, &r.b] {
        let row = side.calls(&r.room).remove(0);
        let w = &side.wire;
        eprintln!(
            "{}: route {:?}, datagram sockets {}, streams to the TURN server {}, refused {}, \
             to anything else {}",
            side.user,
            row.route,
            w.opened.load(Ordering::SeqCst),
            w.tcp_to_turn.load(Ordering::Relaxed),
            w.tcp_refused.load(Ordering::Relaxed),
            w.tcp_other.load(Ordering::Relaxed),
        );
        assert!(row.hide_ip, "{}", side.user);
        assert_eq!(row.route, CallRoute::Relayed, "{}", side.user);
        assert!(!row.direct_path);
        assert_eq!(w.opened.load(Ordering::SeqCst), 0, "{}", side.user);
        assert_eq!(w.to_peer.load(Ordering::Relaxed), 0, "{}", side.user);
        assert_eq!(w.tcp_other.load(Ordering::Relaxed), 0, "{}", side.user);
        assert!(w.tcp_to_turn.load(Ordering::Relaxed) >= 1, "{}", side.user);
    }
    r.hang_up().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the call test instances (scripts/call-integration.sh)"]
async fn with_hide_my_address_over_turn_tcp_all_media_goes_through_the_relay() {
    hidden_over_a_stream("e2e-hidden-tcp", Way::Tcp).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the call test instances (scripts/call-integration.sh)"]
async fn with_hide_my_address_over_turn_tls_all_media_goes_through_the_relay() {
    hidden_over_a_stream("e2e-hidden-tls", Way::Tls).await;
}

/// Measures the tone at `b` for a window and prints it with the number of datagrams dropped.
async fn window(r: &Rig, what: &str, secs: f64) -> Heard {
    let dropped = |r: &Rig| {
        r.a.wire.dropped.load(Ordering::Relaxed) + r.b.wire.dropped.load(Ordering::Relaxed)
    };
    let before = dropped(r);
    let h = r.hear(&r.b, secs).await;
    eprintln!("{what}: {h:?}, dropped on purpose: {}", dropped(r) - before);
    h
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the call test instances (scripts/call-integration.sh)"]
async fn a_call_survives_loss_reordering_and_a_short_blackhole() {
    let i = instance!();
    let Some(r) = rig("e2e-bad", &i, false).await else {
        return;
    };
    r.connect().await;
    tone_of(&r.a, Signal::Tone);
    tone_of(&r.b, Signal::Silence);
    let clean = window(&r, "clean", 4.0).await;
    assert!(clean.tone > 0.9 && clean.arrived > 0.8, "{clean:?}");

    r.both(|w| w.loss.store(50, Ordering::Relaxed));
    let five = window(&r, "5 % loss", 8.0).await;
    r.both(|w| w.loss.store(200, Ordering::Relaxed));
    let twenty = window(&r, "20 % loss", 8.0).await;
    r.both(|w| w.loss.store(0, Ordering::Relaxed));
    r.both(|w| w.reorder.store(300, Ordering::Relaxed));
    let reordered = window(&r, "30 % of the datagrams held back 30 to 90 ms", 8.0).await;
    r.both(|w| w.reorder.store(0, Ordering::Relaxed));
    r.both(|w| w.delay_ms.store(120, Ordering::Relaxed));
    let delayed = window(&r, "120 ms delay each way", 6.0).await;
    r.both(|w| w.delay_ms.store(0, Ordering::Relaxed));

    // A blackhole of three seconds: nothing arrives, then the call is as before.
    r.both(|w| w.black.store(true, Ordering::Relaxed));
    tokio::time::sleep(Duration::from_secs(3)).await;
    let states: Vec<_> = [&r.a, &r.b].iter().map(|s| s.state(&r.room)).collect();
    r.both(|w| w.black.store(false, Ordering::Relaxed));
    eprintln!("states at the end of the 3 s blackhole: {states:?}");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let healed = window(&r, "after the 3 s blackhole", 6.0).await;
    assert_eq!(r.a.state(&r.room), Some(CallState::Active));
    assert_eq!(r.b.state(&r.room), Some(CallState::Active));

    assert!(five.tone > 0.85 && five.arrived > 0.7, "{five:?}");
    assert!(twenty.tone > 0.6 && twenty.arrived > 0.5, "{twenty:?}");
    assert!(
        reordered.tone > 0.85 && reordered.arrived > 0.7,
        "{reordered:?}"
    );
    assert!(delayed.tone > 0.9 && delayed.arrived > 0.7, "{delayed:?}");
    assert!(healed.tone > 0.9 && healed.arrived > 0.8, "{healed:?}");
    r.hang_up().await;
}

/// The path swallows everything for `secs` seconds. What happens is recorded (the state of both
/// sides by the second); what is asserted is that the call shows `Reconnecting` and then either
/// heals with the tone or ends with a reason on both sides, devices and sockets closed.
async fn blackhole(name: &str, secs: u64) {
    let i = instance!();
    let Some(r) = rig(name, &i, false).await else {
        return;
    };
    r.connect().await;
    tone_of(&r.a, Signal::Tone);
    tone_of(&r.b, Signal::Silence);
    r.both(|w| w.black.store(true, Ordering::Relaxed));
    let start = Instant::now();
    let mut seen: Vec<(u64, Option<CallState>, Option<CallState>)> = Vec::new();
    let mut last = (None, None);
    while start.elapsed() < Duration::from_secs(secs) {
        let now = (r.a.state(&r.room), r.b.state(&r.room));
        if now != last {
            seen.push((start.elapsed().as_secs(), now.0, now.1));
            last = now;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    r.both(|w| w.black.store(false, Ordering::Relaxed));
    eprintln!("during the blackhole of {secs} s (second, a, b): {seen:?}");
    // Then up to 60 s for the call to settle: back to Active with the tone, or over.
    let settle = Instant::now();
    let mut after: Vec<(u64, Option<CallState>, Option<CallState>)> = Vec::new();
    let mut last = (None, None);
    loop {
        let now = (r.a.state(&r.room), r.b.state(&r.room));
        if now != last {
            after.push((settle.elapsed().as_secs(), now.0, now.1));
            last = now;
        }
        let both_active = now == (Some(CallState::Active), Some(CallState::Active));
        let over = now.0.is_none() && now.1.is_none();
        if both_active || over || settle.elapsed() > Duration::from_secs(60) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("after the blackhole (second, a, b): {after:?}");
    assert!(
        seen.iter()
            .any(|(_, a, b)| *a == Some(CallState::Reconnecting)
                || *b == Some(CallState::Reconnecting)),
        "a path that is dead for {secs} s shows as reconnecting: {seen:?}"
    );
    let healed = r.a.state(&r.room) == Some(CallState::Active)
        && r.b.state(&r.room) == Some(CallState::Active);
    if healed {
        let h = window(&r, "after the blackhole", 6.0).await;
        eprintln!("RESULT: the call healed by itself: {h:?}");
        assert!(h.tone > 0.8, "{h:?}");
        r.hang_up().await;
    } else {
        eprintln!(
            "RESULT: the call did not heal: a {:?} b {:?}; log a {:?} b {:?}",
            r.a.state(&r.room),
            r.b.state(&r.room),
            r.a.outcomes(&r.room),
            r.b.outcomes(&r.room)
        );
        // Whatever it is, it is not a hang: both sides are over, with a reason, devices closed.
        assert!(r.a.calls(&r.room).is_empty() && r.b.calls(&r.room).is_empty());
        r.assert_clean().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the call test instances (scripts/call-integration.sh)"]
async fn a_blackhole_of_ten_seconds_is_reconnecting_and_then_heals_or_ends() {
    blackhole("e2e-black10", 10).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the call test instances (scripts/call-integration.sh)"]
async fn a_blackhole_of_twenty_seconds_is_reconnecting_and_then_heals_or_ends() {
    blackhole("e2e-black20", 20).await;
}

/// The caller's address goes away (its sockets die) and its network watcher says so: the caller
/// restarts ICE at once, the new offer travels as `m.call.negotiate`, the callee answers the same
/// way, and the tone is back long before the outage timer (8 s) would even have asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the call test instances (scripts/call-integration.sh)"]
async fn a_changed_network_restarts_a_matrix_call_through_negotiate() {
    let i = instance!();
    logs();
    let Some(r) = rig("e2e-netchange", &i, false).await else {
        return;
    };
    r.connect().await;
    tone_of(&r.a, Signal::Tone);
    tone_of(&r.b, Signal::Silence);
    let before = window(&r, "before the change", 3.0).await;
    assert!(before.tone > 0.8, "{before:?}");
    let opened = r.a.wire.opened.load(Ordering::SeqCst);
    r.a.wire.dead_below.store(opened, Ordering::SeqCst);
    let changed = Instant::now();
    assert!(r.a.watch.fire(crate::core::netwatch::Change::Network));
    // New sockets for the new round: the restart was asked for.
    within(5, "new sockets of the restart", || {
        r.a.wire.opened.load(Ordering::SeqCst) > opened
    })
    .await;
    // The tone comes back (in windows of a second) well before the ICE timeout.
    let mut healed = None;
    while changed.elapsed() < Duration::from_secs(20) {
        let h = r.hear(&r.b, 1.0).await;
        // (Most of the second must have come: the rest of the buffer before the change does not.)
        if h.tone > 0.8 && h.arrived > 0.7 {
            healed = Some(changed.elapsed());
            break;
        }
    }
    eprintln!("RESULT: tone back after {healed:?}; {}", r.dump());
    let healed = healed.unwrap_or_else(|| panic!("the tone did not come back: {}", r.dump()));
    assert!(healed < Duration::from_secs(8), "{healed:?}");
    for side in [&r.a, &r.b] {
        assert_eq!(
            side.state(&r.room),
            Some(CallState::Active),
            "{}",
            side.user
        );
        assert!(side.outcomes(&r.room).is_empty(), "{}", side.user);
    }
    let after = window(&r, "after the restart", 3.0).await;
    assert!(after.tone > 0.8, "{after:?}");
    r.hang_up().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the call test instances (scripts/call-integration.sh)"]
async fn a_killed_media_process_ends_the_call_with_a_reason_and_leaks_nothing() {
    let i = instance!();
    let Some(r) = rig("e2e-kill", &i, false).await else {
        return;
    };
    r.connect().await;
    let pid = r.a.media_pid().expect("a's media process runs");
    // It is the sandboxed program: seccomp in filter mode and no new privileges.
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    eprintln!(
        "media process {pid}: {}",
        status
            .lines()
            .filter(|l| l.starts_with("Seccomp:") || l.starts_with("NoNewPrivs:"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert!(status.contains("Seccomp:\t2"), "{status}");
    assert!(status.contains("NoNewPrivs:\t1"));
    assert!(r.a.probe.open_now(Slot::Microphone) == 1 && r.a.probe.open_now(Slot::Speaker) == 1);

    let killed = Instant::now();
    let ok = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap()
        .success();
    assert!(ok);
    within(20, "a's call is over", || r.a.calls(&r.room).is_empty()).await;
    eprintln!("a's call ended {:?} after the kill", killed.elapsed());
    assert_eq!(
        r.a.outcomes(&r.room),
        vec![LogOutcome::Ended(EndReason::Failed(CallError::Media))]
    );
    within(30, "b's call is over", || r.b.calls(&r.room).is_empty()).await;
    eprintln!(
        "b's call ended {:?} after the kill: {:?}",
        killed.elapsed(),
        r.b.outcomes(&r.room)
    );
    assert_eq!(
        r.b.outcomes(&r.room),
        vec![LogOutcome::Ended(EndReason::Hangup)]
    );
    r.assert_clean().await;
    assert!(r.a.media_pid().is_none() || r.a.media_pid() != Some(pid));

    // The next call works: a new media process is started for it.
    r.connect().await;
    assert_ne!(r.a.media_pid(), Some(pid));
    tone_of(&r.a, Signal::Tone);
    tone_of(&r.b, Signal::Silence);
    let h = window(&r, "the call after the kill", 4.0).await;
    assert!(h.tone > 0.9 && h.arrived > 0.8, "{h:?}");
    let call = r.a.calls(&r.room).remove(0);
    r.a.command(CallCommand::Hangup {
        account: r.a.account.clone(),
        call: call.call,
    });
    within(30, "the second call is over", || {
        r.a.calls(&r.room).is_empty() && r.b.calls(&r.room).is_empty()
    })
    .await;
    r.assert_clean().await;
}

// ---- Nextcloud Talk ----

/// A core with the real Talk backend (not signed in yet).
fn talk_side(
    name: &str,
    ti: &super::talk::Instance,
    user: &str,
    exe: &Path,
    seed: u64,
    turn: (u16, u16),
) -> Side {
    let ca = ti.ca.clone();
    start_side(name, user, exe, seed, turn, Way::Udp, move |config, dir| {
        let talk = Arc::new(
            whinchat_backend_selfhosted::test_support::TestFactory::new(
                dir.join("talk"),
                Some(&ca),
            )
            .unwrap(),
        );
        config.factories = vec![talk.clone()];
        config.paths.profile_dir = Some(Arc::new(move |backend, profile| {
            (backend == "talk" && !profile.is_empty()).then(|| talk.profile_file(profile))
        }));
    })
}

/// Two cores with the real Talk backend, signed in as alice and bob to the local Nextcloud
/// (`scripts/talk-instance.sh`, with the Talk app installed from the app store),
/// and the one-to-one conversation of the two. The signalling is Talk's internal one (polling): the
/// instance has no signalling server for groups. No TURN server: the call is direct.
async fn talk_rig(name: &str, ti: &super::talk::Instance) -> Option<Rig> {
    let Some(exe) = media_exe() else {
        assert!(
            !required(),
            "no whinchat-media below the test binary's folder"
        );
        return None;
    };
    let seed = u64::from(std::process::id()) << 20;
    let mut a = talk_side(&format!("{name}-a"), ti, "alice", &exe, seed + 1, (0, 0));
    let mut b = talk_side(&format!("{name}-b"), ti, "bob", &exe, seed + 2, (0, 0));
    a.account = super::talk::sign_in_talk(&a.h, ti, "alice").await;
    // The conversation of the two: the direct one in both lists, with the same token.
    let direct = |s: &Side| {
        s.h.core
            .conversation_rows()
            .into_iter()
            .find(|c| c.account_id == s.account && c.kind == "direct")
            .map(|c| c.conv_id)
    };
    // Talk lists a one-to-one conversation for the invited person only after the first message.
    within(90, "alice's direct conversation", || direct(&a).is_some()).await;
    let room = direct(&a).unwrap();
    a.h.select(&a.account, &room);
    within(60, "alice's history", || {
        a.h.core.snapshot().current_account_id == a.account
    })
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let hello = unique("hello");
    a.h.send(send_cmd(&a.account, &room, &hello));
    within(60, "the first message is confirmed", || {
        a.h.core
            .message_rows()
            .iter()
            .any(|m| m.text == hello && m.from_me && !m.pending && !m.failed)
    })
    .await;
    // (Found: a core that is signed in already does not learn of a conversation that is created
    // for it later, within 90 s; so bob signs in only now.)
    b.account = super::talk::sign_in_talk(&b.h, ti, "bob").await;
    let end = Instant::now() + Duration::from_secs(90);
    while direct(&a).is_none() || direct(&b).is_none() {
        let seen = |s: &Side| {
            (
                s.h.core
                    .conversation_rows()
                    .iter()
                    .map(|c| (c.title.clone(), c.kind.clone()))
                    .collect::<Vec<_>>(),
                s.h.core
                    .accounts_rows()
                    .iter()
                    .map(|r| (r.state.clone(), r.error_text.clone()))
                    .collect::<Vec<_>>(),
            )
        };
        assert!(
            Instant::now() < end,
            "no direct conversation: a {:?}, b {:?}",
            seen(&a),
            seen(&b)
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(direct(&b).unwrap(), room);
    // Calls are offered only where the server can carry them.
    within(30, "the call capability", || {
        let caps = |s: &Side| {
            s.h.core
                .accounts_rows()
                .into_iter()
                .any(|r| r.account_id == s.account && r.state == "connected")
        };
        caps(&a) && caps(&b)
    })
    .await;
    Some(Rig { a, b, room })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the Talk test instance (scripts/call-integration.sh with CALL_TALK=1)"]
async fn a_talk_call_carries_a_tone_both_ways_through_internal_signaling() {
    // Only with `CALL_TALK=1` (the script sets the env file then); otherwise it skips.
    let Some(ti) = super::talk::instance() else {
        return;
    };
    logs();
    let Some(r) = talk_rig("e2e-talk", &ti).await else {
        return;
    };
    r.connect().await;
    assert_tones(&tone_both_ways(&r).await);
    for side in [&r.a, &r.b] {
        let row = side.calls(&r.room).remove(0);
        assert_eq!(row.route, CallRoute::Direct, "{}", side.user);
        assert!(
            side.wire.to_peer.load(Ordering::Relaxed) > 200,
            "{}",
            side.user
        );
    }
    r.hang_up().await;
}

// ---- Talk group calls through the signaling server (HPB) ----

/// The instance of `scripts/hpb-instance.sh`: the Talk instance behind it, the port of its TURN
/// server and the group conversation of alice, bob and carol.
struct Hpb {
    talk: super::talk::Instance,
    turn_port: u16,
    room: String,
}

fn hpb_instance() -> Option<Hpb> {
    let found = (|| {
        let text = std::fs::read_to_string(std::env::var_os("WHINCHAT_HPB_ENV")?).ok()?;
        let vars: HashMap<&str, &str> = text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .collect();
        Some(Hpb {
            talk: super::talk::instance_at(Path::new(vars.get("WHINCHAT_TALK_ENV")?))?,
            turn_port: vars.get("WHINCHAT_HPB_TURN_PORT")?.parse().ok()?,
            room: (*vars.get("WHINCHAT_HPB_ROOM")?).to_string(),
        })
    })();
    if found.is_none() {
        eprintln!("skipped: no HPB test instance env file (WHINCHAT_HPB_ENV)");
    }
    assert!(
        found.is_some() || !required(),
        "the HPB test instance is required but not there"
    );
    found
}

/// Three cores in the group conversation, signed in as alice, bob and carol.
struct Group {
    sides: Vec<Side>,
    room: String,
}

async fn group_rig(name: &str, hpb: &Hpb, hide_ip: bool) -> Option<Group> {
    let Some(exe) = media_exe() else {
        assert!(
            !required(),
            "no whinchat-media below the test binary's folder"
        );
        return None;
    };
    // A call that already runs when a side first sees the room does not ring there: the call
    // of an earlier test that failed half-way must be over first.
    let end = Instant::now() + Duration::from_secs(150);
    loop {
        let (talk, room) = (hpb.talk.clone(), hpb.room.clone());
        let busy = tokio::task::spawn_blocking(move || talk.room_has_call("alice", &room))
            .await
            .unwrap();
        if busy == Some(false) {
            break;
        }
        assert!(
            Instant::now() < end,
            "timeout waiting for: no call left in the group conversation"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let seed = u64::from(std::process::id()) << 20;
    let mut sides = Vec::new();
    for (n, user) in ["alice", "bob", "carol"].into_iter().enumerate() {
        let mut s = talk_side(
            &format!("{name}-{user}"),
            &hpb.talk,
            user,
            &exe,
            seed + n as u64 + 1,
            (hpb.turn_port, 0),
        );
        s.account = super::talk::sign_in_talk(&s.h, &hpb.talk, user).await;
        sides.push(s);
    }
    for s in &sides {
        let (h, account, room) = (&s.h, s.account.clone(), hpb.room.clone());
        within(90, "the group conversation and the call capability", || {
            h.core
                .conversation_rows()
                .iter()
                .any(|c| c.account_id == account && c.conv_id == room)
                && h.core
                    .accounts_rows()
                    .iter()
                    .any(|r| r.account_id == account && r.state == "connected")
        })
        .await;
        if hide_ip {
            h.send(Command::SetCallsHideIp(true));
        }
    }
    Some(Group {
        sides,
        room: hpb.room.clone(),
    })
}

impl Group {
    fn dump(&self) -> String {
        self.sides
            .iter()
            .map(|s| {
                format!(
                    "{}: calls {:?}, log {:?}, datagrams turn {} peer {}",
                    s.user,
                    s.calls(&self.room)
                        .iter()
                        .map(|c| (c.state, c.route, c.peers.len()))
                        .collect::<Vec<_>>(),
                    s.outcomes(&self.room),
                    s.wire.to_turn.load(Ordering::Relaxed),
                    s.wire.to_peer.load(Ordering::Relaxed),
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn until(&self, secs: u64, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !done(self) {
            assert!(
                Instant::now() < end,
                "timeout waiting for: {what}\n{}",
                self.dump()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Side 0 starts the call, the others answer when it rings; all are active with the other
    /// two as participants.
    async fn connect(&self, kind: CallKind) {
        let a = &self.sides[0];
        a.command(CallCommand::Start {
            account: a.account.clone(),
            conversation: self.room.clone(),
            kind,
        });
        for s in &self.sides[1..] {
            self.until(60, "it rings", |_| {
                s.state(&self.room) == Some(CallState::Ringing)
            })
            .await;
            let ring = s.calls(&self.room).remove(0);
            assert!(ring.group, "{}", s.user);
            s.command(CallCommand::Accept {
                account: s.account.clone(),
                call: ring.call,
                kind,
            });
        }
        self.until(60, "all three are active with two participants", |g| {
            g.sides.iter().all(|s| {
                s.calls(&g.room)
                    .first()
                    .is_some_and(|c| c.state == CallState::Active && c.peers.len() == 2)
            })
        })
        .await;
    }

    /// `talker` sends the tone, the others silence; what every side hears meanwhile.
    async fn hear_from(&self, talker: usize, secs: f64) -> Vec<Heard> {
        for (i, s) in self.sides.iter().enumerate() {
            tone_of(
                s,
                if i == talker {
                    Signal::Tone
                } else {
                    Signal::Silence
                },
            );
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
        let a = self.sides[0].hear(secs);
        let b = self.sides[1].hear(secs);
        let c = self.sides[2].hear(secs);
        let (a, b, c) = tokio::join!(a, b, c);
        let heard = vec![a, b, c];
        eprintln!("{} talks: {heard:?}", self.sides[talker].user);
        heard
    }

    /// The tone of `talker` reaches each of `listeners` (indices), and the talker hears silence.
    fn assert_heard(&self, talker: usize, listeners: &[usize], heard: &[Heard]) {
        for &l in listeners {
            let h = heard[l];
            let what = format!("{} to {}", self.sides[talker].user, self.sides[l].user);
            assert!(h.tone > 0.9, "{what}: tone share {h:?}\n{}", self.dump());
            assert!(h.rms > 3000.0, "{what}: level {h:?}");
            assert!(h.arrived > 0.8, "{what}: arrived {h:?}");
        }
        let own = heard[talker];
        assert!(
            own.rms < 300.0,
            "{} hears only silence while talking: {own:?}",
            self.sides[talker].user
        );
    }

    async fn hang_up(&self, i: usize) {
        let s = &self.sides[i];
        let call = s.calls(&self.room).remove(0);
        s.command(CallCommand::Hangup {
            account: s.account.clone(),
            call: call.call,
        });
        within(30, "the call is over on this side", || {
            s.calls(&self.room).is_empty()
        })
        .await;
    }

    /// Everybody hangs up; nothing is left open.
    async fn end(&self) {
        for i in 0..self.sides.len() {
            if !self.sides[i].calls(&self.room).is_empty() {
                self.hang_up(i).await;
            }
        }
        for s in &self.sides {
            within(15, "devices and sockets are closed", || {
                !s.probe.any_open() && s.wire.open.load(Ordering::SeqCst) == 0
            })
            .await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "needs the HPB test instance (scripts/call-integration.sh with CALL_HPB=1)"]
async fn a_talk_group_call_through_the_hpb_carries_each_voice_to_the_other_two() {
    let Some(hpb) = hpb_instance() else {
        return;
    };
    logs();
    let Some(g) = group_rig("e2e-hpb", &hpb, false).await else {
        return;
    };
    g.connect(CallKind::Audio).await;
    for talker in 0..3 {
        let heard = g.hear_from(talker, 4.0).await;
        let others: Vec<usize> = (0..3).filter(|i| *i != talker).collect();
        g.assert_heard(talker, &others, &heard);
    }
    // carol leaves: the other two go on, each with one participant, and still hear each other.
    g.hang_up(2).await;
    g.until(30, "carol is gone from the others' calls", |g| {
        g.sides[..2].iter().all(|s| {
            s.calls(&g.room)
                .first()
                .is_some_and(|c| c.state == CallState::Active && c.peers.len() == 1)
        })
    })
    .await;
    let heard = g.hear_from(0, 4.0).await;
    g.assert_heard(0, &[1], &heard);
    assert!(heard[2].rms < 300.0, "carol hears nothing after leaving");
    // carol joins the running call again and hears bob.
    let c = &g.sides[2];
    c.command(CallCommand::Start {
        account: c.account.clone(),
        conversation: g.room.clone(),
        kind: CallKind::Audio,
    });
    g.until(60, "carol is back and all have two participants", |g| {
        g.sides.iter().all(|s| {
            s.calls(&g.room)
                .first()
                .is_some_and(|c| c.state == CallState::Active && c.peers.len() == 2)
        })
    })
    .await;
    let heard = g.hear_from(1, 4.0).await;
    g.assert_heard(1, &[0, 2], &heard);
    g.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "needs the HPB test instance (scripts/call-integration.sh with CALL_HPB=1)"]
async fn a_talk_group_call_with_hidden_addresses_goes_only_through_the_hpb_turn_server() {
    let Some(hpb) = hpb_instance() else {
        return;
    };
    logs();
    let Some(g) = group_rig("e2e-hpb-hidden", &hpb, true).await else {
        return;
    };
    g.connect(CallKind::Audio).await;
    let heard = g.hear_from(0, 4.0).await;
    g.assert_heard(0, &[1, 2], &heard);
    let heard = g.hear_from(2, 4.0).await;
    g.assert_heard(2, &[0, 1], &heard);
    for s in &g.sides {
        let row = s.calls(&g.room).remove(0);
        assert!(row.hide_ip, "{}", s.user);
        assert_eq!(row.route, CallRoute::Relayed, "{}", s.user);
        assert_eq!(
            s.wire.to_peer.load(Ordering::Relaxed),
            0,
            "{}: a datagram straight to the media server",
            s.user
        );
        assert!(s.wire.to_turn.load(Ordering::Relaxed) > 400, "{}", s.user);
    }
    g.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "needs the HPB test instance (scripts/call-integration.sh with CALL_HPB=1)"]
async fn a_talk_group_video_call_through_the_hpb_shows_pictures_on_every_side() {
    let Some(hpb) = hpb_instance() else {
        return;
    };
    logs();
    let Some(g) = group_rig("e2e-hpb-video", &hpb, false).await else {
        return;
    };
    g.connect(CallKind::Video).await;
    let picture = |s: &Side| {
        let call = s.calls(&g.room).remove(0).call;
        s.h.core.call_frame_url(&s.account, &call)
    };
    g.until(40, "a picture on every side", |g| {
        g.sides.iter().all(|s| !picture(s).is_empty())
    })
    .await;
    for s in &g.sides {
        let row = s.calls(&g.room).remove(0);
        assert_eq!(row.kind, CallKind::Video, "{}", s.user);
        assert_eq!(s.probe.open_now(Slot::Camera), 1, "{}", s.user);
    }
    // The pictures keep coming (the test pattern moves with every frame).
    let first: Vec<String> = g.sides.iter().map(&picture).collect();
    g.until(15, "a newer picture on every side", |g| {
        g.sides.iter().zip(&first).all(|(s, f)| picture(s) != *f)
    })
    .await;
    let heard = g.hear_from(1, 4.0).await;
    g.assert_heard(1, &[0, 2], &heard);
    g.end().await;
}

// After the helpers and the macro above, which it uses.
mod interop;
