//! The command loop with the synthetic engine and an injected clock: a whole call, the policy,
//! and hostile input. No device, no network, no sleep.

use std::time::{Duration, Instant};

use whinchat_media::proto::{
    Command, EXTERNAL_SOCKET_BASE, Event, FrameData, MAX_SESSIONS, MediaError, MediaFrame,
    MediaPolicy, MediaState, PathKind, SdpKind, SessionConfig, SessionId, SocketId, Track,
};
use whinchat_media::sdp::{CandidateType, validate_candidate, validate_sdp};
use whinchat_media::synthetic::{AUDIO_PERIOD, candidate_type};
use whinchat_media::{MediaServer, SyntheticEngine};
use whinchat_protocol::{CallKind, CallSecurity, IceServer};

const S: SessionId = SessionId(1);

fn servers(stun: bool, turn: bool) -> Vec<IceServer> {
    let mut urls = Vec::new();
    if stun {
        urls.push("stun:stun.example.invalid:3478".to_string());
    }
    if turn {
        urls.push("turn:turn.example.invalid:3478?transport=udp".to_string());
    }
    vec![IceServer {
        urls,
        username: Some("u".into()),
        credential: Some("c".into()),
    }]
}

fn config(kind: CallKind, policy: MediaPolicy) -> SessionConfig {
    SessionConfig {
        kind,
        ice_servers: servers(true, true),
        policy,
    }
}

fn open(server: &mut MediaServer<SyntheticEngine>, s: SessionId, c: SessionConfig, now: Instant) {
    let events = server.handle(
        Command::Open {
            session: s,
            config: c,
        },
        now,
    );
    assert!(
        events.iter().all(|e| !matches!(e, Event::Error { .. })),
        "{events:?}"
    );
}

fn audio_frame() -> MediaFrame {
    MediaFrame {
        track: Track::Audio,
        pts_us: 0,
        data: FrameData::Audio { pcm: vec![0; 1920] },
    }
}

fn camera_frame() -> MediaFrame {
    MediaFrame {
        track: Track::Camera,
        pts_us: 0,
        data: FrameData::Video {
            width: 320,
            height: 240,
            i420: vec![0; 320 * 240 * 3 / 2],
        },
    }
}

fn errors(events: &[Event]) -> Vec<MediaError> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Error { error, .. } => Some(*error),
            _ => None,
        })
        .collect()
}

/// Runs an outgoing call to `Connected` and returns the events of the handshake.
fn connect(server: &mut MediaServer<SyntheticEngine>, now: Instant) -> Vec<Event> {
    let mut all = server.handle(Command::CreateOffer { session: S }, now);
    let answer = all
        .iter()
        .find_map(|e| match e {
            Event::Sdp { sdp, .. } => Some(sdp.clone()),
            _ => None,
        })
        .expect("an offer")
        .replace("a=setup:actpass", "a=setup:active");
    all.extend(server.handle(
        Command::SetRemote {
            session: S,
            kind: SdpKind::Answer,
            sdp: answer,
        },
        now,
    ));
    all.extend(server.handle(
        Command::AddRemoteCandidate {
            session: S,
            candidate: "candidate:9 1 udp 2130706431 192.0.2.99 40000 typ host".into(),
        },
        now,
    ));
    all
}

fn stats(
    server: &mut MediaServer<SyntheticEngine>,
    now: Instant,
) -> whinchat_media::proto::MediaStats {
    server
        .handle(Command::GetStats { session: S }, now)
        .into_iter()
        .find_map(|e| match e {
            Event::Stats { stats, .. } => Some(stats),
            _ => None,
        })
        .expect("stats")
}

#[test]
fn an_outgoing_call_goes_from_the_offer_to_media() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Audio, MediaPolicy::default()),
        t0,
    );
    let events = connect(&mut server, t0);

    // The offer passes our own validator, so a peer's engine would accept what we send.
    let offer = events
        .iter()
        .find_map(|e| match e {
            Event::Sdp {
                kind: SdpKind::Offer,
                sdp,
                ..
            } => Some(sdp),
            _ => None,
        })
        .unwrap();
    let info = validate_sdp(offer).unwrap();
    assert_eq!((info.audio, info.video), (1, 0));

    let kinds: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::LocalCandidate { candidate, .. } => candidate_type(candidate),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            CandidateType::Host,
            CandidateType::Srflx,
            CandidateType::Relay
        ]
    );
    for e in &events {
        if let Event::LocalCandidate { candidate, .. } = e {
            assert!(validate_candidate(candidate).is_ok());
        }
    }
    assert!(events.contains(&Event::EndOfLocalCandidates { session: S }));
    let states: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::State { state, .. } => Some(*state),
            _ => None,
        })
        .collect();
    assert_eq!(
        states,
        [
            MediaState::Gathering,
            MediaState::Checking,
            MediaState::Connected
        ]
    );
    // DTLS-SRTP through the engine is transport protection; never end to end.
    assert!(events.contains(&Event::Security {
        session: S,
        security: CallSecurity::TransportOnly
    }));
    assert_eq!(stats(&mut server, t0).path, Some(PathKind::Direct));
}

