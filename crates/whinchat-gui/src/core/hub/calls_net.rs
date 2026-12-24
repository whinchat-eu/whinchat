//! The network pump of calls: it owns **every socket** of a call (the media process has none) and
//! applies the network rules to each of them (`docs/calls-architecture.md`, section 5).
//!
//! * The media process asks for sockets (`NetOpen`) and hands over datagrams (`NetSend`); the pump
//!   opens them under the [`Gate`], moves bytes, and answers with `NetOpened`, `NetFailed`,
//!   `NetRecv` and `NetClosed`. A socket that the rules refuse is never opened.
//! * The pump can also gather candidates itself (`gather`): a TURN allocation per usable relay
//!   server (a [`relay`] task with the sans-IO client of `whinchat_stun`), whose relayed address it
//!   offers as a candidate, and a reflexive address from a STUN server on a direct socket. With
//!   "hide my IP address" only relays are gathered and no direct socket is opened at all.
//! * Each datagram to a peer is checked again, per destination, whatever route it takes. A
//!   peer is an address that the interface accepted as a candidate of the other side
//!   ([`Pump::allow_peer`]), or one that sent this session an ICE check (a peer-reflexive
//!   address, RFC 8445 section 7.3.1.3); a datagram to any other address is dropped and counted,
//!   whatever the media process asks for. A media process that is taken over cannot use the
//!   call's sockets to reach the rest of the internet.
//! * What the media process sends is also bounded per call ([`Limit`]): a token bucket for
//!   packets and one for bytes, roomy enough for audio and video.
//!
//! The pump is driven by one task (the hub's call actor) and reports through a channel
//! ([`NetMsg`]); it holds no call state of its own beyond the sockets of a media session.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use whinchat_media::proto::{
    MAX_NET_BYTES, NetFailure, NetTarget, NetTransport, SessionId, SocketId,
};
use whinchat_protocol::IceServer;

use crate::core::calls::NetBlock;

pub mod gate;
pub mod io;
pub mod peers;
pub mod relay;

#[cfg(test)]
mod tests;

pub use gate::Gate;
pub use io::{Dialer, SystemDialer};

use gate::{Plan, Scheme, Target, Wire};
use relay::{RelayCmd, RelayOut};

/// What a test (or a build of the program that wants other sockets) may replace in the pump.
#[derive(Clone, Default)]
pub struct NetSetup {
    /// Where sockets come from (default: the system's).
    pub dialer: Option<Arc<dyn Dialer>>,
    /// The network settings and rules (default: the process's, read for every call).
    pub egress: Option<whinchat_plugin_net::Egress>,
    /// The pump gathers relay and reflexive candidates itself.
    pub gather: bool,
    /// Lets the gate pass loopback addresses (tests only).
    #[cfg(test)]
    pub permissive: bool,
}

impl std::fmt::Debug for NetSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetSetup")
            .field("gather", &self.gather)
            .finish_non_exhaustive()
    }
}

impl NetSetup {
    /// The pump of a call actor under this setup.
    pub(super) fn pump(&self, out: mpsc::Sender<NetMsg>) -> Pump {
        let dialer: Arc<dyn Dialer> = self
            .dialer
            .clone()
            .unwrap_or_else(|| Arc::new(SystemDialer));
        let egress = self.egress.clone();
        #[cfg(test)]
        let permissive = self.permissive;
        let make: GateFactory = Arc::new(move |relay_only| {
            let gate = Gate::with(
                egress
                    .clone()
                    .unwrap_or_else(whinchat_plugin_net::Egress::current),
                relay_only,
            );
            #[cfg(test)]
            let gate = if permissive { gate.permissive() } else { gate };
            gate
        });
        Pump::new(dialer, make, out, self.gather)
    }
}

/// The most sockets one media session holds.
pub const MAX_SOCKETS: usize = 16;
/// The most relay allocations a session gathers by itself: one per way of getting there (UDP, TCP,
/// TLS), as browsers do. With only two, a `turns:` listed after a `turn:?transport=tcp` was never
/// tried, and TLS (often on port 443) is what passes a firewall that blocks the TURN ports.
pub const MAX_RELAYS: usize = 3;
/// The most peer addresses of one ICE round (one SDP carries at most 64 candidates). The round
/// before an ICE restart keeps its own until the next restart.
pub const MAX_PEERS: usize = 256;
/// The most ICE rounds of one session (the first SDP of the other side and its restarts): beyond
/// that new credentials start no new round, so a hostile peer cannot open ever new targets.
pub const MAX_ICE_ROUNDS: usize = 16;
/// What the media process may send per call and second: packets, and bytes. Audio is about
/// 50 packets of 100 bytes; a video at 2.5 Mbit/s with its retransmissions about 300 packets.
/// The bucket holds one second; beyond that the datagrams are dropped, as a full link would.
pub const MAX_PACKETS_PER_SECOND: u32 = 4000;
pub const MAX_BYTES_PER_SECOND: u32 = 4 << 20;

