//! The client side of a TURN allocation (RFC 8656) and the one-shot STUN `Binding` request.
//!
//! [`TurnClient`] is a state machine without I/O. The caller:
//!
//! 1. creates it with the credentials ([`Config`]) and calls [`TurnClient::start`];
//! 2. writes every packet of [`TurnClient::poll_transmit`] to the server (a datagram, or the bytes
//!    of a stream);
//! 3. feeds every datagram, or every frame of a [`StreamDecoder`](crate::msg::StreamDecoder),
//!    to [`TurnClient::handle_packet`];
//! 4. calls [`TurnClient::handle_timeout`] when [`TurnClient::poll_timeout`] is due;
//! 5. reads [`TurnClient::poll_event`].
//!
//! The long-term credential mechanism is the only one: the first `Allocate` goes out without
//! credentials, the `401` brings realm and nonce, the second one carries `USERNAME`, `REALM`,
//! `NONCE` and `MESSAGE-INTEGRITY`. A `438 Stale Nonce` is answered with the new nonce (three
//! times at most per request). A success response to an authenticated request must verify under
//! the key, or it is dropped; a response with another transaction id is dropped. A `300 Try
//! Alternate` is never followed (the caller's network rules decided which server this is).
//!
//! Everything is bounded: at most [`MAX_PENDING`] requests in flight, [`MAX_PEERS`] peers, and
//! [`MAX_QUEUED`] datagrams waiting for a permission per peer.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use crate::msg::{
    Attr, Builder, CHANNEL_MAX, CHANNEL_MIN, Class, Kind, MAX_REALM, Message, Method, TxId,
    channel_data, kind_of, long_term_key, new_txid, parse_channel_data,
};

/// The most requests in flight at once.
pub const MAX_PENDING: usize = 32;
/// The most peers (an address each) one allocation talks to.
pub const MAX_PEERS: usize = 32;
/// The most datagrams held per peer while its permission is being installed.
pub const MAX_QUEUED: usize = 8;
/// The largest datagram [`TurnClient::send`] takes.
pub const MAX_DATA: usize = 32 * 1024;
/// The default lifetime a permission has (RFC 8656: 300 s).
const PERMISSION_LIFETIME: Duration = Duration::from_secs(300);
/// A channel binding lasts 600 s.
const CHANNEL_LIFETIME: Duration = Duration::from_secs(600);
/// How long before expiry something is refreshed.
const REFRESH_MARGIN: Duration = Duration::from_secs(60);
/// Lifetimes below this are refused: a server that grants a few seconds would have the client
/// refreshing without pause.
const MIN_LIFETIME: u32 = 20;
/// A request on a stream has this long to be answered (no retransmission there).
const STREAM_TIMEOUT: Duration = Duration::from_secs(20);

/// A string that is a credential: no `Debug` output, no `Display`, no accidental copy into a log.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Vec<u8>);

impl Secret {
    #[must_use]
    pub fn new(value: impl Into<Vec<u8>>) -> Self {
        Self(value.into())
    }

    fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// How the packets travel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// Datagrams: requests are retransmitted, `ChannelData` is not padded.
    Udp,
    /// A byte stream (TCP, TLS): no retransmission, `ChannelData` frames are padded to four.
    Stream,
}

/// What to allocate and how to prove it.
#[derive(Clone, Debug)]
pub struct Config {
    pub username: Secret,
    pub password: Secret,
    pub transport: Transport,
    /// `Some(true)` asks for an IPv6 relay, `Some(false)` for an IPv4 one (RFC 8656 section
    /// 14.? `REQUESTED-ADDRESS-FAMILY`); `None` leaves it to the server (IPv4).
    pub ipv6_relay: Option<bool>,
    /// The first retransmission timeout of a datagram request; it doubles each time.
    pub rto: Duration,
    /// How many times a datagram request is repeated before it is given up.
    pub retransmits: u8,
}

