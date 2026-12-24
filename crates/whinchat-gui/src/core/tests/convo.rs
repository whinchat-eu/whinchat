//! The "@ me" list in the hub: what arrives, what is muted, what the person has seen, what
//! the cache brings back, and that nothing outlives the account or the panic lock.

use super::*;
use crate::core::ConvoCommand;
use crate::core::cache::MemoryKeyStore;

fn mention(conv: &str, id: &str, text: &str, at: i64) -> Event {
    let mut m = msg(conv, id, text, false, at);
    m.mentions_me = true;
    Event::Message(m)
}

fn plain(conv: &str, id: &str, text: &str, at: i64) -> Event {
    Event::Message(msg(conv, id, text, false, at))
}

fn groups(h: &Harness) -> Vec<serde_json::Value> {
    serde_json::from_str(&h.core.convo_view().mentions_json).unwrap()
}

fn count(h: &Harness) -> i32 {
    h.core.convo_view().mentions_count
}

fn convo(h: &Harness, c: ConvoCommand) {
    h.send(Command::Convo(c));
}

#[tokio::test]
async fn only_messages_the_service_marked_are_listed_and_counted() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("convo-flag", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    // The text names the account, the service did not say so: not a mention.
    f.emit(plain("c1", "a1", "hello @Demo Alpha", 100));
    f.emit(mention("c1", "a2", "see you", 200));
    until_ok("counted", || count(&h) == 1).await;
    convo(&h, ConvoCommand::MentionsOpen);
    until_ok("listed", || groups(&h).len() == 1).await;
    let g = &groups(&h)[0];
    assert_eq!(g["convId"], "c1");
    assert_eq!(g["unseen"], 1);
    assert_eq!(g["items"].as_array().unwrap().len(), 1);
    assert_eq!(g["items"][0]["messageId"], "a2");
    // Closed: no list is built.
    convo(&h, ConvoCommand::MentionsClose);
    until_ok("closed", || h.core.convo_view().mentions_json == "[]").await;
    assert_eq!(count(&h), 1, "the badge stays");
}

#[tokio::test]
async fn groups_are_newest_first_and_seen_marks_clear_the_badge_for_good() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("convo-seen", &factory, |c, dir| {
        c.paths.drafts = Some(dir.join("drafts.bin"));
    });
    h.ready(&["p1"]).await;
    let now = crate::core::state::now_ms();
    let f = factory.fake("p1");
    f.emit(mention("c1", "x1", "older", now - 5_000));
    f.emit(mention("c2", "x2", "newer", now - 1_000));
    f.emit(mention("c1", "x3", "again", now - 4_000));
    until_ok("counted", || count(&h) == 3).await;
    convo(&h, ConvoCommand::MentionsOpen);
    until_ok("listed", || groups(&h).len() == 2).await;
    let g = groups(&h);
    assert_eq!(g[0]["convId"], "c2");
    assert_eq!(g[1]["convId"], "c1");
    assert_eq!(
        g[1]["items"][0]["messageId"], "x3",
        "newest first in a group"
    );
    convo(
        &h,
        ConvoCommand::MentionsSeen {
            account: "corp:p1".into(),
            conversation: "c1".into(),
        },
    );
    until_ok("one seen", || count(&h) == 1).await;
    convo(
        &h,
        ConvoCommand::MentionsSeen {
            account: String::new(),
            conversation: "c2".into(),
        },
    );
    until_ok("all seen", || count(&h) == 0).await;
    // The marks are ids and times, kept beside the drafts.
    let file = h.dir.join("mentions-seen.json");
    until_ok("saved", || file.is_file()).await;
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        !text.contains("newer") && !text.contains("older"),
        "no message text"
    );
    // A later mention is unseen again.
    f.emit(mention("c1", "x4", "later", now + 60_000));
    until_ok("unseen again", || count(&h) == 1).await;
}

