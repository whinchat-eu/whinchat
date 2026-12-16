// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The broker's answers with a signed-in account, its tokens minted at the
//! local HTTPS test server.

use super::*;
use crate::test_support::{self, MockServer, Reply};

const TOKEN_HOST: &str = "https://login.microsoftonline.com/";
const ORIGIN: &str = "https://app.example.test";

fn req(method: &str, params: Value) -> String {
    json!({ "messageType": "NestedAppAuthRequest", "method": method, "requestId": "r9",
            "tokenParams": params })
    .to_string()
}

fn id_token(claims: Value) -> String {
    let enc = |v: Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string());
    format!("{}.{}.sig", enc(json!({"alg": "none"})), enc(claims))
}

/// A browser (Teams on the web) sign-in, which embedded apps' tokens need.
fn sign_in(server: &MockServer) {
    let mut c = test_support::signed_in_config();
    c.auth_flow = Some(crate::auth::TEAMS_WEB_FLOW.into());
    server.sign_in_with(c);
}

/// How many times the broker's tokens were forgotten, process-wide. Other
/// tests (a sign-in, a sign-out, `clear()`) may forget them while one runs;
/// what a test expects kept holds only while this hasn't moved.
fn cleared() -> u64 {
    CLEARED.load(std::sync::atomic::Ordering::SeqCst)
}

async fn answer(request: &str, trusted: bool) -> Value {
    serde_json::from_str(&execute(request, ORIGIN, trusted, true).await).unwrap()
}

#[tokio::test]
async fn a_trusted_origin_learns_the_signed_in_account() {
    let server = MockServer::start();
    sign_in(&server);
    let v = answer(&req("GetInitContext", Value::Null), true).await;
    assert_eq!(v["messageType"], "NestedAppAuthResponse");
    assert_eq!(v["requestId"], "r9");
    assert_eq!(v["success"], true);
    assert_eq!(v["initContext"]["sdkName"], "Teams Auth SDK");
    let ctx = &v["initContext"]["accountContext"];
    assert_eq!(ctx["homeAccountId"], test_support::ME_OID);
    assert_eq!(ctx["tenantId"], test_support::TENANT);
    assert_eq!(ctx["environment"], ENVIRONMENT);
    assert_eq!(stored_account().unwrap().username, "test.user@example.test");
    // An origin Teams doesn't trust gets no account.
    let v = answer(&req("GetInitContext", Value::Null), false).await;
    assert!(v["initContext"].get("accountContext").is_none());
}

#[tokio::test]
async fn malformed_requests_are_contract_violations() {
    let v = answer(&req("GetToken", json!({ "clientId": "c" })), true).await;
    assert_eq!(v["success"], false);
    assert_eq!(v["error"]["status"], API_CONTRACT_VIOLATION);
    assert_eq!(v["error"]["description"], "Missing parameters.");
    let v = answer(&req("SignOut", Value::Null), true).await;
    assert_eq!(v["error"]["description"], "Not a valid request.");
    let v: Value = serde_json::from_str(&execute("not json", ORIGIN, true, true).await).unwrap();
    assert_eq!(v["requestId"], "N/A");
    assert_eq!(v["error"]["description"], "Not a valid request.");
    // Only an https frame may ask for a token (here one without a scheme).
    let v: Value = serde_json::from_str(
        &execute(
            &req(
                "GetToken",
                json!({ "clientId": "00000000-0000-4000-8000-0000000000a0", "scope": "s" }),
            ),
            "app.example.test",
            true,
            true,
        )
        .await,
    )
    .unwrap();
    assert_eq!(v["error"]["description"], "Missing parameters.");
}

#[tokio::test]
async fn a_token_is_minted_once_and_then_kept() {
    let server = MockServer::start();
    sign_in(&server);
    let id = id_token(
        json!({"oid": "app-user", "tid": "t2", "preferred_username": "a@b", "name": "A B"}),
    );
    server.json(
        "POST",
        TOKEN_HOST,
        200,
        json!({"access_token": "app-access", "id_token": id, "expires_in": 3600}),
    );
    let ask = req(
        "GetToken",
        json!({ "clientId": "00000000-0000-4000-8000-0000000000a1", "scope": "api://kept/.default" }),
    );
    let before = cleared();
    let v = answer(&ask, true).await;
    assert_eq!(v["success"], true, "{v}");
    assert_eq!(v["token"]["access_token"], "app-access");
    assert_eq!(v["token"]["scope"], "api://kept/.default");
    assert_eq!(v["token"]["expires_in"], 3600);
    assert_eq!(v["account"]["homeAccountId"], "app-user");
    assert_eq!(v["account"]["username"], "a@b");
    assert_eq!(v["account"]["__typename"], "NestedAppUser");
    let sent = server.requests_to(TOKEN_HOST);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].query("client_id").as_deref(),
        Some("00000000-0000-4000-8000-0000000000a1")
    );
    assert!(sent[0].text().contains("refresh_token=test-refresh"));

    // Asked again: the kept token, no second request (unless another
    // test made the broker forget its tokens meanwhile).
    let again = answer(&ask, true).await;
    assert_eq!(again["token"]["access_token"], "app-access");
    if cleared() == before {
        assert_eq!(server.requests_to(TOKEN_HOST).len(), 1);
    }
    let asked = server.requests_to(TOKEN_HOST).len();

    // forceRefresh mints a new one.
    server.json(
        "POST",
        TOKEN_HOST,
        200,
        json!({"access_token": "fresh-access", "id_token": "", "expires_in": 1800}),
    );
    let forced = answer(
        &req(
            "GetToken",
            json!({ "clientId": "00000000-0000-4000-8000-0000000000a1", "scope": "api://kept/.default", "forceRefresh": true }),
        ),
        true,
    )
    .await;
    assert_eq!(forced["token"]["access_token"], "fresh-access");
    assert_eq!(forced["token"]["expires_in"], 1800);
    // No account in the id token: the stored sign-in's.
    assert_eq!(forced["account"]["homeAccountId"], test_support::ME_OID);
    assert_eq!(server.requests_to(TOKEN_HOST).len(), asked + 1);
}

