//! The synthetic engine: a call without devices, network or codecs. It makes believable SDP and
//! candidates (documentation addresses only), "connects" as soon as a remote description and a
//! candidate are in, produces a 440 Hz tone and a moving test pattern as the remote participant,
//! and counts what it is sent. Every test and `--demo` use it; nothing in it can reach the
//! network or open a device.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use whinchat_protocol::{CallKind, CallSecurity};

use crate::engine::{Input, MediaEngine};
use crate::proto::{
    EXTERNAL_SOCKET_BASE, Event, FrameData, MediaError, MediaFrame, MediaState, MediaStats,
    PathKind, SdpKind, SessionConfig, SessionId, Track,
};
use crate::sdp::{CandidateType, validate_sdp};

/// How often the remote participant's tone frame is made.
pub const AUDIO_PERIOD: Duration = Duration::from_millis(20);
/// How often the remote participant's test picture is made (video calls).
pub const VIDEO_PERIOD: Duration = Duration::from_millis(100);
/// The picture side of the test pattern.
pub const PATTERN_WIDTH: u16 = 320;
pub const PATTERN_HEIGHT: u16 = 180;
/// The most frames one tick makes up for after a stall; the rest is skipped.
const CATCH_UP: u32 = 5;

const FINGERPRINT: &str = "A1:B2:C3:D4:E5:F6:07:18:29:3A:4B:5C:6D:7E:8F:90:A1:B2:C3:D4:E5:F6:07:18:29:3A:4B:5C:6D:7E:8F:90";

struct Sess {
    config: SessionConfig,
    local: Option<SdpKind>,
    remote: Option<SdpKind>,
    remote_candidates: u32,
    remote_done: bool,
    state: MediaState,
    muted: bool,
    video_on: bool,
    route_up: bool,
    stats: MediaStats,
    next_audio: Instant,
    next_video: Instant,
    tone_pos: u64,
    pattern: u32,
}

impl Sess {
    fn has_relay(&self) -> bool {
        self.config
            .ice_servers
            .iter()
            .flat_map(|s| &s.urls)
            .any(|u| u.starts_with("turn"))
    }

    fn has_stun(&self) -> bool {
        self.config
            .ice_servers
            .iter()
            .flat_map(|s| &s.urls)
            .any(|u| u.starts_with("stun") || u.starts_with("turn"))
    }

    fn wants_video(&self) -> bool {
        self.config.kind == CallKind::Video && self.config.policy.allow_video
    }

    fn connected(&self) -> bool {
        self.state == MediaState::Connected
    }
}

/// The engine.
#[derive(Default)]
pub struct SyntheticEngine {
    sessions: BTreeMap<SessionId, Sess>,
    out: VecDeque<Event>,
}

impl SyntheticEngine {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Test and demo hook: the route breaks (the network went away).
    pub fn lose_route(&mut self, session: SessionId) {
        if let Some(s) = self.sessions.get_mut(&session)
            && s.connected()
        {
            s.state = MediaState::Disconnected;
            s.route_up = false;
            self.out.push_back(Event::State {
                session,
                state: MediaState::Disconnected,
            });
        }
    }

    /// Test and demo hook: the route is back.
    pub fn restore_route(&mut self, session: SessionId, now: Instant) {
        if let Some(s) = self.sessions.get_mut(&session)
            && s.state == MediaState::Disconnected
        {
            s.state = MediaState::Connected;
            s.route_up = true;
            s.next_audio = now;
            s.next_video = now;
            self.out.push_back(Event::State {
                session,
                state: MediaState::Connected,
            });
        }
    }

    /// Test hook: whether a session exists.
    #[must_use]
    pub fn has_session(&self, session: SessionId) -> bool {
        self.sessions.contains_key(&session)
    }

    fn sdp(s: &Sess, kind: SdpKind) -> String {
        sample_sdp(kind, s.wants_video())
    }

    /// The candidates a session gathers, in the order a real agent finds them, within its policy.
    fn local_candidates(s: &Sess) -> Vec<String> {
        let mut v = Vec::new();
        if !s.config.policy.relay_only {
            v.push("candidate:1 1 udp 2130706431 192.0.2.10 50000 typ host".to_string());
            if s.has_stun() {
                v.push(
                    "candidate:2 1 udp 1694498815 198.51.100.7 50001 typ srflx raddr 192.0.2.10 rport 50000"
                        .into(),
                );
            }
        }
        if s.has_relay() {
            v.push(
                "candidate:3 1 udp 16777215 203.0.113.5 50002 typ relay raddr 198.51.100.7 rport 50001"
                    .into(),
            );
        }
        v
    }

