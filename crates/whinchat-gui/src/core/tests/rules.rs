//! Rules through the hub: what a rule does to a notification and to the list, what is kept
//! over a restart, the preview, the files, and the wipe. Fake backends and a recording sink.

use serde_json::{Value, json};

use super::*;
use crate::core::RulesCommand;
use crate::core::notify::{Clock, NotificationSink, RecordingSink};
use crate::core::rules::{
    MAX_CONDITIONS, MAX_JSON_BYTES, MAX_RULES, MAX_VALUE_CHARS, MAX_VALUES, parse_one,
};
use std::sync::atomic::AtomicI64;

struct TestClock(AtomicI64);

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
    fn utc_offset_secs(&self) -> i32 {
        0
    }
}

struct Rig {
    h: Harness,
    fake: Arc<Fake>,
    sink: Arc<RecordingSink>,
}

fn prepare(sink: &Arc<RecordingSink>) -> impl FnOnce(&mut CoreConfig, &std::path::Path) + use<> {
    let sink = sink.clone();
    move |cfg, _| {
        cfg.notify_sink = Some(sink as Arc<dyn NotificationSink>);
        cfg.clock = Some(Arc::new(TestClock(AtomicI64::new(1_704_110_400_000))) as Arc<dyn Clock>);
    }
}

async fn rig(name: &str) -> Rig {
    let sink = Arc::new(RecordingSink::default());
    let h = start_with(name, &FakeFactory::new(&["p1"]), prepare(&sink));
    h.ready(&["p1"]).await;
    let fake = h.factory.fake("p1");
    Rig { h, fake, sink }
}

async fn restart(r: Rig) -> Rig {
    r.h.core.shutdown();
    let sink = Arc::new(RecordingSink::default());
    let h = start_in(r.h.dir.clone(), &FakeFactory::new(&["p1"]), prepare(&sink));
    h.ready(&["p1"]).await;
    let fake = h.factory.fake("p1");
    Rig { h, fake, sink }
}