#[test]
fn the_remote_voice_arrives_on_the_clock_and_a_stall_does_not_flood() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Audio, MediaPolicy::default()),
        t0,
    );
    connect(&mut server, t0);
    let frames = |events: Vec<Event>| {
        events
            .into_iter()
            .filter(|e| matches!(e, Event::Frame { .. }))
            .count()
    };
    assert_eq!(frames(server.tick(t0)), 1);
    assert_eq!(frames(server.tick(t0 + AUDIO_PERIOD / 2)), 0);
    assert_eq!(frames(server.tick(t0 + AUDIO_PERIOD)), 1);
    // 100 ms later: five frames at most (a catch-up), then it is back on the clock.
    let late = t0 + Duration::from_millis(3000);
    assert_eq!(frames(server.tick(late)), 5);
    assert_eq!(frames(server.tick(late + Duration::from_millis(1))), 0);
    assert!(server.next_deadline().is_some());
}

#[test]
fn an_incoming_call_is_answered() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Video, MediaPolicy::default()),
        t0,
    );
    // An answer before an offer is a state error, not a panic.
    assert_eq!(
        errors(&server.handle(Command::CreateAnswer { session: S }, t0)),
        [MediaError::BadState]
    );
    let offer = connect_offer_text();
    let ev = server.handle(
        Command::SetRemote {
            session: S,
            kind: SdpKind::Offer,
            sdp: offer,
        },
        t0,
    );
    assert!(errors(&ev).is_empty(), "{ev:?}");
    let ev = server.handle(Command::CreateAnswer { session: S }, t0);
    let answer = ev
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
    let info = validate_sdp(&answer).unwrap();
    assert_eq!((info.audio, info.video), (1, 1));
    // The candidate of the offerer completes the route.
    let ev = server.handle(Command::EndOfRemoteCandidates { session: S }, t0);
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::State {
            state: MediaState::Connected,
            ..
        }
    )));
}

fn connect_offer_text() -> String {
    let mut s = MediaServer::new(SyntheticEngine::new());
    let t0 = Instant::now();
    open(
        &mut s,
        SessionId(9),
        config(CallKind::Video, MediaPolicy::default()),
        t0,
    );
    s.handle(
        Command::CreateOffer {
            session: SessionId(9),
        },
        t0,
    )
    .into_iter()
    .find_map(|e| match e {
        Event::Sdp { sdp, .. } => Some(sdp),
        _ => None,
    })
    .unwrap()
}

#[test]
fn mute_and_video_off_stop_what_is_sent_and_count_the_drops() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Video, MediaPolicy::default()),
        t0,
    );
    connect(&mut server, t0);
    let send = |server: &mut MediaServer<SyntheticEngine>, f: MediaFrame, t| {
        server.handle(
            Command::Frame {
                session: S,
                frame: f,
            },
            t,
        )
    };
    // Spaced out so the rate limit does not interfere.
    let at = |n: u64| t0 + Duration::from_millis(50 * n);
    assert!(errors(&send(&mut server, audio_frame(), at(1))).is_empty());
    assert!(errors(&send(&mut server, camera_frame(), at(2))).is_empty());
    server.handle(
        Command::SetMute {
            session: S,
            muted: true,
        },
        at(2),
    );
    send(&mut server, audio_frame(), at(3));
    server.handle(
        Command::SetVideoEnabled {
            session: S,
            enabled: false,
        },
        at(3),
    );
    send(&mut server, camera_frame(), at(4));
    let t = at(4);
    let st = stats(&mut server, t);
    assert_eq!((st.audio_frames_sent, st.video_frames_sent), (1, 1));
    assert_eq!(st.frames_dropped, 2);
    assert_eq!(st.bytes_sent, 1920 + 320 * 240 * 3 / 2);
}

