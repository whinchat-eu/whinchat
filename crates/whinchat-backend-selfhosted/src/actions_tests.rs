// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The message actions against the scripted local server (see `mock`):
//! what goes out, what comes back as state and events, and how each failure
//! is told.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use serde_json::{Value, json};
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    AccountId, Backend, ConnectionState, ConversationId, ErrorKind, Event, Mention, MessageId,
    MuteSetting, OutgoingMessage, PrivacySettings, ReactionAction, SecurityPolicy,
};

use crate::actions::{TalkCaps, parse_caps, valid_user_id, wire_text};
use crate::backend::TalkBackend;
use crate::client::{Env, Timing};
use crate::mock::{Mock, Resp, ocs, resp};
use crate::secret::{MemoryStore, Secret, SecretStore, Stored};
use crate::server::Server;

const LAX: SecurityPolicy = SecurityPolicy {
    allow_unprotected: true,
    require_quantum_safe: false,
};
pub(crate) const ROOMS: &str = "/ocs/v2.php/apps/spreed/api/v4/room";
pub(crate) const CHAT: &str = "/ocs/v2.php/apps/spreed/api/v1/chat";
const REACTION: &str = "/ocs/v2.php/apps/spreed/api/v1/reaction";
pub(crate) const CAPS: &str = "/ocs/v2.php/cloud/capabilities";
const PEOPLE: &str = "/ocs/v2.php/core/autocomplete/get";
pub(crate) const ALL: [&str; 7] = [
    "notification-levels",
    "chat-v2",
    "chat-replies",
    "edit-messages",
    "delete-messages",
    "reactions",
    "mention-flag",
];

fn fast() -> Timing {
    Timing {
        login_poll: Duration::from_millis(10),
        login_ttl: Duration::from_secs(10),
        refresh: Duration::from_millis(100),
        backoff_min: Duration::from_millis(10),
        backoff_max: Duration::from_millis(40),
        long_poll_secs: 30,
        min_cycle: Duration::from_millis(20),
        probe_retry: Duration::from_millis(200),
        call_ring: Duration::from_millis(400),
        call_pull_fails: 3,
        call_wait: Duration::from_secs(5),
        call_retry: Duration::from_millis(150),
    }
}

pub(crate) fn signed_in(mock: &Mock) -> (TalkBackend, AccountId) {
    let secrets = Arc::new(MemoryStore::default());
    let stored = Stored {
        server: Server::parse(&mock.url(), LAX)
            .unwrap()
            .as_str()
            .to_string(),
        user: "alice".into(),
        display_name: "Demo alice".into(),
        work: false,
        app_password: Secret::new("APP-SECRET-xyz-123"),
    };
    secrets
        .set(&serde_json::to_string(&stored).unwrap())
        .unwrap();
    let env = Env {
        secrets,
        state_dir: None,
        extra_roots: Vec::new(),
        direct: true,
        timing: fast(),
    };
    let b = TalkBackend::build("p1", env, Some(&mock.url()), LAX).unwrap();
    (b, AccountId("alice".into()))
}

fn caps_answer(features: &[&str]) -> Resp {
    ocs(&json!({ "capabilities": { "spreed": {
        "features": features,
        "config": { "call": { "supported-reactions": ["\u{2764}\u{FE0F}", "\u{1F44D}", "\u{1F602}"] } },
    }}})
    .to_string())
    // (the capabilities are not wrapped in a list, but in an object)
}

/// A mock server that offers `features`.
pub(crate) fn mock_with(features: &[&str]) -> Mock {
    let mock = Mock::http();
    mock.on("GET", CAPS, vec![caps_answer(features)]);
    mock
}

/// Replaces the scripted answers (the first matching route wins).
fn reset(mock: &Mock) {
    mock.routes_clear();
    mock.on("GET", CAPS, vec![caps_answer(&ALL)]);
}

pub(crate) fn room() -> ConversationId {
    ConversationId("r1".into())
}

pub(crate) fn msg(id: i64) -> MessageId {
    MessageId(id.to_string())
}

fn mention(start: usize, len: usize, id: &str) -> Mention {
    Mention {
        start,
        len,
        account_or_user_id: AccountId(id.into()),
    }
}

fn kind_of(e: whinchat_protocol::Error) -> ErrorKind {
    e.kind()
}

// ------------------------------------------------------------ pure parts

