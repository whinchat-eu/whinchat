// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The message requests against the local test server
//! (`src/test_support.rs)`: reading pages and single messages, editing,
//! deleting, reactions, read state and the user properties behind them.

use super::*;
use crate::test_support::{MockServer, Reply};
use serde_json::json;

const CHAT: &str = "https://amer.ng.msg.teams.microsoft.com";
const CSA: &str = "https://teams.microsoft.com/api/csa/amer/api";

fn mint(server: &MockServer) {
    server.mint_tokens();
}

fn me() -> String {
    format!("8:orgid:{}", crate::test_support::ME_OID)
}

/// A chat message as the chat service sends it.
fn message(id: &str, from: &str, html: &str) -> serde_json::Value {
    json!({
        "id": id,
        "clientmessageid": format!("c{id}"),
        "messagetype": "RichText/Html",
        "contenttype": "Text",
        "content": html,
        "from": format!("{CHAT}/v1/users/ME/contacts/{from}"),
        "imdisplayname": "Ann",
        "conversationid": "19:x@thread.v2",
        "originalarrivaltime": "2026-11-01T10:00:00.000Z",
        "composetime": "2026-11-01T10:00:00.000Z",
    })
}

#[tokio::test]
async fn one_message_is_read_by_id() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        &format!("{CHAT}/v1/users/ME/conversations/19%3Aone%40thread.v2/messages/1700"),
        200,
        message("1700", &me(), "<p>hello</p>"),
    );

    let m = read_message(&client, "19:one@thread.v2", "1700")
        .await
        .unwrap();
    assert_eq!(m.id, "1700");
    assert!(m.mine);
    assert_eq!(m.text, "hello");
    assert_eq!(
        server.requests()[0].header("authentication"),
        Some("skypetoken=test-skype")
    );
}

#[tokio::test]
async fn a_message_teams_doesnt_show_or_a_missing_one_is_an_error() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = format!("{CHAT}/v1/users/ME/conversations/19%3Aone%40thread.v2/messages/");
    server.json(
        "GET",
        &url,
        200,
        json!({ "id": "1", "messagetype": "RichText/Media_MeetingObjects", "content": "" }),
    );
    let e = read_message(&client, "19:one@thread.v2", "1")
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "not a message Teams shows");
    server.json("GET", &url, 404, json!({}));
    let e = read_message(&client, "19:one@thread.v2", "1")
        .await
        .unwrap_err();
    assert!(e.to_string().contains("HTTP 404"));
}

#[tokio::test]
async fn a_timeline_page_is_read_oldest_first_with_the_older_pages_token() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = format!("{CHAT}/v1/users/ME/conversations/19%3Apage%40thread.v2/messages");
    server.json(
        "GET",
        &url,
        200,
        json!({
            "messages": [
                message("1702", "8:orgid:a", "<p>third</p>"),
                message("1701", &me(), "<p>second</p>"),
                message("1700", "8:orgid:a", "<p>first</p>"),
            ],
            "_metadata": { "backwardLink": format!("{url}?syncState=abc%3D&pageSize=50") },
        }),
    );

    let page = read_timeline_page(&client, "19:page@thread.v2", 50, Some("prev"))
        .await
        .unwrap();
    let ids: Vec<&str> = page.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["1700", "1701", "1702"]);
    assert_eq!(page.older.as_deref(), Some("abc="));
    let sent = server.requests_to(&url);
    assert_eq!(sent[0].query("pageSize").as_deref(), Some("50"));
    assert_eq!(sent[0].query("syncState").as_deref(), Some("prev"));
    assert_eq!(sent[0].query("startTime").as_deref(), Some("1"));
    assert_eq!(
        sent[0].query("view").as_deref(),
        Some("msnp24Equivalent|supportsMessageProperties")
    );

    let newest = read_timeline(&client, "19:page@thread.v2", 20)
        .await
        .unwrap();
    assert_eq!(newest.len(), 3);
    assert_eq!(server.requests_to(&url)[1].query("syncState"), None);
}

#[tokio::test]
async fn a_chat_not_created_yet_opens_empty_but_others_fail() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json("GET", CHAT, 404, json!({}));
    let one = format!(
        "19:{}_99999999-0000-0000-0000-000000000001@unq.gbl.spaces",
        crate::test_support::ME_OID
    );
    let page = read_timeline_page(&client, &one, 50, None).await.unwrap();
    assert!(page.messages.is_empty() && page.older.is_none());
    assert!(
        read_timeline(&client, "48:notes", 50)
            .await
            .unwrap()
            .is_empty()
    );
    let e = read_timeline(&client, "19:group@thread.v2", 50)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("HTTP 404"));

    server.on("GET", CHAT, |_| Reply::text(200, "not json"));
    let e = read_timeline(&client, "19:group@thread.v2", 50)
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("Messages reply"));
}

