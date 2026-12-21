//! Contacts, focus profiles and alarm mode through the hub with fake backends: the status of a
//! profile goes out and comes back, privacy-off accounts are skipped, the timer ends a profile,
//! the alarm breaks through exactly what it should, contacts are stored encrypted and wiped.

use super::notify::TestClock;
use super::*;
use crate::core::cache::MemoryKeyStore;
use crate::core::notify::{Clock, NotificationSink, RecordingSink};
use crate::core::{FocusCommand, NotifyCommand};

struct Rig {
    h: Harness,
    factory: Arc<FakeFactory>,
    sink: Arc<RecordingSink>,
    clock: Arc<TestClock>,
}

async fn rig(name: &str, profiles: &[&str]) -> Rig {
    let factory = FakeFactory::new(profiles);
    let sink = Arc::new(RecordingSink::default());
    let clock = TestClock::new();
    let (s, c) = (sink.clone(), clock.clone());
    let keys = Arc::new(MemoryKeyStore::default());
    let h = start_with(name, &factory, move |config, dir| {
        config.notify_sink = Some(s as Arc<dyn NotificationSink>);
        config.clock = Some(c as Arc<dyn Clock>);
        config.key_store = Some(keys);
        config.paths.contacts = Some(dir.join("contacts.bin"));
    });
    h.ready(profiles).await;
    Rig {
        h,
        factory,
        sink,
        clock,
    }
}

fn focus(r: &Rig, c: FocusCommand) {
    r.h.send(Command::Focus(c));
}

/// Saves a new profile (the core makes the id) and returns the id.
async fn make(r: &Rig, name: &str, presence: &str, policy: &str, extra: &str) -> String {
    focus(
        r,
        FocusCommand::Save(format!(
            r#"{{"id":"","name":"{name}","presence":"{presence}","policy":"{policy}"{extra}}}"#
        )),
    );
    let find = || {
        let v: serde_json::Value =
            serde_json::from_str(&r.h.core.focus_view().profiles_json).unwrap_or_default();
        v.as_array()
            .and_then(|a| a.iter().find(|p| p["name"] == name))
            .and_then(|p| p["id"].as_str().map(str::to_string))
    };
    until_ok("profile saved", || find().is_some()).await;
    find().unwrap()
}

fn start(r: &Rig, id: &str) {
    focus(
        r,
        FocusCommand::Start {
            id: id.into(),
            minutes: 0,
        },
    );
}

fn calls(r: &Rig, p: &str) -> Vec<String> {
    r.factory
        .fake(p)
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("set_presence"))
        .collect()
}

fn active_id(r: &Rig) -> String {
    r.h.core.focus_view().active_id
}

async fn took(r: &Rig, conv: &str, text: &str) {
    until_ok("event taken", || {
        r.h.core
            .conversation_rows()
            .iter()
            .any(|x| x.conv_id == conv && x.preview == text)
    })
    .await;
}

fn incoming(conv: &str, id: &str, text: &str) -> Event {
    Event::Message(msg(conv, id, text, false, 100))
}

#[tokio::test]
async fn a_profile_sets_the_status_and_ending_it_puts_back_what_was_there() {
    let r = rig("focus-presence", &["p1", "p2"]).await;
    // p1 was set by hand to "away"; p2 is left to the service.
    r.h.send(Command::SetPresence {
        account: "corp:p1".into(),
        name: Some("away".into()),
    });
    until_ok("away", || r.h.core.accounts_rows()[0].presence == "away").await;
    let w = make(&r, "Work", "dnd", "alarm", "").await;
    start(&r, &w);
    until_ok("on", || active_id(&r) == w).await;
    until_ok("both set", || {
        r.h.core.accounts_rows().iter().all(|a| a.presence == "dnd")
    })
    .await;
    assert!(calls(&r, "p1").contains(&"set_presence Some(DoNotDisturb)".to_string()));
    focus(&r, FocusCommand::End);
    until_ok("ended", || active_id(&r).is_empty()).await;
    until_ok("p1 back", || r.h.core.accounts_rows()[0].presence == "away").await;
    // p2 had no status of the person's own: the service decides again.
    until_ok("p2 auto", || {
        calls(&r, "p2").last().map(String::as_str) == Some("set_presence None")
    })
    .await;
    assert_eq!(
        calls(&r, "p1").last().map(String::as_str),
        Some("set_presence Some(Away)")
    );
}

