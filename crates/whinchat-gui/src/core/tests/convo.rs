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