#[tokio::test]
async fn a_channel_page_keeps_others_deleted_posts_as_tombstones() {
    let server = MockServer::start();
    let client = server.sign_in();
    let mut gone = message("1801", "8:orgid:b", "");
    gone["properties"] = json!({ "deletetime": 1_800_000_000_000i64 });
    server.json(
        "GET",
        CHAT,
        200,
        json!({ "messages": [message("1800", "8:orgid:a", "<p>post</p>"), gone] }),
    );

    let channel = read_timeline(&client, "19:chan@thread.tacv2", 50)
        .await
        .unwrap();
    let ids: Vec<&str> = channel.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["1800", "1801"]);
    assert!(channel[1].deleted && !channel[1].mine);
    // A channel's page asks without supportsMessageProperties.
    assert_eq!(
        server.requests()[0].query("view").as_deref(),
        Some("msnp24Equivalent")
    );

    let chat = read_timeline(&client, "19:grp@thread.v2", 50)
        .await
        .unwrap();
    assert_eq!(chat.len(), 1);
}

#[tokio::test]
async fn images_come_only_from_teams_media_store() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = "https://us-api.asm.skype.com/v1/objects/0-wus-d1-abc/views/imgo";
    let png = b"\x89PNG\r\n\x1a\n-a-picture".to_vec();
    let body = png.clone();
    server.on("GET", url, move |_| {
        Reply::bytes(200, "image/png", body.clone())
    });
    let svg_url = "https://us-api.asm.skype.com/v1/objects/0-wus-d1-svg/views/imgo";
    server.on("GET", svg_url, |_| {
        Reply::bytes(
            200,
            "image/png",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
        )
    });

    assert_eq!(fetch_image(&client, url).await.unwrap(), png);
    // Whatever the sender stored, only a raster picture reaches the front end.
    assert!(fetch_image(&client, svg_url).await.is_err());
    assert_eq!(
        server.requests()[0].header("authorization"),
        Some("skype_token test-skype")
    );
    let e = fetch_image(&client, "https://example.com/x.png")
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "Not a Teams media URL");
    // Not over https (the scheme built, not written as a plain address).
    let plain = format!("{}://us-api.asm.skype.com/v1/objects/x", "http");
    assert!(fetch_image(&client, &plain).await.is_err());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn who_reacted_is_paged_through_the_annotations_with_a_cursor() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = format!(
        "{CHAT}/v1/threads/19%3Ar%40thread.v2/messages/1700/annotations?filter=Type&value=heart&pageSize=100"
    );
    server.sequence(
        "GET",
        &url,
        vec![
            Reply::json(
                200,
                json!({"annotations": [{"mri": "8:orgid:p1"}, {"mri": "8:orgid:p2"}], "hasNext": true, "cursor": "c2"}),
            ),
            Reply::json(
                200,
                json!({"annotations": [{"mri": "8:orgid:p2"}, {"mri": me()}], "hasNext": false}),
            ),
        ],
    );
    remember_name("8:orgid:p1", "Pat One");
    remember_name("8:orgid:p2", "Pat Two");
    remember_name(&me(), "Me Myself");
    let users = reaction_users(&client, "19:r@thread.v2", "1700", "heart", &me())
        .await
        .unwrap();
    let names: Vec<_> = users.iter().map(|u| (u.name.as_str(), u.me)).collect();
    assert_eq!(
        names,
        [("Pat One", false), ("Pat Two", false), ("Me Myself", true)]
    );
    assert!(users.iter().all(|u| u.key == "heart"));
    let sent = server.requests_to(&url);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].header("cursor"), None);
    assert_eq!(sent[1].header("cursor"), Some("c2"));
    assert_eq!(sent[1].method, "GET");
}