#[test]
fn the_capabilities_are_read_from_the_server_answer() {
    let body = caps_answer(&ALL).body;
    let caps = parse_caps(body.as_bytes()).unwrap();
    assert!(caps.talk() && caps.has("edit-messages") && !caps.has("threads"));
    assert_eq!(caps.reactions.len(), 3);
    // Talk missing: the answer is fine, nothing is offered.
    let none = parse_caps(br#"{"ocs":{"data":{"capabilities":{"theming":{}}}}}"#).unwrap();
    assert_eq!(none, TalkCaps::default());
    // Not an answer of that shape.
    for bad in ["", "[]", "{}", "{\"ocs\":3}", "<xml/>"] {
        assert_eq!(
            kind_of(parse_caps(bad.as_bytes()).unwrap_err()),
            ErrorKind::Service,
            "{bad}"
        );
    }
}

#[test]
fn mentions_are_written_as_quoted_ids() {
    let text = "hi Bob Demo, and @carol!";
    let wire = wire_text(
        text,
        &[mention(17, 6, "carol"), mention(3, 8, "bob")], // out of order
    )
    .unwrap();
    assert_eq!(wire, "hi @\"bob\", and @\"carol\"!");
    // Scalar values, not bytes.
    let wire = wire_text("\u{1F600} Bob \u{00E9}", &[mention(2, 3, "bob")]).unwrap();
    assert_eq!(wire, "\u{1F600} @\"bob\" \u{00E9}");
    assert_eq!(wire_text("plain", &[]).unwrap(), "plain");
    // Ids that could break out of their quotes, ranges that cannot be.
    for bad in [
        wire_text("hello", &[mention(0, 5, "bob\" @all")]),
        wire_text("hello", &[mention(0, 5, "bob\nx")]),
        wire_text("hello", &[mention(0, 5, "")]),
        wire_text("hello", &[mention(0, 5, "{file}")]),
        wire_text("hello", &[mention(2, 9, "bob")]),
        wire_text("hello", &[mention(0, 0, "bob")]),
        wire_text("hello", &[mention(usize::MAX, 2, "bob")]),
        wire_text("hello", &[mention(0, 3, "bob"), mention(2, 2, "carol")]),
    ] {
        assert_eq!(kind_of(bad.unwrap_err()), ErrorKind::InvalidInput);
    }
    let many: Vec<Mention> = (0..101).map(|i| mention(i, 1, "bob")).collect();
    assert!(wire_text(&"x".repeat(101), &many).is_err());
    for ok in [
        "bob",
        "Bob.Demo-1",
        "o'brien",
        "a b",
        "guest/0f3a",
        "x@example.invalid",
    ] {
        assert!(valid_user_id(ok), "{ok}");
    }
    for bad in [
        "",
        " bob",
        "bob ",
        "a\"b",
        "a\\b",
        "a\nb",
        "a{b}",
        "é",
        &"x".repeat(256),
    ] {
        assert!(!valid_user_id(bad), "{bad:?}");
    }
}

// --------------------------------------------------------- capabilities

#[tokio::test]
async fn capabilities_follow_the_server_and_the_switches() {
    let mock = mock_with(&ALL);
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let (b, me) = signed_in(&mock);
    // Not asked yet: nothing is offered.
    let c = b.capabilities();
    assert!(!c.replies && !c.mentions && !c.people_search);
    assert!(!c.reactions && !c.edit_messages && !c.delete_messages);
    b.conversations(&me, 5).await.unwrap();
    let c = b.capabilities();
    assert!(c.replies && c.mentions && c.people_search);
    assert!(c.reactions && c.edit_messages && c.delete_messages);
    // Asked once.
    b.conversations(&me, 5).await.unwrap();
    assert_eq!(mock.requests_to(CAPS).len(), 1);
    // The person's switches hide what they switch off.
    let off = |key: &str| PrivacySettings {
        disabled_features: [key.to_string()].into(),
        ..PrivacySettings::default()
    };
    futures::executor::block_on(b.set_privacy(&me, &off(feature::REACTIONS))).unwrap();
    let c = b.capabilities();
    assert!(!c.reactions && c.edit_messages && c.delete_messages);
    futures::executor::block_on(b.set_privacy(&me, &off(feature::EDIT))).unwrap();
    let c = b.capabilities();
    assert!(c.reactions && !c.edit_messages && !c.delete_messages);
    // Still attachments, receipts and presence, no typing indicator.
    assert!(c.attachments && c.read_receipts && c.presence && !c.typing_indicator);
}

#[tokio::test]
async fn an_older_talk_offers_less() {
    let mock = mock_with(&["chat-v2", "reactions"]);
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    let c = b.capabilities();
    assert!(c.reactions && c.mentions && c.people_search);
    assert!(!c.replies && !c.edit_messages && !c.delete_messages);
    // What is not offered fails before any request.
    let before = mock.requests().len();
    let e = b
        .edit_message(&me, &room(), &msg(5), "x", &[])
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    let e = b.delete_message(&me, &room(), &msg(5)).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    let reply = OutgoingMessage {
        format: None,
        text: "a".into(),
        reply_to: Some(msg(5)),
        mentions: vec![],
    };
    let e = b.send_message_with(&me, &room(), &reply).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    assert_eq!(mock.requests().len(), before);
}

#[tokio::test]
async fn a_server_that_cannot_say_what_it_offers_offers_nothing() {
    let mock = Mock::http();
    mock.on("GET", CAPS, vec![resp(500, "{}")]);
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let (b, me) = signed_in(&mock);
    // The room list still works; the actions fail closed.
    b.conversations(&me, 5).await.unwrap();
    assert!(!b.capabilities().edit_messages);
    let e = b.delete_message(&me, &room(), &msg(5)).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Network);
    assert!(mock.requests().iter().all(|r| r.method == "GET"));
    // Garbage as the answer: also nothing, after the retry time.
    tokio::time::sleep(Duration::from_millis(250)).await;
    mock.routes_clear();
    mock.on("GET", CAPS, vec![resp(200, "not json")]);
    let e = b.delete_message(&me, &room(), &msg(5)).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Service);
    // And once it is fine, it works.
    tokio::time::sleep(Duration::from_millis(250)).await;
    mock.routes_clear();
    mock.on("GET", CAPS, vec![caps_answer(&ALL)]);
    mock.on("DELETE", &format!("{CHAT}/r1/5"), vec![ocs("[]")]);
    b.delete_message(&me, &room(), &msg(5)).await.unwrap();
}