#[tokio::test]
async fn a_seen_mark_goes_up_to_the_newest_mention_not_the_clock() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("convo-seen-clock", &factory);
    h.ready(&["p1"]).await;
    let now = crate::core::state::now_ms();
    let f = factory.fake("p1");
    f.emit(mention("c1", "z1", "old", now - 60_000));
    until_ok("counted", || count(&h) == 1).await;
    convo(
        &h,
        ConvoCommand::MentionsSeen {
            account: "corp:p1".into(),
            conversation: "c1".into(),
        },
    );
    until_ok("seen", || count(&h) == 0).await;
    // Dated after the newest seen mention but before this computer's clock (a clock that runs
    // ahead, or a late delivery): it is new to the person.
    f.emit(mention("c1", "z2", "late", now - 30_000));
    until_ok("unseen", || count(&h) == 1).await;
}

#[tokio::test]
async fn a_mention_in_the_open_conversation_is_seen_at_once() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("convo-open", &factory);
    h.ready(&["p1"]).await;
    h.select("corp:p1", "c1");
    h.idle().await;
    factory.fake("p1").emit(mention(
        "c1",
        "y1",
        "right here",
        crate::core::state::now_ms(),
    ));
    factory.fake("p1").emit(mention(
        "c2",
        "y2",
        "elsewhere",
        crate::core::state::now_ms(),
    ));
    until_ok("elsewhere counted", || count(&h) == 1).await;
    convo(&h, ConvoCommand::MentionsOpen);
    until_ok("both listed", || groups(&h).len() == 2).await;
    let open = groups(&h)
        .into_iter()
        .find(|g| g["convId"] == "c1")
        .unwrap();
    assert_eq!(open["unseen"], 0);
}

#[tokio::test]
async fn delete_all_local_data_also_forgets_what_was_seen_in_memory() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("convo-wipe", &factory, |c, dir| {
        c.paths.drafts = Some(dir.join("drafts.bin"));
    });
    h.ready(&["p1"]).await;
    h.select("corp:p1", "c1");
    h.idle().await;
    let now = crate::core::state::now_ms();
    factory
        .fake("p1")
        .emit(mention("c1", "w1", "right here", now - 1_000));
    let file = h.dir.join("mentions-seen.json");
    until_ok("saved", || {
        std::fs::read_to_string(&file).is_ok_and(|t| t.contains("corp:p1|c1"))
    })
    .await;
    convo(&h, ConvoCommand::MentionsOpen);
    h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || !h.core.snapshot().signed_in && !file.exists()).await;
    // Whatever writes the marks later (a new account, "all seen") writes nothing of the old ones.
    h.core.convo_save_seen();
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(!text.contains("corp:p1"), "{text}");
    assert_eq!(count(&h), 0);
    assert_eq!(h.core.convo_view().mentions_json, "[]");
}

#[tokio::test]
async fn a_mention_dated_far_in_the_future_does_not_hide_the_ones_that_follow() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("convo-future", &factory, |c, dir| {
        c.paths.drafts = Some(dir.join("drafts.bin"));
    });
    h.ready(&["p1"]).await;
    h.select("corp:p1", "c1");
    h.idle().await;
    let now = crate::core::state::now_ms();
    // A sender (or its server) sets the time; this one lies by a few hundred million years.
    factory
        .fake("p1")
        .emit(mention("c1", "z1", "from the future", i64::MAX / 2));
    let file = h.dir.join("mentions-seen.json");
    until_ok("saved", || file.is_file()).await;
    let marks: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let mark = marks["conversations"]["corp:p1|c1"].as_i64().unwrap();
    assert!(
        mark <= now + 6 * 60_000,
        "the mark is at most a few minutes ahead: {mark}"
    );
    // The list does not put it first for ever either.
    convo(&h, ConvoCommand::MentionsOpen);
    until_ok("listed", || groups(&h).len() == 1).await;
    let at = groups(&h)[0]["items"][0]["sentAtMs"].as_i64().unwrap();
    assert!(at <= now + 6 * 60_000, "{at}");
}

#[tokio::test]
async fn a_muted_conversation_is_listed_but_does_not_count() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        f.convs.lock().unwrap()[1].muted = true;
    }));
    let h = start("convo-muted", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    f.emit(mention("c2", "q1", "shh", 100));
    f.emit(mention("c1", "q2", "loud", 200));
    until_ok("counted", || count(&h) == 1).await;
    convo(&h, ConvoCommand::MentionsOpen);
    until_ok("listed", || groups(&h).len() == 2).await;
    let quiet = groups(&h)
        .into_iter()
        .find(|g| g["convId"] == "c2")
        .unwrap();
    assert_eq!(quiet["quiet"], true);
    assert_eq!(count(&h), 1);
}

