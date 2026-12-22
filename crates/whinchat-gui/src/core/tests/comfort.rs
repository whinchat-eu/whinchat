//! Mute for a time, mark as unread and the emoji used last, through the hub with a fake
//! backend: the test clock ends the mutes, the notification decision and the unread counters
//! follow them, the alarm still breaks through, the service is told only where it can take it,
//! and everything survives a restart and goes with "delete all local data".

use super::notify::TestClock;
use super::*;
use crate::core::cache::MemoryKeyStore;
use crate::core::notify::{Clock, NotificationSink, RecordingSink};
use crate::core::{ComfortCommand, FocusCommand};

const HOUR: i64 = 3_600_000;

struct Rig {
    h: Harness,
    factory: Arc<FakeFactory>,
    sink: Arc<RecordingSink>,
    clock: Arc<TestClock>,
}

/// One account; `service` gives it the capabilities the services that can hold a mute or the
/// mark have.
async fn rig(name: &str, service: bool) -> Rig {
    let factory = FakeFactory::new(&["p1"]);
    if service {
        *factory.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
            *f.caps.lock().unwrap() = Capabilities {
                mute_chats: true,
                mark_unread: true,
                ..all_caps()
            };
        }));
    }
    let sink = Arc::new(RecordingSink::default());
    let clock = TestClock::new();
    let (s, c) = (sink.clone(), clock.clone());
    let h = start_with(name, &factory, move |config, _| {
        config.notify_sink = Some(s as Arc<dyn NotificationSink>);
        config.clock = Some(c as Arc<dyn Clock>);
        config.key_store = Some(Arc::new(MemoryKeyStore::default()));
    });
    h.ready(&["p1"]).await;
    Rig {
        h,
        factory,
        sink,
        clock,
    }
}

fn comfort(r: &Rig, c: ComfortCommand) {
    r.h.send(Command::Comfort(c));
}

fn mute(r: &Rig, conv: &str, how: &str) {
    comfort(
        r,
        ComfortCommand::Mute {
            account: "corp:p1".into(),
            conversation: conv.into(),
            how: how.into(),
        },
    );
}

fn mark(r: &Rig, conv: &str, unread: bool) {
    comfort(
        r,
        ComfortCommand::MarkUnread {
            account: "corp:p1".into(),
            conversation: conv.into(),
            unread,
        },
    );
}

fn row(r: &Rig, conv: &str) -> crate::core::rows::ConvRow {
    r.h.core
        .conversation_rows()
        .into_iter()
        .find(|c| c.conv_id == conv)
        .unwrap()
}

fn incoming(conv: &str, id: &str, text: &str) -> Event {
    Event::Message(msg(conv, id, text, false, 100))
}

async fn took(r: &Rig, conv: &str, text: &str) {
    until_ok("event taken", || row(r, conv).preview == text).await;
}

/// Whether the stored mute of the conversation is noted as held by the service.
fn on_service(r: &Rig, conv: &str) -> bool {
    read_json(&r.h.dir.join("gui.json"))["comfort"]["mutes"]
        .as_array()
        .is_some_and(|a| {
            a.iter()
                .any(|m| m["key"] == format!("corp:p1|{conv}") && m["onService"] == true)
        })
}

fn calls(r: &Rig) -> Vec<String> {
    r.factory.fake("p1").calls()
}

fn comfort_calls(r: &Rig) -> Vec<String> {
    calls(r)
        .into_iter()
        .filter(|c| c.starts_with("set_muted") || c.starts_with("mark_unread"))
        .collect()
}

#[tokio::test]
async fn a_muted_conversation_is_quiet_until_the_time_is_over() {
    let r = rig("comfort-expiry", false).await;
    mute(&r, "c2", "1h");
    until_ok("muted", || row(&r, "c2").muted).await;
    r.factory
        .fake("p1")
        .emit(incoming("c2", "a1", "while muted"));
    took(&r, "c2", "while muted").await;
    assert!(r.sink.sent().is_empty(), "{:?}", r.sink.sent());
    assert_eq!(row(&r, "c2").unread, 1, "it is counted, quietly");
    // Not yet over: the tick changes nothing.
    r.clock.advance(HOUR - 1_000);
    r.h.core.comfort_tick();
    assert!(row(&r, "c2").muted);
    // Over: the mute is gone, and the next message makes a notice.
    r.clock.advance(2_000);
    r.h.core.comfort_tick();
    until_ok("unmuted", || !row(&r, "c2").muted).await;
    r.factory
        .fake("p1")
        .emit(incoming("c2", "a2", "after the mute"));
    until_ok("notified", || !r.sink.sent().is_empty()).await;
    assert_eq!(r.sink.sent()[0].body, "after the mute");
    assert!(
        r.h.core.comfort_view().mutes_json == "[]",
        "{}",
        r.h.core.comfort_view().mutes_json
    );
}