impl Config {
    #[must_use]
    pub fn new(username: Secret, password: Secret, transport: Transport) -> Self {
        Self {
            username,
            password,
            transport,
            ipv6_relay: None,
            rto: Duration::from_millis(500),
            retransmits: 6,
        }
    }
}

/// Why an allocation is gone or never was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The server did not accept the credentials (`401` after a signed request, `441`).
    Auth,
    /// The server answered with this error code and that ends it (`403`, `486`, `508`, ...).
    Rejected(u16),
    /// The allocation does not exist on the server (`437`), for example it expired.
    Mismatch,
    /// No answer.
    Timeout,
    /// An answer that cannot be right (no relayed address, a tiny lifetime, `300` redirect).
    BadResponse,
}

/// What happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The server allocated `relayed` for this client. `mapped` is the address the server saw.
    Allocated {
        relayed: SocketAddr,
        mapped: Option<SocketAddr>,
        lifetime: Duration,
    },
    /// The allocation was refreshed.
    Refreshed { lifetime: Duration },
    /// A datagram from `peer`, through the relay.
    Data { peer: SocketAddr, data: Vec<u8> },
    /// The server refused to relay for `peer` (a permission or channel request failed); the
    /// allocation is fine.
    PeerRefused { peer: SocketAddr },
    /// The allocation is gone (or never came). Terminal.
    Failed(Failure),
    /// The allocation was closed on purpose ([`TurnClient::close`]). Terminal.
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    New,
    Allocating,
    Active,
    Closing,
    Dead,
}

#[derive(Clone, Debug)]
enum Purpose {
    Allocate,
    Refresh { lifetime: u32 },
    Permission { peer: SocketAddr },
    Channel { peer: SocketAddr, number: u16 },
}

#[derive(Debug)]
struct Pending {
    purpose: Purpose,
    method: Method,
    attrs: Vec<Attr>,
    signed: bool,
    bytes: Vec<u8>,
    deadline: Instant,
    rto: Duration,
    sent: u8,
    /// How many times this request was repeated because of a `401` or `438`.
    auth_rounds: u8,
}

#[derive(Debug, Default)]
struct Peer {
    permitted_until: Option<Instant>,
    permission_pending: bool,
    channel: Option<u16>,
    channel_until: Option<Instant>,
    channel_pending: bool,
    queue: Vec<Vec<u8>>,
    used: Option<Instant>,
}

/// The TURN client of one allocation.
#[derive(Debug)]
pub struct TurnClient {
    cfg: Config,
    state: State,
    realm: Option<Vec<u8>>,
    nonce: Option<Vec<u8>>,
    key: Option<[u8; 16]>,
    pending: HashMap<TxId, Pending>,
    peers: HashMap<SocketAddr, Peer>,
    by_channel: HashMap<u16, SocketAddr>,
    next_channel: u16,
    out: VecDeque<Vec<u8>>,
    events: VecDeque<Event>,
    refresh_at: Option<Instant>,
    lifetime: u32,
    /// Packets that were dropped because they did not belong (for tests and counters).
    pub dropped: u64,
}