    fn start(&mut self, session: SessionId, kind: SdpKind, now: Instant) -> Result<(), MediaError> {
        let s = self
            .sessions
            .get_mut(&session)
            .ok_or(MediaError::UnknownSession)?;
        if s.config.policy.relay_only && !s.has_relay() {
            // "Hide my address" without a relay: there is no allowed route, and saying so is
            // better than a route that shows the address.
            s.state = MediaState::Failed;
            self.out.push_back(Event::State {
                session,
                state: MediaState::Failed,
            });
            return Err(MediaError::NetworkBlocked);
        }
        match kind {
            SdpKind::Offer if s.local.is_some() => return Err(MediaError::BadState),
            SdpKind::Answer if s.remote != Some(SdpKind::Offer) || s.local.is_some() => {
                return Err(MediaError::BadState);
            }
            _ => {}
        }
        s.local = Some(kind);
        s.state = MediaState::Gathering;
        let sdp = Self::sdp(s, kind);
        debug_assert!(validate_sdp(&sdp).is_ok());
        self.out.push_back(Event::State {
            session,
            state: MediaState::Gathering,
        });
        self.out.push_back(Event::Sdp { session, kind, sdp });
        for candidate in Self::local_candidates(s) {
            debug_assert!(crate::sdp::validate_candidate(&candidate).is_ok());
            self.out
                .push_back(Event::LocalCandidate { session, candidate });
        }
        self.out.push_back(Event::EndOfLocalCandidates { session });
        self.out.push_back(Event::State {
            session,
            state: MediaState::Checking,
        });
        s.state = MediaState::Checking;
        self.maybe_connect(session, now);
        Ok(())
    }

    fn maybe_connect(&mut self, session: SessionId, now: Instant) {
        let Some(s) = self.sessions.get_mut(&session) else {
            return;
        };
        let ready = s.local.is_some()
            && s.remote.is_some()
            && (s.remote_candidates > 0 || s.remote_done)
            && s.state == MediaState::Checking;
        if !ready {
            return;
        }
        s.state = MediaState::Connected;
        s.route_up = true;
        s.next_audio = now;
        s.next_video = now;
        s.stats.path = Some(if s.config.policy.relay_only {
            PathKind::Relay
        } else {
            PathKind::Direct
        });
        self.out.push_back(Event::State {
            session,
            state: MediaState::Connected,
        });
        // DTLS-SRTP is done: the media is protected on the way, not end to end.
        self.out.push_back(Event::Security {
            session,
            security: CallSecurity::TransportOnly,
        });
    }

    fn tone(pos: u64) -> Vec<u8> {
        (0..960u64)
            .flat_map(|i| {
                let t = (pos + i) as f32 / 48_000.0;
                let v = (t * 440.0 * std::f32::consts::TAU).sin() * 8000.0;
                (v as i16).to_le_bytes()
            })
            .collect()
    }

    fn picture(n: u32) -> Vec<u8> {
        let (w, h) = (usize::from(PATTERN_WIDTH), usize::from(PATTERN_HEIGHT));
        let mut f = Vec::with_capacity(w * h * 3 / 2);
        for y in 0..h {
            for x in 0..w {
                f.push(((x + y + n as usize * 4) & 0xff) as u8);
            }
        }
        f.resize(w * h * 3 / 2, 128);
        f
    }
}

impl MediaEngine for SyntheticEngine {
    fn open(
        &mut self,
        session: SessionId,
        config: &SessionConfig,
        now: Instant,
    ) -> Result<(), MediaError> {
        if config.kind == CallKind::Video && !config.policy.allow_video {
            return Err(MediaError::PolicyViolation);
        }
        let s = Sess {
            config: config.clone(),
            local: None,
            remote: None,
            remote_candidates: 0,
            remote_done: false,
            state: MediaState::New,
            muted: false,
            video_on: config.kind == CallKind::Video,
            route_up: false,
            stats: MediaStats::default(),
            next_audio: now,
            next_video: now,
            tone_pos: 0,
            pattern: 0,
        };
        self.sessions.insert(session, s);
        self.out.push_back(Event::State {
            session,
            state: MediaState::New,
        });
        Ok(())
    }

