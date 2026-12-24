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
    rig_with(name, profiles, |_| {}).await
}

/// A rig whose fakes are prepared by `setup` before they start.
async fn rig_with(name: &str, profiles: &[&str], setup: impl Fn(&Fake) + Send + 'static) -> Rig {
    let factory = FakeFactory::new(profiles);
    *factory.setup.lock().unwrap() = Some(Box::new(setup));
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

// ---- the shared status ----

fn share(r: &Rig, presence: &str, accounts: &[&str], until: &str) {
    focus(
        r,
        FocusCommand::Share {
            presence: presence.into(),
            accounts: accounts.iter().map(|a| format!("corp:{a}")).collect(),
            until: until.into(),
        },
    );
}

fn shared_on(r: &Rig) -> bool {
    r.h.core.focus_view().active_id == crate::core::focus::SHARED_ID
}

/// The service of `p4` has no status (like Telegram).
fn no_status_on_p4(f: &Fake) {
    if f.profile == "p4" {
        f.caps.lock().unwrap().presence = false;
    }
}

#[tokio::test]
async fn a_shared_status_reaches_the_chosen_accounts_that_can_show_it_and_ends_on_time() {
    let r = rig_with("shared-status", &["p1", "p2", "p3", "p4"], no_status_on_p4).await;
    let peers = r.h.core.focus_view().peers_json;
    assert!(
        peers.contains(r#""account":"corp:p4","name":"#)
            && peers.contains(r#""state":"skipped-capability""#),
        "{peers}"
    );
    assert_eq!(peers.matches(r#""state":"ok""#).count(), 3, "{peers}");
    r.h.send(Command::SetPresence {
        account: "corp:p1".into(),
        name: Some("away".into()),
    });
    until_ok("away", || calls(&r, "p1").len() == 1).await;
    // p3 is not chosen; p4 is chosen but cannot show a status.
    share(&r, "dnd", &["p1", "p2", "p4"], "1h");
    until_ok("on", || shared_on(&r)).await;
    until_ok("p1 and p2 set", || {
        calls(&r, "p1").last().map(String::as_str) == Some("set_presence Some(DoNotDisturb)")
            && calls(&r, "p2") == ["set_presence Some(DoNotDisturb)"]
    })
    .await;
    r.h.idle().await;
    assert!(calls(&r, "p3").is_empty() && calls(&r, "p4").is_empty());
    let view = r.h.core.focus_view();
    assert!(
        view.active_json.contains(r#""shared":true"#),
        "{}",
        view.active_json
    );
    assert!(
        view.active_json.contains("skipped-capability"),
        "{}",
        view.active_json
    );
    assert!(view.end_ms > 0);
    assert_eq!(r.h.core.snapshot().error_text, "");
    // The notifications are not touched: no profile rules while it runs.
    assert!(view.active_name.is_empty());
    r.clock.advance(59 * 60_000);
    r.h.core.focus_tick();
    assert!(shared_on(&r));
    r.clock.advance(2 * 60_000);
    r.h.core.focus_tick();
    until_ok("ended by its time", || {
        r.h.core.focus_view().active_json == "null"
    })
    .await;
    until_ok("p1 back", || {
        calls(&r, "p1").last().map(String::as_str) == Some("set_presence Some(Away)")
    })
    .await;
    until_ok("p2 auto", || {
        calls(&r, "p2").last().map(String::as_str) == Some("set_presence None")
    })
    .await;
    assert!(calls(&r, "p3").is_empty() && calls(&r, "p4").is_empty());
}

#[tokio::test]
async fn a_shared_status_without_an_account_that_can_show_it_changes_nothing() {
    let r = rig_with("shared-none", &["p1", "p4"], no_status_on_p4).await;
    let w = make(&r, "Work", "busy", "all", "").await;
    start(&r, &w);
    until_ok("on", || active_id(&r) == w).await;
    share(&r, "dnd", &["p4"], "1h");
    share(&r, "dnd", &[], "1h");
    share(&r, "auto", &["p1"], "1h");
    share(&r, "dnd", &["p1"], "forever");
    r.h.idle().await;
    assert_eq!(active_id(&r), w, "the profile that is on stays");
    assert!(calls(&r, "p4").is_empty());
    // A real one replaces the profile; the end comes tomorrow at 08:00 (the clock says
    // Monday 12:00 UTC, the zone is UTC).
    share(&r, "dnd", &["p1"], "tomorrow");
    until_ok("replaced", || shared_on(&r)).await;
    assert_eq!(
        r.h.core.focus_view().end_ms,
        r.clock.now_ms() + 20 * 3_600_000
    );
}

#[tokio::test]
async fn tomorrow_08_00_set_after_midnight_is_the_next_day_as_for_reply_later() {
    let r = rig("shared-night", &["p1"]).await;
    // Tuesday 01:00 UTC: "tomorrow 08:00" is Wednesday 08:00, not in seven hours.
    r.clock.advance(13 * 3_600_000);
    share(&r, "dnd", &["p1"], "tomorrow");
    until_ok("on", || shared_on(&r)).await;
    assert_eq!(
        r.h.core.focus_view().end_ms,
        r.clock.now_ms() + 31 * 3_600_000
    );
}

#[tokio::test]
async fn a_status_set_by_hand_while_a_shared_status_runs_stays_after_its_end() {
    let r = rig("shared-manual", &["p1", "p2"]).await;
    share(&r, "dnd", &["p1", "p2"], "30m");
    until_ok("both set", || {
        r.h.core.accounts_rows().iter().all(|a| a.presence == "dnd")
    })
    .await;
    r.h.send(Command::SetPresence {
        account: "corp:p1".into(),
        name: Some("away".into()),
    });
    until_ok("away", || r.h.core.accounts_rows()[0].presence == "away").await;
    let before = calls(&r, "p1").len();
    r.clock.advance(31 * 60_000);
    r.h.core.focus_tick();
    until_ok("ended", || r.h.core.focus_view().active_json == "null").await;
    until_ok("p2 auto", || {
        calls(&r, "p2").last().map(String::as_str) == Some("set_presence None")
    })
    .await;
    r.h.idle().await;
    assert_eq!(calls(&r, "p1").len(), before, "{:?}", calls(&r, "p1"));
    assert_eq!(r.h.core.accounts_rows()[0].presence, "away");
}

#[tokio::test]
async fn a_shared_status_does_not_reach_an_account_that_follows_but_was_not_chosen() {
    let r = rig("shared-sync", &["p1", "p2"]).await;
    r.h.send(Command::SetSyncOut("corp:p1".into(), true));
    r.h.send(Command::SetSyncIn("corp:p2".into(), true));
    r.h.idle().await;
    share(&r, "busy", &["p1"], "1h");
    until_ok("p1 set", || !calls(&r, "p1").is_empty()).await;
    r.h.idle().await;
    assert!(calls(&r, "p2").is_empty(), "{:?}", calls(&r, "p2"));
}

#[tokio::test]
async fn a_status_for_all_accounts_skips_those_that_cannot_show_one() {
    let r = rig_with("presence-all-skips", &["p1", "p4"], no_status_on_p4).await;
    r.h.send(Command::SetPresence {
        account: String::new(),
        name: Some("busy".into()),
    });
    until_ok("p1 set", || !calls(&r, "p1").is_empty()).await;
    r.h.idle().await;
    assert!(calls(&r, "p4").is_empty());
    assert_eq!(r.h.core.snapshot().error_text, "");
}

/// Starts the program again on the files of `r`, `advance` later, with the instance of `p1`
/// held before it comes up. Returns the new harness, its factory and the key that lets `p1` go.
async fn restart_holding_p1(
    r: &Rig,
    advance: i64,
) -> (Harness, Arc<FakeFactory>, tokio::sync::oneshot::Sender<()>) {
    r.h.core.shutdown();
    let factory = FakeFactory::new(&["p1", "p2"]);
    let open = Arc::new(Mutex::new(None));
    let slot = open.clone();
    *factory.setup.lock().unwrap() = Some(Box::new(move |f: &Fake| {
        if f.profile == "p1" {
            *slot.lock().unwrap() = Some(Fake::hold(&f.accounts_gate));
        }
    }));
    let clock = TestClock::new();
    clock.advance(advance);
    let keys = Arc::new(MemoryKeyStore::default());
    let again = start_in(r.h.dir.clone(), &factory, move |config, _| {
        config.clock = Some(clock as Arc<dyn Clock>);
        config.key_store = Some(keys);
    });
    again.ready(&["p2"]).await;
    until_ok("p1 held", || open.lock().unwrap().is_some()).await;
    let key = open.lock().unwrap().take().unwrap();
    (again, factory, key)
}

fn presence_calls(f: &FakeFactory, p: &str) -> Vec<String> {
    f.fake(p)
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("set_presence"))
        .collect()
}

#[tokio::test]
async fn a_shared_status_that_ran_out_while_closed_is_put_back_on_an_account_that_comes_up_late() {
    let r = rig("shared-restart-over", &["p1", "p2"]).await;
    share(&r, "dnd", &["p1", "p2"], "30m");
    until_ok("both set", || {
        calls(&r, "p1").len() == 1 && calls(&r, "p2").len() == 1
    })
    .await;
    until_ok("stored", || {
        std::fs::read_to_string(r.h.dir.join("gui.json")).is_ok_and(|t| t.contains("\"adhoc\""))
    })
    .await;
    let (again, factory, key) = restart_holding_p1(&r, 45 * 60_000).await;
    again.core.focus_tick();
    until_ok("p2 auto", || {
        presence_calls(&factory, "p2") == ["set_presence None"]
    })
    .await;
    // p1 is still starting (its instance is held, so the program stays busy): it is not
    // forgotten, the end waits for it.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        again
            .core
            .focus_view()
            .active_json
            .contains(r#""ending":true"#)
    );
    key.send(()).unwrap();
    again.ready(&["p1"]).await;
    again.core.focus_tick();
    until_ok("p1 auto", || {
        presence_calls(&factory, "p1") == ["set_presence None"]
    })
    .await;
    until_ok("cleared", || again.core.focus_view().active_json == "null").await;
}

#[tokio::test]
async fn a_shared_status_that_still_runs_after_a_restart_is_set_again_as_the_accounts_come_up() {
    let r = rig("shared-restart-on", &["p1", "p2"]).await;
    share(&r, "dnd", &["p1", "p2"], "1h");
    until_ok("both set", || {
        calls(&r, "p1").len() == 1 && calls(&r, "p2").len() == 1
    })
    .await;
    until_ok("stored", || {
        std::fs::read_to_string(r.h.dir.join("gui.json"))
            .is_ok_and(|t| t.contains("\"adhoc\"") && t.contains("\"pending\": []"))
    })
    .await;
    let (again, factory, key) = restart_holding_p1(&r, 10 * 60_000).await;
    assert_eq!(
        again.core.focus_view().active_id,
        crate::core::focus::SHARED_ID
    );
    again.core.focus_tick();
    until_ok("p2 again", || {
        presence_calls(&factory, "p2") == ["set_presence Some(DoNotDisturb)"]
    })
    .await;
    key.send(()).unwrap();
    again.ready(&["p1"]).await;
    again.core.focus_tick();
    until_ok("p1 again", || {
        presence_calls(&factory, "p1") == ["set_presence Some(DoNotDisturb)"]
    })
    .await;
}

#[tokio::test]
async fn a_run_that_ran_out_while_closed_does_not_wait_for_an_account_that_is_signed_out_now() {
    let r = rig("shared-restart-parked", &["p1", "p2"]).await;
    // The test clock starts Monday 12:00 UTC.
    let s = make(
        &r,
        "Afternoon",
        "busy",
        "all",
        r#","schedule":[{"days":[1],"start":"13:00","end":"14:00"}]"#,
    )
    .await;
    share(&r, "dnd", &["p1", "p2"], "30m");
    until_ok("both set", || {
        calls(&r, "p1").len() == 1 && calls(&r, "p2").len() == 1
    })
    .await;
    until_ok("stored", || {
        std::fs::read_to_string(r.h.dir.join("gui.json")).is_ok_and(|t| t.contains("\"adhoc\""))
    })
    .await;
    // The sign-in of p1 ran out while the program was closed: it is parked at the start.
    r.h.core.shutdown();
    let factory = FakeFactory::new(&["p1", "p2"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        if f.profile == "p1" {
            *f.accounts.lock().unwrap() = Err(ErrorKind::NotSignedIn);
        }
    }));
    let clock = TestClock::new();
    clock.advance(45 * 60_000);
    let (c, keys) = (clock.clone(), Arc::new(MemoryKeyStore::default()));
    let again = start_in(r.h.dir.clone(), &factory, move |config, _| {
        config.clock = Some(c as Arc<dyn Clock>);
        config.key_store = Some(keys);
    });
    again.ready(&["p2"]).await;
    until_ok("cleared", || {
        again.core.focus_tick();
        again.core.focus_view().active_json == "null"
    })
    .await;
    assert_eq!(presence_calls(&factory, "p2"), ["set_presence None"]);
    assert!(presence_calls(&factory, "p1").is_empty());
    // Nothing holds the schedule back.
    clock.advance(30 * 60_000);
    until_ok("scheduled", || {
        again.core.focus_tick();
        again.core.focus_view().active_id == s
    })
    .await;
}

#[tokio::test]
async fn a_status_set_by_hand_that_does_not_reach_the_service_is_put_back_at_the_end() {
    let r = rig("shared-manual-failed", &["p1", "p2"]).await;
    share(&r, "dnd", &["p1", "p2"], "30m");
    until_ok("both set", || {
        r.h.core.accounts_rows().iter().all(|a| a.presence == "dnd")
    })
    .await;
    let f = r.factory.fake("p1");
    *f.presence_error.lock().unwrap() = Some(ErrorKind::NotSignedIn);
    r.h.send(Command::SetPresence {
        account: "corp:p1".into(),
        name: Some("away".into()),
    });
    until_ok("tried", || calls(&r, "p1").len() == 2).await;
    r.h.idle().await;
    *f.presence_error.lock().unwrap() = None;
    r.clock.advance(31 * 60_000);
    r.h.core.focus_tick();
    until_ok("ended", || r.h.core.focus_view().active_json == "null").await;
    assert_eq!(
        calls(&r, "p1").last().map(String::as_str),
        Some("set_presence None")
    );
    assert_eq!(r.h.core.snapshot().error_text, "");
}
