// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! A channel's tabs against the local test server (`src/test_support.rs)`:
//! the middle tier's pinned tabs, Graph's team settings, and the chat
//! service's thread properties, as Teams reads and writes them.

use super::*;
use crate::test_support::{ME_OID, MockServer, Reply, Request};
use serde_json::{Value, json};

const CHAT: &str = "https://amer.ng.msg.teams.microsoft.com";
const MT: &str = "https://teams.microsoft.com/api/mt/amer";
const GRAPH: &str = "https://graph.microsoft.com/v1.0";

fn pinned_url(channel: &str) -> String {
    format!("{MT}/v1.0/channels/{}/tabs", encode_uri_component(channel))
}

fn patch_url(channel: &str) -> String {
    format!("{MT}/beta/channels/{}/tabs", encode_uri_component(channel))
}

fn thread_url(channel: &str) -> String {
    format!("{CHAT}/v1/threads/{}", encode_uri_component(channel))
}

fn new_tab_id() -> String {
    format!("tab::{}", uuid::Uuid::new_v4())
}

fn pinned_tab(id: &str, app: &str, name: &str, order: i64) -> Value {
    json!({
        "id": id,
        "name": name,
        "appId": app,
        "order": order,
        "configuration": {
            "contentUrl": format!("https://apps.example.test/{name}?channel={{channelId}}"),
            "websiteUrl": "https://apps.example.test/web",
            "entityId": format!("entity-{name}"),
        },
    })
}

fn files_tab() -> Value {
    json!({"id": FILES_APP, "name": "Files", "appId": FILES_APP, "order": 5})
}

/// The team: archived or not, members may change tabs or not; you own it
/// when `owner`.
fn serve_team(server: &MockServer, team: &str, archived: bool, members_may: bool, owner: bool) {
    server.json(
        "GET",
        &format!("{GRAPH}/teams/{team}"),
        200,
        json!({"isArchived": archived, "memberSettings": {"allowCreateUpdateRemoveTabs": members_may}}),
    );
    let owners = if owner {
        json!({"value": [{"id": "someone-else"}, {"id": ME_OID}]})
    } else {
        json!({"value": [{"id": "someone-else"}]})
    };
    server.json("GET", &format!("{GRAPH}/groups/{team}/owners"), 200, owners);
}

fn serve_props(server: &MockServer, channel: &str, props: Value) {
    server.json(
        "GET",
        &format!("{}?view=msnp24Equivalent", thread_url(channel)),
        200,
        json!({ "properties": props }),
    );
}

fn requests(server: &MockServer, method: &str) -> Vec<Request> {
    server
        .requests()
        .into_iter()
        .filter(|r| r.method == method)
        .collect()
}

fn keys(m: &[MenuItem]) -> Vec<&'static str> {
    m.iter().map(|i| i.key).collect()
}

fn enabled(m: &[MenuItem], key: &str) -> bool {
    m.iter().find(|i| i.key == key).is_some_and(|i| i.enabled)
}

