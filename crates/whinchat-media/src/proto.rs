//! The protocol between the interface and the media process: what the interface may ask, what the
//! process may answer, and the limits both sides hold the other to.
//!
//! The media process holds the WebRTC engine and nothing else: no token, no key store, no message,
//! no file, no socket. The interface owns the devices (it captures and plays) and every network
//! socket (it enforces `require_proxy` and `deny_hosts` on each of them); the process sees only
//! PCM and raw video frames, SDP and candidate strings, and datagrams or stream bytes that the
//! interface hands over. See `docs/calls-architecture.md`.
//!
//! Both directions are untrusted: the process reads what the interface sends (a compromised
//! interface cannot be assumed, but a bug can), and the interface reads what the process sends (a
//! process that parsed hostile network bytes may be compromised). Every message has a bounded
//! size, every list a bound, and [`Command::validate`] and [`Event::validate`] check what the type
//! system does not.

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};
use whinchat_protocol::calls::{MAX_CALL_TEXT, MAX_SIGNAL_BYTES, ice_servers_are_sane};
use whinchat_protocol::{CallKind, CallSecurity, IceServer};
use whinchat_sandbox::SandboxReport;

/// The version of this protocol. The process says it first (`Event::Ready`); the interface ends a
/// process that speaks another one. Bump it with every change of a type below (postcard is not
/// self-describing).
pub const PROTOCOL_VERSION: u32 = 2;

/// The most sessions (peer connections) one process holds: one per remote participant.
pub const MAX_SESSIONS: usize = 32;
/// PCM format of audio frames: signed 16 bit little endian, mono, 48 kHz.
pub const AUDIO_RATE: u32 = 48_000;
/// The frame lengths (samples per frame) an audio frame may have: 10, 20, 40 and 60 ms.
pub const AUDIO_FRAME_SAMPLES: [usize; 4] = [480, 960, 1920, 2880];
/// The largest audio frame in bytes.
pub const MAX_AUDIO_FRAME_BYTES: usize = 2880 * 2;
/// The largest video frame side in pixels. The interface scales captures to this before it hands
/// them over (a larger screen is scaled down). A frame may be portrait (a phone's camera): either
/// side may be up to `MAX_VIDEO_WIDTH` as long as it has at most [`MAX_VIDEO_PIXELS`].
pub const MAX_VIDEO_WIDTH: u32 = 1920;
/// The largest height of a landscape capture (what the interface scales its own pictures to).
pub const MAX_VIDEO_HEIGHT: u32 = 1080;
/// The most pixels of one video frame: 1920 x 1080.
pub const MAX_VIDEO_PIXELS: u64 = 1920 * 1080;
/// The smallest video frame side.
pub const MIN_VIDEO_SIDE: u32 = 16;
/// The largest video frame in bytes (planar YUV 4:2:0, the size of 1920 x 1080).
pub const MAX_VIDEO_FRAME_BYTES: usize = (1920 * 1080 * 3) / 2;
/// The most bytes of one datagram or stream chunk the interface hands over or the process asks to
/// send.
pub const MAX_NET_BYTES: usize = 32 * 1024;
/// The longest candidate line in bytes.
pub const MAX_CANDIDATE_BYTES: usize = 512;
/// The longest host name of a connection the process asks for (DNS limit).
pub const MAX_HOST_BYTES: usize = 253;
/// The largest frame (length prefix excluded) in either direction: one full video frame and the
/// envelope around it.
pub const MAX_FRAME_BYTES: usize = MAX_VIDEO_FRAME_BYTES + 64 * 1024;
/// The most audio frames per second and track the process accepts (burst of ten); more are
/// dropped and counted.
pub const MAX_AUDIO_FPS: u32 = 100;
/// The most video frames per second and track the process accepts (burst of ten).
pub const MAX_VIDEO_FPS: u32 = 60;

/// Names a peer connection of the process (a Talk or Matrix participant). Chosen by the interface.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionId(pub u32);