#[test]
fn hide_my_address_means_relay_candidates_only_and_a_relay_path() {
    let t0 = Instant::now();
    let policy = MediaPolicy {
        relay_only: true,
        ..MediaPolicy::default()
    };
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(&mut server, S, config(CallKind::Audio, policy), t0);
    let events = connect(&mut server, t0);
    let kinds: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::LocalCandidate { candidate, .. } => candidate_type(candidate),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, [CandidateType::Relay]);
    assert_eq!(stats(&mut server, t0).path, Some(PathKind::Relay));
}

#[test]
fn hide_my_address_without_a_relay_server_blocks_the_call() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    let mut c = config(
        CallKind::Audio,
        MediaPolicy {
            relay_only: true,
            ..MediaPolicy::default()
        },
    );
    c.ice_servers = servers(true, false);
    open(&mut server, S, c, t0);
    let ev = server.handle(Command::CreateOffer { session: S }, t0);
    assert_eq!(errors(&ev), [MediaError::NetworkBlocked]);
    assert!(ev.contains(&Event::State {
        session: S,
        state: MediaState::Failed
    }));
    assert!(
        !ev.iter()
            .any(|e| matches!(e, Event::Sdp { .. } | Event::LocalCandidate { .. }))
    );
}

#[test]
fn policy_forbids_video_and_screen() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    let no_video = MediaPolicy {
        allow_video: false,
        ..MediaPolicy::default()
    };
    let ev = server.handle(
        Command::Open {
            session: S,
            config: config(CallKind::Video, no_video),
        },
        t0,
    );
    assert_eq!(errors(&ev), [MediaError::PolicyViolation]);
    assert_eq!(server.session_count(), 0);
    // An audio call with video not allowed cannot switch video on.
    open(&mut server, S, config(CallKind::Audio, no_video), t0);
    let ev = server.handle(
        Command::SetVideoEnabled {
            session: S,
            enabled: true,
        },
        t0,
    );
    assert_eq!(errors(&ev), [MediaError::PolicyViolation]);
    // Screen frames need `allow_screen`.
    let screen = MediaFrame {
        track: Track::Screen,
        ..camera_frame()
    };
    let ev = server.handle(
        Command::Frame {
            session: S,
            frame: screen,
        },
        t0,
    );
    assert_eq!(errors(&ev), [MediaError::PolicyViolation]);
}

#[test]
fn hostile_input_is_refused_before_the_engine_sees_it() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Audio, MediaPolicy::default()),
        t0,
    );
    server.handle(Command::CreateOffer { session: S }, t0);
    let set = |sdp: String| Command::SetRemote {
        session: S,
        kind: SdpKind::Answer,
        sdp,
    };
    for bad in [
        String::new(),
        "x".repeat(70_000),
        "v=0\r\nm=audio 9 RTP/AVP 0\r\n".to_string(),
        "v=0\r\ns=\u{0}\r\n".to_string(),
    ] {
        assert_eq!(errors(&server.handle(set(bad), t0)), [MediaError::BadSdp]);
    }
    for bad in [
        "candidate:1 1 udp 1 127.0.0.1 9 typ host",
        "candidate:1 1 udp 1 169.254.169.254 80 typ host",
        "candidate:1 1 udp 1 192.0.2.1 0 typ host",
        "not a candidate",
        &"c".repeat(600),
    ] {
        let ev = server.handle(
            Command::AddRemoteCandidate {
                session: S,
                candidate: bad.to_string(),
            },
            t0,
        );
        assert!(
            matches!(errors(&ev)[..], [MediaError::BadCandidate]),
            "{bad}: {ev:?}"
        );
    }
    // Nothing of that connected the call.
    assert!(
        !server
            .handle(Command::GetStats { session: S }, t0)
            .iter()
            .any(|e| matches!(
                e,
                Event::State {
                    state: MediaState::Connected,
                    ..
                }
            ))
    );
    // Frames of the wrong shape.
    for f in [
        MediaFrame {
            track: Track::Audio,
            pts_us: 0,
            data: FrameData::Audio { pcm: vec![0; 7] },
        },
        MediaFrame {
            track: Track::Camera,
            pts_us: 0,
            data: FrameData::Audio { pcm: vec![0; 1920] },
        },
        MediaFrame {
            track: Track::Camera,
            pts_us: 0,
            data: FrameData::Video {
                width: 65535,
                height: 65535,
                i420: vec![],
            },
        },
    ] {
        let ev = server.handle(
            Command::Frame {
                session: S,
                frame: f,
            },
            t0,
        );
        assert_eq!(errors(&ev), [MediaError::BadFrame]);
    }
    // Unknown sessions and double opens.
    let ghost = SessionId(77);
    for c in [
        Command::CreateOffer { session: ghost },
        Command::SetMute {
            session: ghost,
            muted: true,
        },
        Command::Close { session: ghost },
        Command::GetStats { session: ghost },
    ] {
        assert_eq!(errors(&server.handle(c, t0)), [MediaError::UnknownSession]);
    }
    let again = server.handle(
        Command::Open {
            session: S,
            config: config(CallKind::Audio, MediaPolicy::default()),
        },
        t0,
    );
    assert_eq!(errors(&again), [MediaError::SessionExists]);
}

