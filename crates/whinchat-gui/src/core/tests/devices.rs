//! The privacy rule of calls at the level of the hub: a microphone, speaker, camera or screen is
//! open only while an answered call needs it. Every test here runs on synthetic devices; the
//! checks ask the devices themselves (`Probe`), not the host's bookkeeping.

use std::time::Duration;

use whinchat_media::proto::SdpKind;
use whinchat_media::synthetic::{SAMPLE_CANDIDATE, sample_sdp};
use whinchat_protocol::{
    Block, CallDirection, CallError, CallEvent, CallId, CallInfo, CallKind, CallSecurity,
    CallSignal, CallState, EndReason, RemoteEvent,
};

use super::*;
use crate::core::CallCommand;
use crate::core::calls::{CallsConfig, LogOutcome, MediaMode, Timeouts};
use crate::core::devices::synthetic::{Probe, SyntheticDevices};
use crate::core::devices::{DeviceError, DeviceKind, DevicesConfig, Slot};

pub(super) const KEY: &str = "corp:p1";

pub(super) fn slow() -> Timeouts {
    Timeouts {
        ring: Duration::from_secs(300),
        calling: Duration::from_secs(300),
        connecting: Duration::from_secs(300),
        reconnecting: Duration::from_secs(300),
        ice_restart: Duration::from_secs(300),
    }
}

