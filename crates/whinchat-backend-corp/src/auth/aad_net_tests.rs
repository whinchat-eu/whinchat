// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The token endpoint requests, against the local HTTPS test server.

use super::*;
use crate::test_support::{MockServer, Reply, Request};
use serde_json::json;

const TENANT: &str = "organizations";
const TOKEN_URL: &str = "https://login.microsoftonline.com/organizations/oauth2/v2.0/token";
const DEVICE_URL: &str = "https://login.microsoftonline.com/organizations/oauth2/v2.0/devicecode";

fn client() -> AadClient {
    AadClient::new(crate::auth::token_hosts::http_client(), "client-1", TENANT)
}

/// The request's form body as name/value pairs.
fn form(req: &Request) -> Vec<(String, String)> {
    url::form_urlencoded::parse(&req.body)
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn field(req: &Request, name: &str) -> Option<String> {
    form(req)
        .into_iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
}

fn tokens() -> serde_json::Value {
    json!({
        "access_token": "new-access",
        "refresh_token": "new-refresh",
        "id_token": "new-id",
        "expires_in": 3599,
    })
}

#[tokio::test]
async fn refresh_posts_the_refresh_grant_and_returns_the_tokens() {
    let server = MockServer::start();
    server.json("POST", TOKEN_URL, 200, tokens());
    let got = client()
        .refresh("old-refresh", "https://graph.microsoft.com/.default")
        .await
        .unwrap();
    assert_eq!(got.access_token, "new-access");
    assert_eq!(got.refresh_token.as_deref(), Some("new-refresh"));
    assert_eq!(got.id_token.as_deref(), Some("new-id"));
    assert_eq!(got.expires_in, Some(3599));
    let sent = server.requests_to(TOKEN_URL);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(sent[0].header("origin"), None, "no origin unless asked");
    assert_eq!(
        form(&sent[0]),
        vec![
            ("grant_type".into(), "refresh_token".into()),
            ("client_id".into(), "client-1".into()),
            ("refresh_token".into(), "old-refresh".into()),
            (
                "scope".into(),
                "https://graph.microsoft.com/.default".into()
            ),
        ]
    );
    // The debug form never shows the secrets.
    let debug = format!("{got:?}");
    assert!(!debug.contains("new-access") && !debug.contains("new-refresh"));
    assert!(debug.contains("3599"));
}

#[tokio::test]
async fn refresh_from_an_origin_sends_it_and_reports_the_oauth_error() {
    let server = MockServer::start();
    server.json(
        "POST",
        TOKEN_URL,
        400,
        json!({
            "error": "invalid_grant",
            "error_description": "AADSTS700084: The refresh token was issued to a single page app.\r\nTrace ID: t",
        }),
    );
    let err = client()
        .with_origin(Some("https://teams.microsoft.com"))
        .refresh("old-refresh", "openid")
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.starts_with("token refresh rejected (400 Bad Request)"),
        "{err}"
    );
    assert!(err.contains("invalid_grant: AADSTS700084"), "{err}");
    assert!(!err.contains("Trace ID"), "{err}");
    let sent = server.requests_to(TOKEN_URL);
    assert_eq!(
        sent[0].header("origin"),
        Some("https://teams.microsoft.com")
    );
}

#[tokio::test]
async fn an_error_without_a_description_names_only_the_code() {
    let server = MockServer::start();
    server.json("POST", TOKEN_URL, 401, json!({"error": "invalid_client"}));
    let err = client()
        .refresh("r", "openid")
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        err,
        "token refresh rejected (401 Unauthorized): invalid_client"
    );
}

#[tokio::test]
async fn a_long_description_is_cut_short() {
    let server = MockServer::start();
    let long = "x".repeat(1000);
    server.json(
        "POST",
        TOKEN_URL,
        400,
        json!({"error": "invalid_request", "error_description": long}),
    );
    let err = client()
        .refresh("r", "openid")
        .await
        .unwrap_err()
        .to_string();
    let description = err.split("invalid_request: ").nth(1).unwrap();
    assert_eq!(description.len(), MAX_ERROR_DESCRIPTION);
}

#[tokio::test]
async fn a_success_with_the_wrong_shape_is_an_error() {
    let server = MockServer::start();
    server.json("POST", TOKEN_URL, 200, json!({"token": "no access_token"}));
    let err = client().refresh("r", "openid").await.unwrap_err();
    assert_eq!(err.to_string(), "Unexpected token refresh response shape");
}

