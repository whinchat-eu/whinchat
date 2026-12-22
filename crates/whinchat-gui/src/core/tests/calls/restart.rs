//! ICE restart after a long outage: sent once per outage, only after the ICE timeout, only by
//! the side that offers, only for a call that lives and a backend that can carry the new offer.
//! The media events are injected (the synthetic engine answers a restart with a new offer, which
//! is what the backend gets to see).

use whinchat_media::proto::{Event as MediaEvent, MediaState, SessionId};

use super::*;

pub(super) fn timers(ice: Duration, reconnecting: Duration) -> Timeouts {
    Timeouts {
        ice_restart: ice,
        reconnecting,
        ..slow()
    }
}

pub(super) fn state(h: &Harness, session: u32, state: MediaState) {
    h.core.calls_inject_media(MediaEvent::State {
        session: SessionId(session),
        state,
    });
}

/// How many offers of the call's own session went to the backend.
pub(super) fn offers(f: &Fake) -> usize {
    f.signals_peers
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, s)| p.is_empty() && matches!(s, CallSignal::Offer(_)))
        .count()
}

fn offers_to(f: &Fake, peer: &str) -> usize {
    f.signals_peers
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, s)| p == peer && matches!(s, CallSignal::Offer(_)))
        .count()
}

/// Lets the actor handle everything that was queued before: the mute switch goes through its
/// queue, so its effect shows that the earlier work is done.
pub(super) async fn settle(h: &Harness) {
    for muted in [true, false] {
        cmd(
            h,
            CallCommand::SetMute {
                account: KEY.into(),
                call: "out-1".into(),
                muted,
            },
        );
        until_ok("the actor answered", || {
            h.core
                .calls_view()
                .calls
                .first()
                .is_some_and(|c| c.muted == muted)
        })
        .await;
    }
}

async fn active_call(name: &str, t: Timeouts) -> (Harness, Arc<Fake>) {
    let (h, f) = up(name, MediaMode::Synthetic, t).await;
    start_call(&h, CallKind::Audio);
    connect_outgoing(&h, &f, "out-1").await;
    assert_eq!(offers(&f), 1);
    (h, f)
}

#[tokio::test]
async fn a_long_outage_restarts_ice_once_and_not_before_the_timeout() {
    let ice = Duration::from_millis(200);
    let (h, f) = active_call("restart-once", timers(ice, Duration::from_secs(300))).await;
    let lost = std::time::Instant::now();
    state(&h, 1, MediaState::Disconnected);
    until_ok("reconnecting", || {
        state_of(&h) == Some(CallState::Reconnecting)
    })
    .await;
    until_ok("the offer of the restart", || offers(&f) == 2).await;
    assert!(lost.elapsed() >= ice, "not before the timeout");
    // The same outage reported again does not ask again.
    state(&h, 1, MediaState::Disconnected);
    tokio::time::sleep(ice * 3).await;
    settle(&h).await;
    assert_eq!(offers(&f), 2);
    // The peer's answer is taken, the route returns, the call is active again.
    call_event(
        &f,
        CallEvent::Signal {
            call: CallId("out-1".into()),
            peer: String::new(),
            signal: CallSignal::Answer(sample_sdp(SdpKind::Answer, false)),
        },
    );
    state(&h, 1, MediaState::Connected);
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    // A new outage is a new episode.
    state(&h, 1, MediaState::Disconnected);
    until_ok("the second restart", || offers(&f) == 3).await;
    assert!(noted(&f, "send_call_signal"));
}

#[tokio::test]
async fn a_route_that_returns_in_time_is_left_alone() {
    let ice = Duration::from_millis(500);
    let (h, f) = active_call("restart-healed", timers(ice, Duration::from_secs(300))).await;
    state(&h, 1, MediaState::Disconnected);
    state(&h, 1, MediaState::Connected);
    until_ok("active again", || state_of(&h) == Some(CallState::Active)).await;
    // (The wait only gets longer on a slow machine: it cannot make this test pass by accident.)
    tokio::time::sleep(ice * 2).await;
    settle(&h).await;
    assert_eq!(offers(&f), 1);
}

#[tokio::test]
async fn nothing_is_sent_before_the_timeout_runs_out() {
    let (h, f) = active_call(
        "restart-early",
        timers(Duration::from_secs(300), Duration::from_secs(300)),
    )
    .await;
    state(&h, 1, MediaState::Disconnected);
    until_ok("reconnecting", || {
        state_of(&h) == Some(CallState::Reconnecting)
    })
    .await;
    settle(&h).await;
    assert_eq!(offers(&f), 1);
}

#[tokio::test]
async fn an_ended_call_is_not_restarted() {
    let ice = Duration::from_millis(300);
    let (h, f) = active_call("restart-ended", timers(ice, Duration::from_secs(300))).await;
    state(&h, 1, MediaState::Disconnected);
    until_ok("reconnecting", || {
        state_of(&h) == Some(CallState::Reconnecting)
    })
    .await;
    cmd(
        &h,
        CallCommand::Hangup {
            account: KEY.into(),
            call: "out-1".into(),
        },
    );
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    tokio::time::sleep(ice * 2).await;
    assert_eq!(offers(&f), 1);
    assert!(h.core.calls_view().calls.is_empty());
}