#[test]
fn the_number_of_sessions_is_bounded() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    for i in 0..MAX_SESSIONS {
        open(
            &mut server,
            SessionId(i as u32),
            config(CallKind::Audio, MediaPolicy::default()),
            t0,
        );
    }
    let ev = server.handle(
        Command::Open {
            session: SessionId(1000),
            config: config(CallKind::Audio, MediaPolicy::default()),
        },
        t0,
    );
    assert_eq!(errors(&ev), [MediaError::TooManySessions]);
    // Closing one makes room.
    server.handle(
        Command::Close {
            session: SessionId(0),
        },
        t0,
    );
    assert_eq!(server.session_count(), MAX_SESSIONS - 1);
}

#[test]
fn a_flood_of_frames_is_dropped_not_queued() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Audio, MediaPolicy::default()),
        t0,
    );
    connect(&mut server, t0);
    // 1000 frames in the same instant: the burst gets through, the rest is dropped.
    for _ in 0..1000 {
        let ev = server.handle(
            Command::Frame {
                session: S,
                frame: audio_frame(),
            },
            t0,
        );
        assert!(errors(&ev).is_empty());
    }
    let st = stats(&mut server, t0);
    assert_eq!(st.audio_frames_sent, 10);
    assert_eq!(st.frames_dropped, 990);
    // One second later the bucket is full again, up to its burst.
    for _ in 0..50 {
        server.handle(
            Command::Frame {
                session: S,
                frame: audio_frame(),
            },
            t0 + Duration::from_secs(1),
        );
    }
    assert_eq!(
        stats(&mut server, t0 + Duration::from_secs(1)).audio_frames_sent,
        20
    );
}

#[test]
fn losing_and_regaining_the_route_is_reported_and_stops_and_restarts_media() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Audio, MediaPolicy::default()),
        t0,
    );
    connect(&mut server, t0);
    server.engine_mut().lose_route(S);
    let ev = server.tick(t0 + Duration::from_secs(1));
    assert!(ev.contains(&Event::State {
        session: S,
        state: MediaState::Disconnected
    }));
    assert!(!ev.iter().any(|e| matches!(e, Event::Frame { .. })));
    // Frames from the microphone while the route is down are dropped, not sent.
    server.handle(
        Command::Frame {
            session: S,
            frame: audio_frame(),
        },
        t0 + Duration::from_secs(1),
    );
    assert_eq!(stats(&mut server, t0).audio_frames_sent, 0);
    let back = t0 + Duration::from_secs(2);
    server.engine_mut().restore_route(S, back);
    let ev = server.tick(back);
    assert!(ev.contains(&Event::State {
        session: S,
        state: MediaState::Connected
    }));
    assert!(ev.iter().any(|e| matches!(e, Event::Frame { .. })));
}

#[test]
fn closing_a_session_forgets_it() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Audio, MediaPolicy::default()),
        t0,
    );
    connect(&mut server, t0);
    let ev = server.handle(Command::Close { session: S }, t0);
    assert!(ev.contains(&Event::State {
        session: S,
        state: MediaState::Closed
    }));
    assert_eq!(server.session_count(), 0);
    assert!(!server.engine().has_session(S));
    assert_eq!(server.next_deadline(), None);
    server.handle(Command::Shutdown, t0);
    assert!(server.is_shutdown());
}

#[test]
fn the_sample_sdp_and_candidate_pass_the_validators() {
    use whinchat_media::proto::SdpKind;
    use whinchat_media::sdp::{validate_candidate, validate_sdp};
    use whinchat_media::synthetic::{SAMPLE_CANDIDATE, sample_sdp};
    for kind in [SdpKind::Offer, SdpKind::Answer] {
        for video in [false, true] {
            assert!(
                validate_sdp(&sample_sdp(kind, video)).is_ok(),
                "{kind:?} {video}"
            );
        }
    }
    assert!(validate_candidate(SAMPLE_CANDIDATE).is_ok());
}

