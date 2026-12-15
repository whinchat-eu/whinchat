// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! ECS requests against the test server.
//!
//! The loaded settings are the process's: these tests install only a
//! namespace no feature reads, so other tests see the defaults they would
//! without ECS.

use super::*;
use crate::identity::{AccountIdentity, AccountKind};
use crate::test_support::{ME_OID, MockServer, Reply, TENANT, signed_in_config};
use serde_json::json;

fn temp_dir() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("ost-ecs-test-{}", uuid::Uuid::new_v4()))
}

fn license() -> serde_json::Value {
    json!({"experimentationTeamsLicenseCategories": ["SmbLicense"],
           "meetingRoomLicenseCategories": ["Pro"], "isCopilot": true, "isFreemium": false})
}

/// One test, as the settings are shared.
#[tokio::test]
async fn settings_load_from_the_cache_then_ecs_with_its_etag() {
    let server = MockServer::start();
    let mut c = signed_in_config();
    c.set_license_details(license());
    let client = server.sign_in_with(c);
    let dir = temp_dir();
    let file = dir.join(cache_name(crate::config::profile().as_deref(), false));

    server.json(
        "GET",
        ENDPOINT,
        200,
        json!({"TeamsNorthstar": {"ostTestOnly": {"flag": 7}},
               "Segmentation": {"OstTestSegment": "seg-a"},
               "Headers": {"ETag": "\"etag-1\""}}),
    );
    load(&client, &dir).await.unwrap();
    assert!(loaded());
    assert!(wait_loaded(std::time::Duration::from_millis(1)).await);
    assert_eq!(setting("ostTestOnly", "flag"), Some(json!(7)));
    assert_eq!(segment("OstTestSegment").as_deref(), Some("seg-a"));
    assert_eq!(segment("Missing"), None);
    assert_eq!(ring(), "general");
    assert_eq!(about_ring(), None);
    let kept: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(kept["TeamsNorthstar"]["ostTestOnly"]["flag"], 7);
    // Kept owner-only: the reply 0600 in a 0700 folder.
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&file), mode(&dir)), (0o600, 0o700));
    }

    let sent = server.requests_to(ENDPOINT);
    assert_eq!(sent.len(), 1);
    let q = |k: &str| sent[0].query(k);
    assert_eq!(q("id").as_deref(), Some(ME_OID));
    assert_eq!(q("aaduserid").as_deref(), Some(ME_OID));
    assert_eq!(q("tenantId").as_deref(), Some(TENANT));
    assert_eq!(q("environment").as_deref(), Some("prod"));
    assert_eq!(q("Region").as_deref(), Some("amer"));
    assert_eq!(q("teamsLicenseCategory").as_deref(), Some("SmbLicense"));
    assert_eq!(q("TeamsLicenseCategory").as_deref(), Some("TeamsSmb"));
    assert_eq!(q("TeamsMeetingRoomLicenseCategory").as_deref(), Some("Pro"));
    assert_eq!(q("agents").as_deref(), Some(AGENTS));
    assert!(uuid::Uuid::parse_str(&q("sessionId").unwrap()).is_ok());
    assert_eq!(sent[0].header("if-none-match"), None);
    assert_eq!(sent[0].header("authorization"), None);

    // Again: the cached reply's ETag; 304 keeps the cached settings.
    server.on("GET", ENDPOINT, |_| Reply::status(304));
    load(&client, &dir).await.unwrap();
    let sent = server.requests_to(ENDPOINT);
    assert_eq!(sent[1].header("if-none-match"), Some("\"etag-1\""));
    assert_eq!(setting("ostTestOnly", "flag"), Some(json!(7)));

    // A refusal is an error; the cached settings stay.
    server.json("GET", ENDPOINT, 503, json!({}));
    assert!(load(&client, &dir).await.is_err());
    assert_eq!(setting("ostTestOnly", "flag"), Some(json!(7)));

    // A personal account asks as Teams free, kept in its own file.
    let mut p = signed_in_config();
    p.set_identity(AccountIdentity {
        kind: AccountKind::Personal,
        mri: "8:live:.cid.1a2b3c4d5e6f7081".into(),
        object_id: "00000000-0000-0000-1a2b-3c4d5e6f7081".into(),
        tenant_id: None,
        display_name: None,
        upn: None,
    });
    let client = server.sign_in_with(p);
    server.json(
        "GET",
        ENDPOINT,
        200,
        json!({"TflNorthstar": {"ostTestOnly": {"flag": 8}}}),
    );
    load(&client, &dir).await.unwrap();
    let sent = server.requests_to(ENDPOINT);
    let last = sent.last().unwrap();
    assert_eq!(last.query("environment").as_deref(), Some("life"));
    assert_eq!(last.query("tenantId").as_deref(), Some(MSA_TENANT));
    assert_eq!(last.query("agents").as_deref(), Some(AGENTS_PERSONAL));
    assert_eq!(last.query("teamsLicenseCategory"), None);
    assert_eq!(last.header("if-none-match"), None);
    assert_eq!(setting("ostTestOnly", "flag"), Some(json!(8)));
    assert!(
        dir.join(cache_name(crate::config::profile().as_deref(), true))
            .exists()
    );

    // Not signed in: an error before any request.
    let before = server.requests().len();
    let client = server.sign_in_with(crate::config::Config::default());
    assert!(load(&client, &dir).await.is_err());
    assert_eq!(server.requests().len(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_licence_comes_from_the_config_or_a_fresh_exchange() {
    let server = MockServer::start();
    let mut c = signed_in_config();
    c.set_license_details(license());
    let client = server.sign_in_with(c);
    let l = super::license(&client).await.unwrap();
    assert_eq!(l["isFreemium"], false);
    assert_eq!(
        l["isCopilot"],
        crate::policy::current().copilot_allowed(),
        "Copilot only while the policy allows it"
    );
    assert!(server.requests().is_empty());

    // A personal account without one yet: none, nothing asked.
    let mut p = signed_in_config();
    p.set_identity(AccountIdentity {
        kind: AccountKind::Personal,
        mri: "8:live:.cid.1".into(),
        object_id: "00000000-0000-0000-0000-000000000001".into(),
        tenant_id: None,
        display_name: None,
        upn: None,
    });
    let client = server.sign_in_with(p);
    // (Another test may have fetched one for this process already.)
    let _ = super::license(&client).await;
    assert!(server.requests().is_empty());

    // Refreshing exchanges a token for a new Skype token and keeps its
    // licence in the config.
    server.sign_in();
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-minted", "token_type": "Bearer", "expires_in": 3600}),
    );
    let authz = "https://teams.microsoft.com/api/authsvc/v1.0/authz";
    server.json(
        "POST",
        authz,
        200,
        json!({"tokens": {"skypeToken": "new-skype", "expiresIn": 86399},
               "licenseDetails": {"isFreemium": true, "isCopilot": false}}),
    );
    let l = refresh_license().await.unwrap();
    assert_eq!(l["isFreemium"], true);
    assert_eq!(
        server.saved_config().unwrap().get_license_details(),
        Some(l)
    );
    let sent = server.requests_to(authz);
    assert!(
        sent[0]
            .header("authorization")
            .is_some_and(|a| a.starts_with("Bearer "))
    );
    // No licence in the answer, or a refusal: none.
    server.json("POST", authz, 200, json!({"tokens": {"skypeToken": "s"}}));
    assert_eq!(refresh_license().await, None);
    server.json("POST", authz, 401, json!({}));
    assert_eq!(refresh_license().await, None);
}