#[tokio::test]
async fn a_mute_without_an_end_stays_and_unmute_lifts_it() {
    let r = rig("comfort-forever", false).await;
    mute(&r, "c2", "forever");
    until_ok("muted", || row(&r, "c2").muted).await;
    r.clock.advance(400 * 24 * HOUR);
    r.h.core.comfort_tick();
    r.h.idle().await;
    assert!(row(&r, "c2").muted, "no end: no expiry");
    mute(&r, "c2", "off");
    until_ok("unmuted", || !row(&r, "c2").muted).await;
    // A bad name changes nothing.
    mute(&r, "c2", "for a fortnight");
    r.h.idle().await;
    assert!(!row(&r, "c2").muted);
}

#[tokio::test]
async fn muted_conversations_do_not_count_in_the_account_total() {
    let r = rig("comfort-counts", false).await;
    mute(&r, "c2", "forever");
    until_ok("muted", || row(&r, "c2").muted).await;
    r.factory.fake("p1").emit(incoming("c2", "a1", "quiet"));
    r.factory.fake("p1").emit(incoming("c1", "a2", "loud"));
    took(&r, "c1", "loud").await;
    took(&r, "c2", "quiet").await;
    assert_eq!(r.h.core.accounts_rows()[0].unread, 1);
    mute(&r, "c2", "off");
    until_ok("counted", || r.h.core.accounts_rows()[0].unread == 2).await;
}

#[tokio::test]
async fn the_alarm_breaks_through_a_mute_the_way_it_does_for_the_service_mute() {
    let r = rig("comfort-alarm", false).await;
    r.h.send(Command::Focus(FocusCommand::SetAlarmEnabled(true)));
    r.h.send(Command::Focus(FocusCommand::AddKeyword {
        text: "Urgent".into(),
        whole_word: true,
    }));
    mute(&r, "c2", "forever");
    until_ok("muted", || row(&r, "c2").muted).await;
    r.factory.fake("p1").emit(incoming("c2", "a1", "lunch?"));
    took(&r, "c2", "lunch?").await;
    assert!(r.sink.sent().is_empty());
    r.clock.advance(10_000);
    r.factory
        .fake("p1")
        .emit(incoming("c2", "a2", "this is URGENT"));
    until_ok("alarm", || !r.sink.sent().is_empty()).await;
    assert!(r.sink.sent()[0].title.starts_with("Alarm: "));
}

#[tokio::test]
async fn marked_as_unread_stays_until_the_conversation_is_opened() {
    let r = rig("comfort-unread", false).await;
    mark(&r, "c2", true);
    until_ok("marked", || row(&r, "c2").marked_unread).await;
    assert_eq!(row(&r, "c2").unread, 0);
    assert_eq!(r.h.core.accounts_rows()[0].unread, 1, "counts as one");
    // Another conversation being opened does not clear it.
    r.h.select("corp:p1", "c1");
    r.h.idle().await;
    assert!(row(&r, "c2").marked_unread);
    r.h.select("corp:p1", "c2");
    until_ok("read", || !row(&r, "c2").marked_unread).await;
    assert_eq!(r.h.core.accounts_rows()[0].unread, 0);
    // "Mark as read" clears a real count too.
    r.h.select("corp:p1", "c1");
    r.factory.fake("p1").emit(incoming("c2", "a1", "one more"));
    took(&r, "c2", "one more").await;
    assert_eq!(row(&r, "c2").unread, 1);
    mark(&r, "c2", false);
    until_ok("read", || row(&r, "c2").unread == 0).await;
}

#[tokio::test]
async fn a_service_without_the_capabilities_is_not_asked() {
    let r = rig("comfort-local", false).await;
    mute(&r, "c2", "8h");
    mark(&r, "c1", true);
    until_ok("local", || {
        row(&r, "c2").muted && row(&r, "c1").marked_unread
    })
    .await;
    r.h.idle().await;
    assert!(comfort_calls(&r).is_empty(), "{:?}", comfort_calls(&r));
}

