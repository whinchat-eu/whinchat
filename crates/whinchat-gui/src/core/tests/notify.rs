//! Notifications through the hub: which message reaches the sink, what a click does, what is saved.

use super::*;
use crate::core::NotifyCommand;
use crate::core::notify::{Clock, NotificationSink, NotifyPrefs, RecordingSink};
use crate::core::tray::{RecordingTray, TrayEvent, TrayHost};
use std::sync::atomic::AtomicI64;

/// A clock the test sets: Monday 2024-01-01 12:00 UTC to start with.
pub(super) struct TestClock {
    now: AtomicI64,
}

impl TestClock {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            now: AtomicI64::new(1_704_110_400_000),
        })
    }

    pub(super) fn advance(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }

    fn utc_offset_secs(&self) -> i32 {
        0
    }
}

struct Rig {
    h: Harness,
    fake: Arc<Fake>,
    sink: Arc<RecordingSink>,
    tray: Arc<RecordingTray>,
    clock: Arc<TestClock>,
}

async fn rig(name: &str) -> Rig {
    let factory = FakeFactory::new(&["p1"]);
    let sink = Arc::new(RecordingSink::default());
    let clock = TestClock::new();
    let tray = Arc::new(RecordingTray::default());
    let (s, c, t) = (sink.clone(), clock.clone(), tray.clone());
    let h = start_with(name, &factory, move |config, _| {
        config.notify_sink = Some(s as Arc<dyn NotificationSink>);
        config.tray = Some(t as Arc<dyn TrayHost>);
        config.clock = Some(c as Arc<dyn Clock>);
    });
    h.ready(&["p1"]).await;
    let fake = factory.fake("p1");
    Rig {
        h,
        fake,
        sink,
        tray,
        clock,
    }
}

fn incoming(conv: &str, id: &str, text: &str) -> Event {
    Event::Message(msg(conv, id, text, false, 100))
}

fn cmd(rig: &Rig, c: NotifyCommand) {
    rig.h.send(Command::Notify(c));
}

/// Waits until the core has taken every event emitted so far (a message in the list).
async fn took(rig: &Rig, conv: &str, text: &str) {
    until_ok("event taken", || {
        rig.h
            .core
            .conversation_rows()
            .iter()
            .any(|r| r.conv_id == conv && r.preview == text)
    })
    .await;
}

#[tokio::test]
async fn a_message_of_someone_else_shows_the_conversation_and_the_text() {
    let r = rig("notify-basic").await;
    r.fake
        .emit(incoming("c2", "n1", "hello from the other side"));
    until_ok("notified", || !r.sink.sent().is_empty()).await;
    let n = &r.sink.sent()[0];
    assert_eq!(n.title, "Demo Charlie");
    assert_eq!(n.body, "hello from the other side");
    assert_eq!(
        (n.account.as_str(), n.conversation.as_str()),
        ("corp:p1", "c2")
    );
    assert_eq!(n.id, "corp:p1|c2");
}

#[tokio::test]
async fn a_notification_shows_what_the_message_says_not_its_source_syntax() {
    let r = rig("notify-plain").await;
    r.fake.emit(incoming(
        "c2",
        "n1",
        r"Meeting **moved**, see [the plan](https://x.invalid/p) \[URGENT\] server\_down",
    ));
    until_ok("notified", || !r.sink.sent().is_empty()).await;
    assert_eq!(
        r.sink.sent()[0].body,
        "Meeting moved, see the plan (https://x.invalid/p) [URGENT] server_down"
    );
}