#[tokio::test]
async fn a_channels_tabs_are_posts_shared_then_the_pinned_ones_with_their_menus() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    let team = "00000000-0000-4000-8000-000000000042";
    let channel = "19:tabs-owner@thread.tacv2";
    serve_team(&server, team, false, false, true);
    let app = "channel-tabs-ext-app-c7a1";
    let web = new_tab_id();
    let ext = new_tab_id();
    let page = new_tab_id();
    let mut ext_tab = pinned_tab(&ext, app, "Board", 130000);
    ext_tab["messageId"] = json!("1700000000555");
    let mut page_tab = pinned_tab(&page, PAGES_APP, "Plan", 120000);
    page_tab["configuration"]["contentUrl"] = json!("https://contoso.sharepoint.com/:fl:/g/p");
    server.json(
        "GET",
        &pinned_url(channel),
        200,
        json!({"value": [ext_tab, files_tab(), pinned_tab(&web, WEB_APP, "Site%20A", 110000), page_tab]}),
    );
    server.json(
        "GET",
        &format!("{MT}/beta/users/apps/definitions/{app}"),
        200,
        json!({
            "devicePermissions": ["media"],
            "largeImageUrl": "https://res.cdn.office.net/board.png",
            "galleryTabs": [{"canUpdateConfiguration": true, "configurationUrl": "https://apps.example.test/config"}],
        }),
    );
    let tabs = channel_tabs(&client, team, channel, "General")
        .await
        .unwrap();
    let names: Vec<&str> = tabs.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Posts", "Shared", "Site A", "Plan", "Board"]);
    assert!(tabs.iter().all(|t| !t.lie), "the channel has a Page");

    let posts = &tabs[0];
    assert!(posts.menu.is_empty());
    let shared = &tabs[1];
    assert_eq!(shared.kind, Kind::StaticExtension);
    assert!(!shared.draggable);
    assert!(shared.entity_id.is_empty());

    let site = &tabs[2];
    assert_eq!(site.kind, Kind::Website);
    assert!(site.opens_in_browser && site.can_converse);
    assert_eq!(
        site.content_url,
        format!(
            "https://apps.example.test/Site%20A?channel={}",
            encode_uri_component(channel)
        )
    );
    assert_eq!(site.website_url, "https://apps.example.test/web");
    // The owner may rename and remove; the first movable tab can't go left.
    assert!(keys(&site.menu).contains(&"renameTab"));
    assert!(keys(&site.menu).contains(&"removeTab"));
    assert!(!enabled(&site.menu, "moveLeft"));
    assert!(enabled(&site.menu, "moveRight"));

    let board = &tabs[4];
    assert_eq!(board.kind, Kind::Extension);
    assert_eq!(board.conversation, "1700000000555");
    assert_eq!(board.icon, "https://res.cdn.office.net/board.png");
    assert!(keys(&board.menu).contains(&"devicePermissions"));
    assert!(keys(&board.menu).contains(&"updateTab"));
    assert_eq!(board.config_url, "https://apps.example.test/config");
    assert!(!enabled(&board.menu, "moveRight"));

    let sent = server.requests_to(&pinned_url(channel));
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0]
            .header("authorization")
            .unwrap()
            .starts_with("Bearer ")
    );
    let team_req = server.requests_to(&format!("{GRAPH}/teams/{team}"));
    assert_eq!(
        team_req[0].query("$select").as_deref(),
        Some("isArchived,memberSettings")
    );
    assert_eq!(
        team_req[0].header("authorization"),
        Some("Bearer test-graph")
    );
    // The channel has its Page: its properties aren't needed.
    assert!(server.requests_to(&thread_url(channel)).is_empty());
}

#[tokio::test]
async fn a_channel_without_a_page_shows_the_stand_in_until_it_is_hidden() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    let team = "00000000-0000-4000-8000-000000000043";
    let channel = "19:tabs-stand-in@thread.tacv2";
    // A member who may not change tabs.
    serve_team(&server, team, false, false, false);
    let web = new_tab_id();
    server.json(
        "GET",
        &pinned_url(channel),
        200,
        json!({"value": [files_tab(), pinned_tab(&web, WEB_APP, "Page", 110000)]}),
    );
    serve_props(&server, channel, json!({"topic": "General"}));
    let tabs = channel_tabs(&client, team, channel, "General")
        .await
        .unwrap();
    let site = tabs.iter().find(|t| t.id == web).unwrap();
    assert!(!keys(&site.menu).contains(&"renameTab"));
    assert!(!keys(&site.menu).contains(&"removeTab"));
    let lie = tabs.iter().find(|t| t.lie).expect("the stand-in Page");
    assert_eq!(lie.kind, Kind::ChannelPage);
    // "Page" is taken by the website tab.
    assert_eq!(lie.name, "Page (1)");
    assert_eq!(keys(&lie.menu), ["moveLeft", "moveRight"]);
    assert!(is_lie_page(channel, &lie.id));
    assert_eq!(server.requests_to(&thread_url(channel)).len(), 1);

    // A reload keeps the stand-in's id.
    let again = channel_tabs(&client, team, channel, "General")
        .await
        .unwrap();
    assert_eq!(again.iter().find(|t| t.lie).unwrap().id, lie.id);

    // Once hidden (someone removed it), it's gone and its id let go.
    serve_props(&server, channel, json!({ PAGE_HIDDEN_PROPERTY: "true" }));
    let hidden = channel_tabs(&client, team, channel, "General")
        .await
        .unwrap();
    assert!(hidden.iter().all(|t| !t.lie));
    assert!(!is_lie_page(channel, &lie.id));

    // Properties that can't be read show the stand-in again.
    server.on("GET", &thread_url(channel), |_| Reply::text(500, "x"));
    let failed = channel_tabs(&client, team, channel, "General")
        .await
        .unwrap();
    assert!(failed.iter().any(|t| t.lie));
}

