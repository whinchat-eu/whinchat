//! Screen sharing at the level of the hub, with a **fake portal** (`devices::screen::fake`): no
//! test opens a real screen, talks to a real portal or runs one. The rules under test: nothing is
//! asked before the call is answered and the person asked; "sharing" is true only after the
//! person chose in the portal's dialog; a cancelled dialog, a refusal and a stream that ends only
//! stop the share; stop, hang-up, lock and panic close the portal session at once.

use std::sync::Arc;

use whinchat_protocol::{Block, CallKind, CallState, EndReason};

use super::devices::{KEY, accept, cmd, hangup, outcomes, ring, settle, slow, state_of};
use super::*;
use crate::core::CallCommand;
use crate::core::calls::{CallsConfig, LogOutcome, MediaMode};
use crate::core::devices::screen::PortalScreen;
use crate::core::devices::screen::fake::{Control, FakePortal};
use crate::core::devices::synthetic::{Probe, SyntheticDevices};
use crate::core::devices::{
    AudioCapture, AudioPlayback, DeviceFactory, DeviceInfo, DeviceKind, DevicesConfig,
    ScreenCapture, VideoCapture,
};

/// The synthetic devices with a screen that goes through the fake portal.
struct PortalDevices {
    base: SyntheticDevices,
    portal: Control,
}

impl DeviceFactory for PortalDevices {
    fn audio_capture(&self) -> Box<dyn AudioCapture> {
        self.base.audio_capture()
    }
    fn audio_playback(&self) -> Box<dyn AudioPlayback> {
        self.base.audio_playback()
    }
    fn video_capture(&self) -> Box<dyn VideoCapture> {
        self.base.video_capture()
    }
    fn screen_capture(&self) -> Box<dyn ScreenCapture> {
        Box::new(PortalScreen::new(FakePortal::new(&self.portal)))
    }
    fn list(&self, kind: DeviceKind) -> Vec<DeviceInfo> {
        self.base.list(kind)
    }
    fn revision(&self) -> u64 {
        self.base.revision()
    }
    fn is_real(&self) -> bool {
        false
    }
}

struct Rig {
    h: Harness,
    f: Arc<Fake>,
    portal: Control,
    probe: Arc<Probe>,
}

