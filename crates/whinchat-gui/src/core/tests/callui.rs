//! The interface side of calls in the hub: which incoming calls ring out loud (the rules of the
//! notifications decide, as for a message), what stays in the list and the log, the choices of
//! the page "Calls", the screen share request and the panic lock.

use std::time::Duration;

use whinchat_protocol::{
    CallDirection, CallEvent, CallId, CallInfo, CallKind, CallSecurity, CallState, EndReason,
    RemoteEvent,
};

use super::*;
use crate::core::CallCommand;
use crate::core::calls::{CallsConfig, LogOutcome, MediaMode, Timeouts};
use crate::core::notify::{Clock, NotificationSink, RecordingSink};
use crate::core::{NotifyCommand, PrivacyCommand};

const KEY: &str = "corp:p1";

struct Rig {
    h: Harness,
    f: Arc<Fake>,
    sink: Arc<RecordingSink>,
}

fn slow() -> Timeouts {
    Timeouts {
        ring: Duration::from_secs(300),
        calling: Duration::from_secs(300),
        connecting: Duration::from_secs(300),
        reconnecting: Duration::from_secs(300),
        ice_restart: Duration::from_secs(300),
    }
}

async fn rig(name: &str, muted_c2: bool) -> Rig {
    let factory = FakeFactory::new(&["p1"]);
    if muted_c2 {
        *factory.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
            f.convs.lock().unwrap()[1].muted = true;
        }));
    }
    let sink = Arc::new(RecordingSink::default());
    let s = sink.clone();
    let clock = super::notify::TestClock::new();
    let h = start_with(name, &factory, move |c, _| {
        c.notify_sink = Some(s as Arc<dyn NotificationSink>);
        c.clock = Some(clock as Arc<dyn Clock>);
        c.calls = CallsConfig {
            media: MediaMode::Synthetic,
            timeouts: slow(),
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
        };
        c.key_store = Some(Arc::new(crate::core::cache::MemoryKeyStore::default()));
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    f.caps.lock().unwrap().call_audio = true;
    f.caps.lock().unwrap().call_video = true;
    f.caps.lock().unwrap().call_screen_share = true;
    Rig { h, f, sink }
}

fn info(id: &str, conv: &str, kind: CallKind) -> CallInfo {
    CallInfo {
        id: CallId(id.into()),
        conversation: ConversationId(conv.into()),
        direction: CallDirection::Incoming,
        kind,
        peer: "Demo Bravo".into(),
        group: false,
        security: CallSecurity::None,
    }
}

fn ring(r: &Rig, id: &str, conv: &str) {
    r.f.emit(Event::Call(CallEvent::Incoming(info(
        id,
        conv,
        CallKind::Audio,
    ))));
}

fn hangup_remote(r: &Rig, id: &str) {
    r.f.emit(Event::Call(CallEvent::Remote {
        call: CallId(id.into()),
        event: RemoteEvent::Hangup,
    }));
}

fn cmd(r: &Rig, c: CallCommand) {
    r.h.send(Command::Call(c));
}

fn silent_of(r: &Rig, id: &str) -> Option<bool> {
    r.h.core
        .calls_view()
        .calls
        .iter()
        .find(|c| c.call == id)
        .map(|c| c.silent)
}

#[tokio::test]
async fn a_call_the_rules_allow_rings_and_a_notification_goes_out() {
    let r = rig("callui-rings", false).await;
    ring(&r, "in-1", "c1");
    until_ok("ringing", || silent_of(&r, "in-1") == Some(false)).await;
    until_ok("notified", || r.sink.sent().len() == 1).await;
    let n = r.sink.sent()[0].clone();
    assert_eq!(n.id, "call-in-1");
    assert_eq!(n.conversation, "c1");
    assert!(n.body.contains("Demo Bravo"), "{}", n.body);
    // The window and the sound are the interface's: the counts say how many ring loud.
    assert_eq!(r.h.core.calls_view().counts().0, 1);
    // An answered or ended call takes its notification back.
    hangup_remote(&r, "in-1");
    until_ok("withdrawn", || {
        r.sink.withdrawn().contains(&"call-in-1".to_string())
    })
    .await;
}

#[tokio::test]
async fn a_muted_conversation_holds_the_call_back_but_it_stays_in_the_list_and_is_missed() {
    let r = rig("callui-muted", true).await;
    ring(&r, "in-1", "c2");
    until_ok("held back", || silent_of(&r, "in-1") == Some(true)).await;
    assert!(r.sink.sent().is_empty(), "{:?}", r.sink.sent());
    let (loud, held, _) = r.h.core.calls_view().counts();
    assert_eq!((loud, held), (0, 1));
    // It can still be answered from the list; nobody does: the caller gives up.
    hangup_remote(&r, "in-1");
    until_ok("missed", || {
        r.h.core.calls_view().log.first().map(|l| l.outcome) == Some(LogOutcome::Missed)
    })
    .await;
    let view = r.h.core.calls_view();
    assert!(!view.log[0].seen);
    assert_eq!(view.counts().2, 1);
    cmd(
        &r,
        CallCommand::MarkSeen {
            account: String::new(),
        },
    );
    until_ok("seen", || r.h.core.calls_view().counts().2 == 0).await;
}

#[tokio::test]
async fn do_not_disturb_and_a_pause_hold_calls_back_like_messages() {
    let r = rig("callui-dnd", false).await;
    r.h.send(Command::SetPresence {
        account: KEY.into(),
        name: Some("dnd".into()),
    });
    until_ok("dnd", || r.h.core.accounts_rows()[0].presence == "dnd").await;
    ring(&r, "in-1", "c1");
    until_ok("held", || silent_of(&r, "in-1") == Some(true)).await;
    hangup_remote(&r, "in-1");
    until_ok("gone", || r.h.core.calls_view().calls.is_empty()).await;
    r.h.send(Command::SetPresence {
        account: KEY.into(),
        name: None,
    });
    until_ok("back", || r.h.core.accounts_rows()[0].presence != "dnd").await;
    r.h.send(Command::Notify(NotifyCommand::Pause("1h".into())));
    r.h.idle().await;
    ring(&r, "in-2", "c1");
    until_ok("held by the pause", || silent_of(&r, "in-2") == Some(true)).await;
    assert!(r.sink.sent().is_empty(), "{:?}", r.sink.sent());
    let log = r.h.core.calls_view().log;
    assert_eq!(log.len(), 1, "the first one was logged as missed");
    assert_eq!(log[0].outcome, LogOutcome::Missed);
}

#[tokio::test]
async fn without_the_desktop_notification_choice_nothing_is_sent_but_the_call_rings() {
    let r = rig("callui-notify-off", false).await;
    cmd(
        &r,
        CallCommand::SetPref {
            key: "notify".into(),
            value: "false".into(),
        },
    );
    until_ok("pref", || !r.h.core.calls_view().rules.prefs.notify).await;
    ring(&r, "in-1", "c1");
    until_ok("rings", || silent_of(&r, "in-1") == Some(false)).await;
    r.h.idle().await;
    assert!(r.sink.sent().is_empty());
}

#[tokio::test]
async fn the_choices_of_the_calls_page_are_checked_and_saved() {
    let r = rig("callui-prefs", false).await;
    let set = |k: &str, v: &str| {
        cmd(
            &r,
            CallCommand::SetPref {
                key: k.into(),
                value: v.into(),
            },
        );
    };
    set("ringVolume", "35");
    set("notify", "false");
    until_ok("saved", || {
        let p = r.h.core.calls_view().rules.prefs;
        p.ring_volume == 35 && !p.notify
    })
    .await;
    // Nonsense changes nothing.
    set("ringVolume", "loud");
    set("ringVolume", "900");
    // The address and the devices have their own settings, not this one.
    set("hideIp", "true");
    set("pttKey", "F9");
    set("noSuchKey", "true");
    r.h.idle().await;
    let p = r.h.core.calls_view().rules.prefs;
    assert_eq!(p.ring_volume, 35);
    // It is on disk for the next start.
    until_ok("on disk", || r.h.dir.join("gui.json").exists()).await;
    let raw = std::fs::read_to_string(r.h.dir.join("gui.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(json["calls"]["ringVolume"], 35, "{raw}");
    assert!(json["calls"].get("hideIp").is_none(), "{raw}");
}

#[tokio::test]
async fn a_screen_share_request_does_nothing_before_the_call_is_active() {
    let r = rig("callui-share", false).await;
    ring(&r, "in-1", "c1");
    until_ok("ringing", || silent_of(&r, "in-1").is_some()).await;
    // Not active yet: nothing is shared.
    cmd(
        &r,
        CallCommand::SetScreenShare {
            account: KEY.into(),
            call: "in-1".into(),
            enabled: true,
        },
    );
    r.h.idle().await;
    assert!(!r.h.core.calls_view().calls[0].sharing);
    cmd(
        &r,
        CallCommand::Accept {
            account: KEY.into(),
            call: "in-1".into(),
            kind: CallKind::Audio,
        },
    );
    until_ok("answered", || {
        r.h.core.calls_view().calls.first().map(|c| c.state) != Some(CallState::Ringing)
    })
    .await;
}

#[tokio::test]
async fn the_panic_lock_ends_every_call_with_the_privacy_reason_and_shows_no_names() {
    let r = rig("callui-panic", false).await;
    ring(&r, "in-1", "c1");
    until_ok("ringing", || silent_of(&r, "in-1").is_some()).await;
    r.h.core.panic_lock();
    until_ok("ended", || r.h.core.calls_view().calls.is_empty()).await;
    let view = r.h.core.calls_view();
    assert!(view.locked);
    assert_eq!(
        view.log.first().map(|l| l.outcome),
        Some(LogOutcome::Ended(EndReason::PrivacyBlocked))
    );
    assert!(
        view.log
            .iter()
            .all(|l| l.peer.is_empty() && l.conversation.is_empty()),
        "{:?}",
        view.log
    );
    // While locked a new call does not ring in the interface: it is held back and neutral.
    ring(&r, "in-2", "c1");
    r.h.idle().await;
    for n in r.sink.sent() {
        assert!(!n.body.contains("Demo Bravo"), "{n:?}");
    }
    r.h.send(Command::Privacy(PrivacyCommand::Unlock(Password(
        String::new(),
    ))));
}
