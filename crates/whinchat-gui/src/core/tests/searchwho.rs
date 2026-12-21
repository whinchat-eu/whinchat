//! The global search with people, dates and attachments over two accounts, the list of
//! people the picker shows (joined by the contact book), and the jump to an old message.
//! Never the real keyring: the cache runs on an in-memory key store.

use super::*;
use crate::core::cache::MemoryKeyStore;

fn with_cache(
    keys: &Arc<MemoryKeyStore>,
) -> impl FnOnce(&mut CoreConfig, &std::path::Path) + use<> {
    let keys = keys.clone();
    move |cfg, dir| {
        cfg.paths.cache_dir = Some(dir.join("data").join("cache"));
        cfg.paths.contacts = Some(dir.join("contacts.bin"));
        cfg.key_store = Some(keys);
    }
}

const DAY: i64 = 86_400_000;

fn wmsg(id: &str, text: &str, who: (&str, &str), age_ms: i64, files: &[&str]) -> Message {
    Message {
        id: MessageId(id.into()),
        conversation: ConversationId("c1".into()),
        sender: Sender {
            id: Some(AccountId(who.1.into())),
            name: who.0.into(),
        },
        text: text.into(),
        sent_at_ms: Some(crate::core::state::now_ms() - age_ms),
        attachments: files.iter().map(|f| (*f).to_string()).collect(),
        ..Default::default()
    }
}

/// Both accounts have the group "Team" with writers of their own ids.
fn two_accounts() -> Arc<FakeFactory> {
    let f = FakeFactory::new(&["p1", "p2"]);
    *f.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        let now = crate::core::state::now_ms();
        *f.convs.lock().unwrap() = vec![Conversation {
            kind: ConversationKind::Group,
            ..conv("c1", "Team", Some(now))
        }];
        let ada = ("Ada Lovelace", "u-ada");
        let list = if f.profile == "p1" {
            vec![
                wmsg("m1", "budget plan", ada, 10 * DAY, &[]),
                wmsg(
                    "m2",
                    "budget sheet",
                    ("Grace Hopper", "u-grace"),
                    2 * DAY,
                    &["sheet.pdf"],
                ),
            ]
        } else {
            vec![
                wmsg("m1", "budget again", ada, 5 * DAY, &[]),
                wmsg(
                    "m2",
                    "budget photo",
                    ("Grace Hopper", "g-2"),
                    DAY,
                    &["p.png"],
                ),
            ]
        };
        *f.history.lock().unwrap() = HashMap::from([("c1".to_string(), list)]);
    }));
    f
}