#[tokio::test]
async fn a_service_that_can_hold_them_is_told_and_the_end_of_a_timed_mute_is_told_too() {
    let r = rig("comfort-service", true).await;
    mute(&r, "c2", "1h");
    until_ok("told", || {
        comfort_calls(&r)
            .iter()
            .any(|c| c.starts_with("set_muted c2 Until("))
    })
    .await;
    // The mute is noted as being on the service once it took it.
    until_ok("noted", || on_service(&r, "c2")).await;
    mark(&r, "c1", true);
    until_ok("mark told", || {
        comfort_calls(&r).contains(&"mark_unread c1 true".to_string())
    })
    .await;
    r.clock.advance(HOUR + 1_000);
    r.h.core.comfort_tick();
    until_ok("end told", || {
        comfort_calls(&r).contains(&"set_muted c2 Off".to_string())
    })
    .await;
    // Opening the marked conversation tells the service it is read.
    r.h.select("corp:p1", "c1");
    until_ok("read told", || {
        comfort_calls(&r).contains(&"mark_unread c1 false".to_string())
    })
    .await;
}

#[tokio::test]
async fn clearing_all_mutes_takes_back_only_what_the_service_holds() {
    let r = rig("comfort-clear", true).await;
    mute(&r, "c1", "forever");
    until_ok("noted", || on_service(&r, "c1")).await;
    mute(&r, "c2", "forever");
    until_ok("both", || row(&r, "c1").muted && row(&r, "c2").muted).await;
    comfort(&r, ComfortCommand::ClearMutes);
    until_ok("clear", || !row(&r, "c1").muted && !row(&r, "c2").muted).await;
    assert_eq!(r.h.core.comfort_view().mutes_json, "[]");
    until_ok("off told", || {
        comfort_calls(&r).contains(&"set_muted c1 Off".to_string())
    })
    .await;
}

#[tokio::test]
async fn the_emoji_used_last_come_first_and_at_most_24() {
    let r = rig("comfort-emoji", false).await;
    for e in ["\u{1F355}", "☕", "\u{1F355}"] {
        comfort(&r, ComfortCommand::EmojiUsed(e.into()));
    }
    until_ok("two", || {
        r.h.core.comfort_view().recent_emoji_json == "[\"\u{1F355}\",\"☕\"]"
    })
    .await;
    for i in 0..40u32 {
        let e = char::from_u32(0x1F600 + i).unwrap().to_string();
        comfort(&r, ComfortCommand::EmojiUsed(e));
    }
    until_ok("capped", || {
        let v: Vec<String> =
            serde_json::from_str(&r.h.core.comfort_view().recent_emoji_json).unwrap_or_default();
        v.len() == 24 && v[0] == "\u{1F627}"
    })
    .await;
    // Nonsense is not kept.
    comfort(&r, ComfortCommand::EmojiUsed("x".repeat(500)));
    comfort(&r, ComfortCommand::EmojiUsed(String::new()));
    r.h.idle().await;
    assert!(!r.h.core.comfort_view().recent_emoji_json.contains("xxx"));
}

#[tokio::test]
async fn mutes_marks_and_emoji_survive_a_restart_and_delete_all_removes_them() {
    let r = rig("comfort-restart", false).await;
    mute(&r, "c2", "forever");
    mark(&r, "c1", true);
    comfort(&r, ComfortCommand::EmojiUsed("☕".into()));
    until_ok("stored", || {
        let d = read_json(&r.h.dir.join("gui.json"));
        d["comfort"]["recentEmoji"][0] == "☕"
            && d["comfort"]["markedUnread"][0] == "corp:p1|c1"
            && d["comfort"]["mutes"][0]["key"] == "corp:p1|c2"
    })
    .await;
    r.h.idle().await;
    // The second core gets a copy of the folder: a write the first core still has queued would
    // otherwise land after the wipe (its guard only knows its own wipes).
    r.h.core.shutdown();
    let copy = temp_dir("comfort-restart-copy");
    for entry in std::fs::read_dir(&*r.h.dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            std::fs::copy(entry.path(), copy.join(entry.file_name())).unwrap();
        }
    }
    let again = start_in(copy, &FakeFactory::new(&["p1"]), |config, _| {
        config.key_store = Some(Arc::new(MemoryKeyStore::default()));
    });
    again.ready(&["p1"]).await;
    let find = |conv: &str| {
        again
            .core
            .conversation_rows()
            .into_iter()
            .find(|c| c.conv_id == conv)
            .unwrap()
    };
    until_ok("back", || find("c2").muted && find("c1").marked_unread).await;
    assert!(again.core.comfort_view().recent_emoji_json.contains('☕'));
    // The file holds no message text, only conversation keys and times.
    let raw = std::fs::read_to_string(again.dir.join("gui.json")).unwrap();
    assert!(raw.contains("corp:p1|c2"));
    again.send(Command::DeleteAllLocalData);
    // The state is reset after the file is removed: wait for all of it.
    until_ok("wiped", || {
        let v = again.core.comfort_view();
        !again.core.snapshot().signed_in
            && !again.dir.join("gui.json").exists()
            && v.recent_emoji_json == "[]"
            && v.mutes_json == "[]"
    })
    .await;
}

