//! Calls in the hub: the state of a call follows the backend's events and the person's
//! commands, the media comes from the synthetic engine (no device, no network), and the
//! organisation's policy and the backend's abilities are asked before anything starts.

use std::time::Duration;

use whinchat_media::proto::SdpKind;
use whinchat_media::synthetic::{SAMPLE_CANDIDATE, sample_sdp};
use whinchat_protocol::{
    Block, CallDirection, CallError, CallEvent, CallId, CallInfo, CallKind, CallNotice,
    CallSecurity, CallSignal, CallState, EndReason, NoticeKind, RemoteEvent,
};

use super::*;
use crate::core::CallCommand;
use crate::core::calls::{CallsConfig, LogOutcome, MediaMode, Timeouts};

mod hideip;
mod netchange;
mod restart;

const KEY: &str = "corp:p1";

fn cfg(media: MediaMode, timeouts: Timeouts) -> CallsConfig {
    CallsConfig {
        media,
        timeouts,
        // The rules of these tests are the open ones, whatever the environment says.
        net: crate::core::hub::calls_net::NetSetup {
            egress: Some(whinchat_plugin_net::Egress::new(
                whinchat_tls::netconf::NetConf {
                    proxy: whinchat_tls::netconf::ProxyMode::Direct,
                    ..whinchat_tls::netconf::NetConf::default()
                },
                None,
                Vec::new(),
            )),
            ..crate::core::hub::calls_net::NetSetup::default()
        },
        ..CallsConfig::default()
    }
}

/// Timers far away: a test that is not about a timer never meets one.
fn slow() -> Timeouts {
    Timeouts {
        ring: Duration::from_secs(300),
        calling: Duration::from_secs(300),
        connecting: Duration::from_secs(300),
        reconnecting: Duration::from_secs(300),
        ice_restart: Duration::from_secs(300),
    }
}

async fn up(name: &str, media: MediaMode, timeouts: Timeouts) -> (Harness, Arc<Fake>) {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with(name, &factory, |c, _| c.calls = cfg(media, timeouts));
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    (h, f)
}

fn incoming(id: &str, kind: CallKind) -> CallInfo {
    CallInfo {
        id: CallId(id.into()),
        conversation: ConversationId("c1".into()),
        direction: CallDirection::Incoming,
        kind,
        peer: "Peer".into(),
        group: false,
        security: CallSecurity::None,
    }
}

fn call_event(f: &Fake, e: CallEvent) {
    f.emit(Event::Call(e));
}

fn start_call(h: &Harness, kind: CallKind) {
    h.send(Command::Call(CallCommand::Start {
        account: KEY.into(),
        conversation: "c1".into(),
        kind,
    }));
}

fn cmd(h: &Harness, c: CallCommand) {
    h.send(Command::Call(c));
}

fn state_of(h: &Harness) -> Option<CallState> {
    h.core.calls_view().calls.first().map(|c| c.state)
}

fn log_outcomes(h: &Harness) -> Vec<LogOutcome> {
    h.core.calls_view().log.iter().map(|l| l.outcome).collect()
}

fn noted(f: &Fake, what: &str) -> bool {
    f.calls().iter().any(|c| c.starts_with(what))
}

/// What the backend of an outgoing call gets to send, and the peer's side of it: the answer and
/// the end of its candidates.
async fn connect_outgoing(h: &Harness, f: &Fake, id: &str) {
    until_ok("the offer went out", || {
        f.signals_out
            .lock()
            .unwrap()
            .iter()
            .any(|s| matches!(s, CallSignal::Offer(_)))
    })
    .await;
    call_event(
        f,
        CallEvent::Remote {
            call: CallId(id.into()),
            event: RemoteEvent::Accepted,
        },
    );
    until_ok("connecting", || state_of(h) == Some(CallState::Connecting)).await;
    call_event(
        f,
        CallEvent::Signal {
            call: CallId(id.into()),
            peer: String::new(),
            signal: CallSignal::Answer(sample_sdp(SdpKind::Answer, false)),
        },
    );
    call_event(
        f,
        CallEvent::Signal {
            call: CallId(id.into()),
            peer: String::new(),
            signal: CallSignal::Candidate(SAMPLE_CANDIDATE.into()),
        },
    );
    call_event(
        f,
        CallEvent::Signal {
            call: CallId(id.into()),
            peer: String::new(),
            signal: CallSignal::EndOfCandidates,
        },
    );
    until_ok("active", || state_of(h) == Some(CallState::Active)).await;
}