/// Socket ids at or above this are the pump's own (relays it allocated); the media process uses
/// the ids below.
pub const OWN_SOCKET_BASE: u32 = 0x8000_0000;

/// What the pump reports to the call actor.
#[derive(Debug, PartialEq, Eq)]
pub enum NetMsg {
    Opened {
        session: SessionId,
        socket: SocketId,
        local: Option<SocketAddr>,
    },
    Failed {
        session: SessionId,
        socket: SocketId,
        failure: NetFailure,
        /// Why the rules refused it, when they did.
        block: Option<NetBlock>,
    },
    Recv {
        session: SessionId,
        socket: SocketId,
        from: Option<SocketAddr>,
        data: Vec<u8>,
    },
    Closed {
        session: SessionId,
        socket: SocketId,
    },
    /// A candidate the pump gathered itself, usable for sending through `socket`.
    Candidate {
        session: SessionId,
        socket: SocketId,
        line: String,
    },
    /// Every allocation the pump started for the session has an answer (a candidate, or none).
    GatherDone { session: SessionId },
}

/// What the pump found out when a session opened.
#[derive(Debug, PartialEq, Eq)]
pub struct SessionPlan {
    /// A direct route (a socket on this device that peers can reach) is allowed.
    pub direct_possible: bool,
    /// The usable relay servers.
    pub relays: usize,
    /// The first thing the rules refused on the way (the call goes on without that server).
    pub note: Option<NetBlock>,
}

enum Tx {
    Datagram(mpsc::Sender<DgramCmd>),
    Stream(mpsc::Sender<Vec<u8>>),
    Relay(mpsc::Sender<RelayCmd>),
}

enum DgramCmd {
    /// `to` is unset on a socket that is connected to a server (the destination is the server).
    Send {
        to: Option<SocketAddr>,
        data: Vec<u8>,
    },
}

/// A task that ends with its handle.
struct Task(JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Sock {
    tx: Tx,
    /// Connected to a call server: the destination is the server, whatever the process names.
    to_server: bool,
    /// Datagrams may only be sent through this socket after the gate said yes to the peer;
    /// relays are the only sockets whose datagrams do not leave from this device.
    _task: Task,
}

struct Server {
    target: Target,
    plan: Plan,
    login: Option<(String, String)>,
}

/// The send budget of a call (shared by the sessions of the call): two token buckets.
pub struct Limit {
    packets: f64,
    bytes: f64,
    at: tokio::time::Instant,
}

impl Limit {
    fn new() -> Self {
        Self {
            packets: f64::from(MAX_PACKETS_PER_SECOND),
            bytes: f64::from(MAX_BYTES_PER_SECOND),
            at: tokio::time::Instant::now(),
        }
    }

    /// Takes one packet of `len` bytes from the budget, or says no (nothing is taken then).
    fn take(&mut self, len: usize) -> bool {
        self.take_at(tokio::time::Instant::now(), len)
    }

    fn take_at(&mut self, now: tokio::time::Instant, len: usize) -> bool {
        let dt = now.saturating_duration_since(self.at).as_secs_f64();
        self.at = now;
        let (pmax, bmax) = (
            f64::from(MAX_PACKETS_PER_SECOND),
            f64::from(MAX_BYTES_PER_SECOND),
        );
        self.packets = (self.packets + dt * pmax).min(pmax);
        self.bytes = (self.bytes + dt * bmax).min(bmax);
        #[allow(clippy::cast_precision_loss)] // at most `MAX_NET_BYTES`
        let len = len as f64;
        if self.packets < 1.0 || self.bytes < len {
            return false;
        }
        self.packets -= 1.0;
        self.bytes -= len;
        true
    }
}

/// What the pump dropped of a session's sends (counted, logged without content or address).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dropped {
    /// To an address that is no peer of the session.
    pub stranger: u64,
    /// Over the send budget of the call.
    pub over_budget: u64,
}

struct Session {
    gate: Gate,
    /// The addresses datagrams may go to (canonical IP and port).
    peers: HashSet<SocketAddr>,
    /// The peers of the round before the last ICE restart: the old route carries the call while
    /// the new one is found.
    old_peers: HashSet<SocketAddr>,
    /// The ICE username fragment of the other side's last SDP: a new one is an ICE restart.
    ice_ufrag: Option<String>,
    /// The ICE rounds so far, at most [`MAX_ICE_ROUNDS`].
    ice_rounds: usize,
    limit: Arc<Mutex<Limit>>,
    dropped: Dropped,
    relays: Vec<Server>,
    stun: Vec<Server>,
    /// Hosts and ports of the ICE servers: the only targets the media process may connect to.
    allowed: HashSet<(String, u16)>,
    sockets: HashMap<SocketId, Sock>,
    next_own: u32,
}