#[tokio::test]
async fn a_mute_the_service_could_not_take_back_is_tried_again_until_it_did() {
    let r = rig("comfort-retry", true).await;
    mute(&r, "c2", "1h");
    until_ok("noted", || on_service(&r, "c2")).await;
    // The service cannot be reached when the mute ends.
    *r.factory.fake("p1").muted_error.lock().unwrap() = Some(ErrorKind::Network);
    r.clock.advance(HOUR + 1_000);
    r.h.core.comfort_tick();
    until_ok("tried", || {
        comfort_calls(&r).contains(&"set_muted c2 Off".to_string())
    })
    .await;
    // Not muted here any more, but the note stays: the service still holds the mute.
    until_ok("not muted", || !row(&r, "c2").muted).await;
    r.h.idle().await;
    assert!(on_service(&r, "c2"), "the entry is kept for the next try");
    // The service is back: the next tick takes it back for good.
    *r.factory.fake("p1").muted_error.lock().unwrap() = None;
    let before = comfort_calls(&r).len();
    r.h.core.comfort_tick();
    until_ok("told again", || comfort_calls(&r).len() > before).await;
    until_ok("gone", || {
        read_json(&r.h.dir.join("gui.json"))["comfort"]["mutes"]
            .as_array()
            .is_none_or(Vec::is_empty)
    })
    .await;
    // Nothing more is sent.
    let after = comfort_calls(&r).len();
    r.h.core.comfort_tick();
    r.h.idle().await;
    assert_eq!(comfort_calls(&r).len(), after);
}

#[tokio::test]
async fn a_mute_that_ended_while_the_app_was_closed_is_taken_back_after_the_next_start() {
    let r = rig("comfort-offline", true).await;
    mute(&r, "c2", "1h");
    until_ok("noted", || on_service(&r, "c2")).await;
    r.h.idle().await;
    // The next start, long after the end; the service does not answer at first.
    let dir = r.h.dir.clone();
    r.h.core.shutdown();
    drop(r);
    let again = FakeFactory::new(&["p1"]);
    *again.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        *f.caps.lock().unwrap() = Capabilities {
            mute_chats: true,
            ..all_caps()
        };
        *f.muted_error.lock().unwrap() = Some(ErrorKind::Network);
    }));
    let clock = TestClock::new();
    clock.advance(2 * HOUR);
    let c = clock.clone();
    let h = start_in(dir.clone(), &again, move |config, _| {
        config.clock = Some(c as Arc<dyn Clock>);
        config.key_store = Some(Arc::new(MemoryKeyStore::default()));
    });
    h.ready(&["p1"]).await;
    let f = again.fake("p1");
    h.core.comfort_tick();
    until_ok("tried", || {
        f.calls().contains(&"set_muted c2 Off".to_string())
    })
    .await;
    h.idle().await;
    let raw = read_json(&dir.join("gui.json"));
    assert_eq!(raw["comfort"]["mutes"][0]["onService"], true, "{raw}");
    // The service answers: the next tick takes the mute back for good.
    *f.muted_error.lock().unwrap() = None;
    until_ok("gone", || {
        h.core.comfort_tick();
        read_json(&dir.join("gui.json"))["comfort"]["mutes"]
            .as_array()
            .is_none_or(Vec::is_empty)
    })
    .await;
}