#[tokio::test]
async fn reactions_are_put_and_deleted_on_the_emotions_property() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json("PUT", CHAT, 200, json!({}));
    server.json("DELETE", CHAT, 200, json!({}));

    let before = crate::clock::now_ms();
    set_reaction(&client, "19:r@thread.v2", "1700", "heart", true)
        .await
        .unwrap();
    set_reaction(&client, "19:r@thread.v2", "1700", "heart", false)
        .await
        .unwrap();

    let sent = server.requests();
    let url = format!(
        "{CHAT}/v1/users/ME/conversations/19%3Ar%40thread.v2/messages/1700/properties?name=emotions"
    );
    assert_eq!(
        (sent[0].method.as_str(), sent[0].url.as_str()),
        ("PUT", url.as_str())
    );
    let b = sent[0].json();
    assert_eq!(b["emotions"]["key"], "heart");
    assert!(b["emotions"]["value"].as_i64().unwrap() >= before);
    assert_eq!(sent[1].method, "DELETE");
    assert_eq!(sent[1].json(), json!({ "emotions": { "key": "heart" } }));

    server.json("PUT", CHAT, 403, json!({}));
    assert!(
        set_reaction(&client, "19:r@thread.v2", "1700", "like", true)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_html_edit_reads_the_original_and_puts_it_back_changed() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = format!("{CHAT}/v1/users/ME/conversations/19%3Ae%40thread.v2/messages/1700");
    let mut original = message("1700", &me(), "<p>old</p>");
    original["properties"] = json!({ "importance": "high", "mentions": "[]" });
    server.json("GET", &url, 200, original);
    server.json("PUT", &url, 200, json!({}));

    let mentions = [OutMention {
        kind: "http://schema.skype.com/Mention",
        itemid: 0,
        mri: "8:orgid:a".into(),
        mention_type: "person",
        display_name: "Ann".into(),
        app_id: String::new(),
    }];
    edit_message_html(
        &client,
        "19:e@thread.v2",
        "1700",
        "<p>new</p>",
        None,
        Some(&mentions),
    )
    .await
    .unwrap();

    let put = server
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    let b = put.json();
    assert_eq!(b["content"], "<p>new</p>");
    assert_eq!(b["clientmessageid"], "c1700");
    assert_eq!(b["properties"]["importance"], "high");
    let sent_mentions: serde_json::Value =
        serde_json::from_str(b["properties"]["mentions"].as_str().unwrap()).unwrap();
    assert_eq!(sent_mentions[0]["mri"], "8:orgid:a");
    assert_eq!(sent_mentions[0]["itemid"], "0");
    assert!(b["properties"]["edittime"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn a_plain_edit_escapes_the_text_and_keeps_the_quote() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = format!("{CHAT}/v1/users/ME/conversations/19%3Ae2%40thread.v2/messages/1701");
    let quoted = "<blockquote itemscope=\"\" itemtype=\"http://schema.skype.com/Reply\" itemid=\"1600\"><strong itemprop=\"mri\" itemid=\"8:orgid:a\">Ann</strong><span itemprop=\"time\" itemid=\"1600\"></span><p itemprop=\"preview\">earlier</p></blockquote>";
    server.json(
        "GET",
        &url,
        200,
        message("1701", &me(), &format!("{quoted}<p>old</p>")),
    );
    server.json("PUT", &url, 200, json!({}));

    edit_message(&client, "19:e2@thread.v2", "1701", "a < b & \"c\"\nnext")
        .await
        .unwrap();

    let put = server
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    let content = put.json()["content"].as_str().unwrap().to_string();
    assert!(
        content.ends_with("<p>a &lt; b &amp; &quot;c&quot;<br>next</p>"),
        "{content}"
    );
    assert!(content.contains("itemid=\"1600\""), "{content}");
    assert!(put.json()["properties"]["qtdMsgs"].is_string());

    server.json("GET", &url, 404, json!({}));
    assert!(
        edit_message(&client, "19:e2@thread.v2", "1701", "x")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_edit_with_extras_puts_the_chat_message() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = format!("{CHAT}/v1/users/ME/conversations/19%3Ae3%40thread.v2/messages/1702");
    server.json("GET", &url, 200, message("1702", &me(), "<p>old</p>"));
    server.json("PUT", &url, 200, json!({}));

    let extras = EditExtras {
        importance: Some("urgent".into()),
        ams_references: vec!["0-wus-clip".into()],
        ..Default::default()
    };
    edit_message_with(
        &client,
        "19:e3@thread.v2",
        "1702",
        "<p>new</p>",
        None,
        None,
        &extras,
    )
    .await
    .unwrap();

    let put = server
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    let b = put.json();
    assert_eq!(b["properties"]["importance"], "urgent");
    assert_eq!(b["amsreferences"], json!(["0-wus-clip"]));
}

#[tokio::test]
async fn a_cross_posted_posts_edit_goes_through_its_cross_post() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    let chan = "19:own@thread.tacv2";
    let url = format!("{CHAT}/v1/users/ME/conversations/19%3Aown%40thread.tacv2/messages/1900");
    let mut original = message("1900", &me(), "<p>post</p>");
    original["conversationid"] = json!(chan);
    original["properties"] = json!({ "crossPostId": "abc123", "subject": "Hi" });
    server.json("GET", &url, 200, original);
    server.json(
        "GET",
        &format!("{CSA}/v1/teams/users/me/crossposts/abc123"),
        200,
        json!({ "successfulChannelIds": ["19:other@thread.tacv2", chan] }),
    );
    server.json(
        "PUT",
        &format!("{CSA}/v1/teams/users/me/crossposts/abc123"),
        200,
        json!({}),
    );

    edit_message_with(
        &client,
        chan,
        "1900",
        "<p>edited</p>",
        None,
        None,
        &EditExtras::default(),
    )
    .await
    .unwrap();

    let token = crate::api::teams::csa(&client).await.unwrap().1;
    let put = server
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert!(put.url.starts_with(CSA), "{}", put.url);
    assert_eq!(
        put.header("authorization"),
        Some(format!("Bearer {token}").as_str())
    );
    let b = put.json();
    // Its other channels first, then its own.
    assert_eq!(b["channelIds"], json!(["19:other@thread.tacv2", chan]));
    assert_eq!(b["originatingChannelId"], chan);
    assert_eq!(b["messageId"], "1900");
    assert_eq!(b["isAmsResourcesUpdated"], false);
    assert_eq!(
        b["message"]["conversationLink"],
        format!("conversation/{chan};messageid=1900")
    );
    assert_eq!(b["message"]["content"], "<p>edited</p>");
    assert!(b["message"].get("crossPostChannels").is_none());
    // The chat service's own PUT isn't used.
    assert!(server.requests_to(&url).iter().all(|r| r.method == "GET"));
}

#[tokio::test]
async fn a_post_given_other_channels_is_cross_posted_from_its_team() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    let chan = "19:own2@thread.tacv2";
    let url = format!("{CHAT}/v1/users/ME/conversations/19%3Aown2%40thread.tacv2/messages/1901");
    server.json("GET", &url, 200, message("1901", &me(), "<p>post</p>"));
    server.json("POST", &format!("{CSA}/v1/teams/"), 200, json!({}));

    let extras = EditExtras {
        cross_channels: Some(vec![chan.to_string(), "19:b@thread.tacv2".to_string()]),
        team_id: "19:team@thread.tacv2".into(),
        post: true,
        subject: Some("Subject".into()),
        reply_permission: Some("AuthorAndOwners".into()),
        ..Default::default()
    };
    edit_message_with(&client, chan, "1901", "<p>edited</p>", None, None, &extras)
        .await
        .unwrap();

    let post = server
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.url.starts_with(CSA))
        .unwrap();
    assert_eq!(
        post.url,
        format!(
            "{CSA}/v1/teams/19%3Ateam%40thread.tacv2/channels/19%3Aown2%40thread.tacv2/posts/1901/crosspost"
        )
    );
    let b = post.json();
    assert_eq!(b["channelIds"], json!(["19:b@thread.tacv2"]));
    assert_eq!(b["parentChannelId"], chan);
    assert_eq!(b["message"]["properties"]["subject"], "Subject");
    assert_eq!(
        b["message"]["properties"]["replyPermission"],
        "AuthorAndOwners"
    );
    assert_eq!(b["message"]["postType"], "Standard");
}

