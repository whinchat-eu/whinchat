// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Microsoft's realm discovery, against the local HTTPS test server.

use super::*;
use crate::test_support::{MockServer, Reply};
use serde_json::json;

#[tokio::test]
async fn realm_discovery_tells_personal_addresses_from_work_ones() {
    let server = MockServer::start();
    server.on("GET", USER_REALM, |req| {
        let user = req.query("user").unwrap_or_default();
        Reply::json(
            200,
            match user.as_str() {
                "pat@outlook.test" => json!({"NameSpaceType": "Managed", "ConsumerDomain": true}),
                "sam@live.example" => json!({"NameSpaceType": "Managed", "DomainName": "LIVE.COM"}),
                _ => json!({"NameSpaceType": "Managed", "DomainName": "contoso.com"}),
            },
        )
    });
    let http = crate::auth::token_hosts::http_client();
    assert!(
        is_personal_address(&http, "pat@outlook.test")
            .await
            .unwrap()
    );
    assert!(
        is_personal_address(&http, "sam@live.example")
            .await
            .unwrap()
    );
    assert!(!is_personal_address(&http, "lee@contoso.com").await.unwrap());
    let sent = server.requests_to(USER_REALM);
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0].query("user").as_deref(), Some("pat@outlook.test"));
    assert_eq!(sent[0].query("api-version").as_deref(), Some("2.1"));
}

#[tokio::test]
async fn realm_discovery_failures_are_errors() {
    let server = MockServer::start();
    let http = crate::auth::token_hosts::http_client();
    server.on("GET", USER_REALM, |_| Reply::status(500));
    let err = is_personal_address(&http, "a@b.c").await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "Microsoft's realm discovery answered 500 Internal Server Error"
    );
    server.on("GET", USER_REALM, |_| Reply::text(200, "<html>"));
    let err = is_personal_address(&http, "a@b.c").await.unwrap_err();
    assert_eq!(err.to_string(), "Unexpected realm answer");
}
