// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The Skype token exchange, against the local HTTPS test server.

use super::*;
use crate::test_support::{MockServer, Reply};
use serde_json::json;

#[tokio::test]
async fn a_work_account_exchanges_at_authsvc() {
    let server = MockServer::start();
    server.json(
        "POST",
        AUTHZ_URL_WORK,
        200,
        json!({
            "tokens": {"skypeToken": "skype-1", "expiresIn": 86399},
            "regionGtms": {"chatService": "https://amer.ng.msg.teams.microsoft.com"},
            "licenseDetails": {"isFreemium": false},
        }),
    );
    let got = exchange_skype_token("aad-1", false).await.unwrap();
    assert_eq!(got.skype_token, "skype-1");
    assert_eq!(got.expires_in, Some(86399));
    assert_eq!(
        got.region_gtms.unwrap()["chatService"],
        "https://amer.ng.msg.teams.microsoft.com"
    );
    assert_eq!(got.license_details.unwrap()["isFreemium"], false);
    assert_eq!(got.skype_id, None);
    let sent = server.requests_to(AUTHZ_URL_WORK);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].header("authorization"), Some("Bearer aad-1"));
    assert_eq!(sent[0].header("content-length"), Some("0"));
    assert_eq!(sent[0].header("ms-teams-authz-type"), None);
    assert!(server.requests_to(AUTHZ_URL_PERSONAL).is_empty());
}

#[tokio::test]
async fn a_personal_sign_in_uses_the_consumer_authz() {
    let server = MockServer::start();
    server.json(
        "POST",
        AUTHZ_URL_PERSONAL,
        200,
        json!({
            "skypeToken": {
                "skypetoken": "skype-p",
                "expiresIn": 3600,
                "skypeid": "live:.cid.abc",
                "signinname": "Pat",
            },
            "consumerLicenseDetails": {"tier": "free"},
            "licenseDetails": {"ignored": true},
        }),
    );
    let got = exchange_skype_token("fl-token", true).await.unwrap();
    assert_eq!(got.skype_token, "skype-p");
    assert_eq!(got.expires_in, Some(3600));
    assert_eq!(got.skype_id.as_deref(), Some("live:.cid.abc"));
    assert_eq!(got.license_details.unwrap()["tier"], "free");
    let sent = &server.requests_to(AUTHZ_URL_PERSONAL)[0];
    assert_eq!(sent.header("authorization"), Some("Bearer fl-token"));
    assert_eq!(sent.header("ms-teams-authz-type"), Some("ExplicitLogin"));
    assert_eq!(sent.header("x-ms-client-type"), Some("web"));
    assert_eq!(
        sent.header("x-ms-client-version"),
        Some(PERSONAL_CLIENT_VERSION)
    );
    assert_eq!(sent.header("claimschallengecapable"), Some("true"));
}

#[tokio::test]
async fn a_personal_renewal_says_so_and_falls_back_to_the_work_licences() {
    let server = MockServer::start();
    server.json(
        "POST",
        AUTHZ_URL_PERSONAL,
        200,
        json!({
            "skypeToken": {"skypetoken": "skype-r", "skypeid": ""},
            "licenseDetails": {"fallback": 1},
        }),
    );
    let got = exchange_personal_skype_token("fl", AuthzKind::TokenRefresh)
        .await
        .unwrap();
    assert_eq!(got.skype_token, "skype-r");
    assert_eq!(got.skype_id, None, "an empty skypeid is no id");
    assert_eq!(got.expires_in, None);
    assert_eq!(got.license_details.unwrap()["fallback"], 1);
    assert_eq!(
        server.requests_to(AUTHZ_URL_PERSONAL)[0].header("ms-teams-authz-type"),
        Some("TokenRefresh")
    );
}

#[tokio::test]
async fn a_refusal_reports_the_status_and_a_scrubbed_body() {
    let server = MockServer::start();
    server.on("POST", AUTHZ_URL_WORK, |_| {
        Reply::text(
            403,
            "denied for Bearer eyJ0eXAiOiJKV1QiLCJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl",
        )
    });
    let err = exchange_skype_token("aad", false)
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.starts_with("Skype token exchange failed (HTTP 403): denied"),
        "{err}"
    );
    assert!(
        !err.contains("eyJ0eXAiOiJKV1Qi"),
        "the token is scrubbed: {err}"
    );
}

#[tokio::test]
async fn answers_missing_the_token_are_errors() {
    let server = MockServer::start();
    server.json("POST", AUTHZ_URL_WORK, 200, json!({"regionGtms": {}}));
    let err = exchange_skype_token("a", false).await.err().unwrap();
    assert_eq!(err.to_string(), "authsvc response missing 'tokens' field");

    server.json(
        "POST",
        AUTHZ_URL_WORK,
        200,
        json!({"tokens": {"expiresIn": 1}}),
    );
    let err = exchange_skype_token("a", false).await.err().unwrap();
    assert_eq!(err.to_string(), "authsvc response missing 'skypeToken'");

    server.json("POST", AUTHZ_URL_PERSONAL, 200, json!({"skypeToken": {}}));
    let err = exchange_skype_token("a", true).await.err().unwrap();
    assert_eq!(
        err.to_string(),
        "consumer authz response missing 'skypetoken'"
    );

    server.on("POST", AUTHZ_URL_WORK, |_| Reply::text(200, "not json"));
    let err = exchange_skype_token("a", false).await.err().unwrap();
    assert_eq!(err.to_string(), "Failed to parse authsvc response");
}

#[test]
fn debug_output_hides_the_tokens() {
    let c: ConsumerSkypeToken = serde_json::from_value(json!({
        "skypetoken": "secret-skype", "expiresIn": 5, "skypeid": "live:x", "signinname": "Pat"
    }))
    .unwrap();
    let d = format!("{c:?}");
    assert!(!d.contains("secret-skype") && d.contains("live:x") && d.contains("Pat"));
    let t: AuthzTokens =
        serde_json::from_value(json!({"skypeToken": "secret-2", "expiresIn": 9})).unwrap();
    let d = format!("{t:?}");
    assert!(!d.contains("secret-2") && d.contains('9'));
}