#[tokio::test]
async fn a_restarted_backend_process_replaying_events_does_not_notify_again() {
    let r = rig("notify-replay").await;
    r.fake.emit(incoming("c2", "n1", "first"));
    until_ok("notified", || r.sink.sent().len() == 1).await;
    // The process behind the account fails and comes back; its stream sends the
    // message again, and an edit of it.
    r.fake
        .emit(Event::Connection(ConnectionState::Reconnecting));
    r.fake.emit(Event::Connection(ConnectionState::Connected));
    r.clock.advance(10_000);
    r.fake.emit(incoming("c2", "n1", "first"));
    let mut edited = msg("c2", "n1", "first (edited)", false, 100);
    edited.edited = true;
    r.fake.emit(Event::Message(edited));
    took(&r, "c2", "first (edited)").await;
    r.h.idle().await;
    assert_eq!(r.sink.calls(), 1, "{:?}", r.sink.sent());
    // A really new message still comes through.
    r.fake.emit(incoming("c2", "n2", "second"));
    // Same conversation: the new notice replaces the old one, so look at the text.
    until_ok("second", || r.sink.sent()[0].body == "second").await;
}

#[tokio::test]
async fn own_and_viewed_conversations_stay_quiet() {
    let r = rig("notify-quiet").await;
    // Own message.
    r.fake
        .emit(Event::Message(msg("c2", "o1", "mine", true, 5)));
    took(&r, "c2", "mine").await;
    assert!(r.sink.sent().is_empty());
    // The selected conversation, with the window in use: nothing. Without: a notice.
    r.h.select("corp:p1", "c1");
    r.h.idle().await;
    cmd(&r, NotifyCommand::WindowActive(true));
    r.fake.emit(incoming("c1", "v1", "while you look"));
    took(&r, "c1", "while you look").await;
    assert!(r.sink.sent().is_empty(), "{:?}", r.sink.sent());
    cmd(&r, NotifyCommand::WindowActive(false));
    r.clock.advance(10_000);
    r.fake.emit(incoming("c1", "v2", "while you are away"));
    until_ok("notified", || r.sink.sent().len() == 1).await;
    assert_eq!(r.sink.sent()[0].body, "while you are away");
    // Another conversation is notified although one is open and the window is in use.
    cmd(&r, NotifyCommand::WindowActive(true));
    r.fake.emit(incoming("c2", "x1", "elsewhere"));
    until_ok("second", || r.sink.sent().len() == 2).await;
}

#[tokio::test]
async fn a_muted_conversation_stays_quiet() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        f.convs.lock().unwrap()[1].muted = true;
    }));
    let sink = Arc::new(RecordingSink::default());
    let s = sink.clone();
    let h = start_with("notify-muted", &factory, move |c, _| {
        c.notify_sink = Some(s as Arc<dyn NotificationSink>);
    });
    h.ready(&["p1"]).await;
    let fake = factory.fake("p1");
    fake.emit(incoming("c2", "m1", "shh"));
    fake.emit(incoming("c1", "m2", "not muted"));
    until_ok("one", || sink.sent().len() == 1).await;
    assert_eq!(sink.sent()[0].conversation, "c1");
}

#[tokio::test]
async fn an_area_can_be_switched_off_hidden_or_put_on_a_schedule() {
    let r = rig("notify-area").await;
    // The account sits in an area; All is the default for everything else.
    let area = r.h.core.create_area("Work");
    r.h.send(Command::SetAccountArea("corp:p1".into(), area.clone()));
    // The area hides the content.
    cmd(
        &r,
        NotifyCommand::SetHideContent {
            area: area.clone(),
            on: true,
        },
    );
    r.fake.emit(incoming("c2", "a1", "secret words"));
    until_ok("hidden", || !r.sink.sent().is_empty()).await;
    assert_eq!(r.sink.sent()[0].body, "New message");
    assert_eq!(r.sink.sent()[0].title, "Demo Charlie", "the name stays");
    // The area is off.
    cmd(
        &r,
        NotifyCommand::SetEnabled {
            area: area.clone(),
            on: false,
        },
    );
    r.clock.advance(10_000);
    r.fake.emit(incoming("c2", "a2", "nobody hears"));
    took(&r, "c2", "nobody hears").await;
    assert_eq!(r.sink.sent().len(), 1);
    // On again, with a schedule that covers Monday around noon.
    cmd(
        &r,
        NotifyCommand::SetEnabled {
            area: area.clone(),
            on: true,
        },
    );
    cmd(
        &r,
        NotifyCommand::SetSchedule {
            area: area.clone(),
            rules_json: r#"[{"days":[1],"start":"11:00","end":"13:00"}]"#.into(),
        },
    );
    r.fake.emit(incoming("c2", "a3", "in the quiet hours"));
    took(&r, "c2", "in the quiet hours").await;
    assert_eq!(r.sink.sent().len(), 1);
    // Two hours later the schedule is over.
    r.clock.advance(2 * 3_600_000);
    r.fake.emit(incoming("c2", "a4", "after the quiet hours"));
    until_ok("after", || {
        r.sink.sent()[0].body == "New message" && r.sink.sent().len() == 1
    })
    .await;
    took(&r, "c2", "after the quiet hours").await;
    assert_eq!(
        r.sink.sent().len(),
        1,
        "the same conversation replaces its notification"
    );
    assert_eq!(r.sink.sent()[0].id, "corp:p1|c2");
}