#[tokio::test]
async fn an_outgoing_call_rings_connects_and_ends_with_a_hangup() {
    let (h, f) = up("calls-out", MediaMode::Synthetic, slow()).await;
    start_call(&h, CallKind::Audio);
    until_ok("calling", || state_of(&h) == Some(CallState::Calling)).await;
    assert!(noted(&f, "start_call c1 Audio"));
    assert!(noted(&f, "call_ice_servers"));
    // The offer and the candidates travel through the backend, to the one other side.
    until_ok("candidates sent", || {
        f.signals_out
            .lock()
            .unwrap()
            .iter()
            .any(|s| matches!(s, CallSignal::EndOfCandidates))
    })
    .await;
    assert!(
        f.calls()
            .iter()
            .any(|c| c == "send_call_signal out-1 peer=\"\"")
    );
    connect_outgoing(&h, &f, "out-1").await;
    let row = h.core.calls_view().calls[0].clone();
    assert_eq!(row.direction, CallDirection::Outgoing);
    // Encrypted between the devices and the service, not end to end: only what was negotiated.
    assert_eq!(row.security, CallSecurity::TransportOnly);
    cmd(
        &h,
        CallCommand::Hangup {
            account: KEY.into(),
            call: "out-1".into(),
        },
    );
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    assert_eq!(log_outcomes(&h), vec![LogOutcome::Ended(EndReason::Hangup)]);
    assert!(noted(&f, "hangup out-1"));
}

#[tokio::test]
async fn a_datagram_larger_than_the_media_process_takes_does_not_end_the_call() {
    use crate::core::hub::calls_net::NetMsg;
    use whinchat_media::proto::{MAX_NET_BYTES, SessionId, SocketId};
    let (h, f) = up("calls-big-datagram", MediaMode::Synthetic, slow()).await;
    start_call(&h, CallKind::Audio);
    connect_outgoing(&h, &f, "out-1").await;
    // Up to 64 KiB arrive at a socket of the pump (IP fragments, a TURN frame).
    h.core.calls_inject_net(NetMsg::Recv {
        session: SessionId(1),
        socket: SocketId(1),
        from: Some("203.0.113.9:4000".parse().unwrap()),
        data: vec![0; MAX_NET_BYTES + 8000],
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        state_of(&h),
        Some(CallState::Active),
        "{:?}",
        log_outcomes(&h)
    );
}

#[tokio::test]
async fn an_ice_address_the_media_process_cannot_read_leaves_the_others_and_the_call() {
    let (h, f) = up("calls-bad-ice-url", MediaMode::Synthetic, slow()).await;
    // Valid by RFC 7065 (the transport is case-insensitive), not in the form the process takes.
    *f.ice.lock().unwrap() = vec![whinchat_protocol::IceServer {
        urls: vec![
            "stun:stun.example.invalid:3478".into(),
            "turn:turn.example.invalid:3478?transport=UDP".into(),
        ],
        username: Some("user".into()),
        credential: Some("secret".into()),
    }];
    start_call(&h, CallKind::Audio);
    connect_outgoing(&h, &f, "out-1").await;
}

#[tokio::test]
async fn an_incoming_call_holds_the_offer_until_it_is_answered() {
    let (h, f) = up("calls-in", MediaMode::Synthetic, slow()).await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("ringing", || state_of(&h) == Some(CallState::Ringing)).await;
    // The offer arrives while it rings: no media exists yet and nothing is answered.
    for signal in [
        CallSignal::Offer(sample_sdp(SdpKind::Offer, false)),
        CallSignal::Candidate(SAMPLE_CANDIDATE.into()),
        CallSignal::EndOfCandidates,
    ] {
        call_event(
            &f,
            CallEvent::Signal {
                call: CallId("in-1".into()),
                peer: "Peer".into(),
                signal,
            },
        );
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(f.signals_out.lock().unwrap().is_empty());
    assert!(!noted(&f, "call_ice_servers"), "no media before the answer");
    cmd(
        &h,
        CallCommand::Accept {
            account: KEY.into(),
            call: "in-1".into(),
            kind: CallKind::Audio,
        },
    );
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    assert!(noted(&f, "accept_call in-1 Audio"));
    assert!(
        f.signals_out
            .lock()
            .unwrap()
            .iter()
            .any(|s| matches!(s, CallSignal::Answer(_)))
    );
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("in-1".into()),
            event: RemoteEvent::Hangup,
        },
    );
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    assert_eq!(log_outcomes(&h), vec![LogOutcome::Ended(EndReason::Hangup)]);
    // The other side ended it: nobody is told again.
    assert!(!noted(&f, "hangup"));
}

