// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The chat Shared tab's list against the local test server
//! (docs/testing/coverage.md).

use super::*;
use crate::test_support::{ME_OID, MockServer, Reply, TENANT};
use serde_json::json;

#[tokio::test]
async fn every_page_is_read_with_teams_headers() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-substrate", "token_type": "Bearer", "expires_in": 3600}),
    );
    let base = format!(
        "https://substrate.office.com/AllFiles/api/users('OID:{ME_OID}@{TENANT}')/AllShared"
    );
    server.sequence(
        "GET",
        &base,
        vec![
            Reply::json(200, json!({"Items": [{"ItemType": "Link", "WeblinkData": {"WebUrl": "https://a.example/"}, "TeamsMessageId": "1"}], "Bookmark": "b1", "HasMoreItems": true})),
            Reply::json(200, json!({"Items": [{"ItemType": "File", "FileData": {"FileName": "x.docx", "FileExtension": "docx", "WebUrl": "https://s/x"}, "TeamsMessageId": "2"}], "Bookmark": "", "HasMoreItems": false})),
        ],
    );
    let items = all(&client, "19:abc@thread.v2", 5).await.unwrap();
    assert_eq!(
        items.iter().map(|i| i.kind.as_str()).collect::<Vec<_>>(),
        ["link", "file"]
    );
    let reqs = server.requests_to(&base);
    assert_eq!(reqs.len(), 2);
    let r = &reqs[0];
    assert_eq!(r.query("ThreadId").as_deref(), Some("19:abc@thread.v2"));
    assert_eq!(r.query("PageSize").as_deref(), Some("100"));
    assert_eq!(r.query("Bookmark"), None);
    assert_eq!(r.header("authorization"), Some("Bearer test-substrate"));
    assert_eq!(
        r.header("x-anchormailbox"),
        Some(format!("Oid:{ME_OID}@{TENANT}").as_str())
    );
    assert!(r.header("client-request-id").is_some());
    assert_eq!(reqs[1].query("Bookmark").as_deref(), Some("b1"));

    server.json("GET", &base, 500, json!({}));
    assert!(list(&client, "19:abc@thread.v2", "").await.is_err());
}