async fn up(name: &str, media: MediaMode) -> (Harness, Arc<Fake>, Arc<SyntheticDevices>) {
    let factory = FakeFactory::new(&["p1"]);
    let devices = Arc::new(SyntheticDevices::new());
    let d = devices.clone();
    let h = start_with(name, &factory, move |c, _| {
        c.calls = CallsConfig {
            media,
            timeouts: slow(),
            devices: DevicesConfig { factory: d },
            net: crate::core::hub::calls_net::NetSetup::default(),
            net_watch: None,
        };
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    (h, f, devices)
}

pub(super) fn incoming(id: &str, kind: CallKind) -> CallInfo {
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

pub(super) fn call_event(f: &Fake, e: CallEvent) {
    f.emit(Event::Call(e));
}

pub(super) fn cmd(h: &Harness, c: CallCommand) {
    h.send(Command::Call(c));
}

pub(super) fn state_of(h: &Harness) -> Option<CallState> {
    h.core.calls_view().calls.first().map(|c| c.state)
}

pub(super) fn outcomes(h: &Harness) -> Vec<LogOutcome> {
    h.core.calls_view().log.iter().map(|l| l.outcome).collect()
}

pub(super) fn accept(h: &Harness, id: &str, kind: CallKind) {
    cmd(
        h,
        CallCommand::Accept {
            account: KEY.into(),
            call: id.into(),
            kind,
        },
    );
}

pub(super) fn hangup(h: &Harness, id: &str) {
    cmd(
        h,
        CallCommand::Hangup {
            account: KEY.into(),
            call: id.into(),
        },
    );
}

/// An incoming call with its offer, ringing.
pub(super) async fn ring(h: &Harness, f: &Fake, id: &str, kind: CallKind) {
    call_event(f, CallEvent::Incoming(incoming(id, kind)));
    until_ok("ringing", || state_of(h) == Some(CallState::Ringing)).await;
    call_event(
        f,
        CallEvent::Signal {
            call: CallId(id.into()),
            peer: "Peer".into(),
            signal: CallSignal::Offer(sample_sdp(SdpKind::Offer, kind == CallKind::Video)),
        },
    );
    for signal in [
        CallSignal::Candidate(SAMPLE_CANDIDATE.into()),
        CallSignal::EndOfCandidates,
    ] {
        call_event(
            f,
            CallEvent::Signal {
                call: CallId(id.into()),
                peer: "Peer".into(),
                signal,
            },
        );
    }
}

/// Waits until the actor and the pumps had time to do their work: a few ticks.
pub(super) async fn settle() {
    tokio::time::sleep(Duration::from_millis(120)).await;
}

#[tokio::test]
async fn the_tests_use_synthetic_devices_only() {
    let (h, _f, _d) = up("dev-synthetic", MediaMode::Synthetic).await;
    assert!(!h.core.call_devices().is_real());
    // Also the default configuration, which is what `--demo` and every other test get.
    assert!(!DevicesConfig::default().factory.is_real());
    h.core.call_devices().assert_closed();
}

#[tokio::test]
async fn a_ringing_call_opens_nothing_and_an_answered_one_opens_and_the_hangup_closes() {
    let (h, f, d) = up("dev-incoming", MediaMode::Synthetic).await;
    let p = d.probe();
    ring(&h, &f, "in-1", CallKind::Audio).await;
    settle().await;
    // Ringing: only the speaker, for the ring tone (`tests/ringtone.rs`); nothing that listens.
    for slot in [Slot::Microphone, Slot::Camera, Slot::Screen] {
        assert_eq!(p.opened_total(slot), 0, "ringing: {slot:?}");
    }
    accept(&h, "in-1", CallKind::Audio);
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    assert_eq!(p.open_now(Slot::Microphone), 1);
    assert_eq!(p.open_now(Slot::Speaker), 1);
    assert_eq!(p.open_now(Slot::Camera), 0, "an audio call has no camera");
    assert_eq!(p.open_now(Slot::Screen), 0);
    // The other side's tone arrives at the speaker.
    until_ok("sound played", || !p.played().is_empty()).await;
    hangup(&h, "in-1");
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    assert!(!p.any_open(), "hung up: every device closed");
    assert_eq!(p.opened_total(Slot::Microphone), 1);
}

#[tokio::test]
async fn an_outgoing_call_opens_devices_when_the_other_side_answers_not_while_it_rings() {
    let (h, f, d) = up("dev-outgoing", MediaMode::Synthetic).await;
    let p = d.probe();
    h.send(Command::Call(CallCommand::Start {
        account: KEY.into(),
        conversation: "c1".into(),
        kind: CallKind::Video,
    }));
    until_ok("calling", || state_of(&h) == Some(CallState::Calling)).await;
    settle().await;
    // Calling: only the speaker for the ringback; nothing that listens or films.
    for slot in [Slot::Microphone, Slot::Camera, Slot::Screen] {
        assert_eq!(p.opened_total(slot), 0, "calling: {slot:?}");
    }
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("out-1".into()),
            event: RemoteEvent::Accepted,
        },
    );
    until_ok("connecting", || state_of(&h) == Some(CallState::Connecting)).await;
    until_ok("devices open", || p.open_now(Slot::Microphone) == 1).await;
    assert_eq!(p.open_now(Slot::Camera), 1, "a video call opens the camera");
    hangup(&h, "out-1");
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    assert!(!p.any_open());
}

#[tokio::test]
async fn turning_video_off_closes_the_camera_at_once() {
    let (h, f, d) = up("dev-video-off", MediaMode::Synthetic).await;
    let p = d.probe();
    ring(&h, &f, "in-1", CallKind::Video).await;
    accept(&h, "in-1", CallKind::Video);
    until_ok("camera open", || p.open_now(Slot::Camera) == 1).await;
    cmd(
        &h,
        CallCommand::SetVideo {
            account: KEY.into(),
            call: "in-1".into(),
            enabled: false,
        },
    );
    until_ok("camera closed", || p.open_now(Slot::Camera) == 0).await;
    assert_eq!(p.open_now(Slot::Microphone), 1, "the call goes on");
}

#[tokio::test]
async fn declined_and_missed_calls_never_open_a_device() {
    let (h, f, d) = up("dev-declined", MediaMode::Synthetic).await;
    let p = d.probe();
    ring(&h, &f, "in-1", CallKind::Video).await;
    cmd(
        &h,
        CallCommand::Decline {
            account: KEY.into(),
            call: "in-1".into(),
        },
    );
    until_ok("declined", || !h.core.calls_view().log.is_empty()).await;
    call_event(&f, CallEvent::Incoming(incoming("in-2", CallKind::Audio)));
    until_ok("ringing", || state_of(&h) == Some(CallState::Ringing)).await;
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("in-2".into()),
            event: RemoteEvent::Hangup,
        },
    );
    until_ok("missed", || outcomes(&h).contains(&LogOutcome::Missed)).await;
    settle().await;
    // The speaker played the ring only; it is closed again.
    for slot in [Slot::Microphone, Slot::Camera, Slot::Screen] {
        assert_eq!(p.opened_total(slot), 0, "{slot:?} was opened");
    }
    assert!(!p.any_open());
}

