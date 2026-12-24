// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Calls through the signaling server of Talk (the "high-performance backend", an external
//! `nextcloud-spreed-signaling` with a media server, Janus).
//!
//! The connection is a WebSocket the backend makes itself, after the address the server's
//! settings name: `hello` (the token of the settings proves who we are), `room` (the Nextcloud
//! session of the conversation), then `message`s from session to session and `event`s about who
//! is in the room. With a media server every call is made of **one published session** (our
//! offer goes to our own session id, the answer comes back from it) and **one received session
//! per other participant** (we ask them with `requestoffer`, the server sends their offer, we
//! answer). The backend reports that shape with `CallEvent::MediaServer` and
//! `CallEvent::PeerJoined`/`PeerLeft`, and tags every `CallEvent::Signal` with the session's
//! `peer` id (empty: the published session).
//!
//! A signaling server without a media server (browsers talking directly, relayed) is not
//! supported: it cannot carry a group call and its one-to-one flow is a second protocol to keep
//! right without a server to test against.
//!
//! Limits of this first version, named: no reconnect with the `resumeid` (a broken socket ends
//! the call), no simulcast, no screen sharing, and the signaling server must be reachable on a
//! port the host process may connect to (the sandbox allows the port of the Nextcloud server).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    CallError, CallEvent, CallId, CallKind, CallPeer, CallSignal, DataCategory, Error, ErrorKind,
    Event, RemoteEvent, Result,
};
use whinchat_tls::route::{Route, RouteError};

use crate::calls::{Cmd, install};
use crate::callwire::{self, CallSettings, MsgKind, flags};
use crate::client::{Inner, Session};
use crate::hpbwire::{self, In, Joined};

/// Whether group calls are offered (the hub keeps one media session per participant).
pub const GROUP_CALLS: bool = true;

/// The most participants received at once (the media pipe holds 32 sessions).
const MAX_PEERS: usize = 24;
/// How long the connect, the hello and the room join may take together.
const SETUP_TIMEOUT: Duration = Duration::from_secs(20);
/// The most sessions and in-call flags a call keeps, so a signaling server that announces ever
/// new sessions without letting any leave cannot grow the tables without end.
pub(crate) const MAX_SESSIONS: usize = 4 * callwire::MAX_ROSTER;
/// The most roster frames held back while the room join is under way.
const MAX_PRE: usize = 64;

pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub(crate) type Ws = WebSocketStream<Box<dyn Io>>;

fn net(what: &str) -> Error {
    Error::new(ErrorKind::Network, what.to_string())
}

/// Whether a connection to the signaling server `host` may be made: the server's own host, any
/// name, or an address that is not the machine itself or its link (a server must not be able to
/// point this client at services on the local machine).
pub(crate) fn host_allowed(server_host: &str, host: &str) -> bool {
    if same_host(server_host, host) {
        return true;
    }
    let h = norm(host);
    match h.parse::<IpAddr>() {
        Err(_) => !h.is_empty() && h != "localhost" && !h.ends_with(".localhost"),
        Ok(ip) => addr_allowed(ip),
    }
}