#[tokio::test]
async fn an_account_with_the_status_switched_off_is_skipped_with_a_reason() {
    let r = rig("focus-privacy", &["p1", "p2"]).await;
    r.h.send(Command::LoadDataSheet("corp:p2".into()));
    r.h.send(Command::SetFeatureEnabled {
        account: "corp:p2".into(),
        feature: whinchat_protocol::privacy::feature::PRESENCE.into(),
        enabled: false,
    });
    until_ok("feature off", || {
        r.factory
            .fake("p2")
            .privacy
            .lock()
            .unwrap()
            .last()
            .is_some_and(|p| {
                p.disabled_features
                    .contains(whinchat_protocol::privacy::feature::PRESENCE)
            })
    })
    .await;
    let w = make(&r, "Work", "busy", "all", "").await;
    start(&r, &w);
    until_ok("on", || active_id(&r) == w).await;
    until_ok("p1 set", || !calls(&r, "p1").is_empty()).await;
    r.h.idle().await;
    assert!(calls(&r, "p2").is_empty(), "{:?}", calls(&r, "p2"));
    let view = r.h.core.focus_view();
    assert!(
        view.active_json.contains("skipped-privacy"),
        "{}",
        view.active_json
    );
    focus(&r, FocusCommand::End);
    until_ok("ended", || active_id(&r).is_empty()).await;
    r.h.idle().await;
    assert!(
        calls(&r, "p2").is_empty(),
        "nothing was changed there, so nothing is put back"
    );
}