#[tokio::test]
async fn link_less_pages_are_yours_or_hidden() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    let team = "00000000-0000-4000-8000-000000000044";
    let channel = "19:tabs-linkless@thread.tacv2";
    serve_team(&server, team, false, true, false);
    let mine = new_tab_id();
    let theirs = new_tab_id();
    let page = |id: &str, name: &str| {
        let mut t = pinned_tab(id, PAGES_APP, name, 110000);
        t["configuration"] = json!({});
        t
    };
    server.json(
        "GET",
        &pinned_url(channel),
        200,
        json!({"value": [page(&mine, "Mine"), page(&theirs, "Theirs")]}),
    );
    // The makers are only in the thread properties (ids without "tab::",
    // any case, as the service may store them).
    let me = client.self_mri().unwrap();
    serve_props(
        &server,
        channel,
        json!({
            mine.clone(): json!({"id": mine, "definitionId": PAGES_APP, "settings": {"creatorUserMri": me}}).to_string(),
            theirs.clone(): json!({"id": theirs.to_uppercase().replace("TAB::", "tab::"), "definitionId": PAGES_APP, "settings": {"creatorUserMri": "8:orgid:other"}}).to_string(),
        }),
    );
    let tabs = channel_tabs(&client, team, channel, "General")
        .await
        .unwrap();
    let ids: Vec<&str> = tabs.iter().map(|t| t.id.as_str()).collect();
    assert!(ids.contains(&mine.as_str()));
    assert!(!ids.contains(&theirs.as_str()), "someone else's page waits");
    let m = tabs.iter().find(|t| t.id == mine).unwrap();
    assert_eq!(m.creator, me);
    // Your own Page counts: no stand-in. Members may change tabs here.
    assert!(tabs.iter().all(|t| !t.lie));
    assert!(keys(&m.menu).contains(&"renameTab"));
    assert_eq!(server.requests_to(&thread_url(channel)).len(), 1);
}

#[tokio::test]
async fn archived_teams_and_unreadable_ones_allow_no_changes() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    let team = "00000000-0000-4000-8000-000000000045";
    let channel = "19:tabs-archived@thread.tacv2";
    serve_team(&server, team, true, true, true);
    let web = new_tab_id();
    let mut page = pinned_tab(&new_tab_id(), PAGES_APP, "P", 120000);
    page["settings"] = json!({"creatorUserMri": "8:orgid:someone"});
    page["configuration"]["contentUrl"] = json!("https://contoso.sharepoint.com/p");
    server.json(
        "GET",
        &pinned_url(channel),
        200,
        json!({"value": [pinned_tab(&web, WEB_APP, "Site", 110000), page]}),
    );
    let tabs = channel_tabs(&client, team, channel, "General")
        .await
        .unwrap();
    let site = tabs.iter().find(|t| t.id == web).unwrap();
    assert!(!keys(&site.menu).contains(&"removeTab"));
    // The owners aren't asked about an archived team.
    assert!(
        server
            .requests_to(&format!("{GRAPH}/groups/{team}/owners"))
            .is_empty()
    );

    server.on("GET", &format!("{GRAPH}/teams/{team}"), |_| {
        Reply::text(403, "Forbidden")
    });
    let tabs = channel_tabs(&client, team, channel, "General")
        .await
        .unwrap();
    let site = tabs.iter().find(|t| t.id == web).unwrap();
    assert!(!keys(&site.menu).contains(&"renameTab"));

    // Not a team, not a channel: refused before any request.
    let before = server.requests().len();
    assert!(
        channel_tabs(&client, "not-a-guid", channel, "x")
            .await
            .is_err()
    );
    assert!(
        channel_tabs(&client, team, "19:bad/channel", "x")
            .await
            .is_err()
    );
    assert_eq!(server.requests().len(), before);

    // The middle tier failing fails the list.
    server.on("GET", &pinned_url(channel), |_| Reply::text(503, "down"));
    assert!(
        channel_tabs(&client, team, channel, "General")
            .await
            .is_err()
    );
}