fn norm(h: &str) -> String {
    h.trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn same_host(server_host: &str, host: &str) -> bool {
    norm(server_host) == norm(host)
}

/// An address a signaling server other than the account's server may have: not the machine
/// itself or its link, also not written as an IPv4-mapped address.
fn addr_allowed(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    let v6_link = matches!(ip, IpAddr::V6(a) if a.segments()[0] & 0xffc0 == 0xfe80);
    let v4_link = matches!(ip, IpAddr::V4(a) if a.is_link_local());
    !(ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || v6_link || v4_link)
}

/// The addresses a name of a signaling server resolved to that may be connected to: a name must
/// not lead where an address literal may not ([`host_allowed`]).
pub(crate) fn reachable(
    server_host: &str,
    host: &str,
    addrs: impl IntoIterator<Item = std::net::SocketAddr>,
) -> Vec<std::net::SocketAddr> {
    let own = same_host(server_host, host);
    addrs
        .into_iter()
        .filter(|a| own || addr_allowed(a.ip()))
        .collect()
}

/// A tunnel to `host:port` through an `http://` proxy (`CONNECT`); the TLS handshake of the
/// signaling server runs end to end over it.
pub(crate) async fn connect_via(
    proxy: &whinchat_tls::route::ProxyTarget,
    host: &str,
    port: u16,
) -> Result<tokio::net::TcpStream> {
    use base64::Engine as _;
    if !proxy.url.starts_with("http://") {
        // (The request goes in the clear, with the login: a proxy that wants TLS for itself is
        // refused rather than sent a password it could not protect.)
        return Err(net("This connection supports only an http:// proxy"));
    }
    let (ph, pp) = proxy
        .host_port()
        .ok_or_else(|| net("The proxy address is not usable"))?;
    let mut tcp = tokio::net::TcpStream::connect((ph.as_str(), pp))
        .await
        .map_err(|_| net("The proxy could not be reached"))?;
    let target = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some((u, p)) = &proxy.credentials {
        // (The login comes decoded already: from the secret store, or decoded from the proxy
        // address of the environment.)
        let b64 = base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}"));
        req.push_str(&format!("Proxy-Authorization: Basic {b64}\r\n"));
    }
    req.push_str("\r\n");
    tcp.write_all(req.as_bytes())
        .await
        .map_err(|_| net("The proxy did not take the request"))?;
    // The answer ends at the empty line; nothing after it is read (the tunnel starts there).
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= 8192 || tcp.read(&mut byte).await.unwrap_or(0) == 0 {
            return Err(net("The proxy gave no usable answer"));
        }
        head.push(byte[0]);
    }
    let status = head
        .split(|b| *b == b'\r')
        .next()
        .and_then(|l| std::str::from_utf8(l).ok())
        .and_then(|l| l.split(' ').nth(1))
        .unwrap_or("");
    if status.starts_with('2') {
        Ok(tcp)
    } else {
        Err(net("The proxy refused the connection"))
    }
}

/// How the signaling WebSocket reaches `host`: by the network settings of this process (a manual
/// proxy, the environment, the policy `require_proxy`). A policy that demands a proxy while none
/// applies, and a broken setting, are refusals, never a direct connection.
pub(crate) fn signaling_route(
    conf: &whinchat_tls::netconf::NetConf,
    credentials: Option<&str>,
    host: &str,
) -> Result<Route> {
    let env = |n: &str| std::env::var(n).ok();
    conf.route(host, credentials, &env).map_err(|e| match e {
        RouteError::ProxyRequired => net("A proxy is required for this connection"),
        RouteError::Setting => net("The proxy setting does not allow this connection"),
    })
}

/// The WebSocket to `url`: under the account's security policy (wss unless unprotected
/// connections are allowed, post-quantum key exchange if the policy asks), through the proxy of
/// the network settings if one applies, and never around it.
pub(crate) async fn connect(inner: &Inner, url: &url::Url) -> Result<Ws> {
    let policy = inner.policy();
    let server = inner.server()?;
    let host = url
        .host_str()
        .ok_or_else(|| net("The signaling server address has no host"))?
        .to_string();
    let secure = url.scheme() == "wss";
    if !secure && (!policy.allow_unprotected || policy.require_quantum_safe) {
        return Err(Error::new(
            ErrorKind::InsecureConnection,
            "The signaling server does not use TLS; the security policy requires it",
        ));
    }
    if !host_allowed(&server.host(), &host) {
        return Err(Error::new(
            ErrorKind::Service,
            "The server pointed to a signaling server address that is not used",
        ));
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let host = host.trim_matches(['[', ']']).to_string();
    if whinchat_tls::route::host_denied(&host) {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "The signaling server is on the organisation's deny list",
        ));
    }
    let (conf, credentials) = whinchat_tls::route::process();
    let route = signaling_route(&conf, credentials.as_deref(), &host)?;
    let tcp = match route {
        Route::Direct => {
            let found = tokio::net::lookup_host((host.as_str(), port))
                .await
                .map_err(|_| net("The signaling server could not be reached"))?;
            let addrs = reachable(&server.host(), &host, found);
            if addrs.is_empty() {
                return Err(Error::new(
                    ErrorKind::Service,
                    "The server pointed to a signaling server address that is not used",
                ));
            }
            tokio::net::TcpStream::connect(&addrs[..])
                .await
                .map_err(|_| net("The signaling server could not be reached"))?
        }
        Route::Proxy(p) => connect_via(&p, &host, port).await?,
    };
    let stream: Box<dyn Io> = if secure {
        let config = whinchat_tls::client_config(&inner.env.extra_roots)
            .map_err(|_| Error::new(ErrorKind::Service, "The TLS setup failed"))?;
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host.clone())
            .map_err(|_| net("The signaling server name is not valid"))?;
        let connector = tokio_rustls::TlsConnector::from(config);
        let (tls, seen) = whinchat_tls::observed(connector.connect(name, tcp)).await;
        let tls = tls.map_err(|_| net("The TLS handshake with the signaling server failed"))?;
        if policy.require_quantum_safe
            && !seen
                .as_ref()
                .is_some_and(whinchat_tls::Handshake::post_quantum)
        {
            return Err(Error::new(
                ErrorKind::InsecureConnection,
                "The connection to the signaling server does not use post-quantum key exchange",
            ));
        }
        Box::new(tls)
    } else {
        Box::new(tcp)
    };
    let config = WebSocketConfig::default()
        .max_message_size(Some(hpbwire::MAX_FRAME))
        .max_frame_size(Some(hpbwire::MAX_FRAME));
    let (ws, _) = tokio_tungstenite::client_async_with_config(url.as_str(), stream, Some(config))
        .await
        .map_err(|_| net("The signaling server did not take the connection"))?;
    inner.record_host(&host, feature::CALLS, DataCategory::Metadata, 0, 0);
    Ok(ws)
}