/// The first socket number the interface may choose itself (`Command::AddLocalCandidate`); the
/// process numbers its own requests below it, so the two never collide.
pub const EXTERNAL_SOCKET_BASE: u32 = 1 << 31;

/// Names a network socket the interface holds for a session. Chosen by the process for the
/// sockets it asks for (`Event::NetOpen`), by the interface from [`EXTERNAL_SOCKET_BASE`] up for
/// the ones it opened on its own (a TURN allocation).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SocketId(pub u32);

/// Whether an SDP is an offer or an answer.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdpKind {
    Offer,
    Answer,
}

/// Where a frame comes from or goes to.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Track {
    /// The microphone, or the remote participant's voice.
    Audio,
    /// The camera.
    Camera,
    /// The shared screen.
    Screen,
}

/// The payload of a frame.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub enum FrameData {
    /// Mono PCM, signed 16 bit little endian, [`AUDIO_RATE`]; 10, 20, 40 or 60 ms.
    Audio {
        #[serde(with = "bytes")]
        pcm: Vec<u8>,
    },
    /// Planar YUV 4:2:0 (I420): `width * height` luma bytes, then two planes of a quarter size.
    /// Width and height are even.
    Video {
        width: u16,
        height: u16,
        #[serde(with = "bytes")]
        i420: Vec<u8>,
    },
}

/// The media as one block of bytes rather than a sequence of single bytes. In postcard both are
/// the same on the pipe (a length, then the bytes), so nothing changes for the other side; the
/// block is copied in one go, where a sequence costs a call for every byte (a picture of the
/// screen has millions).
mod bytes {
    use serde::de::{Deserializer, Error, SeqAccess, Visitor};
    use serde::ser::Serializer;

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        d.deserialize_byte_buf(Bytes)
    }

    struct Bytes;

    impl<'de> Visitor<'de> for Bytes {
        type Value = Vec<u8>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("bytes")
        }

        fn visit_bytes<E: Error>(self, v: &[u8]) -> Result<Vec<u8>, E> {
            Ok(v.to_vec())
        }

        fn visit_byte_buf<E: Error>(self, v: Vec<u8>) -> Result<Vec<u8>, E> {
            Ok(v)
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
            // Bounded by what the deserializer was given: no capacity from the length prefix.
            let mut out = Vec::new();
            while let Some(b) = seq.next_element::<u8>()? {
                out.push(b);
            }
            Ok(out)
        }
    }
}

impl std::fmt::Debug for FrameData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the media itself.
        match self {
            Self::Audio { pcm } => write!(f, "Audio({} bytes)", pcm.len()),
            Self::Video { width, height, .. } => write!(f, "Video({width}x{height})"),
        }
    }
}

/// A captured frame going in, or a decoded remote frame coming out.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct MediaFrame {
    pub track: Track,
    /// Capture or presentation time in microseconds on the sender's own clock.
    pub pts_us: u64,
    pub data: FrameData,
}

impl MediaFrame {
    /// Whether track and payload agree and the sizes are within the limits.
    ///
    /// # Errors
    /// [`MediaError::BadFrame`].
    pub fn validate(&self) -> Result<(), MediaError> {
        match (&self.track, &self.data) {
            (Track::Audio, FrameData::Audio { pcm }) => {
                if pcm.len() % 2 == 0 && AUDIO_FRAME_SAMPLES.contains(&(pcm.len() / 2)) {
                    Ok(())
                } else {
                    Err(MediaError::BadFrame)
                }
            }
            (
                Track::Camera | Track::Screen,
                FrameData::Video {
                    width,
                    height,
                    i420,
                },
            ) => {
                let (w, h) = (u32::from(*width), u32::from(*height));
                let sides = (MIN_VIDEO_SIDE..=MAX_VIDEO_WIDTH).contains(&w)
                    && (MIN_VIDEO_SIDE..=MAX_VIDEO_WIDTH).contains(&h)
                    && u64::from(w) * u64::from(h) <= MAX_VIDEO_PIXELS
                    && w % 2 == 0
                    && h % 2 == 0;
                if sides && i420.len() == (w * h * 3 / 2) as usize {
                    Ok(())
                } else {
                    Err(MediaError::BadFrame)
                }
            }
            _ => Err(MediaError::BadFrame),
        }
    }
}

