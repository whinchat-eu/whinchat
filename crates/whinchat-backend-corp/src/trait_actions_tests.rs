// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The message actions of the trait against the local test server
//! ([`crate::test_support::MockServer`]; nothing leaves the machine): what
//! goes out, what comes back as state and events, and how each failure is
//! told.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    AccountId, Backend, ConversationId, ErrorKind, Event, Mention, MessageId, MuteSetting,
    OutgoingMessage, PrivacySettings, ReactionAction,
};

use crate::corp_backend::CorpBackend;
use crate::test_support::{MockServer, Reply};

const CHAT: &str = "https://amer.ng.msg.teams.microsoft.com";
const MT: &str = "https://teams.microsoft.com/api/mt/amer";
const CONV: &str = "19:a@thread.v2";
const CONV_URL: &str =
    "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19%3Aa%40thread.v2";
const ANN: &str = "8:orgid:aaaaaaaa-0000-0000-0000-000000000001";

fn backend() -> CorpBackend {
    static N: AtomicU64 = AtomicU64::new(0);
    let b = CorpBackend::with_profile(&format!("actions-{}", N.fetch_add(1, Ordering::Relaxed)))
        .unwrap();
    b.instance().run(|| {
        crate::config::test_config::set(Some(crate::test_support::signed_in_config()));
    });
    b
}

fn me() -> AccountId {
    AccountId(crate::test_support::ME_OID.into())
}

fn me_mri() -> String {
    format!("8:orgid:{}", crate::test_support::ME_OID)
}

fn conv() -> ConversationId {
    ConversationId(CONV.into())
}

fn msg(id: &str) -> MessageId {
    MessageId(id.into())
}

fn mention(start: usize, len: usize, id: &str) -> Mention {
    Mention {
        start,
        len,
        account_or_user_id: AccountId(id.into()),
    }
}

/// A message as the chat service lists it.
fn raw(id: &str, from: &str, html: &str) -> Value {
    json!({
        "id": id,
        "clientmessageid": format!("c{id}"),
        "messagetype": "RichText/Html",
        "contenttype": "Text",
        "content": html,
        "from": format!("{CHAT}/v1/users/ME/contacts/{from}"),
        "imdisplayname": "Ann Demo",
        "conversationid": CONV,
        "originalarrivaltime": "2026-11-01T10:00:00.000Z",
        "composetime": "2026-11-01T10:00:00.000Z",
    })
}

fn off(key: &str) -> PrivacySettings {
    PrivacySettings {
        disabled_features: [key.to_string()].into(),
        ..PrivacySettings::default()
    }
}

fn posts(server: &MockServer) -> Vec<crate::test_support::Request> {
    server
        .requests()
        .into_iter()
        .filter(|r| r.method == "POST" && r.url.starts_with(CONV_URL))
        .collect()
}

#[test]
fn the_capabilities_follow_the_privacy_switches() {
    let b = backend();
    let all = b.capabilities();
    assert!(all.replies && all.mentions && all.people_search);
    assert!(all.reactions && all.edit_messages && all.delete_messages);
    // Switched off: the controls are hidden.
    futures::executor::block_on(b.set_privacy(&me(), &off(feature::REACTIONS))).unwrap();
    let c = b.capabilities();
    assert!(!c.reactions && c.edit_messages && c.delete_messages);
    futures::executor::block_on(b.set_privacy(&me(), &off(feature::EDIT))).unwrap();
    let c = b.capabilities();
    assert!(c.reactions && !c.edit_messages && !c.delete_messages);
}

#[test]
fn the_data_sheet_names_the_new_switches_and_lists_the_chat_host() {
    let sheet = crate::datasheet::corp_sheet();
    for key in [feature::REACTIONS, feature::EDIT] {
        let f = sheet.flows.iter().find(|f| f.feature == key).unwrap();
        assert!(f.optional && !f.third_party, "{key}");
        assert!(f.hosts.iter().any(|h| h == "*.teams.microsoft.com"));
    }
    // A guard on the sheet lets the chat service through and refuses any
    // host the sheet does not list, whatever action asks.
    let g = crate::security::Guard::new(sheet, crate::traffic::TrafficLog::new());
    assert!(
        g.check_target("https", "amer.ng.msg.teams.microsoft.com")
            .is_ok()
    );
    assert!(g.check_target("https", "chat.example.invalid").is_err());
}

#[tokio::test]
async fn a_plain_message_goes_the_old_way() {
    let server = MockServer::start();
    server.json("POST", CONV_URL, 201, json!({}));
    let b = backend();
    let m = OutgoingMessage {
        text: "a < b".into(),
        ..OutgoingMessage::default()
    };
    b.send_message_with(&me(), &conv(), &m).await.unwrap();
    let sent = posts(&server);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].json()["content"], "<p>a &lt; b</p>");
}