#[tokio::test]
async fn declining_tells_the_backend_and_is_logged() {
    let (h, f) = up("calls-decline", MediaMode::Synthetic, slow()).await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Video)));
    until_ok("ringing", || state_of(&h) == Some(CallState::Ringing)).await;
    cmd(
        &h,
        CallCommand::Decline {
            account: KEY.into(),
            call: "in-1".into(),
        },
    );
    until_ok("logged", || !h.core.calls_view().log.is_empty()).await;
    assert_eq!(
        log_outcomes(&h),
        vec![LogOutcome::Ended(EndReason::Declined)]
    );
    assert!(noted(&f, "decline_call in-1"));
    assert!(h.core.calls_view().calls.is_empty());
}

#[tokio::test]
async fn a_call_nobody_answers_is_missed_and_the_backend_is_not_told() {
    let t = Timeouts {
        ring: Duration::from_millis(40),
        ..slow()
    };
    let (h, f) = up("calls-missed", MediaMode::Synthetic, t).await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("missed", || log_outcomes(&h) == vec![LogOutcome::Missed]).await;
    assert!(h.core.calls_view().calls.is_empty());
    assert!(!noted(&f, "decline_call") && !noted(&f, "hangup"));
}

#[tokio::test]
async fn an_outgoing_call_that_is_not_answered_times_out_and_is_hung_up() {
    let t = Timeouts {
        calling: Duration::from_millis(60),
        ..slow()
    };
    let (h, f) = up("calls-timeout", MediaMode::Synthetic, t).await;
    start_call(&h, CallKind::Audio);
    until_ok("timed out", || {
        log_outcomes(&h) == vec![LogOutcome::Ended(EndReason::Timeout)]
    })
    .await;
    assert!(noted(&f, "hangup out-1"));
}

#[tokio::test]
async fn a_remote_hangup_while_it_rings_is_a_missed_call() {
    let (h, f) = up("calls-remote-hangup", MediaMode::Synthetic, slow()).await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("ringing", || state_of(&h) == Some(CallState::Ringing)).await;
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("in-1".into()),
            event: RemoteEvent::Hangup,
        },
    );
    until_ok("missed", || log_outcomes(&h) == vec![LogOutcome::Missed]).await;
}

#[tokio::test]
async fn without_a_media_engine_no_call_is_started_or_rung_and_no_button_is_offered() {
    let (h, f) = up_with_media(
        "calls-nomedia",
        Capabilities {
            replies: true,
            call_audio: true,
            call_video: true,
            call_security: CallSecurity::TransportOnly,
            ..Capabilities::default()
        },
        MediaMode::Off,
    )
    .await;
    // The backend offers calls, the program cannot carry one: the interface is told that nothing
    // can be called, so no button shows.
    let v: serde_json::Value = serde_json::from_str(&h.core.messaging_view().caps_json).unwrap();
    for k in ["callAudio", "callVideo", "callScreenShare", "callGroup"] {
        assert_eq!(v[KEY][k], false, "{k}");
    }
    // A command that comes anyway is refused before the backend hears of it, and says so.
    start_call(&h, CallKind::Audio);
    until_ok("failed", || {
        log_outcomes(&h) == vec![LogOutcome::Ended(EndReason::Failed(CallError::Media))]
    })
    .await;
    assert!(!noted(&f, "start_call"), "nothing is sent to the backend");
    assert!(h.core.calls_view().calls.is_empty());
    // An incoming call is declined at once instead of ringing for a call that cannot be answered.
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("declined", || noted(&f, "decline_call")).await;
    assert!(h.core.calls_view().calls.is_empty());
}

#[tokio::test]
async fn a_backend_that_cannot_start_the_call_leaves_no_call_behind() {
    let (h, f) = up("calls-start-error", MediaMode::Synthetic, slow()).await;
    *f.call_error.lock().unwrap() = Some(ErrorKind::Network);
    start_call(&h, CallKind::Audio);
    until_ok("error shown", || !h.core.snapshot().error_text.is_empty()).await;
    assert!(h.core.calls_view().calls.is_empty());
    assert!(h.core.calls_view().log.is_empty());
}

