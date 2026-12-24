//! The real engine: str0m (sans-I/O WebRTC) behind the [`MediaEngine`] trait, with Opus audio.
//!
//! It owns no socket, no thread and no clock. ICE, DTLS-SRTP and RTP run inside str0m; every
//! datagram leaves as `Event::NetSend` on the socket the interface holds for the address the
//! packet is sent *from*, and arrives as `NetRecv` on the socket it was received on (the interface
//! answers each `NetOpen` and may add candidates it gathered itself, such as a TURN relay, with
//! `AddLocalCandidate`). What reaches the engine passed `crate::sdp` and `Command::validate`
//! first; this module does not trust the engine's own output either: a datagram to a forbidden
//! address is dropped here as well, and a peer's packets that str0m refuses are counted and
//! forgotten.
//!
//! Audio is Opus (`crate::audio`). A video session (`CallKind::Video`) adds one VP8 video section
//! (`crate::video`, `docs/video-codec.md`): the camera, or the screen while it is shared, go out on
//! it; the peer's pictures come back decoded. The bandwidth estimate (TWCC) sets the video rate
//! after audio's share, so video drops first; keyframe requests go both ways (PLI, FIR). Video
//! cannot be added to an audio session (no renegotiation here): such a session refuses it with
//! [`MediaError::Unsupported`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use str0m::bwe::{Bitrate, BweKind};
use str0m::change::{SdpOffer, SdpPendingOffer};
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, KeyframeRequestKind, MediaKind, MediaTime, Mid};
use str0m::net::{DatagramRecv, Protocol, Receive};
use str0m::{Candidate as RtcCandidate, CandidateKind, Event as RtcEvent, IceConnectionState};
use str0m::{Input as RtcInput, Output, Rtc};
use whinchat_protocol::{CallKind, CallSecurity};

use crate::audio::{Receiver, Sender};
use crate::engine::{Input, MediaEngine, NetInput};
use crate::proto::{
    EXTERNAL_SOCKET_BASE, Event, FrameData, MAX_NET_BYTES, MediaError, MediaFrame, MediaState,
    MediaStats, PathKind, SdpKind, SessionConfig, SessionId, SocketId, Track,
};
use crate::proto::{NetFailure, NetTransport};
use crate::sdp::{Candidate, CandidateType, address_is_allowed};
use crate::video::{Received, VideoReceiver, VideoSender};

/// The most remote candidates one session takes (one SDP carries at most 64 of them).
const MAX_REMOTE_CANDIDATES: usize = 128;
/// The most local candidates the interface may add to one session.
const MAX_EXTERNAL_CANDIDATES: usize = 32;
/// A datagram longer than this is not WebRTC (an MTU is about 1200 to 1500 bytes).
const MAX_DATAGRAM: usize = 2048;
/// How many unanswered checks make a route count as lost.
const STUN_RETRANSMITS: usize = 5;
/// Without a single datagram for this long the route counts as lost, well before ICE's own
/// verdict (checks keep coming from a live peer even when nobody talks).
const SILENCE: Duration = Duration::from_secs(8);
/// How often str0m reports its statistics.
const STATS_EVERY: Duration = Duration::from_secs(1);
/// The least time between two keyframe requests of ours.
const PLI_EVERY: Duration = Duration::from_millis(300);

/// What a socket of the interface stands for.
#[derive(Clone, Copy, Debug)]
struct Sock {
    /// The address packets sent from, and received at, this socket belong to: the local address
    /// of a host socket, the relayed address of a TURN allocation.
    at: Option<SocketAddr>,
    /// Chosen by the interface (`AddLocalCandidate`), not requested by the engine.
    external: bool,
}

struct Sess {
    rtc: Rtc,
    config: SessionConfig,
    state: MediaState,
    mid: Option<Mid>,
    pending: Option<SdpPendingOffer>,
    remote_offer: Option<SdpOffer>,
    negotiated: bool,
    /// Our own `msid` ids for the ones of the offer ([`own_msids`]).
    msids: BTreeMap<String, String>,
    sockets: BTreeMap<SocketId, Sock>,
    by_source: BTreeMap<SocketAddr, SocketId>,
    /// The candidates of the sockets, to take back when a socket goes.
    candidates: Vec<(SocketId, RtcCandidate)>,
    relay_addrs: BTreeSet<SocketAddr>,
    next_socket: u32,
    host_pending: usize,
    pump_done: bool,
    end_sent: bool,
    /// The trickled candidates of the peer since its ICE credentials last changed.
    remote_count: usize,
    /// The peer's ICE credentials of the last SDP accepted ([`ice_creds`]).
    remote_ice: Option<String>,
    external_count: usize,
    muted: bool,
    ice_up: bool,
    dtls_up: bool,
    dead: bool,
    timeout: Option<Instant>,
    last_rx: Instant,
    silent: bool,
    sender: Sender,
    receiver: Receiver,
    /// The session carries video (a video call the policy allows).
    video: bool,
    video_mid: Option<Mid>,
    /// The camera may be sent (`SetVideoEnabled`); the screen does not ask it.
    video_on: bool,
    /// When the last screen picture came: while it is recent the screen has the track.
    last_screen: Option<Instant>,
    last_pli: Option<Instant>,
    /// The capture time of the last picture sent.
    video_pts: u64,
    vsender: VideoSender,
    vreceiver: VideoReceiver,
    stats: MediaStats,
    rtt: Option<Duration>,
    selected: Option<SocketAddr>,
    ingress_loss: Option<f32>,
}

