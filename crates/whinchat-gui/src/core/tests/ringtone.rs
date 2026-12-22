//! The ring tone at the level of the hub: it plays on the synthetic speaker while a call rings out
//! loud (and the ringback while an outgoing call rings at the other end), it follows the rules of
//! the notifications and the person's choice, and it stops on answer, decline, Esc, the caller's
//! hang-up and the panic lock. The checks read the samples the synthetic speaker received.

use whinchat_protocol::{CallEvent, CallId, CallKind, CallState, RemoteEvent};

use super::devices::{KEY, call_event, cmd, incoming, settle, slow, state_of};
use super::*;
use crate::core::CallCommand;
use crate::core::calls::{CallsConfig, MediaMode};
use crate::core::devices::ring::{Ring, Tone};
use crate::core::devices::synthetic::{Probe, SyntheticDevices};
use crate::core::devices::{DeviceKind, DevicesConfig, Slot};

async fn up(name: &str) -> (Harness, Arc<Fake>, Arc<Fake>, Arc<Probe>) {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let devices = Arc::new(SyntheticDevices::new());
    let p = devices.probe();
    let h = start_with(name, &factory, move |c, _| {
        c.calls = CallsConfig {
            media: MediaMode::Synthetic,
            timeouts: slow(),
            devices: DevicesConfig { factory: devices },
            net: crate::core::hub::calls_net::NetSetup::default(),
            net_watch: None,
        };
    });
    h.ready(&["p1", "p2"]).await;
    (h, factory.fake("p1"), factory.fake("p2"), p)
}

/// The tone as the generator makes it, from its start.
fn tone(t: Tone, volume: u8, len: usize) -> Vec<i16> {
    let mut v = vec![0; len];
    Ring { tone: t, volume }.fill(0, &mut v);
    v
}

/// Waits until the speaker got this many samples.
async fn heard(p: &Probe, n: u64) {
    until_ok("the ring is heard", || p.written() >= n).await;
}

fn ringing(h: &Harness) -> bool {
    h.core.call_devices().ring_playing()
}

#[tokio::test]
async fn an_incoming_call_rings_on_the_speaker_and_answering_stops_it_at_once() {
    let (h, f, _, p) = up("ring-answer").await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    heard(&p, 9_600).await;
    let got = p.played();
    assert_eq!(got, tone(Tone::Ring, 70, got.len()), "the generator's tone");
    assert!(got.iter().any(|s| s.abs() > 1_000), "audible");
    assert_eq!(
        p.opened_total(Slot::Microphone),
        0,
        "the ring opens no microphone"
    );
    assert_eq!(p.opened_total(Slot::Camera), 0);
    cmd(
        &h,
        CallCommand::Accept {
            account: KEY.into(),
            call: "in-1".into(),
            kind: CallKind::Audio,
        },
    );
    until_ok("answered", || state_of(&h) != Some(CallState::Ringing)).await;
    until_ok("no ring", || !ringing(&h)).await;
    // The ring's speaker was closed (its buffer dropped) and the call opened its own.
    until_ok("call speaker", || p.opened_total(Slot::Speaker) == 2).await;
}

#[tokio::test]
async fn declining_the_caller_hanging_up_and_esc_stop_the_ring() {
    let (h, f, _, p) = up("ring-stop").await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("ring", || ringing(&h)).await;
    cmd(
        &h,
        CallCommand::Decline {
            account: KEY.into(),
            call: "in-1".into(),
        },
    );
    until_ok("declined: quiet", || p.open_now(Slot::Speaker) == 0).await;
    call_event(&f, CallEvent::Incoming(incoming("in-2", CallKind::Audio)));
    until_ok("ring again", || ringing(&h)).await;
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("in-2".into()),
            event: RemoteEvent::Hangup,
        },
    );
    until_ok("caller gone: quiet", || p.open_now(Slot::Speaker) == 0).await;
    call_event(&f, CallEvent::Incoming(incoming("in-3", CallKind::Audio)));
    until_ok("ring a third time", || ringing(&h)).await;
    cmd(
        &h,
        CallCommand::Silence {
            account: KEY.into(),
            call: "in-3".into(),
        },
    );
    until_ok("silenced: quiet", || p.open_now(Slot::Speaker) == 0).await;
    // Silenced, not declined: the call still rings in its window and the list.
    assert_eq!(state_of(&h), Some(CallState::Ringing));
    settle().await;
    assert!(!p.any_open());
}