/// Starts with a backend that offers `caps` and waits until the core knows them.
async fn up_with(name: &str, caps: Capabilities) -> (Harness, Arc<Fake>) {
    up_with_media(name, caps, MediaMode::Synthetic).await
}

async fn up_with_media(name: &str, caps: Capabilities, media: MediaMode) -> (Harness, Arc<Fake>) {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(move |f| {
        *f.caps.lock().unwrap() = caps;
    }));
    let h = start_with(name, &factory, |c, _| {
        c.calls = cfg(media, slow());
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    until_ok("caps known", || {
        let v: serde_json::Value =
            serde_json::from_str(&h.core.messaging_view().caps_json).unwrap();
        v[KEY]["replies"] == true
    })
    .await;
    (h, f)
}

#[tokio::test]
async fn a_backend_without_calls_is_not_asked() {
    let (h, f) = up_with(
        "calls-nocaps",
        Capabilities {
            replies: true,
            call_video: true,
            ..Capabilities::default()
        },
    )
    .await;
    start_call(&h, CallKind::Audio);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(!noted(&f, "start_call"));
    assert!(h.core.calls_view().log.is_empty(), "not a policy matter");
}

#[tokio::test]
async fn video_is_not_started_on_a_backend_that_only_has_audio() {
    let (h, f) = up_with(
        "calls-novideo",
        Capabilities {
            replies: true,
            call_audio: true,
            ..Capabilities::default()
        },
    )
    .await;
    start_call(&h, CallKind::Video);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(!noted(&f, "start_call"));
    start_call(&h, CallKind::Audio);
    until_ok("calling", || state_of(&h) == Some(CallState::Calling)).await;
}

#[tokio::test]
async fn the_interface_learns_what_calls_a_backend_offers() {
    let (h, _f) = up_with(
        "calls-caps-json",
        Capabilities {
            replies: true,
            call_audio: true,
            call_group: true,
            call_security: CallSecurity::TransportOnly,
            ..Capabilities::default()
        },
    )
    .await;
    let v: serde_json::Value = serde_json::from_str(&h.core.messaging_view().caps_json).unwrap();
    let c = &v[KEY];
    assert_eq!(c["callAudio"], true);
    assert_eq!(c["callVideo"], false);
    assert_eq!(c["callScreenShare"], false);
    assert_eq!(c["callGroup"], true);
    assert_eq!(c["callSecurity"], "transport");
}

async fn policy_harness(name: &str, text: &str) -> (Harness, Arc<Fake>) {
    let factory = FakeFactory::new(&["p1"]);
    let dir = temp_dir(name);
    let policy = super::policy::policy_of(&dir, &[("a.toml", text)]);
    let h = start_in(dir, &factory, move |c, _| {
        c.policy = policy;
        c.calls = cfg(MediaMode::Synthetic, slow());
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    (h, f)
}

#[tokio::test]
async fn a_policy_that_forbids_calls_blocks_starting_and_declines_incoming() {
    let (h, f) = policy_harness(
        "calls-policy",
        "policy_version = 1\ncalls = \"forbidden\"\n",
    )
    .await;
    start_call(&h, CallKind::Audio);
    until_ok("logged", || {
        log_outcomes(&h) == vec![LogOutcome::Ended(EndReason::PolicyBlocked)]
    })
    .await;
    assert!(!noted(&f, "start_call"));
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("declined", || noted(&f, "decline_call in-1")).await;
    assert!(h.core.calls_view().calls.is_empty());
    assert_eq!(h.core.calls_view().log.len(), 2);
}

/// The settings page can test the microphone and the camera; where the policy forbids calls (or
/// video) the core refuses that too, whatever the interface asks (a hidden button is no gate).
#[tokio::test]
async fn a_policy_that_forbids_calls_or_video_keeps_the_settings_test_from_opening_a_device() {
    use crate::core::devices::DeviceError;
    let (h, _f) = policy_harness(
        "calls-policy-test",
        "policy_version = 1\ncalls = \"forbidden\"\n",
    )
    .await;
    let devices = h.core.call_devices();
    assert_eq!(
        devices.test_start(true, false).err(),
        Some(DeviceError::Forbidden)
    );
    assert_eq!(
        devices.test_start(false, true).err(),
        Some(DeviceError::Forbidden)
    );
    devices.assert_closed();
    let (h, _f) = policy_harness(
        "calls-policy-test-video",
        "policy_version = 1\ncall_video = \"forbidden\"\n",
    )
    .await;
    let devices = h.core.call_devices();
    assert_eq!(
        devices.test_start(false, true).err(),
        Some(DeviceError::Forbidden)
    );
    assert!(devices.test_start(true, false).is_ok());
    devices.test_stop();
    devices.assert_closed();
}

#[tokio::test]
async fn a_policy_that_forbids_video_still_allows_voice() {
    let (h, f) = policy_harness(
        "calls-policy-video",
        "policy_version = 1\ncall_video = \"forbidden\"\n",
    )
    .await;
    start_call(&h, CallKind::Video);
    until_ok("logged", || {
        log_outcomes(&h) == vec![LogOutcome::Ended(EndReason::PolicyBlocked)]
    })
    .await;
    assert!(!noted(&f, "start_call"));
    start_call(&h, CallKind::Audio);
    until_ok("calling", || state_of(&h) == Some(CallState::Calling)).await;
    assert!(noted(&f, "start_call c1 Audio"));
    // A video call that comes in is answered with voice.
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Video)));
    until_ok("two calls", || h.core.calls_view().calls.len() == 2).await;
    cmd(
        &h,
        CallCommand::Accept {
            account: KEY.into(),
            call: "in-1".into(),
            kind: CallKind::Video,
        },
    );
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        !noted(&f, "accept_call"),
        "video is refused, the call keeps ringing"
    );
    cmd(
        &h,
        CallCommand::Accept {
            account: KEY.into(),
            call: "in-1".into(),
            kind: CallKind::Audio,
        },
    );
    until_ok("answered", || noted(&f, "accept_call in-1 Audio")).await;
}