#[tokio::test]
async fn cross_post_calls_report_csas_refusal() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    server.json(
        "POST",
        &format!("{CSA}/v1/teams/users/me/crossposts"),
        400,
        json!({ "error": "bad" }),
    );
    let e = new_cross_post(&client, &json!({}), "19:c@thread.tacv2", &[])
        .await
        .unwrap_err();
    assert!(e.to_string().starts_with("Cross-post: 400"), "{e:#}");

    server.json(
        "POST",
        &format!("{CSA}/v1/teams/users/me/crossposts"),
        201,
        json!({ "parentMessageId": "2000" }),
    );
    let id = new_cross_post(
        &client,
        &json!({ "content": "<p>x</p>" }),
        "19:c@thread.tacv2",
        &["19:d@thread.tacv2".to_string()],
    )
    .await
    .unwrap();
    assert_eq!(id, "2000");
    let sent = server.requests_to(&format!("{CSA}/v1/teams/users/me/crossposts"));
    let b = sent.last().unwrap().json();
    assert_eq!(b["parentChannelId"], "19:c@thread.tacv2");
    assert_eq!(b["channelIds"], json!(["19:d@thread.tacv2"]));
    assert_eq!(b["amsStorageLocations"], json!({}));
    assert_eq!(b["message"]["content"], "<p>x</p>");

    // An empty answer names no post.
    server.on(
        "POST",
        &format!("{CSA}/v1/teams/users/me/crossposts"),
        |_| Reply::status(204),
    );
    assert_eq!(
        new_cross_post(&client, &json!({}), "19:c@thread.tacv2", &[])
            .await
            .unwrap(),
        ""
    );
}