// --------------------------------------------------------------- sending

#[tokio::test]
async fn a_reply_with_a_mention_goes_out_as_reply_to_and_a_quoted_id() {
    let mock = mock_with(&ALL);
    mock.on("POST", &format!("{CHAT}/r1"), vec![resp(201, "{}")]);
    let (b, me) = signed_in(&mock);
    let m = OutgoingMessage {
        format: None,
        text: "thanks @Bob Demo!".into(),
        reply_to: Some(msg(20)),
        mentions: vec![mention(7, 9, "bob")],
    };
    b.send_message_with(&me, &room(), &m).await.unwrap();
    let sent = mock.requests_to(&format!("{CHAT}/r1"));
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].json(),
        json!({ "message": "thanks @\"bob\"!", "replyTo": 20 })
    );
    assert_eq!(sent[0].header("ocs-apirequest"), Some("true"));
    // A plain message is the old request.
    let plain = OutgoingMessage {
        text: "hi".into(),
        ..OutgoingMessage::default()
    };
    b.send_message_with(&me, &room(), &plain).await.unwrap();
    assert_eq!(
        mock.requests_to(&format!("{CHAT}/r1"))[1].json(),
        json!({ "message": "hi" })
    );
}

#[tokio::test]
async fn a_send_that_cannot_be_right_sends_nothing() {
    let mock = mock_with(&ALL);
    mock.on("POST", &format!("{CHAT}/r1"), vec![resp(201, "{}")]);
    let (b, me) = signed_in(&mock);
    let with = |text: &str, reply: Option<MessageId>, mentions: Vec<Mention>| OutgoingMessage {
        format: None,
        text: text.into(),
        reply_to: reply,
        mentions,
    };
    for m in [
        with("hello", None, vec![mention(0, 99, "bob")]),
        with("hello", None, vec![mention(0, 2, "bob\"")]),
        with("  ", Some(msg(1)), vec![]),
        with("hello", Some(MessageId("x".into())), vec![]),
        with("hello", Some(msg(0)), vec![]),
        with(&"x".repeat(32_001), Some(msg(1)), vec![]),
    ] {
        let e = b.send_message_with(&me, &room(), &m).await.unwrap_err();
        assert!(
            matches!(e.kind(), ErrorKind::InvalidInput | ErrorKind::NotFound),
            "{e:?}"
        );
    }
    let m = with("hello", None, vec![mention(0, 2, "bob")]);
    let evil = ConversationId("../x".into());
    assert_eq!(
        b.send_message_with(&me, &evil, &m)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    let other = AccountId("carol".into());
    assert_eq!(
        b.send_message_with(&other, &room(), &m)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert!(mock.requests().iter().all(|r| r.method != "POST"));
}

// ----------------------------------------------------- edit and delete

#[tokio::test]
async fn an_edit_is_a_put_of_the_new_text_with_its_mentions() {
    let mock = mock_with(&ALL);
    mock.on("PUT", &format!("{CHAT}/r1/21"), vec![resp(200, "{}")]);
    let (b, me) = signed_in(&mock);
    b.edit_message(&me, &room(), &msg(21), "ok @Bob", &[mention(3, 4, "bob")])
        .await
        .unwrap();
    let sent = mock.requests_to(&format!("{CHAT}/r1/21"));
    assert_eq!(
        (sent[0].method.as_str(), sent[0].json()),
        ("PUT", json!({ "message": "ok @\"bob\"" }))
    );
    for (id, text) in [(MessageId(String::new()), "x"), (msg(21), "  ")] {
        assert!(b.edit_message(&me, &room(), &id, text, &[]).await.is_err());
    }
    assert_eq!(mock.requests_to(&format!("{CHAT}/r1/21")).len(), 1);
}

#[tokio::test]
async fn delete_takes_ok_and_accepted() {
    let mock = mock_with(&ALL);
    mock.on(
        "DELETE",
        &format!("{CHAT}/r1/21"),
        vec![resp(200, "{}"), resp(202, "{}")],
    );
    let (b, me) = signed_in(&mock);
    b.delete_message(&me, &room(), &msg(21)).await.unwrap();
    b.delete_message(&me, &room(), &msg(21)).await.unwrap();
    assert_eq!(mock.requests_to(&format!("{CHAT}/r1/21")).len(), 2);
}

/// Every way a request can fail is told by what the person can do about it,
/// without any text of the message or the server's own words.
#[tokio::test]
async fn failures_are_classified_for_every_action() {
    let mock = mock_with(&ALL);
    let (b, me) = signed_in(&mock);
    for (status, kind) in [
        (400, ErrorKind::InvalidInput),
        (401, ErrorKind::SessionExpired),
        (403, ErrorKind::PermissionDenied),
        (404, ErrorKind::NotFound),
        (405, ErrorKind::InvalidInput),
        (409, ErrorKind::Conflict),
        (413, ErrorKind::InvalidInput),
        (429, ErrorKind::RateLimited),
        (500, ErrorKind::Network),
        (503, ErrorKind::Network),
    ] {
        let secret = "APP-SECRET-xyz-123 private words";
        reset(&mock);
        mock.on("PUT", &format!("{CHAT}/r1/9"), vec![resp(status, secret)]);
        mock.on(
            "DELETE",
            &format!("{CHAT}/r1/9"),
            vec![resp(status, secret)],
        );
        mock.on(
            "POST",
            &format!("{REACTION}/r1/9"),
            vec![resp(status, secret)],
        );
        mock.on(
            "DELETE",
            &format!("{REACTION}/r1/9"),
            vec![resp(status, secret)],
        );
        mock.on("POST", &format!("{CHAT}/r1"), vec![resp(status, secret)]);
        let results = [
            (
                "edit",
                b.edit_message(&me, &room(), &msg(9), "x", &[]).await,
            ),
            ("delete", b.delete_message(&me, &room(), &msg(9)).await),
            (
                "remove",
                b.react(&me, &room(), &msg(9), "\u{1F44D}", ReactionAction::Remove)
                    .await,
            ),
            (
                "reply",
                b.send_message_with(
                    &me,
                    &room(),
                    &OutgoingMessage {
                        format: None,
                        text: "x".into(),
                        reply_to: Some(msg(9)),
                        mentions: vec![],
                    },
                )
                .await,
            ),
        ];
        for (what, r) in results {
            let e = r.unwrap_err();
            assert_eq!(e.kind(), kind, "{what} {status}");
            assert!(!e.message().contains("private") && !e.message().contains("SECRET"));
        }
        // Adding a reaction that is there already is what was asked for.
        let added = b
            .react(&me, &room(), &msg(9), "\u{1F44D}", ReactionAction::Add)
            .await;
        if status == 409 {
            added.unwrap();
        } else {
            assert_eq!(added.unwrap_err().kind(), kind, "add {status}");
        }
    }
}

#[tokio::test]
async fn an_unreachable_server_is_a_network_error() {
    let mock = mock_with(&ALL);
    let (b, me) = signed_in(&mock);
    // Learn what the server offers, then lose it.
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    b.conversations(&me, 5).await.unwrap();
    drop(mock);
    let e = b.delete_message(&me, &room(), &msg(1)).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Network);
    assert!(e.is_retryable());
    let e = b.search_people(&me, "bob", 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Network);
}

// ------------------------------------------------------------- mute

#[tokio::test]
async fn a_room_is_muted_with_the_notification_level() {
    let mock = mock_with(&ALL);
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let notify = format!("{ROOMS}/r1/notify");
    mock.on("POST", &notify, vec![ocs("[]")]);
    let (b, me) = signed_in(&mock);
    // Not offered before the server has been asked; nothing is sent for it.
    assert!(!b.capabilities().mute_chats);
    b.conversations(&me, 5).await.unwrap();
    let c = b.capabilities();
    assert!(c.mute_chats && !c.mark_unread);
    // Talk has no time: a mute for a time and for good are both "never" (3).
    b.set_muted(&me, &room(), MuteSetting::Until(9))
        .await
        .unwrap();
    b.set_muted(&me, &room(), MuteSetting::Forever)
        .await
        .unwrap();
    b.set_muted(&me, &room(), MuteSetting::Off).await.unwrap();
    let levels: Vec<_> = mock
        .requests_to(&notify)
        .iter()
        .map(|r| r.json()["level"].as_i64())
        .collect();
    assert_eq!(levels, [Some(3), Some(3), Some(0)]);
    // No mark as unread on the service.
    assert_eq!(
        kind_of(b.mark_unread(&me, &room(), true).await.unwrap_err()),
        ErrorKind::Unsupported
    );
    // A bad token never reaches the server.
    let before = mock.requests().len();
    let bad = ConversationId("../x".into());
    assert!(b.set_muted(&me, &bad, MuteSetting::Forever).await.is_err());
    assert_eq!(mock.requests().len(), before);
}

#[tokio::test]
async fn an_older_talk_without_levels_cannot_mute_and_unmuting_falls_back_to_always() {
    let mock = mock_with(&["chat-v2"]);
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    assert!(!b.capabilities().mute_chats);
    let before = mock.requests().len();
    assert_eq!(
        kind_of(
            b.set_muted(&me, &room(), MuteSetting::Forever)
                .await
                .unwrap_err()
        ),
        ErrorKind::Unsupported
    );
    assert_eq!(mock.requests().len(), before);
    // A server that refuses the default (0) gets "always" (1).
    let mock = mock_with(&ALL);
    let notify = format!("{ROOMS}/r1/notify");
    mock.on("POST", &notify, vec![resp(400, "{}"), ocs("[]")]);
    let (b, me) = signed_in(&mock);
    b.set_muted(&me, &room(), MuteSetting::Off).await.unwrap();
    let levels: Vec<_> = mock
        .requests_to(&notify)
        .iter()
        .map(|r| r.json()["level"].as_i64())
        .collect();
    assert_eq!(levels, [Some(0), Some(1)]);
    // A refusal is an error, not a success.
    let mock = mock_with(&ALL);
    mock.on("POST", &notify, vec![resp(403, "{}")]);
    let (b, me) = signed_in(&mock);
    assert_eq!(
        kind_of(
            b.set_muted(&me, &room(), MuteSetting::Forever)
                .await
                .unwrap_err()
        ),
        ErrorKind::PermissionDenied
    );
}

// ------------------------------------------------------------- reactions

#[tokio::test]
async fn reactions_are_posted_and_deleted_with_the_servers_spelling() {
    let mock = mock_with(&ALL);
    mock.on("POST", &format!("{REACTION}/r1/9"), vec![resp(201, "{}")]);
    mock.on("DELETE", &format!("{REACTION}/r1/9"), vec![resp(200, "{}")]);
    let (b, me) = signed_in(&mock);
    // `❤` without its variation selector is the server's `❤️`.
    b.react(&me, &room(), &msg(9), "\u{2764}", ReactionAction::Add)
        .await
        .unwrap();
    b.react(&me, &room(), &msg(9), "\u{1F44D}", ReactionAction::Remove)
        .await
        .unwrap();
    let posted = &mock.requests_to(&format!("{REACTION}/r1/9"))[0];
    assert_eq!(posted.method, "POST");
    assert_eq!(posted.json(), json!({ "reaction": "\u{2764}\u{FE0F}" }));
    let deleted = &mock.requests_to(&format!("{REACTION}/r1/9"))[1];
    assert_eq!(deleted.method, "DELETE");
    assert!(
        deleted.has_query("reaction=%F0%9F%91%8D"),
        "{}",
        deleted.query
    );
    // Not an emoji the server takes, not an emoji at all, no message.
    let before = mock.requests().len();
    for (emoji, id) in [("\u{1F4A9}", 9), ("", 9), ("a b", 9), ("\u{1F44D}", 0)] {
        let e = b
            .react(&me, &room(), &msg(id), emoji, ReactionAction::Add)
            .await
            .unwrap_err();
        assert!(
            matches!(e.kind(), ErrorKind::InvalidInput | ErrorKind::NotFound),
            "{emoji:?}"
        );
    }
    assert_eq!(mock.requests().len(), before);
}

#[tokio::test]
async fn an_action_the_person_switched_off_fails_before_any_request() {
    let mock = mock_with(&ALL);
    let (b, me) = signed_in(&mock);
    let both = PrivacySettings {
        disabled_features: [feature::REACTIONS.to_string(), feature::EDIT.to_string()].into(),
        ..PrivacySettings::default()
    };
    b.set_privacy(&me, &both).await.unwrap();
    let e = b
        .react(&me, &room(), &msg(9), "\u{1F44D}", ReactionAction::Add)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    let e = b
        .edit_message(&me, &room(), &msg(9), "x", &[])
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    let e = b.delete_message(&me, &room(), &msg(9)).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    assert!(mock.requests().is_empty());
    // The data sheet names the switches.
    let sheet = b.data_sheet();
    for key in [feature::REACTIONS, feature::EDIT] {
        assert!(
            sheet.flows.iter().any(|f| f.feature == key && f.optional),
            "{key}"
        );
    }
}

// ---------------------------------------------------------- people search

#[tokio::test]
async fn people_are_found_through_the_user_autocomplete() {
    let mock = mock_with(&ALL);
    mock.on(
        "GET",
        PEOPLE,
        vec![ocs(
            &json!([
                { "id": "bob", "label": "Demo Bob", "source": "users", "subline": "bob@example.invalid" },
                { "id": "alice", "label": "Demo Alice", "source": "users" },
                { "id": "staff", "label": "Staff", "source": "groups" },
                { "id": "carol", "label": "Demo Carol", "source": "users", "shareWithDisplayNameUnique": "carol@example.invalid" },
                { "id": "dave\"x", "label": "Bad Id", "source": "users" },
                { "id": "erin", "label": "", "source": "users" },
            ])
            .to_string(),
        )],
    );
    let (b, me) = signed_in(&mock);
    let found = b.search_people(&me, "  demo ", 10).await.unwrap();
    let list: Vec<_> = found
        .iter()
        .map(|p| (p.id.0.as_str(), p.display_name.as_str()))
        .collect();
    assert_eq!(
        list,
        [
            ("bob", "Demo Bob"),
            ("carol", "Demo Carol"),
            ("erin", "erin")
        ]
    );
    assert_eq!(found[0].detail.as_deref(), Some("bob@example.invalid"));
    assert_eq!(found[1].detail.as_deref(), Some("carol@example.invalid"));
    assert_eq!(found[2].detail, None);
    let asked = &mock.requests_to(PEOPLE)[0];
    assert!(asked.has_query("search=demo") && asked.has_query("limit=11"));
    assert!(asked.query.contains("shareTypes%5B%5D=0") || asked.query.contains("shareTypes[]=0"));
    assert_eq!(b.search_people(&me, "demo", 2).await.unwrap().len(), 2);
    // Nothing typed or nothing wanted: no request.
    let n = mock.requests().len();
    assert!(b.search_people(&me, "  ", 5).await.unwrap().is_empty());
    assert!(b.search_people(&me, "demo", 0).await.unwrap().is_empty());
    assert_eq!(mock.requests().len(), n);
}

#[tokio::test]
async fn a_failed_or_malformed_people_search_is_an_error() {
    let mock = mock_with(&ALL);
    let (b, me) = signed_in(&mock);
    for (status, kind) in [
        (401, ErrorKind::SessionExpired),
        (403, ErrorKind::PermissionDenied),
        (429, ErrorKind::RateLimited),
        (500, ErrorKind::Network),
    ] {
        reset(&mock);
        mock.on("GET", PEOPLE, vec![resp(status, "{}")]);
        assert_eq!(
            b.search_people(&me, "bob", 5).await.unwrap_err().kind(),
            kind,
            "{status}"
        );
    }
    for body in [
        "not json",
        "{}",
        r#"{"ocs":{"data":"x"}}"#,
        r#"{"ocs":{"data":[1,2]}}"#,
    ] {
        reset(&mock);
        mock.on("GET", PEOPLE, vec![resp(200, body)]);
        assert_eq!(
            b.search_people(&me, "bob", 5).await.unwrap_err().kind(),
            ErrorKind::Service,
            "{body}"
        );
    }
}

// ---------------------------------------------------- state on messages

fn parent_json() -> Value {
    json!({ "id": 20, "token": "r1", "actorType": "users", "actorId": "bob",
            "actorDisplayName": "Demo Bob", "timestamp": 1_700_000_000, "message": "see you",
            "messageType": "comment", "messageParameters": [] })
}

#[tokio::test]
async fn listed_messages_carry_reply_reactions_edit_mentions_and_tombstones() {
    let mock = mock_with(&ALL);
    let history = json!([
        { "id": 30, "token": "r1", "actorType": "users", "actorId": "bob", "actorDisplayName": "Demo Bob",
          "timestamp": 1_700_000_100, "messageType": "comment",
          "message": "{mention-user1} yes, {mention-call1}",
          "messageParameters": {
            "mention-user1": { "type": "user", "id": "alice", "name": "Demo Alice" },
            "mention-call1": { "type": "call", "id": "r1", "name": "Demo Group" } },
          "parent": parent_json(),
          "reactions": { "\u{1F44D}": 2, "\u{2764}\u{FE0F}": 3, "\u{1F602}": 0 },
          "reactionsSelf": ["\u{1F44D}"],
          "lastEditTimestamp": 1_700_000_200 },
        { "id": 31, "token": "r1", "actorType": "users", "actorId": "alice", "actorDisplayName": "Demo Alice",
          "timestamp": 1_700_000_300, "message": "plain", "messageParameters": [], "messageType": "comment",
          "reactions": [], "reactionsSelf": [] },
        { "id": 32, "token": "r1", "actorType": "users", "actorId": "bob", "actorDisplayName": "Demo Bob",
          "timestamp": 1_700_000_400, "message": "Message deleted", "messageParameters": [],
          "messageType": "comment_deleted" },
        { "id": 33, "token": "r1", "actorType": "users", "actorId": "bob", "systemMessage": "message_edited",
          "message": "", "messageParameters": [], "messageType": "system", "parent": parent_json() },
    ]);
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![ocs(&history.to_string())],
    );
    let (b, me) = signed_in(&mock);
    let list = b.messages(&me, &room(), 50).await.unwrap();
    assert_eq!(list.len(), 3, "the bookkeeping message is not shown");
    let first = &list[0];
    assert_eq!(first.text, "@Demo Alice yes, @Demo Group");
    assert!(first.edited && !first.deleted);
    let reply = first.reply_to.as_ref().unwrap();
    assert_eq!(reply.id.0, "20");
    assert_eq!(reply.sender_name.as_deref(), Some("Demo Bob"));
    assert_eq!(reply.preview.as_deref(), Some("see you"));
    // One mention of a person; the call mention is no person.
    assert_eq!(first.mentions.len(), 1);
    let at = &first.mentions[0];
    let shown: String = first.text.chars().skip(at.start).take(at.len).collect();
    assert_eq!(
        (shown.as_str(), at.account_or_user_id.0.as_str()),
        ("@Demo Alice", "alice")
    );
    // Most used first, none with a count of zero.
    let r: Vec<_> = first
        .reactions
        .iter()
        .map(|r| (r.emoji.as_str(), r.count, r.mine))
        .collect();
    assert_eq!(r, [("\u{2764}\u{FE0F}", 3, false), ("\u{1F44D}", 2, true)]);
    let plain = &list[1];
    assert!(!plain.edited && plain.reply_to.is_none() && plain.mentions.is_empty());
    assert!(plain.reactions.is_empty() && plain.from_me);
    let gone = &list[2];
    assert!(gone.deleted && gone.text.is_empty() && gone.reactions.is_empty());
}

