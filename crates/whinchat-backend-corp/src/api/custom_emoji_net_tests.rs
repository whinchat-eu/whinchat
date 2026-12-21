// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Custom emoji against the local test server: the CSA list, add and
//! delete requests, the AMS picture and the effective policies.

use super::*;
use crate::test_support::{MockServer, Reply, signed_in_config};
use serde_json::json;

const AMS: &str = "https://us-api.asm.skype.com/v1/objects/";
const MT: &str = "https://teams.microsoft.com/api/mt/amer";

/// Answers Azure AD's token endpoint (the CSA and middle-tier tokens are
/// minted from the refresh token).
fn mint(server: &MockServer) {
    server.mint_tokens();
}

fn bearer(req: &crate::test_support::Request) -> bool {
    req.header("authorization")
        .is_some_and(|a| a.starts_with("Bearer ") && a.len() > 7)
}

#[tokio::test]
async fn lists_the_orgs_emoji_newest_first_without_deleted_ones() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    server.json(
        "GET",
        CSA,
        200,
        json!({"categories": [{"id": "customEmoji", "emoticons": [
            {"id": "first;0-a", "documentId": "0-a", "shortcuts": ["first"], "createdOn": "10", "creator": "8:orgid:x"},
            {"id": "second;0-b", "documentId": "0-b", "shortcuts": ["second"], "createdOn": 20},
            {"id": "gone;0-c", "isDeleted": true, "createdOn": 30},
            {"id": "not-an-emoji-id"}
        ]}]}),
    );
    let got = list(&client).await.unwrap();
    assert_eq!(
        got.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["second;0-b", "first;0-a"]
    );
    assert_eq!(got[1].created_on, 10);
    assert_eq!(got[1].creator, "8:orgid:x");
    let sent = server.requests_to(CSA);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].header("x-ms-client-type"), Some("web"));
    assert!(
        sent[0]
            .header("x-ms-request-id")
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
    );
    assert!(bearer(&sent[0]));
}

#[tokio::test]
async fn a_refused_list_is_an_error() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    server.json("GET", CSA, 503, json!({"error": "busy"}));
    let e = list(&client).await.unwrap_err();
    assert!(
        format!("{e:#}").contains("HTTP 503 listing custom emoji"),
        "{e:#}"
    );
    // A reply that isn't JSON fails as the reply.
    server.on("GET", CSA, |_| Reply::text(200, "not json"));
    let e = list(&client).await.unwrap_err();
    assert!(format!("{e:#}").contains("Custom emoji reply"), "{e:#}");
}

/// The AMS upload Teams does before the metadata: create the object for
/// the whole tenant, then put the picture.
fn ams_upload(server: &MockServer, id: &'static str) {
    server.json("POST", AMS, 201, json!({ "id": id }));
    server.on("PUT", AMS, |_| Reply::status(201));
}

#[tokio::test]
async fn adding_uploads_the_picture_for_the_tenant_then_the_metadata() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    ams_upload(&server, "0-wus-d1-abc");
    server.on("POST", CSA, |req| {
        assert_eq!(
            req.json(),
            json!({"shortcuts": ["party"], "documentId": "0-wus-d1-abc"})
        );
        assert_eq!(req.header("accept"), Some("application/json"));
        Reply::json(
            201,
            json!({"id": "party;0-wus-d1-abc", "documentId": "0-wus-d1-abc",
                   "shortcuts": ["party"], "createdOn": "1700", "creator": "me"}),
        )
    });
    let e = add(&client, "party", b"\x89PNG".to_vec()).await.unwrap();
    assert_eq!(
        e,
        CustomEmoji {
            id: "party;0-wus-d1-abc".into(),
            shortcut: "party".into(),
            document_id: "0-wus-d1-abc".into(),
            creator: "me".into(),
            created_on: 1700,
        }
    );
    let created = &server.requests_to(AMS)[0];
    assert_eq!(created.method, "POST");
    let body = created.json();
    assert_eq!(body["type"], "pish/image");
    assert_eq!(body["filename"], "party.png");
    assert_eq!(
        body["permissions"][format!("*:tid:{}", crate::test_support::TENANT)],
        json!(["read"])
    );
    assert_eq!(
        created.header("authorization"),
        Some("skype_token test-skype")
    );
    let put = server
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.path(), "/v1/objects/0-wus-d1-abc/content/imgpsh");
    assert_eq!(put.body, b"\x89PNG");
    let meta = &server.requests_to(CSA)[0];
    assert!(bearer(meta));
    assert_eq!(meta.header("x-ms-client-type"), Some("web"));
}

#[tokio::test]
async fn an_added_emoji_the_service_doesnt_describe_is_named_from_the_request() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    ams_upload(&server, "0-doc");
    server.on("POST", CSA, |_| Reply::status(201));
    let e = add(&client, "cat", vec![1]).await.unwrap();
    assert_eq!(
        (e.id.as_str(), e.shortcut.as_str(), e.document_id.as_str()),
        ("cat;0-doc", "cat", "0-doc")
    );
}