#[tokio::test]
async fn an_edit_or_a_delete_takes_the_mention_out_and_own_messages_never_count() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("convo-edit", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    f.emit(mention("c1", "e1", "first", 100));
    f.emit(mention("c1", "e2", "second", 200));
    let mut own = msg("c1", "e3", "from me", true, 300);
    own.mentions_me = true;
    f.emit(Event::Message(own));
    until_ok("two", || count(&h) == 2).await;
    f.emit(Event::MessageEdited(msg(
        "c1",
        "e1",
        "no mention now",
        false,
        100,
    )));
    until_ok("edit took it out", || count(&h) == 1).await;
    f.emit(Event::MessageDeleted {
        conversation: ConversationId("c1".into()),
        message: MessageId("e2".into()),
    });
    until_ok("delete took it out", || count(&h) == 0).await;
}

#[tokio::test]
async fn signing_out_forgets_the_mentions_of_the_account() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("convo-forget", &factory);
    h.ready(&["p1", "p2"]).await;
    factory.fake("p1").emit(mention("c1", "f1", "one", 100));
    factory.fake("p2").emit(mention("c1", "f2", "two", 200));
    until_ok("both", || count(&h) == 2).await;
    h.send(Command::SignOut("corp:p1".into()));
    until_ok("one left", || count(&h) == 1).await;
    convo(&h, ConvoCommand::MentionsOpen);
    until_ok("listed", || groups(&h).len() == 1).await;
    assert_eq!(groups(&h)[0]["accountId"], "corp:p2");
}

#[tokio::test]
async fn the_cache_brings_the_mentions_back_without_the_service() {
    let keys = Arc::new(MemoryKeyStore::default());
    let dir = temp_dir("convo-cache");
    let with = |keys: &Arc<MemoryKeyStore>| {
        let keys = keys.clone();
        move |cfg: &mut CoreConfig, d: &std::path::Path| {
            cfg.paths.cache_dir = Some(d.join("data").join("cache"));
            cfg.key_store = Some(keys);
        }
    };
    let now = crate::core::state::now_ms();
    let first = FakeFactory::new(&["p1"]);
    *first.setup.lock().unwrap() = Some(Box::new(move |f: &Fake| {
        let mut m = msg("c1", "m1", "ask @me", false, now - 30_000);
        m.mentions_me = true;
        *f.history.lock().unwrap() = HashMap::from([("c1".to_string(), vec![m])]);
    }));
    let h = start_in(dir.clone(), &first, with(&keys));
    h.ready(&["p1"]).await;
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 1).await;
    h.core.shutdown();
    until_ok("on disk", || {
        dir.join("data").join("cache").join("corp%3Ap1").is_dir()
    })
    .await;
    drop(h);

    // The next start: the service cannot be reached; the list still has the mention.
    let second = FakeFactory::new(&["p1"]);
    *second.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        *f.convs_error.lock().unwrap() = Some(ErrorKind::Network);
        *f.messages_error.lock().unwrap() = Some(ErrorKind::Network);
    }));
    let h = start_in(dir, &second, with(&keys));
    convo(&h, ConvoCommand::MentionsOpen);
    until_ok("from the cache", || {
        groups(&h)
            .first()
            .is_some_and(|g| g["items"][0]["messageId"] == "m1")
    })
    .await;
}

// ---- pinned messages ----

fn caps_with(f: impl Fn(&mut Capabilities) + Send + 'static) -> Box<dyn Fn(&Fake) + Send> {
    Box::new(move |fake: &Fake| f(&mut fake.caps.lock().unwrap()))
}