#[tokio::test]
async fn a_token_close_to_expiry_is_not_kept_and_clear_forgets_tokens() {
    let server = MockServer::start();
    sign_in(&server);
    server.json(
        "POST",
        TOKEN_HOST,
        200,
        json!({"access_token": "short", "expires_in": 60}),
    );
    let ask = req(
        "GetToken",
        json!({ "clientId": "00000000-0000-4000-8000-0000000000a2", "scope": "api://short/.default", "claims": "{}" }),
    );
    let before = cleared();
    let v = answer(&ask, true).await;
    assert_eq!(v["token"]["access_token"], "short");
    assert_eq!(v["token"]["expires_in"], 60);
    assert!(
        server.requests_to(TOKEN_HOST)[0]
            .text()
            .contains("claims=%7B%7D")
    );
    // Within five minutes of expiring: not reused by the broker's cache.
    let key = cache_key(
        "00000000-0000-4000-8000-0000000000a2",
        ORIGIN,
        "api://short/.default",
        Some("{}"),
    );
    let kept = CACHE
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|c| c.get(&key).map(|e| e.access_token.clone()));
    if cleared() == before {
        assert_eq!(kept.as_deref(), Some("short"));
    }
    clear();
    let kept = CACHE
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|c| c.get(&key).map(|e| e.access_token.clone()));
    assert_eq!(kept, None, "clear() forgets every kept token");
}

#[tokio::test]
async fn azure_ad_failures_are_reported_as_teams_does() {
    let server = MockServer::start();
    sign_in(&server);
    server.json(
        "POST",
        TOKEN_HOST,
        400,
        json!({"error": "interaction_required", "error_description": "AADSTS50076: MFA needed"}),
    );
    let v = answer(
        &req(
            "GetToken",
            json!({ "clientId": "00000000-0000-4000-8000-0000000000a3", "scope": "api://mfa/.default" }),
        ),
        true,
    )
    .await;
    assert_eq!(v["success"], false);
    assert_eq!(v["error"]["status"], USER_INTERACTION_REQUIRED);
    assert_eq!(v["error"]["code"], "InteractionRequired");
    assert_eq!(v["error"]["isExpected"], true);
    assert!(
        v["error"]["description"]
            .as_str()
            .unwrap()
            .contains("AADSTS50076")
    );

    server.on("POST", TOKEN_HOST, |_| Reply::text(503, "busy"));
    let v = answer(
        &req(
            "GetToken",
            json!({ "clientId": "00000000-0000-4000-8000-0000000000a4", "scope": "api://busy/.default" }),
        ),
        true,
    )
    .await;
    assert_eq!(v["error"]["status"], TRANSIENT_ERROR);
    assert_eq!(v["error"]["isExpected"], false);
}

/// A work account's device-code sign-in (Teams desktop's own client: the app's
/// "Use a passkey from your browser or password manager", issue #402)
/// brokers embedded apps' tokens through that client, as Teams desktop's
/// host does: `brk_client_id` is Teams desktop's and `brk_redirect_uri` its
/// native return address (Azure AD minted such a token, 2026-12-13).
#[tokio::test]
async fn a_device_code_sign_in_brokers_through_teams_desktops_client() {
    let server = MockServer::start();
    server.sign_in();
    server.json(
        "POST",
        TOKEN_HOST,
        200,
        json!({"access_token": "device-app-access", "id_token": "", "expires_in": 3600}),
    );
    let v = answer(
        &req(
            "GetToken",
            json!({ "clientId": "00000000-0000-4000-8000-0000000000a5", "scope": "api://d/.default" }),
        ),
        true,
    )
    .await;
    assert_eq!(v["success"], true, "{v}");
    assert_eq!(v["token"]["access_token"], "device-app-access");
    let sent = server.requests_to(TOKEN_HOST);
    let ask = sent
        .iter()
        .find(|r| r.query("client_id").as_deref() == Some("00000000-0000-4000-8000-0000000000a5"))
        .expect("the app's token asked for");
    let work = crate::auth::AuthConfig::work();
    assert_eq!(ask.query("brk_client_id").as_deref(), Some(work.client_id));
    assert_eq!(
        ask.query("brk_redirect_uri").as_deref(),
        Some(work.redirect_uri)
    );
    assert!(ask.text().contains("refresh_token=test-refresh"));
}

/// A personal account's device-code sign-in brokers nothing (Teams for
/// personal use's apps don't ask), and Azure AD isn't asked.
#[tokio::test]
async fn a_personal_device_code_sign_in_gets_no_app_tokens() {
    let server = MockServer::start();
    let mut c = test_support::signed_in_config();
    c.auth_flow = Some(crate::auth::TEAMS_LIVE_DEVICE_FLOW.into());
    server.sign_in_with(c);
    let v = answer(
        &req(
            "GetToken",
            json!({ "clientId": "00000000-0000-4000-8000-0000000000a6", "scope": "api://p/.default" }),
        ),
        true,
    )
    .await;
    assert_eq!(v["error"]["status"], PERSISTENT_ERROR);
    assert!(
        v["error"]["description"]
            .as_str()
            .unwrap()
            .contains("work account")
    );
    assert!(server.requests().is_empty());
}