    fn input(&mut self, session: SessionId, input: Input, now: Instant) -> Result<(), MediaError> {
        if !self.sessions.contains_key(&session) {
            return Err(MediaError::UnknownSession);
        }
        match input {
            Input::CreateOffer => self.start(session, SdpKind::Offer, now),
            Input::CreateAnswer => self.start(session, SdpKind::Answer, now),
            Input::SetRemote { kind, sdp } => {
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                if validate_sdp(&sdp).is_err() {
                    return Err(MediaError::BadSdp);
                }
                match (kind, s.local, s.remote) {
                    (SdpKind::Offer, None, None)
                    | (SdpKind::Answer, Some(SdpKind::Offer), None) => {}
                    // A new offer on an answered session (the other side restarts ICE): the
                    // session is negotiated again and answers anew.
                    (SdpKind::Offer, Some(SdpKind::Answer), Some(SdpKind::Offer)) => {
                        s.local = None;
                        s.remote_candidates = 0;
                        s.remote_done = false;
                        s.state = MediaState::Checking;
                    }
                    _ => return Err(MediaError::BadState),
                }
                s.remote = Some(kind);
                self.maybe_connect(session, now);
                Ok(())
            }
            Input::AddCandidate(_) => {
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                s.remote_candidates = s.remote_candidates.saturating_add(1);
                self.maybe_connect(session, now);
                Ok(())
            }
            Input::EndOfCandidates => {
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                s.remote_done = true;
                self.maybe_connect(session, now);
                Ok(())
            }
            Input::SetMute(m) => {
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                s.muted = m;
                Ok(())
            }
            Input::SetVideoEnabled(on) => {
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                if on && !s.config.policy.allow_video {
                    return Err(MediaError::PolicyViolation);
                }
                s.video_on = on;
                Ok(())
            }
            Input::Frame(frame) => {
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                if frame.track == Track::Screen && !s.config.policy.allow_screen {
                    return Err(MediaError::PolicyViolation);
                }
                let len = match &frame.data {
                    FrameData::Audio { pcm } => pcm.len(),
                    FrameData::Video { i420, .. } => i420.len(),
                } as u64;
                let accepted = s.route_up
                    && match frame.track {
                        Track::Audio => !s.muted,
                        Track::Camera | Track::Screen => s.video_on && s.wants_video(),
                    };
                if accepted {
                    if frame.track == Track::Audio {
                        s.stats.audio_frames_sent += 1;
                    } else {
                        s.stats.video_frames_sent += 1;
                    }
                    s.stats.bytes_sent += len;
                } else {
                    s.stats.frames_dropped += 1;
                }
                Ok(())
            }
            // Nothing here opens a socket, so nothing is reported about one.
            Input::Net(_) => Ok(()),
            Input::AddLocalCandidate { socket, candidate } => {
                let s = self
                    .sessions
                    .get(&session)
                    .ok_or(MediaError::UnknownSession)?;
                // This engine has no sockets of its own: below the base only a reflexive
                // candidate may name one (the real engine checks that it is the base).
                if socket.0 < EXTERNAL_SOCKET_BASE && candidate.typ != CandidateType::Srflx {
                    return Err(MediaError::BadCommand);
                }
                if s.config.policy.relay_only && candidate.typ != CandidateType::Relay {
                    return Err(MediaError::PolicyViolation);
                }
                self.out.push_back(Event::LocalCandidate {
                    session,
                    candidate: candidate.line,
                });
                Ok(())
            }
            Input::LocalGatheringDone => Ok(()),
            Input::RestartIce => {
                let s = self
                    .sessions
                    .get_mut(&session)
                    .ok_or(MediaError::UnknownSession)?;
                if s.local.is_none() || s.remote.is_none() {
                    return Err(MediaError::BadState);
                }
                s.local = Some(SdpKind::Offer);
                s.remote = None;
                s.remote_candidates = 0;
                s.remote_done = false;
                s.state = MediaState::Checking;
                let sdp = Self::sdp(s, SdpKind::Offer);
                self.out.push_back(Event::Sdp {
                    session,
                    kind: SdpKind::Offer,
                    sdp,
                });
                self.out.push_back(Event::State {
                    session,
                    state: MediaState::Checking,
                });
                Ok(())
            }
            Input::GetStats => {
                let s = self
                    .sessions
                    .get(&session)
                    .ok_or(MediaError::UnknownSession)?;
                self.out.push_back(Event::Stats {
                    session,
                    stats: s.stats,
                });
                Ok(())
            }
        }
    }