#[tokio::test]
async fn the_global_switch_hides_the_text_and_presence_dnd_and_a_pause_silence() {
    let r = rig("notify-global").await;
    r.h.send(Command::SetNotificationHideContent(true));
    r.fake.emit(incoming("c2", "g1", "private"));
    until_ok("one", || r.sink.sent().len() == 1).await;
    assert_eq!(r.sink.sent()[0].body, "New message");
    r.h.send(Command::SetNotificationHideContent(false));
    // A pause of 30 minutes.
    cmd(&r, NotifyCommand::Pause("30m".into()));
    let until = r.h.core.notify_view().paused_until_ms;
    assert_eq!(until, r.clock.now_ms() + 30 * 60_000);
    r.clock.advance(5_000);
    r.fake.emit(incoming("c1", "g2", "during the pause"));
    took(&r, "c1", "during the pause").await;
    assert_eq!(r.sink.sent().len(), 1);
    // The pause ends by itself; the timer notices.
    r.clock.advance(30 * 60_000);
    r.h.core.notify_tick();
    assert_eq!(r.h.core.notify_view().paused_until_ms, 0);
    r.fake.emit(incoming("c1", "g3", "after the pause"));
    until_ok("after", || r.sink.sent().len() == 2).await;
    // Do not disturb on the account itself.
    r.h.send(Command::SetPresence {
        account: "corp:p1".into(),
        name: Some("dnd".into()),
    });
    until_ok("dnd", || r.h.core.accounts_rows()[0].presence == "dnd").await;
    r.clock.advance(10_000);
    r.fake.emit(incoming("c1", "g4", "do not disturb"));
    took(&r, "c1", "do not disturb").await;
    assert_eq!(r.sink.sent().len(), 2);
    // Pause off, an unknown value is ignored.
    cmd(&r, NotifyCommand::Pause("30m".into()));
    cmd(&r, NotifyCommand::Pause("a week".into()));
    assert_ne!(r.h.core.notify_view().paused_until_ms, 0);
    cmd(&r, NotifyCommand::Pause("off".into()));
    assert_eq!(r.h.core.notify_view().paused_until_ms, 0);
}

#[tokio::test]
async fn a_click_opens_the_conversation_and_asks_for_the_window() {
    let r = rig("notify-click").await;
    let before = r.h.core.notify_view().show_request;
    r.sink.click("corp:p1", "c2");
    until_ok("selected", || r.h.core.snapshot().current_conv_id == "c2").await;
    assert_eq!(r.h.core.snapshot().current_account_id, "corp:p1");
    assert!(r.h.core.notify_view().show_request > before);
    // The tray's Open shows the window and selects nothing else.
    let now = r.h.core.notify_view().show_request;
    cmd(&r, NotifyCommand::Show);
    assert_eq!(r.h.core.notify_view().show_request, now + 1);
    assert_eq!(r.h.core.snapshot().current_conv_id, "c2");
    // The summary has no target: only the window.
    r.sink.click("", "");
    assert_eq!(r.h.core.snapshot().current_conv_id, "c2");
}