#[tokio::test]
async fn only_the_backend_can_make_a_call_end_to_end() {
    let (h, f) = up("calls-security", MediaMode::Synthetic, slow()).await;
    start_call(&h, CallKind::Audio);
    until_ok("calling", || state_of(&h) == Some(CallState::Calling)).await;
    // What the backend hopes for at the start is not a negotiation.
    assert_eq!(h.core.calls_view().calls[0].security, CallSecurity::None);
    connect_outgoing(&h, &f, "out-1").await;
    assert_eq!(
        h.core.calls_view().calls[0].security,
        CallSecurity::TransportOnly
    );
    call_event(
        &f,
        CallEvent::Security {
            call: CallId("out-1".into()),
            security: CallSecurity::EndToEnd,
        },
    );
    until_ok("end to end", || {
        h.core.calls_view().calls[0].security == CallSecurity::EndToEnd
    })
    .await;
}

#[tokio::test]
async fn nonsense_from_a_backend_changes_nothing() {
    let (h, f) = up("calls-hostile", MediaMode::Synthetic, slow()).await;
    // Events of calls that do not exist, an oversized name, an outgoing call announced as incoming.
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("ghost".into()),
            event: RemoteEvent::Hangup,
        },
    );
    call_event(
        &f,
        CallEvent::Signal {
            call: CallId("ghost".into()),
            peer: String::new(),
            signal: CallSignal::Offer(sample_sdp(SdpKind::Offer, false)),
        },
    );
    let mut big = incoming("in-big", CallKind::Audio);
    big.peer = "x".repeat(10_000);
    call_event(&f, CallEvent::Incoming(big));
    let mut wrong = incoming("in-wrong", CallKind::Audio);
    wrong.direction = CallDirection::Outgoing;
    call_event(&f, CallEvent::Incoming(wrong));
    // A real one afterwards shows that everything before it was handled.
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("ringing", || state_of(&h) == Some(CallState::Ringing)).await;
    assert_eq!(h.core.calls_view().calls.len(), 1);
    assert!(h.core.calls_view().log.is_empty());
    // The same call announced twice rings once.
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    // A call that rings is never answered with a signal meant for a caller.
    call_event(
        &f,
        CallEvent::Signal {
            call: CallId("in-1".into()),
            peer: "Peer".into(),
            signal: CallSignal::Answer(sample_sdp(SdpKind::Answer, false)),
        },
    );
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(h.core.calls_view().calls.len(), 1);
    assert!(!noted(&f, "decline_call"));
}