fn rule(id: &str, cond: &str, actions: &str) -> String {
    format!(r#"{{"id":"{id}","name":"rule {id}","conditions":[{cond}],"actions":[{actions}]}}"#)
}

fn keyword(word: &str) -> String {
    format!(r#"{{"field":"keyword","op":"contains","values":["{word}"]}}"#)
}

/// A rule as large as the editor takes (five conditions of ten values of 100 characters),
/// `less` characters shorter.
fn big_rule(id: &str, mut less: usize) -> String {
    let mut conds = Vec::new();
    for c in 0..MAX_CONDITIONS {
        let mut values = Vec::new();
        for v in 0..MAX_VALUES {
            let cut = less.min(MAX_VALUE_CHARS - 2);
            less -= cut;
            values.push(format!(
                "\"{c}{v}{}\"",
                "x".repeat(MAX_VALUE_CHARS - 2 - cut)
            ));
        }
        conds.push(format!(
            r#"{{"field":"keyword","op":"contains","values":[{}]}}"#,
            values.join(",")
        ));
    }
    rule(id, &conds.join(","), r#"{"type":"mute"}"#)
}

impl Rig {
    fn rules(&self, c: RulesCommand) {
        self.h.send(Command::Rules(c));
    }

    fn save(&self, json: &str) {
        self.rules(RulesCommand::Save {
            rule_json: json.into(),
        });
    }

    fn list(&self) -> Vec<Value> {
        serde_json::from_str(&self.h.core.rules_view().rules_json).unwrap()
    }

    fn status(&self) -> Value {
        serde_json::from_str(&self.h.core.rules_view().status_json).unwrap_or_default()
    }

    /// A message of someone else in `conv`; waits until the core has it.
    async fn say(&self, conv: &str, id: &str, text: &str) {
        self.fake
            .emit(Event::Message(msg(conv, id, text, false, 100)));
        until_ok("message taken", || {
            self.h
                .core
                .conversation_rows()
                .iter()
                .any(|r| r.conv_id == conv && r.preview == text)
        })
        .await;
        self.h.idle().await;
    }

    fn row(&self, conv: &str) -> crate::core::rows::ConvRow {
        self.h
            .core
            .conversation_rows()
            .into_iter()
            .find(|r| r.conv_id == conv)
            .unwrap()
    }
}

#[tokio::test]
async fn a_mute_rule_silences_the_conversation_and_keeps_it_out_of_the_count() {
    let r = rig("rules-mute").await;
    r.save(&rule("a", &keyword("lunch"), r#"{"type":"mute"}"#));
    until_ok("saved", || r.list().len() == 1).await;
    assert_eq!(r.status()["ok"], true);
    r.say("c2", "m1", "lunch at noon?").await;
    assert!(r.sink.sent().is_empty());
    assert!(r.row("c2").muted);
    // The conversation stays muted for later messages without the word.
    r.say("c2", "m2", "see you there").await;
    assert!(r.sink.sent().is_empty());
    assert_eq!(r.h.core.accounts_rows()[0].unread, 0);
    // Another conversation is not touched.
    r.say("c1", "m3", "hello").await;
    until_ok("notified", || r.sink.sent().len() == 1).await;
    assert!(!r.row("c1").muted);
    assert_eq!(r.h.core.accounts_rows()[0].unread, 1);
    assert_eq!(r.h.core.rules_view().route_count, 1);
    // Resetting what rules did to conversations unmutes it.
    r.rules(RulesCommand::ClearRoutes);
    until_ok("cleared", || !r.row("c2").muted).await;
    assert_eq!(r.h.core.rules_view().route_count, 0);
}

#[tokio::test]
async fn never_mute_wins_over_every_mute() {
    let r = rig("rules-never").await;
    r.save(&rule(
        "a",
        r#"{"field":"sender","op":"contains","values":["Bravo"]}"#,
        r#"{"type":"mute"}"#,
    ));
    r.save(&rule("b", &keyword("urgent"), r#"{"type":"never_mute"}"#));
    until_ok("saved", || r.list().len() == 2).await;
    r.say("c2", "m1", "just chatting").await;
    assert!(r.sink.sent().is_empty());
    r.say("c1", "m2", "urgent: call me").await;
    until_ok("through", || r.sink.sent().len() == 1).await;
    // The order of the rules does not matter for it.
    r.rules(RulesCommand::Move {
        id: "b".into(),
        up: true,
    });
    until_ok("moved", || r.list()[0]["id"] == "b").await;
    // Also in a conversation a rule muted before.
    r.say("c2", "m3", "urgent again").await;
    until_ok("through again", || r.sink.calls() == 2).await;
}

#[tokio::test]
async fn no_notification_touches_only_that_message() {
    let r = rig("rules-quiet").await;
    r.save(&rule("a", &keyword("fyi"), r#"{"type":"no_notification"}"#));
    until_ok("saved", || r.list().len() == 1).await;
    r.say("c2", "m1", "fyi the plan").await;
    assert!(r.sink.sent().is_empty());
    assert!(!r.row("c2").muted);
    r.say("c2", "m2", "now something real").await;
    until_ok("notified", || r.sink.sent().len() == 1).await;
}

#[tokio::test]
async fn a_switched_off_rule_does_nothing() {
    let r = rig("rules-off").await;
    r.save(&rule("a", &keyword("fyi"), r#"{"type":"no_notification"}"#));
    until_ok("saved", || r.list().len() == 1).await;
    r.rules(RulesCommand::SetEnabled {
        id: "a".into(),
        on: false,
    });
    until_ok("off", || r.list()[0]["enabled"] == false).await;
    r.say("c2", "m1", "fyi the plan").await;
    until_ok("notified", || r.sink.sent().len() == 1).await;
}

#[tokio::test]
async fn a_rule_moves_a_conversation_to_an_area_and_down_the_list() {
    let r = rig("rules-area").await;
    let work = r.h.core.create_area("Work");
    assert!(!work.is_empty());
    // An area that does not exist is not used.
    r.save(&rule(
        "a",
        &keyword("project"),
        r#"{"type":"area","area":"area-nope"},{"type":"low_priority"}"#,
    ));
    r.save(&rule(
        "b",
        &keyword("budget"),
        &format!(r#"{{"type":"area","area":"{work}"}}"#),
    ));
    until_ok("saved", || r.list().len() == 2).await;
    r.say("c2", "m1", "the budget review").await;
    r.h.send(Command::SelectArea(work.clone()));
    until_ok("area", || {
        let rows = r.h.core.conversation_rows();
        rows.len() == 1 && rows[0].conv_id == "c2"
    })
    .await;
    r.h.send(Command::SelectArea(String::new()));
    // Low priority: c2 was the newest conversation; the rule sends it to the end.
    r.say("c2", "m2", "about the project").await;
    r.say("c1", "m3", "plain").await;
    let order: Vec<String> =
        r.h.core
            .conversation_rows()
            .into_iter()
            .map(|c| c.conv_id)
            .collect();
    assert_eq!(order, ["c1", "c2"]);
}

#[tokio::test]
async fn rules_and_what_they_did_survive_a_restart() {
    let r = rig("rules-restart").await;
    r.save(&rule("a", &keyword("lunch"), r#"{"type":"mute"}"#));
    until_ok("saved", || r.list().len() == 1).await;
    r.say("c2", "m1", "lunch?").await;
    until_ok("route", || r.h.core.rules_view().route_count == 1).await;
    let file = r.h.dir.join("rules.json");
    until_ok("file", || file.exists()).await;
    let r = restart(r).await;
    assert_eq!(r.list().len(), 1);
    assert_eq!(r.list()[0]["id"], "a");
    until_ok("muted", || {
        r.h.core
            .conversation_rows()
            .iter()
            .any(|c| c.conv_id == "c2" && c.muted)
    })
    .await;
    r.say("c2", "m9", "anything").await;
    assert!(r.sink.sent().is_empty());
}

#[tokio::test]
async fn the_test_shows_which_recent_messages_a_rule_would_catch() {
    let r = rig("rules-test").await;
    r.say("c1", "m1", "lunch at noon").await;
    r.say("c2", "m2", "unrelated").await;
    r.say("c1", "m3", "Lunch again").await;
    r.rules(RulesCommand::Test {
        rule_json: rule("t", &keyword("lunch"), r#"{"type":"mute"}"#),
    });
    until_ok("answer", || !r.h.core.rules_view().test_json.is_empty()).await;
    let v: Value = serde_json::from_str(&r.h.core.rules_view().test_json).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["checked"], 3);
    assert_eq!(v["matches"].as_array().unwrap().len(), 2);
    // Testing changes nothing.
    assert!(r.list().is_empty());
    assert_eq!(r.h.core.rules_view().route_count, 0);
    r.rules(RulesCommand::Test {
        rule_json: "{}".into(),
    });
    until_ok("error", || {
        r.h.core.rules_view().test_json.contains("false")
    })
    .await;
    r.rules(RulesCommand::ClearStatus);
    until_ok("cleared", || r.h.core.rules_view().test_json.is_empty()).await;
}

#[tokio::test]
async fn a_bad_rule_is_refused_with_its_place() {
    let r = rig("rules-bad").await;
    r.save(r#"{"conditions":[],"actions":[]}"#);
    until_ok("answer", || r.status()["ok"] == false).await;
    assert_eq!(r.status()["error"], "rule");
    assert!(r.list().is_empty());
    for i in 0..100 {
        r.save(&rule(&format!("r{i}"), &keyword("x"), r#"{"type":"mute"}"#));
    }
    until_ok("full", || r.list().len() == 100).await;
    r.save(&rule("more", &keyword("x"), r#"{"type":"mute"}"#));
    until_ok("refused", || r.status()["error"] == "too-many").await;
    assert_eq!(r.list().len(), 100);
}

#[tokio::test]
async fn export_and_import_go_through_a_file_the_person_names() {
    let r = rig("rules-io").await;
    r.save(&rule("a", &keyword("lunch"), r#"{"type":"mute"}"#));
    r.save(&rule("b", &keyword("urgent"), r#"{"type":"never_mute"}"#));
    until_ok("saved", || r.list().len() == 2).await;
    let file = r.h.dir.join("export.json");
    r.rules(RulesCommand::Export {
        path: file.to_string_lossy().into_owned(),
    });
    until_ok("exported", || {
        r.status()["op"] == "export" && r.status()["ok"] == true
    })
    .await;
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("routes"), "only the rules go out");
    // Adding them again keeps the old ones and gives the new ones other ids.
    r.rules(RulesCommand::Import {
        path: format!("file://{}", file.display()),
        replace: false,
    });
    until_ok("added", || r.list().len() == 4).await;
    let ids: std::collections::HashSet<String> = r
        .list()
        .iter()
        .map(|v| v["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 4);
    r.rules(RulesCommand::Import {
        path: file.to_string_lossy().into_owned(),
        replace: true,
    });
    until_ok("replaced", || {
        r.list().len() == 2 && r.status()["op"] == "import"
    })
    .await;
    // A file that is not rules, and one that is not there.
    std::fs::write(&file, b"not json at all").unwrap();
    r.rules(RulesCommand::Import {
        path: file.to_string_lossy().into_owned(),
        replace: true,
    });
    until_ok("refused", || {
        r.status()["ok"] == false && r.status()["error"] == "not-rules"
    })
    .await;
    assert_eq!(r.list().len(), 2, "the old rules stay");
    r.rules(RulesCommand::Import {
        path: r.h.dir.join("nope.json").to_string_lossy().into_owned(),
        replace: true,
    });
    until_ok("missing", || r.status()["error"] == "read").await;
    assert_eq!(r.list().len(), 2);
}

#[tokio::test]
async fn a_list_too_large_to_read_back_is_refused_not_saved() {
    // The start refuses a rules text over MAX_JSON_BYTES and sets the file aside: saving,
    // importing or switching off a rule wrote such a list, and every rule was gone.
    let r = rig("rules-too-big").await;
    let mut kept = 0;
    while kept < MAX_RULES {
        r.save(&big_rule(&format!("b{kept}"), 0));
        until_ok("answer", || {
            r.status()["count"] == kept + 1 || r.status()["ok"] == false
        })
        .await;
        if r.status()["ok"] == false {
            break;
        }
        kept += 1;
    }
    assert_eq!(r.status()["error"], "too-big", "{kept} rules were saved");
    // Adding a file to the full list is refused too, and the list stays as it was.
    let file = r.h.dir.join("one.json");
    let one = format!(r#"{{"version":1,"rules":[{}]}}"#, big_rule("i", 0));
    std::fs::write(&file, one).unwrap();
    r.rules(RulesCommand::Import {
        path: file.to_string_lossy().into_owned(),
        replace: false,
    });
    until_ok("import", || r.status()["op"] == "import").await;
    assert_eq!(r.status()["error"], "too-big");
    assert_eq!(r.list().len(), kept);
    // Filled to the last byte, a rule cannot be switched off: "false" is one byte longer.
    let size = |list: &[Value]| json!({"version": 1, "rules": list}).to_string().len();
    let room = MAX_JSON_BYTES - size(&r.list());
    let full = parse_one(&big_rule("fill", 0))
        .unwrap()
        .to_value()
        .to_string()
        .len();
    r.save(&big_rule("fill", full + 1 - room));
    until_ok("filled", || r.status()["count"] == kept + 1).await;
    assert_eq!(size(&r.list()), MAX_JSON_BYTES);
    r.rules(RulesCommand::SetEnabled {
        id: "b0".into(),
        on: false,
    });
    until_ok("switch", || r.status()["op"] == "enable").await;
    assert_eq!(r.status()["error"], "too-big");
    // What was kept reads back after a restart.
    let r = restart(r).await;
    assert!(!r.h.core.rules_view().rejected);
    assert_eq!(r.list().len(), kept + 1);
}

#[tokio::test]
async fn an_export_of_a_list_near_the_limit_imports_again() {
    // The export is pretty-printed and larger than the limit, which counts the compact form:
    // import measured the file text and refused the export of a list that loads fine.
    let r = rig("rules-big-export").await;
    let mut list = Vec::new();
    loop {
        let one = parse_one(&big_rule(&format!("b{}", list.len()), 0))
            .unwrap()
            .to_value();
        list.push(one);
        if json!({"version": 1, "rules": list}).to_string().len() > MAX_JSON_BYTES {
            list.pop();
            break;
        }
    }
    let n = list.len();
    let file = r.h.dir.join("big.json");
    std::fs::write(&file, json!({"version": 1, "rules": list}).to_string()).unwrap();
    r.rules(RulesCommand::Import {
        path: file.to_string_lossy().into_owned(),
        replace: true,
    });
    until_ok("imported", || r.list().len() == n).await;
    r.rules(RulesCommand::Export {
        path: file.to_string_lossy().into_owned(),
    });
    until_ok("exported", || r.status()["op"] == "export").await;
    assert_eq!(r.status()["ok"], true);
    let size = std::fs::metadata(&file).unwrap().len();
    assert!(size > MAX_JSON_BYTES as u64, "the export is {size} bytes");
    r.rules(RulesCommand::Import {
        path: file.to_string_lossy().into_owned(),
        replace: true,
    });
    until_ok("imported again", || r.status()["op"] == "import").await;
    assert_eq!(r.status()["ok"], true, "{}", r.status());
    assert_eq!(r.list().len(), n);
}

#[tokio::test]
async fn a_rules_file_that_does_not_read_is_set_aside_not_destroyed() {
    let sink = Arc::new(RecordingSink::default());
    let dir = temp_dir("rules-rejected");
    std::fs::write(
        dir.join("rules.json"),
        br#"{"version":1,"rules":[{"x":1}]}"#,
    )
    .unwrap();
    let h = start_in(dir.clone(), &FakeFactory::new(&["p1"]), prepare(&sink));
    h.ready(&["p1"]).await;
    assert!(h.core.rules_view().rejected);
    assert!(dir.join("rules.json.rejected").exists());
    assert!(!dir.join("rules.json").exists());
    assert_eq!(h.core.rules_view().rules_json, "[]");
    drop(h);
    // A second file that does not read never replaces the first copy.
    std::fs::write(
        dir.join("rules.json"),
        br#"{"version":1,"rules":[{"y":2}]}"#,
    )
    .unwrap();
    let h = start_in(dir.clone(), &FakeFactory::new(&["p1"]), prepare(&sink));
    h.ready(&["p1"]).await;
    assert!(h.core.rules_view().rejected);
    let first = std::fs::read_to_string(dir.join("rules.json.rejected")).unwrap();
    assert!(first.contains("\"x\""), "{first}");
    let second = std::fs::read_to_string(dir.join("rules.json.rejected-2")).unwrap();
    assert!(second.contains("\"y\""), "{second}");
}

#[tokio::test]
async fn delete_all_local_data_removes_rules_and_routes() {
    let r = rig("rules-wipe").await;
    r.save(&rule("a", &keyword("lunch"), r#"{"type":"mute"}"#));
    until_ok("saved", || r.list().len() == 1).await;
    r.say("c2", "m1", "lunch?").await;
    let file = r.h.dir.join("rules.json");
    until_ok("file", || file.exists()).await;
    r.h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || !file.exists()).await;
    until_ok("empty", || r.list().is_empty()).await;
    assert_eq!(r.h.core.rules_view().route_count, 0);
}

#[tokio::test]
async fn removing_an_account_forgets_what_rules_did_to_its_conversations() {
    let r = rig("rules-gone").await;
    r.save(&rule("a", &keyword("lunch"), r#"{"type":"mute"}"#));
    until_ok("saved", || r.list().len() == 1).await;
    r.say("c2", "m1", "lunch?").await;
    until_ok("route", || r.h.core.rules_view().route_count == 1).await;
    r.h.send(Command::SignOut("corp:p1".into()));
    until_ok("forgotten", || r.h.core.rules_view().route_count == 0).await;
    assert_eq!(r.list().len(), 1, "the rules stay");
}

#[tokio::test]
async fn a_route_the_loader_would_refuse_is_not_stored_and_the_file_reads_back() {
    let r = rig("rules-long-key").await;
    r.save(&rule("a", &keyword("lunch"), r#"{"type":"mute"}"#));
    until_ok("saved", || r.list().len() == 1).await;
    r.say("c2", "m1", "lunch?").await;
    until_ok("route", || r.h.core.rules_view().route_count == 1).await;
    // A server's conversation id of 2 MB: its route would make the file unreadable.
    let long = "x".repeat(2 << 20);
    r.fake
        .emit(Event::Message(msg(&long, "m2", "lunch!", false, 100)));
    // Events are taken in order: once the next one is routed, the long one was looked at.
    r.fake
        .emit(Event::Message(msg("c3", "m3", "lunch.", false, 100)));
    until_ok("next route", || r.h.core.rules_view().route_count >= 2).await;
    r.h.idle().await;
    assert_eq!(r.h.core.rules_view().route_count, 2);
    let r = restart(r).await;
    assert!(!r.h.core.rules_view().rejected);
    assert_eq!(r.list().len(), 1);
    assert_eq!(r.h.core.rules_view().route_count, 2);
}
