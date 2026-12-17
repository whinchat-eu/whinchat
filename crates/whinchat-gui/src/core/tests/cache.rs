//! The message cache in the hub: what is stored, what an account that is not connected
//! shows, the search, the settings and the deletion. Never the real keyring.

use super::*;
use crate::core::cache::{Cache, Config, DataKey, KeyRecord, KeyStore, MemoryKeyStore};

fn with_cache(
    keys: &Arc<MemoryKeyStore>,
) -> impl FnOnce(&mut CoreConfig, &std::path::Path) + use<> {
    let keys = keys.clone();
    move |cfg, dir| {
        cfg.paths.cache_dir = Some(dir.join("data").join("cache"));
        cfg.key_store = Some(keys);
    }
}

fn cache_dir(h: &Harness) -> PathBuf {
    h.dir.join("data").join("cache")
}

/// A cache of its own over the files of the run: what is on disk, read back.
fn read_back(h: &Harness, keys: &Arc<MemoryKeyStore>) -> Cache {
    h.core.shutdown();
    let c = Cache::new(Config::new(cache_dir(h), keys.clone()));
    c.load_all();
    c
}

fn texts(c: &Cache, account: &str, conv: &str) -> Vec<String> {
    c.messages(account, conv, 100)
        .into_iter()
        .map(|m| m.text)
        .collect()
}

/// Conversations and messages from a minute ago: the retention keeps only recent ones.
fn fresh(f: &Fake) {
    let now = crate::core::state::now_ms();
    *f.convs.lock().unwrap() = vec![
        conv("c1", "Demo Bravo", Some(now - 20_000)),
        conv("c2", "Demo Charlie", Some(now - 10_000)),
    ];
    *f.history.lock().unwrap() = HashMap::from([(
        "c1".to_string(),
        vec![
            msg("c1", "m1", "one", false, now - 30_000),
            msg("c1", "m2", "two", true, now - 20_000),
        ],
    )]);
}

fn factory(profiles: &[&str]) -> Arc<FakeFactory> {
    let f = FakeFactory::new(profiles);
    *f.setup.lock().unwrap() = Some(Box::new(fresh));
    f
}

async fn open_c1(h: &Harness, account: &str, rows: usize) {
    h.select(account, "c1");
    until_ok("history", || h.core.message_rows().len() == rows).await;
}

#[tokio::test]
async fn nothing_is_cached_without_a_key_store() {
    let factory = factory(&["p1"]);
    let h = start("cache-none", &factory);
    h.ready(&["p1"]).await;
    open_c1(&h, "corp:p1", 2).await;
    assert!(!h.dir.join("data").exists());
    let json: serde_json::Value = serde_json::from_str(&h.core.snapshot().cache_json).unwrap();
    assert_eq!(json["available"], false);
    h.send(Command::Search {
        query: "one".into(),
        filters: "{}".into(),
    });
    h.idle().await;
    assert_eq!(h.core.snapshot().search_json, "");
}

#[tokio::test]
async fn history_and_conversations_are_stored_encrypted_and_events_are_mirrored() {
    let keys = Arc::new(MemoryKeyStore::default());
    let factory = factory(&["p1"]);
    let h = start_with("cache-store", &factory, with_cache(&keys));
    h.ready(&["p1"]).await;
    open_c1(&h, "corp:p1", 2).await;
    let f = factory.fake("p1");
    let now = crate::core::state::now_ms();
    f.emit(Event::Message(msg("c1", "m3", "three", false, now)));
    let mut edited = msg("c1", "m1", "one, edited", false, now - 30_000);
    edited.edited = true;
    f.emit(Event::MessageEdited(edited));
    f.emit(Event::MessageDeleted {
        conversation: ConversationId("c1".into()),
        message: MessageId("m2".into()),
    });
    until_ok("events shown", || {
        let rows = h.core.message_rows();
        rows.len() == 2 && rows[0].text == "one, edited" && rows[1].text == "three"
    })
    .await;
    let c = read_back(&h, &keys);
    assert_eq!(texts(&c, "corp:p1", "c1"), ["one, edited", "three"]);
    assert_eq!(c.conversations("corp:p1").len(), 2);
    assert_eq!(keys.accounts(), ["corp:p1"]);
    // Nothing readable on disk.
    for e in std::fs::read_dir(cache_dir(&h).join("corp%3Ap1"))
        .unwrap()
        .flatten()
    {
        let raw = String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).into_owned();
        assert!(!raw.contains("three") && !raw.contains("Demo Bravo"));
    }
}

