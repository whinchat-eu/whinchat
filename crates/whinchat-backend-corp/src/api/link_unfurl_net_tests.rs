// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! App link unfurling against the local test server: the saved app index,
//! your apps (entitlements) and the apps' queryLink invokes.
//!
//! The index and your apps are the process's, so it is one test, in turn.

use super::*;
use crate::test_support::{MockServer, Reply};

const AGENTS: &str = "https://amer.ng.msg.teams.microsoft.com/v1/agents/";
const ENTITLEMENTS_URL: &str =
    "https://teams.microsoft.com/api/mt/amer/beta/users/apps/aggregatedEntitlements";

fn app(id: &str, bot: &str, domain: &str, anonymous: bool) -> Value {
    json!({
        "id": id, "name": format!("App {id}"),
        "largeImageUrl": "https://cdn.example/icon.png",
        "privacyUrl": "https://example/privacy", "termsOfUseUrl": "https://example/terms",
        "validDomains": ["login.example"],
        "longDescription": "dropped from the index",
        "inputExtensions": [{"botId": bot, "messageHandlers": [{"type": "link",
            "value": {"domains": [domain], "supportsAnonymousAccess": anonymous}}]}]
    })
}

#[tokio::test]
async fn links_are_unfurled_by_the_app_that_claims_them() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "POST",
        "https://login.microsoftonline.com/",
        200,
        json!({"access_token": "test-minted", "expires_in": 3600}),
    );
    // A failed read of your apps isn't kept: the next look asks again.
    forget_entitlements();
    server.json("POST", ENTITLEMENTS_URL, 503, json!({}));
    assert!(entitlements(&client).await.is_empty());
    assert!(
        ENTITLEMENTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_none()
    );
    server.on("POST", ENTITLEMENTS_URL, |req| {
        assert_eq!(req.json(), json!([]));
        assert_eq!(req.query("appbarview").as_deref(), Some("userpinned"));
        Reply::json(
            200,
            json!({"value": {"userEntitlements": {"personal": [
                {"id": "APP-INSTALLED", "state": "Installed"},
                {"id": "app-locked", "state": "Uninstalled"}
            ]}}}),
        )
    });

    // The index saved at the last sign-in (fresh): no catalog read.
    let dir = std::env::temp_dir().join(format!(
        "ost-0531-link-apps-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = [
        app("app-installed", "28:bot-a", "*.installed.example", false),
        app("app-anonymous", "bot-b", "*.wiki.example", true),
        app("app-locked", "bot-c", "*.locked.example", false),
        json!({"id": "no-links", "name": "Plain"}),
    ];
    std::fs::write(
        dir.join("link-apps-2.json"),
        serde_json::to_vec(&index_from(&catalog)).unwrap(),
    )
    .unwrap();
    forget_entitlements();
    load_index(&client, &dir).await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(index().unwrap().len(), 3);
    let ents = server.requests_to(ENTITLEMENTS_URL);
    assert_eq!(ents.len(), 2, "the failed read, then the kept one");
    assert!(
        ents[1]
            .header("authorization")
            .is_some_and(|a| a.starts_with("Bearer "))
    );

    // An installed app: queryLink, as Teams sends it.
    server.on("POST", &format!("{AGENTS}28:bot-a/invoke"), |_| {
        Reply::json(
            200,
            json!({"composeExtension": {"type": "result", "attachments": [{
                "contentType": "application/vnd.microsoft.card.thumbnail",
                "content": {"title": "<b>Page</b>", "text": "About &amp; more",
                            "images": [{"url": "https://cdn.example/p.png"}]}}]}}),
        )
    });
    let card = unfurl(
        &client,
        "https://www.installed.example/page",
        "19:t@thread.v2",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(card.app_id, "app-installed");
    assert!(!card.anonymous);
    assert_eq!(card.bot_id, "bot-a");
    assert_eq!(card.valid_domains, ["login.example"]);
    let preview = card.preview.unwrap();
    assert_eq!(preview.title, "Page");
    assert_eq!(preview.description, "About & more");
    assert_eq!(preview.thumbnail, "https://cdn.example/p.png");
    let sent = server.requests_to(&format!("{AGENTS}28:bot-a/invoke"));
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].header("authentication"),
        Some("skypetoken=test-skype")
    );
    assert_eq!(sent[0].header("content-type"), Some("application/json"));
    let body = sent[0].json();
    assert_eq!(body["name"], "composeExtension/queryLink");
    assert_eq!(body["appId"], "app-installed");
    assert_eq!(
        body["value"],
        json!({"url": "https://www.installed.example/page"})
    );
    assert_eq!(body["conversation"]["id"], "19:t@thread.v2");
    assert_eq!(body["imdisplayname"], "Test User");
    assert!(body["userAadToken"].as_str().is_some_and(|t| !t.is_empty()));

    // An app that unfurls anonymously, asked again after signing in: the
    // anonymous invoke with the sign-in result as its state; it asks for a
    // sign-in (Teams' permission card).
    server.on("POST", &format!("{AGENTS}28:bot-b/invoke"), |_| {
        Reply::json(
            200,
            json!({"composeExtension": {"type": "auth", "suggestedActions": {"actions": [
                {"type": "openUrl", "value": "https://login.example/start"}]}}}),
        )
    });
    let card = unfurl_with(
        &client,
        "https://en.wiki.example/wiki/Rust",
        "19:t@thread.v2",
        Some(r#"{"type": "StringAuthResult", "value": "123456"}"#),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(card.permission, "auth");
    assert_eq!(card.auth_url, "https://login.example/start");
    assert!(card.anonymous);
    assert!(card.preview.is_none());
    let body = server.requests_to(&format!("{AGENTS}28:bot-b/invoke"))[0].json();
    assert_eq!(body["name"], "composeExtension/anonymousQueryLink");
    assert_eq!(body["value"]["state"], "123456");

    // An app you haven't installed that can't unfurl anonymously: the
    // Install card, without asking it.
    let card = unfurl(&client, "https://x.locked.example/", "19:t@thread.v2")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(card.permission, "install");
    assert_eq!(card.app_id, "app-locked");
    assert!(server.requests_to(&format!("{AGENTS}28:bot-c")).is_empty());

    // No app for the link, or a link Teams never previews: nothing asked.
    let before = server.requests().len();
    assert_eq!(
        unfurl(&client, "https://www.rust-lang.org/", "19:t@thread.v2")
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        unfurl(
            &client,
            "https://contoso.sharepoint.com/x.docx",
            "19:t@thread.v2"
        )
        .await
        .unwrap(),
        None
    );
    assert_eq!(server.requests().len(), before);

    // The app's refusal is an error; an answer that isn't a card is none.
    server.on("POST", &format!("{AGENTS}28:bot-a/invoke"), |_| {
        Reply::text(502, "BotError")
    });
    let e = unfurl(&client, "https://www.installed.example/", "19:t@thread.v2")
        .await
        .unwrap_err();
    assert!(
        format!("{e:#}").starts_with("The app didn't answer"),
        "{e:#}"
    );
    server.on("POST", &format!("{AGENTS}28:bot-a/invoke"), |_| {
        Reply::text(200, "not json")
    });
    assert_eq!(
        unfurl(&client, "https://www.installed.example/", "19:t@thread.v2")
            .await
            .unwrap(),
        None
    );
    forget_entitlements();
}

#[tokio::test]
async fn a_switched_off_link_preview_sends_the_link_to_no_app() {
    let server = MockServer::start();
    let instance = crate::instance::Instance::new(Some("unfurl-off")).unwrap();
    let client = instance.run(|| server.sign_in());
    crate::instance::scope(instance, async {
        crate::security::Guard::current().set_privacy(whinchat_protocol::PrivacySettings {
            disabled_features: ["link-previews".to_string()].into(),
            ..Default::default()
        });
        let card = unfurl(&client, "https://www.installed.example/", "19:t@thread.v2")
            .await
            .unwrap();
        assert_eq!(card, None);
    })
    .await;
    assert!(server.requests().is_empty());
}

#[test]
fn sign_in_results_are_described_without_their_text() {
    assert_eq!(auth_state_shape("123456"), "string of 6 chars");
    assert_eq!(
        auth_state_shape(r#"{"type": "JsonAuthResult", "value": "{\"code\": 1}"}"#),
        "object with keys [\"code\"]"
    );
    assert_eq!(
        auth_state_shape(r#"{"type": "JsonAuthResult", "value": "nope"}"#),
        "null"
    );
    assert_eq!(auth_state_shape(r#"{"type": "x", "value": [1]}"#), "other");
}

#[test]
fn permission_replies_need_a_safe_address_for_installed_apps() {
    let installed = LinkApp {
        app_id: "a".into(),
        installed: true,
        ..Default::default()
    };
    let ce =
        json!({"type": "config", "suggestedActions": {"actions": [{"value": "javascript:x"}]}});
    assert!(permission_from_reply(&ce, "config", &installed, "https://u").is_none());
    // The pre-auth card from the first item, its content given as text.
    let ce = json!({"type": "auth",
        "suggestedActions": {"actions": [{"value": "https://login.example/"}]},
        "items": [{"card": {"contentType": "application/vnd.microsoft.card.hero",
                            "content": "{\"title\": \"Sign in\"}"}}]});
    let c = card_from_reply(&json!({"composeExtension": ce}), &installed, "https://u").unwrap();
    assert_eq!(c.permission, "auth");
    assert_eq!(c.content_type, "application/vnd.microsoft.card.hero");
    assert_eq!(c.content["title"], "Sign in");
    assert!(!c.anonymous);
    // Other reply kinds, and cards without a preview, aren't cards.
    assert!(card_from_reply(&json!({"type": "message"}), &installed, "u").is_none());
    let adaptive = json!({"attachments": [{"contentType": "application/vnd.microsoft.card.adaptive",
                                             "content": {"body": []}}]});
    assert!(card_from_reply(&adaptive, &installed, "u").is_none());
    // A preview given as text is read.
    let with_preview = json!({"attachments": [{"contentType": "application/vnd.microsoft.card.adaptive",
        "content": "{\"body\": []}",
        "preview": {"contentType": "application/vnd.microsoft.card.thumbnail",
                    "content": "{\"title\": \"T\", \"text\": \"D\"}"}}]});
    let c = card_from_reply(&with_preview, &installed, "u").unwrap();
    assert_eq!(c.content, json!({"body": []}));
    assert_eq!(c.preview.unwrap().description, "D");
}
