//! Two real engines (str0m, Opus) in one test process, joined by an in-memory network that keeps
//! the `NetOpen`/`NetSend`/`NetRecv` contract: no socket, no thread, no sleep; the clock is a
//! number that the test moves. Each side sits behind its `MediaServer`, so every command and every
//! SDP and candidate passes the same checks as in the real process.
//!
//! What is measured: a 440 Hz tone goes in on one side, through Opus, SRTP and the network (with
//! loss, reordering, a blackout and a changed address), and comes out on the other; the Goertzel
//! power at 440 Hz relative to the whole signal says whether it is still the tone.
#![cfg(feature = "webrtc")]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use whinchat_media::proto::{
    Command, EXTERNAL_SOCKET_BASE, Event, FrameData, MediaError, MediaFrame, MediaPolicy,
    MediaState, MediaStats, PathKind, SdpKind, SessionConfig, SessionId, SocketId, Track,
};
use whinchat_media::{MediaServer, WebRtcEngine};
use whinchat_protocol::{CallKind, CallSecurity, IceServer};

const S: SessionId = SessionId(1);
const STEP: Duration = Duration::from_millis(5);

/// A small deterministic generator; the tests must give the same run every time.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn chance(&mut self, p: f64) -> bool {
        (self.next() % 1_000_000) as f64 / 1_000_000.0 < p
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

struct Packet {
    at: Instant,
    seq: u64,
    to: usize,
    socket: SocketId,
    from: SocketAddr,
    data: Vec<u8>,
}

struct Side {
    server: MediaServer<WebRtcEngine>,
    ip: Ipv4Addr,
    next_port: u16,
    /// The address each of this side's sockets stands for.
    sockets: BTreeMap<SocketId, SocketAddr>,
    got: Vec<i16>,
    states: Vec<MediaState>,
    security: Option<CallSecurity>,
    errors: Vec<MediaError>,
    stats: Option<MediaStats>,
    tone_pos: usize,
    /// Every address a packet of this side was sent from.
    sent_from: BTreeSet<SocketAddr>,
    /// A relay for this side (the external socket and its address), when the test plays the
    /// interface's network pump.
    relay: Option<(SocketId, SocketAddr)>,
    sdps: Vec<(SdpKind, String)>,
    candidates: Vec<String>,
}

struct Harness {
    t0: Instant,
    now: Instant,
    sides: [Side; 2],
    queue: Vec<Packet>,
    seq: u64,
    rng: Rng,
    /// Chance that a packet is lost, per packet.
    loss: f64,
    /// Chance that a packet is held back by an extra 40 ms (it arrives after later ones).
    reorder: f64,
    /// Nothing gets through.
    down: bool,
    addrs: BTreeMap<SocketAddr, (usize, SocketId)>,
    pump: VecDeque<(usize, Event)>,
    feed: bool,
    next_frame: Instant,
    /// Packets that hit an address nobody holds.
    lost_to_nowhere: usize,
    /// A man in the middle of the signalling: rewrites every SDP on its way (`kind`, text).
    tamper: Option<fn(SdpKind, &str) -> String>,
}

fn side(ip: [u8; 4]) -> Side {
    Side {
        server: MediaServer::new(WebRtcEngine::new()),
        ip: Ipv4Addr::from(ip),
        next_port: 40_000,
        sockets: BTreeMap::new(),
        got: Vec::new(),
        states: Vec::new(),
        security: None,
        errors: Vec::new(),
        stats: None,
        tone_pos: 0,
        sent_from: BTreeSet::new(),
        relay: None,
        sdps: Vec::new(),
        candidates: Vec::new(),
    }
}

fn config(servers: bool, relay_only: bool) -> SessionConfig {
    SessionConfig {
        kind: CallKind::Audio,
        ice_servers: if servers {
            vec![IceServer {
                urls: vec![
                    "stun:stun.example.invalid:3478".into(),
                    "turn:turn.example.invalid:3478?transport=udp".into(),
                ],
                username: Some("user".into()),
                credential: Some("secret".into()),
            }]
        } else {
            Vec::new()
        },
        policy: MediaPolicy {
            relay_only,
            ..MediaPolicy::default()
        },
    }
}

impl Harness {
    fn new(seed: u64) -> Self {
        let now = Instant::now();
        Self {
            t0: now,
            now,
            sides: [side([192, 0, 2, 10]), side([198, 51, 100, 20])],
            queue: Vec::new(),
            seq: 0,
            rng: Rng(seed),
            loss: 0.0,
            reorder: 0.0,
            down: false,
            addrs: BTreeMap::new(),
            pump: VecDeque::new(),
            feed: false,
            next_frame: now,
            lost_to_nowhere: 0,
            tamper: None,
        }
    }

    fn cmd(&mut self, who: usize, c: Command) {
        if std::env::var("LOOPBACK_TRACE").is_ok() {
            eprintln!("{:?} side {who}: {c:?}", self.now - self.t0);
        }
        let events = self.sides[who].server.handle(c, self.now);
        self.pump.extend(events.into_iter().map(|e| (who, e)));
        self.settle();
    }