#[tokio::test]
async fn a_cross_posts_channels_are_read_from_csa() {
    let server = MockServer::start();
    let client = server.sign_in();
    mint(&server);
    let url = format!("{CSA}/v1/teams/users/me/crossposts/cp1");
    server.json(
        "GET",
        &url,
        200,
        json!({ "successfulChannelIds": ["19:a@thread.tacv2", 5, "19:b@thread.tacv2"] }),
    );
    assert_eq!(
        cross_post_channels(&client, "cp1").await.unwrap(),
        ["19:a@thread.tacv2", "19:b@thread.tacv2"]
    );
    server.json("GET", &url, 200, json!({}));
    assert!(
        cross_post_channels(&client, "cp1")
            .await
            .unwrap()
            .is_empty()
    );
    server.json("GET", &url, 404, json!({}));
    assert!(cross_post_channels(&client, "cp1").await.is_err());
    let before = server.requests().len();
    let e = cross_post_channels(&client, "../x").await.unwrap_err();
    assert_eq!(e.to_string(), "Not a cross-post");
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn deleting_is_a_soft_delete_and_undo_removes_the_delete_time() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json("DELETE", CHAT, 200, json!({}));

    delete_message(&client, "19:d@thread.v2", "1700")
        .await
        .unwrap();
    undelete_message(&client, "19:d@thread.v2", "1700")
        .await
        .unwrap();

    let sent = server.requests();
    let base = format!("{CHAT}/v1/users/ME/conversations/19%3Ad%40thread.v2/messages/1700");
    assert_eq!(sent[0].url, format!("{base}?behavior=softDelete"));
    assert_eq!(sent[0].method, "DELETE");
    assert_eq!(sent[1].url, format!("{base}/properties?name=deletetime"));
    assert_eq!(sent[1].json(), json!({ "deletetime": null }));

    server.json("DELETE", CHAT, 404, json!({}));
    assert!(
        delete_message(&client, "19:d@thread.v2", "1700")
            .await
            .is_err()
    );
    assert!(
        undelete_message(&client, "19:d@thread.v2", "1700")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn reading_a_chat_writes_its_consumption_horizon() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json("PUT", CHAT, 200, json!({}));
    let before = crate::clock::now_ms();
    mark_read(&client, "19:mr@thread.v2", "1750", "c1750")
        .await
        .unwrap();
    let sent = server.requests();
    assert_eq!(
        sent[0].url,
        format!(
            "{CHAT}/v1/users/ME/conversations/19%3Amr%40thread.v2/properties?name=consumptionhorizon"
        )
    );
    let h = sent[0].json()["consumptionhorizon"]
        .as_str()
        .unwrap()
        .to_string();
    let parts: Vec<&str> = h.split(';').collect();
    assert_eq!(parts[0], "1750");
    assert!(parts[1].parse::<i64>().unwrap() >= before);
    assert_eq!(parts[2], "c1750");
}

#[tokio::test]
async fn others_read_horizons_give_teams_seen_rule() {
    let server = MockServer::start();
    let client = server.sign_in();
    let conv = "19:seen-0531@thread.v2";
    let thread = format!("{CHAT}/v1/threads/19%3Aseen-0531%40thread.v2");
    server.json(
        "GET",
        &format!("{thread}?view"),
        200,
        json!({ "members": [{ "id": me() }, { "id": "8:orgid:a" }, { "id": "8:orgid:b" }] }),
    );
    server.json(
        "GET",
        &format!("{thread}/consumptionhorizons"),
        200,
        json!({ "consumptionhorizons": [
            { "id": "8:orgid:a", "consumptionhorizon": "300;1;x", "messageVisibilityTime": 10 },
            { "id": "8:orgid:b", "consumptionhorizon": "200;1;x", "messageVisibilityTime": 20 },
        ]}),
    );

    let rule = peer_read_horizon(&client, conv).await.unwrap();
    assert_eq!(
        rule,
        Some(SeenRule {
            read_to: 200,
            visible_from: 20
        })
    );
    assert_eq!(roster_size(conv), Some(3));
    // The members are kept: a second read asks only for the horizons.
    peer_read_horizon(&client, conv).await.unwrap();
    assert_eq!(server.requests_to(&format!("{thread}?view")).len(), 1);
}

#[tokio::test]
async fn a_member_without_a_horizon_means_no_seen() {
    let server = MockServer::start();
    let client = server.sign_in();
    let other = "99999999-0000-0000-0000-000000000002";
    let conv = format!("19:{}_{other}@unq.gbl.spaces", crate::test_support::ME_OID);
    server.json("GET", CHAT, 200, json!({ "consumptionhorizons": [] }));
    assert_eq!(peer_read_horizon(&client, &conv).await.unwrap(), None);
    // A 1:1's members come from its id.
    assert_eq!(server.requests().len(), 1);
    server.json("GET", CHAT, 500, json!({}));
    assert!(peer_read_horizon(&client, &conv).await.is_err());
}

#[tokio::test]
async fn a_threads_modality_and_a_conversations_facts_are_read() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        &format!("{CHAT}/v1/threads/19%3Am%40thread.tacv2"),
        200,
        json!({ "properties": { "chatModalityType": "PostReply" } }),
    );
    server.json(
        "GET",
        &format!("{CHAT}/v1/users/ME/conversations/19%3Am%40thread.tacv2"),
        200,
        json!({
            "properties": {
                "clearHistoryTime": "1790000000000",
                "consumptionhorizon": "1795;1795;c",
                "consumptionHorizonBookmark": "1793;1800;c",
            },
            "threadProperties": { "chatModalityType": "Conversational" },
        }),
    );

    assert_eq!(
        thread_modality(&client, "19:m@thread.tacv2")
            .await
            .unwrap()
            .as_deref(),
        Some("PostReply")
    );
    let facts = conversation_facts(&client, "19:m@thread.tacv2")
        .await
        .unwrap();
    assert_eq!(
        facts,
        ConversationFacts {
            cleared_ms: Some(1_790_000_000_000),
            modality: Some("Conversational".into()),
        }
    );
    // The bookmark set after the horizon is the read position.
    assert_eq!(
        my_read_horizon(&client, "19:m@thread.tacv2").await.unwrap(),
        Some(1793)
    );
    let (facts, pos) = conversation_state(&client, "19:m@thread.tacv2")
        .await
        .unwrap();
    assert_eq!(facts.modality.as_deref(), Some("Conversational"));
    assert_eq!(pos, Some(1793));
    for r in server.requests() {
        assert_eq!(r.query("view").as_deref(), Some("msnp24Equivalent"));
    }
}