/// What the media route may use. The process enforces it on its own candidates (defence in depth);
/// the interface enforces the same and more on every socket.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaPolicy {
    /// Only relayed candidates: the peer never sees this device's address ("hide my address").
    /// No relay server means no call.
    pub relay_only: bool,
    /// Video may be sent and received.
    pub allow_video: bool,
    /// A screen track may be sent.
    pub allow_screen: bool,
}

impl Default for MediaPolicy {
    /// Audio and video allowed, no screen unless asked, direct routes allowed.
    fn default() -> Self {
        Self {
            relay_only: false,
            allow_video: true,
            allow_screen: false,
        }
    }
}

/// How a session is set up.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SessionConfig {
    pub kind: CallKind,
    /// STUN and TURN servers of the service; the credentials are secret for the call and are
    /// never logged.
    pub ice_servers: Vec<IceServer>,
    pub policy: MediaPolicy,
}

/// How far a session has come (the states of an ICE agent, coarsened).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaState {
    New,
    /// Local candidates are being collected.
    Gathering,
    /// The routes are being tried.
    Checking,
    /// A route works; media flows.
    Connected,
    /// The route was lost; the engine tries to restore it.
    Disconnected,
    /// No route works.
    Failed,
    Closed,
}

/// The kind of path the media takes.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    /// Straight to the peer: the peer sees this device's address.
    Direct,
    /// Through a TURN relay.
    Relay,
}

/// Counters of one session. Plain numbers; nothing of the content.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaStats {
    pub audio_frames_sent: u64,
    pub audio_frames_received: u64,
    pub video_frames_sent: u64,
    pub video_frames_received: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    /// Frames the process refused to take (rate limit, muted, video off).
    pub frames_dropped: u64,
    pub packets_lost: u64,
    pub rtt_ms: Option<u32>,
    pub path: Option<PathKind>,
}

/// A coarse reason; never a text of a peer or of the network.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaError {
    /// The message is outside its limits or has an impossible shape.
    BadCommand,
    /// The SDP was refused by the validator (size, syntax, an attribute that is not allowed, no
    /// DTLS fingerprint).
    BadSdp,
    /// The candidate was refused by the validator.
    BadCandidate,
    /// A frame does not match its track or its limits.
    BadFrame,
    /// A session that does not exist.
    UnknownSession,
    /// A session that already exists.
    SessionExists,
    /// More than [`MAX_SESSIONS`].
    TooManySessions,
    /// The command does not fit the state of the session (an answer before an offer).
    BadState,
    /// The policy forbids it (video, screen, a non-relayed route).
    PolicyViolation,
    /// No allowed network route exists (the interface refused the sockets).
    NetworkBlocked,
    /// The engine failed.
    Engine,
    /// This build or engine cannot do what was asked (video, a screen track).
    Unsupported,
}

/// What kind of transport a socket is.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetTransport {
    Udp,
    Tcp,
    /// TCP and then TLS (`turns:`); the TLS runs in the process, the interface only moves bytes.
    TcpTls,
}

/// Why the interface did not open or keep a socket.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetFailure {
    /// A policy (`require_proxy`, `deny_hosts`, "hide my address") forbids it.
    Blocked,
    /// The host does not exist or cannot be reached.
    Unreachable,
    /// The peer refused or closed.
    Refused,
}

