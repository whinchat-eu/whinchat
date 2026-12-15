// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Your teams' tag cards for the To: line, against the local test server.

use super::*;
use crate::test_support::{MockServer, Reply};
use serde_json::json;

const CSA: &str = "https://teams.microsoft.com/api/csa/amer/api";

#[tokio::test]
async fn your_tag_cards_come_with_their_teams() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-minted", "token_type": "Bearer", "expires_in": 3600}),
    );
    let url = format!("{CSA}/v1/teams/users/me/teams/tagCards");
    server.json(
        "GET",
        &url,
        200,
        json!({"teamTagCards": [
            {"teamId": "19:t1@thread.tacv2", "teamName": "Product",
             "tagCards": [{"tagId": "a", "tagName": "Designers"},
                          {"tagId": "b", "tagName": "Kept", "threadId": "19:other", "threadName": "Other"}]},
            {"teamId": "19:t2@thread.tacv2", "teamName": "Empty"},
        ]}),
    );
    let cards = my_tag_cards(&client).await.unwrap();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0]["threadId"], "19:t1@thread.tacv2");
    assert_eq!(cards[0]["threadName"], "Product");
    assert_eq!(cards[1]["threadId"], "19:other", "its own kept");
    let r = &server.requests_to(&url)[0];
    assert_eq!(r.query("tagType").as_deref(), Some("any"));
    assert_eq!(r.query("pageSize").as_deref(), Some("500"));
    assert!(
        r.header("authorization")
            .is_some_and(|a| a.starts_with("Bearer "))
    );

    // CSA's refusal is said.
    server.on("GET", &url, |_| Reply::text(503, "busy"));
    let e = my_tag_cards(&client).await.unwrap_err();
    assert!(format!("{e:#}").contains("Tags: 503"), "{e:#}");
}