#[tokio::test]
async fn a_reply_with_a_mention_carries_quote_and_mention() {
    let server = MockServer::start();
    let mut quoted = raw("1700", ANN, "<p>the <b>original</b> text</p>");
    quoted["imdisplayname"] = "Ann Demo".into();
    server.json("GET", &format!("{CONV_URL}/messages/1700"), 200, quoted);
    server.json("POST", CONV_URL, 201, json!({}));
    let b = backend();
    let text = "yes, @Ann Demo <i>said</i>";
    let m = OutgoingMessage {
        format: None,
        text: text.into(),
        reply_to: Some(msg("1700")),
        mentions: vec![mention(5, 9, ANN)],
    };
    b.send_message_with(&me(), &conv(), &m).await.unwrap();
    let sent = posts(&server);
    assert_eq!(sent.len(), 1, "one message goes out");
    let body = sent[0].json();
    let content = body["content"].as_str().unwrap();
    assert!(content.starts_with(
        "<blockquote itemscope itemtype=\"http://schema.skype.com/Reply\" itemid=\"1700\">"
    ));
    assert!(content.contains(&format!("itemid=\"{ANN}\">Ann Demo</strong>")));
    assert!(content.contains("<p itemprop=\"preview\">the original text</p>"));
    assert!(content.contains("yes, @<span itemtype=\"http://schema.skype.com/Mention\" itemscope=\"\" itemid=\"0\">Ann Demo</span> &lt;i&gt;said&lt;/i&gt;</p>"));
    assert_eq!(body["messagetype"], "RichText/Html");
    assert!(
        body["clientmessageid"]
            .as_str()
            .is_some_and(|c| !c.is_empty())
    );
    let props = &body["properties"];
    let listed: Value = serde_json::from_str(props["mentions"].as_str().unwrap()).unwrap();
    assert_eq!(listed[0]["mri"], ANN);
    assert_eq!(listed[0]["displayName"], "Ann Demo");
    let quoted: Value = serde_json::from_str(props["qtdMsgs"].as_str().unwrap()).unwrap();
    assert_eq!(quoted[0]["messageId"], "1700");
    assert_eq!(quoted[0]["sender"], ANN);
}

#[tokio::test]
async fn a_send_that_cannot_be_right_sends_nothing() {
    let server = MockServer::start();
    server.json("POST", CONV_URL, 201, json!({}));
    let b = backend();
    let kind = |m: OutgoingMessage| {
        let b = &b;
        async move {
            b.send_message_with(&me(), &conv(), &m)
                .await
                .unwrap_err()
                .kind()
        }
    };
    let with = |text: &str, mentions: Vec<Mention>| OutgoingMessage {
        format: None,
        text: text.into(),
        reply_to: None,
        mentions,
    };
    // A range outside the text, an overlap, a bad id, an empty text.
    assert_eq!(
        kind(with("hi", vec![mention(0, 9, ANN)])).await,
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(with("hello", vec![mention(0, 3, ANN), mention(2, 2, ANN)])).await,
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(with("hello", vec![mention(0, 3, "x\"y")])).await,
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(with("  ", vec![mention(0, 1, ANN)])).await,
        ErrorKind::InvalidInput
    );
    let reply = OutgoingMessage {
        format: None,
        text: "x".into(),
        reply_to: Some(msg("")),
        mentions: vec![],
    };
    assert_eq!(kind(reply).await, ErrorKind::InvalidInput);
    // Another account.
    let other = AccountId("someone-else".into());
    let m = with("hello", vec![mention(0, 2, ANN)]);
    assert_eq!(
        b.send_message_with(&other, &conv(), &m)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn a_reply_to_a_missing_or_deleted_message_is_not_sent() {
    let server = MockServer::start();
    server.json("POST", CONV_URL, 201, json!({}));
    let b = backend();
    let reply = |id: &str| OutgoingMessage {
        format: None,
        text: "answer".into(),
        reply_to: Some(msg(id)),
        mentions: vec![],
    };
    server.json("GET", &format!("{CONV_URL}/messages/404"), 404, json!({}));
    let e = b
        .send_message_with(&me(), &conv(), &reply("404"))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
    // Not what the service claims to send: no message at all.
    server.on("GET", &format!("{CONV_URL}/messages/odd"), |_| {
        Reply::text(200, "<html>no</html>")
    });
    let e = b
        .send_message_with(&me(), &conv(), &reply("odd"))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Service);
    let mut gone = raw("7", &me_mri(), "<p>x</p>");
    gone["properties"] = json!({ "deletetime": 1_800_000_000_000i64 });
    server.json("GET", &format!("{CONV_URL}/messages/7"), 200, gone);
    let e = b
        .send_message_with(&me(), &conv(), &reply("7"))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
    assert!(posts(&server).is_empty());
}

/// Every way a request can fail is told by what the person can do about it.
#[tokio::test]
async fn failures_are_classified_for_every_action() {
    let server = MockServer::start();
    let b = backend();
    let m = OutgoingMessage {
        format: None,
        text: "hello".into(),
        reply_to: None,
        mentions: vec![mention(0, 2, ANN)],
    };
    for (status, kind) in [
        (401, ErrorKind::SessionExpired),
        (403, ErrorKind::PermissionDenied),
        (404, ErrorKind::NotFound),
        (409, ErrorKind::Conflict),
        (412, ErrorKind::Conflict),
        (400, ErrorKind::InvalidInput),
        (500, ErrorKind::Network),
        (503, ErrorKind::Network),
    ] {
        server.json("POST", CONV_URL, status, json!({}));
        let e = b.send_message_with(&me(), &conv(), &m).await.unwrap_err();
        assert_eq!(e.kind(), kind, "send {status}");
        assert!(!e.message().contains("hello"), "no content in errors");
        server.json("DELETE", CONV_URL, status, json!({}));
        let e = b
            .delete_message(&me(), &conv(), &msg("1"))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), kind, "delete {status}");
        server.json("PUT", CONV_URL, status, json!({}));
        let e = b
            .react(&me(), &conv(), &msg("1"), "\u{1F44D}", ReactionAction::Add)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), kind, "react {status}");
    }
}

