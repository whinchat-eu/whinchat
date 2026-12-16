// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The People app's contacts requests (the middle tier's contacts v3,
//! people search and user settings lists) against the local test server.

use super::*;
use crate::test_support::{MockServer, Reply, TENANT};
use serde_json::json;

const MT: &str = "https://teams.microsoft.com/api/mt/amer";
const AMY: &str = "8:orgid:aaaaaaaa-0000-0000-0000-000000000001";

/// Azure AD's answer when the middle-tier token is minted (it's kept
/// across tests, so the tests only check that a bearer token went).
fn mint(server: &MockServer) {
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({ "access_token": "test-mt", "token_type": "Bearer", "expires_in": 3600 }),
    );
}

fn bearer(req: &crate::test_support::Request) {
    let a = req.header("authorization").unwrap_or_default();
    assert!(a.starts_with("Bearer ") && a.len() > 7, "{a}");
}

fn contacts_url() -> String {
    format!("{MT}/beta/contactsv3/")
}

/// The contacts service with two pages: Zed, then Amy (unnamed, in the
/// directory) and Bob.
fn two_pages(server: &MockServer) {
    server.on("GET", &contacts_url(), |req| {
        match req.query("skipToken").as_deref() {
            None => Reply::json(
                200,
                json!({ "contacts": [
                    { "id": "Z1=", "names": [{ "first": "Zed" }], "tags": [{ "displayName": "Work", "color": "Blue" }] }
                ], "skipToken": "page 2/x" }),
            ),
            Some("page 2/x") => Reply::json(
                200,
                json!({ "value": [
                    { "id": "A1", "mri": AMY, "names": [{ "displayName": "" }], "emails": [{ "address": "amy@contoso.test" }],
                      "tags": [{ "id": "t1", "displayName": "Work" }, { "displayName": "Home", "color": { "backgroundColor": "Green" } }] },
                    { "id": "B1", "names": [{ "first": "Bob", "last": "Brown" }] }
                ], "nextSkipToken": "" }),
            ),
            Some(_) => Reply::status(400),
        }
    });
}

#[tokio::test]
async fn list_reads_every_page_and_names_directory_contacts() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    two_pages(&server);
    server.json(
        "POST",
        &format!("{MT}/beta/users/fetchShortProfile"),
        200,
        json!({ "value": [{ "mri": AMY, "displayName": "Amy Able", "givenName": "Amy", "surname": "Able" }] }),
    );
    let (list, cats) = list(&client).await.unwrap();
    let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Amy Able", "Bob Brown", "Zed"]);
    assert_eq!(list[0].first, "Amy");
    assert_eq!(
        cats,
        vec![
            Category {
                name: "Home".into(),
                color: "Green".into()
            },
            Category {
                name: "Work".into(),
                color: "Blue".into()
            }
        ]
    );
    let pages = server.requests_to(&contacts_url());
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].query("pageSize").as_deref(), Some("200"));
    assert_eq!(pages[0].header("x-ms-client-caller"), Some("PeopleApp"));
    bearer(&pages[0]);
    // The token goes encoded.
    assert!(
        pages[1].url.contains("skipToken=page+2%2Fx"),
        "{}",
        pages[1].url
    );
    let short = server.requests_to(&format!("{MT}/beta/users/fetchShortProfile"));
    assert_eq!(short[0].json(), json!([AMY]));
}

#[tokio::test]
async fn list_keeps_contacts_when_profiles_fail_and_errors_on_a_refusal() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    two_pages(&server);
    server.json(
        "POST",
        &format!("{MT}/beta/users/fetchShortProfile"),
        500,
        json!({}),
    );
    let (got, _) = list(&client).await.unwrap();
    assert_eq!(got[0].name, "amy@contoso.test");

    server.json("GET", &contacts_url(), 429, json!({}));
    let err = list(&client).await.unwrap_err();
    assert!(format!("{err}").contains("HTTP 429 for contacts"), "{err}");
    server.on("GET", &contacts_url(), |_| Reply::text(200, "nope"));
    assert!(list(&client).await.is_err());
}

