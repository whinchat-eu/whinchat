// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Graph `$batch` through the test server, the timing helpers, and the
//! kept listings' edge cases.

use super::*;
use crate::test_support::{MockServer, Reply};

#[tokio::test]
async fn graph_gets_go_twenty_to_a_batch_and_come_back_in_order() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("POST", "https://graph.microsoft.com/v1.0/$batch", |req| {
        let body = req.json();
        let reqs = body["requests"].as_array().unwrap();
        // Each request answers with its own path; the batch holding
        // /items/42 fails whole.
        if reqs.iter().any(|r| r["url"] == "/items/42") {
            return Reply::text(503, "busy");
        }
        let responses: Vec<Value> = reqs
            .iter()
            .rev()
            .map(|r| json!({ "id": r["id"], "status": 200, "body": { "path": r["url"] } }))
            .collect();
        Reply::json(200, json!({ "responses": responses }))
    });
    let paths: Vec<String> = (0..45).map(|i| format!("/items/{i}")).collect();
    let got = graph_gets(&client, &paths).await;
    assert_eq!(got.len(), 45);
    for (i, g) in got.iter().enumerate() {
        if (40..45).contains(&i) {
            assert!(g.is_none(), "{i}: its batch failed");
        } else {
            assert_eq!(g.as_ref().unwrap()["path"], format!("/items/{i}"), "{i}");
        }
    }
    let sent = server.requests_to("https://graph.microsoft.com/v1.0/$batch");
    assert_eq!(sent.len(), 3);
    let mut sizes: Vec<usize> = sent
        .iter()
        .map(|r| r.json()["requests"].as_array().unwrap().len())
        .collect();
    sizes.sort_unstable();
    assert_eq!(sizes, [5, 20, 20]);
    assert!(
        sent.iter()
            .all(|r| r.header("authorization") == Some("Bearer test-graph"))
    );
    // Nothing to ask: no batch.
    assert!(graph_gets(&client, &[]).await.is_empty());
    assert_eq!(
        server
            .requests_to("https://graph.microsoft.com/v1.0/$batch")
            .len(),
        3
    );
}

#[tokio::test]
async fn a_batch_answered_with_something_else_reads_as_none() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.on("POST", "https://graph.microsoft.com/v1.0/$batch", |_| {
        Reply::text(200, "not json")
    });
    let got = graph_gets(&client, &["/a".to_string(), "/b".to_string()]).await;
    assert_eq!(got, [None, None]);
}

#[tokio::test]
async fn timed_hands_back_the_answer() {
    let out = timed("load:test", |v: &Vec<u32>| v.len(), async { vec![1, 2, 3] }).await;
    assert_eq!(out, [1, 2, 3]);
    // (A line with no rows is fine too.)
    timing("load:none", std::time::Instant::now(), 0);
}

#[test]
fn kept_listings_report_emptiness_and_a_zero_cap_keeps_nothing() {
    let mut k = Kept::new(0);
    assert!(k.is_empty());
    k.put("a", "A");
    assert!(k.is_empty() && k.get("a").is_none());
    let mut k = Kept::new(3);
    k.put("a", "A");
    assert!(!k.is_empty());
    assert_eq!(k.len(), 1);
    k.clear();
    assert!(k.is_empty());
    assert!(k.get("missing").is_none());
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "ost-test-speed-{tag}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ))
}

#[test]
fn a_disk_listing_under_another_key_or_unwritable_is_a_miss() {
    let dir = temp_dir("miss");
    let d = DiskKept::new(dir.clone(), 4);
    d.put("key-a", "A");
    // Another key's text in this key's file (a hash collision): a miss.
    let path = d.path("key-b");
    std::fs::write(&path, "key-c\nC").unwrap();
    assert!(d.get("key-b").is_none());
    // A file with no key line, or not text: a miss.
    std::fs::write(&path, "no newline").unwrap();
    assert!(d.get("key-b").is_none());
    std::fs::write(&path, [0xffu8, 0xfe, b'\n']).unwrap();
    assert!(d.get("key-b").is_none());
    // A listing too large isn't written.
    d.put("big", &"x".repeat(KEPT_MAX_BYTES + 1));
    assert!(d.get("big").is_none());
    assert_eq!(d.get("key-a").unwrap().0, "A");
    std::fs::remove_dir_all(&dir).unwrap();
    // A store whose folder is a file: nothing is kept, nothing breaks.
    let blocked = temp_dir("blocked");
    std::fs::write(&blocked, b"").unwrap();
    let d = DiskKept::new(blocked.join("listings"), 4);
    d.put("k", "v");
    assert!(d.get("k").is_none());
    assert!(d.files().is_empty());
    d.clear();
    std::fs::remove_file(&blocked).unwrap();
}