/// Makes the gate of a call: whether the address is hidden is its argument.
pub type GateFactory = Arc<dyn Fn(bool) -> Gate + Send + Sync>;

/// The pump.
pub struct Pump {
    dialer: Arc<dyn Dialer>,
    make_gate: GateFactory,
    out: mpsc::Sender<NetMsg>,
    sessions: HashMap<SessionId, Session>,
    /// Whether the pump gathers candidates itself. Off until the media process takes candidates
    /// that come from outside (`docs/calls-architecture.md`, section 5).
    gather: bool,
}

impl Pump {
    #[must_use]
    pub fn new(
        dialer: Arc<dyn Dialer>,
        make_gate: GateFactory,
        out: mpsc::Sender<NetMsg>,
        gather: bool,
    ) -> Self {
        Self {
            dialer,
            make_gate,
            out,
            sessions: HashMap::new(),
            gather,
        }
    }

    /// [`Pump::open_session_with`] for an account server that is not in a private network.
    ///
    /// # Errors
    /// [`NetBlock`].
    #[cfg(test)]
    pub fn open_session(
        &mut self,
        session: SessionId,
        ice: &[IceServer],
        relay_only: bool,
    ) -> Result<SessionPlan, NetBlock> {
        self.open_session_with(session, ice, relay_only, false)
    }

    /// Opens the network side of a media session: decides what the rules leave. With
    /// `relay_only` ("hide my IP address") a usable relay server is mandatory. With
    /// `private_servers` (the account's own server is in a private network) its STUN and TURN
    /// servers may be there too ([`Gate::private_servers`]).
    ///
    /// # Errors
    /// [`NetBlock`]: no allowed route exists, the call must not start.
    pub fn open_session_with(
        &mut self,
        session: SessionId,
        ice: &[IceServer],
        relay_only: bool,
        private_servers: bool,
    ) -> Result<SessionPlan, NetBlock> {
        let gate = (self.make_gate)(relay_only).private_servers(private_servers);
        let mut relays = Vec::new();
        let mut stun = Vec::new();
        let mut allowed = HashSet::new();
        let mut note = None;
        let mut any_turn = false;
        for server in ice {
            for url in &server.urls {
                let Some(target) = Target::parse(url) else {
                    continue;
                };
                if target.scheme == Scheme::Turn {
                    any_turn = true;
                }
                // Without credentials a TURN server cannot be used (long-term mechanism).
                let login = match (&server.username, &server.credential) {
                    (Some(u), Some(c)) => Some((u.clone(), c.clone())),
                    _ => None,
                };
                if target.scheme == Scheme::Stun && relay_only {
                    // Under "hide my IP address" a STUN server learns nothing: the media process
                    // may not open a socket to it either.
                    continue;
                }
                allowed.insert((target.host.clone(), target.port));
                match gate.server(&target) {
                    Ok(plan) => {
                        let entry = Server {
                            target,
                            plan,
                            login,
                        };
                        match entry.target.scheme {
                            Scheme::Turn if entry.login.is_some() => relays.push(entry),
                            Scheme::Turn => {}
                            Scheme::Stun => stun.push(entry),
                        }
                    }
                    Err(b) => {
                        note.get_or_insert(b);
                    }
                }
            }
        }
        let direct = gate.bind_udp();
        let direct_possible = direct.is_ok();
        if relay_only && relays.is_empty() {
            return Err(if any_turn {
                note.unwrap_or(NetBlock::NoRelay)
            } else {
                NetBlock::NoRelay
            });
        }
        if !direct_possible && relays.is_empty() {
            // Nothing is possible: say why the most useful reason, the one of the server first.
            return Err(note.or(direct.err()).unwrap_or(NetBlock::ProxyRequired));
        }
        let plan = SessionPlan {
            direct_possible,
            relays: relays.len(),
            note,
        };
        let mut s = Session {
            gate,
            relays,
            stun,
            allowed,
            peers: HashSet::new(),
            old_peers: HashSet::new(),
            ice_ufrag: None,
            ice_rounds: 0,
            limit: Arc::new(Mutex::new(Limit::new())),
            dropped: Dropped::default(),
            sockets: HashMap::new(),
            next_own: OWN_SOCKET_BASE,
        };
        if self.gather {
            self.gather_relays(session, &mut s);
        }
        self.sessions.insert(session, s);
        Ok(plan)
    }