async fn say(ws: &mut Ws, text: String) -> Result<()> {
    ws.send(Message::text(text))
        .await
        .map_err(|_| net("The signaling connection broke"))
}

/// The next message of the server that this client reads (pings are answered by the library).
async fn next(ws: &mut Ws) -> Option<In> {
    loop {
        match ws.next().await? {
            Ok(Message::Text(t)) => {
                if let Some(m) = hpbwire::parse(t.as_str()) {
                    return Some(m);
                }
            }
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// The part of `start_call` and `accept_call` for a server with a signaling server.
pub(crate) async fn enter(
    inner: &Arc<Inner>,
    s: &Session,
    token: &str,
    kind: CallKind,
    group: bool,
    outgoing: bool,
    settings: CallSettings,
) -> Result<()> {
    let url = settings
        .server
        .as_deref()
        .and_then(hpbwire::websocket_url)
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Service,
                "The signaling server address is not usable",
            )
        })?;
    let nc_session = inner.join_room(token).await?;
    let up = tokio::time::timeout(SETUP_TIMEOUT, async {
        let mut ws = connect(inner, &url).await?;
        let backend = inner
            .server()?
            .endpoint("/ocs/v2.php/apps/spreed/api/v3/signaling/backend");
        let hello = match (&settings.hello_v2_token, &settings.hello_v1) {
            (Some(t), _) => hpbwire::hello_v2("1", &backend, t),
            (None, Some((u, t))) => hpbwire::hello_v1("1", &backend, u, t),
            (None, None) => {
                return Err(Error::new(
                    ErrorKind::Service,
                    "The server gave no sign-in for its signaling server",
                ));
            }
        };
        say(&mut ws, hello).await?;
        let mut mcu = false;
        let mut pre = Vec::new();
        let session = loop {
            match next(&mut ws)
                .await
                .ok_or_else(|| net("The signaling connection broke"))?
            {
                In::Welcome { mcu: m } => mcu |= m,
                In::Hello {
                    id,
                    session,
                    mcu: m,
                } if id == "1" => {
                    mcu |= m;
                    break session;
                }
                In::Error { .. } => {
                    return Err(Error::new(
                        ErrorKind::SessionExpired,
                        "The signaling server did not accept the sign-in",
                    ));
                }
                _ => {}
            }
        };
        say(&mut ws, hpbwire::room("2", token, &nc_session)).await?;
        loop {
            match next(&mut ws)
                .await
                .ok_or_else(|| net("The signaling connection broke"))?
            {
                In::Room { id } if id == "2" => break,
                In::Error { .. } => {
                    return Err(Error::new(
                        ErrorKind::PermissionDenied,
                        "The signaling server did not let this session into the conversation",
                    ));
                }
                other @ (In::Join(_) | In::Leave(_) | In::Participants { .. })
                    if pre.len() < MAX_PRE =>
                {
                    pre.push(other);
                }
                _ => {}
            }
        }
        Ok((ws, session, mcu, pre))
    })
    .await
    .unwrap_or_else(|_| Err(net("The signaling server did not answer in time")));
    let (mut ws, own_sig, mcu, pre) = match up {
        Ok(v) => v,
        Err(e) => {
            inner.leave(token).await;
            return Err(e);
        }
    };
    if !mcu {
        let _ = say(&mut ws, hpbwire::bye("3")).await;
        inner.leave(token).await;
        return Err(Error::new(
            ErrorKind::Unsupported,
            "Calls are not available here: the signaling server has no media server",
        ));
    }
    let mut flag = flags::IN_CALL | flags::WITH_AUDIO;
    if kind == CallKind::Video {
        flag |= flags::WITH_VIDEO;
    }
    if let Err(e) = inner.join_call(token, flag).await {
        inner.leave(token).await;
        return Err(e);
    }
    let seed = inner.call_roster(token).await;
    let mut d = Driver {
        inner: inner.clone(),
        call: CallId(token.to_string()),
        own_sig,
        user: s.user.clone(),
        group,
        outgoing,
        generation: 0,
        sessions: BTreeMap::new(),
        flags: HashMap::new(),
        peers: BTreeSet::new(),
        sids: HashMap::new(),
        mids: HashMap::new(),
        asked: HashMap::new(),
        queued: Vec::new(),
        accepted: false,
        next_id: 10,
    };
    // Whoever is in the call by the call list has audio until the server says otherwise.
    for p in seed {
        d.flags
            .insert(p.session_id, flags::IN_CALL | flags::WITH_AUDIO);
    }
    for m in pre {
        d.apply(m);
    }
    install(inner, token, move |generation, cmds, stop| {
        d.generation = generation;
        tokio::spawn(d.run(ws, cmds, stop))
    });
    Ok(())
}

