//! "Hide my IP address" switched on while a call runs: the call was opened with direct routes,
//! but from then on no new address of this device may reach the peer (an ICE restart after a
//! network change gathers the addresses of the new network). The media events are injected.

use whinchat_media::proto::{Event as MediaEvent, SessionId};

use super::*;

/// A host candidate of another network, as the engine would offer it after a restart.
const NEW_HOST: &str = "candidate:7 1 udp 2130706431 198.51.100.40 52000 typ host";

fn candidates_out(f: &Fake) -> Vec<String> {
    f.signals_out
        .lock()
        .unwrap()
        .iter()
        .filter_map(|s| match s {
            CallSignal::Candidate(c) => Some(c.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn switched_on_during_a_call_no_new_address_of_this_device_is_sent() {
    let (h, f) = up("hide-midcall", MediaMode::Synthetic, slow()).await;
    start_call(&h, CallKind::Audio);
    connect_outgoing(&h, &f, "out-1").await;
    assert!(!h.core.calls_view().calls[0].hide_ip);
    h.send(Command::SetCallsHideIp(true));
    until_ok("the setting", || h.core.snapshot().calls_hide_ip).await;
    h.core.calls_inject_media(MediaEvent::LocalCandidate {
        session: SessionId(1),
        candidate: NEW_HOST.into(),
    });
    until_ok("ended for privacy", || {
        log_outcomes(&h) == [LogOutcome::Ended(EndReason::PrivacyBlocked)]
    })
    .await;
    assert!(
        !candidates_out(&f)
            .iter()
            .any(|c| c.contains("198.51.100.40")),
        "{:?}",
        candidates_out(&f)
    );
}

#[tokio::test]
async fn switched_on_during_a_call_holds_for_the_restart_after_a_network_change() {
    // The restart after a change of the network gathers the addresses of the new network: the
    // engine reports them through the same path, so they stay hidden as well.
    let (h, f, w) = super::netchange::active_watched("hide-netchange", slow()).await;
    h.send(Command::SetCallsHideIp(true));
    until_ok("the setting", || h.core.snapshot().calls_hide_ip).await;
    assert!(w.fire(crate::core::netwatch::Change::Network));
    until_ok("the offer of the restart", || {
        super::restart::offers(&f) == 2
    })
    .await;
    h.core.calls_inject_media(MediaEvent::LocalCandidate {
        session: SessionId(1),
        candidate: NEW_HOST.into(),
    });
    until_ok("ended for privacy", || {
        log_outcomes(&h) == [LogOutcome::Ended(EndReason::PrivacyBlocked)]
    })
    .await;
    assert!(
        !candidates_out(&f)
            .iter()
            .any(|c| c.contains("198.51.100.40")),
        "{:?}",
        candidates_out(&f)
    );
}