/// What the interface sends to the process.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Creates a session.
    Open {
        session: SessionId,
        config: SessionConfig,
    },
    /// Makes an offer: answered with `Event::Sdp`, then candidates.
    CreateOffer {
        session: SessionId,
    },
    /// Makes the answer to the offer set with `SetRemote`.
    CreateAnswer {
        session: SessionId,
    },
    SetRemote {
        session: SessionId,
        kind: SdpKind,
        sdp: String,
    },
    /// One candidate line of the peer (`candidate:...`).
    AddRemoteCandidate {
        session: SessionId,
        candidate: String,
    },
    EndOfRemoteCandidates {
        session: SessionId,
    },
    /// Stops sending audio (the track stays negotiated).
    SetMute {
        session: SessionId,
        muted: bool,
    },
    /// Starts or stops sending video (camera and screen).
    SetVideoEnabled {
        session: SessionId,
        enabled: bool,
    },
    /// A captured frame to send.
    Frame {
        session: SessionId,
        frame: MediaFrame,
    },
    /// The socket the process asked for is open; `local` is its address (UDP) or `None` (a
    /// stream).
    NetOpened {
        session: SessionId,
        socket: SocketId,
        local: Option<SocketAddr>,
    },
    NetFailed {
        session: SessionId,
        socket: SocketId,
        failure: NetFailure,
    },
    /// A datagram (`from` set) or a chunk of a stream (`from` unset) arrived.
    NetRecv {
        session: SessionId,
        socket: SocketId,
        from: Option<SocketAddr>,
        data: Vec<u8>,
    },
    NetClosed {
        session: SessionId,
        socket: SocketId,
    },
    /// Asks for `Event::Stats`.
    GetStats {
        session: SessionId,
    },
    /// Ends a session and drops its state.
    Close {
        session: SessionId,
    },
    /// Ends the process.
    Shutdown,
    /// A local candidate the interface gathered itself, for example a relayed address that its
    /// network pump got from a TURN server (the process has no socket and cannot). `socket` is the
    /// interface's own socket number (from [`EXTERNAL_SOCKET_BASE`] up): the process sends the
    /// datagrams whose source is this candidate's address as `Event::NetSend` on it, and treats
    /// `Command::NetRecv` on it as received at this candidate's address. The candidate is signalled
    /// to the peer with an `Event::LocalCandidate`, like every other one. A server-reflexive
    /// candidate names the socket of its base. Refused when the session's policy forbids the kind
    /// (only relayed candidates under `relay_only`).
    AddLocalCandidate {
        session: SessionId,
        socket: SocketId,
        candidate: String,
    },
    /// Starts ICE again after the network changed: the process asks for new sockets, gathers
    /// again and answers with a new offer (`Event::Sdp`) for the other side to answer. Media
    /// keeps its keys.
    RestartIce {
        session: SessionId,
    },
    /// The interface has no more candidates to add with `AddLocalCandidate` (its network pump
    /// finished asking the STUN and TURN servers). The process answers with
    /// `Event::EndOfLocalCandidates` once its own sockets are done too. Without this command a
    /// session that has ICE servers never reports the end of its candidates.
    LocalGatheringDone {
        session: SessionId,
    },
}

/// What the process sends to the interface.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The first frame: the sandbox is on, the protocol is `protocol`.
    Ready {
        protocol: u32,
        sandbox: SandboxReport,
    },
    Sdp {
        session: SessionId,
        kind: SdpKind,
        sdp: String,
    },
    LocalCandidate {
        session: SessionId,
        candidate: String,
    },
    EndOfLocalCandidates {
        session: SessionId,
    },
    State {
        session: SessionId,
        state: MediaState,
    },
    /// What the media of the session is protected with (DTLS-SRTP done: `TransportOnly`). Never
    /// `EndToEnd` from here: only a backend that negotiated keys says that.
    Security {
        session: SessionId,
        security: CallSecurity,
    },
    /// A decoded remote frame to play.
    Frame {
        session: SessionId,
        frame: MediaFrame,
    },
    Stats {
        session: SessionId,
        stats: MediaStats,
    },
    /// Asks the interface for a socket.
    NetOpen {
        session: SessionId,
        socket: SocketId,
        transport: NetTransport,
        /// `None` for a UDP socket the engine only binds (an ephemeral port, no connect); else
        /// the host and port to connect to (a TURN server).
        target: Option<NetTarget>,
    },
    NetSend {
        session: SessionId,
        socket: SocketId,
        /// The destination of a datagram; `None` on a stream.
        to: Option<SocketAddr>,
        data: Vec<u8>,
    },
    NetClose {
        session: SessionId,
        socket: SocketId,
    },
    Error {
        session: Option<SessionId>,
        error: MediaError,
    },
}