/// A channel with Shared and three movable tabs A, B, C.
fn serve_three(server: &MockServer, channel: &str) -> (String, String, String) {
    let (a, b, c) = (new_tab_id(), new_tab_id(), new_tab_id());
    server.json(
        "GET",
        &pinned_url(channel),
        200,
        json!({"value": [
            pinned_tab(&c, WEB_APP, "C", 130000),
            files_tab(),
            pinned_tab(&a, WEB_APP, "A", 110000),
            pinned_tab(&b, WEB_APP, "B", 120000),
        ]}),
    );
    server.on("PATCH", &patch_url(channel), |_| Reply::status(200));
    (a, b, c)
}

fn patched(server: &MockServer, channel: &str) -> Vec<Value> {
    server
        .requests_to(&patch_url(channel))
        .iter()
        .map(crate::test_support::Request::json)
        .collect()
}

#[tokio::test]
async fn moves_save_only_the_moved_tabs_new_order() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    let channel = "19:tabs-move@thread.tacv2";
    let (a, b, c) = serve_three(&server, channel);
    move_tab(&client, channel, &b, true).await.unwrap();
    move_tab(&client, channel, &c, false).await.unwrap();
    move_tab_to(&client, channel, &c, 0).await.unwrap();
    let sent = patched(&server, channel);
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0].as_array().unwrap().len(), 1);
    assert_eq!(sent[0][0]["id"], b.as_str());
    assert_eq!(sent[0][0]["order"], json!(140000.0));
    // (The rest of the tab is sent as it was.)
    assert_eq!(sent[0][0]["name"], "B");
    assert_eq!(sent[1][0]["id"], c.as_str());
    assert_eq!(sent[1][0]["order"], json!(115000.0));
    assert_eq!(sent[2][0]["order"], json!(105000.0));
    let req = &server.requests_to(&patch_url(channel))[0];
    assert!(req.header("authorization").unwrap().starts_with("Bearer "));

    // At the ends, in place, or not there: nothing is sent.
    let e = move_tab(&client, channel, &a, false).await.unwrap_err();
    assert!(format!("{e}").contains("already at that end"));
    assert!(move_tab(&client, channel, &c, true).await.is_err());
    move_tab_to(&client, channel, &a, 0).await.unwrap();
    assert!(move_tab_to(&client, channel, &a, 3).await.is_err());
    let e = move_tab(&client, channel, &new_tab_id(), true)
        .await
        .unwrap_err();
    assert!(format!("{e}").contains("No such tab"));
    assert!(
        move_tab_to(&client, channel, &new_tab_id(), 0)
            .await
            .is_err()
    );
    assert!(move_tab(&client, channel, FILES_APP, true).await.is_err());
    assert_eq!(patched(&server, channel).len(), 3);

    // The service refusing the save fails the move.
    server.on("PATCH", &patch_url(channel), |_| {
        Reply::text(409, "conflict")
    });
    assert!(move_tab(&client, channel, &a, true).await.is_err());
}

#[tokio::test]
async fn renames_are_checked_and_saved_trimmed() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    let channel = "19:tabs-rename@thread.tacv2";
    let (a, _, _) = serve_three(&server, channel);
    rename(&client, channel, &a, "  Alpha  ").await.unwrap();
    let sent = patched(&server, channel);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0][0]["id"], a.as_str());
    assert_eq!(sent[0][0]["name"], "Alpha");
    assert_eq!(sent[0][0]["order"], json!(110000));

    let e = rename(&client, channel, &a, "b").await.unwrap_err();
    assert!(format!("{e}").contains("already exists"));
    assert!(rename(&client, channel, &a, "   ").await.is_err());
    assert!(
        rename(&client, channel, &new_tab_id(), "New")
            .await
            .is_err()
    );
    assert!(rename(&client, channel, "tab::x", "New").await.is_err());
    assert_eq!(patched(&server, channel).len(), 1);
}