#[tokio::test]
async fn create_posts_the_new_contact_and_reads_it_back() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    server.json(
        "POST",
        &contacts_url(),
        201,
        json!({ "id": "N1=", "names": [{ "displayName": "Amy Able", "first": "Amy", "last": "Able" }],
                "phones": [{ "number": "555", "type": "Mobile" }] }),
    );
    let new = NewContact {
        first: " Amy ".into(),
        last: "Able".into(),
        mobile: "555".into(),
        company: "Contoso".into(),
        ..Default::default()
    };
    let c = create(&client, &new).await.unwrap();
    assert_eq!(c.id, "N1=");
    assert_eq!(c.mobile, "555");
    let sent = server.requests_to(&contacts_url());
    let body = sent[0].json();
    assert_eq!(body, new_body(&new).unwrap());
    assert_eq!(body["names"][0]["first"], "Amy");
    assert_eq!(
        body["positions"][0]["detail"]["company"]["displayName"],
        "Contoso"
    );
    assert_eq!(sent[0].header("x-ms-client-caller"), Some("PeopleApp"));
    bearer(&sent[0]);

    // An empty answer, and a refusal (its text in the error).
    server.json("POST", &contacts_url(), 200, json!({}));
    let err = create(&client, &new).await.unwrap_err();
    assert!(format!("{err}").contains("came back empty"));
    server.json("POST", &contacts_url(), 400, json!({ "error": "bad name" }));
    let err = create(&client, &new).await.unwrap_err();
    assert!(format!("{err}").contains("bad name"), "{err}");
    // A contact without a name or email isn't sent.
    let before = server.requests().len();
    assert!(create(&client, &NewContact::default()).await.is_err());
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn favorites_and_speed_dial_patch_the_contact() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    server.json("PATCH", &contacts_url(), 200, json!({}));
    set_favorite(&client, "ab/c+d=", AMY, "amy@contoso.test", true)
        .await
        .unwrap();
    set_speed_dial(&client, "B1", "", "", false).await.unwrap();
    let sent = server.requests_to(&contacts_url());
    assert_eq!(sent.len(), 2);
    // '/' becomes '-', then the id is encoded.
    assert_eq!(sent[0].path(), "/api/mt/amer/beta/contactsv3/ab-c%2Bd%3D");
    assert_eq!(sent[0].query("isConcatenatedId").as_deref(), Some("false"));
    assert_eq!(
        sent[0].json(),
        favorite_body("ab/c+d=", AMY, "amy@contoso.test", true)
    );
    assert_eq!(
        sent[1].json(),
        json!({ "id": "B1", "systemTags": [{ "displayName": "Favorites", "action": "Delete" }] })
    );

    server.json("PATCH", &contacts_url(), 404, json!({}));
    let err = set_favorite(&client, "B1", "", "", false)
        .await
        .unwrap_err();
    assert!(format!("{err}").contains("404 changing favorites"), "{err}");
    let before = server.requests().len();
    assert!(
        set_speed_dial(&client, "bad id!", "", "", true)
            .await
            .is_err()
    );
    assert!(set_favorite(&client, "", "", "", true).await.is_err());
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn categories_and_edits_send_the_contact_back_changed() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    two_pages(&server);
    server.json(
        "POST",
        &format!("{MT}/beta/users/fetchShortProfile"),
        200,
        json!({ "value": [] }),
    );
    server.json("PATCH", &contacts_url(), 200, json!({}));
    let (list, _) = list(&client).await.unwrap();
    let amy = list.iter().find(|c| c.id == "A1").unwrap().clone();
    let bob = list.iter().find(|c| c.id == "B1").unwrap().clone();

    // Removing Work from Amy: her other tag kept, Work's id sent.
    set_category(&client, &amy, "Work", "", false)
        .await
        .unwrap();
    let patch = server
        .requests_to(&format!("{MT}/beta/contactsv3/A1"))
        .pop()
        .unwrap();
    let body = patch.json();
    assert_eq!(body["mri"], AMY);
    assert_eq!(body["defaultEmail"], "amy@contoso.test");
    assert_eq!(
        body["tags"],
        json!([
            { "displayName": "Home", "color": { "backgroundColor": "Green" } },
            { "displayName": "Work", "action": "Delete", "id": "t1" }
        ])
    );

    // Bob's edit: his name and a phone.
    edit(
        &client,
        &bob,
        &ContactEdit {
            first: "Robert".into(),
            last: "Brown".into(),
            phone: "555 0100".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let patch = server
        .requests_to(&format!("{MT}/beta/contactsv3/B1"))
        .pop()
        .unwrap();
    let body = patch.json();
    assert_eq!(body["names"][0]["first"], "Robert");
    assert_eq!(body["names"][0]["action"], "Patch");
    assert_eq!(body["phones"][0]["number"], "555 0100");
    assert_eq!(body["phones"][0]["action"], "Post");

    // A contact that's gone, or an invalid category, sends no change.
    let patches = server
        .requests()
        .iter()
        .filter(|r| r.method == "PATCH")
        .count();
    let gone = Contact {
        id: "GONE".into(),
        ..Default::default()
    };
    let err = set_category(&client, &gone, "Work", "", true)
        .await
        .unwrap_err();
    assert!(format!("{err}").contains("gone"));
    assert!(edit(&client, &gone, &ContactEdit::default()).await.is_err());
    assert!(set_category(&client, &amy, "  ", "", true).await.is_err());
    assert!(
        edit(
            &client,
            &bob,
            &ContactEdit {
                first: String::new(),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|r| r.method == "PATCH")
            .count(),
        patches
    );
}

#[tokio::test]
async fn the_picker_searches_people_as_teams() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    server.json(
        "POST",
        &format!("{MT}/beta/users/searchV2"),
        200,
        json!({ "value": [
            { "objectId": "9edc", "objectType": "User", "displayName": "OST Test 2", "mail": "test-account2@contoso.test",
              "id": format!("9edc@{TENANT}") },
            { "objectId": "g1", "objectType": "Group", "displayName": "A group" },
            { "displayName": "No id" }
        ] }),
    );
    let found = search_people(&client, "  ost ").await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "OST Test 2");
    assert_eq!(found[0].mri, "8:orgid:9edc");
    assert_eq!(found[0].tenant_id, TENANT);
    assert_eq!(found[0].detail, "TEST-ACCOUNT2");
    let sent = server.requests_to(&format!("{MT}/beta/users/searchV2"));
    assert_eq!(sent[0].text(), "ost");
    assert_eq!(sent[0].header("content-type"), Some("text/plain"));
    assert_eq!(sent[0].query("source").as_deref(), Some("allTrue"));
    assert_eq!(sent[0].query("includeBots").as_deref(), Some("true"));
    bearer(&sent[0]);

    // The status note's @ search sends the text as typed.
    status_note_people(&client, "@o").await.unwrap();
    let sent = server.requests_to(&format!("{MT}/beta/users/searchV2"));
    assert_eq!(sent[1].text(), "@o");
    assert_eq!(sent[1].query("source").as_deref(), Some("statusNote"));
    assert_eq!(sent[1].query("includeEDUsers").as_deref(), Some("true"));

    // Nothing typed: no request.
    assert!(search_people(&client, "   ").await.unwrap().is_empty());
    assert_eq!(
        server
            .requests_to(&format!("{MT}/beta/users/searchV2"))
            .len(),
        2
    );
    server.json("POST", &format!("{MT}/beta/users/searchV2"), 500, json!({}));
    assert!(search_people(&client, "x").await.is_err());
}