/// A host and port the process wants a connection to.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct NetTarget {
    /// A DNS name or an IP literal, as the ICE server entry had it.
    pub host: String,
    pub port: u16,
}

fn plain_text(s: &str, max: usize) -> bool {
    s.len() <= max && s.bytes().all(|b| (0x21..0x7f).contains(&b))
}

/// A `stun:`, `stuns:`, `turn:` or `turns:` address with host, optional port and optional
/// `?transport=udp|tcp`. Nothing else is accepted: no path, no credentials in the address, no
/// other scheme.
#[must_use]
pub fn ice_url_is_valid(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    if !matches!(scheme, "stun" | "stuns" | "turn" | "turns") || !plain_text(url, MAX_CALL_TEXT) {
        return false;
    }
    let (hostport, query) = match rest.split_once('?') {
        Some((h, q)) => (h, Some(q)),
        None => (rest, None),
    };
    if let Some(q) = query
        && !matches!(q, "transport=udp" | "transport=tcp")
    {
        return false;
    }
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let Some((addr, tail)) = v6.split_once(']') else {
            return false;
        };
        if addr.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        (addr, tail.strip_prefix(':'))
    } else {
        match hostport.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (hostport, None),
        }
    };
    let host_ok = !host.is_empty()
        && host.len() <= MAX_HOST_BYTES
        && (host.parse::<std::net::Ipv6Addr>().is_ok()
            || host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'));
    let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|n| n != 0));
    host_ok && port_ok
}

impl Command {
    /// The session a command names, when it names one.
    #[must_use]
    pub fn session(&self) -> Option<SessionId> {
        match self {
            Self::Open { session, .. }
            | Self::CreateOffer { session }
            | Self::CreateAnswer { session }
            | Self::SetRemote { session, .. }
            | Self::AddRemoteCandidate { session, .. }
            | Self::EndOfRemoteCandidates { session }
            | Self::SetMute { session, .. }
            | Self::SetVideoEnabled { session, .. }
            | Self::Frame { session, .. }
            | Self::NetOpened { session, .. }
            | Self::NetFailed { session, .. }
            | Self::NetRecv { session, .. }
            | Self::NetClosed { session, .. }
            | Self::GetStats { session }
            | Self::AddLocalCandidate { session, .. }
            | Self::RestartIce { session }
            | Self::LocalGatheringDone { session }
            | Self::Close { session } => Some(*session),
            Self::Shutdown => None,
        }
    }

    /// The shape checks the type system cannot make: sizes, lists, frames, server addresses. The
    /// SDP and candidate *syntax* is the validator's job (`crate::sdp`).
    ///
    /// # Errors
    /// The [`MediaError`] to answer with.
    pub fn validate(&self) -> Result<(), MediaError> {
        match self {
            Self::Open { config, .. } => {
                if !ice_servers_are_sane(&config.ice_servers)
                    || !config
                        .ice_servers
                        .iter()
                        .flat_map(|s| &s.urls)
                        .all(|u| ice_url_is_valid(u))
                {
                    return Err(MediaError::BadCommand);
                }
                Ok(())
            }
            Self::SetRemote { sdp, .. } if sdp.len() > MAX_SIGNAL_BYTES => Err(MediaError::BadSdp),
            Self::AddRemoteCandidate { candidate, .. } if candidate.len() > MAX_CANDIDATE_BYTES => {
                Err(MediaError::BadCandidate)
            }
            Self::AddLocalCandidate { candidate, .. } => {
                // A socket below EXTERNAL_SOCKET_BASE is the process's: only the engine knows
                // whether it is the base of this (server-reflexive) candidate, so it checks that.
                if candidate.len() > MAX_CANDIDATE_BYTES {
                    Err(MediaError::BadCandidate)
                } else {
                    Ok(())
                }
            }
            Self::Frame { frame, .. } => frame.validate(),
            Self::NetRecv { data, .. } if data.len() > MAX_NET_BYTES => Err(MediaError::BadCommand),
            _ => Ok(()),
        }
    }
}