#[tokio::test]
async fn throttling_is_told_as_rate_limited_and_asks_again_later() {
    let server = MockServer::start();
    server.on("DELETE", CONV_URL, |_| {
        Reply::json(429, json!({})).header("Retry-After", "30")
    });
    let b = backend();
    let e = b
        .delete_message(&me(), &conv(), &msg("1"))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::RateLimited);
    assert!(e.is_retryable());
    // The service's throttle holds back the next call without reaching it.
    let before = server.requests().len();
    let e = b
        .react(
            &me(),
            &conv(),
            &msg("1"),
            "\u{2764}\u{FE0F}",
            ReactionAction::Remove,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::RateLimited);
    assert_eq!(
        server.requests().len(),
        before,
        "refused before the request"
    );
}

#[tokio::test]
async fn an_unreachable_service_is_a_network_error() {
    let server = MockServer::start();
    // A port nothing listens on.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    crate::auth::token_hosts::test_route::set(Some((
        closed,
        reqwest::Certificate::from_pem(server.ca_pem()).unwrap(),
    )));
    let b = backend();
    let e = b
        .delete_message(&me(), &conv(), &msg("1"))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Network);
    assert!(e.is_retryable());
}

#[tokio::test]
async fn an_edit_keeps_the_quote_and_replaces_text_and_mentions() {
    let server = MockServer::start();
    let url = format!("{CONV_URL}/messages/1800");
    let quote = "<blockquote itemscope itemtype=\"http://schema.skype.com/Reply\" itemid=\"1700\"><strong itemprop=\"mri\" itemid=\"8:orgid:q\">Quinn</strong><span itemprop=\"time\" itemid=\"1700\"></span><p itemprop=\"preview\">old question</p></blockquote>";
    let mut original = raw("1800", &me_mri(), &format!("{quote}<p>old answer</p>"));
    original["properties"] = json!({ "importance": "high", "mentions": "[]" });
    server.json("GET", &url, 200, original);
    server.json("PUT", &url, 200, json!({}));
    let b = backend();
    b.edit_message(
        &me(),
        &conv(),
        &msg("1800"),
        "new & <b>answer</b> Ann",
        &[mention(20, 3, ANN)],
    )
    .await
    .unwrap();
    let put = server
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    let body = put.json();
    let content = body["content"].as_str().unwrap();
    assert!(content.contains("itemid=\"1700\""), "the quote stays");
    assert!(content.contains(
        "new &amp; &lt;b&gt;answer&lt;/b&gt; <span itemtype=\"http://schema.skype.com/Mention\""
    ));
    assert!(!content.contains("old answer"));
    assert_eq!(body["properties"]["importance"], "high");
    assert!(body["properties"]["edittime"].as_i64().unwrap() > 0);
    let listed: Value =
        serde_json::from_str(body["properties"]["mentions"].as_str().unwrap()).unwrap();
    assert_eq!(listed[0]["mri"], ANN);
    assert!(body["properties"]["qtdMsgs"].is_string());
}