#[tokio::test]
async fn the_same_call_on_two_accounts_rings_once() {
    let (h, f1, f2, p) = up("ring-twice").await;
    call_event(&f1, CallEvent::Incoming(incoming("same", CallKind::Audio)));
    call_event(&f2, CallEvent::Incoming(incoming("same", CallKind::Audio)));
    until_ok("both ring", || h.core.calls_view().calls.len() == 2).await;
    heard(&p, 48_000).await;
    // One tone, written once per tick: the samples are the tone itself, not two of it mixed or
    // interleaved, and one speaker.
    let got = p.played();
    assert_eq!(got, tone(Tone::Ring, 70, got.len()));
    assert_eq!(p.opened_total(Slot::Speaker), 1);
}

#[tokio::test]
async fn do_not_disturb_and_a_pause_keep_the_ring_quiet() {
    let (h, f, _, p) = up("ring-dnd").await;
    h.send(Command::SetPresence {
        account: KEY.into(),
        name: Some("dnd".into()),
    });
    until_ok("dnd", || h.core.accounts_rows()[0].presence == "dnd").await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("held back", || {
        h.core.calls_view().calls.first().is_some_and(|c| c.silent)
    })
    .await;
    settle().await;
    assert_eq!(p.opened_total(Slot::Speaker), 0);
    h.send(Command::SetPresence {
        account: KEY.into(),
        name: None,
    });
    until_ok("back", || h.core.accounts_rows()[0].presence != "dnd").await;
    h.send(Command::Notify(crate::core::NotifyCommand::Pause(
        "1h".into(),
    )));
    h.idle().await;
    call_event(&f, CallEvent::Incoming(incoming("in-2", CallKind::Audio)));
    until_ok("two held back", || {
        h.core
            .calls_view()
            .calls
            .iter()
            .filter(|c| c.silent)
            .count()
            == 2
    })
    .await;
    settle().await;
    assert_eq!(p.opened_total(Slot::Speaker), 0);
    assert_eq!(p.written(), 0);
}

#[tokio::test]
async fn the_choice_switches_the_ring_off_and_sets_its_volume_on_the_chosen_speaker() {
    let (h, f, _, p) = up("ring-prefs").await;
    let set = |k: &str, v: &str| {
        cmd(
            &h,
            CallCommand::SetPref {
                key: k.into(),
                value: v.into(),
            },
        );
    };
    set("ringSound", "false");
    until_ok("off", || !h.core.calls_view().rules.prefs.ring_sound).await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("rings", || state_of(&h) == Some(CallState::Ringing)).await;
    settle().await;
    assert_eq!(p.opened_total(Slot::Speaker), 0, "switched off: no sound");
    // On again, softer, on the headphones: the ring follows at once.
    h.core
        .call_devices()
        .choose(DeviceKind::Speaker, "synthetic-speaker-2")
        .unwrap();
    set("ringVolume", "20");
    set("ringSound", "true");
    heard(&p, 9_600).await;
    assert_eq!(p.last_id(Slot::Speaker), "synthetic-speaker-2");
    let got = p.played();
    assert_eq!(got, tone(Tone::Ring, 20, got.len()));
}

#[tokio::test]
async fn an_outgoing_call_plays_the_ringback_until_the_other_side_answers() {
    let (h, f, _, p) = up("ring-back").await;
    cmd(
        &h,
        CallCommand::Start {
            account: KEY.into(),
            conversation: "c1".into(),
            kind: CallKind::Audio,
        },
    );
    until_ok("calling", || state_of(&h) == Some(CallState::Calling)).await;
    heard(&p, 9_600).await;
    let got = p.played();
    assert_eq!(got, tone(Tone::Ringback, 70, got.len()));
    assert_eq!(p.opened_total(Slot::Microphone), 0);
    call_event(
        &f,
        CallEvent::Remote {
            call: CallId("out-1".into()),
            event: RemoteEvent::Accepted,
        },
    );
    until_ok("connecting", || state_of(&h) != Some(CallState::Calling)).await;
    until_ok("ringback over", || !ringing(&h)).await;
}

#[tokio::test]
async fn the_panic_lock_stops_the_ring_before_it_returns() {
    let (h, f, _, p) = up("ring-panic").await;
    call_event(&f, CallEvent::Incoming(incoming("in-1", CallKind::Audio)));
    until_ok("ring", || ringing(&h)).await;
    h.core.panic_lock();
    assert!(!p.any_open(), "locked: the ring is gone at once");
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    // A call that comes while locked does not ring out loud either.
    call_event(&f, CallEvent::Incoming(incoming("in-2", CallKind::Audio)));
    h.idle().await;
    let before = p.written();
    settle().await;
    assert!(!p.any_open());
    assert_eq!(p.written(), before);
}