#[tokio::test]
async fn a_bad_offer_ends_the_call_as_failed_and_tells_the_backend() {
    let (h, f) = up("calls-bad-offer", MediaMode::Synthetic, slow()).await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("ringing", || state_of(&h) == Some(CallState::Ringing)).await;
    call_event(
        &f,
        CallEvent::Signal {
            call: CallId("in-1".into()),
            peer: "Peer".into(),
            // No DTLS fingerprint: the validator refuses it before an engine sees it.
            signal: CallSignal::Offer("v=0\r\ns=-\r\nt=0 0\r\nm=audio 9 RTP/AVP 0\r\n".into()),
        },
    );
    cmd(
        &h,
        CallCommand::Accept {
            account: KEY.into(),
            call: "in-1".into(),
            kind: CallKind::Audio,
        },
    );
    until_ok("failed", || {
        log_outcomes(&h) == vec![LogOutcome::Ended(EndReason::Failed(CallError::Signaling))]
    })
    .await;
    assert!(noted(&f, "hangup in-1"));
}

#[tokio::test]
async fn ending_all_calls_for_the_lock_frees_everything() {
    let (h, f) = up("calls-end-all", MediaMode::Synthetic, slow()).await;
    start_call(&h, CallKind::Audio);
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("two calls", || h.core.calls_view().calls.len() == 2).await;
    h.core.end_all_calls(Block::Privacy);
    until_ok("none", || h.core.calls_view().calls.is_empty()).await;
    assert_eq!(
        log_outcomes(&h),
        vec![
            LogOutcome::Ended(EndReason::PrivacyBlocked),
            LogOutcome::Ended(EndReason::PrivacyBlocked)
        ]
    );
    // The ringing one is declined, the outgoing one hung up.
    assert!(noted(&f, "decline_call in-1"));
    assert!(noted(&f, "hangup out-1"));
}

#[tokio::test]
async fn mute_and_video_switches_are_kept_in_the_call() {
    let (h, f) = up("calls-mute", MediaMode::Synthetic, slow()).await;
    start_call(&h, CallKind::Video);
    until_ok("calling", || state_of(&h) == Some(CallState::Calling)).await;
    assert!(h.core.calls_view().calls[0].video_on);
    cmd(
        &h,
        CallCommand::SetMute {
            account: KEY.into(),
            call: "out-1".into(),
            muted: true,
        },
    );
    cmd(
        &h,
        CallCommand::SetVideo {
            account: KEY.into(),
            call: "out-1".into(),
            enabled: false,
        },
    );
    until_ok("kept", || {
        let c = &h.core.calls_view().calls;
        c[0].muted && !c[0].video_on
    })
    .await;
    drop(f);
}

// ---- a call through a media server: one session of its own and one per participant ----

fn signal_to(f: &Fake, id: &str, peer: &str, signal: CallSignal) {
    call_event(
        f,
        CallEvent::Signal {
            call: CallId(id.into()),
            peer: peer.into(),
            signal,
        },
    );
}

fn joined(f: &Fake, id: &str, peer: &str) {
    call_event(
        f,
        CallEvent::PeerJoined {
            call: CallId(id.into()),
            peer: whinchat_protocol::CallPeer {
                id: peer.into(),
                name: peer.to_uppercase(),
            },
        },
    );
}

fn sent_to(f: &Fake, peer: &str, answer: bool) -> bool {
    f.signals_peers.lock().unwrap().iter().any(|(p, s)| {
        p == peer
            && if answer {
                matches!(s, CallSignal::Answer(_))
            } else {
                matches!(s, CallSignal::Offer(_))
            }
    })
}