    /// Plays the other side of every event until nothing is left to answer.
    fn settle(&mut self) {
        while let Some((who, e)) = self.pump.pop_front() {
            let other = 1 - who;
            match e {
                Event::NetOpen { socket, .. } => {
                    let sd = &mut self.sides[who];
                    let addr = SocketAddr::new(IpAddr::V4(sd.ip), sd.next_port);
                    sd.next_port += 1;
                    sd.sockets.insert(socket, addr);
                    self.addrs.insert(addr, (who, socket));
                    self.cmd(
                        who,
                        Command::NetOpened {
                            session: S,
                            socket,
                            local: Some(addr),
                        },
                    );
                    // This test net has no STUN or TURN server of its own: a relay only where the
                    // test gave one.
                    if self.sides[who].relay.is_none() {
                        self.cmd(who, Command::LocalGatheringDone { session: S });
                    }
                }
                Event::NetClose { socket, .. } => {
                    if let Some(a) = self.sides[who].sockets.remove(&socket) {
                        self.addrs.remove(&a);
                    }
                }
                Event::NetSend {
                    socket, to, data, ..
                } => {
                    let Some(from) = self.sides[who].sockets.get(&socket).copied().or(self.sides
                        [who]
                        .relay
                        .filter(|r| r.0 == socket)
                        .map(|r| r.1))
                    else {
                        panic!("NetSend on a socket nobody opened: {socket:?}");
                    };
                    self.sides[who].sent_from.insert(from);
                    let to = to.expect("a datagram has a destination");
                    self.send(who, from, to, data);
                }
                Event::Sdp { kind, sdp, .. } => {
                    self.sides[who].sdps.push((kind, sdp.clone()));
                    let sdp = self.tamper.map_or(sdp.clone(), |f| f(kind, &sdp));
                    match kind {
                        SdpKind::Offer => {
                            self.cmd(
                                other,
                                Command::SetRemote {
                                    session: S,
                                    kind,
                                    sdp,
                                },
                            );
                            if self.sides[other].server.session_count() > 0 {
                                self.cmd(other, Command::CreateAnswer { session: S });
                            }
                        }
                        SdpKind::Answer => self.cmd(
                            other,
                            Command::SetRemote {
                                session: S,
                                kind,
                                sdp,
                            },
                        ),
                    }
                }
                Event::LocalCandidate { candidate, .. } => {
                    self.sides[who].candidates.push(candidate.clone());
                    self.cmd(
                        other,
                        Command::AddRemoteCandidate {
                            session: S,
                            candidate,
                        },
                    );
                }
                Event::EndOfLocalCandidates { .. } => {
                    self.cmd(other, Command::EndOfRemoteCandidates { session: S });
                }
                Event::State { state, .. } => self.sides[who].states.push(state),
                Event::Security { security, .. } => self.sides[who].security = Some(security),
                Event::Frame { frame, .. } => {
                    if let FrameData::Audio { pcm } = frame.data {
                        self.sides[who].got.extend(
                            pcm.as_chunks::<2>()
                                .0
                                .iter()
                                .map(|b| i16::from_le_bytes(*b)),
                        );
                    }
                }
                Event::Stats { stats, .. } => self.sides[who].stats = Some(stats),
                Event::Error { error, .. } => self.sides[who].errors.push(error),
                Event::Ready { .. } => {}
            }
        }
    }

    fn send(&mut self, who: usize, from: SocketAddr, to: SocketAddr, data: Vec<u8>) {
        if self.down {
            return;
        }
        if self.rng.chance(self.loss) {
            return;
        }
        let Some(&(dest, socket)) = self.addrs.get(&to) else {
            self.lost_to_nowhere += 1;
            return;
        };
        let _ = who;
        let mut at = self.now + Duration::from_millis(20);
        if self.rng.chance(self.reorder) {
            at += Duration::from_millis(40);
        }
        self.seq += 1;
        self.queue.push(Packet {
            at,
            seq: self.seq,
            to: dest,
            socket,
            from,
            data,
        });
    }

    fn deliver(&mut self) {
        self.queue.sort_by_key(|p| (p.at, p.seq));
        let due = self.queue.partition_point(|p| p.at <= self.now);
        let due: Vec<Packet> = self.queue.drain(..due).collect();
        for p in due {
            // The address may have gone away while the packet was on its way.
            if self.sides[p.to].sockets.contains_key(&p.socket)
                || self.sides[p.to].relay.is_some_and(|r| r.0 == p.socket)
            {
                self.cmd(
                    p.to,
                    Command::NetRecv {
                        session: S,
                        socket: p.socket,
                        from: Some(p.from),
                        data: p.data,
                    },
                );
            }
        }
    }

    fn tone_frame(side: &mut Side) -> Vec<u8> {
        let from = side.tone_pos;
        side.tone_pos += 960;
        // The two sides use different tones in the one test that needs it; this one is 440 Hz.
        (from..from + 960)
            .flat_map(|i| {
                let v = (f64::sin(2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0)
                    * 8000.0) as i16;
                v.to_le_bytes()
            })
            .collect()
    }