/// Stored names are URI-encoded: a name in use is found as it is shown, and
/// the new name is stored encoded.
#[tokio::test]
async fn renames_compare_and_store_names_as_teams_keeps_them() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    let channel = "19:tabs-rename-encoded@thread.tacv2";
    let (a, b) = (new_tab_id(), new_tab_id());
    server.json(
        "GET",
        &pinned_url(channel),
        200,
        json!({"value": [
            pinned_tab(&a, WEB_APP, "A", 110000),
            pinned_tab(&b, WEB_APP, "Team%20Notebook", 120000),
        ]}),
    );
    server.on("PATCH", &patch_url(channel), |_| Reply::status(200));
    let e = rename(&client, channel, &a, " team notebook ")
        .await
        .unwrap_err();
    assert!(format!("{e}").contains("already exists"), "{e}");
    rename(&client, channel, &a, " Test Plan ").await.unwrap();
    let sent = patched(&server, channel);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0][0]["name"], "Test%20Plan");
}

#[tokio::test]
async fn removing_the_last_page_also_hides_the_stand_in() {
    let server = MockServer::start();
    let client = server.sign_in();
    let channel = "19:tabs-remove@thread.tacv2";
    let page = new_tab_id();
    let site = new_tab_id();
    serve_props(
        &server,
        channel,
        json!({
            page.clone(): json!({"id": page, "definitionId": PAGES_APP}).to_string(),
            site.clone(): json!({"id": site, "definitionId": WEB_APP}).to_string(),
        }),
    );
    server.on("PUT", &format!("{CHAT}/v1/threads/"), |_| {
        Reply::status(200)
    });
    remove(&client, channel, &site).await.unwrap();
    let puts = requests(&server, "PUT");
    assert_eq!(puts.len(), 1, "not the last page");
    assert_eq!(
        puts[0].url,
        format!(
            "{}/properties?name={}",
            thread_url(channel),
            encode_uri_component(&site)
        )
    );
    assert_eq!(puts[0].json(), json!({ site: null }));

    remove(&client, channel, &page).await.unwrap();
    let puts = requests(&server, "PUT");
    assert_eq!(puts.len(), 3);
    assert_eq!(puts[2].json(), json!({ PAGE_HIDDEN_PROPERTY: true }));
    assert_eq!(puts[2].query("name").as_deref(), Some(PAGE_HIDDEN_PROPERTY));

    // Hiding failing doesn't fail the removal; removing failing does.
    server.on(
        "PUT",
        &format!("{}/properties?name=defaultTab", thread_url(channel)),
        |_| Reply::text(500, "x"),
    );
    remove(&client, channel, &page).await.unwrap();
    server.on("PUT", &format!("{CHAT}/v1/threads/"), |_| {
        Reply::text(403, "no")
    });
    assert!(remove(&client, channel, &page).await.is_err());
    assert!(remove(&client, "19:a?b", &page).await.is_err());
}

fn conversation_tab(id: &str, can_converse: bool) -> Tab {
    Tab {
        id: id.into(),
        name: "Board".into(),
        app_id: "board-app".into(),
        kind: Kind::Extension,
        entity_id: String::new(),
        content_url: String::new(),
        content_template: String::new(),
        website_url: String::new(),
        order: 110000.0,
        draggable: true,
        opens_in_browser: false,
        menu: Vec::new(),
        context_menu: Vec::new(),
        can_converse,
        conversation: String::new(),
        icon: String::new(),
        config_url: String::new(),
        creator: String::new(),
        lie: false,
        meeting_side_panel: false,
    }
}