#[tokio::test]
async fn an_edit_that_must_not_happen_sends_no_put() {
    let server = MockServer::start();
    let url = |id: &str| format!("{CONV_URL}/messages/{id}");
    server.json("GET", &url("1"), 200, raw("1", ANN, "<p>theirs</p>"));
    let mut gone = raw("2", &me_mri(), "<p>x</p>");
    gone["properties"] = json!({ "deletetime": "1800000000000" });
    server.json("GET", &url("2"), 200, gone);
    let mut voice = raw("3", &me_mri(), "<p>x</p>");
    voice["messagetype"] = "RichText/Media_AudioMsg".into();
    server.json("GET", &url("3"), 200, voice);
    server.json("GET", &url("4"), 404, json!({}));
    server.json("PUT", CONV_URL, 200, json!({}));
    let b = backend();
    let edit = |id: &'static str, text: &'static str| {
        let b = &b;
        async move { b.edit_message(&me(), &conv(), &msg(id), text, &[]).await }
    };
    assert_eq!(
        edit("1", "x").await.unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        edit("2", "x").await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        edit("3", "x").await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        edit("4", "x").await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        edit("1", "  ").await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        edit("", "x").await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(server.requests().iter().all(|r| r.method != "PUT"));
}

#[tokio::test]
async fn a_conflicting_or_forbidden_edit_is_told_so() {
    let server = MockServer::start();
    let url = format!("{CONV_URL}/messages/9");
    server.json("GET", &url, 200, raw("9", &me_mri(), "<p>mine</p>"));
    let b = backend();
    for (status, kind) in [
        (412, ErrorKind::Conflict),
        (409, ErrorKind::Conflict),
        (403, ErrorKind::PermissionDenied),
        (429, ErrorKind::RateLimited),
    ] {
        server.on("PUT", &url, move |_| {
            Reply::json(status, json!({})).header("Retry-After", "0")
        });
        let e = b
            .edit_message(&me(), &conv(), &msg("9"), "x", &[])
            .await
            .unwrap_err();
        assert_eq!(e.kind(), kind, "{status}");
    }
    // The service answers with something that is no message.
    server.on("GET", &url, |_| Reply::text(200, "not json"));
    let e = b
        .edit_message(&me(), &conv(), &msg("9"), "x", &[])
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Service);
}