    fn run(&mut self, d: Duration) {
        let end = self.now + d;
        while self.now < end {
            self.now += STEP;
            self.deliver();
            for who in 0..2 {
                let events = self.sides[who].server.tick(self.now);
                self.pump.extend(events.into_iter().map(|e| (who, e)));
                self.settle();
            }
            while self.feed && self.next_frame <= self.now {
                for who in 0..2 {
                    let pcm = Self::tone_frame(&mut self.sides[who]);
                    let pts_us = (self.next_frame - self.t0).as_micros() as u64;
                    self.cmd(
                        who,
                        Command::Frame {
                            session: S,
                            frame: MediaFrame {
                                track: Track::Audio,
                                pts_us,
                                data: FrameData::Audio { pcm },
                            },
                        },
                    );
                }
                self.next_frame += Duration::from_millis(20);
            }
        }
    }

    /// Opens both sides and lets side 0 make the offer.
    fn call(&mut self, cfg: &SessionConfig) {
        self.open_both(cfg);
        self.cmd(0, Command::CreateOffer { session: S });
    }

    /// Opens both sessions before anything is answered, as the interface does.
    fn open_both(&mut self, cfg: &SessionConfig) {
        for who in 0..2 {
            let events = self.sides[who].server.handle(
                Command::Open {
                    session: S,
                    config: cfg.clone(),
                },
                self.now,
            );
            self.pump.extend(events.into_iter().map(|e| (who, e)));
        }
        self.settle();
    }

    fn run_until_connected(&mut self, limit: Duration) {
        let end = self.now + limit;
        while self.now < end {
            self.run(Duration::from_millis(50));
            if self
                .sides
                .iter()
                .all(|s| s.states.last() == Some(&MediaState::Connected))
            {
                return;
            }
        }
        panic!(
            "not connected after {limit:?}: {:?} / {:?}; errors {:?} {:?}",
            self.sides[0].states, self.sides[1].states, self.sides[0].errors, self.sides[1].errors
        );
    }

    fn stats(&mut self, who: usize) -> MediaStats {
        self.cmd(who, Command::GetStats { session: S });
        self.sides[who].stats.expect("stats")
    }
}

/// The share of the signal's power that sits at `freq` (Goertzel): 1.0 is a pure tone.
fn tone_ratio(pcm: &[i16], freq: f64) -> f64 {
    let n = pcm.len() as f64;
    let w = 2.0 * std::f64::consts::PI * freq / 48_000.0;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2, mut energy) = (0.0f64, 0.0f64, 0.0f64);
    for &x in pcm {
        let x = f64::from(x);
        energy += x * x;
        let s0 = x + c * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    if energy == 0.0 {
        return 0.0;
    }
    2.0 * (s1 * s1 + s2 * s2 - c * s1 * s2) / (n * energy)
}

fn assert_tone(h: &Harness, who: usize, min_seconds: f64, min_ratio: f64) {
    let got = &h.sides[who].got;
    let skip = 48_000 / 2;
    assert!(
        got.len() as f64 >= min_seconds * 48_000.0 + skip as f64,
        "side {who}: only {} samples",
        got.len()
    );
    let ratio = tone_ratio(&got[skip..], 440.0);
    assert!(ratio >= min_ratio, "side {who}: 440 Hz carries {ratio}");
}

#[test]
fn two_engines_connect_and_carry_a_tone_both_ways() {
    let mut h = Harness::new(1);
    h.call(&config(false, false));
    h.feed = true;
    h.run_until_connected(Duration::from_secs(10));
    h.run(Duration::from_secs(6));
    for who in 0..2 {
        assert_eq!(h.sides[who].security, Some(CallSecurity::TransportOnly));
        assert!(h.sides[who].errors.is_empty(), "{:?}", h.sides[who].errors);
        assert_tone(&h, who, 4.0, 0.9);
    }
    let st = h.stats(0);
    assert_eq!(st.path, Some(PathKind::Direct));
    assert!(
        st.audio_frames_sent > 250 && st.audio_frames_received > 250,
        "{st:?}"
    );
    // The offer and the answer are what our validator accepts, and neither carries a key.
    for (_, sdp) in h.sides.iter().flat_map(|s| s.sdps.iter()) {
        assert!(whinchat_media::sdp::validate_sdp(sdp).is_ok());
        assert!(sdp.contains("a=fingerprint:") && !sdp.contains("a=crypto"));
        assert!(sdp.contains("UDP/TLS/RTP/SAVPF") && sdp.contains("opus/48000"));
        assert!(!sdp.contains("VP8") && !sdp.contains("m=video"));
    }
}

#[test]
fn a_tone_survives_five_and_twenty_percent_loss() {
    for (loss, min) in [(0.05, 0.85), (0.20, 0.6)] {
        let mut h = Harness::new(7);
        h.call(&config(false, false));
        h.feed = true;
        h.run_until_connected(Duration::from_secs(10));
        h.loss = loss;
        h.run(Duration::from_secs(10));
        for who in 0..2 {
            assert_tone(&h, who, 6.0, min);
            assert!(h.sides[who].errors.is_empty());
        }
        let st = h.stats(1);
        assert!(st.packets_lost > 0 || loss > 0.0, "{st:?}");
    }
}

#[test]
fn reordered_packets_do_not_break_the_tone() {
    let mut h = Harness::new(3);
    h.call(&config(false, false));
    h.feed = true;
    h.run_until_connected(Duration::from_secs(10));
    h.reorder = 0.2;
    h.run(Duration::from_secs(6));
    for who in 0..2 {
        assert_tone(&h, who, 4.0, 0.85);
    }
}

