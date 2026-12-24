//! Quick access through the hub: reply later with reminders, bookmarks, snippets and the
//! command palette. Fake backends, a clock the test sets, and a temporary folder.

use super::*;
use crate::core::cache::MemoryKeyStore;
use crate::core::notify::{Clock, Notification, NotificationSink, RecordingSink};
use crate::core::quick::{Entry, Outcome};
use crate::core::{MessageCommand, NotifyCommand, PrivacyCommand, QuickCommand};
use std::sync::atomic::{AtomicI64, Ordering as AtomicOrdering};

const ACCT: &str = "corp:p1";

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("not JSON ({e}): {s}"))
}

/// Monday 2024-01-01 12:00 UTC to start with.
struct TestClock {
    now: AtomicI64,
}

impl TestClock {
    fn advance(&self, ms: i64) {
        self.now.fetch_add(ms, AtomicOrdering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.now.load(AtomicOrdering::SeqCst)
    }

    fn utc_offset_secs(&self) -> i32 {
        0
    }
}

const START: i64 = 1_704_110_400_000;
const HOUR: i64 = 3_600_000;

struct Rig {
    h: Harness,
    fake: Arc<Fake>,
    sink: Arc<RecordingSink>,
    clock: Arc<TestClock>,
    keys: Arc<MemoryKeyStore>,
}

fn setup(
    keys: &Arc<MemoryKeyStore>,
    sink: &Arc<RecordingSink>,
    clock: &Arc<TestClock>,
) -> impl FnOnce(&mut CoreConfig, &std::path::Path) + use<> {
    let (k, s, c) = (keys.clone(), sink.clone(), clock.clone());
    move |cfg, dir| {
        cfg.key_store = Some(k);
        cfg.paths.quick = Some(dir.join("quick.bin"));
        cfg.notify_sink = Some(s as Arc<dyn NotificationSink>);
        cfg.clock = Some(c as Arc<dyn Clock>);
    }
}

async fn rig(name: &str) -> Rig {
    rig_with(name, true).await
}

/// `keyring` false: there is no keyring, the lists live only in memory.
async fn rig_with(name: &str, keyring: bool) -> Rig {
    let factory = FakeFactory::new(&["p1"]);
    let keys = Arc::new(MemoryKeyStore::default());
    let sink = Arc::new(RecordingSink::default());
    let clock = Arc::new(TestClock {
        now: AtomicI64::new(START),
    });
    let prepare = setup(&keys, &sink, &clock);
    let h = start_with(name, &factory, move |cfg, dir| {
        prepare(cfg, dir);
        if !keyring {
            cfg.key_store = None;
        }
    });
    h.ready(&["p1"]).await;
    let fake = factory.fake("p1");
    Rig {
        h,
        fake,
        sink,
        clock,
        keys,
    }
}

fn later(conv: &str, when: &str) -> Command {
    Command::Quick(QuickCommand::LaterSet {
        account: ACCT.into(),
        conversation: conv.into(),
        message: String::new(),
        when: when.into(),
        at_ms: 0,
    })
}

fn later_list(r: &Rig) -> Vec<serde_json::Value> {
    json(&r.h.core.quick_view().later_json)
        .as_array()
        .unwrap()
        .clone()
}

fn save_bookmark(keep: bool) -> Command {
    Command::Quick(QuickCommand::BookmarkSave {
        account: ACCT.into(),
        conversation: "c2".into(),
        message: "m7".into(),
        note: "check the invoice".into(),
        tag: "Money".into(),
        keep_copy: keep,
        text: "the amount is 4711".into(),
        sender: "Demo Charlie".into(),
        sent_ms: 5,
    })
}

#[tokio::test]
async fn a_mark_with_a_reminder_is_listed_and_announced_once() {
    let r = rig("quick-remind").await;
    r.h.send(later("c2", "1h"));
    until_ok("listed", || later_list(&r).len() == 1).await;
    let l = &later_list(&r)[0];
    assert_eq!(l["dueMs"], START + HOUR);
    assert_eq!(l["due"], false);
    assert_eq!(r.h.core.quick_view().due_count, 0);
    assert_eq!(json(&r.h.core.quick_view().marks_json)["corp:p1|c2"], "set");
    // Not yet.
    r.h.core.quick_tick();
    assert!(r.sink.sent().is_empty());
    r.clock.advance(HOUR + 1_000);
    let before = r.h.core.quick_view().revision;
    r.h.core.quick_tick();
    until_ok("announced", || !r.sink.sent().is_empty()).await;
    let n = &r.sink.sent()[0];
    assert_eq!(n.title, "Demo Charlie");
    assert!(!n.body.contains("secret"));
    assert_eq!((n.account.as_str(), n.conversation.as_str()), (ACCT, "c2"));
    // The marker is due now and the view told the interface.
    let v = r.h.core.quick_view();
    assert_eq!(v.due_count, 1);
    assert!(v.revision > before);
    assert_eq!(json(&v.marks_json)["corp:p1|c2"], "due");
    // Once.
    let calls = r.sink.calls();
    r.h.core.quick_tick();
    r.h.core.quick_tick();
    assert_eq!(r.sink.calls(), calls);
}

#[tokio::test]
async fn the_reminder_follows_hide_content_pause_and_the_open_conversation() {
    let r = rig("quick-dnd").await;
    r.h.send(Command::Notify(NotifyCommand::SetHideContent {
        area: String::new(),
        on: true,
    }));
    r.h.send(later("c2", "1h"));
    r.h.send(Command::Notify(NotifyCommand::Pause("tomorrow".into())));
    until_ok("listed", || later_list(&r).len() == 1).await;
    r.clock.advance(HOUR + 1_000);
    // Paused: nothing now, and the reminder is not lost.
    r.h.core.quick_tick();
    r.h.idle().await;
    assert!(r.sink.sent().is_empty());
    r.h.send(Command::Notify(NotifyCommand::Pause("off".into())));
    r.h.idle().await;
    r.h.core.quick_tick();
    until_ok("announced", || !r.sink.sent().is_empty()).await;
    // Hide-content: no name of the conversation.
    assert_eq!(r.sink.sent()[0].title, "Reply later");
    assert_eq!(
        r.sink.sent()[0].body,
        "You asked to be reminded about this conversation."
    );
}

#[tokio::test]
async fn a_reminder_while_locked_does_not_name_the_conversation() {
    // No keyring: the marks exist nowhere else, so they stay in memory while locked.
    let r = rig_with("quick-locked-memory", false).await;
    r.h.send(later("c2", "1h"));
    until_ok("listed", || later_list(&r).len() == 1).await;
    assert_eq!(r.h.core.quick_view().status, "memory");
    r.h.core.panic_lock();
    assert!(r.h.core.is_locked());
    r.clock.advance(HOUR + 1_000);
    r.h.core.quick_tick();
    until_ok("announced", || !r.sink.sent().is_empty()).await;
    let n = &r.sink.sent()[0];
    assert_eq!(n.title, "Reply later");
    assert_eq!(n.body, "You asked to be reminded about this conversation.");
}

#[tokio::test]
async fn the_panic_lock_takes_the_marks_out_of_memory_and_the_reminder_waits_for_unlocking() {
    let r = rig("quick-locked").await;
    r.h.send(later("c2", "1h"));
    until_ok("listed", || later_list(&r).len() == 1).await;
    r.h.core.panic_lock();
    // The second step of the lock writes the marks and drops them from memory.
    until_ok("out of memory", || later_list(&r).is_empty()).await;
    r.clock.advance(HOUR + 1_000);
    r.h.core.quick_tick();
    r.h.idle().await;
    assert!(r.sink.sent().is_empty());
    r.h.send(Command::Privacy(PrivacyCommand::Unlock(Password(
        String::new(),
    ))));
    until_ok("unlocked", || !r.h.core.is_locked()).await;
    assert_eq!(later_list(&r).len(), 1);
    r.h.core.quick_tick();
    until_ok("announced", || !r.sink.sent().is_empty()).await;
    assert_eq!(r.sink.sent()[0].title, "Demo Charlie");
}

#[tokio::test]
async fn the_panic_lock_withdraws_a_reminder_that_is_on_the_screen() {
    for keyring in [true, false] {
        let r = rig_with(&format!("quick-withdraw-{keyring}"), keyring).await;
        r.h.send(later("c2", "1h"));
        until_ok("listed", || later_list(&r).len() == 1).await;
        r.clock.advance(HOUR + 1_000);
        r.h.core.quick_tick();
        until_ok("announced", || !r.sink.sent().is_empty()).await;
        assert_eq!(r.sink.sent()[0].title, "Demo Charlie");
        assert!(r.sink.withdrawn().is_empty());
        r.h.core.panic_lock();
        // Synchronously, in the first step of the lock.
        let gone = r.sink.withdrawn();
        assert!(
            gone.iter().any(|id| id == "later:corp:p1|c2"),
            "keyring {keyring}: {gone:?}"
        );
    }
}

#[tokio::test]
async fn the_panic_lock_withdraws_a_reminder_on_the_screen_that_was_snoozed_since() {
    let r = rig("quick-withdraw-snoozed").await;
    r.h.send(later("c2", "1h"));
    until_ok("listed", || later_list(&r).len() == 1).await;
    r.clock.advance(HOUR + 1_000);
    r.h.core.quick_tick();
    until_ok("announced", || !r.sink.sent().is_empty()).await;
    // Snoozed in the window: the notice with the name stays on the screen.
    r.h.send(Command::Quick(QuickCommand::LaterSnooze {
        account: ACCT.into(),
        conversation: "c2".into(),
        when: "1h".into(),
        at_ms: 0,
    }));
    until_ok("moved", || later_list(&r)[0]["due"] == false).await;
    r.h.core.panic_lock();
    let gone = r.sink.withdrawn();
    assert!(gone.iter().any(|id| id == "later:corp:p1|c2"), "{gone:?}");
}

#[tokio::test]
async fn removing_the_account_withdraws_its_reminder_on_the_screen() {
    let r = rig("quick-withdraw-removed").await;
    r.h.send(later("c2", "1h"));
    until_ok("listed", || later_list(&r).len() == 1).await;
    r.clock.advance(HOUR + 1_000);
    r.h.core.quick_tick();
    until_ok("announced", || !r.sink.sent().is_empty()).await;
    r.h.send(Command::SignOut(ACCT.into()));
    until_ok("mark gone", || later_list(&r).is_empty()).await;
    // Nothing is left that a panic lock could still find.
    let gone = r.sink.withdrawn();
    assert!(gone.iter().any(|id| id == "later:corp:p1|c2"), "{gone:?}");
}

#[tokio::test]
async fn a_conversation_that_is_open_is_not_announced() {
    let r = rig("quick-open").await;
    r.h.send(later("c1", "1h"));
    until_ok("listed", || later_list(&r).len() == 1).await;
    r.h.select(ACCT, "c1");
    r.h.send(Command::Notify(NotifyCommand::WindowActive(true)));
    r.h.idle().await;
    r.clock.advance(HOUR + 1_000);
    r.h.core.quick_tick();
    r.h.idle().await;
    assert!(r.sink.sent().is_empty());
    // The mark stays, due, and is not announced later either.
    assert_eq!(later_list(&r).len(), 1);
    r.h.send(Command::Notify(NotifyCommand::WindowActive(false)));
    r.h.idle().await;
    r.h.core.quick_tick();
    assert!(r.sink.sent().is_empty());
}

#[tokio::test]
async fn many_reminders_at_once_become_one_notice() {
    let r = rig("quick-many").await;
    for c in ["c1", "c2", "c3", "c4", "c5"] {
        r.h.send(later(c, "1h"));
    }
    until_ok("listed", || later_list(&r).len() == 5).await;
    r.clock.advance(HOUR + 1_000);
    r.h.core.quick_tick();
    until_ok("summary", || r.sink.calls() == 1).await;
    assert!(r.sink.sent()[0].body.contains('5'));
    // The panic lock takes the summary away too.
    r.h.core.panic_lock();
    assert!(r.sink.withdrawn().iter().any(|id| id == "later:summary"));
}

#[tokio::test]
async fn sending_a_reply_or_marking_done_clears_the_mark() {
    let r = rig("quick-clear").await;
    r.h.select(ACCT, "c1");
    until_ok("history", || !r.h.core.message_rows().is_empty()).await;
    r.h.send(later("c1", "none"));
    r.h.send(later("c2", "none"));
    until_ok("listed", || later_list(&r).len() == 2).await;
    r.h.send(Command::Message(MessageCommand::Send {
        account: ACCT.into(),
        conversation: "c1".into(),
        text: "on my way".into(),
        reply_to: String::new(),
        picked_json: "[]".into(),
    }));
    until_ok("cleared by the reply", || later_list(&r).len() == 1).await;
    assert_eq!(later_list(&r)[0]["convId"], "c2");
    r.h.send(Command::Quick(QuickCommand::LaterDone {
        account: ACCT.into(),
        conversation: "c2".into(),
    }));
    until_ok("done", || later_list(&r).is_empty()).await;
    assert_eq!(r.h.core.quick_later_of(ACCT, "c2"), "");
    // Marking and finishing did not read c2 on the server (c1 was opened, which reads it).
    assert!(
        !r.fake.calls().contains(&"mark_read c2".to_string()),
        "{:?}",
        r.fake.calls()
    );
}

#[tokio::test]
async fn snooze_moves_the_reminder_and_announces_again() {
    let r = rig("quick-snooze").await;
    r.h.send(later("c2", "1h"));
    until_ok("listed", || later_list(&r).len() == 1).await;
    r.clock.advance(HOUR + 1_000);
    r.h.core.quick_tick();
    until_ok("first", || r.sink.calls() == 1).await;
    r.h.send(Command::Quick(QuickCommand::LaterSnooze {
        account: ACCT.into(),
        conversation: "c2".into(),
        when: "1h".into(),
        at_ms: 0,
    }));
    until_ok("moved", || later_list(&r)[0]["due"] == false).await;
    r.clock.advance(HOUR + 1_000);
    r.h.core.quick_tick();
    until_ok("second", || r.sink.calls() == 2).await;
}

/// Passes notices on and runs a hook once, inside the first `send` (while a tick is under way).
#[derive(Default)]
struct HookSink {
    rec: RecordingSink,
    hook: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl NotificationSink for HookSink {
    fn send(&self, n: &Notification) {
        self.rec.send(n);
        let hook = self.hook.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
    }
}

#[tokio::test]
async fn a_snooze_while_the_reminder_is_announced_is_not_lost() {
    let factory = FakeFactory::new(&["p1"]);
    let keys = Arc::new(MemoryKeyStore::default());
    let clock = Arc::new(TestClock {
        now: AtomicI64::new(START),
    });
    let sink = Arc::new(HookSink::default());
    let prepare = setup(&keys, &Arc::new(RecordingSink::default()), &clock);
    let s = sink.clone();
    let h = start_with("quick-snooze-race", &factory, move |cfg, dir| {
        prepare(cfg, dir);
        cfg.notify_sink = Some(s as Arc<dyn NotificationSink>);
    });
    h.ready(&["p1"]).await;
    h.send(later("c2", "1h"));
    until_ok("listed", || !h.core.quick_view().later_json.contains("[]")).await;
    // The person snoozes it at the moment the reminder appears.
    let core = h.core.clone();
    *sink.hook.lock().unwrap() = Some(Box::new(move || {
        core.dispatch(Command::Quick(QuickCommand::LaterSnooze {
            account: ACCT.into(),
            conversation: "c2".into(),
            when: "1h".into(),
            at_ms: 0,
        }));
    }));
    clock.advance(HOUR + 1_000);
    h.core.quick_tick();
    assert_eq!(sink.rec.calls(), 1);
    // The snoozed reminder comes again when its new time is there.
    clock.advance(HOUR + 1_000);
    h.core.quick_tick();
    assert_eq!(sink.rec.calls(), 2, "the snoozed reminder was lost");
}

#[tokio::test]
async fn a_bad_time_is_refused_and_nothing_changes() {
    let r = rig("quick-badtime").await;
    r.h.send(Command::Quick(QuickCommand::LaterSet {
        account: ACCT.into(),
        conversation: "c2".into(),
        message: String::new(),
        when: "custom".into(),
        at_ms: START + 400 * 24 * HOUR,
    }));
    r.h.send(later("c2", "next-year"));
    r.h.idle().await;
    assert!(later_list(&r).is_empty());
    let v = r.h.core.quick_view();
    assert!(v.result_json.contains("quick-error"), "{}", v.result_json);
}

#[tokio::test]
async fn a_bookmark_keeps_only_a_reference_unless_a_copy_is_asked_for() {
    let r = rig("quick-bookmark").await;
    r.h.send(save_bookmark(false));
    until_ok("saved", || r.h.core.quick_view().bookmark_count == 1).await;
    let b = json(&r.h.core.quick_bookmark_of(ACCT, "c2", "m7"));
    assert_eq!(b["note"], "check the invoice");
    assert_eq!(b["tag"], "money");
    assert!(b["copy"].is_null());
    assert!(!b.to_string().contains("4711"));
    let id = b["id"].as_str().unwrap().to_string();
    // With a copy, then dropping the copy again.
    r.h.send(save_bookmark(true));
    r.h.idle().await;
    let b = json(&r.h.core.quick_bookmark_of(ACCT, "c2", "m7"));
    assert!(b.to_string().contains("4711"), "{b}");
    r.h.send(Command::Quick(QuickCommand::BookmarkDropCopy(id.clone())));
    until_ok("dropped", || {
        !r.h.core
            .quick_bookmark_of(ACCT, "c2", "m7")
            .contains("4711")
    })
    .await;
    // Search by tag and by account.
    assert_eq!(
        json(&r.h.core.quick_bookmarks("", "money", ""))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        json(&r.h.core.quick_bookmarks("", "other", ""))
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        json(&r.h.core.quick_bookmarks("", "", "corp:zz"))
            .as_array()
            .unwrap()
            .len(),
        0
    );
    r.h.send(Command::Quick(QuickCommand::BookmarkRemove(id)));
    until_ok("removed", || r.h.core.quick_view().bookmark_count == 0).await;
}

#[tokio::test]
async fn snippets_are_expanded_with_the_conversation_and_the_clock() {
    let r = rig("quick-snippet").await;
    r.h.send(Command::Quick(QuickCommand::SnippetSave {
        id: String::new(),
        name: "Hello".into(),
        abbr: String::new(),
        text: "Hi {name}, today is {date} at {time}. {{keep}}".into(),
    }));
    until_ok("saved", || {
        json(&r.h.core.quick_view().snippets_json)
            .as_array()
            .is_some_and(|a| a.len() == 1)
    })
    .await;
    let id = json(&r.h.core.quick_view().snippets_json)[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let text = r.h.core.quick_expand(&id, ACCT, "c2");
    assert!(
        text.starts_with("Hi Demo Charlie, today is 2024-01-01 at 12:00."),
        "{text}"
    );
    assert!(text.ends_with("{keep}"));
    assert_eq!(r.h.core.quick_expand("nope", ACCT, "c2"), "");
}

#[tokio::test]
async fn snippets_go_through_a_file_the_person_chose() {
    let r = rig("quick-snippet-io").await;
    for (n, a, t) in [("One", "", "first"), ("Two", "tw", "second {me}")] {
        r.h.send(Command::Quick(QuickCommand::SnippetSave {
            id: String::new(),
            name: n.into(),
            abbr: a.into(),
            text: t.into(),
        }));
    }
    until_ok("saved", || {
        json(&r.h.core.quick_view().snippets_json)
            .as_array()
            .unwrap()
            .len()
            == 2
    })
    .await;
    let file = r.h.dir.join("snippets.json");
    r.h.send(Command::Quick(QuickCommand::SnippetExport(
        file.to_string_lossy().into_owned(),
    )));
    until_ok("written", || file.exists()).await;
    let exported = std::fs::read_to_string(&file).unwrap();
    assert!(exported.contains(r#""abbr": "tw""#), "{exported}");
    for id in json(&r.h.core.quick_view().snippets_json)
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_string())
        .collect::<Vec<_>>()
    {
        r.h.send(Command::Quick(QuickCommand::SnippetRemove(id)));
    }
    until_ok("empty", || {
        json(&r.h.core.quick_view().snippets_json)
            .as_array()
            .unwrap()
            .is_empty()
    })
    .await;
    r.h.send(Command::Quick(QuickCommand::SnippetImport(
        file.to_string_lossy().into_owned(),
    )));
    until_ok("imported", || {
        json(&r.h.core.quick_view().snippets_json)
            .as_array()
            .unwrap()
            .len()
            == 2
    })
    .await;
    let abbrs: Vec<String> = json(&r.h.core.quick_view().snippets_json)
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["abbr"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(abbrs, ["", "tw"]);
    // A file that is not ours is refused and changes nothing.
    let junk = r.h.dir.join("junk.json");
    std::fs::write(&junk, b"{\"hello\": 1}").unwrap();
    r.h.send(Command::Quick(QuickCommand::SnippetImport(
        junk.to_string_lossy().into_owned(),
    )));
    r.h.idle().await;
    assert_eq!(
        json(&r.h.core.quick_view().snippets_json)
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn an_abbreviation_is_unique_and_an_import_drops_one_that_is_taken() {
    let r = rig("quick-snippet-abbr").await;
    let save = |name: &str, abbr: &str| {
        Command::Quick(QuickCommand::SnippetSave {
            id: String::new(),
            name: name.into(),
            abbr: abbr.into(),
            text: "t".into(),
        })
    };
    r.h.send(save("Greeting", "gr"));
    until_ok("saved", || {
        r.h.core
            .quick_view()
            .snippets_json
            .contains(r#""abbr":"gr""#)
    })
    .await;
    for (abbr, key) in [
        ("GR", "quick-error-abbr-taken"),
        ("g r", "quick-error-snippet-abbr-bad"),
    ] {
        r.h.send(save("Other", abbr));
        r.h.idle().await;
        let v = r.h.core.quick_view();
        assert!(v.result_json.contains(key), "{}", v.result_json);
        assert_eq!(json(&v.snippets_json).as_array().unwrap().len(), 1);
    }
    // An import whose abbreviation is taken brings the snippet without it.
    let file = r.h.dir.join("other.json");
    std::fs::write(
        &file,
        r#"{"format":"whinchat-snippets","version":1,"snippets":[{"name":"Other","abbr":"Gr","text":"x"}]}"#,
    )
    .unwrap();
    r.h.send(Command::Quick(QuickCommand::SnippetImport(
        file.to_string_lossy().into_owned(),
    )));
    until_ok("imported", || {
        json(&r.h.core.quick_view().snippets_json)
            .as_array()
            .unwrap()
            .len()
            == 2
    })
    .await;
    let list = json(&r.h.core.quick_view().snippets_json);
    assert_eq!(
        (list[1]["name"].as_str(), list[1]["abbr"].as_str()),
        (Some("Other"), Some(""))
    );
    assert!(r.h.core.quick_view().result_json.contains("\"added\":1"));
}

#[tokio::test]
async fn the_palette_lists_and_runs_commands() {
    let r = rig("quick-palette").await;
    r.h.select(ACCT, "c1");
    until_ok("selected", || !r.h.core.message_rows().is_empty()).await;
    let titles = |q: &str| -> Vec<String> {
        json(&r.h.core.quick_commands(q, 20))
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert!(titles("").contains(&"later.show".to_string()));
    assert!(titles("snip").contains(&"snippets.insert".to_string()));
    assert!(titles("zzzzqq").is_empty());
    // A command for the interface.
    r.h.send(Command::Quick(QuickCommand::RunCommand(
        "bookmarks.show".into(),
    )));
    until_ok("ui action", || {
        r.h.core.quick_view().ui_action_json.contains("bookmarks")
    })
    .await;
    let a = json(&r.h.core.quick_view().ui_action_json);
    assert_eq!(a["n"], 1);
    // The status for several accounts opens its dialog.
    assert!(titles("several").contains(&"status.shared".to_string()));
    r.h.send(Command::Quick(QuickCommand::RunCommand(
        "status.shared".into(),
    )));
    until_ok("shared status dialog", || {
        r.h.core
            .quick_view()
            .ui_action_json
            .contains("\"shared-status\"")
    })
    .await;
    // A command for the core: the pause.
    r.h.send(Command::Quick(QuickCommand::RunCommand(
        "notifications.pause".into(),
    )));
    until_ok("paused", || r.h.core.notify_view().paused_until_ms > 0).await;
    r.h.send(Command::Quick(QuickCommand::RunCommand(
        "notifications.resume".into(),
    )));
    until_ok("resumed", || r.h.core.notify_view().paused_until_ms == 0).await;
    // Unknown ids do nothing.
    r.h.send(Command::Quick(QuickCommand::RunCommand("no.such".into())));
    r.h.idle().await;
}

#[tokio::test]
async fn other_features_can_register_commands() {
    let r = rig("quick-register").await;
    let e = Entry::fixed(
        "focus.work",
        "Focus: Work",
        "profile",
        Outcome::ui("focus", "work"),
    );
    assert!(r.h.core.register_command(e.clone()));
    assert!(!r.h.core.register_command(e), "ids are unique");
    let ids: Vec<String> = json(&r.h.core.quick_commands("focus", 20))
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect();
    assert!(ids.contains(&"focus.work".to_string()), "{ids:?}");
    r.h.send(Command::Quick(QuickCommand::RunCommand(
        "focus.work".into(),
    )));
    until_ok("ran", || {
        r.h.core.quick_view().ui_action_json.contains("focus")
    })
    .await;
}

#[tokio::test]
async fn the_lists_survive_a_restart_encrypted_and_a_removed_account_takes_its_marks() {
    let r = rig("quick-restart").await;
    r.h.send(later("c2", "1h"));
    r.h.send(save_bookmark(true));
    r.h.send(Command::Quick(QuickCommand::SnippetSave {
        id: String::new(),
        name: "Sig".into(),
        abbr: "sig".into(),
        text: "Regards, {me}".into(),
    }));
    until_ok("all there", || {
        let v = r.h.core.quick_view();
        later_list(&r).len() == 1 && v.bookmark_count == 1 && v.snippets_json.contains("Sig")
    })
    .await;
    r.h.core.shutdown();
    let path = r.h.dir.join("quick.bin");
    let raw = std::fs::read(&path).unwrap();
    for word in ["Regards", "4711", "invoice", "Charlie"] {
        assert!(
            !String::from_utf8_lossy(&raw).contains(word),
            "{word} in the file"
        );
    }
    assert_eq!(r.h.core.quick_view().status, "stored");
    let (dir, keys) = (r.h.dir.clone(), r.keys.clone());
    drop(r.h);
    let factory = FakeFactory::new(&["p1"]);
    let sink = Arc::new(RecordingSink::default());
    let clock = Arc::new(TestClock {
        now: AtomicI64::new(START),
    });
    let h2 = start_in(dir, &factory, setup(&keys, &sink, &clock));
    let v = h2.core.quick_view();
    assert_eq!(v.status, "stored");
    assert_eq!(v.bookmark_count, 1);
    assert!(v.snippets_json.contains("Regards"));
    assert_eq!(json(&v.snippets_json)[0]["abbr"], "sig");
    assert!(v.later_json.contains("c2"));
}

#[tokio::test]
async fn deleting_all_local_data_removes_the_file_and_the_key() {
    let r = rig("quick-wipe").await;
    r.h.send(save_bookmark(true));
    until_ok("saved", || r.h.core.quick_view().bookmark_count == 1).await;
    r.h.core.shutdown();
    let path = r.h.dir.join("quick.bin");
    assert!(path.exists());
    assert!(r.keys.accounts().iter().any(|a| a.starts_with("quick")));
    r.h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || !path.exists()).await;
    until_ok("key gone", || {
        !r.keys.accounts().iter().any(|a| a.starts_with("quick"))
    })
    .await;
    assert_eq!(r.h.core.quick_view().bookmark_count, 0);
}

#[tokio::test]
async fn the_key_can_be_rotated_and_the_data_still_opens() {
    let r = rig("quick-rotate").await;
    r.h.send(save_bookmark(true));
    until_ok("saved", || r.h.core.quick_view().bookmark_count == 1).await;
    assert!(r.h.core.quick_rotate_key());
    r.h.core.shutdown();
    let (dir, keys) = (r.h.dir.clone(), r.keys.clone());
    drop(r.h);
    let factory = FakeFactory::new(&["p1"]);
    let sink = Arc::new(RecordingSink::default());
    let clock = Arc::new(TestClock {
        now: AtomicI64::new(START),
    });
    let h2 = start_in(dir, &factory, setup(&keys, &sink, &clock));
    assert_eq!(h2.core.quick_view().status, "stored");
    assert_eq!(h2.core.quick_view().bookmark_count, 1);
}