    fn close(&mut self, session: SessionId) {
        if self.sessions.remove(&session).is_some() {
            self.out.push_back(Event::State {
                session,
                state: MediaState::Closed,
            });
        }
    }

    fn tick(&mut self, now: Instant) {
        for (&session, s) in &mut self.sessions {
            if !s.route_up {
                continue;
            }
            let mut made = 0;
            while s.next_audio <= now && made < CATCH_UP {
                let pcm = Self::tone(s.tone_pos);
                s.tone_pos += 960;
                s.stats.audio_frames_received += 1;
                s.stats.bytes_received += pcm.len() as u64;
                self.out.push_back(Event::Frame {
                    session,
                    frame: MediaFrame {
                        track: Track::Audio,
                        pts_us: s.tone_pos * 1_000_000 / 48_000,
                        data: FrameData::Audio { pcm },
                    },
                });
                s.next_audio += AUDIO_PERIOD;
                made += 1;
            }
            if s.next_audio <= now {
                // A long stall: skip ahead instead of flooding.
                s.next_audio = now + AUDIO_PERIOD;
            }
            if s.wants_video() {
                if s.next_video <= now {
                    let i420 = Self::picture(s.pattern);
                    s.pattern = s.pattern.wrapping_add(1);
                    s.stats.video_frames_received += 1;
                    s.stats.bytes_received += i420.len() as u64;
                    self.out.push_back(Event::Frame {
                        session,
                        frame: MediaFrame {
                            track: Track::Camera,
                            pts_us: u64::from(s.pattern) * 100_000,
                            data: FrameData::Video {
                                width: PATTERN_WIDTH,
                                height: PATTERN_HEIGHT,
                                i420,
                            },
                        },
                    });
                    s.next_video += VIDEO_PERIOD;
                }
                if s.next_video <= now {
                    s.next_video = now + VIDEO_PERIOD;
                }
            }
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.sessions
            .values()
            .filter(|s| s.route_up)
            .flat_map(|s| {
                let video = s.wants_video().then_some(s.next_video);
                std::iter::once(s.next_audio).chain(video)
            })
            .min()
    }

    fn poll(&mut self) -> Option<Event> {
        self.out.pop_front()
    }
}

/// An SDP the validator accepts, as the synthetic engine writes it: for the demo backend, which
/// plays a peer, and for tests. Documentation addresses only.
#[must_use]
pub fn sample_sdp(kind: SdpKind, video: bool) -> String {
    let setup = if kind == SdpKind::Offer {
        "actpass"
    } else {
        "active"
    };
    let mut lines = vec![
        "v=0".to_string(),
        "o=- 1 1 IN IP4 192.0.2.1".into(),
        "s=-".into(),
        "t=0 0".into(),
        format!("a=fingerprint:sha-256 {FINGERPRINT}"),
        format!("a=setup:{setup}"),
        "a=ice-ufrag:synt".into(),
        "a=ice-pwd:syntheticsyntheticsynth".into(),
        "a=group:BUNDLE 0".into(),
        "m=audio 9 UDP/TLS/RTP/SAVPF 111".into(),
        "c=IN IP4 0.0.0.0".into(),
        "a=mid:0".into(),
        "a=sendrecv".into(),
        "a=rtcp-mux".into(),
        "a=rtpmap:111 opus/48000/2".into(),
    ];
    if video {
        lines[8] = "a=group:BUNDLE 0 1".into();
        lines.extend([
            "m=video 9 UDP/TLS/RTP/SAVPF 96".to_string(),
            "c=IN IP4 0.0.0.0".into(),
            "a=mid:1".into(),
            "a=sendrecv".into(),
            "a=rtcp-mux".into(),
            "a=rtpmap:96 VP8/90000".into(),
        ]);
    }
    lines.push(String::new());
    lines.join("\r\n")
}

/// A host candidate line the validator accepts (a documentation address).
pub const SAMPLE_CANDIDATE: &str = "candidate:9 1 udp 2130706431 192.0.2.77 51000 typ host";

/// The type of a candidate line, for tests that check what an engine offered.
#[must_use]
pub fn candidate_type(line: &str) -> Option<CandidateType> {
    crate::sdp::validate_candidate(line).ok().map(|c| c.typ)
}