fn pinned(h: &Harness, conv: &str) -> Vec<serde_json::Value> {
    let map: serde_json::Value = serde_json::from_str(&h.core.convo_view().pinned_json).unwrap();
    map[format!("corp:p1|{conv}")]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn pinning_lists_and_unpinning_follow_the_backend() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(caps_with(|c| c.pins = true));
    let h = start("convo-pins", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    convo(
        &h,
        ConvoCommand::PinsLoad {
            account: "corp:p1".into(),
            conversation: "c1".into(),
        },
    );
    until_ok("asked", || f.calls().contains(&"pinned c1".to_string())).await;
    assert!(pinned(&h, "c1").is_empty());
    convo(
        &h,
        ConvoCommand::Pin {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            message: "m2".into(),
        },
    );
    until_ok("pinned", || pinned(&h, "c1").len() == 1).await;
    let row = &pinned(&h, "c1")[0];
    assert_eq!(row["id"], "m2");
    assert_eq!(row["preview"], "two");
    assert!(f.calls().contains(&"pin c1 m2".to_string()));
    // The service tells that the pins changed (someone else pinned): the list is fetched again.
    f.pinned
        .lock()
        .unwrap()
        .push(msg("c1", "m1", "one", false, 10));
    f.emit(Event::PinsChanged {
        conversation: ConversationId("c1".into()),
        pinned: vec![MessageId("m2".into()), MessageId("m1".into())],
    });
    until_ok("both", || pinned(&h, "c1").len() == 2).await;
    convo(
        &h,
        ConvoCommand::Unpin {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            message: "m2".into(),
        },
    );
    until_ok("one left", || pinned(&h, "c1").len() == 1).await;
    assert_eq!(pinned(&h, "c1")[0]["id"], "m1");
    // A conversation that is not watched is not fetched for a change.
    let before = f.calls().iter().filter(|c| c.starts_with("pinned")).count();
    f.emit(Event::PinsChanged {
        conversation: ConversationId("c2".into()),
        pinned: vec![],
    });
    h.idle().await;
    let after = f.calls().iter().filter(|c| c.starts_with("pinned")).count();
    assert_eq!(before, after);
}

#[tokio::test]
async fn an_account_without_pins_gets_no_calls_and_a_failure_shows_the_error() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("convo-nopins", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    for c in [
        ConvoCommand::PinsLoad {
            account: "corp:p1".into(),
            conversation: "c1".into(),
        },
        ConvoCommand::Pin {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            message: "m1".into(),
        },
        ConvoCommand::Unpin {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            message: "m1".into(),
        },
    ] {
        convo(&h, c);
    }
    h.idle().await;
    assert!(
        !f.calls()
            .iter()
            .any(|c| c.starts_with("pin") || c.starts_with("unpin")),
        "{:?}",
        f.calls()
    );
    assert!(pinned(&h, "c1").is_empty());
}

#[tokio::test]
async fn a_refusal_of_the_service_is_shown_as_the_error() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(caps_with(|c| c.pins = true));
    let h = start("convo-pin-refused", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    *f.action_error.lock().unwrap() = Some(ErrorKind::PermissionDenied);
    convo(
        &h,
        ConvoCommand::Pin {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            message: "m1".into(),
        },
    );
    until_ok("error", || !h.core.snapshot().error_text.is_empty()).await;
}

// ---- threads ----

fn in_thread(conv: &str, id: &str, text: &str, root: &str, at: i64) -> Message {
    let mut m = msg(conv, id, text, false, at);
    m.thread_root = Some(MessageId(root.into()));
    m
}

fn thread(h: &Harness) -> Option<serde_json::Value> {
    let t = h.core.convo_view().thread_json;
    (!t.is_empty()).then(|| serde_json::from_str(&t).unwrap())
}

#[tokio::test]
async fn a_thread_shows_its_root_and_answers_and_the_root_counts_them() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        f.caps.lock().unwrap().threads = true;
        f.history.lock().unwrap().insert(
            "c1".to_string(),
            vec![
                msg("c1", "m1", "the root", false, 10),
                in_thread("c1", "t1", "first answer", "m1", 20),
                msg("c1", "m9", "elsewhere", false, 25),
                in_thread("c1", "t2", "second answer", "m1", 30),
            ],
        );
    }));
    let h = start("convo-thread", &factory);
    h.ready(&["p1"]).await;
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 4).await;
    let rows = h.core.message_rows();
    let root: serde_json::Value = serde_json::from_str(&rows[0].convo_json).unwrap();
    assert_eq!(root["replies"], 2);
    let answer: serde_json::Value = serde_json::from_str(&rows[1].convo_json).unwrap();
    assert_eq!(answer["threadRoot"], "m1");
    assert_eq!(rows[2].convo_json, "", "a plain message has none");
    assert!(thread(&h).is_none());
    convo(
        &h,
        ConvoCommand::ThreadOpen {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            root: "m1".into(),
        },
    );
    until_ok("open", || thread(&h).is_some()).await;
    let t = thread(&h).unwrap();
    assert_eq!(t["root"]["text"], "the root");
    assert_eq!(t["count"], 2);
    assert_eq!(t["replies"][0]["id"], "t1");
    assert_eq!(t["replies"][1]["id"], "t2");
    // A live answer joins the open thread.
    factory
        .fake("p1")
        .emit(Event::Message(in_thread("c1", "t3", "live", "m1", 40)));
    until_ok("live", || thread(&h).is_some_and(|t| t["count"] == 3)).await;
    convo(&h, ConvoCommand::ThreadClose);
    until_ok("closed", || thread(&h).is_none()).await;
}