#[tokio::test]
async fn an_account_that_is_not_connected_reads_from_the_cache_and_merges_after_reconnect() {
    let keys = Arc::new(MemoryKeyStore::default());
    let dir = temp_dir("cache-offline");
    let first = factory(&["p1"]);
    let h = start_in(dir.clone(), &first, with_cache(&keys));
    h.ready(&["p1"]).await;
    open_c1(&h, "corp:p1", 2).await;
    h.core.shutdown();
    until_ok("on disk", || cache_dir(&h).join("corp%3Ap1").is_dir()).await;
    drop(h);

    // The next start: the service cannot be reached.
    let second = factory(&["p1"]);
    *second.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        fresh(f);
        *f.convs_error.lock().unwrap() = Some(ErrorKind::Network);
        *f.messages_error.lock().unwrap() = Some(ErrorKind::Network);
        f.history.lock().unwrap().get_mut("c1").unwrap().push(msg(
            "c1",
            "m3",
            "three",
            false,
            crate::core::state::now_ms(),
        ));
    }));
    let h = start_in(dir, &second, with_cache(&keys));
    until_ok("offline list", || {
        h.core
            .accounts_rows()
            .first()
            .is_some_and(|a| a.state == "offline")
            && h.core.conversation_rows().len() == 2
    })
    .await;
    assert_eq!(h.core.conversation_rows()[0].title, "Demo Charlie");
    h.select("corp:p1", "c1");
    until_ok("cached history", || h.core.message_rows().len() == 2).await;
    let rows = h.core.message_rows();
    assert!(rows.iter().all(|r| r.cached), "marked as from the cache");
    assert_eq!(rows[1].text, "two");
    assert_eq!(h.core.snapshot().current_account_state, "offline");

    // Back online: the service answers, the history is merged by id.
    let f = second.fake("p1");
    until_ok("events", || f.has_events()).await;
    *f.convs_error.lock().unwrap() = None;
    *f.messages_error.lock().unwrap() = None;
    f.emit(Event::Connection(ConnectionState::Connected));
    until_ok("merged", || {
        let rows = h.core.message_rows();
        rows.len() == 3 && rows.iter().all(|r| !r.cached)
    })
    .await;
    let ids: Vec<String> = h.core.message_rows().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, ["m1", "m2", "m3"], "no duplicates, in order");
}