#[tokio::test]
async fn empty_or_broken_conversation_replies() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        CHAT,
        200,
        json!({ "properties": { "chatModalityType": "" } }),
    );
    assert_eq!(
        thread_modality(&client, "19:n@thread.tacv2").await.unwrap(),
        None
    );
    assert_eq!(
        conversation_facts(&client, "19:n@thread.tacv2")
            .await
            .unwrap(),
        ConversationFacts::default()
    );
    assert_eq!(
        my_read_horizon(&client, "19:n@thread.tacv2").await.unwrap(),
        None
    );
    server.on("GET", CHAT, |_| Reply::text(200, "<html>"));
    assert!(
        format!(
            "{:#}",
            thread_modality(&client, "19:n@thread.tacv2")
                .await
                .unwrap_err()
        )
        .contains("Thread reply")
    );
    assert!(
        format!(
            "{:#}",
            conversation_facts(&client, "19:n@thread.tacv2")
                .await
                .unwrap_err()
        )
        .contains("Conversation reply")
    );
    assert!(
        format!(
            "{:#}",
            conversation_state(&client, "19:n@thread.tacv2")
                .await
                .unwrap_err()
        )
        .contains("Conversation reply")
    );
}

#[tokio::test]
async fn mark_all_read_and_unread_use_the_newest_message() {
    let server = MockServer::start();
    let client = server.sign_in();
    let conv = format!("{CHAT}/v1/users/ME/conversations/19%3Alt%40thread.v2");
    server.json(
        "GET",
        &format!("{conv}?view"),
        200,
        json!({ "lastMessage": { "id": "1760", "clientmessageid": "cm_9" } }),
    );
    server.json("PUT", &conv, 200, json!({}));

    mark_chat_read_to_latest(&client, "19:lt@thread.v2")
        .await
        .unwrap();
    mark_chat_unread_from_latest(&client, "19:lt@thread.v2")
        .await
        .unwrap();

    let puts: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(
        puts[0].url,
        format!("{conv}/properties?name=consumptionhorizon")
    );
    let h = puts[0].json()["consumptionhorizon"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(h.starts_with("1760;") && h.ends_with(";cm_9"), "{h}");
    assert_eq!(
        puts[1].url,
        format!("{conv}/properties?name=consumptionHorizonBookmark")
    );
    let b = puts[1].json()["consumptionHorizonBookmark"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(b.starts_with("1759;") && b.ends_with(";9"), "{b}");
}

#[tokio::test]
async fn the_newest_message_must_be_there() {
    let server = MockServer::start();
    let client = server.sign_in();
    let conv = format!("{CHAT}/v1/users/ME/conversations/");
    server.json("GET", &conv, 200, json!({}));
    let e = mark_chat_read_to_latest(&client, "19:e@thread.v2")
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "Chat has no messages");
    server.json("GET", &conv, 200, json!({ "lastMessage": { "id": 5 } }));
    let e = mark_chat_read_to_latest(&client, "19:e@thread.v2")
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "No message id");
    // Without a client message id the message's own id stands in; an id
    // that isn't a time can't be marked unread.
    server.json("GET", &conv, 200, json!({ "lastMessage": { "id": "x" } }));
    let e = mark_chat_unread_from_latest(&client, "19:e@thread.v2")
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "Message id is not a time");
    assert!(server.requests().iter().all(|r| r.method == "GET"));
}