fn canonical(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

impl TurnClient {
    #[must_use]
    pub fn new(cfg: Config) -> Self {
        Self {
            cfg,
            state: State::New,
            realm: None,
            nonce: None,
            key: None,
            pending: HashMap::new(),
            peers: HashMap::new(),
            by_channel: HashMap::new(),
            next_channel: CHANNEL_MIN,
            out: VecDeque::new(),
            events: VecDeque::new(),
            refresh_at: None,
            lifetime: 0,
            dropped: 0,
        }
    }

    /// Whether the allocation exists and carries data.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.state == State::Active
    }

    /// Whether the client is finished (failed or closed).
    #[must_use]
    pub fn is_dead(&self) -> bool {
        self.state == State::Dead
    }

    /// Sends the first `Allocate`.
    pub fn start(&mut self, now: Instant) {
        if self.state != State::New {
            return;
        }
        self.state = State::Allocating;
        let mut attrs = vec![Attr::RequestedTransport(17)];
        if let Some(v6) = self.cfg.ipv6_relay {
            attrs.push(Attr::RequestedAddressFamily(if v6 { 2 } else { 1 }));
        }
        self.request(now, Method::Allocate, attrs, Purpose::Allocate, 0);
    }

    /// Builds, remembers and queues a request (signed when the key is known).
    fn request(
        &mut self,
        now: Instant,
        method: Method,
        attrs: Vec<Attr>,
        purpose: Purpose,
        auth_rounds: u8,
    ) {
        if self.pending.len() >= MAX_PENDING {
            self.dropped += 1;
            return;
        }
        let txid = new_txid();
        let signed = self.key.is_some();
        let bytes = self.encode(method, &attrs, txid);
        let rto = self.cfg.rto;
        let deadline = now
            + match self.cfg.transport {
                Transport::Udp => rto,
                Transport::Stream => STREAM_TIMEOUT,
            };
        self.out.push_back(bytes.clone());
        self.pending.insert(
            txid,
            Pending {
                purpose,
                method,
                attrs,
                signed,
                bytes,
                deadline,
                rto,
                sent: 1,
                auth_rounds,
            },
        );
    }

    fn encode(&self, method: Method, attrs: &[Attr], txid: TxId) -> Vec<u8> {
        let mut b = Builder::new(method, Class::Request, txid);
        for a in attrs {
            b.attr(a);
        }
        if let (Some(key), Some(realm), Some(nonce)) = (&self.key, &self.realm, &self.nonce) {
            b.attr(&Attr::Username(self.cfg.username.expose().to_vec()))
                .attr(&Attr::Realm(realm.clone()))
                .attr(&Attr::Nonce(nonce.clone()));
            b.finish(Some(key), false)
        } else {
            b.finish(None, false)
        }
    }

    /// The next packet to write to the server.
    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        self.out.pop_front()
    }

    /// The next event.
    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    fn finish(&mut self, event: Event) {
        self.state = State::Dead;
        self.pending.clear();
        self.out.clear();
        self.refresh_at = None;
        self.events.push_back(event);
    }

    /// Ends the allocation: a `Refresh` with lifetime zero. `Event::Closed` follows when the
    /// server answered or the request timed out.
    pub fn close(&mut self, now: Instant) {
        match self.state {
            State::Active => {
                self.state = State::Closing;
                self.pending.clear();
                self.refresh_at = None;
                self.request(
                    now,
                    Method::Refresh,
                    vec![Attr::Lifetime(0)],
                    Purpose::Refresh { lifetime: 0 },
                    0,
                );
            }
            State::New | State::Allocating => {
                self.finish(Event::Closed);
            }
            State::Closing | State::Dead => {}
        }
    }

    // ---- data ----

    /// Sends `data` to `peer` through the relay. The first datagram to a peer installs the
    /// permission and waits for it (a few are held); later ones go as `ChannelData` when a
    /// channel is bound, else as `Send` indications. Datagrams that do not fit are dropped, as UDP
    /// would. Returns whether it was taken.
    pub fn send(&mut self, now: Instant, peer: SocketAddr, data: &[u8]) -> bool {
        let peer = canonical(peer);
        if self.state != State::Active || data.len() > MAX_DATA || peer.port() == 0 {
            return false;
        }
        if !self.peers.contains_key(&peer) && self.peers.len() >= MAX_PEERS {
            return false;
        }
        let entry = self.peers.entry(peer).or_default();
        entry.used = Some(now);
        let permitted = entry.permitted_until.is_some_and(|t| t > now);
        if let (Some(n), true) = (entry.channel, entry.channel_until.is_some_and(|t| t > now)) {
            let frame = channel_data(n, data, self.cfg.transport == Transport::Stream);
            self.out.push_back(frame);
            return true;
        }
        if permitted {
            let mut b = Builder::new(Method::Send, Class::Indication, new_txid());
            b.attr(&Attr::XorPeerAddress(peer))
                .attr(&Attr::Data(data.to_vec()));
            self.out.push_back(b.finish(None, false));
            return true;
        }
        if entry.queue.len() >= MAX_QUEUED {
            return false;
        }
        entry.queue.push(data.to_vec());
        if !entry.permission_pending {
            entry.permission_pending = true;
            self.ask_permission(now, peer);
        }
        true
    }

    /// Installs a permission for `peer` without sending (so that the peer's own packets reach us).
    pub fn permit(&mut self, now: Instant, peer: SocketAddr) {
        let peer = canonical(peer);
        if self.state != State::Active || peer.port() == 0 {
            return;
        }
        if !self.peers.contains_key(&peer) && self.peers.len() >= MAX_PEERS {
            return;
        }
        let entry = self.peers.entry(peer).or_default();
        entry.used = Some(now);
        if entry.permitted_until.is_none() && !entry.permission_pending {
            entry.permission_pending = true;
            self.ask_permission(now, peer);
        }
    }

    fn ask_permission(&mut self, now: Instant, peer: SocketAddr) {
        self.request(
            now,
            Method::CreatePermission,
            vec![Attr::XorPeerAddress(peer)],
            Purpose::Permission { peer },
            0,
        );
    }

    fn ask_channel(&mut self, now: Instant, peer: SocketAddr) {
        // A refresh keeps the number.
        let number = if let Some(n) = self.peers.get(&peer).and_then(|p| p.channel) {
            n
        } else {
            if self.next_channel > CHANNEL_MAX {
                return;
            }
            let n = self.next_channel;
            self.next_channel += 1;
            n
        };
        if let Some(p) = self.peers.get_mut(&peer) {
            p.channel_pending = true;
        }
        self.request(
            now,
            Method::ChannelBind,
            vec![Attr::ChannelNumber(number), Attr::XorPeerAddress(peer)],
            Purpose::Channel { peer, number },
            0,
        );
    }

    // ---- input ----

    /// Feeds one datagram, or one frame of a stream.
    pub fn handle_packet(&mut self, now: Instant, packet: &[u8]) {
        if matches!(self.state, State::New | State::Dead) {
            self.dropped += 1;
            return;
        }
        match kind_of(packet) {
            Kind::ChannelData => self.on_channel_data(packet),
            Kind::Stun => match Message::parse(packet) {
                Ok(m) => self.on_message(now, &m, packet),
                Err(_) => self.dropped += 1,
            },
            Kind::Other => self.dropped += 1,
        }
    }

    fn on_channel_data(&mut self, packet: &[u8]) {
        if self.state != State::Active {
            self.dropped += 1;
            return;
        }
        match parse_channel_data(packet) {
            Ok((n, data)) => match self.by_channel.get(&n) {
                Some(peer) => self.events.push_back(Event::Data {
                    peer: *peer,
                    data: data.to_vec(),
                }),
                None => self.dropped += 1,
            },
            Err(_) => self.dropped += 1,
        }
    }

    fn on_message(&mut self, now: Instant, m: &Message, raw: &[u8]) {
        match m.class {
            Class::Indication => {
                if m.method != Method::Data || self.state != State::Active {
                    self.dropped += 1;
                    return;
                }
                let (Some(peer), Some(data)) = (m.peer(), m.data()) else {
                    self.dropped += 1;
                    return;
                };
                let peer = canonical(peer);
                // Only from a peer that has a permission: the server filters, this is the second
                // check.
                let allowed = self.peers.iter().any(|(a, p)| {
                    a.ip() == peer.ip() && p.permitted_until.is_some_and(|t| t > now)
                });
                if allowed {
                    self.events.push_back(Event::Data {
                        peer,
                        data: data.to_vec(),
                    });
                } else {
                    self.dropped += 1;
                }
            }
            Class::Success | Class::Error => self.on_response(now, m, raw),
            Class::Request => self.dropped += 1,
        }
    }

    fn on_response(&mut self, now: Instant, m: &Message, raw: &[u8]) {
        let Some(p) = self.pending.get(&m.txid) else {
            self.dropped += 1;
            return;
        };
        if p.method != m.method || m.has_unknown_required() {
            self.dropped += 1;
            return;
        }
        // A success to a signed request must be signed with the key; an unsigned one is a
        // forgery (or a server that does not do what it says): drop it, the request goes on.
        if m.class == Class::Success
            && p.signed
            && !self
                .key
                .as_ref()
                .is_some_and(|k| m.verify_integrity(raw, k))
        {
            self.dropped += 1;
            return;
        }
        let Some(p) = self.pending.remove(&m.txid) else {
            return;
        };
        if m.class == Class::Success {
            self.on_success(now, m, p);
        } else {
            self.on_error(now, m, p);
        }
    }

    fn on_success(&mut self, now: Instant, m: &Message, p: Pending) {
        match p.purpose {
            Purpose::Allocate => {
                let Some(relayed) = m.relayed() else {
                    self.finish(Event::Failed(Failure::BadResponse));
                    return;
                };
                let lifetime = m.lifetime().unwrap_or(600);
                if lifetime < MIN_LIFETIME
                    || relayed.port() == 0
                    || relayed.ip().is_unspecified()
                    || relayed.ip().is_multicast()
                {
                    self.finish(Event::Failed(Failure::BadResponse));
                    return;
                }
                self.state = State::Active;
                self.lifetime = lifetime;
                self.schedule_refresh(now, lifetime);
                self.events.push_back(Event::Allocated {
                    relayed,
                    mapped: m.xor_mapped(),
                    lifetime: Duration::from_secs(u64::from(lifetime)),
                });
            }
            Purpose::Refresh { lifetime: 0 } => self.finish(Event::Closed),
            Purpose::Refresh { .. } => {
                let lifetime = m.lifetime().unwrap_or(self.lifetime);
                if lifetime < MIN_LIFETIME {
                    self.finish(Event::Failed(Failure::BadResponse));
                    return;
                }
                self.lifetime = lifetime;
                self.schedule_refresh(now, lifetime);
                self.events.push_back(Event::Refreshed {
                    lifetime: Duration::from_secs(u64::from(lifetime)),
                });
            }
            Purpose::Permission { peer } => {
                let queued = {
                    let Some(e) = self.peers.get_mut(&peer) else {
                        return;
                    };
                    e.permission_pending = false;
                    e.permitted_until = Some(now + PERMISSION_LIFETIME);
                    std::mem::take(&mut e.queue)
                };
                for data in queued {
                    let mut b = Builder::new(Method::Send, Class::Indication, new_txid());
                    b.attr(&Attr::XorPeerAddress(peer)).attr(&Attr::Data(data));
                    self.out.push_back(b.finish(None, false));
                }
                // A channel makes the following packets four bytes of overhead instead of
                // thirty-six.
                if self.peers.get(&peer).is_some_and(|e| !e.channel_pending) {
                    self.ask_channel(now, peer);
                }
            }
            Purpose::Channel { peer, number } => {
                if let Some(e) = self.peers.get_mut(&peer) {
                    e.channel_pending = false;
                    e.channel = Some(number);
                    e.channel_until = Some(now + CHANNEL_LIFETIME);
                    // A channel binding refreshes the permission too.
                    e.permitted_until = Some(now + PERMISSION_LIFETIME);
                    self.by_channel.insert(number, peer);
                }
            }
        }
    }

    fn schedule_refresh(&mut self, now: Instant, lifetime: u32) {
        let life = Duration::from_secs(u64::from(lifetime));
        let wait = (life / 2).max(life.saturating_sub(REFRESH_MARGIN));
        self.refresh_at = Some(now + wait);
    }

    fn on_error(&mut self, now: Instant, m: &Message, mut p: Pending) {
        let code = m.error_code().unwrap_or(0);
        let retry_with_new_nonce = |this: &mut Self, p: Pending, m: &Message| -> bool {
            let (Some(realm), Some(nonce)) = (m.realm(), m.nonce()) else {
                // A 438 may carry only the nonce.
                let Some(nonce) = m.nonce() else {
                    return false;
                };
                let Some(realm) = this.realm.clone() else {
                    return false;
                };
                return this.rekey_and_resend(now, p, realm, nonce.to_vec());
            };
            if realm.len() > MAX_REALM || nonce.len() > MAX_REALM {
                return false;
            }
            this.rekey_and_resend(now, p, realm.to_vec(), nonce.to_vec())
        };
        match code {
            401 if p.auth_rounds < 2 && (p.auth_rounds == 0 || !p.signed) => {
                if retry_with_new_nonce(self, p, m) {
                    return;
                }
                self.fail(Failure::BadResponse);
            }
            401 | 441 => self.fail(Failure::Auth),
            438 if p.auth_rounds < 3 => {
                p.auth_rounds += 1;
                if retry_with_new_nonce(self, p, m) {
                    return;
                }
                self.fail(Failure::BadResponse);
            }
            437 => self.fail(Failure::Mismatch),
            300..=399 => self.fail(Failure::BadResponse),
            _ => match p.purpose {
                Purpose::Permission { peer } | Purpose::Channel { peer, .. } => {
                    // Only this peer is refused.
                    self.peers.remove(&peer);
                    self.by_channel.retain(|_, a| *a != peer);
                    self.events.push_back(Event::PeerRefused { peer });
                }
                Purpose::Refresh { lifetime: 0 } => self.finish(Event::Closed),
                _ => self.fail(Failure::Rejected(code)),
            },
        }
    }

    /// An error ends the allocation, or finishes a close that was asked for.
    fn fail(&mut self, why: Failure) {
        if self.state == State::Closing {
            self.finish(Event::Closed);
        } else {
            self.finish(Event::Failed(why));
        }
    }

    fn rekey_and_resend(
        &mut self,
        now: Instant,
        p: Pending,
        realm: Vec<u8>,
        nonce: Vec<u8>,
    ) -> bool {
        self.key = Some(long_term_key(
            self.cfg.username.expose(),
            &realm,
            self.cfg.password.expose(),
        ));
        self.realm = Some(realm);
        self.nonce = Some(nonce);
        let rounds = p.auth_rounds + 1;
        // The other requests in flight carry the old nonce; they fail with 438 and are repeated.
        self.request(now, p.method, p.attrs, p.purpose, rounds);
        true
    }

    // ---- time ----

    /// When [`TurnClient::handle_timeout`] must be called next.
    #[must_use]
    pub fn poll_timeout(&self) -> Option<Instant> {
        let mut t = self.pending.values().map(|p| p.deadline).min();
        let mut take = |x: Option<Instant>| {
            if let Some(x) = x {
                t = Some(t.map_or(x, |c| c.min(x)));
            }
        };
        take(self.refresh_at);
        if self.state == State::Active {
            for p in self.peers.values() {
                take(
                    p.permitted_until
                        .filter(|_| p.used.is_some())
                        .map(|u| u - REFRESH_MARGIN),
                );
                take(p.channel_until.map(|u| u - REFRESH_MARGIN));
            }
        }
        t
    }

    /// Retransmits what is due, gives up on what ran out, refreshes what expires.
    pub fn handle_timeout(&mut self, now: Instant) {
        // Retransmission and give-up.
        let due: Vec<TxId> = self
            .pending
            .iter()
            .filter(|(_, p)| p.deadline <= now)
            .map(|(k, _)| *k)
            .collect();
        for txid in due {
            let Some(mut p) = self.pending.remove(&txid) else {
                continue;
            };
            let udp = self.cfg.transport == Transport::Udp;
            if udp && p.sent <= self.cfg.retransmits {
                p.sent += 1;
                p.rto *= 2;
                p.deadline = now + p.rto;
                self.out.push_back(p.bytes.clone());
                self.pending.insert(txid, p);
                continue;
            }
            match p.purpose {
                Purpose::Permission { peer } | Purpose::Channel { peer, .. } => {
                    self.peers.remove(&peer);
                    self.by_channel.retain(|_, a| *a != peer);
                    self.events.push_back(Event::PeerRefused { peer });
                }
                Purpose::Refresh { lifetime: 0 } => self.finish(Event::Closed),
                _ => self.finish(Event::Failed(Failure::Timeout)),
            }
            if self.state == State::Dead {
                return;
            }
        }
        if self.state != State::Active {
            return;
        }
        if self.refresh_at.is_some_and(|t| t <= now) {
            self.refresh_at = None;
            self.request(
                now,
                Method::Refresh,
                vec![],
                Purpose::Refresh {
                    lifetime: self.lifetime,
                },
                0,
            );
        }
        // Permissions and channels of peers that were used recently are kept alive; the others
        // are let go.
        let peers: Vec<SocketAddr> = self.peers.keys().copied().collect();
        for peer in peers {
            let Some(e) = self.peers.get(&peer) else {
                continue;
            };
            let idle = e
                .used
                .is_none_or(|u| now.saturating_duration_since(u) > PERMISSION_LIFETIME);
            if let Some(until) = e.permitted_until
                && until <= now + REFRESH_MARGIN
                && !e.permission_pending
                && !e.channel_pending
            {
                if idle {
                    let ch = e.channel;
                    self.peers.remove(&peer);
                    if let Some(n) = ch {
                        self.by_channel.remove(&n);
                    }
                    continue;
                }
                if e.channel.is_some() {
                    self.ask_channel(now, peer);
                } else if let Some(e) = self.peers.get_mut(&peer) {
                    e.permission_pending = true;
                    self.ask_permission(now, peer);
                }
            }
        }
    }
}

