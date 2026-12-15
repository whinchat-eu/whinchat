// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! People search, pictures and short profiles against the test server.

use super::*;
use crate::config::Config;
use crate::identity::{AccountIdentity, AccountKind};
use crate::test_support::{ME_OID, MockServer, Reply, signed_in_config};
use serde_json::json;

const MT: &str = "https://teams.microsoft.com/api/mt/amer";
const LIVE_MT: &str = "https://teams.live.com/api/mt";
const OTHER: &str = "00000000-0000-4000-8000-000000000027";

/// Azure AD's answer to every token mint (the middle tier's audience).
fn mint(server: &MockServer) {
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-minted", "token_type": "Bearer", "expires_in": 3600}),
    );
}

/// The request carries some middle-tier bearer (minted tokens are kept
/// process-wide, so which test minted it first varies).
fn has_bearer(req: &crate::test_support::Request) {
    let auth = req.header("authorization").unwrap_or_default();
    assert!(
        auth.starts_with("Bearer ") && auth.len() > 7,
        "no bearer: {auth:?}"
    );
}

/// A Teams free account (OST Personal 1's shape) on Teams free's middle tier.
fn personal_config() -> Config {
    let mut c = signed_in_config();
    c.set_identity(AccountIdentity {
        kind: AccountKind::Personal,
        mri: "8:live:.cid.1a2b3c4d5e6f7081".into(),
        object_id: "00000000-0000-0000-1a2b-3c4d5e6f7081".into(),
        tenant_id: None,
        display_name: Some("OST Personal 1".into()),
        upn: Some("personal1@outlook.test".into()),
    });
    c.tenant_id = None;
    c.auth_flow = Some(crate::auth::TEAMS_LIVE_FLOW.into());
    c.set_region_gtms(json!({
        "chatService": "https://teams.live.com/api/chatsvc/consumer",
        "middleTier": LIVE_MT,
    }));
    c
}

/// A Teams free MRI no other test asks for (the profile cache is shared).
fn fresh_live_mri() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("8:live:.cid.{}", &id[..16])
}

#[tokio::test]
async fn people_search_quotes_the_term_and_leaves_you_out() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        "https://graph.microsoft.com/v1.0/users?",
        200,
        json!({"value": [
            {"id": ME_OID.to_uppercase(), "displayName": "Test User", "mail": "me@x.test"},
            {"id": OTHER, "displayName": "Ann Lee", "mail": "ann@x.test", "jobTitle": "Engineer"},
            {"id": "", "displayName": "No id"},
            {"id": "b", "displayName": "Bare"}
        ]}),
    );
    let got = search_people(&client, "  a\"n\\n  ").await.unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(
        (
            got[0].id.as_str(),
            got[0].name.as_str(),
            got[0].job_title.as_str()
        ),
        (OTHER, "Ann Lee", "Engineer")
    );
    // Missing fields read as empty.
    assert_eq!((got[1].mail.as_str(), got[1].job_title.as_str()), ("", ""));
    let sent = server.requests_to("https://graph.microsoft.com/v1.0/users?");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].query("$search").as_deref(),
        Some("\"displayName:ann\" OR \"mail:ann\"")
    );
    assert_eq!(sent[0].query("$top").as_deref(), Some("10"));
    assert_eq!(
        sent[0].query("$select").as_deref(),
        Some("id,displayName,mail,jobTitle")
    );
    assert_eq!(sent[0].header("consistencylevel"), Some("eventual"));
    assert_eq!(sent[0].header("authorization"), Some("Bearer test-graph"));

    // With you included (the status message picker).
    let all = search_directory(&client, "ann", true).await.unwrap();
    assert_eq!(all.len(), 3);
    assert!(all[0].id.eq_ignore_ascii_case(ME_OID));

    // A blank query asks nothing.
    assert!(search_people(&client, "   ").await.unwrap().is_empty());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn people_search_fails_on_an_error_answer_and_reads_no_value_as_none() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        "https://graph.microsoft.com/v1.0/users?",
        403,
        json!({"error": {"code": "Authorization_RequestDenied"}}),
    );
    let err = search_people(&client, "ann").await.unwrap_err();
    assert!(format!("{err:#}").contains("403"), "{err:#}");
    server.json(
        "GET",
        "https://graph.microsoft.com/v1.0/users?",
        200,
        json!({}),
    );
    assert!(search_people(&client, "ann").await.unwrap().is_empty());
    server.on("GET", "https://graph.microsoft.com/v1.0/users?", |_| {
        Reply::text(200, "not json")
    });
    assert!(search_people(&client, "ann").await.is_err());
}