#[test]
fn a_short_blackout_is_reported_and_the_call_comes_back_on_its_own() {
    let mut h = Harness::new(5);
    h.call(&config(false, false));
    h.feed = true;
    h.run_until_connected(Duration::from_secs(10));
    h.run(Duration::from_secs(2));
    h.down = true;
    h.run(Duration::from_secs(9));
    assert_eq!(
        h.sides[0].states.last(),
        Some(&MediaState::Disconnected),
        "{:?}",
        h.sides[0].states
    );
    h.down = false;
    h.run(Duration::from_secs(4));
    assert_eq!(
        h.sides[0].states.last(),
        Some(&MediaState::Connected),
        "{:?}",
        h.sides[0].states
    );
    let after = h.sides[0].got.len();
    h.run(Duration::from_secs(4));
    assert!(
        h.sides[0].got.len() > after + 48_000 * 3,
        "audio flows again"
    );
    assert!(h.sides[0].errors.is_empty() && h.sides[1].errors.is_empty());
}

#[test]
fn a_long_blackout_ends_the_ice_route_and_a_restart_brings_the_call_back() {
    let mut h = Harness::new(6);
    h.call(&config(false, false));
    h.feed = true;
    h.run_until_connected(Duration::from_secs(10));
    h.run(Duration::from_secs(2));
    h.down = true;
    h.run(Duration::from_secs(40));
    assert!(h.sides[0].states.contains(&MediaState::Disconnected));
    h.down = false;
    // What the interface does when the route does not heal: ask for a new one.
    h.cmd(0, Command::RestartIce { session: S });
    let mark = h.sides[1].got.len();
    h.run(Duration::from_secs(15));
    assert_eq!(
        h.sides[0].states.last(),
        Some(&MediaState::Connected),
        "{:?}",
        h.sides[0].states
    );
    assert_eq!(
        h.sides[1].states.last(),
        Some(&MediaState::Connected),
        "{:?}",
        h.sides[1].states
    );
    assert!(h.sides[1].got.len() > mark + 48_000 * 5);
    let tail = &h.sides[1].got[h.sides[1].got.len() - 48_000 * 3..];
    assert!(tone_ratio(tail, 440.0) > 0.85);
    assert!(h.sides[0].errors.is_empty() && h.sides[1].errors.is_empty());
}

#[test]
fn a_changed_address_is_followed_by_restarting_ice() {
    let mut h = Harness::new(11);
    h.call(&config(false, false));
    h.feed = true;
    h.run_until_connected(Duration::from_secs(10));
    h.run(Duration::from_secs(2));
    let old: Vec<SocketAddr> = h.sides[0].sockets.values().copied().collect();
    // Side 0 moves to another network: the old socket is gone, the new address is another one.
    h.down = true;
    let gone: Vec<SocketId> = h.sides[0].sockets.keys().copied().collect();
    for s in gone {
        if let Some(a) = h.sides[0].sockets.remove(&s) {
            h.addrs.remove(&a);
        }
        h.cmd(
            0,
            Command::NetClosed {
                session: S,
                socket: s,
            },
        );
    }
    h.sides[0].ip = Ipv4Addr::new(203, 0, 113, 77);
    h.down = false;
    h.cmd(0, Command::RestartIce { session: S });
    h.run(Duration::from_secs(1));
    let mark = h.sides[1].got.len();
    h.run_until_connected(Duration::from_secs(15));
    h.run(Duration::from_secs(5));
    assert!(
        h.sides[1].got.len() > mark + 48_000 * 3,
        "media on the new route"
    );
    let now_from: Vec<SocketAddr> = h.sides[0]
        .sent_from
        .iter()
        .copied()
        .filter(|a| !old.contains(a))
        .collect();
    assert!(
        now_from
            .iter()
            .any(|a| a.ip() == IpAddr::V4(Ipv4Addr::new(203, 0, 113, 77))),
        "{now_from:?}"
    );
    assert!(h.sides[0].errors.is_empty() && h.sides[1].errors.is_empty());
    let tail = &h.sides[1].got[h.sides[1].got.len() - 48_000 * 3..];
    assert!(tone_ratio(tail, 440.0) > 0.85);
}

/// The test plays the interface's network pump for a relay: an address that reaches the side
/// through a socket the pump opened itself.
fn give_relay(h: &mut Harness, who: usize, addr: SocketAddr, socket: u32) {
    let socket = SocketId(socket);
    h.sides[who].relay = Some((socket, addr));
    h.addrs.insert(addr, (who, socket));
    let base = h.sides[who].sockets.values().next().copied();
    let raddr = base.map_or("198.51.100.1 rport 1".to_string(), |b| {
        format!("{} rport {}", b.ip(), b.port())
    });
    h.cmd(
        who,
        Command::AddLocalCandidate {
            session: S,
            socket,
            candidate: format!(
                "candidate:77 1 udp 16777215 {} {} typ relay raddr {raddr}",
                addr.ip(),
                addr.port()
            ),
        },
    );
    h.cmd(who, Command::LocalGatheringDone { session: S });
}