/// The effect of a server message on the sessions of a call and their in-call flags. A new
/// entry past [`MAX_SESSIONS`] is dropped; one already known is still updated.
pub(crate) fn track(
    sessions: &mut BTreeMap<String, Joined>,
    in_call: &mut HashMap<String, i64>,
    m: In,
) {
    match m {
        In::Join(list) => {
            for j in list {
                if sessions.len() < MAX_SESSIONS || sessions.contains_key(&j.session) {
                    sessions.insert(j.session.clone(), j);
                }
            }
        }
        In::Leave(list) => {
            for s in list {
                sessions.remove(&s);
            }
        }
        In::Participants { all_left, users } => {
            if all_left {
                in_call.clear();
            }
            for u in users {
                if u.flags & flags::IN_CALL == 0 {
                    in_call.remove(&u.room_session);
                } else if in_call.len() < MAX_SESSIONS || in_call.contains_key(&u.room_session) {
                    in_call.insert(u.room_session, u.flags);
                }
            }
        }
        _ => {}
    }
}

struct Driver {
    inner: Arc<Inner>,
    call: CallId,
    /// This session's id at the signaling server.
    own_sig: String,
    user: String,
    group: bool,
    outgoing: bool,
    generation: u64,
    /// Everybody in the room, by signaling session.
    sessions: BTreeMap<String, Joined>,
    /// The in-call flags by Nextcloud session id.
    flags: HashMap<String, i64>,
    /// The participants announced with `PeerJoined`.
    peers: BTreeSet<String>,
    /// The connection id of each session's offer (`""` is ours).
    sids: HashMap<String, String>,
    /// The first media section of our last SDP on each connection (keys as in `sids`), which
    /// our candidates name.
    mids: HashMap<String, String>,
    /// Participants whose offer was asked for and has not come yet.
    asked: HashMap<String, Instant>,
    /// Signals of the published session held back until the other side of a one-to-one call
    /// joined.
    queued: Vec<CallSignal>,
    accepted: bool,
    next_id: u64,
}

enum Step {
    Go,
    Over,
}

impl Driver {
    fn emit(&self, e: CallEvent) {
        self.inner.emit(Event::Call(e));
    }

    fn remote(&self, event: RemoteEvent) {
        self.emit(CallEvent::Remote {
            call: self.call.clone(),
            event,
        });
    }

    fn id(&mut self) -> String {
        self.next_id += 1;
        self.next_id.to_string()
    }

    /// The effect of a server message on the tables (no output).
    fn apply(&mut self, m: In) {
        track(&mut self.sessions, &mut self.flags, m);
    }

    /// The sessions in the call other than this one and other devices of this user, by id.
    fn others(&self) -> Vec<(&Joined, i64)> {
        self.sessions
            .values()
            .filter(|j| j.session != self.own_sig && j.user_id.as_deref() != Some(&self.user))
            .filter_map(|j| {
                let f = *self.flags.get(j.room_session.as_ref()?)?;
                (f & flags::IN_CALL != 0).then_some((j, f))
            })
            .take(MAX_PEERS)
            .collect()
    }