#[test]
fn mention_ranges_count_scalar_values() {
    use crate::talk::{ChatMessage, render_full};
    let m: ChatMessage = serde_json::from_value(json!({
        "id": 1, "message": "\u{1F600}\u{1F600} {mention-user1}\u{00E9} {mention-guest1}",
        "messageParameters": {
            "mention-user1": { "type": "user", "id": "bob", "name": "B\u{00F6}b" },
            "mention-guest1": { "type": "guest", "id": "guest/abc", "name": "Gast" } }
    }))
    .unwrap();
    let r = render_full(&m);
    assert_eq!(r.text, "\u{1F600}\u{1F600} @B\u{00F6}b\u{00E9} @Gast");
    assert_eq!(
        r.mentions
            .iter()
            .map(|m| (m.start, m.len, m.account_or_user_id.0.as_str()))
            .collect::<Vec<_>>(),
        [(3, 4, "bob"), (9, 5, "guest/abc")]
    );
    // A message that is only a file has no mentions to point at.
    let only_file: ChatMessage = serde_json::from_value(json!({
        "id": 2, "message": "{file}", "messageParameters": { "file": { "type": "file", "name": "a.png" } }
    }))
    .unwrap();
    assert!(render_full(&only_file).mentions.is_empty());
}

// ------------------------------------------------------------- events