const RELAY: &str =
    "candidate:3 1 udp 16777215 203.0.113.5 50002 typ relay raddr 198.51.100.7 rport 50001";

fn add_local(socket: u32, candidate: &str) -> Command {
    Command::AddLocalCandidate {
        session: S,
        socket: SocketId(socket),
        candidate: candidate.into(),
    }
}

#[test]
fn a_candidate_the_interface_gathered_is_checked_and_signalled() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Audio, MediaPolicy::default()),
        t0,
    );
    // The interface's socket numbers start at EXTERNAL_SOCKET_BASE; below it is the process's.
    let ev = server.handle(add_local(EXTERNAL_SOCKET_BASE - 1, RELAY), t0);
    assert_eq!(errors(&ev), [MediaError::BadCommand]);
    // A line that is not a candidate, a forbidden address, an oversized line.
    for bad in [
        "garbage",
        "candidate:3 1 udp 1 127.0.0.1 5000 typ relay",
        "candidate:3 1 udp 1 203.0.113.5 0 typ relay",
        &"a".repeat(600),
    ] {
        let ev = server.handle(add_local(EXTERNAL_SOCKET_BASE, bad), t0);
        assert_eq!(errors(&ev), [MediaError::BadCandidate], "{bad}");
    }
    let ev = server.handle(add_local(EXTERNAL_SOCKET_BASE, RELAY), t0);
    assert_eq!(
        ev,
        [Event::LocalCandidate {
            session: S,
            candidate: RELAY.into()
        }]
    );
    // Unknown session.
    let ev = server.handle(
        Command::AddLocalCandidate {
            session: SessionId(9),
            socket: SocketId(EXTERNAL_SOCKET_BASE),
            candidate: RELAY.into(),
        },
        t0,
    );
    assert_eq!(errors(&ev), [MediaError::UnknownSession]);
}

#[test]
fn hide_my_address_refuses_a_gathered_candidate_that_is_not_relayed() {
    let t0 = Instant::now();
    let policy = MediaPolicy {
        relay_only: true,
        ..MediaPolicy::default()
    };
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(&mut server, S, config(CallKind::Audio, policy), t0);
    for line in [
        "candidate:1 1 udp 2130706431 192.0.2.10 50000 typ host",
        "candidate:2 1 udp 1694498815 198.51.100.7 50001 typ srflx raddr 192.0.2.10 rport 50000",
    ] {
        let ev = server.handle(add_local(EXTERNAL_SOCKET_BASE, line), t0);
        assert_eq!(errors(&ev), [MediaError::PolicyViolation], "{line}");
    }
    let ev = server.handle(add_local(EXTERNAL_SOCKET_BASE, RELAY), t0);
    assert!(errors(&ev).is_empty());
}

#[test]
fn restarting_ice_makes_a_new_offer_and_needs_a_negotiated_session() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Audio, MediaPolicy::default()),
        t0,
    );
    let ev = server.handle(Command::RestartIce { session: S }, t0);
    assert_eq!(errors(&ev), [MediaError::BadState]);
    connect(&mut server, t0);
    let ev = server.handle(Command::RestartIce { session: S }, t0);
    assert!(errors(&ev).is_empty(), "{ev:?}");
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::Sdp {
            kind: SdpKind::Offer,
            ..
        }
    )));
}

#[test]
fn an_answered_session_takes_a_new_offer_and_answers_again() {
    let t0 = Instant::now();
    let mut server = MediaServer::new(SyntheticEngine::new());
    open(
        &mut server,
        S,
        config(CallKind::Audio, MediaPolicy::default()),
        t0,
    );
    let offer = connect_offer_text();
    for round in 0..2 {
        let ev = server.handle(
            Command::SetRemote {
                session: S,
                kind: SdpKind::Offer,
                sdp: offer.clone(),
            },
            t0,
        );
        assert!(errors(&ev).is_empty(), "round {round}: {ev:?}");
        let ev = server.handle(Command::CreateAnswer { session: S }, t0);
        assert!(errors(&ev).is_empty(), "round {round}: {ev:?}");
        assert!(ev.iter().any(|e| matches!(
            e,
            Event::Sdp {
                kind: SdpKind::Answer,
                ..
            }
        )));
    }
}