#[tokio::test]
async fn add_picked_and_delete() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    server.json("POST", &contacts_url(), 201, json!({ "id": "N2" }));
    let picked = PickedContact {
        first: "Amy".into(),
        email: "amy@contoso.test".into(),
        ..Default::default()
    };
    add_picked(&client, &picked).await.unwrap();
    let sent = server.requests_to(&contacts_url());
    assert_eq!(sent[0].json(), picked_body(&picked).unwrap());
    assert_eq!(sent[0].header("x-ms-client-caller"), Some("PeopleApp"));

    server.json("POST", &contacts_url(), 403, json!({}));
    let err = add_picked(&client, &picked).await.unwrap_err();
    assert!(format!("{err}").contains("403 adding"), "{err}");
    let before = server.requests().len();
    assert!(
        add_picked(&client, &PickedContact::default())
            .await
            .is_err()
    );
    assert_eq!(server.requests().len(), before);

    // Delete: 404 counts as already gone; other errors don't.
    server.sequence(
        "DELETE",
        &contacts_url(),
        vec![Reply::status(204), Reply::status(404), Reply::status(500)],
    );
    delete(&client, "a+b=").await.unwrap();
    delete(&client, "a+b=").await.unwrap();
    let err = delete(&client, "a+b=").await.unwrap_err();
    assert!(format!("{err}").contains("500 deleting"), "{err}");
    let del = server.requests_to(&contacts_url());
    let del: Vec<_> = del.iter().filter(|r| r.method == "DELETE").collect();
    assert_eq!(del[0].path(), "/api/mt/amer/beta/contactsv3/a%2Bb%3D");
    assert!(delete(&client, "../x").await.is_err());
}