#[tokio::test]
async fn a_tab_conversation_starts_with_a_post_its_reply_chain_and_a_read_mark() {
    let server = MockServer::start();
    let client = server.sign_in();
    let channel = "19:tabs-conversation@thread.tacv2";
    let id = new_tab_id();
    let enc_channel = encode_uri_component(channel);
    let messages = format!("{CHAT}/v1/users/ME/conversations/{enc_channel}/messages");
    server.on("POST", &messages, |req| {
        let body = req.json();
        assert_eq!(
            body["content"],
            "Added a new tab at the top of this channel. Here's a link."
        );
        Reply::json(201, json!({"OriginalArrivalTime": 1700000000321_i64}))
    });
    let property = json!({"id": id, "name": "Board", "order": 110000}).to_string();
    serve_props(&server, channel, json!({ id.clone(): property }));
    server.on("PUT", &format!("{CHAT}/v1/"), |_| Reply::status(200));

    // A tab without a conversation: nothing sent.
    assert!(
        start_conversation(&client, channel, &conversation_tab(&id, false))
            .await
            .is_err()
    );
    assert!(server.requests().is_empty());

    let root = start_conversation(&client, channel, &conversation_tab(&id, true))
        .await
        .unwrap();
    assert_eq!(root, "1700000000321");
    let puts = requests(&server, "PUT");
    assert_eq!(puts.len(), 2);
    assert_eq!(
        puts[0].url,
        format!(
            "{}/properties?name={}",
            thread_url(channel),
            encode_uri_component(&id)
        )
    );
    let updated: Value = serde_json::from_str(puts[0].json()[&id].as_str().unwrap()).unwrap();
    assert_eq!(updated["replyChainId"], "1700000000321");
    assert_eq!(updated["name"], "Board");
    assert_eq!(
        puts[1].url,
        format!("{CHAT}/v1/users/ME/conversations/{enc_channel}/rcmetadata/1700000000321")
    );
    assert_eq!(puts[1].json(), json!({"ch": 1700000000321_i64}));

    // A tab the channel doesn't have: no reply chain.
    let e = start_conversation(&client, channel, &conversation_tab(&new_tab_id(), true))
        .await
        .unwrap_err();
    assert!(format!("{e}").contains("isn't in the channel"));
    assert_eq!(requests(&server, "PUT").len(), 2);

    // A post without an id.
    server.json("POST", &messages, 201, json!({}));
    let e = start_conversation(&client, channel, &conversation_tab(&id, true))
        .await
        .unwrap_err();
    assert!(format!("{e}").contains("no id"));
}

#[tokio::test]
async fn about_this_tab_reads_the_apps_definition() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    let app = "about app/1";
    let url = format!("{MT}/beta/users/apps/definitions/about+app%2F1");
    server.json(
        "GET",
        &url,
        200,
        json!({
            "name": "Board",
            "largeImageUrl": "https://res.cdn.office.net/b.png",
            "longDescription": "Plan **work**",
            "developerName": "Contoso",
            "developerUrl": "https://contoso.example.test",
            "privacyUrl": "ftp://insecure.example.test/privacy",
            "termsOfUseUrl": "https://contoso.example.test/terms",
            "isFullTrust": true,
        }),
    );
    let about = app_about(&client, app).await.unwrap();
    assert_eq!(about.name, "Board");
    assert_eq!(about.description, "<p>Plan <b>work</b></p>");
    assert_eq!(about.developer, "Contoso");
    assert_eq!(about.privacy_url, "", "https only");
    assert_eq!(about.terms_url, "https://contoso.example.test/terms");
    assert!(!about.needs_identity);
    assert_eq!(server.requests_to(&url).len(), 1);

    server.on("GET", &url, |_| Reply::text(404, "gone"));
    assert!(app_about(&client, app).await.is_err());
}

#[tokio::test]
async fn app_facts_are_kept_once_read_and_asked_again_after_a_failure() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.mint_tokens();
    let app = "facts-app-c7a9";
    let url = format!("{MT}/beta/users/apps/definitions/{app}");
    server.sequence(
        "GET",
        &url,
        vec![
            Reply::text(500, "x"),
            Reply::json(
                200,
                json!({"largeImageUrl": "ftp://insecure.example.test/i.png", "galleryTabs": [{"configurationUrl": "https://a.example.test/c"}]}),
            ),
        ],
    );
    let (flags, icon, config) = app_facts(&client, app).await;
    assert_eq!(flags, AppFlags::default());
    assert!(icon.is_empty() && config.is_empty());
    let (_, icon, config) = app_facts(&client, app).await;
    assert_eq!(icon, "", "https icons only");
    assert_eq!(config, "https://a.example.test/c");
    let _ = app_facts(&client, app).await;
    assert_eq!(server.requests_to(&url).len(), 2);
}

#[tokio::test]
async fn without_a_middle_tier_there_is_nothing_to_ask() {
    let server = MockServer::start();
    let mut config = crate::test_support::signed_in_config();
    config.set_region_gtms(json!({"chatService": CHAT}));
    let client = server.sign_in_with(config);
    let e = middle_tier(&client).await.unwrap_err();
    assert!(format!("{e}").contains("middle-tier"));
    assert!(app_about(&client, "x").await.is_err());
    assert_eq!(
        app_facts(&client, "no-middle-tier-app").await,
        (AppFlags::default(), String::new(), String::new())
    );
    assert!(server.requests().is_empty());
}