#[tokio::test]
async fn user_ids_by_mail_try_the_sign_in_name_then_the_mail_filter() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        "https://graph.microsoft.com/v1.0/users/ann%40x.test",
        200,
        json!({"id": OTHER}),
    );
    assert_eq!(user_id_by_mail(&client, "ann@x.test").await.unwrap(), OTHER);
    let sent = server.requests_to("https://graph.microsoft.com/v1.0/users/ann%40x.test");
    assert_eq!(sent[0].query("$select").as_deref(), Some("id"));

    // Not a sign-in name: the mail filter, with the quote doubled.
    server.json(
        "GET",
        "https://graph.microsoft.com/v1.0/users?$filter",
        200,
        json!({"value": [{"id": "from-filter"}]}),
    );
    assert_eq!(
        user_id_by_mail(&client, "o'brien@x.test").await.unwrap(),
        "from-filter"
    );
    let sent = server.requests_to("https://graph.microsoft.com/v1.0/users?$filter");
    assert_eq!(
        sent[0].query("$filter").as_deref(),
        Some("mail eq 'o''brien@x.test'")
    );
    assert_eq!(sent[0].query("$top").as_deref(), Some("1"));

    // Nobody: an error naming it.
    server.json(
        "GET",
        "https://graph.microsoft.com/v1.0/users?$filter",
        200,
        json!({"value": []}),
    );
    let err = user_id_by_mail(&client, "nobody@x.test").await.unwrap_err();
    assert!(format!("{err}").contains("No such person"));

    // Not an address: nothing is asked.
    let before = server.requests().len();
    for bad in ["no-at-sign", "a b@x.test", "a/b@x.test"] {
        assert!(user_id_by_mail(&client, bad).await.is_err(), "{bad}");
    }
    assert!(
        user_id_by_mail(&client, &format!("{}@x.test", "a".repeat(260)))
            .await
            .is_err()
    );
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn the_tenants_privacy_statement_else_microsofts() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    let url = format!("{MT}/beta/tenant/privacyProfile");
    server.json(
        "GET",
        &url,
        200,
        json!({"statementUrl": "https://contoso.test/privacy"}),
    );
    assert_eq!(
        privacy_statement_url(&client).await,
        "https://contoso.test/privacy"
    );
    has_bearer(&server.requests_to(&url)[0]);

    server.json("GET", &url, 403, json!({}));
    assert_eq!(
        privacy_statement_url(&client).await,
        MICROSOFT_PRIVACY_STATEMENT
    );
    server.json(
        "GET",
        &url,
        200,
        json!({"statementUrl": "ftp://plain.test"}),
    );
    assert_eq!(
        privacy_statement_url(&client).await,
        MICROSOFT_PRIVACY_STATEMENT
    );

    // No middle tier in the regional settings: Microsoft's, nothing asked.
    let mut c = signed_in_config();
    c.set_region_gtms(json!({"chatService": "https://amer.ng.msg.teams.microsoft.com"}));
    let client = server.sign_in_with(c);
    let before = server.requests().len();
    assert_eq!(
        privacy_statement_url(&client).await,
        MICROSOFT_PRIVACY_STATEMENT
    );
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn pictures_of_people_and_teams_by_object_id() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    let person = format!("{MT}/beta/users/{ME_OID}/profilepicturev2/8:orgid:{OTHER}");
    server.on("GET", &person, |_| {
        Reply::bytes(200, "image/jpeg", vec![0xff, 0xd8, 0xff])
    });
    let got = photo(&client, PhotoOwner::User, OTHER, "Ann Lee")
        .await
        .unwrap();
    assert_eq!(got, Some(vec![0xff, 0xd8, 0xff]));
    let sent = server.requests_to(&person);
    assert_eq!(sent[0].query("displayname").as_deref(), Some("Ann Lee"));
    assert_eq!(sent[0].query("size").as_deref(), Some("HR196x196"));
    has_bearer(&sent[0]);
    assert_eq!(sent[0].header("cookie"), None);

    // A team's, at its one size.
    let team = format!("{MT}/beta/users/{ME_OID}/profilepicturev2/teams/{OTHER}");
    server.on("GET", &team, |_| Reply::bytes(200, "image/png", vec![1]));
    assert_eq!(
        photo(&client, PhotoOwner::Team, OTHER, "Team A")
            .await
            .unwrap(),
        Some(vec![1])
    );
    let sent = server.requests_to(&team);
    assert_eq!(sent[0].query("displayName").as_deref(), Some("Team A"));
    assert_eq!(sent[0].query("size"), None);

    // None for 404, 204 and an empty body; an error for others.
    for (status, body) in [(404, vec![1]), (204, vec![]), (200, vec![])] {
        server.on("GET", &person, move |_| {
            Reply::bytes(status, "image/jpeg", body.clone())
        });
        assert_eq!(
            photo(&client, PhotoOwner::User, OTHER, "Ann")
                .await
                .unwrap(),
            None,
            "{status}"
        );
    }
    server.on("GET", &person, |_| Reply::status(500));
    let err = photo(&client, PhotoOwner::User, OTHER, "Ann")
        .await
        .unwrap_err();
    assert!(format!("{err}").contains("HTTP 500"));

    // Not an object id: refused before any request.
    let before = server.requests().len();
    for bad in ["short", "../../../../../etc/passwd/xxxxxxxxxxxxxxxxxxx"] {
        assert!(photo(&client, PhotoOwner::User, bad, "x").await.is_err());
    }
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn pictures_by_name_by_mail_and_of_teams_free_people() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    // A guest's initials picture, by name.
    let named = format!("{MT}/beta/users/defaultProfilePictureV2");
    server.on("GET", &named, |_| Reply::bytes(200, "image/png", vec![7]));
    assert_eq!(
        photo(&client, PhotoOwner::Named, "", "Guest One")
            .await
            .unwrap(),
        Some(vec![7])
    );
    let sent = server.requests_to(&named);
    assert_eq!(sent[0].query("displayname").as_deref(), Some("Guest One"));
    assert_eq!(sent[0].query("size").as_deref(), Some("HR196x196"));
    assert!(photo(&client, PhotoOwner::Named, "", "  ").await.is_err());

    // An organizer by mail: their id, then their picture.
    server.json(
        "GET",
        "https://graph.microsoft.com/v1.0/users/ann%40x.test",
        200,
        json!({"id": OTHER}),
    );
    let person = format!("{MT}/beta/users/{ME_OID}/profilepicturev2/8:orgid:{OTHER}");
    server.on("GET", &person, |_| Reply::bytes(200, "image/png", vec![9]));
    assert_eq!(
        photo(&client, PhotoOwner::Mail, "ann@x.test", "Ann")
            .await
            .unwrap(),
        Some(vec![9])
    );
    assert!(
        photo(&client, PhotoOwner::Mail, "not mail", "Ann")
            .await
            .is_err()
    );

    // Someone on Teams free, asked for under your own user.
    let consumer = format!("{MT}/beta/users/{ME_OID}/profilepicturev2/8:live:.cid.a1b2c3d4e5f6071");
    server.on("GET", &consumer, |_| {
        Reply::bytes(200, "image/png", vec![3])
    });
    assert_eq!(
        photo(
            &client,
            PhotoOwner::Consumer,
            "live:.cid.a1b2c3d4e5f6071",
            "OST Personal 2"
        )
        .await
        .unwrap(),
        Some(vec![3])
    );
    assert_eq!(
        server.requests_to(&consumer)[0].query("size").as_deref(),
        Some("HR196x196")
    );
    let before = server.requests().len();
    assert!(
        photo(&client, PhotoOwner::Consumer, "live:.cid/../x", "x")
            .await
            .is_err()
    );
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn a_group_chats_picture_merges_its_first_three_other_members() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    let thread = "19:abc@thread.v2";
    let me = format!("8:orgid:{ME_OID}");
    server.json(
        "GET",
        "https://amer.ng.msg.teams.microsoft.com/v1/threads/19%3Aabc%40thread.v2",
        200,
        json!({"members": [
            {"id": me}, {"id": "8:orgid:B"}, {"id": "8:orgid:c"}, {"id": "28:bot"}
        ]}),
    );
    let short = format!("{MT}/beta/users/fetchShortProfile");
    server.json(
        "POST",
        &short,
        200,
        json!({"value": [
            {"mri": "8:orgid:b", "displayName": "Bea"},
            {"mri": "8:orgid:c", "displayName": "Cy"},
            {"mri": me, "displayName": "Test User"}
        ]}),
    );
    let merged = format!("{MT}/beta/users/{ME_OID}/mergedProfilePicturev2");
    server.on("GET", &merged, |_| Reply::bytes(200, "image/png", vec![5]));
    assert_eq!(
        photo(&client, PhotoOwner::Chat, thread, "").await.unwrap(),
        Some(vec![5])
    );
    let members = server.requests_to("https://amer.ng.msg.teams.microsoft.com/v1/threads/");
    assert_eq!(
        members[0].query("view").as_deref(),
        Some("msnp24Equivalent")
    );
    assert_eq!(
        members[0].header("authentication"),
        Some("skypetoken=test-skype")
    );
    let asked = server.requests_to(&short);
    assert_eq!(
        asked[0].json(),
        json!([me, "8:orgid:b", "8:orgid:c"]),
        "bots aren't asked for"
    );
    assert_eq!(asked[0].query("enableGuest").as_deref(), Some("true"));
    let got = server.requests_to(&merged);
    assert_eq!(got[0].query("size").as_deref(), Some("HR64x64"));
    let users: serde_json::Value =
        serde_json::from_str(&got[0].query("usersInfo").unwrap()).unwrap();
    assert_eq!(users[0]["displayName"], "Bea");
    assert_eq!(users[1]["userId"], "8:orgid:c");
    assert_eq!(users.as_array().unwrap().len(), 2);

    // Only you in it: nothing to draw.
    server.json(
        "POST",
        &short,
        200,
        json!({"value": [{"mri": me, "displayName": "Test User"}]}),
    );
    assert!(photo(&client, PhotoOwner::Chat, thread, "").await.is_err());
    // Not a chat id.
    for bad in ["48:notes", "19:a/b@thread.v2", "19:a?x"] {
        assert!(photo(&client, PhotoOwner::Chat, bad, "").await.is_err());
    }

    // No middle tier: no picture.
    let mut c = signed_in_config();
    c.set_region_gtms(json!({"chatService": "https://amer.ng.msg.teams.microsoft.com"}));
    let client = server.sign_in_with(c);
    assert!(photo(&client, PhotoOwner::User, OTHER, "x").await.is_err());
}