#[tokio::test]
async fn read_receipts_follow_the_user_property() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = format!("{CHAT}/v1/users/ME/properties");
    server.sequence(
        "GET",
        &url,
        vec![
            Reply::json(200, json!({ "readReceiptsEnabled": "False" })),
            Reply::json(200, json!({ "readReceiptsEnabled": "true" })),
            Reply::json(200, json!({})),
        ],
    );
    assert!(!read_receipts_enabled(&client).await.unwrap());
    assert!(read_receipts_enabled(&client).await.unwrap());
    // Missing means on, as Teams has it.
    assert!(read_receipts_enabled(&client).await.unwrap());

    server.json("PUT", &url, 200, json!({}));
    set_read_receipts_enabled(&client, false).await.unwrap();
    set_read_receipts_enabled(&client, true).await.unwrap();
    let puts: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(puts[0].url, format!("{url}?name=readReceiptsEnabled"));
    assert_eq!(puts[0].json(), json!({ "readReceiptsEnabled": "false" }));
    assert_eq!(puts[1].json(), json!({ "readReceiptsEnabled": "true" }));

    server.on("GET", &url, |_| Reply::text(200, "x"));
    assert!(
        format!("{:#}", read_receipts_enabled(&client).await.unwrap_err())
            .contains("User properties reply")
    );
}

#[tokio::test]
async fn favorites_come_in_teams_order() {
    let server = MockServer::start();
    let client = server.sign_in();
    server.json(
        "GET",
        &format!("{CHAT}/v1/users/ME/properties"),
        200,
        json!({ "favorites": "{\"19:b@thread.v2\":2,\"48:notes\":1,\"19:a@thread.v2\":2}" }),
    );
    assert_eq!(
        favorites(&client).await.unwrap(),
        ["48:notes", "19:a@thread.v2", "19:b@thread.v2"]
    );
    server.json("GET", CHAT, 200, json!({ "favorites": "not json" }));
    assert!(favorites(&client).await.unwrap().is_empty());
    server.json("GET", CHAT, 401, json!({}));
    assert!(
        favorites(&client)
            .await
            .unwrap_err()
            .to_string()
            .contains("401 Unauthorized")
    );
}

#[tokio::test]
async fn unread_chats_follow_teams_rule() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = format!("{CHAT}/v1/users/ME/conversations");
    server.json(
        "GET",
        &url,
        200,
        json!({ "conversations": [
            // Someone else wrote after your horizon.
            { "id": "19:u1@thread.v2", "lastMessage": { "id": "1800", "from": "x/contacts/8:orgid:a" },
              "properties": { "consumptionhorizon": "1700;1;c" } },
            // Read up to the newest.
            { "id": "19:u2@thread.v2", "lastMessage": { "id": "1800", "from": "x/contacts/8:orgid:a" },
              "properties": { "consumptionhorizon": "1800;1;c" } },
            // Not a chat.
            { "id": "48:notifications", "lastMessage": { "id": "1900" } },
            { "lastMessage": {} },
        ]}),
    );

    let states = chat_unread_states(&client).await.unwrap();
    assert_eq!(
        states,
        [
            ("19:u1@thread.v2".to_string(), true),
            ("19:u2@thread.v2".to_string(), false),
            ("48:notifications".to_string(), false),
        ]
    );
    assert_eq!(unread_chat_ids(&client).await.unwrap(), ["19:u1@thread.v2"]);
    let sent = server.requests_to(&url);
    assert_eq!(sent[0].query("pageSize").as_deref(), Some("100"));
    assert_eq!(sent[0].query("view").as_deref(), Some("msnp24Equivalent"));

    server.json("GET", &url, 500, json!({}));
    assert!(unread_chat_ids(&client).await.is_err());
}

// TASK-0707: the unread chats come from every slice of conversations, not
// only the latest hundred (Test 2's "TEST 348 invite" and "Event
// group: Quarterly all-hands" were past them, read in the app and unread in
// Teams); a pushed change still reads just the first slice.
#[tokio::test]
async fn unread_chats_come_from_every_slice() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = format!("{CHAT}/v1/users/ME/conversations");
    let back = format!("{url}?view=msnp24Equivalent&syncState=older1");
    let newer = json!({ "conversations": [
        { "id": "19:new@thread.v2", "lastMessage": { "id": "1800", "from": "x/contacts/8:orgid:a" },
          "properties": { "consumptionhorizon": "1700;1;c" } },
    ], "_metadata": { "backwardLink": back } });
    let older = json!({ "conversations": [
        { "id": "19:old@thread.v2", "lastMessage": { "id": "900", "from": "x/contacts/8:orgid:a" },
          "properties": { "consumptionhorizon": "800;1;c" } },
        // (A chat both slices hold is counted once.)
        { "id": "19:new@thread.v2", "lastMessage": { "id": "1800", "from": "x/contacts/8:orgid:a" },
          "properties": { "consumptionhorizon": "1700;1;c" } },
    ], "_metadata": {} });
    server.on("GET", &url, move |req| {
        Reply::json(
            200,
            if req.query("syncState").is_some() {
                older.clone()
            } else {
                newer.clone()
            },
        )
    });
    assert_eq!(
        unread_chat_ids(&client).await.unwrap(),
        ["19:new@thread.v2", "19:old@thread.v2"]
    );
    let sent = server.requests_to(&url);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].query("syncState").as_deref(), Some("older1"));
    assert_eq!(sent[1].query("pageSize").as_deref(), Some("100"));
    assert_eq!(
        chat_unread_states(&client).await.unwrap(),
        [("19:new@thread.v2".to_string(), true)]
    );

    // An older slice failing keeps what the first one gave.
    let first = json!({ "conversations": [
        { "id": "19:new@thread.v2", "lastMessage": { "id": "1800", "from": "x/contacts/8:orgid:a" },
          "properties": { "consumptionhorizon": "1700;1;c" } },
    ], "_metadata": { "backwardLink": format!("{url}?syncState=broken") } });
    server.on("GET", &url, move |req| {
        if req.query("syncState").is_some() {
            Reply::json(500, json!({}))
        } else {
            Reply::json(200, first.clone())
        }
    });
    assert_eq!(
        unread_chat_ids(&client).await.unwrap(),
        ["19:new@thread.v2"]
    );
}