#[tokio::test]
async fn notify_when_available_tags_and_untags_people() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    server.on("GET", &contacts_url(), |req| {
        match req.query("skipToken").as_deref() {
            None => Reply::json(
                200,
                json!({ "contacts": [{ "id": "c1", "mri": "8:orgid:ABC", "systemTags": [{ "displayName": "Tagged" }] }],
                        "nextSkipToken": "p2+a/b=&x" }),
            ),
            _ => Reply::json(
                200,
                json!({ "contacts": [
                    { "id": "c2", "mri": "8:orgid:def", "defaultEmail": "d@x", "systemTags": [{ "displayName": "Tagged" }] },
                    { "id": "c3", "mri": "8:orgid:ghi", "systemTags": [] }
                ] }),
            ),
        }
    });
    assert_eq!(
        tagged(&client).await.unwrap(),
        vec![
            ("8:orgid:abc".to_string(), "c1".to_string(), String::new()),
            (
                "8:orgid:def".to_string(),
                "c2".to_string(),
                "d@x".to_string()
            ),
        ]
    );
    let pages = server.requests_to(&contacts_url());
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].query("pageSize").as_deref(), Some("1000"));
    // The token goes encoded: its `+`, `/`, `=` and `&` arrive as sent.
    assert_eq!(pages[1].query("skipToken").as_deref(), Some("p2+a/b=&x"));

    server.json("POST", &contacts_url(), 200, json!({ "id": "c9" }));
    assert_eq!(notify_when_available(&client, AMY).await.unwrap(), "c9");
    let post = server
        .requests_to(&contacts_url())
        .into_iter()
        .find(|r| r.method == "POST")
        .unwrap();
    assert_eq!(post.json(), notify_body(AMY, TENANT));

    server.json("PATCH", &contacts_url(), 200, json!({}));
    stop_notify(&client, "c/9", AMY, "amy@contoso.test")
        .await
        .unwrap();
    let patch = server
        .requests_to(&contacts_url())
        .into_iter()
        .find(|r| r.method == "PATCH")
        .unwrap();
    assert_eq!(patch.path(), "/api/mt/amer/beta/contactsv3/c-9");
    assert_eq!(
        patch.json(),
        json!({ "id": "c/9", "mri": AMY, "defaultEmail": "amy@contoso.test",
                "systemTags": [{ "displayName": "Tagged", "action": "Delete" }] })
    );

    server.json("GET", &contacts_url(), 500, json!({}));
    assert!(tagged(&client).await.is_err());
    server.json("POST", &contacts_url(), 500, json!({}));
    assert!(notify_when_available(&client, AMY).await.is_err());
    server.json("PATCH", &contacts_url(), 500, json!({}));
    assert!(stop_notify(&client, "c9", AMY, "").await.is_err());
}