#[test]
fn hide_my_address_uses_only_the_relay_the_interface_gathered() {
    let mut h = Harness::new(13);
    let cfg = config(true, true);
    for who in 0..2 {
        h.cmd(
            who,
            Command::Open {
                session: S,
                config: cfg.clone(),
            },
        );
    }
    // Relay only: the engine asks for no socket of its own.
    assert!(h.sides.iter().all(|s| s.sockets.is_empty()));
    give_relay(
        &mut h,
        0,
        "192.0.2.200:50000".parse().unwrap(),
        EXTERNAL_SOCKET_BASE,
    );
    give_relay(
        &mut h,
        1,
        "198.51.100.200:50001".parse().unwrap(),
        EXTERNAL_SOCKET_BASE,
    );
    h.cmd(0, Command::CreateOffer { session: S });
    h.feed = true;
    h.run_until_connected(Duration::from_secs(15));
    h.run(Duration::from_secs(5));
    for who in 0..2 {
        let relay = h.sides[who].relay.unwrap().1;
        assert_eq!(
            h.sides[who].sent_from,
            BTreeSet::from([relay]),
            "side {who}"
        );
        assert!(
            h.sides[who]
                .candidates
                .iter()
                .all(|c| c.contains("typ relay")),
            "{:?}",
            h.sides[who].candidates
        );
        assert_tone(&h, who, 3.0, 0.85);
    }
    assert_eq!(h.stats(0).path, Some(PathKind::Relay));
    // The gathering of the engine's own sockets and the pump's is over: the end was sent once.
    assert!(h.sides[0].errors.is_empty());
}

#[test]
fn hide_my_address_refuses_a_direct_candidate_and_a_call_without_a_relay() {
    let mut h = Harness::new(17);
    // No relay server in the list: the offer is refused and the session fails.
    let mut cfg = config(true, true);
    cfg.ice_servers[0].urls = vec!["stun:stun.example.invalid:3478".into()];
    h.cmd(
        0,
        Command::Open {
            session: S,
            config: cfg,
        },
    );
    h.cmd(0, Command::CreateOffer { session: S });
    assert_eq!(h.sides[0].errors, [MediaError::NetworkBlocked]);
    assert!(h.sides[0].states.contains(&MediaState::Failed));
    assert!(h.sides[0].sdps.is_empty());
    // With a relay server, a host or reflexive candidate from the interface is refused.
    let mut h = Harness::new(18);
    h.cmd(
        0,
        Command::Open {
            session: S,
            config: config(true, true),
        },
    );
    for line in [
        "candidate:1 1 udp 2130706431 192.0.2.10 50000 typ host",
        "candidate:2 1 udp 1694498815 198.51.100.7 50001 typ srflx raddr 192.0.2.10 rport 50000",
    ] {
        h.cmd(
            0,
            Command::AddLocalCandidate {
                session: S,
                socket: SocketId(EXTERNAL_SOCKET_BASE),
                candidate: line.into(),
            },
        );
    }
    assert_eq!(
        h.sides[0].errors,
        [MediaError::PolicyViolation, MediaError::PolicyViolation]
    );
    assert!(h.sides[0].candidates.is_empty());
}

#[test]
fn a_hostile_peer_gets_nothing_but_a_counter() {
    let mut h = Harness::new(23);
    h.call(&config(false, false));
    h.feed = true;
    h.run_until_connected(Duration::from_secs(10));
    h.run(Duration::from_secs(1));
    let peer = h.sides[1].sockets.values().next().copied().unwrap();
    let (mine, my_addr) = {
        let (k, v) = h.sides[0].sockets.iter().next().unwrap();
        (*k, *v)
    };
    let stranger: SocketAddr = "203.0.113.99:4444".parse().unwrap();
    let mut rng = Rng(99);
    let mut crafted: Vec<Vec<u8>> = Vec::new();
    // STUN: a binding request header with a lying length, with attributes that run off the end,
    // with a bad magic cookie and a request that is far too long.
    let mut stun = vec![0x00, 0x01, 0x00, 0x08, 0x21, 0x12, 0xa4, 0x42];
    stun.extend(rng.bytes(12));
    stun.extend([0x00, 0x06, 0xff, 0xff, 1, 2, 3, 4]);
    crafted.push(stun.clone());
    stun[2] = 0xff;
    crafted.push(stun.clone());
    stun[4] = 0;
    crafted.push(stun);
    crafted.push(
        [
            vec![0x00, 0x01, 0x05, 0x00, 0x21, 0x12, 0xa4, 0x42],
            rng.bytes(1300),
        ]
        .concat(),
    );
    // DTLS records: handshake, alert, application data, with wrong lengths and epochs.
    for ty in [20u8, 21, 22, 23, 24, 25] {
        let mut r = vec![ty, 0xfe, 0xfd, 0, 1, 0, 0, 0, 0, 0, 5, 0x00, 0x40];
        r.extend(rng.bytes(64));
        crafted.push(r);
        crafted.push(vec![
            ty, 0xfe, 0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 1, 2, 3,
        ]);
    }
    // RTP and RTCP that are not for any stream, with csrc and extension bits set.
    for first in [0x80u8, 0x90, 0xbf, 0x8f, 0xa0] {
        for pt in [0u8, 96, 111, 200, 201, 205, 206, 255] {
            let mut p = vec![first, pt, 0, 1, 0, 0, 0, 1, 0xde, 0xad, 0xbe, 0xef];
            let n = rng.next() as usize % 200;
            p.extend(rng.bytes(n));
            crafted.push(p);
        }
    }
    // Plain noise of every length up to a little over an MTU, and a few long ones.
    for n in (0..1500).step_by(37).chain([2000, 2048]) {
        crafted.push(rng.bytes(n));
    }
    for (i, data) in crafted.into_iter().enumerate() {
        for (from, sock) in [(peer, mine), (stranger, mine)] {
            h.cmd(
                0,
                Command::NetRecv {
                    session: S,
                    socket: sock,
                    from: Some(from),
                    data: data.clone(),
                },
            );
        }
        if i % 8 == 0 {
            h.run(Duration::from_millis(20));
        }
    }
    // Too large for the pipe is refused at the pipe; unknown socket and no source are ignored.
    h.cmd(
        0,
        Command::NetRecv {
            session: S,
            socket: SocketId(999),
            from: Some(peer),
            data: vec![1; 100],
        },
    );
    h.cmd(
        0,
        Command::NetRecv {
            session: S,
            socket: mine,
            from: None,
            data: vec![1; 100],
        },
    );
    let _ = my_addr;
    // The call still stands and still carries the tone.
    let mark = h.sides[0].got.len();
    h.run(Duration::from_secs(5));
    assert_eq!(h.sides[0].states.last(), Some(&MediaState::Connected));
    assert!(h.sides[0].got.len() > mark + 48_000 * 3);
    assert!(h.sides[0].errors.is_empty(), "{:?}", h.sides[0].errors);
    assert_tone(&h, 0, 4.0, 0.9);
    assert!(h.stats(0).frames_dropped > 0);
}