#[tokio::test]
async fn reading_a_conversation_takes_its_notification_away() {
    let r = rig("notify-withdraw").await;
    r.fake.emit(incoming("c2", "w1", "look at me"));
    until_ok("shown", || r.sink.sent().len() == 1).await;
    r.h.select("corp:p1", "c2");
    until_ok("withdrawn", || r.sink.withdrawn() == ["corp:p1|c2"]).await;
    assert!(r.sink.sent().is_empty());
    // Nothing on screen for a conversation that never had a notification.
    r.h.select("corp:p1", "c1");
    r.h.idle().await;
    assert_eq!(r.sink.withdrawn().len(), 1);
}

#[tokio::test]
async fn a_flood_collapses_and_the_rest_is_one_summary() {
    let r = rig("notify-flood").await;
    for i in 0..4 {
        r.fake
            .emit(incoming("c2", &format!("f{i}"), &format!("burst {i}")));
    }
    took(&r, "c2", "burst 3").await;
    assert_eq!(
        r.sink.sent().len(),
        1,
        "one per conversation per three seconds"
    );
    assert_eq!(r.sink.sent()[0].body, "burst 0");
    // After the three seconds the newest one replaces it.
    r.clock.advance(3_000);
    r.h.core.notify_tick();
    assert_eq!(r.sink.sent().len(), 1);
    assert_eq!(r.sink.sent()[0].body, "burst 3");
    // Ten conversations in a minute is the limit; more become one summary.
    {
        let mut convs = r.fake.convs.lock().unwrap();
        convs.clear();
        for i in 0..14 {
            convs.push(conv(&format!("x{i}"), &format!("Chat {i}"), Some(i)));
        }
    }
    for i in 0..14 {
        r.fake
            .emit(incoming(&format!("x{i}"), &format!("y{i}"), "hi"));
    }
    until_ok("all taken", || r.h.core.conversation_rows().len() >= 2).await;
    r.h.idle().await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    r.clock.advance(61_000);
    r.h.core.notify_tick();
    let summary: Vec<_> = r
        .sink
        .sent()
        .into_iter()
        .filter(|n| n.id == "summary")
        .collect();
    assert_eq!(summary.len(), 1, "{:?}", r.sink.sent());
    assert!(
        summary[0].body.contains(char::is_numeric),
        "{}",
        summary[0].body
    );
    assert_eq!(
        (
            summary[0].account.as_str(),
            summary[0].conversation.as_str()
        ),
        ("", "")
    );
}

#[tokio::test]
async fn the_unread_total_goes_to_the_sink_and_the_view() {
    let r = rig("notify-badge").await;
    r.fake.emit(incoming("c2", "u1", "one"));
    until_ok("badge", || r.sink.badge() == Some(1)).await;
    assert_eq!(r.h.core.notify_view().unread, 1);
    r.h.select("corp:p1", "c2");
    until_ok("read", || r.sink.badge() == Some(0)).await;
    assert_eq!(r.h.core.notify_view().unread, 0);
}

#[tokio::test]
async fn the_tray_follows_the_unread_number_and_the_pause() {
    let r = rig("notify-tray").await;
    let last = || r.tray.states().last().cloned().unwrap_or_default();
    r.fake.emit(incoming("c2", "t1", "x"));
    until_ok("unread", || last().unread == 1).await;
    let s = last();
    assert!(!s.paused);
    assert_eq!(s.labels.open, "Open Whinchat");
    assert_eq!(s.labels.quit, "Quit");
    assert_eq!(s.labels.tooltip, "Whinchat, 1 unread");
    r.h.select("corp:p1", "c2");
    until_ok("read", || last().unread == 0).await;
    assert_eq!(last().labels.tooltip, "Whinchat");
    // The pause shows in the menu, and ends there too.
    cmd(&r, NotifyCommand::Pause("1h".into()));
    until_ok("paused", || last().paused).await;
    r.tray.emit(TrayEvent::Pause("off"));
    until_ok("resumed", || !last().paused).await;
    // The same state is not told twice.
    let n = r.tray.states().len();
    r.h.core.notify_tick();
    assert_eq!(r.tray.states().len(), n);
}