#[tokio::test]
async fn the_panic_lock_closes_every_device_before_it_returns() {
    let (h, f, d) = up("dev-panic", MediaMode::Synthetic).await;
    let p = d.probe();
    ring(&h, &f, "in-1", CallKind::Video).await;
    accept(&h, "in-1", CallKind::Video);
    until_ok("devices open", || {
        p.open_now(Slot::Microphone) == 1 && p.open_now(Slot::Camera) == 1
    })
    .await;
    h.core.panic_lock();
    // Not "soon": the same instant, before the actor had a turn.
    assert!(!p.any_open(), "locked: nothing may stay open");
    until_ok("call ended", || h.core.calls_view().calls.is_empty()).await;
    assert_eq!(
        outcomes(&h),
        vec![LogOutcome::Ended(EndReason::PrivacyBlocked)]
    );
    assert!(!p.any_open());
    // While locked, a test of the settings page cannot start either.
    assert_eq!(
        h.core.call_devices().test_start(true, true),
        Err(DeviceError::Locked)
    );
    assert!(!p.any_open());
}

/// F4: the lock stops the microphone, the camera and the media process at once, also while the
/// actor waits for a backend that does not answer; the hang-up goes to the server afterwards and
/// a server that never answers it holds up nothing.
#[tokio::test]
async fn the_lock_stops_everything_locally_at_once_while_the_backend_hangs() {
    let (h, f, d) = up("dev-lock-fast", MediaMode::Synthetic).await;
    let p = d.probe();
    ring(&h, &f, "in-1", CallKind::Video).await;
    accept(&h, "in-1", CallKind::Video);
    until_ok("devices open", || {
        p.open_now(Slot::Microphone) == 1 && p.open_now(Slot::Camera) == 1
    })
    .await;
    assert!(h.core.calls_media_running());
    // The actor waits for a server that does not answer a new call; hang-ups never answer.
    let start = Fake::hold(&f.start_gate);
    let _hangup = Fake::hold(&f.hangup_gate);
    cmd(
        &h,
        CallCommand::Start {
            account: KEY.into(),
            conversation: "c2".into(),
            kind: CallKind::Audio,
        },
    );
    until_ok("the actor waits", || {
        f.calls().iter().any(|c| c.starts_with("start_call c2"))
    })
    .await;
    let locked = std::time::Instant::now();
    h.core.panic_lock();
    assert!(!p.any_open(), "the devices close before the lock returns");
    while h.core.calls_media_running() {
        assert!(
            locked.elapsed() < Duration::from_millis(200),
            "the media process still runs"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let took = locked.elapsed();
    assert!(took < Duration::from_millis(200), "{took:?}");
    // The server answers the new call; then every call ends without waiting for the hang-ups.
    drop(start);
    until_ok("all ended", || {
        h.core.calls_view().calls.is_empty() && outcomes(&h).len() == 2
    })
    .await;
    assert!(
        outcomes(&h)
            .iter()
            .all(|o| *o == LogOutcome::Ended(EndReason::PrivacyBlocked)),
        "{:?}",
        outcomes(&h)
    );
    until_ok("both hang-ups asked", || {
        let c = f.calls();
        c.iter().any(|c| c == "hangup in-1") && c.iter().any(|c| c.starts_with("hangup out-"))
    })
    .await;
    assert!(!p.any_open() && !h.core.calls_media_running());
}

#[tokio::test]
async fn ending_all_calls_for_privacy_closes_the_devices() {
    let (h, f, d) = up("dev-endall", MediaMode::Synthetic).await;
    let p = d.probe();
    ring(&h, &f, "in-1", CallKind::Audio).await;
    accept(&h, "in-1", CallKind::Audio);
    until_ok("devices open", || p.open_now(Slot::Microphone) == 1).await;
    h.core.end_all_calls(Block::Privacy);
    until_ok("closed", || !p.any_open()).await;
    assert!(h.core.calls_view().calls.is_empty());
}

#[tokio::test]
async fn a_microphone_that_does_not_open_ends_the_call_and_leaves_nothing_open() {
    let (h, f, d) = up("dev-mic-error", MediaMode::Synthetic).await;
    let p = d.probe();
    p.fail_next_open(Slot::Microphone, DeviceError::NoDevice);
    ring(&h, &f, "in-1", CallKind::Audio).await;
    accept(&h, "in-1", CallKind::Audio);
    until_ok("failed", || {
        outcomes(&h) == vec![LogOutcome::Ended(EndReason::Failed(CallError::Device))]
    })
    .await;
    assert!(!p.any_open(), "the speaker that did open is closed too");
    assert!(
        f.calls().iter().any(|c| c.starts_with("hangup in-1")),
        "the other side is told"
    );
}

#[tokio::test]
async fn a_device_that_breaks_during_the_call_ends_it_and_closes_everything() {
    let (h, f, d) = up("dev-mic-breaks", MediaMode::Synthetic).await;
    let p = d.probe();
    ring(&h, &f, "in-1", CallKind::Video).await;
    accept(&h, "in-1", CallKind::Video);
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    p.break_device(Slot::Microphone, Some(DeviceError::Failed));
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    assert!(!p.any_open());
    assert_eq!(
        outcomes(&h),
        vec![LogOutcome::Ended(EndReason::Failed(CallError::Device))]
    );
}

#[tokio::test]
async fn a_camera_that_fails_only_costs_the_picture() {
    let (h, f, d) = up("dev-cam-error", MediaMode::Synthetic).await;
    let p = d.probe();
    p.fail_next_open(Slot::Camera, DeviceError::Failed);
    ring(&h, &f, "in-1", CallKind::Video).await;
    accept(&h, "in-1", CallKind::Video);
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    until_ok("video off", || !h.core.calls_view().calls[0].video_on).await;
    assert_eq!(p.open_now(Slot::Camera), 0);
    assert_eq!(p.open_now(Slot::Microphone), 1, "the call goes on");
    hangup(&h, "in-1");
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    assert!(!p.any_open());
}

#[tokio::test]
async fn a_call_without_a_media_engine_opens_no_device() {
    let (h, f, d) = up("dev-nomedia", MediaMode::Off).await;
    let p = d.probe();
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("failed", || {
        outcomes(&h) == vec![LogOutcome::Ended(EndReason::Failed(CallError::Media))]
    })
    .await;
    settle().await;
    assert!(!p.any_open());
}

#[tokio::test]
async fn the_remote_end_hanging_up_closes_the_devices() {
    let (h, f, d) = up("dev-remote-hangup", MediaMode::Synthetic).await;
    let p = d.probe();
    ring(&h, &f, "in-1", CallKind::Audio).await;
    accept(&h, "in-1", CallKind::Audio);
    until_ok("devices open", || p.open_now(Slot::Microphone) == 1).await;
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("in-1".into()),
            event: RemoteEvent::Hangup,
        },
    );
    until_ok("closed", || !p.any_open()).await;
}