    fn gather_relays(&self, session: SessionId, s: &mut Session) {
        // One allocation per distinct way of getting there, at most [`MAX_RELAYS`]: the streams
        // are the fallback for a network that drops UDP or the TURN port.
        let mut taken: Vec<Wire> = Vec::new();
        let pending = Arc::new(AtomicUsize::new(0));
        let mut chosen = Vec::new();
        for (i, r) in s.relays.iter().enumerate() {
            if taken.len() >= MAX_RELAYS || taken.contains(&r.target.wire) {
                continue;
            }
            taken.push(r.target.wire);
            chosen.push(i);
        }
        pending.store(chosen.len(), Ordering::SeqCst);
        if chosen.is_empty() {
            let out = self.out.clone();
            tokio::spawn(async move {
                let _ = out.send(NetMsg::GatherDone { session }).await;
            });
            return;
        }
        for i in chosen {
            let r = &s.relays[i];
            let Some((username, password)) = r.login.clone() else {
                continue;
            };
            let id = SocketId(s.next_own);
            s.next_own += 1;
            let params = relay::Params {
                target: r.target.clone(),
                plan: r.plan.clone(),
                username,
                password,
                gate: s.gate.clone(),
                dialer: self.dialer.clone(),
            };
            let (cmd_tx, cmd_rx) = mpsc::channel(256);
            let (rtx, mut rrx) = mpsc::channel(256);
            let wire = r.target.wire;
            let run = tokio::spawn(relay::run(params, cmd_rx, rtx));
            let out = self.out.clone();
            let pending = pending.clone();
            let forward = tokio::spawn(async move {
                let mut counted = false;
                let mut foundation = 100 + id.0 % 1000;
                while let Some(m) = rrx.recv().await {
                    let (msg, done) = match m {
                        RelayOut::Up { relayed, .. } => {
                            foundation += 1;
                            (
                                Some(NetMsg::Candidate {
                                    session,
                                    socket: id,
                                    line: relay::relay_candidate(relayed, foundation, wire),
                                }),
                                true,
                            )
                        }
                        RelayOut::Data { peer, data } => (
                            Some(NetMsg::Recv {
                                session,
                                socket: id,
                                from: Some(peer),
                                data,
                            }),
                            false,
                        ),
                        RelayOut::Down(_) => (
                            Some(NetMsg::Closed {
                                session,
                                socket: id,
                            }),
                            true,
                        ),
                    };
                    if done && !counted {
                        counted = true;
                        let left = pending.fetch_sub(1, Ordering::SeqCst) - 1;
                        if let Some(m) = msg
                            && out.send(m).await.is_err()
                        {
                            return;
                        }
                        if left == 0 && out.send(NetMsg::GatherDone { session }).await.is_err() {
                            return;
                        }
                        continue;
                    }
                    if let Some(m) = msg
                        && out.send(m).await.is_err()
                    {
                        return;
                    }
                }
            });
            // The relay ends when its handle is dropped (a `Close` goes first, see `end`).
            s.sockets.insert(
                id,
                Sock {
                    tx: Tx::Relay(cmd_tx),
                    to_server: false,
                    _task: Task(tokio::spawn(async move {
                        let _ = run.await;
                        forward.abort();
                    })),
                },
            );
        }
    }

    /// The media process asks for a socket.
    pub fn net_open(
        &mut self,
        session: SessionId,
        socket: SocketId,
        transport: NetTransport,
        target: Option<NetTarget>,
    ) {
        let fail = |out: &mpsc::Sender<NetMsg>, failure, block| {
            let _ = out.try_send(NetMsg::Failed {
                session,
                socket,
                failure,
                block,
            });
        };
        let Some(s) = self.sessions.get_mut(&session) else {
            return fail(&self.out, NetFailure::Refused, None);
        };
        if s.sockets.contains_key(&socket)
            || s.sockets.len() >= MAX_SOCKETS
            || socket.0 >= OWN_SOCKET_BASE
        {
            return fail(&self.out, NetFailure::Refused, None);
        }
        let out = self.out.clone();
        let dialer = self.dialer.clone();
        let gate = s.gate.clone();
        let to_server = target.is_some();
        let (task, tx) = match (transport, target) {
            (NetTransport::Udp, None) => {
                if let Err(b) = gate.bind_udp() {
                    return fail(&self.out, NetFailure::Blocked, Some(b));
                }
                let stun: Vec<Target> = s
                    .stun
                    .iter()
                    .filter(|x| x.plan == Plan::Direct)
                    .map(|x| x.target.clone())
                    .collect();
                let (tx, rx) = mpsc::channel(256);
                let task = tokio::spawn(host_socket(
                    dialer,
                    gate,
                    session,
                    socket,
                    if self.gather { stun } else { Vec::new() },
                    rx,
                    out,
                ));
                (task, Tx::Datagram(tx))
            }
            (NetTransport::Tcp | NetTransport::TcpTls | NetTransport::Udp, Some(t)) => {
                let host = t.host.to_ascii_lowercase();
                // Only the servers the call was given: a process that asks for anything else is
                // asking for a connection of its own choosing.
                if !s.allowed.contains(&(host.clone(), t.port)) {
                    return fail(&self.out, NetFailure::Blocked, Some(NetBlock::Address));
                }
                let wire = match transport {
                    NetTransport::Udp => Wire::Udp,
                    NetTransport::Tcp => Wire::Tcp,
                    NetTransport::TcpTls => Wire::Tls,
                };
                let target = Target {
                    scheme: Scheme::Turn,
                    wire,
                    host,
                    port: t.port,
                };
                let plan = match gate.server(&target) {
                    Ok(p) => p,
                    Err(b) => return fail(&self.out, NetFailure::Blocked, Some(b)),
                };
                if wire == Wire::Udp {
                    let (tx, rx) = mpsc::channel(256);
                    let task = tokio::spawn(server_datagrams(
                        dialer, gate, target, session, socket, rx, out,
                    ));
                    (task, Tx::Datagram(tx))
                } else {
                    let (tx, rx) = mpsc::channel(256);
                    let task = tokio::spawn(server_stream(
                        dialer, gate, target, plan, session, socket, rx, out,
                    ));
                    (task, Tx::Stream(tx))
                }
            }
            // A stream without a target, or anything else that makes no sense.
            _ => return fail(&self.out, NetFailure::Refused, None),
        };
        s.sockets.insert(
            socket,
            Sock {
                tx,
                to_server,
                _task: Task(task),
            },
        );
    }