#[tokio::test]
async fn a_call_through_a_media_server_has_a_session_per_participant() {
    let (h, f) = up("calls-sfu", MediaMode::Synthetic, slow()).await;
    start_call(&h, CallKind::Audio);
    until_ok("the offer went out", || sent_to(&f, "", false)).await;
    // The backend says the media goes through a server, and who is there.
    call_event(
        &f,
        CallEvent::MediaServer {
            call: CallId("out-1".into()),
        },
    );
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("out-1".into()),
            event: RemoteEvent::Accepted,
        },
    );
    joined(&f, "out-1", "bob");
    joined(&f, "out-1", "carol");
    // Each participant's offer comes from the server and is answered in the session of that
    // participant, to that participant.
    for who in ["bob", "carol"] {
        signal_to(
            &f,
            "out-1",
            who,
            CallSignal::Offer(sample_sdp(SdpKind::Offer, false)),
        );
    }
    until_ok("both answered", || {
        sent_to(&f, "bob", true) && sent_to(&f, "carol", true)
    })
    .await;
    // Candidates of a participant's session are for that participant.
    until_ok("candidates of bob's session", || {
        f.signals_peers
            .lock()
            .unwrap()
            .iter()
            .any(|(p, s)| p == "bob" && matches!(s, CallSignal::Candidate(_)))
    })
    .await;
    // The answer of the server to the call's own offer makes the call active; what a
    // participant's session does is that participant's.
    assert_eq!(state_of(&h), Some(CallState::Connecting));
    signal_to(
        &f,
        "out-1",
        "",
        CallSignal::Answer(sample_sdp(SdpKind::Answer, false)),
    );
    signal_to(
        &f,
        "out-1",
        "",
        CallSignal::Candidate(SAMPLE_CANDIDATE.into()),
    );
    signal_to(&f, "out-1", "", CallSignal::EndOfCandidates);
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    let view = h.core.calls_view();
    assert_eq!(view.calls[0].peers.len(), 2);
    // A participant leaves: its session is closed and nothing more is sent for it.
    call_event(
        &f,
        CallEvent::PeerLeft {
            call: CallId("out-1".into()),
            peer: "bob".into(),
        },
    );
    until_ok("one participant left", || {
        h.core.calls_view().calls[0].peers.len() == 1
    })
    .await;
    let before = f.signals_peers.lock().unwrap().len();
    signal_to(
        &f,
        "out-1",
        "bob",
        CallSignal::Offer(sample_sdp(SdpKind::Offer, false)),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.signals_peers.lock().unwrap().len(), before);
    assert_eq!(state_of(&h), Some(CallState::Active));
    cmd(
        &h,
        CallCommand::Hangup {
            account: KEY.into(),
            call: "out-1".into(),
        },
    );
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    assert_eq!(log_outcomes(&h), vec![LogOutcome::Ended(EndReason::Hangup)]);
}

#[tokio::test]
async fn the_caller_of_a_one_to_one_call_through_a_media_server_receives_who_answered() {
    let (h, f) = up("calls-sfu-callee", MediaMode::Synthetic, slow()).await;
    start_call(&h, CallKind::Audio);
    until_ok("the offer went out", || sent_to(&f, "", false)).await;
    call_event(
        &f,
        CallEvent::MediaServer {
            call: CallId("out-1".into()),
        },
    );
    // A one-to-one call: the other side is announced while it still rings, and its joining is
    // what answers the call.
    joined(&f, "out-1", "bob");
    until_ok("bob announced", || {
        h.core.calls_view().calls[0].peers.len() == 1
    })
    .await;
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("out-1".into()),
            event: RemoteEvent::Accepted,
        },
    );
    until_ok("connecting", || state_of(&h) == Some(CallState::Connecting)).await;
    signal_to(
        &f,
        "out-1",
        "bob",
        CallSignal::Offer(sample_sdp(SdpKind::Offer, false)),
    );
    until_ok("bob is answered", || sent_to(&f, "bob", true)).await;
}

#[tokio::test]
async fn an_answered_call_through_a_media_server_makes_its_own_offer() {
    let (h, f) = up("calls-sfu-in", MediaMode::Synthetic, slow()).await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("ringing", || state_of(&h) == Some(CallState::Ringing)).await;
    cmd(
        &h,
        CallCommand::Accept {
            account: KEY.into(),
            call: "in-1".into(),
            kind: CallKind::Audio,
        },
    );
    until_ok("connecting", || state_of(&h) == Some(CallState::Connecting)).await;
    // An answered call waits for the caller's offer, unless the backend says it publishes.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!sent_to(&f, "", false));
    call_event(
        &f,
        CallEvent::MediaServer {
            call: CallId("in-1".into()),
        },
    );
    until_ok("the call's own offer", || sent_to(&f, "", false)).await;
    // Only one offer, however often the backend repeats itself.
    call_event(
        &f,
        CallEvent::MediaServer {
            call: CallId("in-1".into()),
        },
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    let offers = f
        .signals_peers
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, s)| p.is_empty() && matches!(s, CallSignal::Offer(_)))
        .count();
    assert_eq!(offers, 1);
    signal_to(
        &f,
        "in-1",
        "",
        CallSignal::Answer(sample_sdp(SdpKind::Answer, false)),
    );
    signal_to(&f, "in-1", "", CallSignal::EndOfCandidates);
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
}