#[tokio::test]
async fn the_timer_ends_a_profile_and_a_profile_never_starts_by_itself_without_a_schedule() {
    let r = rig("focus-timer", &["p1"]).await;
    let w = make(&r, "Work", "dnd", "all", r#","autoEndMinutes":30"#).await;
    let n = make(&r, "Night", "busy", "all", "").await;
    r.h.core.focus_tick();
    assert!(active_id(&r).is_empty(), "no schedule: manual start only");
    start(&r, &w);
    until_ok("on", || active_id(&r) == w).await;
    assert!(r.h.core.focus_view().end_ms > 0);
    r.clock.advance(29 * 60_000);
    r.h.core.focus_tick();
    assert_eq!(active_id(&r), w);
    r.clock.advance(2 * 60_000);
    r.h.core.focus_tick();
    until_ok("ended by the timer", || active_id(&r).is_empty()).await;
    // Starting another one while one is on switches without a stop in between.
    start(&r, &w);
    until_ok("on again", || active_id(&r) == w).await;
    start(&r, &n);
    until_ok("switched", || active_id(&r) == n).await;
}

#[tokio::test]
async fn a_scheduled_profile_starts_and_ends_with_the_clock() {
    let r = rig("focus-schedule", &["p1"]).await;
    // The test clock starts Monday 12:00 UTC.
    let s = make(
        &r,
        "Afternoon",
        "dnd",
        "all",
        r#","schedule":[{"days":[1],"start":"13:00","end":"14:00"}]"#,
    )
    .await;
    r.h.core.focus_tick();
    assert!(active_id(&r).is_empty());
    r.clock.advance(90 * 60_000);
    r.h.core.focus_tick();
    until_ok("started by the schedule", || active_id(&r) == s).await;
    r.clock.advance(60 * 60_000);
    r.h.core.focus_tick();
    until_ok("ended by the schedule", || active_id(&r).is_empty()).await;
}

#[tokio::test]
async fn an_alarm_keyword_matches_the_text_not_the_source_syntax() {
    let r = rig("focus-alarm-plain", &["p1"]).await;
    focus(&r, FocusCommand::SetAlarmEnabled(true));
    for text in ["server_down", "[URGENT]", "please confirm"] {
        focus(
            &r,
            FocusCommand::AddKeyword {
                text: text.into(),
                whole_word: false,
            },
        );
    }
    r.h.send(Command::Notify(NotifyCommand::Pause("1h".into())));
    r.h.idle().await;
    let fake = r.factory.fake("p1");
    for (i, text) in [
        r"**server\_down** in prod",
        r"\[URGENT\] call me",
        "please **confirm** it",
    ]
    .into_iter()
    .enumerate()
    {
        r.clock.advance(60_000);
        let before = r.sink.calls();
        fake.emit(incoming("c2", &format!("k{i}"), text));
        until_ok(&format!("alarm for {text}"), || r.sink.calls() > before).await;
        assert!(r.sink.sent()[0].title.starts_with("Alarm: "), "{text}");
    }
}

#[tokio::test]
async fn the_alarm_breaks_through_a_pause_and_a_focus_profile_but_not_policy_none() {
    let r = rig("focus-alarm", &["p1"]).await;
    focus(&r, FocusCommand::SetAlarmEnabled(true));
    focus(
        &r,
        FocusCommand::AddKeyword {
            text: "Urgent".into(),
            whole_word: true,
        },
    );
    r.h.send(Command::Notify(NotifyCommand::Pause("1h".into())));
    r.h.idle().await;
    // Paused: an ordinary message is silent, the keyword is not.
    r.factory.fake("p1").emit(incoming("c2", "a1", "lunch?"));
    took(&r, "c2", "lunch?").await;
    assert!(r.sink.sent().is_empty(), "{:?}", r.sink.sent());
    r.factory
        .fake("p1")
        .emit(incoming("c2", "a2", "this is URGENT, call me"));
    until_ok("alarm", || !r.sink.sent().is_empty()).await;
    let n = r.sink.sent()[0].clone();
    assert!(n.title.starts_with("Alarm: "), "{}", n.title);
    assert!(n.urgent);
    // "urgently" does not hold the whole word.
    let before = r.sink.calls();
    r.factory
        .fake("p1")
        .emit(incoming("c2", "a3", "urgently needed"));
    took(&r, "c2", "urgently needed").await;
    assert_eq!(r.sink.calls(), before);
    // A focus profile that lets only the alarm through, and one that lets nothing through.
    r.h.send(Command::Notify(NotifyCommand::Pause("off".into())));
    let a = make(&r, "OnlyAlarm", "", "alarm", "").await;
    let z = make(&r, "Silence", "", "none", "").await;
    start(&r, &a);
    until_ok("on", || active_id(&r) == a).await;
    let before = r.sink.calls();
    r.factory.fake("p1").emit(incoming("c1", "b1", "plain"));
    took(&r, "c1", "plain").await;
    assert_eq!(r.sink.calls(), before, "only the alarm breaks through");
    r.factory
        .fake("p1")
        .emit(incoming("c1", "b2", "urgent: now"));
    until_ok("alarm in focus", || r.sink.calls() > before).await;
    start(&r, &z);
    until_ok("none", || active_id(&r) == z).await;
    let before = r.sink.calls();
    r.factory
        .fake("p1")
        .emit(incoming("c1", "b3", "urgent: again"));
    took(&r, "c1", "urgent: again").await;
    r.h.idle().await;
    assert_eq!(r.sink.calls(), before, "policy none blocks the alarm too");
}

#[tokio::test]
async fn the_alarm_is_off_until_switched_on_and_keeps_hidden_content_hidden() {
    let r = rig("focus-alarm-off", &["p1"]).await;
    focus(
        &r,
        FocusCommand::AddKeyword {
            text: "urgent".into(),
            whole_word: false,
        },
    );
    r.h.send(Command::Notify(NotifyCommand::Pause("1h".into())));
    r.h.idle().await;
    r.factory
        .fake("p1")
        .emit(incoming("c2", "a1", "urgent: first"));
    took(&r, "c2", "urgent: first").await;
    assert!(r.sink.sent().is_empty(), "the master switch is off");
    focus(&r, FocusCommand::SetAlarmEnabled(true));
    r.h.send(Command::SetNotificationHideContent(true));
    r.h.idle().await;
    r.factory
        .fake("p1")
        .emit(incoming("c2", "a2", "urgent: secret words"));
    until_ok("alarm", || !r.sink.sent().is_empty()).await;
    let n = r.sink.sent()[0].clone();
    assert!(
        !n.body.contains("secret") && !n.title.contains("secret"),
        "{n:?}"
    );
    // The test alarm looks the same and also works while paused.
    let before = r.sink.calls();
    focus(&r, FocusCommand::TestAlarm);
    until_ok("test alarm", || r.sink.calls() > before).await;
}

#[tokio::test]
async fn contacts_are_listed_suggested_and_only_merged_by_a_command() {
    let r = rig("contacts-merge", &["p1", "p2"]).await;
    // Both accounts have a direct chat with "Demo Charlie".
    until_ok("seeds", || {
        let v: serde_json::Value =
            serde_json::from_str(&r.h.core.contacts_view().json).unwrap_or_default();
        v["entries"].as_array().is_some_and(|e| e.len() >= 4)
    })
    .await;
    let view: serde_json::Value = serde_json::from_str(&r.h.core.contacts_view().json).unwrap();
    let suggestions = view["suggestions"].as_array().unwrap();
    assert!(
        suggestions.iter().any(|s| s["why"] == "same-name"),
        "{view}"
    );
    assert!(
        view["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["merged"] == false),
        "a suggestion never merges"
    );
    let pair = suggestions
        .iter()
        .find(|s| s["why"] == "same-name")
        .unwrap()
        .clone();
    let (a, b) = (pair["a"].as_str().unwrap(), pair["b"].as_str().unwrap());
    r.h.send(Command::Contacts(crate::core::ContactsCommand::Merge {
        a: a.into(),
        b: b.into(),
    }));
    until_ok("merged", || {
        r.h.core.contacts_view().json.contains("\"merged\":true")
    })
    .await;
    let view: serde_json::Value = serde_json::from_str(&r.h.core.contacts_view().json).unwrap();
    let merged = view["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["merged"] == true)
        .unwrap()
        .clone();
    assert_eq!(merged["idents"].as_array().unwrap().len(), 2);
    assert_eq!(merged["saved"], true);
    // Unmerge gives both back.
    r.h.send(Command::Contacts(crate::core::ContactsCommand::Unmerge {
        id: merged["id"].as_str().unwrap().into(),
        part: 0,
    }));
    until_ok("unmerged", || {
        !r.h.core.contacts_view().json.contains("\"merged\":true")
    })
    .await;
    // The book is on disk, and it is not readable text.
    r.h.core.shutdown();
    let bytes = std::fs::read(r.h.dir.join("contacts.bin")).unwrap();
    assert!(bytes.starts_with(b"WCCONTA1"));
    assert!(!String::from_utf8_lossy(&bytes).contains("Demo Charlie"));
}

#[tokio::test]
async fn the_contact_of_a_writer_is_found_and_delete_all_wipes_the_book() {
    let r = rig("contacts-wipe", &["p1"]).await;
    until_ok("seeds", || {
        r.h.core.contacts_find("Charlie").contains("Demo Charlie")
    })
    .await;
    let card = r.h.core.contacts_card("corp:p1", "demo charlie", "");
    assert!(card.contains("Demo Charlie"), "{card}");
    assert_eq!(r.h.core.contacts_card("corp:p1", "Nobody Here", ""), "");
    // Keep one so that the book has something to store.
    let v: serde_json::Value = serde_json::from_str(&r.h.core.contacts_view().json).unwrap();
    let id = v["entries"][0]["id"].as_str().unwrap().to_string();
    r.h.send(Command::Contacts(crate::core::ContactsCommand::Rename {
        id,
        name: "A Friend".into(),
    }));
    until_ok("renamed", || {
        r.h.core.contacts_view().json.contains("A Friend")
    })
    .await;
    r.h.core.shutdown();
    assert!(r.h.dir.join("contacts.bin").exists());
    r.h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || {
        !r.h.core.snapshot().signed_in && !r.h.dir.join("contacts.bin").exists()
    })
    .await;
}

#[tokio::test]
async fn focus_and_alarm_survive_a_restart_and_are_not_exported() {
    let r = rig("focus-persist", &["p1"]).await;
    make(&r, "Persisted", "busy", "alarm", "").await;
    focus(&r, FocusCommand::SetAlarmEnabled(true));
    focus(
        &r,
        FocusCommand::AddKeyword {
            text: "fire".into(),
            whole_word: true,
        },
    );
    until_ok("saved", || {
        std::fs::read_to_string(r.h.dir.join("gui.json"))
            .is_ok_and(|t| t.contains("\"fire\"") && t.contains("Persisted"))
    })
    .await;
    let dir = r.h.dir.clone();
    let factory = FakeFactory::new(&["p1"]);
    let again = start_in(dir, &factory, |_, _| {});
    again.ready(&["p1"]).await;
    let view = again.core.focus_view();
    assert!(view.profiles_json.contains("Persisted"));
    assert!(view.alarm_json.contains("\"enabled\":true"));
    assert!(view.alarm_json.contains("fire"));
    let out = r.h.dir.join("export.json");
    r.h.send(Command::ExportSettings(out.to_string_lossy().into_owned()));
    until_ok("exported", || out.exists()).await;
    let export = std::fs::read_to_string(&out).unwrap();
    assert!(
        !export.contains("fire") && !export.contains("Persisted"),
        "{export}"
    );
}