#[tokio::test]
async fn delete_is_a_soft_delete_of_the_message() {
    let server = MockServer::start();
    server.json("DELETE", CONV_URL, 200, json!({}));
    let b = backend();
    b.delete_message(&me(), &conv(), &msg("1900"))
        .await
        .unwrap();
    let sent = server.requests();
    assert_eq!(sent[0].method, "DELETE");
    assert_eq!(
        sent[0].url,
        format!("{CONV_URL}/messages/1900?behavior=softDelete")
    );
    assert_eq!(
        b.delete_message(&me(), &conv(), &msg(""))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
}

#[tokio::test]
async fn a_reaction_is_put_and_deleted_under_its_service_key() {
    let server = MockServer::start();
    server.json("PUT", CONV_URL, 200, json!({}));
    server.json("DELETE", CONV_URL, 200, json!({}));
    let b = backend();
    // The same emoji with and without the variation selector.
    for (emoji, key) in [
        ("\u{1F44D}", "like"),
        ("\u{2764}", "heart"),
        ("\u{2764}\u{FE0F}", "heart"),
    ] {
        b.react(&me(), &conv(), &msg("1700"), emoji, ReactionAction::Add)
            .await
            .unwrap();
        let put = server
            .requests()
            .into_iter()
            .rev()
            .find(|r| r.method == "PUT")
            .unwrap();
        assert!(put.url.ends_with("/messages/1700/properties?name=emotions"));
        assert_eq!(put.json()["emotions"]["key"], key);
    }
    b.react(
        &me(),
        &conv(),
        &msg("1700"),
        "\u{1F44D}",
        ReactionAction::Remove,
    )
    .await
    .unwrap();
    let del = server
        .requests()
        .into_iter()
        .find(|r| r.method == "DELETE")
        .unwrap();
    assert_eq!(del.json(), json!({ "emotions": { "key": "like" } }));
    // An emoji the service has no name for here, and no message.
    let before = server.requests().len();
    for (emoji, id) in [("\u{1F4A9}", "1"), ("", "1"), ("\u{1F44D}", "")] {
        let e = b
            .react(&me(), &conv(), &msg(id), emoji, ReactionAction::Add)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{emoji:?}");
    }
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn a_chat_is_muted_with_its_alerts_property_and_unread_stays_local() {
    let server = MockServer::start();
    server.json("PUT", CONV_URL, 200, json!({}));
    let b = backend();
    let c = b.capabilities();
    assert!(c.mute_chats && !c.mark_unread);
    // Teams has no time for a mute: a time and for good both set `alerts` to "false".
    b.set_muted(&me(), &conv(), MuteSetting::Until(9))
        .await
        .unwrap();
    b.set_muted(&me(), &conv(), MuteSetting::Forever)
        .await
        .unwrap();
    b.set_muted(&me(), &conv(), MuteSetting::Off).await.unwrap();
    let puts: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert!(
        puts.iter()
            .all(|r| r.url.ends_with("/properties?name=alerts"))
    );
    let alerts: Vec<_> = puts.iter().map(|r| r.json()["alerts"].clone()).collect();
    assert_eq!(alerts, [json!("false"), json!("false"), json!("true")]);
    // No mark as unread on the service, no empty conversation id.
    assert_eq!(
        b.mark_unread(&me(), &conv(), true)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
    let before = server.requests().len();
    let none = ConversationId(String::new());
    assert_eq!(
        b.set_muted(&me(), &none, MuteSetting::Forever)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn an_action_the_person_switched_off_fails_before_any_request() {
    let server = MockServer::start();
    server.json("PUT", CONV_URL, 200, json!({}));
    server.json("DELETE", CONV_URL, 200, json!({}));
    server.json("GET", CONV_URL, 200, raw("1", &me_mri(), "<p>x</p>"));
    let b = backend();
    b.set_privacy(&me(), &off(feature::REACTIONS))
        .await
        .unwrap();
    let e = b
        .react(&me(), &conv(), &msg("1"), "\u{1F44D}", ReactionAction::Add)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    // Edit is off together with delete.
    let both = PrivacySettings {
        disabled_features: [feature::EDIT.to_string()].into(),
        ..PrivacySettings::default()
    };
    b.set_privacy(&me(), &both).await.unwrap();
    let e = b
        .edit_message(&me(), &conv(), &msg("1"), "x", &[])
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    let e = b
        .delete_message(&me(), &conv(), &msg("1"))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    // Reactions work again with their switch back on.
    b.react(&me(), &conv(), &msg("1"), "\u{1F44D}", ReactionAction::Add)
        .await
        .unwrap();
    assert_eq!(server.requests().len(), 1);
}

fn candidates() -> Value {
    json!({ "value": [
        { "objectId": "aaaaaaaa-0000-0000-0000-000000000001", "objectType": "User", "displayName": "Ann Demo",
          "mail": "ann@example.invalid", "id": "x@t" },
        { "objectId": crate::test_support::ME_OID, "objectType": "User", "displayName": "Me Myself" },
        { "objectId": "g1", "objectType": "Group", "displayName": "A group" },
        { "objectId": "bbbbbbbb-0000-0000-0000-000000000002", "objectType": "User", "displayName": "Bob Demo",
          "userPrincipalName": "bob@example.invalid" },
        { "objectId": "cccccccc-0000-0000-0000-000000000003", "objectType": "User", "displayName": "Cy Demo",
          "mri": "8:orgid:\"bad id\"" },
    ] })
}

#[tokio::test]
async fn people_are_found_for_mention_completion() {
    let server = MockServer::start();
    server.mint_tokens();
    server.json(
        "POST",
        &format!("{MT}/beta/users/searchV2"),
        200,
        candidates(),
    );
    let b = backend();
    let found = b.search_people(&me(), "  demo ", 10).await.unwrap();
    let names: Vec<_> = found.iter().map(|p| p.display_name.as_str()).collect();
    assert_eq!(
        names,
        ["Ann Demo", "Bob Demo"],
        "no group, not me, no bad id"
    );
    assert_eq!(found[0].id.0, ANN);
    assert_eq!(found[0].detail.as_deref(), Some("ann@example.invalid"));
    assert_eq!(found[1].detail.as_deref(), Some("bob@example.invalid"));
    let limited = b.search_people(&me(), "demo", 1).await.unwrap();
    assert_eq!(limited.len(), 1);
    // Nothing typed or nothing wanted: no request.
    let before = server.requests().len();
    assert!(b.search_people(&me(), "   ", 5).await.unwrap().is_empty());
    assert!(b.search_people(&me(), "demo", 0).await.unwrap().is_empty());
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn a_failed_people_search_is_classified_by_its_status() {
    let server = MockServer::start();
    server.mint_tokens();
    let url = format!("{MT}/beta/users/searchV2");
    let b = backend();
    for (status, kind) in [
        (401, ErrorKind::SessionExpired),
        (403, ErrorKind::PermissionDenied),
        (429, ErrorKind::RateLimited),
        (500, ErrorKind::Network),
    ] {
        server.json("POST", &url, status, json!({}));
        let e = b.search_people(&me(), "ann", 5).await.unwrap_err();
        assert_eq!(e.kind(), kind, "{status}");
    }
    // A malformed answer is no list of people.
    server.on("POST", &url, |_| Reply::text(200, "{not json"));
    assert!(b.search_people(&me(), "ann", 5).await.is_err());
    server.json("POST", &url, 200, json!({ "value": "nothing" }));
    assert!(b.search_people(&me(), "ann", 5).await.unwrap().is_empty());
    server.json("POST", &url, 200, json!([1, 2]));
    assert!(b.search_people(&me(), "ann", 5).await.unwrap().is_empty());
}

#[tokio::test]
async fn listed_messages_carry_reactions_edit_quote_and_mentions() {
    let server = MockServer::start();
    let quote = "<blockquote itemscope itemtype=\"http://schema.skype.com/Reply\" itemid=\"1700\"><strong itemprop=\"mri\" itemid=\"8:orgid:q\">Quinn</strong><span itemprop=\"time\" itemid=\"1700\"></span><p itemprop=\"preview\">old question</p></blockquote>";
    let mut m = raw(
        "1800",
        ANN,
        &format!(
            "{quote}<p>Thanks <span itemtype=\"http://schema.skype.com/Mention\" itemscope=\"\" itemid=\"0\">Bob Demo</span>!</p>"
        ),
    );
    m["properties"] = json!({
        "edittime": "1800000000000",
        "mentions": json!([{"itemid": "0", "mri": "8:orgid:bbbbbbbb-0000-0000-0000-000000000002", "mentionType": "person", "displayName": "Bob Demo"}]).to_string(),
        "emotions": [
            {"key": "like", "users": [{"mri": ANN, "time": 1}, {"mri": me_mri(), "time": 2}]},
            {"key": "heart", "users": [{"mri": ANN, "time": 3}]},
        ],
    });
    let plain = raw("1801", ANN, "<p>plain</p>");
    server.json(
        "GET",
        &format!("{CONV_URL}/messages"),
        200,
        json!({ "messages": [plain, m] }),
    );
    let b = backend();
    let list = b.messages(&me(), &conv(), 10).await.unwrap();
    assert_eq!(list.len(), 2);
    let first = &list[0];
    assert_eq!(first.id.0, "1800");
    assert!(first.edited);
    assert_eq!(first.text, "Thanks Bob Demo!");
    let reply = first.reply_to.as_ref().unwrap();
    assert_eq!(reply.id.0, "1700");
    assert_eq!(reply.sender_name.as_deref(), Some("Quinn"));
    assert_eq!(reply.preview.as_deref(), Some("old question"));
    assert_eq!(first.mentions.len(), 1);
    let at = &first.mentions[0];
    let shown: String = first.text.chars().skip(at.start).take(at.len).collect();
    assert_eq!(shown, "Bob Demo");
    assert_eq!(
        at.account_or_user_id.0,
        "8:orgid:bbbbbbbb-0000-0000-0000-000000000002"
    );
    let like = first
        .reactions
        .iter()
        .find(|r| r.emoji == "\u{1F44D}")
        .unwrap();
    assert_eq!((like.count, like.mine), (2, true));
    let heart = first
        .reactions
        .iter()
        .find(|r| r.emoji == "\u{2764}")
        .unwrap();
    assert_eq!((heart.count, heart.mine), (1, false));
    let second = &list[1];
    assert!(!second.edited && second.reply_to.is_none() && second.mentions.is_empty());
    assert!(second.reactions.is_empty() && !second.deleted);
}

fn push(kind: &str, id: &str, resource: Value) -> String {
    let mut r = raw(id, ANN, "<p>pushed</p>");
    r["conversationLink"] = format!("{CHAT}/v1/users/ME/conversations/{CONV}").into();
    for (k, v) in resource.as_object().unwrap() {
        r[k] = v.clone();
    }
    json!({ "eventMessages": [{ "resourceType": kind, "resource": r }] }).to_string()
}

fn events(json: &str) -> Vec<Event> {
    crate::trait_actions::change_events(json, Some(&me_mri()))
}

#[test]
fn a_pushed_edit_becomes_an_edited_message() {
    let json = push(
        "MessageUpdate",
        "1800",
        json!({ "content": "<p>new text</p>", "properties": { "edittime": "1800000000000" } }),
    );
    let got = events(&json);
    let [Event::MessageEdited(m)] = got.as_slice() else {
        panic!("{got:?}");
    };
    assert_eq!((m.id.0.as_str(), m.text.as_str()), ("1800", "new text"));
    assert!(m.edited && !m.deleted && !m.from_me);
    assert_eq!(m.conversation.0, CONV);
    // Skype's way of marking an edit counts too.
    let got = events(&push(
        "NewMessage",
        "1801",
        json!({ "skypeeditedid": "c1" }),
    ));
    assert!(matches!(got.as_slice(), [Event::MessageEdited(m)] if m.edited));
    // The message events of the hub skip both, so nobody hears it twice.
    for json in [
        push("NewMessage", "1801", json!({ "skypeeditedid": "c1" })),
        push(
            "NewMessage",
            "1800",
            json!({ "properties": { "edittime": "1800000000000" } }),
        ),
    ] {
        assert!(crate::event_hub::message_events(&json).is_empty());
    }
}

#[test]
fn a_pushed_deletion_becomes_a_deleted_message() {
    for resource in [
        json!({ "properties": { "deletetime": "1800000000000" } }),
        json!({ "deletetime": 1_800_000_000_000i64 }),
    ] {
        let got = events(&push("MessageUpdate", "1800", resource));
        assert_eq!(
            got,
            [Event::MessageDeleted {
                conversation: conv(),
                message: msg("1800")
            }]
        );
    }
    // A null or zero deletetime is no deletion.
    for resource in [
        json!({ "properties": { "deletetime": null } }),
        json!({ "properties": { "deletetime": "0" } }),
    ] {
        assert!(events(&push("MessageUpdate", "1800", resource)).is_empty());
    }
}

#[test]
fn pushed_reactions_become_the_new_full_list() {
    let emotions = json!([
        {"key": "heart", "users": [{"mri": me_mri(), "time": 5}]},
        {"key": "like", "users": [{"mri": ANN, "time": 6}]},
    ]);
    let got = events(&push(
        "MessageUpdate",
        "1800",
        json!({ "properties": { "emotions": emotions } }),
    ));
    let [
        Event::ReactionsChanged {
            conversation,
            message,
            reactions,
        },
    ] = got.as_slice()
    else {
        panic!("{got:?}");
    };
    assert_eq!(
        (conversation.0.as_str(), message.0.as_str()),
        (CONV, "1800")
    );
    assert_eq!(reactions.len(), 2);
    assert!(
        reactions
            .iter()
            .any(|r| r.emoji == "\u{2764}" && r.mine && r.count == 1)
    );
    assert!(reactions.iter().any(|r| r.emoji == "\u{1F44D}" && !r.mine));
    // The last reaction removed: the list is empty, and it is still told.
    let got = events(&push(
        "MessageUpdate",
        "1800",
        json!({ "properties": { "emotions": "[]" } }),
    ));
    assert!(
        matches!(got.as_slice(), [Event::ReactionsChanged { reactions, .. }] if reactions.is_empty())
    );
    // A plain new message, a control message and junk say nothing here.
    assert!(events(&push("NewMessage", "1802", json!({}))).is_empty());
    assert!(
        events(&push(
            "MessageUpdate",
            "1802",
            json!({ "messagetype": "Control/Typing" })
        ))
        .is_empty()
    );
    for junk in ["", "not json", "{}", "[]", "{\"eventMessages\": 3}"] {
        assert!(events(junk).is_empty(), "{junk}");
    }
}

#[test]
fn a_pushed_message_carries_its_quote_and_mentions() {
    let quote = "<blockquote itemscope itemtype=\"http://schema.skype.com/Reply\" itemid=\"1700\"><strong itemprop=\"mri\" itemid=\"8:orgid:q\">Quinn</strong><span itemprop=\"time\" itemid=\"1700\"></span><p itemprop=\"preview\">old</p></blockquote>";
    let content = format!(
        "{quote}<p>hi <span itemtype=\"http://schema.skype.com/Mention\" itemid=\"0\">Bob</span></p>"
    );
    let json = push(
        "NewMessage",
        "1795000000001",
        json!({ "content": content, "properties": { "mentions": json!([{"itemid": "0", "mri": ANN}]).to_string() } }),
    );
    let raw = crate::event_hub::Event {
        kind: crate::event_hub::EventKind::Chat,
        json,
    };
    let got = crate::corp_backend::events_from(&raw, Some(&me_mri()), false);
    let [Event::Message(m)] = got.as_slice() else {
        panic!("{got:?}");
    };
    assert_eq!(m.text, "hi Bob", "the quote is not part of the text");
    assert_eq!(m.reply_to.as_ref().unwrap().id.0, "1700");
    assert_eq!(m.mentions.len(), 1);
    assert_eq!((m.mentions[0].start, m.mentions[0].len), (3, 3));
    assert_eq!(m.mentions[0].account_or_user_id.0, ANN);
}

/// A message's `imdisplayname` is the sending client's to set: the name
/// known for its sender wins, and a sent name is shown without the
/// characters that reorder or hide text.
#[test]
fn a_pushed_message_is_named_after_its_sender_not_the_name_sent() {
    let sender = |from: &str, sent: &str| {
        let mut r = raw("1795000000009", from, "<p>pay this</p>");
        r["imdisplayname"] = sent.into();
        r["conversationLink"] = format!("{CHAT}/v1/users/ME/conversations/{CONV}").into();
        let json = json!({ "eventMessages": [{ "resourceType": "NewMessage", "resource": r }] });
        let raw = crate::event_hub::Event {
            kind: crate::event_hub::EventKind::Chat,
            json: json.to_string(),
        };
        let got = crate::corp_backend::events_from(&raw, Some(&me_mri()), false);
        let [Event::Message(m)] = got.as_slice() else {
            panic!("{got:?}");
        };
        m.sender.name.clone()
    };
    let mallory = "8:orgid:aaaaaaaa-0000-0000-0000-00000000c0de";
    crate::api::messages::remember_name(mallory, "Mallory Mole");
    assert_eq!(sender(mallory, "The Boss"), "Mallory Mole");
    let unknown = "8:orgid:aaaaaaaa-0000-0000-0000-00000000c0df";
    assert_eq!(sender(unknown, "Ev\u{202E}il\u{7} One"), "Evil One");
}

/// A pushed message, new or edited, keeps the files it shares, with safe
/// names, so its download chips don't go missing until the next reload.
#[test]
fn pushed_and_edited_messages_keep_their_files() {
    let files = json!([{"fileName": "a\u{202E}b.txt", "fileType": "txt",
        "objectUrl": "https://contoso.sharepoint.com/sites/x/a.txt"}])
    .to_string();
    let chat = |json: String| crate::event_hub::Event {
        kind: crate::event_hub::EventKind::Chat,
        json,
    };
    let fresh = push(
        "NewMessage",
        "1795000000010",
        json!({ "properties": { "files": files } }),
    );
    let got = crate::corp_backend::events_from(&chat(fresh), Some(&me_mri()), false);
    let [Event::Message(m)] = got.as_slice() else {
        panic!("{got:?}");
    };
    assert_eq!(m.attachment_info.len(), 1);
    assert_eq!(m.attachments, [m.attachment_info[0].name.clone()]);
    assert!(
        !m.attachments[0].contains('\u{202E}'),
        "{:?}",
        m.attachments
    );
    let edit = push(
        "MessageUpdate",
        "1795000000010",
        json!({ "properties": { "files": files, "edittime": "1800000000000" } }),
    );
    let got = crate::corp_backend::events_from(&chat(edit), Some(&me_mri()), false);
    let [Event::MessageEdited(m)] = got.as_slice() else {
        panic!("{got:?}");
    };
    assert_eq!(m.attachment_info.len(), 1);
    assert!(
        !m.attachments[0].contains('\u{202E}'),
        "{:?}",
        m.attachments
    );
}

#[test]
fn a_pushed_message_says_whether_it_mentions_the_account() {
    let at = |mri: &str, text: &str| {
        let content = format!(
            "<p>{text} <span itemtype=\"http://schema.skype.com/Mention\" itemid=\"0\">X</span></p>"
        );
        let json = push(
            "NewMessage",
            "1795000000002",
            json!({ "content": content, "properties": { "mentions": json!([{"itemid": "0", "mri": mri}]).to_string() } }),
        );
        let raw = crate::event_hub::Event {
            kind: crate::event_hub::EventKind::Chat,
            json,
        };
        match crate::corp_backend::events_from(&raw, Some(&me_mri()), false).as_slice() {
            [Event::Message(m)] => m.mentions_me,
            other => panic!("{other:?}"),
        }
    };
    assert!(at(&me_mri(), "hi"));
    // The id is compared without regard to case.
    assert!(at(&me_mri().to_uppercase(), "hi"));
    assert!(!at(ANN, "hi"));
    // The text names the account; the mention data does not: no guess.
    assert!(!at(ANN, "hi @Me Demo"));
}

#[test]
fn a_message_without_mention_data_never_mentions_me() {
    let json = push(
        "NewMessage",
        "1795000000003",
        json!({ "content": "<p>@everyone and @me</p>" }),
    );
    let raw = crate::event_hub::Event {
        kind: crate::event_hub::EventKind::Chat,
        json,
    };
    let got = crate::corp_backend::events_from(&raw, Some(&me_mri()), false);
    assert!(matches!(got.as_slice(), [Event::Message(m)] if !m.mentions_me));
    // Without an own id nobody is "me", whatever the data says.
    let json = push(
        "NewMessage",
        "1795000000004",
        json!({ "content": "<p>hi</p>", "properties": { "mentions": json!([{"itemid": "0", "mri": ""}]).to_string() } }),
    );
    let raw = crate::event_hub::Event {
        kind: crate::event_hub::EventKind::Chat,
        json,
    };
    let got = crate::corp_backend::events_from(&raw, None, false);
    assert!(matches!(got.as_slice(), [Event::Message(m)] if !m.mentions_me));
}

#[test]
fn reaction_keys_and_emoji_map_both_ways() {
    use crate::trait_actions::{emoji_of_key, key_of_emoji};
    for (key, emoji) in [
        ("like", "\u{1F44D}"),
        ("yes", "\u{1F44D}"),
        ("heart", "\u{2764}"),
        ("angry", "\u{1F620}"),
    ] {
        assert_eq!(emoji_of_key(key), emoji);
    }
    assert_eq!(emoji_of_key("1f600_grinning"), "\u{1F600}");
    assert_eq!(
        emoji_of_key("1f468-200d-1f4bb_technologist"),
        "\u{1F468}\u{200D}\u{1F4BB}"
    );
    // Control, reordering and hidden characters aren't shown.
    for unknown in [
        "",
        "custom_x",
        "zzzz_a",
        "110000_x",
        "starMSER",
        "202e-1f44d_x",
        "0_x",
        "feff_x",
    ] {
        assert_eq!(emoji_of_key(unknown), "\u{1F642}", "{unknown}");
    }
    assert_eq!(key_of_emoji(" \u{1F44D} "), Some("like"));
    assert_eq!(key_of_emoji("\u{2764}\u{FE0F}"), Some("heart"));
    assert_eq!(key_of_emoji("x"), None);
}
