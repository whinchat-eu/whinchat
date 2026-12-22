//! ICE restart on a changed local network or a wake-up from standby: at once (not after the
//! outage timer), once per burst of changes, only by the side that offers, only while a call has
//! media and only where the backend can carry a new offer. The changes come from the fake
//! watcher (`core::netwatch::Fake`); nothing reads the machine's network.

use whinchat_media::proto::MediaState;

use super::restart::{offers, settle, state, timers};
use super::*;
use crate::core::netwatch::{Change, Fake as FakeWatch};

const SETTLE: Duration = Duration::from_millis(150);

pub(super) async fn up_watched(
    name: &str,
    caps: Capabilities,
    t: Timeouts,
) -> (Harness, Arc<Fake>, Arc<FakeWatch>) {
    let watch = FakeWatch::new(SETTLE);
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(move |f| {
        *f.caps.lock().unwrap() = caps;
    }));
    let w = watch.clone();
    let h = start_with(name, &factory, move |c, _| {
        c.calls = cfg(MediaMode::Synthetic, t);
        c.calls.net_watch = Some(w);
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    (h, f, watch)
}

pub(super) async fn active_watched(
    name: &str,
    t: Timeouts,
) -> (Harness, Arc<Fake>, Arc<FakeWatch>) {
    let (h, f, w) = up_watched(name, all_caps(), t).await;
    start_call(&h, CallKind::Audio);
    connect_outgoing(&h, &f, "out-1").await;
    assert_eq!(offers(&f), 1);
    (h, f, w)
}

#[tokio::test]
async fn a_changed_network_and_a_wake_up_restart_ice_at_once() {
    // The outage timer is far away: only the change can have asked.
    let (h, f, w) = active_watched("net-change", slow()).await;
    assert!(w.live(), "a call with media is watched");
    let changed = std::time::Instant::now();
    assert!(w.fire(Change::Network));
    until_ok("the offer of the restart", || offers(&f) == 2).await;
    assert!(changed.elapsed() >= SETTLE, "not before the burst settled");
    assert_eq!(state_of(&h), Some(CallState::Active), "the call goes on");
    // The peer answers the new offer; a wake-up from standby restarts once more.
    signal_to(
        &f,
        "out-1",
        "",
        CallSignal::Answer(sample_sdp(SdpKind::Answer, false)),
    );
    assert!(w.fire(Change::Resumed));
    until_ok("the restart after the wake-up", || offers(&f) == 3).await;
    assert!(noted(&f, "send_call_signal"));
}

#[tokio::test]
async fn a_burst_of_changes_is_one_restart() {
    let (h, f, w) = active_watched("net-burst", slow()).await;
    for _ in 0..10 {
        assert!(w.fire(Change::Network));
        tokio::time::sleep(SETTLE / 10).await;
    }
    until_ok("the offer of the restart", || offers(&f) == 2).await;
    // (Waiting only makes a second restart more likely to show: it cannot pass by accident.)
    tokio::time::sleep(SETTLE * 3).await;
    settle(&h).await;
    assert_eq!(offers(&f), 2);
}

#[tokio::test]
async fn a_burst_that_does_not_end_is_acted_on_anyway() {
    let (_h, f, w) = active_watched("net-storm", slow()).await;
    // Changes faster than the settle time, for longer than four of them: the restart comes
    // while they still come.
    let end = std::time::Instant::now() + SETTLE * 12;
    while std::time::Instant::now() < end && offers(&f) < 2 {
        assert!(w.fire(Change::Network));
        tokio::time::sleep(SETTLE / 5).await;
    }
    assert_eq!(offers(&f), 2, "restarted during the storm");
}

#[tokio::test]
async fn only_a_call_with_media_is_watched() {
    let (h, f, w) = up_watched("net-idle", all_caps(), slow()).await;
    assert!(
        !w.live() && !w.fire(Change::Network),
        "no call, no watching"
    );
    start_call(&h, CallKind::Audio);
    connect_outgoing(&h, &f, "out-1").await;
    assert!(w.live());
    cmd(
        &h,
        CallCommand::Hangup {
            account: KEY.into(),
            call: "out-1".into(),
        },
    );
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    until_ok("not watched any more", || !w.live()).await;
    assert!(!w.fire(Change::Network));
}

#[tokio::test]
async fn the_answering_side_and_a_backend_without_new_offers_do_not_restart() {
    // The answering side: the caller's side restarts (no glare).
    let (h, f, w) = up_watched("net-answerer", all_caps(), slow()).await;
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
    for signal in [
        CallSignal::Offer(sample_sdp(SdpKind::Offer, false)),
        CallSignal::Candidate(SAMPLE_CANDIDATE.into()),
        CallSignal::EndOfCandidates,
    ] {
        signal_to(&f, "in-1", "", signal);
    }
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    assert!(w.fire(Change::Network));
    tokio::time::sleep(SETTLE * 3).await;
    assert_eq!(offers(&f), 0, "the caller's side offers, this side answers");
    assert_eq!(state_of(&h), Some(CallState::Active));

    // A backend that cannot carry a new offer: nothing is asked of the engine.
    let caps = Capabilities {
        call_reoffer: false,
        ..all_caps()
    };
    let (h, f, w) = up_watched("net-unsupported", caps, slow()).await;
    start_call(&h, CallKind::Audio);
    connect_outgoing(&h, &f, "out-1").await;
    assert!(w.fire(Change::Network));
    tokio::time::sleep(SETTLE * 3).await;
    settle(&h).await;
    assert_eq!(offers(&f), 1);
    assert_eq!(state_of(&h), Some(CallState::Active));
}

#[tokio::test]
async fn a_route_still_lost_after_the_restart_gets_a_fresh_outage_clock() {
    let ice = Duration::from_millis(400);
    let (h, f, w) = active_watched("net-outage", timers(ice, Duration::from_secs(300))).await;
    state(&h, 1, MediaState::Disconnected);
    until_ok("reconnecting", || {
        state_of(&h) == Some(CallState::Reconnecting)
    })
    .await;
    let fired = std::time::Instant::now();
    assert!(w.fire(Change::Network));
    until_ok("the restart of the change", || offers(&f) == 2).await;
    // (An engine restarts again only once its last restart was answered.)
    signal_to(
        &f,
        "out-1",
        "",
        CallSignal::Answer(sample_sdp(SdpKind::Answer, false)),
    );
    // The route does not come back: the outage clock that the change started afresh asks once
    // more (the clock of the outage itself would have asked before this).
    until_ok("the restart of the outage", || offers(&f) == 3).await;
    assert!(fired.elapsed() >= SETTLE + ice, "the clock started afresh");
}