#[tokio::test]
async fn a_thread_answer_goes_into_the_thread_and_shows_at_once() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(caps_with(|c| c.threads = true));
    let h = start("convo-thread-send", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 2).await;
    convo(
        &h,
        ConvoCommand::ThreadOpen {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            root: "m1".into(),
        },
    );
    until_ok("open", || thread(&h).is_some()).await;
    convo(
        &h,
        ConvoCommand::SendInThread {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            root: "m1".into(),
            text: "  in the thread ".into(),
            picked_json: "[]".into(),
        },
    );
    until_ok("sent", || {
        f.calls()
            .contains(&"thread c1 m1 in the thread".to_string())
    })
    .await;
    until_ok("shown", || thread(&h).is_some_and(|t| t["count"] == 1)).await;
    assert_eq!(thread(&h).unwrap()["replies"][0]["fromMe"], true);
}

#[tokio::test]
async fn the_thread_panel_hides_while_its_conversation_is_not_shown() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(caps_with(|c| c.threads = true));
    let h = start("convo-thread-away", &factory);
    h.ready(&["p1"]).await;
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 2).await;
    convo(
        &h,
        ConvoCommand::ThreadOpen {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            root: "m1".into(),
        },
    );
    until_ok("open", || thread(&h).is_some()).await;
    // Another conversation: an answer typed in the panel could not be sent, so it is not there.
    h.select("corp:p1", "c2");
    until_ok("hidden", || thread(&h).is_none()).await;
    h.select("corp:p1", "c1");
    until_ok("back", || thread(&h).is_some()).await;
}

#[tokio::test]
async fn without_threads_the_answer_is_a_plain_quote_and_no_thread_opens() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(caps_with(|c| c.replies = true));
    let h = start("convo-nothread", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 2).await;
    convo(
        &h,
        ConvoCommand::ThreadOpen {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            root: "m1".into(),
        },
    );
    convo(
        &h,
        ConvoCommand::SendInThread {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            root: "m1".into(),
            text: "answer".into(),
            picked_json: "[]".into(),
        },
    );
    until_ok("quoted", || {
        f.calls()
            .contains(&"send_with c1 reply=m1 mentions= answer".to_string())
    })
    .await;
    assert!(thread(&h).is_none(), "the panel does not open");
    assert!(!f.calls().iter().any(|c| c.starts_with("thread")));
}

#[tokio::test]
async fn the_panic_lock_and_a_removed_account_close_the_panel_and_forget_the_pins() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(caps_with(|c| {
        c.threads = true;
        c.pins = true;
    }));
    let h = start("convo-forget-pins", &factory);
    h.ready(&["p1"]).await;
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 2).await;
    convo(
        &h,
        ConvoCommand::ThreadOpen {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            root: "m1".into(),
        },
    );
    convo(
        &h,
        ConvoCommand::PinsLoad {
            account: "corp:p1".into(),
            conversation: "c1".into(),
        },
    );
    until_ok("open", || thread(&h).is_some()).await;
    until_ok("watched", || {
        h.core.convo_view().pinned_json.contains("corp:p1|c1")
    })
    .await;
    h.send(Command::SignOut("corp:p1".into()));
    until_ok("gone", || {
        thread(&h).is_none() && h.core.convo_view().pinned_json == "{}"
    })
    .await;
}