pub(crate) async fn wait_for(
    s: &mut whinchat_protocol::BoxStream<'static, Event>,
    mut f: impl FnMut(&Event) -> bool,
) -> Event {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(e) = s.next().await {
            if f(&e) {
                return e;
            }
        }
        panic!("the stream ended");
    })
    .await
    .expect("event did not arrive in time")
}

#[tokio::test]
async fn system_messages_become_deleted_edited_and_reaction_events() {
    let mock = mock_with(&ALL);
    let rooms = r#"[{"token":"r1","type":2,"displayName":"Demo Group","unreadMessages":0,"lastActivity":300,
        "lastMessage":{"id":20,"message":"see you","actorId":"bob","actorType":"users"}}]"#;
    mock.on("GET", ROOMS, vec![ocs(rooms)]);
    let edited_parent = json!({ "id": 20, "token": "r1", "actorType": "users", "actorId": "bob",
        "actorDisplayName": "Demo Bob", "timestamp": 1_700_000_000, "message": "see you soon",
        "messageType": "comment", "messageParameters": [], "lastEditTimestamp": 1_700_000_500 });
    let reacted_parent = json!({ "id": 20, "token": "r1", "actorType": "users", "actorId": "bob",
        "message": "see you soon", "messageType": "comment", "messageParameters": [],
        "reactions": { "\u{1F44D}": 1 }, "reactionsSelf": ["\u{1F44D}"] });
    let deleted_parent = json!({ "id": 19, "token": "r1", "message": "Message deleted",
        "messageType": "comment_deleted", "messageParameters": [] });
    let system = |id: i64, what: &str, parent: &Value| {
        json!({ "id": id, "token": "r1", "actorType": "users", "actorId": "bob", "message": "",
                "messageType": "system", "systemMessage": what, "messageParameters": [], "parent": parent })
    };
    let news = json!([
        system(21, "message_edited", &edited_parent),
        system(22, "reaction", &reacted_parent),
        system(23, "message_deleted", &deleted_parent),
        // No parent: bookkeeping that says nothing.
        { "id": 24, "token": "r1", "message": "", "messageType": "system", "systemMessage": "reaction_revoked",
          "messageParameters": [] },
    ]);
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![
            resp(304, "").delayed(Duration::from_millis(30)),
            ocs(&news.to_string()),
            resp(304, ""),
        ],
    );
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    let mut s = b.events(&me).await.unwrap();
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    let e = wait_for(&mut s, |e| matches!(e, Event::MessageEdited(_))).await;
    let Event::MessageEdited(m) = e else {
        unreachable!()
    };
    assert_eq!(
        (m.id.0.as_str(), m.text.as_str(), m.edited),
        ("20", "see you soon", true)
    );
    assert_eq!(m.conversation, room());
    let e = wait_for(&mut s, |e| matches!(e, Event::ReactionsChanged { .. })).await;
    let Event::ReactionsChanged {
        conversation,
        message,
        reactions,
    } = e
    else {
        unreachable!()
    };
    assert_eq!((conversation, message.0.as_str()), (room(), "20"));
    assert_eq!(reactions.len(), 1);
    assert!(reactions[0].mine && reactions[0].count == 1);
    let e = wait_for(&mut s, |e| matches!(e, Event::MessageDeleted { .. })).await;
    assert_eq!(
        e,
        Event::MessageDeleted {
            conversation: room(),
            message: MessageId("19".into())
        }
    );
}

