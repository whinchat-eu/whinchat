#![no_main]
//! What a hostile network can send to a running engine of the media process: arbitrary datagrams on
//! the sockets of a session, from the peer's address and from strangers, at any point of the call.
//! In the first mode (three of four inputs) the session is still checking routes: the STUN, DTLS
//! and RTP parsers meet the bytes before anything is trusted. In the second the call is connected
//! first, so SRTP, RTCP, SCTP and the Opus path meet them too. Never a panic, never an event the
//! interface would refuse (every event is checked with `Event::validate`), never a datagram out
//! that is empty, too large or sent from a socket nobody opened, and the session can always be
//! closed afterwards.
//!
//! The handshake of the second mode uses fresh keys, so a run is not exactly repeatable; the
//! corpus still reaches the parsers it targets.
use std::collections::{BTreeMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use libfuzzer_sys::fuzz_target;
use whinchat_media::proto::{
    Command, Event, FrameData, MAX_NET_BYTES, MediaFrame, MediaPolicy, MediaState, SdpKind,
    SessionConfig, SessionId, SocketId, Track,
};
use whinchat_media::{MediaServer, WebRtcEngine};
use whinchat_protocol::CallKind;

const S: SessionId = SessionId(1);

struct Side {
    server: MediaServer<WebRtcEngine>,
    ip: Ipv4Addr,
    sockets: BTreeMap<SocketId, SocketAddr>,
}

struct Pair {
    now: Instant,
    sides: [Side; 2],
    /// Datagrams between the two sides: (to, from, data).
    wire: Vec<(usize, SocketAddr, Vec<u8>)>,
    /// Whether side 1 plays along (the second mode); otherwise it only gives the first side a peer.
    connected: bool,
    /// Which sides reported `Connected`.
    up: [bool; 2],
}

impl Pair {
    fn new() -> Self {
        let mk = |ip: [u8; 4]| Side {
            server: MediaServer::new(WebRtcEngine::new()),
            ip: Ipv4Addr::from(ip),
            sockets: BTreeMap::new(),
        };
        Self {
            now: Instant::now(),
            sides: [mk([192, 0, 2, 10]), mk([198, 51, 100, 20])],
            wire: Vec::new(),
            connected: true,
            up: [false; 2],
        }
    }

    fn cmd(&mut self, who: usize, c: Command) {
        let events = self.sides[who].server.handle(c, self.now);
        self.react(who, events);
    }

    fn react(&mut self, who: usize, events: Vec<Event>) {
        let mut todo: VecDeque<(usize, Event)> = events.into_iter().map(|e| (who, e)).collect();
        // In order: a datagram that the engine sent before it closed a socket is still sent.
        while let Some((who, e)) = todo.pop_front() {
            assert!(
                e.validate().is_ok(),
                "an event the interface would refuse: {e:?}"
            );
            let other = 1 - who;
            let mut more = Vec::new();
            match e {
                Event::NetOpen { socket, .. } => {
                    let port = 40_000 + u16::try_from(self.sides[who].sockets.len()).unwrap_or(0);
                    let addr = SocketAddr::new(IpAddr::V4(self.sides[who].ip), port);
                    self.sides[who].sockets.insert(socket, addr);
                    more.extend(self.sides[who].server.handle(
                        Command::NetOpened {
                            session: S,
                            socket,
                            local: Some(addr),
                        },
                        self.now,
                    ));
                    more.extend(
                        self.sides[who]
                            .server
                            .handle(Command::LocalGatheringDone { session: S }, self.now),
                    );
                }
                Event::NetClose { socket, .. } => {
                    self.sides[who].sockets.remove(&socket);
                }
                Event::NetSend {
                    socket, to, data, ..
                } => {
                    let from = *self.sides[who]
                        .sockets
                        .get(&socket)
                        .expect("a datagram on a socket nobody opened");
                    assert!(!data.is_empty() && data.len() <= MAX_NET_BYTES);
                    if let (true, Some(to)) = (self.connected, to) {
                        let dest = usize::from(self.sides[1].sockets.values().any(|a| *a == to));
                        self.wire.push((dest, from, data));
                    }
                }
                Event::Sdp { kind, sdp, .. } if self.connected => {
                    more.extend(self.sides[other].server.handle(
                        Command::SetRemote {
                            session: S,
                            kind,
                            sdp,
                        },
                        self.now,
                    ));
                    if kind == SdpKind::Offer {
                        more.extend(
                            self.sides[other]
                                .server
                                .handle(Command::CreateAnswer { session: S }, self.now),
                        );
                    }
                    todo.extend(more.drain(..).map(|e| (other, e)));
                }
                Event::LocalCandidate { candidate, .. } if self.connected => {
                    more.extend(self.sides[other].server.handle(
                        Command::AddRemoteCandidate {
                            session: S,
                            candidate,
                        },
                        self.now,
                    ));
                    todo.extend(more.drain(..).map(|e| (other, e)));
                }
                Event::EndOfLocalCandidates { .. } if self.connected => {
                    more.extend(
                        self.sides[other]
                            .server
                            .handle(Command::EndOfRemoteCandidates { session: S }, self.now),
                    );
                    todo.extend(more.drain(..).map(|e| (other, e)));
                }
                Event::State {
                    state: MediaState::Connected,
                    ..
                } => self.up[who] = true,
                _ => {}
            }
            todo.extend(more.into_iter().map(|e| (who, e)));
        }
    }

    /// Delivers what is on the wire, then lets 10 ms pass on both sides.
    fn step(&mut self) {
        let due = std::mem::take(&mut self.wire);
        for (to, from, data) in due {
            let Some((&socket, _)) = self.sides[to].sockets.iter().next() else {
                continue;
            };
            self.cmd(
                to,
                Command::NetRecv {
                    session: S,
                    socket,
                    from: Some(from),
                    data,
                },
            );
        }
        self.now += Duration::from_millis(10);
        for who in 0..2 {
            let events = self.sides[who].server.tick(self.now);
            self.react(who, events);
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&mode, mut rest)) = data.split_first() else {
        return;
    };
    let mut pair = Pair::new();
    pair.connected = mode & 3 == 3;
    let cfg = SessionConfig {
        kind: CallKind::Audio,
        ice_servers: Vec::new(),
        policy: MediaPolicy::default(),
    };
    for who in 0..2 {
        pair.cmd(
            who,
            Command::Open {
                session: S,
                config: cfg.clone(),
            },
        );
    }
    if pair.connected {
        pair.cmd(0, Command::CreateOffer { session: S });
        for _ in 0..300 {
            if pair.up == [true; 2] {
                break;
            }
            pair.step();
        }
    } else {
        // A peer that only exists on paper: an answer with a fingerprint and one candidate.
        pair.cmd(0, Command::CreateOffer { session: S });
        let answer = format!(
            "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE 0\r\n\
             a=ice-ufrag:abcd\r\na=ice-pwd:abcdefghijklmnopqrstuvwx\r\na=ice-lite\r\n\
             a=fingerprint:sha-256 {}\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\n\
             c=IN IP4 198.51.100.20\r\na=mid:0\r\na=sendrecv\r\na=rtcp-mux\r\n\
             a=rtpmap:111 opus/48000/2\r\na=setup:active\r\n\
             a=candidate:1 1 udp 2130706431 198.51.100.20 40000 typ host\r\n",
            vec!["AB"; 32].join(":")
        );
        pair.cmd(
            0,
            Command::SetRemote {
                session: S,
                kind: SdpKind::Answer,
                sdp: answer,
            },
        );
    }
    // The datagrams: two length bytes (the low bits give the length, the top bits the sender),
    // then the bytes. Sender 0 is the peer, 1 a stranger, 2 the peer's address with the port changed.
    let mut count = 0;
    while rest.len() >= 2 && count < 64 {
        let head = u16::from_be_bytes([rest[0], rest[1]]);
        let len = usize::from(head & 0x07ff).min(rest.len() - 2);
        let (body, tail) = rest[2..].split_at(len);
        rest = tail;
        count += 1;
        let from = match head >> 14 {
            0 => SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 20)), 40_000),
            1 => SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)), 9),
            2 => SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 20)), 40_001),
            _ => SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)), 40_000),
        };
        if let Some((&socket, _)) = pair.sides[0].sockets.iter().next() {
            pair.cmd(
                0,
                Command::NetRecv {
                    session: S,
                    socket,
                    from: Some(from),
                    data: body.to_vec(),
                },
            );
        }
        if head & 0x2000 != 0 {
            pair.step();
        }
        if head & 0x1000 != 0 {
            pair.cmd(
                0,
                Command::Frame {
                    session: S,
                    frame: MediaFrame {
                        track: Track::Audio,
                        pts_us: u64::from(head) * 20_000,
                        data: FrameData::Audio { pcm: vec![0; 1920] },
                    },
                },
            );
        }
    }
    pair.step();
    pair.cmd(0, Command::Close { session: S });
    pair.cmd(1, Command::Close { session: S });
});