/// Runs a search and waits for the answer to this query and these filters.
async fn found(h: &Harness, filters: &str) -> Vec<String> {
    let end = std::time::Instant::now() + super::WAIT;
    loop {
        h.send(Command::Search {
            query: "budget".into(),
            filters: filters.into(),
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        let json: serde_json::Value =
            serde_json::from_str(&h.core.snapshot().search_json).unwrap_or_default();
        if json["building"] == false && json["hits"].is_array() {
            let mut ids: Vec<String> = json["hits"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| {
                    format!(
                        "{}:{}",
                        x["accountId"].as_str().unwrap_or(""),
                        x["messageId"].as_str().unwrap_or("")
                    )
                })
                .collect();
            ids.sort();
            // The cache is written by its own thread: a result that is still short is read again.
            if !ids.is_empty() || std::time::Instant::now() > end {
                return ids;
            }
        }
        assert!(
            std::time::Instant::now() < end + Duration::from_secs(5),
            "no answer"
        );
    }
}

/// Waits until the index holds at least `n` messages.
async fn indexed(h: &Harness, n: u64) {
    let end = std::time::Instant::now() + super::WAIT;
    loop {
        h.send(Command::RefreshCache);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let json: serde_json::Value =
            serde_json::from_str(&h.core.snapshot().cache_json).unwrap_or_default();
        if json["indexed"].as_u64().unwrap_or(0) >= n && json["building"] == false {
            return;
        }
        assert!(std::time::Instant::now() < end, "the index did not fill");
    }
}

async fn cache_two(name: &str) -> Harness {
    let keys = Arc::new(MemoryKeyStore::default());
    let h = start_with(name, &two_accounts(), with_cache(&keys));
    h.ready(&["p1", "p2"]).await;
    for a in ["corp:p1", "corp:p2"] {
        h.select(a, "c1");
        until_ok("history", || {
            let s = h.core.snapshot();
            s.current_account_id == a && h.core.message_rows().len() == 2
        })
        .await;
    }
    indexed(&h, 4).await;
    h
}

#[tokio::test]
async fn people_dates_and_attachments_combine_over_two_accounts() {
    let h = cache_two("search-who").await;
    let (p1, p2) = ("corp:p1", "corp:p2");
    let all = vec![
        format!("{p1}:m1"),
        format!("{p1}:m2"),
        format!("{p2}:m1"),
        format!("{p2}:m2"),
    ];
    assert_eq!(found(&h, "{}").await, all, "one query over both accounts");
    assert_eq!(
        found(&h, r#"{"accounts":["corp:p2"]}"#).await,
        [format!("{p2}:m1"), format!("{p2}:m2")]
    );
    let ada = |a: &str| format!(r#"{{"accountId":"{a}","person":"u-ada"}}"#);
    assert_eq!(
        found(&h, &format!(r#"{{"people":[{}]}}"#, ada(p1))).await,
        [format!("{p1}:m1")]
    );
    assert_eq!(
        found(&h, &format!(r#"{{"people":[{},{}]}}"#, ada(p1), ada(p2))).await,
        [format!("{p1}:m1"), format!("{p2}:m1")]
    );
    let now = crate::core::state::now_ms();
    let window = format!(r#"{{"fromMs":{},"toMs":{}}}"#, now - 3 * DAY, now - DAY / 2);
    assert_eq!(
        found(&h, &window).await,
        [format!("{p1}:m2"), format!("{p2}:m2")]
    );
    assert_eq!(
        found(&h, r#"{"attachmentKind":"image"}"#).await,
        [format!("{p2}:m2")]
    );
    let all_filters = format!(
        r#"{{"accounts":["{p1}","{p2}"],"people":[{{"accountId":"{p1}","person":"u-grace"}},{{"accountId":"{p2}","person":"g-2"}}],
            "fromMs":{},"toMs":{},"hasAttachment":true,"attachmentKind":"document"}}"#,
        now - 3 * DAY,
        now
    );
    assert_eq!(found(&h, &all_filters).await, [format!("{p1}:m2")]);
    // Reversed dates and unknown people give an empty answer, not everything.
    for empty in [
        format!(r#"{{"fromMs":{},"toMs":{}}}"#, now, now - DAY),
        r#"{"people":[{"accountId":"corp:p1","person":"nobody"}]}"#.to_string(),
        r#"{"people":[{"accountId":"nope","person":"u-ada"}]}"#.to_string(),
    ] {
        h.send(Command::Search {
            query: "budget".into(),
            filters: empty.clone(),
        });
        until_ok("empty answer", || {
            serde_json::from_str::<serde_json::Value>(&h.core.snapshot().search_json)
                .is_ok_and(|j| j["hits"].as_array().is_some_and(Vec::is_empty) && j["total"] == 0)
        })
        .await;
    }
    // Nothing of the search is on disk in the clear: the cache folder holds sealed segments.
    h.core.shutdown();
    let dir = h.dir.join("data").join("cache");
    let mut seen = 0;
    for entry in walk(&dir) {
        let bytes = std::fs::read(&entry).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains("budget") && !text.contains("Lovelace"),
            "{entry:?}"
        );
        seen += 1;
    }
    assert!(seen > 0);
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[tokio::test]
async fn the_picker_lists_people_by_account_and_joins_what_the_contact_book_joined() {
    let h = cache_two("search-who-list").await;
    let list = |q: &str, accounts: &str| -> Vec<serde_json::Value> {
        serde_json::from_str(&h.core.search_who(q, accounts)).unwrap()
    };
    let all = list("", "[]");
    assert_eq!(all.len(), 4, "{all:?}");
    assert!(
        all.iter()
            .all(|p| p["merged"] == false && p["idents"].as_array().unwrap().len() == 1)
    );
    assert_eq!(
        list("lovelace", "[]").len(),
        2,
        "the same name on two accounts is two people"
    );
    assert_eq!(list("", r#"["corp:p1"]"#).len(), 2);
    assert!(list("zebra", "[]").is_empty());
    assert_eq!(
        list("", "garbage").len(),
        4,
        "an invalid account list means all"
    );
    // The person joins the two Adas by hand; then one entry names both identities.
    h.select("corp:p1", "c1");
    until_ok("p1", || h.core.snapshot().current_account_id == "corp:p1").await;
    h.send(Command::SelectSecond {
        account: "corp:p2".into(),
        conversation: "c1".into(),
    });
    until_ok("seeds of both", || {
        let v = h.core.contacts_view().json;
        v.contains("\"i:corp:p1|u-ada\"") && v.contains("\"i:corp:p2|u-ada\"")
    })
    .await;
    h.send(Command::Contacts(crate::core::ContactsCommand::Merge {
        a: "i:corp:p1|u-ada".into(),
        b: "i:corp:p2|u-ada".into(),
    }));
    until_ok("merged", || {
        h.core.contacts_view().json.contains("\"merged\":true")
    })
    .await;
    let all = list("", "[]");
    assert_eq!(all.len(), 3, "{all:?}");
    let joined = all.iter().find(|p| p["merged"] == true).unwrap();
    assert_eq!(joined["messages"], 2);
    let idents: Vec<(&str, &str)> = joined["idents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["accountId"].as_str().unwrap(),
                i["person"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(idents, [("corp:p1", "u-ada"), ("corp:p2", "u-ada")]);
    // Its idents, as the filter, find the messages of both.
    let filter = serde_json::json!({"people": joined["idents"].as_array().unwrap().iter()
        .map(|i| serde_json::json!({"accountId": i["accountId"], "person": i["person"]})).collect::<Vec<_>>()});
    assert_eq!(
        found(&h, &filter.to_string()).await,
        ["corp:p1:m1".to_string(), "corp:p2:m1".to_string()]
    );
}

#[tokio::test]
async fn a_hit_far_back_in_the_history_opens_with_its_row_in_the_list() {
    let keys = Arc::new(MemoryKeyStore::default());
    let dir = temp_dir("search-old");
    // First run: a long history of 120 messages is stored.
    let first = FakeFactory::new(&["p1"]);
    *first.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        let now = crate::core::state::now_ms();
        *f.convs.lock().unwrap() = vec![conv("c1", "Team", Some(now))];
        let list: Vec<Message> = (0..120)
            .map(|n| {
                let mut m = wmsg(
                    &format!("m{n:03}"),
                    &format!("note {n}"),
                    ("Ada Lovelace", "u-ada"),
                    (1 + 119 - n) * 60_000,
                    &[],
                );
                if n == 0 {
                    m.text = "ancient needle".into();
                }
                m
            })
            .collect();
        *f.history.lock().unwrap() = HashMap::from([("c1".to_string(), list)]);
    }));
    let h = start_in(dir.clone(), &first, with_cache(&keys));
    h.ready(&["p1"]).await;
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 120).await;
    indexed(&h, 120).await;
    h.core.shutdown();
    until_ok("on disk", || {
        h.dir.join("data").join("cache").join("corp%3Ap1").is_dir()
    })
    .await;
    drop(h);
    // Second run: the service shows only the newest page; the old message is in the cache only.
    let second = FakeFactory::new(&["p1"]);
    *second.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        let now = crate::core::state::now_ms();
        *f.convs.lock().unwrap() = vec![conv("c1", "Team", Some(now))];
        let list: Vec<Message> = (100..120)
            .map(|n| {
                wmsg(
                    &format!("m{n:03}"),
                    &format!("note {n}"),
                    ("Ada Lovelace", "u-ada"),
                    (1 + 119 - n) * 60_000,
                    &[],
                )
            })
            .collect();
        *f.history.lock().unwrap() = HashMap::from([("c1".to_string(), list)]);
    }));
    let h = start_in(dir, &second, with_cache(&keys));
    h.ready(&["p1"]).await;
    // The index of the second run is read in the background; a search that ran while it was
    // being built is not repeated by itself, so ask again until it is answered.
    until_ok("the hit", || {
        h.send(Command::Search {
            query: "needle".into(),
            filters: r#"{"people":[{"accountId":"corp:p1","person":"u-ada"}]}"#.into(),
        });
        serde_json::from_str::<serde_json::Value>(&h.core.snapshot().search_json)
            .is_ok_and(|j| j["hits"][0]["messageId"] == "m000")
    })
    .await;
    h.send(Command::OpenMessage {
        account: "corp:p1".into(),
        conversation: "c1".into(),
        message: "m000".into(),
    });
    until_ok("opened", || {
        let s = h.core.snapshot();
        let rows = h.core.message_rows();
        s.current_conv_id == "c1"
            && s.jump_message == "m000"
            && rows.iter().any(|r| r.id == "m000")
            && rows.iter().any(|r| r.id == "m119")
    })
    .await;
    // The live page arrived too and did not drop the row of the old message.
    h.idle().await;
    let rows = h.core.message_rows();
    assert!(
        rows.iter().any(|r| r.id == "m000"),
        "still there after the live history merged"
    );
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted, "in order");
}
