//! The fuzz seeds are real messages of the current protocol: they decode, so a change of the
//! protocol that leaves them behind is noticed here and not by a fuzz run that silently starts
//! from nothing. `WHINCHAT_WRITE_SEEDS=1 cargo test -p whinchat-media --test seeds` rewrites them.

use std::path::PathBuf;

use whinchat_media::frame::{decode_command, decode_event, encode};
use whinchat_media::proto::{
    Command, EXTERNAL_SOCKET_BASE, Event, FrameData, MediaFrame, MediaPolicy, MediaState,
    NetTarget, NetTransport, SdpKind, SessionConfig, SessionId, SocketId, Track,
};
use whinchat_protocol::{CallKind, CallSecurity, IceServer};

const S: SessionId = SessionId(1);
const FP: &str = "a=fingerprint:sha-256 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF";

fn dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/seeds")
        .join(name)
}

fn commands() -> Vec<(&'static str, Command)> {
    vec![
        (
            "open",
            Command::Open {
                session: S,
                config: SessionConfig {
                    kind: CallKind::Video,
                    ice_servers: vec![IceServer {
                        urls: vec![
                            "stun:stun.example.invalid:3478".into(),
                            "turns:turn.example.invalid:5349?transport=tcp".into(),
                        ],
                        username: Some("user".into()),
                        credential: Some("secret".into()),
                    }],
                    policy: MediaPolicy::default(),
                },
            },
        ),
        ("create_offer", Command::CreateOffer { session: S }),
        (
            "set_remote",
            Command::SetRemote {
                session: S,
                kind: SdpKind::Answer,
                sdp: "v=0\r\ns=-\r\n".into(),
            },
        ),
        (
            "candidate",
            Command::AddRemoteCandidate {
                session: S,
                candidate: "candidate:1 1 udp 2130706431 192.0.2.10 50000 typ host".into(),
            },
        ),
        (
            "audio_frame",
            Command::Frame {
                session: S,
                frame: MediaFrame {
                    track: Track::Audio,
                    pts_us: 20_000,
                    data: FrameData::Audio { pcm: vec![0; 1920] },
                },
            },
        ),
        (
            "net_recv",
            Command::NetRecv {
                session: S,
                socket: SocketId(3),
                from: Some("192.0.2.1:3478".parse().unwrap()),
                data: vec![0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42],
            },
        ),
        (
            "set_mute",
            Command::SetMute {
                session: S,
                muted: true,
            },
        ),
        (
            "add_local_candidate",
            Command::AddLocalCandidate {
                session: S,
                socket: SocketId(EXTERNAL_SOCKET_BASE),
                candidate: "candidate:3 1 udp 16777215 203.0.113.5 50002 typ relay raddr 198.51.100.7 rport 50001"
                    .into(),
            },
        ),
        ("restart_ice", Command::RestartIce { session: S }),
        ("gathering_done", Command::LocalGatheringDone { session: S }),
        ("shutdown", Command::Shutdown),
    ]
}

fn events() -> Vec<(&'static str, Event)> {
    vec![
        (
            "sdp",
            Event::Sdp {
                session: S,
                kind: SdpKind::Offer,
                sdp: format!("v=0\r\ns=-\r\n{FP}\r\n"),
            },
        ),
        (
            "candidate",
            Event::LocalCandidate {
                session: S,
                candidate: "candidate:3 1 udp 16777215 203.0.113.5 50002 typ relay".into(),
            },
        ),
        (
            "state",
            Event::State {
                session: S,
                state: MediaState::Connected,
            },
        ),
        (
            "security",
            Event::Security {
                session: S,
                security: CallSecurity::TransportOnly,
            },
        ),
        (
            "net_open",
            Event::NetOpen {
                session: S,
                socket: SocketId(3),
                transport: NetTransport::TcpTls,
                target: Some(NetTarget {
                    host: "turn.example.invalid".into(),
                    port: 5349,
                }),
            },
        ),
        (
            "net_send",
            Event::NetSend {
                session: S,
                socket: SocketId(3),
                to: Some("192.0.2.1:3478".parse().unwrap()),
                data: vec![1, 2, 3],
            },
        ),
    ]
}