#[tokio::test]
async fn redeem_code_sends_the_pkce_verifier_and_the_spa_origin() {
    let server = MockServer::start();
    server.json("POST", TOKEN_URL, 200, tokens());
    let got = client()
        .with_origin(Some("https://teams.cloud.microsoft"))
        .redeem_code(
            "the-code",
            "the-verifier",
            "https://x/redirect",
            "openid profile",
        )
        .await
        .unwrap();
    assert_eq!(got.access_token, "new-access");
    let sent = server.requests_to(TOKEN_URL);
    assert_eq!(
        sent[0].header("origin"),
        Some("https://teams.cloud.microsoft")
    );
    assert_eq!(
        form(&sent[0]),
        vec![
            ("grant_type".into(), "authorization_code".into()),
            ("client_id".into(), "client-1".into()),
            ("code".into(), "the-code".into()),
            ("code_verifier".into(), "the-verifier".into()),
            ("redirect_uri".into(), "https://x/redirect".into()),
            ("scope".into(), "openid profile".into()),
            ("client_info".into(), "1".into()),
        ]
    );
}

#[tokio::test]
async fn redeem_code_names_the_sign_in_on_a_server_error() {
    let server = MockServer::start();
    server.on("POST", TOKEN_URL, |_| Reply::text(503, "busy"));
    let err = client()
        .redeem_code("c", "v", "https://x/r", "openid")
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(err, "sign-in failed with HTTP 503 Service Unavailable");
}

#[tokio::test]
async fn device_code_request_and_poll_until_signed_in() {
    let server = MockServer::start();
    server.json(
        "POST",
        DEVICE_URL,
        200,
        json!({
            "device_code": "dev-code",
            "user_code": "ABCD-EFGH",
            "verification_uri": "https://microsoft.com/devicelogin",
            "expires_in": "900",
            "interval": 0,
        }),
    );
    server.sequence(
        "POST",
        TOKEN_URL,
        vec![
            Reply::json(400, json!({"error": "authorization_pending"})),
            Reply::json(200, tokens()),
        ],
    );
    let aad = client();
    let code = aad
        .request_device_code("openid offline_access")
        .await
        .unwrap();
    assert_eq!(code.user_code, "ABCD-EFGH");
    assert_eq!(code.verification_uri, "https://microsoft.com/devicelogin");
    assert_eq!(code.expires_in, Some(900));
    let debug = format!("{code:?}");
    assert!(debug.contains("ABCD-EFGH") && !debug.contains("dev-code"));
    let asked = server.requests_to(DEVICE_URL);
    assert_eq!(
        form(&asked[0]),
        vec![
            ("client_id".into(), "client-1".into()),
            ("scope".into(), "openid offline_access".into()),
        ]
    );

    let got = aad.poll_device_token(&code).await.unwrap();
    assert_eq!(got.access_token, "new-access");
    let polls = server.requests_to(TOKEN_URL);
    assert_eq!(polls.len(), 2, "polled again after authorization_pending");
    for poll in &polls {
        assert_eq!(
            field(poll, "grant_type").as_deref(),
            Some("urn:ietf:params:oauth:grant-type:device_code")
        );
        assert_eq!(field(poll, "device_code").as_deref(), Some("dev-code"));
        assert_eq!(field(poll, "client_id").as_deref(), Some("client-1"));
    }
}

#[tokio::test]
async fn a_declined_sign_in_ends_the_poll() {
    let server = MockServer::start();
    server.json(
        "POST",
        TOKEN_URL,
        400,
        json!({"error": "authorization_declined", "error_description": "The user said no"}),
    );
    let code: DeviceCode = serde_json::from_value(json!({
        "device_code": "d", "user_code": "u", "verification_uri": "v", "expires_in": 900, "interval": 1,
    }))
    .unwrap();
    let err = client()
        .poll_device_token(&code)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        err,
        "Sign-in failed (400 Bad Request): authorization_declined: The user said no"
    );
}