/// The server's long poll skips bookkeeping messages posted between two
/// polls; the look after an idle poll finds them, and only the newer ones.
#[tokio::test]
async fn an_idle_poll_is_followed_by_a_look_for_what_it_missed() {
    let mock = mock_with(&ALL);
    let rooms = r#"[{"token":"r1","type":2,"displayName":"Demo Group","unreadMessages":0,"lastActivity":300,
        "lastMessage":{"id":20,"message":"see you","actorId":"bob","actorType":"users"}}]"#;
    mock.on("GET", ROOMS, vec![ocs(rooms)]);
    let parent = json!({ "id": 20, "token": "r1", "actorType": "users", "actorId": "bob",
        "message": "see you", "messageType": "comment", "messageParameters": [],
        "reactions": { "\u{1F44D}": 1 }, "reactionsSelf": [] });
    let system = |id: i64| {
        json!({ "id": id, "token": "r1", "actorType": "users", "actorId": "bob", "message": "",
                "messageType": "system", "systemMessage": "reaction", "messageParameters": [],
                "parent": parent })
    };
    // The look shows the newest messages: one already known, one new.
    let seen = json!([system(19), system(21)]);
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![resp(304, ""), ocs(&seen.to_string()), resp(304, "")],
    );
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    let mut s = b.events(&me).await.unwrap();
    let e = wait_for(&mut s, |e| matches!(e, Event::ReactionsChanged { .. })).await;
    assert!(matches!(e, Event::ReactionsChanged { ref message, .. } if message.0 == "20"));
    let asked = mock.requests_to(&format!("{CHAT}/r1"));
    assert!(asked[0].has_query("lookIntoFuture=1"));
    assert!(asked[1].has_query("lookIntoFuture=0") && asked[1].has_query("limit=20"));
}