#[tokio::test]
async fn adding_says_why_the_service_refused() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    ams_upload(&server, "0-doc");
    let cases = [
        (Reply::status(409), AddError::AlreadyPresent),
        (Reply::status(403), AddError::NotAllowed),
        (
            Reply::json(
                400,
                json!({"title": "Max number of emojis 5000 has been exceeded"}),
            ),
            AddError::MaxLimitReached(5000),
        ),
        (
            Reply::json(400, json!({"title": "Bad shortcut"})),
            AddError::Other("Bad shortcut".into()),
        ),
        (
            Reply::text(400, "plain words"),
            AddError::Other("plain words".into()),
        ),
        (Reply::status(500), AddError::Other("HTTP 500".into())),
    ];
    for (reply, want) in cases {
        server.on("POST", CSA, move |_| reply.clone());
        assert_eq!(add(&client, "dup", vec![1]).await.unwrap_err(), want);
    }
}

#[tokio::test]
async fn a_failed_upload_stops_the_add_before_the_metadata() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    server.json("POST", AMS, 500, json!({}));
    match add(&client, "x", vec![1]).await {
        Err(AddError::Other(why)) => assert!(why.contains("HTTP 500"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(server.requests_to(CSA).is_empty());

    // An account without a tenant can't share with one.
    let mut c = signed_in_config();
    c.set_identity(crate::identity::AccountIdentity::work(
        crate::test_support::ME_OID,
        None,
        None,
        None,
    ));
    c.tenant_id = None;
    let client = server.sign_in_with(c);
    assert_eq!(
        add(&client, "x", vec![1]).await.unwrap_err(),
        AddError::Other("No tenant".into())
    );
}

#[tokio::test]
async fn deleting_names_the_emoji_and_reports_refusals() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    // Not an emoji id: nothing is sent.
    assert!(delete(&client, "laugh").await.is_err());
    assert!(server.requests_to(CSA).is_empty());

    server.on("DELETE", CSA, |_| Reply::status(204));
    delete(&client, "old;0-a").await.unwrap();
    let sent = server.requests_to(CSA);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].method, "DELETE");
    assert_eq!(sent[0].url, format!("{CSA}/old;0-a"));
    assert!(bearer(&sent[0]));

    server.on("DELETE", CSA, |_| Reply::text(403, "not yours"));
    let e = delete(&client, "old;0-a").await.unwrap_err();
    assert_eq!(e.to_string(), "HTTP 403 deleting the emoji: not yours");
}

#[tokio::test]
async fn pictures_come_from_the_media_gateway_with_the_skype_token() {
    let server = MockServer::start();
    let client = server.sign_in();
    // A document id that could change the path is refused.
    assert!(picture(&client, "../x").await.is_err());
    // The test region has no gateway.
    let e = picture(&client, "0-doc").await.unwrap_err();
    assert!(e.to_string().contains("No media gateway"), "{e}");

    let mut c = signed_in_config();
    let mut g = c.get_region_gtms().unwrap();
    g["amsV2"] = json!("https://us-prod.asyncgw.teams.microsoft.com/");
    c.set_region_gtms(g);
    let client = server.sign_in_with(c);
    server.on(
        "GET",
        "https://us-prod.asyncgw.teams.microsoft.com/v1/objects/0-doc/views/imgt2_anim",
        |_| Reply::bytes(200, "image/png", b"PNGDATA".to_vec()),
    );
    assert_eq!(picture(&client, "0-doc").await.unwrap(), b"PNGDATA");
    let sent = server.requests_to("https://us-prod.asyncgw.teams.microsoft.com/");
    assert_eq!(
        sent[0].header("authorization"),
        Some("skype_token test-skype")
    );
    assert_eq!(
        picture_url("https://gw", "d", false),
        "https://gw/v1/objects/d/views/imgt2"
    );
}

#[tokio::test]
async fn deletion_follows_the_messaging_policy() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    let policies = format!("{MT}/beta/users/effectivePolicies");
    server.on("POST", &policies, |req| {
        assert_eq!(req.json(), json!(["teamsMessagingPolicy"]));
        Reply::json(
            200,
            json!({"policies": [{"policyName": "teamsMessagingPolicy",
                    "policyValue": {"deleteCustomEmojis": true, "allowGiphy": false}}]}),
        )
    });
    assert!(deletion_allowed(&client).await.unwrap());
    assert!(bearer(&server.requests_to(&policies)[0]));

    // Unset is off.
    server.json("POST", &policies, 200, json!({"policies": []}));
    assert!(!deletion_allowed(&client).await.unwrap());

    server.on("POST", &policies, |_| Reply::text(403, "denied"));
    let e = messaging_policy(&client).await.unwrap_err();
    assert_eq!(e.to_string(), "HTTP 403 for effective policies: denied");

    server.on("POST", &policies, |_| Reply::text(200, "{oops"));
    let e = effective_policies(&client, &["x"]).await.unwrap_err();
    assert!(e.to_string().contains("Effective policies reply"), "{e}");

    assert_eq!(
        find_bool(&json!([1, {"a": {"k": false}}]), "k"),
        Some(false)
    );
    assert_eq!(find_bool(&json!({"k": "yes"}), "k"), None);
}