#[tokio::test]
async fn teams_free_pictures_use_the_middle_tiers_cookie_and_origin() {
    let server = MockServer::start();
    let client = server.sign_in_with(personal_config());
    let cookie_url = format!("{LIVE_MT}/beta/imageauth/cookie");
    server.on("POST", &cookie_url, |_| {
        Reply::status(200)
            .header("set-cookie", "authtoken=abc; Path=/; Secure; HttpOnly")
            .header("set-cookie", "skypetoken_asm=x=y; Path=/")
    });
    let pics = format!("{LIVE_MT}/beta/users/");
    server.on("GET", &pics, |_| Reply::bytes(200, "image/png", vec![4]));

    // Another Teams free person: by their MRI, with their account image.
    assert_eq!(
        photo(
            &client,
            PhotoOwner::Consumer,
            "live:.cid.a1b2c3d4e5f6071",
            "OST Personal 2"
        )
        .await
        .unwrap(),
        Some(vec![4])
    );
    // Yourself, by your object id: your cid MRI.
    photo(
        &client,
        PhotoOwner::User,
        "00000000-0000-0000-1a2b-3c4d5e6f7081",
        "Me",
    )
    .await
    .unwrap();
    // A work user, by object id.
    photo(&client, PhotoOwner::User, OTHER, "Ann")
        .await
        .unwrap();

    let cookie = server.requests_to(&cookie_url);
    assert!(cookie.len() <= 1, "the cookie is kept");
    if let Some(c) = cookie.first() {
        assert_eq!(c.header("authorization"), Some("Bearer test-access"));
        assert_eq!(c.header("x-skypetoken"), Some("test-skype"));
        assert_eq!(c.header("x-ms-client-type"), Some("web"));
        assert_eq!(c.header("origin"), Some("https://teams.live.com"));
        assert_eq!(c.header("content-length"), Some("0"));
    }
    let got = server.requests_to(&pics);
    assert_eq!(got.len(), 3);
    assert_eq!(
        got[0].path(),
        "/api/mt/beta/users/8:live:.cid.a1b2c3d4e5f6071/profilepicturev2"
    );
    assert_eq!(
        got[0].query("imageUri").as_deref(),
        Some(
            "https://substrate.office.com/profile/v1.0/users/cid:0A1B2C3D4E5F6071/image/$value?hashKey=''"
        )
    );
    assert_eq!(got[0].header("origin"), Some("https://teams.live.com"));
    assert_eq!(got[0].header("referer"), Some("https://teams.live.com/v2/"));
    assert!(got[0].header("cookie").unwrap().contains("authtoken="));
    assert_eq!(got[0].header("authorization"), None);
    assert_eq!(
        got[1].path(),
        "/api/mt/beta/users/8:live:.cid.1a2b3c4d5e6f7081/profilepicturev2"
    );
    assert_eq!(
        got[2].path(),
        format!("/api/mt/beta/users/8:orgid:{OTHER}/profilepicturev2")
    );
    assert_eq!(got[2].query("imageUri"), None);

    // Not a person's id: refused.
    let before = server.requests().len();
    assert!(
        photo(&client, PhotoOwner::User, "not-a-guid", "x")
            .await
            .is_err()
    );
    assert!(
        photo(&client, PhotoOwner::Consumer, "live:a..b", "x")
            .await
            .is_err()
    );
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn short_profiles_ask_teams_free_people_and_work_users_apart() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    let live = fresh_live_mri();
    let tfl = format!("{MT}/beta/users/fetchTflProfiles");
    let live_reply = live.clone();
    server.on("POST", &tfl, move |_| {
        Reply::json(
            200,
            json!({"resolvedUsers": [
                {"mri": live_reply, "displayName": "Free One",
                 "emailsInfo": [{"address": "free@outlook.test", "visibility": "Private"}]},
                {"mri": "8:orgid:not-free", "displayName": "W"}
            ]}),
        )
    });
    let short = format!("{MT}/beta/users/fetchShortProfile");
    server.json(
        "POST",
        &short,
        200,
        json!({"value": [
            {"mri": "8:orgid:b", "displayName": "Bea", "email": "bea@x.test"},
            {"mri": "8:orgid:c", "displayName": "",
             "emailsInfo": [{"address": "c@x.test"}]}
        ]}),
    );
    let mris = vec![
        "8:orgid:b".to_string(),
        live.clone(),
        "8:orgid:c".to_string(),
        "28:bot".to_string(),
    ];
    let got = short_profile_records(&client, &mris).await.unwrap();
    assert_eq!(got.len(), 3);
    assert_eq!(got[0]["mri"], live.as_str());
    assert_eq!(got[0]["email"], "free@outlook.test");
    assert_eq!(got[0]["emailPrivate"], true);
    assert_eq!(got[1]["email"], "bea@x.test");
    assert_eq!(got[2]["email"], "c@x.test");

    let asked = server.requests_to(&tfl);
    assert_eq!(asked[0].json(), json!({"mris": [live]}));
    assert_eq!(asked[0].header("x-ms-client-caller"), Some("chatList"));
    assert_eq!(asked[0].query("edEnabled").as_deref(), Some("false"));
    has_bearer(&asked[0]);
    let asked = server.requests_to(&short);
    assert_eq!(asked[0].json(), json!(["8:orgid:b", "8:orgid:c"]));
    assert_eq!(asked[0].header("x-skypetoken"), None);

    // Names only, for those with one.
    let names = short_profiles(&client, &mris).await.unwrap();
    assert_eq!(
        names,
        vec![
            (live.clone(), "Free One".to_string()),
            ("8:orgid:b".to_string(), "Bea".to_string())
        ]
    );
    // The Teams free profile was kept: asked once.
    assert_eq!(server.requests_to(&tfl).len(), 1);

    // Only Teams free people: no short-profile request.
    let before = server.requests_to(&short).len();
    let got = short_profile_records(&client, std::slice::from_ref(&live))
        .await
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(server.requests_to(&short).len(), before);

    // fetchTflProfiles failing leaves the work users' profiles.
    server.json("POST", &tfl, 500, json!({}));
    let got = short_profile_records(&client, &[fresh_live_mri(), "8:orgid:b".into()])
        .await
        .unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0]["mri"], "8:orgid:b");
    // fetchShortProfile failing is an error.
    server.json("POST", &short, 503, json!({}));
    assert!(
        short_profile_records(&client, &["8:orgid:b".into()])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn teams_free_reads_short_profiles_and_federated_work_users() {
    let server = MockServer::start();
    let client = server.sign_in_with(personal_config());
    let short = format!("{LIVE_MT}/beta/users/fetchShortProfile");
    let fed = format!("{LIVE_MT}/beta/users/fetchFederated");
    server.json(
        "POST",
        &short,
        200,
        json!({"value": [
            {"mri": "8:live:.cid.a1b2c3d4e5f6071", "displayName": "OST Personal 2", "type": "TFLUser",
             "emailsInfo": [{"address": "p2@outlook.test"}]},
            {"mri": "8:live:nobody", "displayName": "  "}
        ]}),
    );
    server.json(
        "POST",
        &fed,
        200,
        json!({"value": [{"mri": format!("8:orgid:{OTHER}"), "displayName": "Ann", "email": "ann@x.test", "type": "Federated"}]}),
    );
    let mris = vec![
        "8:live:.cid.a1b2c3d4e5f6071".to_string(),
        format!("8:orgid:{OTHER}"),
        "8:live:nobody".to_string(),
        "19:not-a-person@thread.v2".to_string(),
    ];
    let got = short_profile_records(&client, &mris).await.unwrap();
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0]["email"], "p2@outlook.test");
    assert_eq!(got[1]["email"], "ann@x.test");

    let asked = server.requests_to(&short);
    assert_eq!(
        asked[0].json(),
        json!(["8:live:.cid.a1b2c3d4e5f6071", "8:live:nobody"])
    );
    assert_eq!(asked[0].query("ggEnabled").as_deref(), Some("true"));
    assert_eq!(asked[0].header("x-ms-client-type"), Some("cdlworker"));
    assert_eq!(asked[0].header("authorization"), Some("Bearer test-access"));
    assert_eq!(asked[0].header("x-skypetoken"), Some("test-skype"));
    let asked = server.requests_to(&fed);
    assert_eq!(asked[0].json(), json!([format!("8:orgid:{OTHER}")]));

    // Only work users: one request; an error answer fails it.
    let before = server.requests_to(&short).len();
    server.json("POST", &fed, 401, json!({}));
    assert!(
        short_profile_records(&client, &[format!("8:orgid:{OTHER}")])
            .await
            .is_err()
    );
    assert_eq!(server.requests_to(&short).len(), before);
}