    async fn send_data(&mut self, ws: &mut Ws, to: &str, data: &Value) -> Result<()> {
        let id = self.id();
        say(ws, hpbwire::message(&id, to, data)).await
    }

    /// Announces who joined and left, asks for offers, and says when a one-to-one call is over.
    async fn refresh(&mut self, ws: &mut Ws) -> Step {
        let now: Vec<(String, String, i64)> = self
            .others()
            .into_iter()
            .map(|(j, f)| {
                let name = if j.name.is_empty() {
                    j.user_id.clone().unwrap_or_default()
                } else {
                    j.name.clone()
                };
                (j.session.clone(), name, f)
            })
            .collect();
        let ids: BTreeSet<&str> = now.iter().map(|(s, _, _)| s.as_str()).collect();
        let gone: Vec<String> = self
            .peers
            .iter()
            .filter(|p| !ids.contains(p.as_str()))
            .cloned()
            .collect();
        for p in gone {
            self.peers.remove(&p);
            self.sids.remove(&p);
            self.mids.remove(&p);
            self.asked.remove(&p);
            self.emit(CallEvent::PeerLeft {
                call: self.call.clone(),
                peer: p,
            });
            if !self.group {
                self.remote(RemoteEvent::Hangup);
                return Step::Over;
            }
        }
        for (session, name, f) in now {
            if self.peers.insert(session.clone()) {
                self.emit(CallEvent::PeerJoined {
                    call: self.call.clone(),
                    peer: CallPeer {
                        id: session.clone(),
                        name,
                    },
                });
            }
            // The offer of a participant that sends something is asked for; one that only
            // listens has none.
            let sends = f & (flags::WITH_AUDIO | flags::WITH_VIDEO) != 0;
            if sends && !self.asked.contains_key(&session) && !self.sids.contains_key(&session) {
                self.asked.insert(session.clone(), Instant::now());
                if self
                    .send_data(ws, &session, &hpbwire::request_offer())
                    .await
                    .is_err()
                {
                    return Step::Over;
                }
            }
        }
        if !self.peers.is_empty() && !self.accepted {
            self.accepted = true;
            if self.outgoing && !self.group {
                self.remote(RemoteEvent::Accepted);
            }
            if self.flush(ws).await.is_err() {
                return Step::Over;
            }
        }
        Step::Go
    }

    /// Whether signals of the published session may go out: a group call at once, a one-to-one
    /// call once the other side is in it (what the caller's offer waits for).
    fn publishing(&self) -> bool {
        self.group || !self.outgoing || self.accepted
    }

    async fn flush(&mut self, ws: &mut Ws) -> Result<()> {
        for signal in std::mem::take(&mut self.queued) {
            self.publish(ws, &signal).await?;
        }
        Ok(())
    }

    /// The mid our candidates on connection `key` name, after our SDP in `signal`, if any.
    fn mid(&mut self, key: String, signal: &CallSignal) -> String {
        if let CallSignal::Offer(sdp) | CallSignal::Answer(sdp) = signal {
            self.mids.insert(key.clone(), callwire::mid_of(sdp));
        }
        self.mids.get(&key).cloned().unwrap_or_else(|| "0".into())
    }

    async fn publish(&mut self, ws: &mut Ws, signal: &CallSignal) -> Result<()> {
        let sid = self
            .sids
            .entry(String::new())
            .or_insert_with(|| callwire::new_sid(Inner::next_nonce()))
            .clone();
        let to = self.own_sig.clone();
        let mid = self.mid(String::new(), signal);
        match callwire::message_data(&to, &sid, signal, &mid) {
            Some(data) => self.send_data(ws, &to, &data).await,
            None => Ok(()),
        }
    }

    async fn on_cmd(&mut self, ws: &mut Ws, cmd: Cmd) -> Step {
        let Cmd::Signal(peer, signal) = cmd;
        let sent = if peer.is_empty() {
            if self.publishing() {
                self.publish(ws, &signal).await
            } else {
                if self.queued.len() < 128 {
                    self.queued.push(signal);
                }
                Ok(())
            }
        } else if let Some(sid) = self
            .sids
            .get(&peer)
            .cloned()
            .filter(|_| self.peers.contains(&peer))
        {
            let mid = self.mid(peer.clone(), &signal);
            match callwire::message_data(&peer, &sid, &signal, &mid) {
                Some(data) => self.send_data(ws, &peer, &data).await,
                None => Ok(()),
            }
        } else {
            // A signal for a session that is not (or no longer) there.
            Ok(())
        };
        if sent.is_err() {
            self.remote(RemoteEvent::Failed(CallError::Signaling));
            Step::Over
        } else {
            Step::Go
        }
    }

