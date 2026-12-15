// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Link previews against the local test server: Teams' URL preview service
//! (`richInfo`, then `info`) and removing a sent message's preview.

use super::*;
use crate::test_support::{MockServer, Reply, signed_in_config};
use serde_json::json;

const URLP: &str = "https://us-prod.asyncgw.teams.microsoft.com/urlp";

/// A client whose region has the preview service under `key`.
fn client_with(server: &MockServer, key: &str) -> TeamsClient {
    let mut c = signed_in_config();
    let mut g = c.get_region_gtms().unwrap();
    g[key] = json!(format!("{URLP}/"));
    c.set_region_gtms(g);
    server.sign_in_with(c)
}

#[tokio::test]
async fn previews_come_from_rich_info_with_the_skype_token() {
    let server = MockServer::start();
    let client = client_with(&server, "urlpV2");
    server.json(
        "GET",
        &format!("{URLP}/v1/url/richInfo"),
        200,
        json!({"urlInfo": {"title": "Learn Rust", "description": "Docs",
                           "thumbnail": "https://urlp.asm.skype.com/t.png"}}),
    );
    let p = fetch(&client, "https://www.rust-lang.org/learn%20more\"")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(p.title, "Learn Rust");
    assert_eq!(p.description, "Docs");
    assert_eq!(p.thumbnail, "https://urlp.asm.skype.com/t.png");
    assert_eq!(p.url, "https://www.rust-lang.org/learn%20more\"");
    assert!(p.enabled);
    let sent = server.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].path(), "/urlp/v1/url/richInfo");
    // Asked for decoded, without the trailing quote, encoded as a
    // component (spaces as %20).
    assert_eq!(
        sent[0].query("url").as_deref(),
        Some("https://www.rust-lang.org/learn more")
    );
    assert!(sent[0].url.contains("learn%20more"), "{}", sent[0].url);
    assert_eq!(
        sent[0].header("authorization"),
        Some("skype_token test-skype")
    );
}

#[tokio::test]
async fn info_is_asked_when_rich_info_fails_and_a_thin_preview_is_none() {
    let server = MockServer::start();
    let client = client_with(&server, "urlpV2");
    server.on("GET", &format!("{URLP}/v1/url/richInfo"), |_| {
        Reply::status(500)
    });
    server.json(
        "GET",
        &format!("{URLP}/v1/url/info"),
        200,
        json!({"title": "Example", "thumbnail": "https://urlp.asm.skype.com/e.png",
               "thumbnail_meta": {"width": 640, "height": 480}}),
    );
    let p = fetch(&client, "https://example.com/")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(p.thumbnail_meta, Some((640, 480)));
    assert_eq!(p.description, "");
    assert_eq!(server.requests().len(), 2);

    // Not JSON from richInfo: info; one field only: no preview.
    server.on("GET", &format!("{URLP}/v1/url/richInfo"), |_| {
        Reply::text(200, "<html>")
    });
    server.json(
        "GET",
        &format!("{URLP}/v1/url/info"),
        200,
        json!({"title": "Only a title"}),
    );
    assert_eq!(fetch(&client, "https://example.com/").await.unwrap(), None);

    // A rich answer without urlInfo has no preview (and info isn't asked).
    server.json("GET", &format!("{URLP}/v1/url/richInfo"), 200, json!({}));
    let before = server.requests().len();
    assert_eq!(fetch(&client, "https://example.com/").await.unwrap(), None);
    assert_eq!(server.requests().len(), before + 1);

    // Both refused: none.
    server.on("GET", URLP, |_| Reply::status(404));
    assert_eq!(fetch(&client, "https://example.com/").await.unwrap(), None);
}

#[tokio::test]
async fn teams_free_uses_the_older_service_and_some_links_get_none() {
    let server = MockServer::start();
    let client = client_with(&server, "urlp");
    server.json(
        "GET",
        URLP,
        200,
        json!({"urlInfo": {"title": "T", "description": "D"}}),
    );
    assert!(
        fetch(&client, "https://example.com/")
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(server.requests()[0].path(), "/urlp/v1/url/richInfo");

    // Excluded links aren't asked about.
    let n = server.requests().len();
    for url in [
        "https://contoso.sharepoint.com/x.docx",
        "mailto:a@b.example",
        "not a url",
    ] {
        assert_eq!(fetch(&client, url).await.unwrap(), None, "{url}");
    }
    assert_eq!(server.requests().len(), n);

    // A region without a preview service can't preview.
    let client = server.sign_in();
    let e = fetch(&client, "https://example.com/").await.unwrap_err();
    assert!(e.to_string().contains("No URL preview service"), "{e}");
}

#[tokio::test]
async fn removing_a_preview_puts_it_back_turned_off() {
    let server = MockServer::start();
    let client = server.sign_in();
    let props = "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/";
    server.on("PUT", props, |_| Reply::status(200));
    let p = UrlPreview {
        url: "https://example.com/".into(),
        title: "Example".into(),
        description: "D".into(),
        thumbnail: String::new(),
        thumbnail_meta: None,
        enabled: true,
    };
    remove_from_message(&client, "19:abc@thread.v2", "1700000000000", &p)
        .await
        .unwrap();
    let sent = server.requests_to(props);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].path(),
        "/v1/users/ME/conversations/19%3Aabc%40thread.v2/messages/1700000000000/properties"
    );
    assert_eq!(sent[0].query("name").as_deref(), Some("links"));
    assert_eq!(
        sent[0].header("authentication"),
        Some("skypetoken=test-skype")
    );
    let links: serde_json::Value =
        serde_json::from_str(sent[0].json()["links"].as_str().unwrap()).unwrap();
    assert_eq!(links[0]["previewenabled"], false);
    assert_eq!(links[0]["url"], "https://example.com/");
    assert_eq!(links[0]["preview"]["title"], "Example");
    assert!(links[0]["preview"].get("previewurl").is_none());

    server.on("PUT", props, |_| Reply::status(403));
    assert!(
        remove_from_message(&client, "19:abc@thread.v2", "1", &p)
            .await
            .is_err()
    );
}