#[tokio::test]
async fn the_tray_menu_opens_the_window_pauses_and_quits() {
    let r = rig("notify-tray-menu").await;
    let v = r.h.core.notify_view();
    r.tray.emit(TrayEvent::Open);
    until_ok("show", || {
        r.h.core.notify_view().show_request == v.show_request + 1
    })
    .await;
    r.tray.emit(TrayEvent::Pause("30m"));
    until_ok("paused", || r.h.core.notify_view().paused_until_ms > 0).await;
    r.tray.emit(TrayEvent::Quit);
    until_ok("quit", || {
        r.h.core.notify_view().quit_request == v.quit_request + 1
    })
    .await;
}

/// A hidden window with no tray to get it back would be unreachable: closing leaves the
/// program running only while a host really shows the icon.
#[tokio::test]
async fn closing_keeps_the_program_only_while_a_tray_host_shows_the_icon() {
    let r = rig("notify-tray-keep").await;
    let keep = || r.h.core.notify_view().keep_in_tray;
    // Not chosen, and no tray: closing quits.
    assert!(!keep() && !r.h.core.notify_view().tray_available);
    cmd(&r, NotifyCommand::SetCloseToTray(true));
    until_ok("chosen", || r.h.core.notify_view().close_to_tray).await;
    assert!(!keep(), "chosen, but nothing shows the icon");
    // A host shows it.
    r.tray.emit(TrayEvent::Available(true));
    until_ok("kept", keep).await;
    // The host goes (the panel restarts): closing quits again.
    r.tray.emit(TrayEvent::Available(false));
    until_ok("quits", || !keep()).await;
    // A host and no choice: also quits.
    r.tray.emit(TrayEvent::Available(true));
    until_ok("kept again", keep).await;
    cmd(&r, NotifyCommand::SetCloseToTray(false));
    until_ok("not chosen", || !keep()).await;
    assert!(r.h.core.notify_view().tray_available);
}

#[tokio::test]
async fn settings_are_saved_forgotten_with_their_area_and_read_back() {
    let r = rig("notify-save").await;
    let area = r.h.core.create_area("Home");
    cmd(
        &r,
        NotifyCommand::SetEnabled {
            area: area.clone(),
            on: false,
        },
    );
    cmd(&r, NotifyCommand::SetCloseToTray(true));
    cmd(
        &r,
        NotifyCommand::SetSchedule {
            area: String::new(),
            rules_json: r#"[{"days":[6,7],"start":"22:00","end":"09:00"}]"#.into(),
        },
    );
    let path = r.h.dir.join("gui.json");
    // Every change is its own write; the last one has all of them.
    until_ok("saved", || {
        let n = &read_json(&path)["notifications"];
        n["closeToTray"] == true
            && n["areas"][0]["enabled"] == false
            && n["all"]["schedule"][0]["start"] == "22:00"
    })
    .await;
    let j = read_json(&path);
    assert_eq!(j["notifications"]["version"], 1);
    assert_eq!(j["notifications"]["areas"][0]["id"], area.as_str());
    assert_eq!(j["notifications"]["all"]["schedule"][0]["start"], "22:00");
    assert!(r.h.core.notify_view().close_to_tray);
    // A later run reads them.
    let again = start_in(r.h.dir.clone(), &FakeFactory::new(&[]), |_, _| {});
    let v: serde_json::Value = serde_json::from_str(&again.core.notify_view().prefs_json).unwrap();
    assert_eq!(NotifyPrefs::from_value(&v).areas.len(), 1);
    // The area goes, and so do its settings.
    r.h.send(Command::DeleteArea(area));
    until_ok("forgotten", || {
        read_json(&path)["notifications"]["areas"]
            .as_array()
            .is_some_and(Vec::is_empty)
    })
    .await;
}

#[tokio::test]
async fn the_demo_sink_lists_what_it_recorded() {
    let r = rig("notify-recorded").await;
    assert_eq!(r.h.core.notify_view().recorded_json, "[]");
    r.fake.emit(incoming("c2", "d1", "for the list"));
    until_ok("listed", || {
        r.h.core
            .notify_view()
            .recorded_json
            .contains("for the list")
    })
    .await;
}