#[tokio::test]
async fn blocked_and_priority_lists() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    server.json(
        "GET",
        &format!("{MT}/beta/userSettings/blocklist"),
        200,
        json!({ "value": ["8:orgid:ABC"] }),
    );
    server.json(
        "GET",
        &format!("{MT}/beta/userSettings/breakthroughlist"),
        200,
        json!({ "value": [] }),
    );
    assert_eq!(
        people_list(&client, PeopleList::Blocked).await.unwrap(),
        ["8:orgid:abc"]
    );
    assert!(
        people_list(&client, PeopleList::Priority)
            .await
            .unwrap()
            .is_empty()
    );
    let get = server.requests_to(&format!("{MT}/beta/userSettings/blocklist"));
    assert_eq!(get[0].header("x-ms-client-caller"), Some("settings"));

    server.json("POST", &format!("{MT}/beta/userSettings/"), 200, json!({}));
    manage_people_list(&client, PeopleList::Priority, AMY, true)
        .await
        .unwrap();
    manage_people_list(&client, PeopleList::Blocked, AMY, false)
        .await
        .unwrap();
    let posts: Vec<_> = server
        .requests_to(&format!("{MT}/beta/userSettings/"))
        .into_iter()
        .filter(|r| r.method == "POST")
        .collect();
    assert_eq!(
        posts[0].path(),
        "/api/mt/amer/beta/userSettings/breakthroughlist/manage"
    );
    assert_eq!(posts[0].json(), json!({ "add": [AMY] }));
    assert_eq!(
        posts[1].path(),
        "/api/mt/amer/beta/userSettings/blocklist/manage"
    );
    assert_eq!(posts[1].json(), json!({ "remove": [AMY] }));

    server.json("GET", &format!("{MT}/beta/userSettings/"), 401, json!({}));
    let err = people_list(&client, PeopleList::Priority)
        .await
        .unwrap_err();
    assert!(
        format!("{err}").contains("401 for breakthroughlist"),
        "{err}"
    );
    server.json("POST", &format!("{MT}/beta/userSettings/"), 500, json!({}));
    let err = manage_people_list(&client, PeopleList::Blocked, AMY, true)
        .await
        .unwrap_err();
    assert!(format!("{err}").contains("500 changing blocklist"), "{err}");
}

#[tokio::test]
async fn no_middle_tier_address_is_an_error() {
    let server = MockServer::start();
    let mut c = crate::test_support::signed_in_config();
    c.set_region_gtms(json!({ "chatService": "https://amer.ng.msg.teams.microsoft.com" }));
    let client = server.sign_in_with(c);
    assert!(list(&client).await.is_err());
    assert!(search_people(&client, "x").await.is_err());
    assert!(delete(&client, "A1").await.is_err());
    assert!(tagged(&client).await.is_err());
    assert!(notify_when_available(&client, AMY).await.is_err());
    assert!(stop_notify(&client, "c", AMY, "").await.is_err());
    assert!(people_list(&client, PeopleList::Blocked).await.is_err());
    assert!(
        manage_people_list(&client, PeopleList::Blocked, AMY, true)
            .await
            .is_err()
    );
    assert!(set_favorite(&client, "A1", "", "", true).await.is_err());
    assert!(
        add_picked(
            &client,
            &PickedContact {
                first: "A".into(),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    assert!(
        create(
            &client,
            &NewContact {
                first: "A".into(),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    assert!(server.requests().is_empty());
}
