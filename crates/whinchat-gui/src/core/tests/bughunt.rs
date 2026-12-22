//! Faults found by looking at how the parts of a call fit together (final bug hunt).

use std::time::Duration;

use whinchat_protocol::Capabilities;
use whinchat_protocol::{
    CallDirection, CallEvent, CallId, CallInfo, CallKind, CallSecurity, RemoteEvent,
};

use super::*;
use crate::core::CallCommand;
use crate::core::calls::{CallsConfig, MediaMode, Timeouts};

const KEY: &str = "corp:p1";

fn slow() -> Timeouts {
    Timeouts {
        ring: Duration::from_secs(300),
        calling: Duration::from_secs(300),
        connecting: Duration::from_secs(300),
        reconnecting: Duration::from_secs(300),
        ice_restart: Duration::from_secs(300),
    }
}

fn incoming(id: &str) -> CallInfo {
    CallInfo {
        id: CallId(id.into()),
        conversation: ConversationId("c1".into()),
        direction: CallDirection::Incoming,
        kind: CallKind::Audio,
        peer: "Peer".into(),
        group: false,
        security: CallSecurity::None,
    }
}

fn open_net() -> crate::core::hub::calls_net::NetSetup {
    crate::core::hub::calls_net::NetSetup {
        egress: Some(whinchat_plugin_net::Egress::new(
            whinchat_tls::netconf::NetConf {
                proxy: whinchat_tls::netconf::ProxyMode::Direct,
                ..whinchat_tls::netconf::NetConf::default()
            },
            None,
            Vec::new(),
        )),
        ..crate::core::hub::calls_net::NetSetup::default()
    }
}

#[tokio::test]
async fn delete_all_forgets_the_call_log_the_running_calls_and_the_device_choices() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("bh-wipe-calls", &factory, |c, _| {
        c.calls = CallsConfig {
            media: MediaMode::Synthetic,
            timeouts: slow(),
            net: open_net(),
            ..CallsConfig::default()
        };
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    // One call that was missed (a log line with a name) and one that rings.
    f.emit(Event::Call(CallEvent::Incoming(incoming("in-1"))));
    until_ok("ringing", || !h.core.calls_view().calls.is_empty()).await;
    f.emit(Event::Call(CallEvent::Remote {
        call: CallId("in-1".into()),
        event: RemoteEvent::Hangup,
    }));
    until_ok("missed", || !h.core.calls_view().log.is_empty()).await;
    f.emit(Event::Call(CallEvent::Incoming(incoming("in-2"))));
    until_ok("ringing", || !h.core.calls_view().calls.is_empty()).await;
    h.core
        .call_devices()
        .set_prefs(|p| p.noise_suppress = false);
    until_ok("devices.json", || h.dir.join("devices.json").exists()).await;
    h.send(Command::DeleteAllLocalData);
    until_ok("empty", || {
        !h.core.snapshot().signed_in && !h.core.snapshot().busy
    })
    .await;
    assert!(
        !h.dir.join("devices.json").exists(),
        "the device choices are local data"
    );
    until_ok("no calls", || h.core.calls_view().calls.is_empty()).await;
    assert!(
        h.core.calls_view().log.is_empty(),
        "the call log names people"
    );
}

#[tokio::test]
async fn a_blocked_account_places_no_call() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        *f.unprotected.lock().unwrap() = true;
        f.security
            .lock()
            .unwrap()
            .insert(None, info(false, false, false));
        *f.caps.lock().unwrap() = Capabilities {
            call_audio: true,
            ..Capabilities::default()
        };
    }));
    let h = start_with("bh-blocked-call", &factory, |c, _| {
        c.calls = CallsConfig {
            media: MediaMode::Synthetic,
            timeouts: slow(),
            net: open_net(),
            ..CallsConfig::default()
        };
    });
    until_ok("blocked", || {
        h.core
            .accounts_rows()
            .first()
            .is_some_and(|r| r.state == "blocked")
    })
    .await;
    h.send(Command::Call(CallCommand::Start {
        account: KEY.into(),
        conversation: "c1".into(),
        kind: CallKind::Audio,
    }));
    // A message to the same conversation is the yardstick: it needs the actor's turn too.
    h.send(Command::Call(CallCommand::MarkSeen {
        account: String::new(),
    }));
    tokio::time::sleep(Duration::from_millis(150)).await;
    let f = factory.fake("p1");
    assert!(
        !f.calls().iter().any(|c| c.starts_with("start_call")),
        "{:?}",
        f.calls()
    );
    assert!(h.core.calls_view().calls.is_empty());
}

#[tokio::test]
async fn signing_out_forgets_the_call_log_of_the_account() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("bh-signout-log", &factory, |c, _| {
        c.calls = CallsConfig {
            media: MediaMode::Synthetic,
            timeouts: slow(),
            net: open_net(),
            ..CallsConfig::default()
        };
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    f.emit(Event::Call(CallEvent::Incoming(incoming("in-1"))));
    until_ok("ringing", || !h.core.calls_view().calls.is_empty()).await;
    f.emit(Event::Call(CallEvent::Remote {
        call: CallId("in-1".into()),
        event: RemoteEvent::Hangup,
    }));
    until_ok("missed", || !h.core.calls_view().log.is_empty()).await;
    f.emit(Event::Call(CallEvent::Incoming(incoming("in-2"))));
    until_ok("ringing", || !h.core.calls_view().calls.is_empty()).await;
    h.send(Command::SignOut(KEY.into()));
    until_ok("gone", || h.core.accounts_rows().is_empty()).await;
    until_ok("no calls", || h.core.calls_view().calls.is_empty()).await;
    until_ok("no log", || h.core.calls_view().log.is_empty()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ending_the_program_hangs_up_a_running_call_and_leaves_a_ringing_one_alone() {
    use super::devices::{accept, ring, state_of};
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("bh-exit-calls", &factory, |c, _| {
        c.calls = CallsConfig {
            media: MediaMode::Synthetic,
            timeouts: slow(),
            net: open_net(),
            ..CallsConfig::default()
        };
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    ring(&h, &f, "in-1", CallKind::Audio).await;
    accept(&h, "in-1", CallKind::Audio);
    until_ok("active", || {
        state_of(&h) == Some(whinchat_protocol::CallState::Active)
    })
    .await;
    f.emit(Event::Call(CallEvent::Incoming(incoming("in-2"))));
    until_ok("second rings", || h.core.calls_view().calls.len() == 2).await;
    h.core.shutdown();
    // The peer is told before the program is gone: no wait after `shutdown`.
    assert!(
        f.calls().iter().any(|c| c.starts_with("hangup in-1")),
        "{:?}",
        f.calls()
    );
    assert!(
        !f.calls().iter().any(|c| c.starts_with("decline_call")),
        "a ring that nobody answered is left for the person's other devices"
    );
}