// ---- STUN Binding ----

/// A `Binding` request (RFC 8489) with a fresh transaction id, and its id.
#[must_use]
pub fn binding_request() -> (TxId, Vec<u8>) {
    let txid = new_txid();
    (
        txid,
        Builder::new(Method::Binding, Class::Request, txid).finish(None, true),
    )
}

/// Why a datagram is not the answer to a `Binding` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingError {
    /// Not a STUN message, or not the answer to this request.
    NotOurs,
    /// The server answered with an error.
    Refused(u16),
    /// A success without a usable address.
    NoAddress,
}

/// The reflexive address in the answer to the `Binding` request with `txid`.
///
/// # Errors
/// [`BindingError`].
pub fn parse_binding_response(txid: &TxId, packet: &[u8]) -> Result<SocketAddr, BindingError> {
    let m = Message::parse(packet).map_err(|_| BindingError::NotOurs)?;
    if m.txid != *txid || m.method != Method::Binding || m.has_unknown_required() {
        return Err(BindingError::NotOurs);
    }
    match m.class {
        Class::Success => {
            let a = m.mapped().ok_or(BindingError::NoAddress)?;
            if a.port() == 0 || a.ip().is_unspecified() || a.ip().is_multicast() {
                return Err(BindingError::NoAddress);
            }
            Ok(a)
        }
        Class::Error => Err(BindingError::Refused(m.error_code().unwrap_or(0))),
        _ => Err(BindingError::NotOurs),
    }
}

/// The IP of a peer for permission bookkeeping (a helper for callers that key by address).
#[must_use]
pub fn peer_ip(a: SocketAddr) -> IpAddr {
    a.ip().to_canonical()
}