#[tokio::test]
async fn a_backend_that_cannot_carry_a_new_offer_gets_none_and_the_reconnect_timer_ends_the_call() {
    let caps = Capabilities {
        call_reoffer: false,
        ..all_caps()
    };
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(move |f| {
        *f.caps.lock().unwrap() = caps;
    }));
    let ice = Duration::from_millis(100);
    let h = start_with("restart-unsupported", &factory, |c, _| {
        c.calls = cfg(
            MediaMode::Synthetic,
            timers(ice, Duration::from_millis(900)),
        );
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    start_call(&h, CallKind::Audio);
    connect_outgoing(&h, &f, "out-1").await;
    state(&h, 1, MediaState::Disconnected);
    until_ok("reconnecting", || {
        state_of(&h) == Some(CallState::Reconnecting)
    })
    .await;
    // Past the ICE timeout, before the end of the call: still nothing.
    tokio::time::sleep(ice * 3).await;
    assert_eq!(offers(&f), 1);
    until_ok("the reconnect timer ended the call", || {
        log_outcomes(&h) == vec![LogOutcome::Ended(EndReason::Timeout)]
    })
    .await;
    assert_eq!(offers(&f), 1);
    assert!(noted(&f, "hangup out-1"));
}

#[tokio::test]
async fn the_answering_side_never_restarts() {
    let ice = Duration::from_millis(100);
    let (h, f) = up(
        "restart-answerer",
        MediaMode::Synthetic,
        timers(ice, Duration::from_secs(300)),
    )
    .await;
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
    for signal in [
        CallSignal::Offer(sample_sdp(SdpKind::Offer, false)),
        CallSignal::Candidate(SAMPLE_CANDIDATE.into()),
        CallSignal::EndOfCandidates,
    ] {
        signal_to(&f, "in-1", "", signal);
    }
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    state(&h, 1, MediaState::Disconnected);
    until_ok("reconnecting", || {
        state_of(&h) == Some(CallState::Reconnecting)
    })
    .await;
    tokio::time::sleep(ice * 4).await;
    assert_eq!(offers(&f), 0, "the caller's side offers, this side answers");
    // The caller's new offer is answered (the answering side takes a renegotiation).
    let answers = |f: &Fake| {
        f.signals_out
            .lock()
            .unwrap()
            .iter()
            .filter(|s| matches!(s, CallSignal::Answer(_)))
            .count()
    };
    let before = answers(&f);
    signal_to(
        &f,
        "in-1",
        "",
        CallSignal::Offer(sample_sdp(SdpKind::Offer, false)),
    );
    until_ok("answered again", || answers(&f) == before + 1).await;
}

#[tokio::test]
async fn in_a_group_call_only_the_session_that_lost_its_route_and_offers_is_restarted() {
    let ice = Duration::from_millis(150);
    let (h, f) = up(
        "restart-group",
        MediaMode::Synthetic,
        timers(ice, Duration::from_secs(300)),
    )
    .await;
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
    joined(&f, "out-1", "bob");
    joined(&f, "out-1", "carol");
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
    signal_to(
        &f,
        "out-1",
        "",
        CallSignal::Answer(sample_sdp(SdpKind::Answer, false)),
    );
    signal_to(&f, "out-1", "", CallSignal::EndOfCandidates);
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    // The sessions of the two participants (2 and 3: the server offers there) lose their route:
    // no restart of ours, and the call does not even move.
    state(&h, 2, MediaState::Disconnected);
    state(&h, 3, MediaState::Disconnected);
    tokio::time::sleep(ice * 3).await;
    settle(&h).await;
    assert_eq!(offers(&f), 1);
    assert_eq!((offers_to(&f, "bob"), offers_to(&f, "carol")), (0, 0));
    assert_eq!(state_of(&h), Some(CallState::Active));
    // The call's own session (1: this side offers) loses its route: it, and only it, restarts.
    state(&h, 1, MediaState::Disconnected);
    until_ok("the own session restarted", || offers(&f) == 2).await;
    tokio::time::sleep(ice * 3).await;
    settle(&h).await;
    assert_eq!(offers(&f), 2);
    assert_eq!((offers_to(&f, "bob"), offers_to(&f, "carol")), (0, 0));
}

#[tokio::test]
async fn a_backend_that_fails_to_carry_the_new_offer_does_not_end_the_call_by_itself() {
    let ice = Duration::from_millis(100);
    let (h, f) = active_call("restart-refused", timers(ice, Duration::from_secs(300))).await;
    f.refuse_reoffer
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let sent = |f: &Fake| {
        f.calls()
            .iter()
            .filter(|c| c.starts_with("send_call_signal"))
            .count()
    };
    let before = sent(&f);
    state(&h, 1, MediaState::Disconnected);
    until_ok("the restart was tried", || sent(&f) > before).await;
    settle(&h).await;
    // Refused, so not recorded as sent; the call is still there and waits for its own timer.
    assert_eq!(offers(&f), 1);
    assert_eq!(state_of(&h), Some(CallState::Reconnecting));
}