/// The parent in a reaction's system message can lag behind; the reactions
/// come from the message as the server holds it now.
#[tokio::test]
async fn reactions_come_from_the_message_as_it_is_now() {
    let mock = mock_with(&ALL);
    let rooms = r#"[{"token":"r1","type":2,"displayName":"Demo Group","unreadMessages":0,"lastActivity":300,
        "lastMessage":{"id":20,"message":"see you","actorId":"bob","actorType":"users"}}]"#;
    mock.on("GET", ROOMS, vec![ocs(rooms)]);
    let parent = |reactions: Value| {
        json!({ "id": 20, "token": "r1", "actorType": "users", "actorId": "bob",
        "message": "see you", "messageType": "comment", "messageParameters": [],
        "reactions": reactions, "reactionsSelf": [] })
    };
    let system = json!({ "id": 21, "token": "r1", "actorType": "users", "actorId": "bob", "message": "",
        "messageType": "system", "systemMessage": "reaction", "messageParameters": [],
        "parent": parent(json!({})) });
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![
            ocs(&json!([system]).to_string()),
            ocs(&json!([parent(json!({ "\u{1F44D}": 2 }))]).to_string()),
            resp(304, ""),
        ],
    );
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    let mut s = b.events(&me).await.unwrap();
    let e = wait_for(&mut s, |e| matches!(e, Event::ReactionsChanged { .. })).await;
    let Event::ReactionsChanged { reactions, .. } = e else {
        unreachable!()
    };
    assert_eq!(reactions.len(), 1);
    assert_eq!(reactions[0].count, 2);
    let asked = mock.requests_to(&format!("{CHAT}/r1"));
    assert!(asked[1].has_query("lastKnownMessageId=21") && asked[1].has_query("limit=1"));
}