// ---- polls ----

fn poll_msg(id: &str, from_me: bool, multiple: bool) -> Message {
    let mut m = msg("c1", id, "Lunch?", from_me, 10);
    let option = |i: &str, text: &str, votes: u32| whinchat_protocol::PollOption {
        id: i.into(),
        text: text.into(),
        votes,
        mine: false,
    };
    m.poll = Some(whinchat_protocol::Poll {
        question: "Lunch?".into(),
        options: vec![option("0", "Soup", 2), option("1", "Salad", 1)],
        multiple,
        closed: false,
    });
    m
}

fn poll_of(h: &Harness, id: &str) -> serde_json::Value {
    let row = h
        .core
        .message_rows()
        .into_iter()
        .find(|r| r.id == id)
        .unwrap();
    serde_json::from_str::<serde_json::Value>(&row.convo_json).unwrap()["poll"].clone()
}

fn vote(h: &Harness, id: &str, options: &[&str]) {
    convo(
        h,
        ConvoCommand::PollVote {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            message: id.into(),
            options: options.iter().map(ToString::to_string).collect(),
        },
    );
}

fn with_poll(multiple: bool, from_me: bool) -> Box<dyn Fn(&Fake) + Send> {
    Box::new(move |f: &Fake| {
        f.caps.lock().unwrap().polls = true;
        f.history
            .lock()
            .unwrap()
            .insert("c1".to_string(), vec![poll_msg("p1", from_me, multiple)]);
    })
}

#[tokio::test]
async fn a_vote_shows_at_once_goes_to_the_service_and_its_state_replaces_it() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(with_poll(false, false));
    let h = start("convo-poll-vote", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 1).await;
    assert_eq!(poll_of(&h, "p1")["total"], 3);
    vote(&h, "p1", &["1"]);
    until_ok("sent", || f.calls().contains(&"vote c1 p1 1".to_string())).await;
    until_ok("shown", || poll_of(&h, "p1")["options"][1]["mine"] == true).await;
    let p = poll_of(&h, "p1");
    assert_eq!(p["options"][1]["votes"], 2);
    assert_eq!(p["total"], 4);
    // Somebody else votes: the service's state replaces ours.
    let mut other = poll_msg("p1", false, false).poll.unwrap();
    other.options[0].votes = 5;
    f.emit(Event::PollChanged {
        conversation: ConversationId("c1".into()),
        message: MessageId("p1".into()),
        poll: other,
    });
    until_ok("event", || poll_of(&h, "p1")["options"][0]["votes"] == 5).await;
    assert_eq!(poll_of(&h, "p1")["options"][1]["mine"], false);
    // Withdrawing sends an empty list.
    vote(&h, "p1", &[]);
    until_ok("withdrawn", || {
        f.calls().contains(&"vote c1 p1 ".to_string())
    })
    .await;
}

#[tokio::test]
async fn an_impossible_vote_is_not_sent_and_a_refused_one_is_taken_back() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(with_poll(false, false));
    let h = start("convo-poll-refused", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 1).await;
    // Two answers to a single-choice poll, an option that is not there, a message without poll.
    vote(&h, "p1", &["0", "1"]);
    vote(&h, "p1", &["7"]);
    vote(&h, "nope", &["0"]);
    h.idle().await;
    assert!(
        !f.calls().iter().any(|c| c.starts_with("vote")),
        "{:?}",
        f.calls()
    );
    // The service refuses: the old counts come back and the error shows.
    *f.action_error.lock().unwrap() = Some(ErrorKind::Conflict);
    vote(&h, "p1", &["0"]);
    until_ok("error", || !h.core.snapshot().error_text.is_empty()).await;
    until_ok("back", || {
        let p = poll_of(&h, "p1");
        p["options"][0]["mine"] == false && p["options"][0]["votes"] == 2
    })
    .await;
}

