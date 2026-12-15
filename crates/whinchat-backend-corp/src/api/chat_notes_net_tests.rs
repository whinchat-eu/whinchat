// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! A chat's Notes tab against the local test server: reading the thread's
//! file references and asking the chat service to make the notes.

use super::*;
use crate::test_support::{MockServer, Reply};

const THREADS: &str = "https://amer.ng.msg.teams.microsoft.com/v1/threads/";
const CHAT: &str = "19:notes@thread.v2";

fn reference(status: &str, uri: &str, creator: &str) -> Value {
    json!({"type": "loop", "subType": "loopThread", "id": "f1", "uri": uri,
           "provisioningStatus": status, "creator": creator,
           "driveId": "b!d", "fileReferenceId": "01ITEM"})
}

fn thread_with(refs: Value) -> Value {
    json!({"id": CHAT, "fileReferences": refs})
}

#[tokio::test]
async fn reading_follows_the_threads_file_references() {
    let server = MockServer::start();
    let client = server.sign_in();
    let me = client.self_mri().unwrap();
    let get = format!("{THREADS}19%3Anotes%40thread.v2");
    server.json(
        "GET",
        &get,
        200,
        thread_with(json!({"a": reference("Completed", "https://loop/x.loop", "8:orgid:other")})),
    );
    match read(&client, CHAT).await.unwrap() {
        NotesState::Ready { url, file } => {
            assert_eq!(url, "https://loop/x.loop");
            assert_eq!(file.item_id, "01ITEM");
            assert_eq!(file.drive_id, "b!d");
        }
        other => panic!("{other:?}"),
    }
    let sent = server.requests_to(&get);
    assert_eq!(sent[0].query("view").as_deref(), Some("msnp24Equivalent"));
    assert_eq!(
        sent[0].header("authentication"),
        Some("skypetoken=test-skype")
    );

    // Your own file waiting on permissions is yours to open.
    server.json(
        "GET",
        &get,
        200,
        thread_with(json!({"a": reference("FileCreatedWithInitiatorPermission", "https://loop/y.loop", &me)})),
    );
    assert!(matches!(
        read(&client, CHAT).await.unwrap(),
        NotesState::Ready { .. }
    ));
    server.json("GET", &get, 200, json!({"id": CHAT}));
    assert_eq!(read(&client, CHAT).await.unwrap(), NotesState::Preparing);
    server.json(
        "GET",
        &get,
        200,
        thread_with(json!({"a": reference("Deleted", "", "")})),
    );
    assert_eq!(read(&client, CHAT).await.unwrap(), NotesState::Deleted);
    server.json("GET", &get, 500, json!({}));
    assert!(read(&client, CHAT).await.is_err());
}

#[tokio::test]
async fn opening_makes_the_notes_when_the_chat_has_none() {
    let server = MockServer::start();
    let client = server.sign_in();
    let me = client.self_mri().unwrap();
    let get = format!("{THREADS}19%3Anotes%40thread.v2?");
    let post = format!("{THREADS}19%3Anotes%40thread.v2/files");
    server.json("GET", &get, 200, json!({"id": CHAT}));
    let made = reference("Completed", "https://loop/new.loop", &me);
    server.on("POST", &post, move |req| {
        assert_eq!(req.text(), r#"{"type":"loop","subType":"loopThread"}"#);
        assert_eq!(req.header("content-type"), Some("application/json"));
        Reply::json(201, made.clone())
    });
    match open(&client, CHAT, false).await.unwrap() {
        NotesState::Ready { url, .. } => assert_eq!(url, "https://loop/new.loop"),
        other => panic!("{other:?}"),
    }
    assert_eq!(server.requests_to(&get).len(), 1);
    assert_eq!(server.requests_to(&post).len(), 1);

    // An answer without the reference: read back (still being made).
    server.on("POST", &post, |_| Reply::status(201));
    assert_eq!(
        open(&client, CHAT, false).await.unwrap(),
        NotesState::Preparing
    );
    assert_eq!(server.requests_to(&get).len(), 3);
}

#[tokio::test]
async fn existing_notes_open_without_making_new_ones() {
    let server = MockServer::start();
    let client = server.sign_in();
    let get = format!("{THREADS}19%3Anotes%40thread.v2?");
    server.json(
        "GET",
        &get,
        200,
        thread_with(json!({"a": reference("InProgress", "", "8:orgid:x")})),
    );
    assert_eq!(
        open(&client, CHAT, false).await.unwrap(),
        NotesState::Preparing
    );
    server.json(
        "GET",
        &get,
        200,
        thread_with(json!({"a": reference("Deleted", "", "")})),
    );
    assert_eq!(
        open(&client, CHAT, false).await.unwrap(),
        NotesState::Deleted
    );
    server.json(
        "GET",
        &get,
        200,
        thread_with(json!({"a": reference("Failed", "https://loop/f", "")})),
    );
    assert_eq!(
        open(&client, CHAT, false).await.unwrap(),
        NotesState::Failed
    );
    assert!(server.requests().iter().all(|r| r.method == "GET"));
}

#[tokio::test]
async fn create_new_after_deletion_forces_a_new_file() {
    let server = MockServer::start();
    let client = server.sign_in();
    let get = format!("{THREADS}19%3Anotes%40thread.v2?");
    let post = format!("{THREADS}19%3Anotes%40thread.v2/files");
    server.on("POST", &post, |_| Reply::text(200, "not json"));
    // The thread still shows only the deleted one.
    server.json(
        "GET",
        &get,
        200,
        thread_with(json!({"a": reference("Deleted", "", "")})),
    );
    assert_eq!(
        open(&client, CHAT, true).await.unwrap(),
        NotesState::Deleted
    );
    let sent = server.requests_to(&post);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].query("forceCreateFile").as_deref(), Some("true"));
    assert_eq!(
        sent[0].query("forceCreateReason").as_deref(),
        Some("ClientFileNotFound")
    );
    // Recreating doesn't read the thread first: only the read-back.
    assert_eq!(server.requests_to(&get).len(), 1);

    // Then made: ready.
    server.json(
        "GET",
        &get,
        200,
        thread_with(json!({"a": reference("Completed", "https://loop/n", "8:orgid:x")})),
    );
    assert!(matches!(
        open(&client, CHAT, true).await.unwrap(),
        NotesState::Ready { .. }
    ));

    server.on("POST", &post, |_| Reply::status(403));
    assert!(open(&client, CHAT, true).await.is_err());
}