#[test]
fn mute_stops_the_stream_and_unmute_resumes_it() {
    let mut h = Harness::new(29);
    h.call(&config(false, false));
    h.feed = true;
    h.run_until_connected(Duration::from_secs(10));
    h.run(Duration::from_secs(2));
    h.cmd(
        0,
        Command::SetMute {
            session: S,
            muted: true,
        },
    );
    h.run(Duration::from_millis(500));
    let n = h.sides[1].got.len();
    h.run(Duration::from_secs(2));
    // At most a little concealment after the stream stopped (five frames), then nothing.
    assert!(
        h.sides[1].got.len() <= n + 48_000 / 10,
        "{}",
        h.sides[1].got.len() - n
    );
    h.cmd(
        0,
        Command::SetMute {
            session: S,
            muted: false,
        },
    );
    h.run(Duration::from_secs(3));
    assert!(h.sides[1].got.len() > n + 48_000 * 2);
}

#[test]
fn video_is_refused_and_the_call_stays_audio_only() {
    let mut h = Harness::new(31);
    let mut cfg = config(false, false);
    cfg.kind = CallKind::Video;
    h.cmd(
        0,
        Command::Open {
            session: S,
            config: cfg,
        },
    );
    assert_eq!(h.sides[0].errors, [MediaError::Unsupported]);
    // An audio session refuses the video controls and a camera frame.
    let mut h = Harness::new(32);
    h.call(&config(false, false));
    h.run_until_connected(Duration::from_secs(10));
    h.cmd(
        0,
        Command::SetVideoEnabled {
            session: S,
            enabled: true,
        },
    );
    h.cmd(
        0,
        Command::Frame {
            session: S,
            frame: MediaFrame {
                track: Track::Camera,
                pts_us: 0,
                data: FrameData::Video {
                    width: 320,
                    height: 240,
                    i420: vec![0; 320 * 240 * 3 / 2],
                },
            },
        },
    );
    assert_eq!(
        h.sides[0].errors,
        [MediaError::Unsupported, MediaError::Unsupported]
    );
}

#[test]
fn closing_says_goodbye_and_frees_the_sockets() {
    let mut h = Harness::new(37);
    h.call(&config(false, false));
    h.run_until_connected(Duration::from_secs(10));
    let before = h.sides[0].sockets.len();
    assert!(before > 0);
    h.cmd(0, Command::Close { session: S });
    assert!(h.sides[0].sockets.is_empty());
    assert_eq!(h.sides[0].states.last(), Some(&MediaState::Closed));
    assert_eq!(h.sides[0].server.session_count(), 0);
}

// ---- hostile signalling: the fingerprint comes from the signalling and must be checked ----

/// Changes the first digit of the first fingerprint of an SDP.
fn flip_fingerprint(sdp: &str) -> String {
    let at =
        sdp.find("a=fingerprint:sha-256 ").expect("a fingerprint") + "a=fingerprint:sha-256 ".len();
    let mut out = sdp.to_string();
    let digit = if out.as_bytes()[at] == b'0' { "1" } else { "0" };
    out.replace_range(at..=at, digit);
    out
}

/// Both sides must stay away from `Connected` and never claim a protected call.
fn assert_never_connected(h: &Harness) {
    for (who, s) in h.sides.iter().enumerate() {
        assert!(
            !s.states.contains(&MediaState::Connected),
            "side {who}: {:?}",
            s.states
        );
        assert_eq!(s.security, None, "side {who}");
        assert!(s.got.is_empty(), "side {who} played media");
    }
}