#[tokio::test]
async fn the_settings_test_follows_the_same_rules_and_the_choice_is_used_by_the_next_call() {
    let (h, f, d) = up("dev-settings", MediaMode::Synthetic).await;
    let p = d.probe();
    let dev = h.core.call_devices();
    dev.test_start(true, true).unwrap();
    assert_eq!(p.open_now(Slot::Microphone), 1);
    assert_eq!(p.open_now(Slot::Camera), 1);
    assert_eq!(p.open_now(Slot::Speaker), 0, "the test plays nothing");
    dev.test_stop();
    assert!(!p.any_open());
    dev.choose(DeviceKind::Microphone, "synthetic-mic-2")
        .unwrap();
    ring(&h, &f, "in-1", CallKind::Audio).await;
    accept(&h, "in-1", CallKind::Audio);
    until_ok("open", || p.open_now(Slot::Microphone) == 1).await;
    assert_eq!(p.last_id(Slot::Microphone), "synthetic-mic-2");
    // A test during the call does not open a second microphone.
    dev.test_start(true, false).unwrap();
    assert_eq!(p.open_now(Slot::Microphone), 1);
    hangup(&h, "in-1");
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    assert!(
        dev.testing(),
        "the test is the person's own click and ends on its own terms"
    );
    assert_eq!(p.open_now(Slot::Microphone), 1);
    dev.test_stop();
    assert!(!p.any_open());
}

#[tokio::test]
async fn frames_of_the_call_flow_while_open_and_stop_with_the_call() {
    let (h, f, d) = up("dev-frames", MediaMode::Synthetic).await;
    let p: Arc<Probe> = d.probe();
    ring(&h, &f, "in-1", CallKind::Audio).await;
    accept(&h, "in-1", CallKind::Audio);
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    // The ticker reads the synthetic microphone and hands the frames to the media engine; the
    // engine answers with its own tone, which the speaker receives: audio flows both ways.
    until_ok("played", || p.played().len() >= 960 * 3).await;
    hangup(&h, "in-1");
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    let n = p.played().len();
    settle().await;
    assert_eq!(p.played().len(), n, "nothing plays after the call");
}