async fn up(name: &str, share_cap: bool) -> Rig {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(move |f| {
        f.caps.lock().unwrap().call_screen_share = share_cap;
    }));
    let portal = Control::default();
    let base = SyntheticDevices::new();
    let probe = base.probe();
    let devices = Arc::new(PortalDevices {
        base,
        portal: portal.clone(),
    });
    let h = start_with(name, &factory, move |c, _| {
        c.calls = CallsConfig {
            media: MediaMode::Synthetic,
            timeouts: slow(),
            devices: DevicesConfig { factory: devices },
            net: crate::core::hub::calls_net::NetSetup::default(),
            net_watch: None,
        };
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    Rig {
        h,
        f,
        portal,
        probe,
    }
}

async fn active_call(r: &Rig) {
    ring(&r.h, &r.f, "in-1", CallKind::Video).await;
    accept(&r.h, "in-1", CallKind::Video);
    until_ok("active", || state_of(&r.h) == Some(CallState::Active)).await;
}

fn share(r: &Rig, enabled: bool) {
    cmd(
        &r.h,
        CallCommand::SetScreenShare {
            account: KEY.into(),
            call: "in-1".into(),
            enabled,
        },
    );
}

fn row(r: &Rig) -> crate::core::calls::CallRow {
    r.h.core.calls_view().calls[0].clone()
}

#[tokio::test]
async fn the_portal_is_not_asked_until_the_person_asks_in_an_answered_call() {
    let r = up("scr-ask", true).await;
    ring(&r.h, &r.f, "in-1", CallKind::Video).await;
    // A ringing call, and then an answered one that nobody shares in: no session.
    share(&r, true);
    settle().await;
    assert_eq!(
        r.portal.sessions_opened(),
        0,
        "ringing: the portal is not asked"
    );
    accept(&r.h, "in-1", CallKind::Video);
    until_ok("active", || state_of(&r.h) == Some(CallState::Active)).await;
    settle().await;
    assert_eq!(
        r.portal.sessions_opened(),
        0,
        "answered, but nobody asked to share"
    );
    assert!(!row(&r).sharing && !row(&r).share_asking);
}

#[tokio::test]
async fn a_voice_call_has_no_track_for_the_screen_and_never_asks_the_portal() {
    let r = up("scr-voice", true).await;
    ring(&r.h, &r.f, "in-1", CallKind::Video).await;
    // Answered as a voice call: no video section, so nothing to share on.
    accept(&r.h, "in-1", CallKind::Audio);
    until_ok("active", || state_of(&r.h) == Some(CallState::Active)).await;
    share(&r, true);
    settle().await;
    assert_eq!(r.portal.sessions_opened(), 0);
    assert!(!row(&r).sharing && !row(&r).share_asking);
    assert_eq!(row(&r).kind, CallKind::Audio);
}

#[tokio::test]
async fn sharing_is_shown_only_after_the_person_chose_in_the_dialog() {
    let r = up("scr-live", true).await;
    active_call(&r).await;
    share(&r, true);
    until_ok("dialog open", || row(&r).share_asking).await;
    assert!(!row(&r).sharing, "asked is not shared");
    assert!(r.portal.session_is_open());
    settle().await;
    assert!(!row(&r).sharing, "still waiting for the person");
    assert!(r.h.core.calls_view().calls[0].share_asking);
    r.portal.grant();
    until_ok("live", || row(&r).sharing).await;
    assert!(!row(&r).share_asking);
    assert_eq!(r.portal.sessions_opened(), 1);
}

#[tokio::test]
async fn stopping_closes_the_portal_session_at_once_and_the_call_goes_on() {
    let r = up("scr-stop", true).await;
    active_call(&r).await;
    share(&r, true);
    until_ok("asking", || row(&r).share_asking).await;
    r.portal.grant();
    until_ok("live", || row(&r).sharing).await;
    share(&r, false);
    until_ok("closed", || !r.portal.session_is_open()).await;
    until_ok("not shared", || !row(&r).sharing).await;
    assert_eq!(state_of(&r.h), Some(CallState::Active));
    assert_eq!(r.probe.open_now(crate::core::devices::Slot::Microphone), 1);
    // Sharing again asks again: no choice is remembered.
    share(&r, true);
    until_ok("asked again", || r.portal.sessions_opened() == 2).await;
    assert!(row(&r).share_asking && !row(&r).sharing);
}

#[tokio::test]
async fn stopping_while_the_dialog_is_open_closes_the_session_too() {
    let r = up("scr-stop-asking", true).await;
    active_call(&r).await;
    share(&r, true);
    until_ok("asking", || row(&r).share_asking).await;
    share(&r, false);
    until_ok("closed", || !r.portal.session_is_open()).await;
    assert!(!row(&r).share_asking && !row(&r).sharing);
}

#[tokio::test]
async fn a_cancelled_dialog_leaves_the_call_going_without_sharing() {
    let r = up("scr-cancel", true).await;
    active_call(&r).await;
    share(&r, true);
    until_ok("asking", || row(&r).share_asking).await;
    r.portal.cancel();
    until_ok("note", || row(&r).screen_note == "call-screen-cancelled").await;
    assert!(!row(&r).sharing && !row(&r).share_asking);
    assert!(!r.portal.session_is_open(), "the session is closed");
    assert_eq!(state_of(&r.h), Some(CallState::Active), "the call goes on");
    // It is not asked again by itself, however long we wait.
    settle().await;
    assert_eq!(r.portal.sessions_opened(), 1);
    // A new request clears the note and asks anew.
    share(&r, true);
    until_ok("asked again", || row(&r).share_asking).await;
    assert_eq!(row(&r).screen_note, "");
}

#[tokio::test]
async fn a_stream_that_ends_stops_the_share_only() {
    let r = up("scr-ends", true).await;
    active_call(&r).await;
    share(&r, true);
    until_ok("asking", || row(&r).share_asking).await;
    r.portal.grant();
    until_ok("live", || row(&r).sharing).await;
    r.portal.end_stream();
    until_ok("not shared", || !row(&r).sharing).await;
    assert_eq!(row(&r).screen_note, "call-screen-failed");
    assert!(!r.portal.session_is_open());
    assert_eq!(state_of(&r.h), Some(CallState::Active));
}

#[tokio::test]
async fn a_session_without_a_portal_is_refused_with_a_message() {
    let r = up("scr-refused", true).await;
    r.portal.set_unavailable();
    active_call(&r).await;
    share(&r, true);
    until_ok("note", || row(&r).screen_note == "call-screen-refused").await;
    assert_eq!(
        r.portal.sessions_opened(),
        0,
        "nothing was asked, nothing captured"
    );
    assert!(!row(&r).sharing && !row(&r).share_asking);
    assert_eq!(state_of(&r.h), Some(CallState::Active));
}

#[tokio::test]
async fn a_backend_that_cannot_send_video_never_asks_the_portal() {
    let r = up("scr-nocap", false).await;
    active_call(&r).await;
    share(&r, true);
    settle().await;
    assert_eq!(r.portal.sessions_opened(), 0);
    assert!(!row(&r).sharing && !row(&r).share_asking);
}

#[tokio::test]
async fn hanging_up_closes_the_portal_session() {
    let r = up("scr-hangup", true).await;
    active_call(&r).await;
    share(&r, true);
    until_ok("asking", || row(&r).share_asking).await;
    r.portal.grant();
    until_ok("live", || row(&r).sharing).await;
    hangup(&r.h, "in-1");
    until_ok("ended", || r.h.core.calls_view().calls.is_empty()).await;
    assert!(!r.portal.session_is_open());
    assert_eq!(r.portal.sessions_closed(), 1);
}

#[tokio::test]
async fn the_panic_lock_closes_the_portal_session_before_it_returns() {
    let r = up("scr-panic", true).await;
    active_call(&r).await;
    share(&r, true);
    until_ok("asking", || row(&r).share_asking).await;
    r.portal.grant();
    until_ok("live", || row(&r).sharing).await;
    r.h.core.panic_lock();
    assert!(
        !r.portal.session_is_open(),
        "locked: the session is closed in the same instant"
    );
    until_ok("ended", || r.h.core.calls_view().calls.is_empty()).await;
    assert_eq!(
        outcomes(&r.h),
        vec![LogOutcome::Ended(EndReason::PrivacyBlocked)]
    );
    // After the unlock nothing comes back by itself.
    settle().await;
    assert_eq!(r.portal.sessions_opened(), 1);
}

#[tokio::test]
async fn ending_all_calls_for_privacy_closes_the_portal_session() {
    let r = up("scr-endall", true).await;
    active_call(&r).await;
    share(&r, true);
    until_ok("asking", || row(&r).share_asking).await;
    r.h.core.end_all_calls(Block::Privacy);
    until_ok("closed", || !r.portal.session_is_open()).await;
}

#[tokio::test]
async fn the_json_of_a_call_says_what_is_shared() {
    let r = up("scr-json", true).await;
    active_call(&r).await;
    share(&r, true);
    until_ok("asking", || row(&r).share_asking).await;
    let v: serde_json::Value = serde_json::from_str(&r.h.core.calls_view().calls_json()).unwrap();
    assert_eq!(v[0]["sharing"], false);
    assert_eq!(v[0]["sharingAsking"], true);
    r.portal.grant();
    until_ok("live", || row(&r).sharing).await;
    let v: serde_json::Value = serde_json::from_str(&r.h.core.calls_view().calls_json()).unwrap();
    assert_eq!(v[0]["sharing"], true);
    assert_eq!(v[0]["sharingAsking"], false);
}