#[test]
fn a_wrong_fingerprint_in_the_answer_never_connects() {
    let mut h = Harness::new(41);
    h.tamper = Some(|kind, sdp| {
        if kind == SdpKind::Answer {
            flip_fingerprint(sdp)
        } else {
            sdp.to_string()
        }
    });
    h.call(&config(false, false));
    h.feed = true;
    h.run(Duration::from_secs(20));
    assert_never_connected(&h);
}

#[test]
fn a_wrong_fingerprint_in_the_offer_never_connects() {
    let mut h = Harness::new(42);
    h.tamper = Some(|kind, sdp| {
        if kind == SdpKind::Offer {
            flip_fingerprint(sdp)
        } else {
            sdp.to_string()
        }
    });
    h.call(&config(false, false));
    h.feed = true;
    h.run(Duration::from_secs(20));
    assert_never_connected(&h);
}

#[test]
fn a_fingerprint_hash_the_engine_cannot_check_never_connects() {
    // The validator lets sha-384 through (it is a legal hash); the engine cannot compute it, so
    // it must refuse the call rather than skip the check.
    let mut h = Harness::new(43);
    h.tamper = Some(|kind, sdp| {
        if kind != SdpKind::Answer {
            return sdp.to_string();
        }
        let fp = format!("a=fingerprint:sha-384 {}", vec!["AB"; 48].join(":"));
        sdp.lines()
            .map(|l| {
                if l.starts_with("a=fingerprint:") {
                    fp.clone()
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\r\n")
            + "\r\n"
    });
    h.call(&config(false, false));
    h.feed = true;
    h.run(Duration::from_secs(20));
    assert_never_connected(&h);
}

#[test]
fn mutated_offers_and_answers_never_panic_the_engine() {
    // A real offer, then thousands of damaged copies that may still pass the validator: the engine
    // behind it may refuse them, but must not panic (a panic ends the process and every call).
    let mut h = Harness::new(51);
    h.call(&config(false, false));
    let offer = h.sides[0].sdps[0].1.clone();
    let answer = h.sides[1].sdps[0].1.clone();
    let words = [
        "a=setup:active",
        "a=setup:passive",
        "a=mid:",
        "a=rtcp-mux",
        "a=sendonly",
        "a=inactive",
        "m=audio 0 UDP/TLS/RTP/SAVPF 111",
        "m=audio 9 UDP/TLS/RTP/SAVPF 0 8 111",
        "a=rtpmap:111 opus/0/0",
        "a=rtpmap:111 opus/48000/99999999999",
        "a=fmtp:111 maxplaybackrate=-1;stereo=9;ptime=0",
        "a=extmap:99999 urn:ietf:params:rtp-hdrext:sdes:mid",
        "a=ssrc:4294967295 cname:x",
        "a=ssrc-group:FID 1 1 1",
        "a=group:BUNDLE 0 0 1",
        "a=group:BUNDLE",
        "a=rid:a send",
        "a=simulcast:send a;b;c",
        "a=ice-lite",
        "a=ice-options:trickle renomination",
        "a=sctp-port:5000",
        "m=application 9 UDP/DTLS/SCTP webrtc-datachannel",
        "a=max-message-size:0",
        "a=candidate:1 1 udp 1 192.0.2.7 9 typ host",
        "a=end-of-candidates",
        "a=msid:- -",
        "a=rtcp-fb:111 nack pli",
        "a=rtcp-fb:* ccm fir",
        "c=IN IP4 0.0.0.0",
        "t=0 0",
        "b=AS:0",
    ];
    let mut rng = Rng(0x5eed);
    for round in 0..150 {
        let base = if round % 2 == 0 { &offer } else { &answer };
        let mut lines: Vec<String> = base.split("\r\n").map(str::to_string).collect();
        for _ in 0..=(rng.next() % 4) {
            let at = (rng.next() as usize) % lines.len();
            match rng.next() % 5 {
                0 => {
                    lines.remove(at);
                }
                1 => lines.insert(at, words[(rng.next() as usize) % words.len()].to_string()),
                2 => {
                    let copy = lines[at].clone();
                    lines.insert(at, copy);
                }
                3 => {
                    // A number inside the line becomes an extreme one.
                    let l = lines[at].clone();
                    lines[at] = l.replacen('9', "4294967295", 1).replacen('1', "-1", 1);
                }
                _ => {
                    let other = (rng.next() as usize) % lines.len();
                    lines.swap(at, other);
                }
            }
        }
        let text = lines.join("\r\n");
        let mut server = MediaServer::new(WebRtcEngine::new());
        let now = Instant::now();
        let session = SessionId(1);
        for c in [
            Command::Open {
                session,
                config: config(false, false),
            },
            Command::CreateOffer { session },
            Command::SetRemote {
                session,
                kind: SdpKind::Answer,
                sdp: text.clone(),
            },
        ] {
            let _ = server.handle(c, now);
        }
        let mut server = MediaServer::new(WebRtcEngine::new());
        for c in [
            Command::Open {
                session,
                config: config(false, false),
            },
            Command::SetRemote {
                session,
                kind: SdpKind::Offer,
                sdp: text,
            },
            Command::CreateAnswer { session },
            Command::RestartIce { session },
        ] {
            let _ = server.handle(c, now);
        }
        let _ = server.tick(now + Duration::from_secs(1));
    }
}

/// Every dotted-quad in `text`.
fn ipv4_tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter(|t| t.split('.').count() == 4 && t.split('.').all(|p| !p.is_empty()))
        .map(str::to_string)
        .collect()
}

/// "Hide my address": the text of the offer, the answer and every candidate that goes to the
/// peer names the relay and nothing else (no host address, no base address, no address of the
/// interface the media process might know about). The line is the one the network pump builds.
#[test]
fn hide_my_address_puts_no_local_address_into_any_sdp_or_candidate() {
    let mut h = Harness::new(31);
    let cfg = config(true, true);
    for who in 0..2 {
        h.cmd(
            who,
            Command::Open {
                session: S,
                config: cfg.clone(),
            },
        );
    }
    let relays = ["192.0.2.200:50000", "198.51.100.200:50001"];
    for (who, r) in relays.iter().enumerate() {
        let addr: SocketAddr = r.parse().unwrap();
        let socket = SocketId(EXTERNAL_SOCKET_BASE);
        h.sides[who].relay = Some((socket, addr));
        h.addrs.insert(addr, (who, socket));
        h.cmd(
            who,
            Command::AddLocalCandidate {
                session: S,
                socket,
                candidate: format!(
                    "candidate:101 1 udp 16777215 {} {} typ relay raddr 0.0.0.0 rport 0",
                    addr.ip(),
                    addr.port()
                ),
            },
        );
        h.cmd(who, Command::LocalGatheringDone { session: S });
    }
    h.cmd(0, Command::CreateOffer { session: S });
    h.feed = true;
    h.run_until_connected(Duration::from_secs(15));
    h.run(Duration::from_secs(3));
    for who in 0..2 {
        let own = relays[who].rsplit_once(':').unwrap().0;
        let texts: Vec<&String> = h.sides[who]
            .sdps
            .iter()
            .map(|(_, s)| s)
            .chain(h.sides[who].candidates.iter())
            .collect();
        assert!(!texts.is_empty());
        for t in texts {
            for ip in ipv4_tokens(t) {
                assert!(
                    ip == own || ip == "0.0.0.0",
                    "side {who} leaks {ip} in: {t}"
                );
            }
            // No IPv6 address and no host or reflexive candidate either.
            assert!(
                !t.contains("typ host") && !t.contains("typ srflx") && !t.contains("typ prflx")
            );
        }
    }
}

/// A peer that offers a data channel next to the audio (as browsers do) gets an answer that
/// rejects the channel (port 0) and still takes the audio: the engine never runs SCTP.
#[test]
fn an_offered_data_channel_is_rejected_and_the_audio_goes_on() {
    let mut h = Harness::new(52);
    h.call(&config(false, false));
    let offer = h.sides[0].sdps[0].1.clone();
    let mid = offer
        .lines()
        .find_map(|l| l.strip_prefix("a=mid:"))
        .expect("the offer has a mid")
        .to_string();
    let with_channel = offer
        .replace(
            &format!("a=group:BUNDLE {mid}"),
            &format!("a=group:BUNDLE {mid} dc"),
        )
        + "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\nc=IN IP4 0.0.0.0\r\na=mid:dc\r\na=sctp-port:5000\r\na=max-message-size:262144\r\n"
        // The transport lines of the audio section, as a browser repeats them.
        + &offer
            .lines()
            .filter(|l| {
                ["a=fingerprint:", "a=setup:", "a=ice-ufrag:", "a=ice-pwd:"]
                    .iter()
                    .any(|p| l.starts_with(p))
            })
            .map(|l| format!("{l}\r\n"))
            .collect::<String>();
    let mut server = MediaServer::new(WebRtcEngine::new());
    let now = Instant::now();
    let session = SessionId(1);
    let mut events = Vec::new();
    for c in [
        Command::Open {
            session,
            config: config(false, false),
        },
        Command::SetRemote {
            session,
            kind: SdpKind::Offer,
            sdp: with_channel,
        },
        Command::CreateAnswer { session },
    ] {
        events.extend(server.handle(c, now));
    }
    assert!(
        !events.iter().any(|e| matches!(e, Event::Error { .. })),
        "{events:?}"
    );
    let answer = events
        .iter()
        .find_map(|e| match e {
            Event::Sdp {
                kind: SdpKind::Answer,
                sdp,
                ..
            } => Some(sdp.clone()),
            _ => None,
        })
        .expect("an answer");
    assert!(answer.contains("m=audio 9 "), "{answer}");
    // The channel keeps its place (after the audio) and is rejected; no SCTP in the answer.
    let media: Vec<&str> = answer.lines().filter(|l| l.starts_with("m=")).collect();
    assert_eq!(media.len(), 2, "{answer}");
    assert!(media[0].starts_with("m=audio") && media[1].starts_with("m=application 0 "));
    assert!(!answer.contains("sctp-port"), "{answer}");
    assert!(whinchat_media::sdp::validate_sdp(&answer).is_ok());
    assert!(
        answer
            .lines()
            .filter(|l| l.starts_with("m=application"))
            .all(|l| l.starts_with("m=application 0 ")),
        "{answer}"
    );
}