    /// A message of the server's media server or of another session.
    fn on_message(&mut self, from: &str, data: &Value) {
        let Some(m) = callwire::parse_message(data, Some(from)) else {
            return;
        };
        if !m.to.is_empty() && m.to != self.own_sig {
            return;
        }
        let ours = m.from == self.own_sig;
        let peer = if ours { String::new() } else { m.from.clone() };
        if !ours && !self.peers.contains(&m.from) {
            return;
        }
        let signal = match m.kind {
            MsgKind::Offer(s) if !ours => {
                // A new offer starts a connection (or renegotiates it): its id is the one the
                // rest of the messages must carry.
                if !m.sid.is_empty() {
                    self.sids.insert(peer.clone(), m.sid.clone());
                }
                self.asked.remove(&peer);
                CallSignal::Offer(s)
            }
            MsgKind::Answer(s) if ours => CallSignal::Answer(s),
            MsgKind::Candidate(s) => CallSignal::Candidate(s),
            MsgKind::EndOfCandidates => CallSignal::EndOfCandidates,
            _ => return,
        };
        let known = self.sids.get(&peer);
        if !matches!(signal, CallSignal::Offer(_))
            && (known.is_none_or(|k| !m.sid.is_empty() && *k != m.sid))
        {
            // Not a connection of this call (or a stale one).
            return;
        }
        self.emit(CallEvent::Signal {
            call: self.call.clone(),
            peer,
            signal,
        });
    }

    async fn run(
        mut self,
        mut ws: Ws,
        mut cmds: mpsc::UnboundedReceiver<Cmd>,
        mut stop: watch::Receiver<bool>,
    ) {
        let t = self.inner.env.timing.clone();
        self.emit(CallEvent::MediaServer {
            call: self.call.clone(),
        });
        if self.group && self.outgoing {
            // The published session can start at once: nobody has to answer first.
            self.accepted = true;
            self.remote(RemoteEvent::Accepted);
        }
        let mut over = matches!(self.refresh(&mut ws).await, Step::Over);
        let deadline = tokio::time::sleep(t.call_ring);
        tokio::pin!(deadline);
        let mut tick = tokio::time::interval(t.call_retry);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        while !over {
            let waiting = !self.group && self.peers.is_empty();
            tokio::select! {
                () = async { while !*stop.borrow() && stop.changed().await.is_ok() {} } => {
                    let _ = say(&mut ws, hpbwire::bye("9")).await;
                    return;
                }
                Some(cmd) = cmds.recv() => over = matches!(self.on_cmd(&mut ws, cmd).await, Step::Over),
                got = next(&mut ws) => match got {
                    None | Some(In::Bye) => {
                        self.remote(RemoteEvent::Failed(CallError::Signaling));
                        over = true;
                    }
                    Some(In::Message { from, data }) => self.on_message(&from, &data),
                    Some(m @ (In::Join(_) | In::Leave(_) | In::Participants { .. })) => {
                        self.apply(m);
                        over = matches!(self.refresh(&mut ws).await, Step::Over);
                    }
                    Some(_) => {}
                },
                _ = tick.tick() => {
                    // An offer that did not come is asked for again.
                    let due: Vec<String> = self
                        .asked
                        .iter()
                        .filter(|(_, at)| at.elapsed() >= t.call_retry)
                        .map(|(p, _)| p.clone())
                        .collect();
                    for p in due {
                        self.asked.insert(p.clone(), Instant::now());
                        if self.send_data(&mut ws, &p, &hpbwire::request_offer()).await.is_err() {
                            self.remote(RemoteEvent::Failed(CallError::Signaling));
                            over = true;
                        }
                    }
                }
                () = &mut deadline, if waiting => {
                    self.remote(RemoteEvent::TimedOut);
                    over = true;
                }
            }
        }
        let _ = say(&mut ws, hpbwire::bye("9")).await;
        self.inner.end_by_itself(self.generation).await;
    }
}