#[tokio::test]
async fn an_unparsed_poll_failure_names_only_the_status() {
    let server = MockServer::start();
    server.on("POST", TOKEN_URL, |_| {
        Reply::text(502, "<html>gateway</html>")
    });
    let code: DeviceCode = serde_json::from_value(json!({
        "device_code": "d", "user_code": "u", "verification_uri": "v", "expires_in": 900, "interval": "1",
    }))
    .unwrap();
    let err = client()
        .poll_device_token(&code)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(err, "Token poll failed with HTTP 502 Bad Gateway");
}

#[tokio::test]
async fn an_expired_device_code_stops_polling_without_asking() {
    let server = MockServer::start();
    let code: DeviceCode = serde_json::from_value(json!({
        "device_code": "d", "user_code": "u", "verification_uri": "v", "expires_in": 0, "interval": 1,
    }))
    .unwrap();
    let err = client()
        .poll_device_token(&code)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(err, "Device code expired before sign-in was completed");
    assert!(server.requests_to(TOKEN_URL).is_empty());
}

#[tokio::test]
async fn a_device_code_error_is_reported() {
    let server = MockServer::start();
    server.json(
        "POST",
        DEVICE_URL,
        400,
        json!({"error": "invalid_scope", "error_description": "bad scope"}),
    );
    let err = client()
        .request_device_code("nonsense")
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        err,
        "device code request rejected (400 Bad Request): invalid_scope: bad scope"
    );
}

#[tokio::test]
async fn broker_refresh_sends_the_nested_app_request() {
    let server = MockServer::start();
    server.json("POST", TOKEN_URL, 200, tokens());
    let got = client()
        .with_origin(Some("https://teams.microsoft.com"))
        .broker_refresh(
            "app-id",
            "hub-refresh",
            "api://app/.default",
            "hub-id",
            "https://teams.microsoft.com/v2",
            "brk-hub-id://teams.microsoft.com",
            Some(r#"{"access_token":{"xms_cc":{"values":["cp1"]}}}"#),
        )
        .await
        .unwrap();
    assert_eq!(got.access_token, "new-access");
    let sent = &server.requests_to(TOKEN_URL)[0];
    assert_eq!(sent.query("client_id").as_deref(), Some("app-id"));
    assert_eq!(sent.query("brk_client_id").as_deref(), Some("hub-id"));
    assert_eq!(
        sent.query("brk_redirect_uri").as_deref(),
        Some("https://teams.microsoft.com/v2")
    );
    assert_eq!(sent.header("origin"), Some("https://teams.microsoft.com"));
    let body = form(sent);
    let get = |k: &str| body.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    assert_eq!(get("grant_type"), Some("refresh_token"));
    assert_eq!(get("client_id"), Some("app-id"));
    assert_eq!(get("refresh_token"), Some("hub-refresh"));
    assert_eq!(get("scope"), Some("api://app/.default"));
    assert_eq!(
        get("redirect_uri"),
        Some("brk-hub-id://teams.microsoft.com")
    );
    assert_eq!(get("brk_client_id"), Some("hub-id"));
    assert_eq!(get("client_info"), Some("1"));
    assert!(get("claims").unwrap().contains("cp1"));
}

#[tokio::test]
async fn broker_refresh_leaves_out_empty_claims_and_reports_errors() {
    let server = MockServer::start();
    server.json(
        "POST",
        TOKEN_URL,
        400,
        json!({"error": "invalid_grant", "error_description": "AADSTS50173"}),
    );
    let err = client()
        .broker_refresh("a", "r", "s", "h", "https://h", "brk-h://h", Some(""))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        err,
        "broker token rejected (400 Bad Request): invalid_grant: AADSTS50173"
    );
    let sent = &server.requests_to(TOKEN_URL)[0];
    assert!(form(sent).iter().all(|(k, _)| k != "claims"));
    assert_eq!(sent.header("origin"), None);
}

#[test]
fn a_lifetime_that_is_not_a_number_is_dropped() {
    let t: TokenSet =
        serde_json::from_value(json!({"access_token": "a", "expires_in": " soon "})).unwrap();
    assert_eq!(t.expires_in, None);
    let t: TokenSet =
        serde_json::from_value(json!({"access_token": "a", "expires_in": " 60 "})).unwrap();
    assert_eq!(t.expires_in, Some(60));
    let t: TokenSet =
        serde_json::from_value(json!({"access_token": "a", "expires_in": null})).unwrap();
    assert_eq!(t.expires_in, None);
}