#[tokio::test]
async fn participants_beyond_the_session_limit_are_not_received() {
    let (h, f) = up("calls-sfu-many", MediaMode::Synthetic, slow()).await;
    start_call(&h, CallKind::Audio);
    until_ok("the offer went out", || sent_to(&f, "", false)).await;
    call_event(
        &f,
        CallEvent::MediaServer {
            call: CallId("out-1".into()),
        },
    );
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("out-1".into()),
            event: RemoteEvent::Accepted,
        },
    );
    for i in 0..40 {
        joined(&f, "out-1", &format!("p{i:02}"));
    }
    until_ok("all announced", || {
        h.core.calls_view().calls[0].peers.len() == 40
    })
    .await;
    for i in 0..40 {
        signal_to(
            &f,
            "out-1",
            &format!("p{i:02}"),
            CallSignal::Offer(sample_sdp(SdpKind::Offer, false)),
        );
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let answered = f
        .signals_peers
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, s)| !p.is_empty() && matches!(s, CallSignal::Answer(_)))
        .count();
    // (The call's own session and 24 of the others; the rest stay in the list without media.)
    assert!((1..=25).contains(&answered), "{answered}");
    assert_eq!(state_of(&h), Some(CallState::Connecting));
}

#[tokio::test]
async fn a_participant_with_a_bad_offer_cannot_end_the_call_for_the_others() {
    let (h, f) = up("calls-sfu-bad-peer", MediaMode::Synthetic, slow()).await;
    start_call(&h, CallKind::Audio);
    until_ok("the offer went out", || sent_to(&f, "", false)).await;
    call_event(
        &f,
        CallEvent::MediaServer {
            call: CallId("out-1".into()),
        },
    );
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("out-1".into()),
            event: RemoteEvent::Accepted,
        },
    );
    joined(&f, "out-1", "mallory");
    joined(&f, "out-1", "bob");
    signal_to(
        &f,
        "out-1",
        "",
        CallSignal::Answer(sample_sdp(SdpKind::Answer, false)),
    );
    until_ok("active", || state_of(&h) == Some(CallState::Connecting)).await;
    // One participant sends an offer the validator refuses (no DTLS fingerprint).
    signal_to(
        &f,
        "out-1",
        "mallory",
        CallSignal::Offer("v=0\r\ns=-\r\nt=0 0\r\nm=audio 9 RTP/AVP 0\r\n".into()),
    );
    signal_to(
        &f,
        "out-1",
        "bob",
        CallSignal::Offer(sample_sdp(SdpKind::Offer, false)),
    );
    until_ok("bob is answered", || sent_to(&f, "bob", true)).await;
    // The call goes on, and it has not been hung up on the backend.
    assert!(matches!(
        state_of(&h),
        Some(CallState::Connecting | CallState::Active)
    ));
    assert!(!noted(&f, "hangup out-1"));
    assert!(log_outcomes(&h).is_empty());
}

#[tokio::test]
async fn a_notice_is_a_hint_and_never_a_call() {
    let (h, f) = up("calls-notice", MediaMode::Synthetic, slow()).await;
    let notice = |what| {
        CallEvent::Notice(CallNotice {
            conversation: ConversationId("c1".into()),
            kind: CallKind::Audio,
            peer: "Peer".into(),
            what,
        })
    };
    call_event(&f, notice(NoticeKind::Ringing));
    until_ok("hint", || h.core.calls_view().notices.len() == 1).await;
    let view = h.core.calls_view();
    assert!(view.calls.is_empty() && view.log.is_empty());
    assert_eq!(view.notices[0].what, NoticeKind::Ringing);
    // The newer hint of the conversation replaces the older one.
    call_event(&f, notice(NoticeKind::Missed));
    until_ok("replaced", || {
        h.core
            .calls_view()
            .notices
            .first()
            .is_some_and(|n| n.what == NoticeKind::Missed)
    })
    .await;
    assert_eq!(h.core.calls_view().notices.len(), 1);
    // Nothing was sent to the backend and no device or session was opened.
    assert!(!noted(&f, "accept_call") && !noted(&f, "decline_call") && !noted(&f, "start_call"));
    // Out of bounds: dropped.
    call_event(
        &f,
        CallEvent::Notice(CallNotice {
            conversation: ConversationId("c".repeat(600)),
            kind: CallKind::Audio,
            peer: String::new(),
            what: NoticeKind::Ringing,
        }),
    );
    call_event(&f, notice(NoticeKind::Ended));
    until_ok("ended", || {
        h.core
            .calls_view()
            .notices
            .first()
            .is_some_and(|n| n.what == NoticeKind::Ended)
    })
    .await;
    assert_eq!(h.core.calls_view().notices.len(), 1);
}