#[test]
fn the_seeds_are_current() {
    let write = std::env::var_os("WHINCHAT_WRITE_SEEDS").is_some();
    for (target, files) in [("media_ipc", true), ("media_sdp", false)] {
        let d = dir(target);
        if files && write {
            std::fs::create_dir_all(&d).unwrap();
            for (name, c) in commands() {
                std::fs::write(d.join(format!("command_{name}.bin")), encode(&c).unwrap()).unwrap();
            }
            for (name, e) in events() {
                std::fs::write(d.join(format!("event_{name}.bin")), encode(&e).unwrap()).unwrap();
            }
        }
        let entries: Vec<_> = std::fs::read_dir(&d)
            .unwrap_or_else(|e| panic!("{}: {e}", d.display()))
            .map(|e| e.unwrap().path())
            .collect();
        assert!(entries.len() >= 4, "{target}: {} seeds", entries.len());
        if target == "media_ipc" {
            for p in entries {
                let bytes = std::fs::read(&p).unwrap();
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                if name.starts_with("command_") {
                    assert!(decode_command(&bytes).is_ok(), "{name}");
                } else if name.starts_with("event_") {
                    assert!(decode_event(&bytes).is_ok(), "{name}");
                }
            }
        }
    }
}

/// The seeds of `media_video`: a real stream of our encoder (a keyframe and inter frames, with a
/// gap) in the target's framing, and one input for str0m's depacketizer. Each stream seed must
/// make at least one picture, so the decoder is reached from the start.
#[cfg(feature = "webrtc")]
#[test]
fn the_video_seeds_are_current() {
    use std::time::{Duration, Instant};
    use whinchat_media::video::{Received, VideoReceiver, VideoSender};

    let d = dir("media_video");
    if std::env::var_os("WHINCHAT_WRITE_SEEDS").is_some() {
        std::fs::create_dir_all(&d).unwrap();
        let mut sender = VideoSender::new();
        sender.set_estimate(1_000_000);
        let (w, h) = (64u32, 48u32);
        let mut frames = Vec::new();
        for t in 0..4u32 {
            let mut i420 = vec![128u8; (w * h * 3 / 2) as usize];
            for (n, v) in i420[..(w * h) as usize].iter_mut().enumerate() {
                *v = ((n as u32 / 4 + t * 9) % 220) as u8;
            }
            if let Some(f) = sender
                .encode(Track::Camera, w, h, &i420, u64::from(t) * 40_000)
                .unwrap()
            {
                frames.push(f.data);
            }
        }
        let framed = |list: &[(u8, &Vec<u8>)]| {
            let mut out = vec![1u8];
            for (flags, f) in list {
                out.push(*flags);
                out.extend_from_slice(&(f.len() as u16).to_le_bytes());
                out.extend_from_slice(f);
            }
            out
        };
        let all: Vec<(u8, &Vec<u8>)> = frames.iter().map(|f| (81u8, f)).collect();
        std::fs::write(d.join("stream.bin"), framed(&all)).unwrap();
        let gap = vec![(81u8, &frames[0]), (80u8, &frames[2]), (81u8, &frames[0])];
        std::fs::write(d.join("gap.bin"), framed(&gap)).unwrap();
        std::fs::write(d.join("keyframe.bin"), framed(&all[..1])).unwrap();
        let mut depack = vec![0u8];
        depack.extend((0..200u32).map(|i| (i * 37 % 256) as u8));
        std::fs::write(d.join("depack.bin"), depack).unwrap();
    }
    let mut seeds = 0;
    for p in std::fs::read_dir(&d).unwrap() {
        let bytes = std::fs::read(p.unwrap().path()).unwrap();
        seeds += 1;
        if bytes[0] % 4 == 0 {
            continue;
        }
        let now = Instant::now();
        let mut r = VideoReceiver::new(now);
        let mut rest = &bytes[1..];
        let mut pictures = 0;
        while let [flags, a, b, tail @ ..] = rest {
            let len = usize::from(u16::from_le_bytes([*a, *b]));
            let (frame, next) = tail.split_at(len);
            rest = next;
            let at = now + Duration::from_millis(u64::from(*flags >> 1));
            if matches!(r.push(frame, flags & 1 == 1, at), Received::Picture(_)) {
                pictures += 1;
            }
        }
        assert!(pictures > 0, "a stream seed that shows nothing");
    }
    assert!(seeds >= 4, "{seeds} seeds");
}