impl Sess {
    fn has_server(&self) -> bool {
        self.config.ice_servers.iter().any(|s| !s.urls.is_empty())
    }

    fn has_relay_server(&self) -> bool {
        self.config
            .ice_servers
            .iter()
            .flat_map(|s| &s.urls)
            .any(|u| u.starts_with("turn"))
    }

    fn media_up(&self) -> bool {
        self.ice_up && self.dtls_up
    }
}

/// What [`WebRtcEngine::video_setting`] reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoSetting {
    pub budget_bps: u32,
    /// Rate, width, height.
    pub encoder: Option<(u32, u32, u32)>,
    pub keyframes: u64,
    pub waiting_for_keyframe: bool,
}

/// The engine.
pub struct WebRtcEngine {
    sessions: BTreeMap<SessionId, Sess>,
    out: VecDeque<Event>,
}

impl Default for WebRtcEngine {
    fn default() -> Self {
        Self::new()
    }
}

fn candidate_line(c: &RtcCandidate) -> String {
    c.to_sdp_string()
}

/// The SDP without the library name and version that str0m writes into the `o=` line.
fn anonymous(sdp: &str) -> String {
    sdp.split("\r\n")
        .map(
            |l| match l.strip_prefix("o=").and_then(|r| r.split_once(' ')) {
                Some((_, rest)) => format!("o=- {rest}"),
                None => l.to_string(),
            },
        )
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// A new `msid` id: 32 hex digits.
fn random_id() -> String {
    let mut b = [0u8; 16];
    // Without the system's randomness the zeros still differ from a browser's ids.
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The answer of the engine names its own streams and tracks with the offer's ids (str0m takes
/// the remote `msid` of a line for the local media of that line). A browser then takes what we send
/// for one of its own streams and does not play it (Element Web: "ignoring stream because we
/// already have a feed for it"). Every id is replaced by one of our own, the same in every answer of
/// the session (`ids`); the "no stream" id `-` stays.
fn own_msids(sdp: &str, ids: &mut BTreeMap<String, String>) -> String {
    let mut own = |id: &str| -> String {
        if id == "-" {
            return id.to_string();
        }
        ids.entry(id.to_string()).or_insert_with(random_id).clone()
    };
    let mut map = |prefix: &str, rest: &str| -> String {
        let named: Vec<String> = rest.split_whitespace().map(&mut own).collect();
        format!("{prefix}{}", named.join(" "))
    };
    sdp.split("\r\n")
        .map(|l| {
            if let Some(r) = l.strip_prefix("a=msid-semantic:") {
                match r.trim_start().strip_prefix("WMS") {
                    Some(ids) => map("a=msid-semantic: WMS ", ids),
                    None => l.to_string(),
                }
            } else if let Some(r) = l.strip_prefix("a=msid:") {
                map("a=msid:", r)
            } else if let Some((ssrc, r)) = l
                .strip_prefix("a=ssrc:")
                .and_then(|r| r.split_once(" msid:"))
            {
                map(&format!("a=ssrc:{ssrc} msid:"), r)
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

fn rtc_error(_: str0m::RtcError) -> MediaError {
    MediaError::Engine
}

/// The ICE credentials of an SDP (its first `a=ice-ufrag` and `a=ice-pwd`), which str0m compares
/// to see an ICE restart.
fn ice_creds(sdp: &str) -> Option<String> {
    let at = |p: &str| sdp.lines().find_map(|l| l.trim_end().strip_prefix(p));
    Some(format!("{}:{}", at("a=ice-ufrag:")?, at("a=ice-pwd:")?))
}

/// After an SDP of the peer was accepted: str0m drops the peer's candidates when its credentials
/// changed (an ICE restart), so the count of trickled ones starts again.
fn note_remote_ice(s: &mut Sess, sdp: &str) {
    let creds = ice_creds(sdp);
    if s.remote_ice.is_some() && creds != s.remote_ice {
        s.remote_count = 0;
    }
    s.remote_ice = creds;
}

/// The `raddr` and `rport` of a candidate line.
fn related(line: &str) -> Option<SocketAddr> {
    let f: Vec<&str> = line.split(' ').collect();
    let at = |name: &str| f.iter().position(|w| *w == name).and_then(|i| f.get(i + 1));
    let addr: IpAddr = at("raddr")?.parse().ok()?;
    let port: u16 = at("rport")?.parse().ok()?;
    (port != 0).then_some(SocketAddr::new(addr, port))
}

impl WebRtcEngine {
    #[must_use]
    pub fn new() -> Self {
        Self {
            sessions: BTreeMap::new(),
            out: VecDeque::new(),
        }
    }

    /// Test hook: the session's ICE connection as the engine sees it.
    #[must_use]
    pub fn is_connected(&self, session: SessionId) -> bool {
        self.sessions.get(&session).is_some_and(Sess::media_up)
    }

    /// Test hook: the bitrate and expected loss the encoder uses.
    #[must_use]
    pub fn audio_setting(&self, session: SessionId) -> Option<(i32, i32)> {
        self.sessions.get(&session).map(|s| s.sender.setting())
    }

    /// Test hook: what video may use (after audio), the encoder's rate and size once it runs, and
    /// how many keyframes were sent.
    #[must_use]
    pub fn video_setting(&self, session: SessionId) -> Option<VideoSetting> {
        self.sessions.get(&session).map(|s| VideoSetting {
            budget_bps: s.vsender.budget(),
            encoder: s.vsender.setting(),
            keyframes: s.vsender.keyframes,
            waiting_for_keyframe: s.vreceiver.needs_keyframe(),
        })
    }

    /// Test hook: sends `data` as one VP8 frame as it is, without the encoder, the way a hostile
    /// peer could (the tests of the receiving side). Not reachable over the pipe.
    pub fn send_raw_video(&mut self, session: SessionId, data: Vec<u8>, now: Instant) -> bool {
        let out = &mut self.out;
        let Some(s) = self.sessions.get_mut(&session) else {
            return false;
        };
        s.video_pts = s.video_pts.saturating_add(33_333);
        let sent = Self::write_video(s, now, s.video_pts, data);
        Self::pump(out, session, s, now);
        sent
    }

    fn sess(&mut self, session: SessionId) -> Result<&mut Sess, MediaError> {
        self.sessions
            .get_mut(&session)
            .ok_or(MediaError::UnknownSession)
    }

    fn set_state(out: &mut VecDeque<Event>, session: SessionId, s: &mut Sess, state: MediaState) {
        if s.state != state {
            s.state = state;
            out.push_back(Event::State { session, state });
        }
    }

    /// Sends `EndOfLocalCandidates` once, when the engine's own sockets are answered and the
    /// interface has said it has nothing more (or there is no server for it to ask).
    fn maybe_end(out: &mut VecDeque<Event>, session: SessionId, s: &mut Sess) {
        if !s.end_sent && s.host_pending == 0 && (!s.has_server() || s.pump_done) {
            s.end_sent = true;
            out.push_back(Event::EndOfLocalCandidates { session });
        }
    }

    fn request_host_socket(out: &mut VecDeque<Event>, session: SessionId, s: &mut Sess) {
        let socket = SocketId(s.next_socket);
        s.next_socket += 1;
        s.sockets.insert(
            socket,
            Sock {
                at: None,
                external: false,
            },
        );
        s.host_pending += 1;
        out.push_back(Event::NetOpen {
            session,
            socket,
            transport: NetTransport::Udp,
            target: None,
        });
    }

    /// Drains str0m after a change, as its contract demands, and turns what it says into events.
    fn pump(out: &mut VecDeque<Event>, session: SessionId, s: &mut Sess, now: Instant) {
        s.timeout = None;
        // A bound on one drain, so a fault inside the engine cannot keep the process here.
        for _ in 0..10_000 {
            match s.rtc.poll_output() {
                Ok(Output::Timeout(t)) => {
                    s.timeout = Some(t);
                    return;
                }
                Ok(Output::Transmit(t)) => {
                    let ok = t.proto == Protocol::Udp
                        && t.contents.len() <= MAX_NET_BYTES
                        && t.destination.port() != 0
                        && address_is_allowed(t.destination.ip());
                    let socket = s.by_source.get(&t.source).copied();
                    match (ok, socket) {
                        (true, Some(socket)) => {
                            s.stats.bytes_sent += t.contents.len() as u64;
                            out.push_back(Event::NetSend {
                                session,
                                socket,
                                to: Some(t.destination),
                                data: t.contents.to_vec(),
                            });
                        }
                        _ => s.stats.frames_dropped += 1,
                    }
                }
                Ok(Output::Event(e)) => Self::rtc_event(out, session, s, e, now),
                Err(_) => {
                    // The engine gave up on this session.
                    s.dead = true;
                    Self::set_state(out, session, s, MediaState::Failed);
                    out.push_back(Event::Error {
                        session: Some(session),
                        error: MediaError::Engine,
                    });
                    return;
                }
            }
        }
        s.dead = true;
        Self::set_state(out, session, s, MediaState::Failed);
    }

    fn rtc_event(
        out: &mut VecDeque<Event>,
        session: SessionId,
        s: &mut Sess,
        event: RtcEvent,
        now: Instant,
    ) {
        match event {
            RtcEvent::Connected => {
                s.dtls_up = true;
                if s.ice_up {
                    Self::set_state(out, session, s, MediaState::Connected);
                    out.push_back(Event::Security {
                        session,
                        security: CallSecurity::TransportOnly,
                    });
                }
            }
            RtcEvent::IceConnectionStateChange(state) => match state {
                IceConnectionState::New => {}
                IceConnectionState::Checking => {
                    s.ice_up = false;
                    Self::set_state(out, session, s, MediaState::Checking);
                }
                IceConnectionState::Connected | IceConnectionState::Completed => {
                    let again = s.dtls_up && !s.ice_up;
                    s.ice_up = true;
                    if again {
                        Self::set_state(out, session, s, MediaState::Connected);
                    }
                }
                IceConnectionState::Disconnected => {
                    s.ice_up = false;
                    Self::set_state(out, session, s, MediaState::Disconnected);
                }
            },
            RtcEvent::MediaAdded(m) => {
                if m.kind == MediaKind::Audio && s.mid.is_none() {
                    s.mid = Some(m.mid);
                }
                if m.kind == MediaKind::Video && s.video && s.video_mid.is_none() {
                    s.video_mid = Some(m.mid);
                }
            }
            RtcEvent::MediaData(d) if Some(d.mid) == s.video_mid => {
                s.stats.bytes_received += d.data.len() as u64;
                match s.vreceiver.push(&d.data, d.contiguous, now) {
                    Received::Picture(p) => {
                        s.stats.video_frames_received += 1;
                        out.push_back(Event::Frame {
                            session,
                            frame: MediaFrame {
                                track: Track::Camera,
                                pts_us: d.time.as_micros(),
                                data: FrameData::Video {
                                    width: p.width,
                                    height: p.height,
                                    i420: p.i420,
                                },
                            },
                        });
                    }
                    Received::Nothing => {}
                    Received::NeedKeyframe => Self::ask_keyframe(s, now),
                }
            }
            RtcEvent::MediaData(d) if Some(d.mid) != s.mid => {
                // A section we did not ask for (a video section of an audio call).
                s.stats.frames_dropped += 1;
            }
            RtcEvent::KeyframeRequest(r) if Some(r.mid) == s.video_mid => {
                s.vsender.request_keyframe();
            }
            RtcEvent::EgressBitrateEstimate(
                BweKind::Twcc { estimate, .. } | BweKind::Remb { estimate, .. },
            ) => {
                s.vsender.set_estimate(estimate.as_u64());
            }
            RtcEvent::MediaData(d) => {
                s.stats.bytes_received += d.data.len() as u64;
                s.receiver.push(d.time.numer(), &d.data, now);
                while let Some(pcm) = s.receiver.pop() {
                    s.stats.audio_frames_received += 1;
                    out.push_back(Event::Frame {
                        session,
                        frame: MediaFrame {
                            track: Track::Audio,
                            pts_us: d.time.as_micros(),
                            data: FrameData::Audio { pcm },
                        },
                    });
                }
            }
            RtcEvent::PeerStats(p) => {
                s.rtt = p.rtt;
                s.selected = p.selected_candidate_pair.map(|c| c.local.addr);
            }
            RtcEvent::MediaIngressStats(m) => {
                s.ingress_loss = m.loss;
                if let Some(loss) = m.loss {
                    s.stats.packets_lost =
                        (f64::from(loss.clamp(0.0, 1.0)) * m.packets as f64).round() as u64;
                }
            }
            RtcEvent::MediaEgressStats(m) => {
                // What the other side says it lost of ours: the encoder follows.
                if let Some(loss) = m.loss {
                    s.sender.adapt(loss);
                }
            }
            RtcEvent::Closed => {
                s.dead = true;
            }
            _ => {}
        }
    }

    fn start_negotiation(
        &mut self,
        session: SessionId,
        kind: SdpKind,
        now: Instant,
    ) -> Result<(), MediaError> {
        let out = &mut self.out;
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(MediaError::UnknownSession)?;
        if s.config.policy.relay_only && !s.has_relay_server() {
            // "Hide my address" without a relay: there is no allowed route, and saying so is
            // better than a route that shows the address.
            Self::set_state(out, session, s, MediaState::Failed);
            return Err(MediaError::NetworkBlocked);
        }
        match kind {
            SdpKind::Offer => {
                if s.pending.is_some() || s.mid.is_some() || s.remote_offer.is_some() {
                    return Err(MediaError::BadState);
                }
                // Sound and pictures are one stream (a browser plays them as one feed).
                let stream = random_id();
                let mut api = s.rtc.sdp_api();
                let mid = api.add_media(
                    MediaKind::Audio,
                    Direction::SendRecv,
                    Some(stream.clone()),
                    None,
                    None,
                );
                let video = s.video.then(|| {
                    api.add_media(
                        MediaKind::Video,
                        Direction::SendRecv,
                        Some(stream),
                        None,
                        None,
                    )
                });
                let (offer, pending) = api.apply().ok_or(MediaError::Engine)?;
                s.mid = Some(mid);
                s.video_mid = video;
                s.pending = Some(pending);
                let sdp = anonymous(&offer.to_sdp_string());
                debug_assert!(crate::sdp::validate_sdp(&sdp).is_ok());
                out.push_back(Event::Sdp {
                    session,
                    kind: SdpKind::Offer,
                    sdp,
                });
            }
            SdpKind::Answer => {
                let offer = s.remote_offer.take().ok_or(MediaError::BadState)?;
                let offered = offer.to_sdp_string();
                let answer = s.rtc.sdp_api().accept_offer(offer).map_err(rtc_error)?;
                note_remote_ice(s, &offered);
                s.negotiated = true;
                let sdp = own_msids(&anonymous(&answer.to_sdp_string()), &mut s.msids);
                debug_assert!(crate::sdp::validate_sdp(&sdp).is_ok());
                out.push_back(Event::Sdp {
                    session,
                    kind: SdpKind::Answer,
                    sdp,
                });
            }
        }
        Self::pump(out, session, s, now);
        Ok(())
    }

    fn add_local(
        &mut self,
        session: SessionId,
        socket: SocketId,
        candidate: &Candidate,
        now: Instant,
    ) -> Result<(), MediaError> {
        let out = &mut self.out;
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(MediaError::UnknownSession)?;
        // A socket of the engine's that is already gone (an ICE restart closed it while the
        // interface's STUN answer was on its way): the candidate is stale, not a fault.
        if candidate.typ == CandidateType::Srflx
            && (1..s.next_socket).contains(&socket.0)
            && !s.sockets.contains_key(&socket)
        {
            return Ok(());
        }
        // Below EXTERNAL_SOCKET_BASE the sockets are the engine's own: the interface may name one
        // only as the base of a server-reflexive candidate it learnt on that socket.
        if socket.0 < EXTERNAL_SOCKET_BASE
            && !(candidate.typ == CandidateType::Srflx
                && s.sockets.get(&socket).is_some_and(|k| {
                    !k.external && k.at.is_some() && k.at == related(&candidate.line)
                }))
        {
            return Err(MediaError::BadCommand);
        }
        if s.config.policy.relay_only && candidate.typ != CandidateType::Relay {
            return Err(MediaError::PolicyViolation);
        }
        if candidate.tcp {
            return Err(MediaError::BadCandidate);
        }
        if s.external_count >= MAX_EXTERNAL_CANDIDATES {
            return Err(MediaError::BadCandidate);
        }
        let addr = SocketAddr::new(candidate.addr, candidate.port);
        let rel = related(&candidate.line);
        let (built, source) = match candidate.typ {
            CandidateType::Host => (RtcCandidate::host(addr, "udp"), addr),
            CandidateType::Srflx => {
                let base = rel.ok_or(MediaError::BadCandidate)?;
                (RtcCandidate::server_reflexive(addr, base, "udp"), base)
            }
            CandidateType::Relay => (
                RtcCandidate::relayed(addr, rel.unwrap_or(addr), "udp"),
                addr,
            ),
            CandidateType::Prflx => return Err(MediaError::BadCandidate),
        };
        let built = built.map_err(|_| MediaError::BadCandidate)?;
        s.sockets.entry(socket).or_insert(Sock {
            at: Some(source),
            external: true,
        });
        s.by_source.entry(source).or_insert(socket);
        if candidate.typ == CandidateType::Relay {
            s.relay_addrs.insert(addr);
        }
        s.external_count += 1;
        if let Some(c) = s.rtc.add_local_candidate(built) {
            let c = c.clone();
            out.push_back(Event::LocalCandidate {
                session,
                candidate: candidate_line(&c),
            });
            s.candidates.push((socket, c));
        }
        Self::pump(out, session, s, now);
        Ok(())
    }

    fn socket_gone(
        out: &mut VecDeque<Event>,
        session: SessionId,
        s: &mut Sess,
        socket: SocketId,
        now: Instant,
    ) {
        s.sockets.remove(&socket);
        s.by_source.retain(|_, v| *v != socket);
        let gone: Vec<RtcCandidate> = s
            .candidates
            .iter()
            .filter(|(k, _)| *k == socket)
            .map(|(_, c)| c.clone())
            .collect();
        s.candidates.retain(|(k, _)| *k != socket);
        for c in &gone {
            s.rtc.direct_api().invalidate_candidate(c);
            if c.kind() == CandidateKind::Relayed {
                s.relay_addrs.remove(&c.addr());
            }
        }
        Self::pump(out, session, s, now);
    }

    fn net(&mut self, session: SessionId, input: NetInput, now: Instant) -> Result<(), MediaError> {
        let out = &mut self.out;
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(MediaError::UnknownSession)?;
        match input {
            NetInput::Opened { socket, local } => {
                // Only a socket the engine asked for, once.
                if !matches!(
                    s.sockets.get(&socket),
                    Some(Sock {
                        at: None,
                        external: false
                    })
                ) {
                    return Ok(());
                }
                s.host_pending = s.host_pending.saturating_sub(1);
                let usable = local.filter(|a| address_is_allowed(a.ip()) && a.port() != 0);
                let Some(local) = usable else {
                    s.sockets.remove(&socket);
                    out.push_back(Event::NetClose { session, socket });
                    Self::maybe_end(out, session, s);
                    return Ok(());
                };
                if let Some(sock) = s.sockets.get_mut(&socket) {
                    sock.at = Some(local);
                }
                s.by_source.insert(local, socket);
                if let Ok(c) = RtcCandidate::host(local, "udp")
                    && let Some(c) = s.rtc.add_local_candidate(c)
                {
                    let c = c.clone();
                    out.push_back(Event::LocalCandidate {
                        session,
                        candidate: candidate_line(&c),
                    });
                    s.candidates.push((socket, c));
                }
                Self::maybe_end(out, session, s);
                Self::pump(out, session, s, now);
                Ok(())
            }
            NetInput::Failed { socket, failure } => {
                if s.sockets.remove(&socket).is_some_and(|k| !k.external) {
                    s.host_pending = s.host_pending.saturating_sub(1);
                    // A call that cannot open its one socket has no route: say why.
                    let error = match failure {
                        NetFailure::Blocked => MediaError::NetworkBlocked,
                        NetFailure::Unreachable | NetFailure::Refused => MediaError::Engine,
                    };
                    if s.candidates.is_empty() && !s.has_relay_server() {
                        Self::set_state(out, session, s, MediaState::Failed);
                        out.push_back(Event::Error {
                            session: Some(session),
                            error,
                        });
                    } else {
                        Self::maybe_end(out, session, s);
                    }
                }
                Ok(())
            }
            NetInput::Recv { socket, from, data } => {
                let (Some(from), Some(sock)) = (from, s.sockets.get(&socket)) else {
                    return Ok(());
                };
                let Some(at) = sock.at else {
                    return Ok(());
                };
                if data.is_empty() || data.len() > MAX_DATAGRAM || s.dead {
                    s.stats.frames_dropped += 1;
                    return Ok(());
                }
                s.last_rx = now;
                if s.silent {
                    s.silent = false;
                    if s.media_up() {
                        Self::set_state(out, session, s, MediaState::Connected);
                    }
                }
                let Ok(contents) = DatagramRecv::try_from(&data[..]) else {
                    s.stats.frames_dropped += 1;
                    return Ok(());
                };
                let r = RtcInput::Receive(
                    now,
                    Receive {
                        proto: Protocol::Udp,
                        source: from,
                        destination: at,
                        contents,
                    },
                );
                // The engine refuses what is not for it or not valid; a hostile peer gets
                // nothing but a counter.
                if s.rtc.handle_input(r).is_err() {
                    s.stats.frames_dropped += 1;
                }
                Self::pump(out, session, s, now);
                Ok(())
            }
            NetInput::Closed { socket } => {
                Self::socket_gone(out, session, s, socket, now);
                Ok(())
            }
        }
    }

    fn frame(
        &mut self,
        session: SessionId,
        frame: MediaFrame,
        now: Instant,
    ) -> Result<(), MediaError> {
        let out = &mut self.out;
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(MediaError::UnknownSession)?;
        let pcm = match frame.data {
            FrameData::Audio { pcm } if frame.track == Track::Audio => pcm,
            FrameData::Video {
                width,
                height,
                i420,
            } => {
                return Self::video_frame(
                    out,
                    session,
                    s,
                    frame.track,
                    width,
                    height,
                    &i420,
                    frame.pts_us,
                    now,
                );
            }
            FrameData::Audio { .. } => return Err(MediaError::BadFrame),
        };
        let Some(mid) = s.mid.filter(|_| s.media_up() && !s.dead) else {
            s.stats.frames_dropped += 1;
            return Ok(());
        };
        if s.muted {
            s.stats.frames_dropped += 1;
            return Ok(());
        }
        s.sender.push(&pcm, frame.pts_us);
        let mut wrote = false;
        while let Some((ts, packet)) = s.sender.next_packet() {
            let Some(writer) = s.rtc.writer(mid) else {
                break;
            };
            let Some(pt) = writer
                .payload_params()
                .find(|p| p.spec().codec == Codec::Opus)
                .map(str0m::format::PayloadParams::pt)
            else {
                break;
            };
            let time = MediaTime::new(ts, Frequency::FORTY_EIGHT_KHZ);
            if writer.write(pt, now, time, packet).is_ok() {
                s.stats.audio_frames_sent += 1;
                wrote = true;
            }
        }
        if wrote {
            Self::pump(out, session, s, now);
        }
        Ok(())
    }
}

impl WebRtcEngine {
    /// Asks the peer for a keyframe, at most every [`PLI_EVERY`].
    fn ask_keyframe(s: &mut Sess, now: Instant) {
        if s.last_pli
            .is_some_and(|t| now.saturating_duration_since(t) < PLI_EVERY)
        {
            return;
        }
        let Some(mut writer) = s.video_mid.and_then(|m| s.rtc.writer(m)) else {
            return;
        };
        let kind = if writer.is_request_keyframe_possible(KeyframeRequestKind::Pli) {
            KeyframeRequestKind::Pli
        } else {
            KeyframeRequestKind::Fir
        };
        if writer.request_keyframe(None, kind).is_ok() {
            s.last_pli = Some(now);
        }
    }

    /// Writes one encoded picture to the video section.
    fn write_video(s: &mut Sess, now: Instant, pts_us: u64, data: Vec<u8>) -> bool {
        let Some(mid) = s.video_mid else {
            return false;
        };
        let Some(writer) = s.rtc.writer(mid) else {
            return false;
        };
        let Some(pt) = writer
            .payload_params()
            .find(|p| p.spec().codec == Codec::Vp8)
            .map(str0m::format::PayloadParams::pt)
        else {
            return false;
        };
        let time = MediaTime::new(pts_us.wrapping_mul(9) / 100, Frequency::NINETY_KHZ);
        writer.write(pt, now, time, data).is_ok()
    }

    /// A picture of the camera or the screen to send.
    #[allow(clippy::too_many_arguments)]
    fn video_frame(
        out: &mut VecDeque<Event>,
        session: SessionId,
        s: &mut Sess,
        track: Track,
        width: u16,
        height: u16,
        i420: &[u8],
        pts_us: u64,
        now: Instant,
    ) -> Result<(), MediaError> {
        if !s.video {
            return Err(MediaError::Unsupported);
        }
        if track == Track::Screen && !s.config.policy.allow_screen {
            return Err(MediaError::PolicyViolation);
        }
        let screen_holds = s
            .last_screen
            .is_some_and(|t| now.saturating_duration_since(t) < crate::video::SCREEN_HOLD);
        let wanted = match track {
            Track::Screen => true,
            Track::Camera => s.video_on && !screen_holds,
            Track::Audio => false,
        };
        if !wanted || !s.media_up() || s.dead || s.video_mid.is_none() {
            s.stats.frames_dropped += 1;
            return Ok(());
        }
        if track == Track::Screen {
            s.last_screen = Some(now);
        }
        let Some(encoded) =
            s.vsender
                .encode(track, u32::from(width), u32::from(height), i420, pts_us)?
        else {
            s.stats.frames_dropped += 1;
            return Ok(());
        };
        s.video_pts = pts_us;
        if Self::write_video(s, now, pts_us, encoded.data) {
            s.stats.video_frames_sent += 1;
            Self::pump(out, session, s, now);
        }
        Ok(())
    }
}

impl MediaEngine for WebRtcEngine {
    fn open(
        &mut self,
        session: SessionId,
        config: &SessionConfig,
        now: Instant,
    ) -> Result<(), MediaError> {
        let video = config.kind == CallKind::Video;
        if video && !config.policy.allow_video {
            return Err(MediaError::PolicyViolation);
        }
        let mut builder = Rtc::builder()
            .set_crypto_provider(Arc::new(crate::crypto::provider()))
            .clear_codecs()
            .enable_opus(true, false)
            .enable_vp8(video)
            .set_stats_interval(Some(STATS_EVERY));
        if video {
            builder = builder.enable_bwe(Some(Bitrate::bps(
                u64::from(crate::video::START_VIDEO_BPS) + crate::video::AUDIO_RESERVE_BPS,
            )));
        }
        // A lost route is noticed after about ten seconds instead of the default half minute.
        builder.set_max_stun_retransmits(STUN_RETRANSMITS);
        let mut rtc = builder.build(now);
        if video {
            // Probe up to what a shared screen may use; the encoder follows the estimate.
            let most = u64::from(crate::video::MAX_SCREEN_BPS) + crate::video::AUDIO_RESERVE_BPS;
            rtc.bwe().set_bitrate(Bitrate::bps(0), Bitrate::bps(most));
        }
        let sender = Sender::new()?;
        let receiver = Receiver::new()?;
        let mut s = Sess {
            rtc,
            config: config.clone(),
            state: MediaState::New,
            mid: None,
            pending: None,
            remote_offer: None,
            negotiated: false,
            msids: BTreeMap::new(),
            sockets: BTreeMap::new(),
            by_source: BTreeMap::new(),
            candidates: Vec::new(),
            relay_addrs: BTreeSet::new(),
            next_socket: 1,
            host_pending: 0,
            pump_done: false,
            end_sent: false,
            remote_count: 0,
            remote_ice: None,
            external_count: 0,
            muted: false,
            ice_up: false,
            dtls_up: false,
            dead: false,
            timeout: None,
            last_rx: now,
            silent: false,
            sender,
            receiver,
            video,
            video_mid: None,
            video_on: video,
            last_screen: None,
            last_pli: None,
            video_pts: 0,
            vsender: VideoSender::new(),
            vreceiver: VideoReceiver::new(now),
            stats: MediaStats::default(),
            rtt: None,
            selected: None,
            ingress_loss: None,
        };
        Self::set_state(&mut self.out, session, &mut s, MediaState::Gathering);
        // "Hide my address": no direct socket at all; only what the interface relays is used.
        if !config.policy.relay_only {
            Self::request_host_socket(&mut self.out, session, &mut s);
        }
        Self::pump(&mut self.out, session, &mut s, now);
        self.sessions.insert(session, s);
        Ok(())
    }

    fn input(&mut self, session: SessionId, input: Input, now: Instant) -> Result<(), MediaError> {
        match input {
            Input::CreateOffer => self.start_negotiation(session, SdpKind::Offer, now),
            Input::CreateAnswer => self.start_negotiation(session, SdpKind::Answer, now),
            Input::SetRemote { kind, sdp } => {
                let out = &mut self.out;
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                // str0m's ICE agent schedules its checks only once it has seen the time, and a lite
                // peer (a media server such as Janus) never sends the first check that would show
                // it: without this the session waits forever.
                if sdp.lines().any(|l| l.trim_end() == "a=ice-lite") {
                    let _ = s.rtc.handle_input(RtcInput::Timeout(now));
                }
                match kind {
                    SdpKind::Offer => {
                        // Two offers at once, or an offer after ours: the caller sorts that out.
                        if s.pending.is_some() || s.remote_offer.is_some() {
                            return Err(MediaError::BadState);
                        }
                        let offer =
                            SdpOffer::from_sdp_string(&sdp).map_err(|_| MediaError::BadSdp)?;
                        s.remote_offer = Some(offer);
                        Ok(())
                    }
                    SdpKind::Answer => {
                        let pending = s.pending.take().ok_or(MediaError::BadState)?;
                        let answer = str0m::change::SdpAnswer::from_sdp_string(&sdp)
                            .map_err(|_| MediaError::BadSdp)?;
                        s.rtc
                            .sdp_api()
                            .accept_answer(pending, answer)
                            .map_err(|_| MediaError::BadSdp)?;
                        note_remote_ice(s, &sdp);
                        s.negotiated = true;
                        Self::pump(out, session, s, now);
                        Ok(())
                    }
                }
            }
            Input::AddCandidate(c) => {
                let out = &mut self.out;
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                if s.remote_count >= MAX_REMOTE_CANDIDATES || c.tcp {
                    return Err(MediaError::BadCandidate);
                }
                let parsed =
                    RtcCandidate::from_sdp_string(&c.line).map_err(|_| MediaError::BadCandidate)?;
                s.remote_count += 1;
                s.rtc.add_remote_candidate(parsed);
                Self::pump(out, session, s, now);
                Ok(())
            }
            // str0m learns the end of the remote candidates by itself (a check that fails).
            Input::EndOfCandidates | Input::GetStats if !self.sessions.contains_key(&session) => {
                Err(MediaError::UnknownSession)
            }
            Input::EndOfCandidates => Ok(()),
            Input::SetMute(m) => {
                self.sess(session)?.muted = m;
                Ok(())
            }
            Input::SetVideoEnabled(on) => {
                let out = &mut self.out;
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                if !s.video {
                    // An audio session has no video section to turn on.
                    return if on {
                        Err(MediaError::Unsupported)
                    } else {
                        Ok(())
                    };
                }
                if on == s.video_on {
                    return Ok(());
                }
                s.video_on = on;
                if on {
                    s.vsender.request_keyframe();
                } else if s.media_up()
                    && !s.dead
                    && let Some(black) = s.vsender.black()
                {
                    // The peer keeps a black picture, not the last one of the camera.
                    s.video_pts = s.video_pts.saturating_add(33_333);
                    if Self::write_video(s, now, s.video_pts, black.data) {
                        Self::pump(out, session, s, now);
                    }
                }
                Ok(())
            }
            Input::Frame(f) => self.frame(session, f, now),
            Input::Net(n) => self.net(session, n, now),
            Input::GetStats => {
                let s = self.sess(session)?;
                let mut stats = s.stats;
                stats.frames_dropped +=
                    s.receiver.dropped + s.receiver.bad + s.vreceiver.dropped + s.vreceiver.bad;
                stats.rtt_ms = s
                    .rtt
                    .map(|d| u32::try_from(d.as_millis()).unwrap_or(u32::MAX));
                stats.path = s.selected.map(|a| {
                    if s.relay_addrs.contains(&a) {
                        PathKind::Relay
                    } else {
                        PathKind::Direct
                    }
                });
                self.out.push_back(Event::Stats { session, stats });
                Ok(())
            }
            Input::AddLocalCandidate { socket, candidate } => {
                self.add_local(session, socket, &candidate, now)
            }
            Input::LocalGatheringDone => {
                let out = &mut self.out;
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                s.pump_done = true;
                Self::maybe_end(out, session, s);
                Ok(())
            }
            Input::RestartIce => {
                let out = &mut self.out;
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                if !s.negotiated || s.pending.is_some() || s.dead {
                    return Err(MediaError::BadState);
                }
                // The old local routes are over: the engine's own sockets and their candidates
                // go, and a new one is asked for. The sockets the interface gathered itself
                // (relayed, reflexive) are the interface's to close with `NetClosed` before it
                // asks for the restart, and to gather again.
                let old: Vec<SocketId> = s
                    .sockets
                    .iter()
                    .filter(|(_, k)| !k.external)
                    .map(|(id, _)| *id)
                    .collect();
                for id in old {
                    Self::socket_gone(out, session, s, id, now);
                    out.push_back(Event::NetClose {
                        session,
                        socket: id,
                    });
                }
                s.external_count = s.candidates.len();
                s.host_pending = 0;
                s.end_sent = false;
                s.pump_done = false;
                s.ice_up = false;
                if !s.config.policy.relay_only {
                    Self::request_host_socket(out, session, s);
                }
                let mut api = s.rtc.sdp_api();
                // The candidates added since stay: the restart takes effect when the answer comes.
                api.ice_restart(true);
                let (offer, pending) = api.apply().ok_or(MediaError::Engine)?;
                s.pending = Some(pending);
                let sdp = anonymous(&offer.to_sdp_string());
                debug_assert!(crate::sdp::validate_sdp(&sdp).is_ok());
                out.push_back(Event::Sdp {
                    session,
                    kind: SdpKind::Offer,
                    sdp,
                });
                Self::set_state(out, session, s, MediaState::Gathering);
                Self::pump(out, session, s, now);
                Ok(())
            }
        }
    }

    fn close(&mut self, session: SessionId) {
        let Some(mut s) = self.sessions.remove(&session) else {
            return;
        };
        // Say goodbye to the peer (a DTLS close and an RTCP BYE) before the sockets go.
        if s.rtc.close().is_ok() {
            // A bounded drain of what the close queued; the time is the last one we know.
            for _ in 0..64 {
                match s.rtc.poll_output() {
                    Ok(Output::Transmit(t)) => {
                        if let Some(socket) = s.by_source.get(&t.source).copied()
                            && address_is_allowed(t.destination.ip())
                            && t.contents.len() <= MAX_NET_BYTES
                        {
                            self.out.push_back(Event::NetSend {
                                session,
                                socket,
                                to: Some(t.destination),
                                data: t.contents.to_vec(),
                            });
                        }
                    }
                    Ok(Output::Event(_)) => {}
                    Ok(Output::Timeout(_)) | Err(_) => break,
                }
            }
        }
        for (id, sock) in &s.sockets {
            if !sock.external {
                self.out.push_back(Event::NetClose {
                    session,
                    socket: *id,
                });
            }
        }
        self.out.push_back(Event::State {
            session,
            state: MediaState::Closed,
        });
    }

    fn tick(&mut self, now: Instant) {
        let out = &mut self.out;
        for (&session, s) in &mut self.sessions {
            if s.dead {
                continue;
            }
            if s.media_up() && !s.silent && now.saturating_duration_since(s.last_rx) > SILENCE {
                s.silent = true;
                Self::set_state(out, session, s, MediaState::Disconnected);
            }
            if s.timeout.is_some_and(|t| t <= now) {
                let _ = s.rtc.handle_input(RtcInput::Timeout(now));
                Self::pump(out, session, s, now);
            }
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.sessions
            .values()
            .filter(|s| !s.dead)
            .flat_map(|s| {
                let watch = (s.media_up() && !s.silent).then(|| s.last_rx + SILENCE);
                [s.timeout, watch]
            })
            .flatten()
            .min()
    }

    fn poll(&mut self) -> Option<Event> {
        self.out.pop_front()
    }
}