#[tokio::test]
async fn a_poll_is_created_trimmed_and_checked_and_only_the_author_closes_one() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(with_poll(false, false));
    let h = start("convo-poll-create", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 1).await;
    let create = |q: &str, options: &[&str]| {
        convo(
            &h,
            ConvoCommand::PollCreate {
                account: "corp:p1".into(),
                conversation: "c1".into(),
                question: q.into(),
                options: options.iter().map(ToString::to_string).collect(),
                multiple: true,
            },
        );
    };
    create(" Tea? ", &["Yes ", " No"]);
    until_ok("created", || {
        f.calls().contains(&"poll c1 Tea? Yes/No true".to_string())
    })
    .await;
    // One option, twice the same, no question: nothing goes out and the error shows.
    let before = f.calls().len();
    create("Q", &["only"]);
    until_ok("error", || !h.core.snapshot().error_text.is_empty()).await;
    create("Q", &["a", "a "]);
    create("  ", &["a", "b"]);
    h.idle().await;
    assert_eq!(f.calls().len(), before);
    // The poll of somebody else cannot be closed from here.
    convo(
        &h,
        ConvoCommand::PollClose {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            message: "p1".into(),
        },
    );
    h.idle().await;
    assert!(!f.calls().iter().any(|c| c.starts_with("close")));
}

#[tokio::test]
async fn the_author_closes_a_poll_and_an_account_without_polls_gets_no_calls() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(with_poll(true, true));
    let h = start("convo-poll-close", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 1).await;
    let close = || {
        convo(
            &h,
            ConvoCommand::PollClose {
                account: "corp:p1".into(),
                conversation: "c1".into(),
                message: "p1".into(),
            },
        );
    };
    close();
    until_ok("closed", || f.calls().contains(&"close c1 p1".to_string())).await;
    let mut done = poll_msg("p1", true, true).poll.unwrap();
    done.closed = true;
    f.emit(Event::PollChanged {
        conversation: ConversationId("c1".into()),
        message: MessageId("p1".into()),
        poll: done,
    });
    until_ok("shown closed", || poll_of(&h, "p1")["closed"] == true).await;
    // A closed poll takes no vote and is not closed twice.
    let n = f.calls().len();
    vote(&h, "p1", &["0"]);
    close();
    h.idle().await;
    assert_eq!(f.calls().len(), n);

    let factory = FakeFactory::new(&["p1"]);
    let h = start("convo-nopolls", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    vote(&h, "p1", &["0"]);
    convo(
        &h,
        ConvoCommand::PollCreate {
            account: "corp:p1".into(),
            conversation: "c1".into(),
            question: "Q".into(),
            options: vec!["a".into(), "b".into()],
            multiple: false,
        },
    );
    h.idle().await;
    assert!(
        !f.calls()
            .iter()
            .any(|c| c.starts_with("vote") || c.starts_with("poll")),
        "{:?}",
        f.calls()
    );
}

#[tokio::test]
async fn a_poll_is_not_sent_in_a_conversation_that_is_meant_to_be_encrypted() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(with_poll(false, false));
    let h = start("convo-poll-pgp", &factory);
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 1).await;
    let create = || {
        convo(
            &h,
            ConvoCommand::PollCreate {
                account: "corp:p1".into(),
                conversation: "c1".into(),
                question: "Tea?".into(),
                options: vec!["Yes".into(), "No".into()],
                multiple: false,
            },
        );
    };
    // Encryption is on for this conversation: the question and the answers would be plain text.
    let pgp = h.core.pgp();
    pgp.set_enabled(true);
    pgp.set_conv(
        &crate::core::state::conv_key("corp:p1", "c1"),
        true,
        &[],
        None,
    );
    create();
    until_ok("error", || !h.core.snapshot().error_text.is_empty()).await;
    h.idle().await;
    assert!(
        !f.calls().iter().any(|c| c.starts_with("poll")),
        "{:?}",
        f.calls()
    );
    // Switched off for the conversation, the same poll goes out.
    pgp.set_conv(
        &crate::core::state::conv_key("corp:p1", "c1"),
        false,
        &[],
        None,
    );
    create();
    until_ok("created", || {
        f.calls().contains(&"poll c1 Tea? Yes/No false".to_string())
    })
    .await;
}