    /// The media process hands over a datagram or a chunk of a stream. `Err` names what the rules
    /// refused: the datagram was not sent.
    ///
    /// # Errors
    /// [`NetBlock`].
    pub fn net_send(
        &mut self,
        session: SessionId,
        socket: SocketId,
        to: Option<SocketAddr>,
        data: Vec<u8>,
    ) -> Result<(), NetBlock> {
        let Some(s) = self.sessions.get_mut(&session) else {
            return Ok(());
        };
        let Some(sock) = s.sockets.get(&socket) else {
            return Ok(());
        };
        if data.len() > MAX_NET_BYTES {
            return Ok(());
        }
        let to = if sock.to_server {
            None
        } else {
            to.map(canonical)
        };
        // The rules first (they name a reason), then: only to a peer, only within the budget.
        if let Some(to) = to {
            s.gate.datagram(to.ip(), matches!(sock.tx, Tx::Relay(_)))?;
            if !s.peers.contains(&to) && !s.old_peers.contains(&to) {
                if s.dropped.stranger == 0 {
                    tracing::warn!(target: "whinchat::calls", "the media process sent to an address that is no peer of the call: dropped");
                }
                s.dropped.stranger += 1;
                return Ok(());
            }
        }
        if !s
            .limit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(data.len())
        {
            if s.dropped.over_budget == 0 {
                tracing::warn!(target: "whinchat::calls", "the media process sends more than a call needs: dropped");
            }
            s.dropped.over_budget += 1;
            return Ok(());
        }
        match (&sock.tx, to) {
            (Tx::Datagram(tx), to) => {
                // (A full queue drops the datagram, as a network would.)
                let _ = tx.try_send(DgramCmd::Send { to, data });
            }
            (Tx::Relay(tx), Some(to)) => {
                let _ = tx.try_send(RelayCmd::Send { peer: to, data });
            }
            #[allow(clippy::collapsible_match)] // `data` moves into `try_send`, a guard cannot
            (Tx::Stream(tx), None) => {
                if tx.try_send(data).is_err() {
                    // A stream that lost bytes is broken: it ends (the task sees the closed channel).
                    s.sockets.remove(&socket);
                    let _ = self.out.try_send(NetMsg::Closed { session, socket });
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// An address the interface accepted as a candidate of the other side (or of the media
    /// server): datagrams of the session may go there. `false` when the session is unknown or
    /// holds [`MAX_PEERS`] of this ICE round already.
    pub fn allow_peer(&mut self, session: SessionId, addr: SocketAddr) -> bool {
        let Some(s) = self.sessions.get_mut(&session) else {
            return false;
        };
        let addr = canonical(addr);
        if s.peers.len() >= MAX_PEERS && !s.peers.contains(&addr) {
            return false;
        }
        s.peers.insert(addr);
        true
    }

    /// An SDP of the other side arrived. New ICE credentials (an ICE restart) start a new round
    /// of peers: [`MAX_PEERS`] counts afresh, and the peers of the round before stay until the
    /// next restart. Without that, a few restarts filled the session and no new route came.
    /// After [`MAX_ICE_ROUNDS`] the peers of the last round stay and the limit counts on.
    pub fn peer_round(&mut self, session: SessionId, sdp: &str) {
        let Some(s) = self.sessions.get_mut(&session) else {
            return;
        };
        let ufrag = sdp
            .lines()
            .find_map(|l| l.trim_end().strip_prefix("a=ice-ufrag:"));
        if ufrag.is_none() || s.ice_ufrag.as_deref() == ufrag || s.ice_rounds >= MAX_ICE_ROUNDS {
            return;
        }
        if s.ice_ufrag.is_some() {
            s.old_peers = std::mem::take(&mut s.peers);
        }
        s.ice_ufrag = ufrag.map(str::to_string);
        s.ice_rounds += 1;
    }

    /// A datagram arrived for the session. An ICE check (a STUN Binding request) from an address
    /// that is no candidate makes it a peer: the address it came from is real (a peer-reflexive
    /// candidate), and the answer must go there. The rule for candidates holds for it too: an
    /// address in a private network only with `private_ok` ([`peers::admit`]).
    pub fn note_recv(
        &mut self,
        session: SessionId,
        from: Option<SocketAddr>,
        data: &[u8],
        private_ok: bool,
    ) {
        if let Some(from) = from
            && is_binding_request(data)
            && (private_ok || !whinchat_media::sdp::address_is_private(from.ip()))
        {
            let _ = self.allow_peer(session, from);
        }
    }

    /// Lets the session `session` use the send budget of `with` (the sessions of one call share
    /// one budget).
    pub fn share_limit(&mut self, session: SessionId, with: SessionId) {
        let Some(limit) = self.sessions.get(&with).map(|s| s.limit.clone()) else {
            return;
        };
        if let Some(s) = self.sessions.get_mut(&session) {
            s.limit = limit;
        }
    }

    /// The peers of a session, sorted (tests).
    #[cfg(test)]
    #[must_use]
    pub fn peers_of(&self, session: SessionId) -> Vec<SocketAddr> {
        let mut v: Vec<SocketAddr> = self
            .sessions
            .get(&session)
            .map_or_else(Vec::new, |s| s.peers.iter().copied().collect());
        v.sort();
        v
    }

    /// What was dropped of a session's sends so far (tests; the program logs it at the end).
    #[cfg(test)]
    #[must_use]
    pub fn dropped(&self, session: SessionId) -> Dropped {
        self.sessions
            .get(&session)
            .map_or_else(Dropped::default, |s| s.dropped)
    }

    /// The media process closes a socket.
    pub fn net_close(&mut self, session: SessionId, socket: SocketId) {
        if let Some(s) = self.sessions.get_mut(&session) {
            Self::end(s.sockets.remove(&socket));
        }
    }

    /// Starts again for an ICE restart: the allocations this pump made (the sockets it numbered
    /// itself) are released and gathered anew under the same rules of the session (the gate
    /// keeps "hide my IP address" and the proxy settings). The sockets the media process opened
    /// are its own to close. Returns the ids that went, so the process can be told.
    pub fn regather(&mut self, session: SessionId) -> Vec<SocketId> {
        let Some(mut s) = self.sessions.remove(&session) else {
            return Vec::new();
        };
        let mut old: Vec<SocketId> = s
            .sockets
            .keys()
            .copied()
            .filter(|id| id.0 >= OWN_SOCKET_BASE)
            .collect();
        old.sort_by_key(|id| id.0);
        for id in &old {
            Self::end(s.sockets.remove(id));
        }
        if self.gather {
            self.gather_relays(session, &mut s);
        }
        self.sessions.insert(session, s);
        old
    }

    /// Whether the session holds this socket.
    #[must_use]
    pub fn has_socket(&self, session: SessionId, socket: SocketId) -> bool {
        self.sessions
            .get(&session)
            .is_some_and(|s| s.sockets.contains_key(&socket))
    }

    /// Ends a media session: every socket goes, every allocation is released.
    pub fn close_session(&mut self, session: SessionId) {
        if let Some(mut s) = self.sessions.remove(&session) {
            if s.dropped != Dropped::default() {
                tracing::info!(target: "whinchat::calls", stranger = s.dropped.stranger, over_budget = s.dropped.over_budget, "datagrams of the media process that the pump dropped");
            }
            for (_, sock) in s.sockets.drain() {
                Self::end(Some(sock));
            }
        }
    }

    /// Ends everything (the media process is gone).
    pub fn close_all(&mut self) {
        let all: Vec<SessionId> = self.sessions.keys().copied().collect();
        for s in all {
            self.close_session(s);
        }
    }

    /// How many sockets a session holds (tests).
    #[cfg(test)]
    #[must_use]
    pub fn socket_count(&self, session: SessionId) -> usize {
        self.sessions.get(&session).map_or(0, |s| s.sockets.len())
    }

    /// Whether the session still exists.
    #[cfg(test)]
    #[must_use]
    pub fn has_session(&self, session: SessionId) -> bool {
        self.sessions.contains_key(&session)
    }

    /// Ends a socket. A relay is told to release its allocation first: its task outlives the
    /// handle for the moment (two seconds at most) that the request takes.
    fn end(sock: Option<Sock>) {
        if let Some(Sock {
            tx: Tx::Relay(tx), ..
        }) = &sock
        {
            let _ = tx.try_send(RelayCmd::Close);
        }
    }
}

/// The form an address is compared in (an IPv4-mapped IPv6 address is the IPv4 address).
fn canonical(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

/// An address that only the default route reaches (documentation ranges, RFC 5737 and 3849).
fn default_route_probe(v6: bool) -> std::net::IpAddr {
    if v6 {
        std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1).into()
    } else {
        std::net::Ipv4Addr::new(192, 0, 2, 1).into()
    }
}

/// A STUN Binding request (RFC 8489: type 0x0001, the magic cookie, a length that fits).
fn is_binding_request(d: &[u8]) -> bool {
    d.len() >= 20
        && d[..2] == [0x00, 0x01]
        && d[4..8] == [0x21, 0x12, 0xa4, 0x42]
        && usize::from(u16::from_be_bytes([d[2], d[3]])) + 20 == d.len()
}

// ---- socket tasks ----

/// A direct UDP socket the media process opened: the datagrams of its direct candidates, and the
/// reflexive address from the STUN servers.
async fn host_socket(
    dialer: Arc<dyn Dialer>,
    gate: Gate,
    session: SessionId,
    socket: SocketId,
    stun: Vec<Target>,
    mut rx: mpsc::Receiver<DgramCmd>,
    out: mpsc::Sender<NetMsg>,
) {
    use std::time::Duration;
    let mut servers: Vec<(SocketAddr, whinchat_stun::TxId)> = Vec::new();
    let mut resolved = Vec::new();
    for t in &stun {
        if let Ok((_, addr)) = resolve_one(&*dialer, &gate, t).await {
            resolved.push(addr);
        }
    }
    // The socket sits on the interface of the default route (of the first STUN server's family),
    // never on the one that happens to reach a server, such as a container bridge: its address
    // is the only local one the peer is offered.
    let toward = default_route_probe(resolved.first().is_some_and(SocketAddr::is_ipv6));
    let Ok(sock) = dialer.udp_socket(toward).await else {
        let _ = out
            .send(NetMsg::Failed {
                session,
                socket,
                failure: NetFailure::Unreachable,
                block: None,
            })
            .await;
        return;
    };
    let Ok(local) = sock.local_addr() else {
        let _ = out
            .send(NetMsg::Failed {
                session,
                socket,
                failure: NetFailure::Unreachable,
                block: None,
            })
            .await;
        return;
    };
    if out
        .send(NetMsg::Opened {
            session,
            socket,
            local: Some(local),
        })
        .await
        .is_err()
    {
        return;
    }
    // Binding requests: three tries, 0.5 s, 1 s, 2 s.
    let mut tries = 0u8;
    let mut next_try = Some(tokio::time::Instant::now());
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if let Some(at) = next_try
            && tokio::time::Instant::now() >= at
        {
            if tries < 3 && !resolved.is_empty() {
                servers.clear();
                for addr in &resolved {
                    let (id, req) = whinchat_stun::binding_request();
                    if gate.datagram(addr.ip(), false).is_ok() {
                        let _ = sock.send_to(&req, *addr).await;
                    }
                    servers.push((*addr, id));
                }
                next_try = Some(tokio::time::Instant::now() + Duration::from_millis(500 << tries));
                tries += 1;
            } else {
                next_try = None;
            }
        }
        tokio::select! {
            got = sock.recv_from(&mut buf) => {
                let Ok((n, from)) = got else {
                    let _ = out.send(NetMsg::Closed { session, socket }).await;
                    return;
                };
                if let Some(pos) = servers.iter().position(|(a, _)| *a == from) {
                    // From a STUN server we asked: an answer to a Binding request, or noise.
                    let (_, id) = servers[pos];
                    if let Ok(mapped) = whinchat_stun::parse_binding_response(&id, &buf[..n]) {
                        servers.remove(pos);
                        if mapped != local && gate.datagram(mapped.ip(), false).is_ok() {
                            let line = relay::srflx_candidate(mapped, local, 200 + u32::from(tries));
                            let _ = out.send(NetMsg::Candidate { session, socket, line }).await;
                        }
                    }
                    continue;
                }
                // A datagram from a peer: from a denied or impossible address it is dropped here.
                if gate.datagram(from.ip(), false).is_err() {
                    continue;
                }
                // (Drops when the actor is behind: a datagram socket may lose packets.)
                let _ = out.try_send(NetMsg::Recv {
                    session,
                    socket,
                    from: Some(from),
                    data: buf[..n].to_vec(),
                });
            }
            cmd = rx.recv() => match cmd {
                Some(DgramCmd::Send { to: Some(to), data }) => {
                    // (Checked by the pump; checked here again, in the task that sends.)
                    if gate.datagram(to.ip(), false).is_ok() {
                        let _ = sock.send_to(&data, to).await;
                    }
                }
                Some(DgramCmd::Send { to: None, .. }) => {}
                None => return,
            },
            () = async {
                match next_try {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            } => {}
        }
    }
}

async fn resolve_one(
    dialer: &dyn Dialer,
    gate: &Gate,
    t: &Target,
) -> Result<(std::net::IpAddr, SocketAddr), io::ConnectError> {
    let (_, server) = {
        let ips = match t.literal() {
            Some(ip) => vec![ip],
            None => dialer
                .resolve(&t.host)
                .await
                .map_err(|_| io::ConnectError::Unreachable)?,
        };
        gate.addresses(&ips)?;
        (ips.clone(), SocketAddr::new(ips[0], t.port))
    };
    Ok((server.ip(), server))
}

/// A UDP socket the media process opened to a server (its own TURN client).
async fn server_datagrams(
    dialer: Arc<dyn Dialer>,
    gate: Gate,
    target: Target,
    session: SessionId,
    socket: SocketId,
    mut rx: mpsc::Receiver<DgramCmd>,
    out: mpsc::Sender<NetMsg>,
) {
    let (sock, server) = match io::udp_to(&*dialer, &gate, &target).await {
        Ok(x) => x,
        Err(e) => {
            let (failure, block) = match e {
                io::ConnectError::Blocked(b) => (NetFailure::Blocked, Some(b)),
                io::ConnectError::Unreachable => (NetFailure::Unreachable, None),
            };
            let _ = out
                .send(NetMsg::Failed {
                    session,
                    socket,
                    failure,
                    block,
                })
                .await;
            return;
        }
    };
    let local = sock.local_addr().ok();
    if out
        .send(NetMsg::Opened {
            session,
            socket,
            local,
        })
        .await
        .is_err()
    {
        return;
    }
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        tokio::select! {
            got = sock.recv_from(&mut buf) => {
                let Ok((n, from)) = got else {
                    let _ = out.send(NetMsg::Closed { session, socket }).await;
                    return;
                };
                if from == server {
                    let _ = out.try_send(NetMsg::Recv { session, socket, from: Some(from), data: buf[..n].to_vec() });
                }
            }
            cmd = rx.recv() => match cmd {
                // Only the server: the destination of the media process is not honoured.
                Some(DgramCmd::Send { data, .. }) => { let _ = sock.send_to(&data, server).await; }
                None => return,
            },
        }
    }
}

/// A stream the media process opened to a server (TCP, or TLS for `turns:`), possibly through the
/// proxy.
#[allow(clippy::too_many_arguments)] // one task, moved whole; a struct would only rename the arguments
async fn server_stream(
    dialer: Arc<dyn Dialer>,
    gate: Gate,
    target: Target,
    plan: Plan,
    session: SessionId,
    socket: SocketId,
    mut rx: mpsc::Receiver<Vec<u8>>,
    out: mpsc::Sender<NetMsg>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = match io::stream_to(&*dialer, &gate, &target, &plan).await {
        Ok(s) => s,
        Err(e) => {
            let (failure, block) = match e {
                io::ConnectError::Blocked(b) => (NetFailure::Blocked, Some(b)),
                io::ConnectError::Unreachable => (NetFailure::Unreachable, None),
            };
            let _ = out
                .send(NetMsg::Failed {
                    session,
                    socket,
                    failure,
                    block,
                })
                .await;
            return;
        }
    };
    if out
        .send(NetMsg::Opened {
            session,
            socket,
            local: None,
        })
        .await
        .is_err()
    {
        return;
    }
    let mut buf = vec![0u8; MAX_NET_BYTES];
    loop {
        tokio::select! {
            n = stream.read(&mut buf) => match n {
                Ok(n) if n > 0 => {
                    // (Backpressure: a stream does not drop bytes.)
                    if out.send(NetMsg::Recv { session, socket, from: None, data: buf[..n].to_vec() }).await.is_err() {
                        return;
                    }
                }
                _ => {
                    let _ = out.send(NetMsg::Closed { session, socket }).await;
                    return;
                }
            },
            data = rx.recv() => match data {
                Some(d) => {
                    if stream.write_all(&d).await.is_err() {
                        let _ = out.send(NetMsg::Closed { session, socket }).await;
                        return;
                    }
                }
                None => return,
            },
        }
    }
}