impl Event {
    /// The checks the interface makes on what the process says: a process that parsed hostile
    /// bytes may lie, so every size and shape is checked before it is used.
    ///
    /// # Errors
    /// The [`MediaError`] naming what is wrong; the interface ends the process on it.
    pub fn validate(&self) -> Result<(), MediaError> {
        match self {
            Self::Sdp { sdp, .. } if sdp.len() > MAX_SIGNAL_BYTES => Err(MediaError::BadSdp),
            Self::LocalCandidate { candidate, .. } if candidate.len() > MAX_CANDIDATE_BYTES => {
                Err(MediaError::BadCandidate)
            }
            Self::Frame { frame, .. } => frame.validate(),
            // The process may claim `TransportOnly` at most: end-to-end is a backend's word.
            Self::Security { security, .. } if *security == CallSecurity::EndToEnd => {
                Err(MediaError::BadCommand)
            }
            Self::NetSend { data, .. } if data.len() > MAX_NET_BYTES => Err(MediaError::BadCommand),
            Self::NetOpen {
                target: Some(t), ..
            } if t.port == 0 || !plain_text(&t.host, MAX_HOST_BYTES) => Err(MediaError::BadCommand),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The media fields go over the pipe exactly as a plain `Vec<u8>` did: a process of the last
    /// build and one of this build understand each other.
    #[test]
    fn media_bytes_are_the_same_on_the_pipe_as_a_sequence() {
        #[derive(Serialize, Deserialize)]
        enum OldData {
            Audio {
                pcm: Vec<u8>,
            },
            Video {
                width: u16,
                height: u16,
                i420: Vec<u8>,
            },
        }
        let i420: Vec<u8> = (0..(320 * 180 * 3 / 2)).map(|i| (i % 251) as u8).collect();
        let new = FrameData::Video {
            width: 320,
            height: 180,
            i420: i420.clone(),
        };
        let old = OldData::Video {
            width: 320,
            height: 180,
            i420,
        };
        let bytes = postcard::to_stdvec(&new).unwrap();
        assert_eq!(bytes, postcard::to_stdvec(&old).unwrap());
        assert_eq!(postcard::from_bytes::<FrameData>(&bytes).unwrap(), new);
        let pcm = OldData::Audio { pcm: vec![1, 2, 3] };
        let back: FrameData = postcard::from_bytes(&postcard::to_stdvec(&pcm).unwrap()).unwrap();
        assert_eq!(back, FrameData::Audio { pcm: vec![1, 2, 3] });
        // A length prefix larger than what follows is refused, not allocated.
        assert!(postcard::from_bytes::<FrameData>(&[0, 0xff, 0xff, 0xff, 0x0f, 1]).is_err());
    }

    fn video(w: u16, h: u16, len: usize) -> MediaFrame {
        MediaFrame {
            track: Track::Camera,
            pts_us: 0,
            data: FrameData::Video {
                width: w,
                height: h,
                i420: vec![0; len],
            },
        }
    }

    #[test]
    fn frames_must_match_their_track_and_size() {
        let audio = |n: usize| MediaFrame {
            track: Track::Audio,
            pts_us: 1,
            data: FrameData::Audio { pcm: vec![0; n] },
        };
        for samples in AUDIO_FRAME_SAMPLES {
            assert!(audio(samples * 2).validate().is_ok());
        }
        for bad in [0, 1, 958, 1921, 5762, 100_000] {
            assert_eq!(audio(bad).validate(), Err(MediaError::BadFrame), "{bad}");
        }
        assert!(video(320, 240, 320 * 240 * 3 / 2).validate().is_ok());
        assert!(video(1920, 1080, MAX_VIDEO_FRAME_BYTES).validate().is_ok());
        // Portrait, as a phone sends it.
        assert!(video(1080, 1920, MAX_VIDEO_FRAME_BYTES).validate().is_ok());
        // Wrong length, odd side, too small, too large, too many pixels, zero.
        for (w, h, len) in [
            (320, 240, 10),
            (321, 240, 321 * 240 * 3 / 2),
            (8, 8, 96),
            (1922, 1080, 1922 * 1080 * 3 / 2),
            (1920, 1920, 1920 * 1920 * 3 / 2),
            (0, 0, 0),
            (u16::MAX, u16::MAX, 0),
        ] {
            assert_eq!(
                video(w, h, len).validate(),
                Err(MediaError::BadFrame),
                "{w}x{h}"
            );
        }
        // Audio data on a video track and the other way round.
        let mut f = audio(1920);
        f.track = Track::Screen;
        assert_eq!(f.validate(), Err(MediaError::BadFrame));
        let mut v = video(320, 240, 320 * 240 * 3 / 2);
        v.track = Track::Audio;
        assert_eq!(v.validate(), Err(MediaError::BadFrame));
    }

    #[test]
    fn the_largest_frame_fits_the_frame_limit() {
        const { assert!(MAX_VIDEO_FRAME_BYTES + 1024 < MAX_FRAME_BYTES) };
    }

    #[test]
    fn ice_urls_are_checked_strictly() {
        for ok in [
            "stun:stun.example.invalid:3478",
            "stun:stun.example.invalid",
            "turn:turn.example.invalid:3478?transport=udp",
            "turns:turn.example.invalid:5349?transport=tcp",
            "turn:192.0.2.5:3478",
            "turn:[2001:db8::1]:3478?transport=tcp",
        ] {
            assert!(ice_url_is_valid(ok), "{ok}");
        }
        for bad in [
            "",
            "http://example.invalid",
            "turn:",
            "turn::3478",
            "turn:host:0",
            "turn:host:99999",
            "turn:host:3478?transport=sctp",
            "turn:host:3478?transport=udp&x=1",
            "turn:user@host:3478",
            "turn:host/path",
            "turn:ho st",
            "turn:host\n",
            "stun:[::1",
            "stun:[zz]:1",
            "file:///etc/passwd",
        ] {
            assert!(!ice_url_is_valid(bad), "{bad:?}");
        }
        assert!(!ice_url_is_valid(&format!("stun:{}", "a".repeat(600))));
    }

    #[test]
    fn a_command_with_a_bad_server_list_is_refused() {
        let open = |urls: Vec<String>| Command::Open {
            session: SessionId(1),
            config: SessionConfig {
                kind: CallKind::Audio,
                ice_servers: vec![IceServer {
                    urls,
                    username: None,
                    credential: None,
                }],
                policy: MediaPolicy::default(),
            },
        };
        assert!(
            open(vec!["stun:s.example.invalid:3478".into()])
                .validate()
                .is_ok()
        );
        assert_eq!(
            open(vec!["javascript:alert(1)".into()]).validate(),
            Err(MediaError::BadCommand)
        );
    }

    #[test]
    fn the_process_cannot_claim_end_to_end() {
        let e = Event::Security {
            session: SessionId(1),
            security: CallSecurity::EndToEnd,
        };
        assert!(e.validate().is_err());
        let t = Event::Security {
            session: SessionId(1),
            security: CallSecurity::TransportOnly,
        };
        assert!(t.validate().is_ok());
    }

    #[test]
    fn media_is_not_printed() {
        let f = MediaFrame {
            track: Track::Audio,
            pts_us: 0,
            data: FrameData::Audio { pcm: vec![7; 1920] },
        };
        let text = format!("{f:?}");
        assert!(text.contains("1920 bytes") && !text.contains('7'));
    }
}