#[tokio::test]
async fn a_known_persons_name_needs_no_lookup() {
    let server = MockServer::start();
    let client = server.sign_in();
    remember_name("8:orgid:known-0531", "Known Person");
    assert_eq!(
        person_name(&client, "8:orgid:known-0531").await.as_deref(),
        Some("Known Person")
    );
    // Not a work user's MRI with an object id: nobody to ask.
    assert_eq!(person_name(&client, "28:bot-0531").await, None);
    assert_eq!(person_name(&client, "8:orgid:not-a-guid").await, None);
    assert!(server.requests().is_empty());
}

/// History details (TASK-0630): a call's cards are gathered across the
/// chat's pages, while pages still hold them (a transcript a page newer
/// than its recording), until the history ends.
#[tokio::test]
async fn a_calls_recap_is_gathered_across_older_pages() {
    let server = MockServer::start();
    let client = server.sign_in();
    let url = format!("{CHAT}/v1/users/ME/conversations/19%3Arec%40thread.v2/messages");
    let older = format!("{url}?syncState=older&pageSize=200");
    let rec = |call: &str| {
        format!(
            r#"<URIObject type="Video.2/CallRecording.1"><RecordingStatus status="Success" code="200"></RecordingStatus><Title>Call with Ann</Title><Identifiers><Id type="callId" value="{call}" /><Id type="AMSDocumentID" value="doc-{call}" /></Identifiers><RecordingContent contentTypes="Recording" timestamp="2026-12-12T09:22:20Z" duration="0:00:57.6" canVideoExpire="False"><item type="onedriveForBusinessVideo" uri="https://x-my.sharepoint.com/rec" driveId="b!d" driveItemId="01I" /></RecordingContent></URIObject>"#
        )
    };
    let transcript = r#"<URIObject type="Video.2/CallTranscript.1"><RecordingStatus status="Success" code="200"></RecordingStatus><Identifiers><Id type="callId" value="c3" /></Identifiers><RecordingContent contentTypes="Transcript" timestamp="2026-12-12T09:24:00Z" duration="0:00:57.6" /></URIObject>"#;
    let card = |id: &str, kind: &str, content: String| json!({ "id": id, "messagetype": kind, "content": content });
    let newest = json!({
        "messages": [
            message("4", "8:orgid:a", "<p>later</p>"),
            card("3", "RichText/Media_CallTranscript", transcript.to_string()),
        ],
        "_metadata": { "backwardLink": older },
    });
    let oldest = json!({
        "messages": [
            card("2", "RichText/Media_CallRecording", rec("c3")),
            card("1", "RichText/Media_CallRecording", rec("c1")),
        ],
        "_metadata": {},
    });
    server.on("GET", &url, move |r| {
        Reply::json(
            200,
            if r.query("syncState").as_deref() == Some("older") {
                oldest.clone()
            } else {
                newest.clone()
            },
        )
    });
    // Only on the older page.
    let r = call_recap(&client, "19:rec@thread.v2", "c1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.subject, "Call with Ann");
    assert_eq!(r.recordings[0].item_id, "01I");
    assert!(!r.transcript);
    assert_eq!(server.requests_to(&url).len(), 2);
    // Its transcript on the newest page, its recording on the older one:
    // both.
    let r = call_recap(&client, "19:rec@thread.v2", "c3")
        .await
        .unwrap()
        .unwrap();
    assert!(r.transcript);
    assert_eq!(r.recordings.len(), 1);
    assert_eq!(server.requests_to(&url).len(), 4);
    // Not in the chat at all: every page, then none.
    assert!(
        call_recap(&client, "19:rec@thread.v2", "c2")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(server.requests_to(&url).len(), 6);
}