#[tokio::test]
async fn the_search_spans_the_cache_and_a_hit_opens_its_conversation_at_the_message() {
    let keys = Arc::new(MemoryKeyStore::default());
    let factory = factory(&["p1"]);
    let h = start_with("cache-search", &factory, with_cache(&keys));
    h.ready(&["p1"]).await;
    open_c1(&h, "corp:p1", 2).await;
    let mut json = serde_json::Value::Null;
    let end = std::time::Instant::now() + super::WAIT;
    while std::time::Instant::now() < end {
        h.send(Command::Search {
            query: "TWO".into(),
            filters: "{}".into(),
        });
        tokio::time::sleep(Duration::from_millis(5)).await;
        json = serde_json::from_str(&h.core.snapshot().search_json).unwrap_or_default();
        if json["hits"].as_array().is_some_and(|a| !a.is_empty()) {
            break;
        }
    }
    let hit = &json["hits"][0];
    assert_eq!(
        (
            hit["accountId"].as_str(),
            hit["convId"].as_str(),
            hit["messageId"].as_str()
        ),
        (Some("corp:p1"), Some("c1"), Some("m2"))
    );
    assert_eq!(hit["convTitle"], "Demo Bravo");
    assert!(hit["snippet"].as_str().unwrap().contains("<b>two</b>"));
    // Two letters are no search.
    h.send(Command::Search {
        query: "tw".into(),
        filters: "{}".into(),
    });
    until_ok("cleared", || h.core.snapshot().search_json.is_empty()).await;
    // A filter that excludes the account.
    for _ in 0..40 {
        h.send(Command::Search {
            query: "two".into(),
            filters: r#"{"accounts":["nobody"]}"#.into(),
        });
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    until_ok("no hits", || {
        serde_json::from_str::<serde_json::Value>(&h.core.snapshot().search_json)
            .is_ok_and(|j| j["hits"].as_array().is_some_and(Vec::is_empty))
    })
    .await;
    // Open the message: another conversation is selected first.
    h.select("corp:p1", "c2");
    until_ok("c2", || h.core.snapshot().current_conv_id == "c2").await;
    h.send(Command::OpenMessage {
        account: "corp:p1".into(),
        conversation: "c1".into(),
        message: "m2".into(),
    });
    until_ok("opened", || {
        let s = h.core.snapshot();
        s.current_conv_id == "c1"
            && s.jump_message == "m2"
            && h.core.message_rows().iter().any(|r| r.id == "m2")
    })
    .await;
    h.send(Command::ClearJump);
    until_ok("jump done", || h.core.snapshot().jump_message.is_empty()).await;
    // Selecting a conversation by hand drops a pending jump.
    h.send(Command::OpenMessage {
        account: "corp:p1".into(),
        conversation: "c1".into(),
        message: "m1".into(),
    });
    until_ok("jump", || h.core.snapshot().jump_message == "m1").await;
    h.select("corp:p1", "c2");
    until_ok("dropped", || h.core.snapshot().jump_message.is_empty()).await;
}

#[tokio::test]
async fn retention_and_clearing_work_from_the_settings_commands() {
    let keys = Arc::new(MemoryKeyStore::default());
    let factory = factory(&["p1"]);
    let h = start_with("cache-settings", &factory, with_cache(&keys));
    h.ready(&["p1"]).await;
    open_c1(&h, "corp:p1", 2).await;
    h.core.shutdown();
    let state = |h: &Harness| -> serde_json::Value {
        let j: serde_json::Value =
            serde_json::from_str(&h.core.snapshot().cache_json).unwrap_or_default();
        j["accounts"][0].clone()
    };
    h.send(Command::RefreshCache);
    until_ok("view", || state(&h)["messages"] == 2).await;
    assert_eq!(state(&h)["retention"], "30d");
    assert!(state(&h)["bytes"].as_u64().unwrap() > 0);
    h.send(Command::SetCacheRetention("corp:p1".into(), "7d".into()));
    until_ok("7d", || state(&h)["retention"] == "7d").await;
    // An unknown name and an unknown account change nothing.
    h.send(Command::SetCacheRetention("corp:p1".into(), "3d".into()));
    h.send(Command::SetCacheRetention("nobody".into(), "off".into()));
    h.send(Command::ClearCache("corp:p1".into()));
    until_ok("cleared", || {
        state(&h)["messages"] == 0 && keys.accounts().is_empty()
    })
    .await;
    assert_eq!(state(&h)["retention"], "7d");
    open_c1(&h, "corp:p1", 2).await;
    h.send(Command::SetCacheRetention("corp:p1".into(), "off".into()));
    until_ok("off", || state(&h)["state"] == "off").await;
    assert!(!cache_dir(&h).join("corp%3Ap1").exists());
    h.send(Command::ClearAllCaches);
    h.idle().await;
}

#[tokio::test]
async fn signing_out_removes_the_cache_and_the_key() {
    let keys = Arc::new(MemoryKeyStore::default());
    let factory = factory(&["p1", "p2"]);
    let h = start_with("cache-signout", &factory, with_cache(&keys));
    h.ready(&["p1", "p2"]).await;
    open_c1(&h, "corp:p1", 2).await;
    h.core.shutdown();
    until_ok("keys", || keys.accounts() == ["corp:p1", "corp:p2"]).await;
    h.send(Command::SignOut("corp:p1".into()));
    until_ok("gone", || keys.accounts() == ["corp:p2"]).await;
    h.core.shutdown();
    assert!(!cache_dir(&h).join("corp%3Ap1").exists());
    assert!(
        cache_dir(&h).join("corp%3Ap2").exists(),
        "the other account keeps its cache"
    );
}

#[tokio::test]
async fn delete_all_removes_every_cache_and_every_key_also_of_accounts_that_are_gone() {
    let keys = Arc::new(MemoryKeyStore::default());
    let factory = factory(&["p1"]);
    let h = start_with("cache-wipe", &factory, with_cache(&keys));
    h.ready(&["p1"]).await;
    open_c1(&h, "corp:p1", 2).await;
    h.core.shutdown();
    // An account the person removed long ago, whose key was left behind, and a cache of one
    // that is not known to the store any more.
    keys.store(
        "corp:old",
        &KeyRecord {
            key: DataKey::generate().unwrap(),
            counter: 0,
        },
    )
    .unwrap();
    let stray = Cache::new(Config::new(cache_dir(&h), keys.clone()));
    stray.store_messages("corp:stray", &[msg("c9", "x", "stray text", false, 5)]);
    assert!(cache_dir(&h).join("corp%3Astray").is_dir());
    assert_eq!(keys.accounts().len(), 3);
    h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || {
        !h.core.snapshot().signed_in && !cache_dir(&h).exists()
    })
    .await;
    assert!(
        keys.accounts() == ["corp:old"] || keys.accounts().is_empty(),
        "{:?}",
        keys.accounts()
    );
}