#[tokio::test]
async fn a_chats_teams_free_inviter_is_read_with_their_address() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    let tfl = format!("{MT}/beta/users/fetchTflProfiles");
    let mri = fresh_live_mri();
    let reply_mri = mri.clone();
    server.on("POST", &tfl, move |_| {
        Reply::json(
            200,
            json!({"resolvedUsers": [
                {"mri": "8:live:.cid.0000000000000001", "displayName": "Someone else"},
                {"mri": reply_mri, "displayName": "Inviter",
                 "emailsInfo": [{"address": "inv@outlook.test", "visibility": "Private"}]}
            ]}),
        )
    });
    let thread = "19:req@thread.v2";
    let got = tfl_inviter(&client, &mri, thread).await.unwrap();
    assert_eq!(got["displayName"], "Inviter");
    assert_eq!(got["email"], "inv@outlook.test");
    assert_eq!(got["emailPrivate"], true);
    let asked = server.requests_to(&tfl);
    assert_eq!(asked[0].json()["invitersToThreads"][&mri], thread);
    assert_eq!(asked[0].header("x-ms-client-caller"), Some("chatRequest"));
    // Kept: not asked again.
    assert!(tfl_inviter(&client, &mri, thread).await.is_some());
    assert_eq!(server.requests_to(&tfl).len(), 1);

    // An error answer is remembered as nobody.
    server.json("POST", &tfl, 500, json!({}));
    let other = fresh_live_mri();
    assert!(tfl_inviter(&client, &other, thread).await.is_none());
    assert!(tfl_inviter(&client, &other, thread).await.is_none());
    assert_eq!(server.requests_to(&tfl).len(), 2);

    // Work users and non-chats aren't asked about.
    assert!(tfl_inviter(&client, "8:orgid:x", thread).await.is_none());
    assert!(tfl_inviter(&client, &mri, "48:notes").await.is_none());
    assert_eq!(server.requests_to(&tfl).len(), 2);
}

#[test]
fn short_names_for_names_starting_with_neither_part() {
    assert_eq!(
        short_name("en-us", "Lee", "Ann", "Dr. Ann Lee"),
        "Dr. Ann Lee"
    );
    // Both parts are the same word: the whole name.
    assert_eq!(short_name("en-us", "Kim", "Kim", "Kim Kim"), "Kim Kim");
    assert_eq!(short_name("ja-jp", "", "", "山田"), "山田");
}
