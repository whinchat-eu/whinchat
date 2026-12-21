// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Talk polls against the scripted local server: what goes out, how a poll
//! and the messages about it are read, and what hostile answers do.

use serde_json::{Value, json};
use whinchat_protocol::{Backend, ConnectionState, ErrorKind, Event, NewPoll};

use crate::actions_tests::{ALL, CHAT, ROOMS, mock_with, msg, room, signed_in, wait_for};
use crate::mock::{Mock, Resp, ocs, resp};
use crate::polls::{parse_poll, poll_id_of};
use crate::talk::ChatMessage;

const POLL: &str = "/ocs/v2.php/apps/spreed/api/v1/poll";

fn features() -> Vec<&'static str> {
    let mut f = ALL.to_vec();
    f.push("talk-polls");
    f
}

fn poll_json(status: i64, max_votes: i64) -> Value {
    json!({ "id": 5, "question": "Lunch?", "options": ["Pizza", "Soup", "Salad"],
        "votes": { "option-0": 2, "option-2": 1 }, "numVoters": 3, "status": status,
        "resultMode": 0, "maxVotes": max_votes, "votedSelf": [2] })
}

fn poll_message(id: i64) -> Value {
    json!({ "id": id, "token": "r1", "actorType": "users", "actorId": "bob",
        "actorDisplayName": "Demo Bob", "timestamp": 1_700_000_000, "messageType": "comment",
        "message": "{object}",
        "messageParameters": { "object": { "type": "talk-poll", "id": "5", "name": "Lunch?" } } })
}

fn new_poll() -> NewPoll {
    NewPoll {
        question: " Lunch? ".into(),
        options: vec!["Pizza".into(), "Soup ".into(), "Salad".into()],
        multiple: false,
    }
}

/// A server that offers polls and has poll 5 in message 40.
fn polls_server(max_votes: i64, status: i64) -> Mock {
    polls_server_deleting(max_votes, status, ocs(&poll_json(1, max_votes).to_string()))
}

fn polls_server_deleting(max_votes: i64, status: i64, deleted: Resp) -> Mock {
    let mock = mock_with(&features());
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![ocs(&json!([poll_message(40)]).to_string())],
    );
    mock.on(
        "GET",
        &format!("{POLL}/r1/5"),
        vec![ocs(&poll_json(status, max_votes).to_string())],
    );
    mock.on(
        "POST",
        &format!("{POLL}/r1/5"),
        vec![ocs(&poll_json(status, max_votes).to_string())],
    );
    mock.on("DELETE", &format!("{POLL}/r1/5"), vec![deleted]);
    mock.on(
        "POST",
        &format!("{POLL}/r1"),
        vec![resp(201, &poll_json(0, 1).to_string())],
    );
    mock
}

#[tokio::test]
async fn a_poll_is_created_with_trimmed_texts_and_the_choice_mode() {
    let mock = polls_server(1, 0);
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.ok();
    b.create_poll(&me, &room(), &new_poll()).await.unwrap();
    let mut multi = new_poll();
    multi.multiple = true;
    b.create_poll(&me, &room(), &multi).await.unwrap();
    let sent = mock.requests_to(&format!("{POLL}/r1"));
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].method, "POST");
    assert_eq!(
        sent[0].json(),
        json!({ "question": "Lunch?", "options": ["Pizza", "Soup", "Salad"],
            "resultMode": 0, "maxVotes": 1 })
    );
    assert_eq!(sent[1].json()["maxVotes"], 0);
}

#[tokio::test]
async fn an_invalid_poll_or_a_server_without_polls_sends_nothing() {
    let mock = polls_server(1, 0);
    let (b, me) = signed_in(&mock);
    let before = mock.requests().len();
    let mut bad = new_poll();
    bad.options = vec!["only one".into()];
    assert_eq!(
        b.create_poll(&me, &room(), &bad).await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let mut twin = new_poll();
    twin.options = vec!["a".into(), "a ".into()];
    assert_eq!(
        b.create_poll(&me, &room(), &twin).await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(mock.requests().len(), before);
    // A room token that could change the path.
    let evil = whinchat_protocol::ConversationId("../x".into());
    assert!(b.create_poll(&me, &evil, &new_poll()).await.is_err());
    assert_eq!(mock.requests().len(), before);

    let plain = mock_with(&ALL);
    let (b, me) = signed_in(&plain);
    assert_eq!(
        b.create_poll(&me, &room(), &new_poll())
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
    assert!(plain.requests_to(&format!("{POLL}/r1")).is_empty());
}

#[tokio::test]
async fn the_capability_follows_the_servers_features() {
    let mock = mock_with(&features());
    let (b, me) = signed_in(&mock);
    assert!(
        !b.capabilities().polls,
        "nothing is known before the server was asked"
    );
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    b.conversations(&me, 5).await.unwrap();
    assert!(b.capabilities().polls);
    let plain = mock_with(&ALL);
    let (b, me) = signed_in(&plain);
    plain.on("GET", ROOMS, vec![ocs("[]")]);
    b.conversations(&me, 5).await.unwrap();
    assert!(!b.capabilities().polls);
}

#[tokio::test]
async fn a_poll_message_carries_the_poll_with_counts_and_my_vote() {
    let mock = polls_server(1, 0);
    let (b, me) = signed_in(&mock);
    let list = b.messages(&me, &room(), 50).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].text, "Lunch?");
    let p = list[0].poll.as_ref().expect("the poll is attached");
    assert_eq!(
        (p.question.as_str(), p.multiple, p.closed),
        ("Lunch?", false, false)
    );
    let got: Vec<_> = p
        .options
        .iter()
        .map(|o| (o.id.as_str(), o.text.as_str(), o.votes, o.mine))
        .collect();
    assert_eq!(
        got,
        [
            ("0", "Pizza", 2, false),
            ("1", "Soup", 0, false),
            ("2", "Salad", 1, true)
        ]
    );
}

#[tokio::test]
async fn a_poll_that_cannot_be_read_leaves_the_message_a_plain_one() {
    let mock = mock_with(&features());
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![ocs(&json!([poll_message(40)]).to_string())],
    );
    mock.on("GET", &format!("{POLL}/r1/5"), vec![resp(404, "")]);
    let (b, me) = signed_in(&mock);
    let list = b.messages(&me, &room(), 50).await.unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].poll.is_none());
}

#[tokio::test]
async fn a_vote_goes_out_as_positions_and_is_checked_first() {
    let mock = polls_server(1, 0);
    let (b, me) = signed_in(&mock);
    b.vote_poll(&me, &room(), &msg(40), &["1".to_string()])
        .await
        .unwrap();
    b.vote_poll(&me, &room(), &msg(40), &[]).await.unwrap();
    let posts: Vec<_> = mock
        .requests_to(&format!("{POLL}/r1/5"))
        .into_iter()
        .filter(|r| r.method == "POST")
        .collect();
    assert_eq!(posts[0].json(), json!({ "optionIds": [1] }));
    assert_eq!(posts[1].json(), json!({ "optionIds": [] }));
    let n = posts.len();
    // Two answers to a single-choice poll, an option that is not there, a text.
    for options in [
        vec!["0", "1"],
        vec!["3"],
        vec!["x"],
        vec!["-1"],
        vec!["1.0"],
    ] {
        let options: Vec<String> = options.into_iter().map(String::from).collect();
        let e = b
            .vote_poll(&me, &room(), &msg(40), &options)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{options:?}");
    }
    let after = mock
        .requests_to(&format!("{POLL}/r1/5"))
        .into_iter()
        .filter(|r| r.method == "POST")
        .count();
    assert_eq!(after, n, "nothing invalid reached the server");
}

#[tokio::test]
async fn a_multiple_choice_poll_takes_several_answers_once_each() {
    let mock = polls_server(0, 0);
    let (b, me) = signed_in(&mock);
    let ids: Vec<String> = ["0", "2", "2"].into_iter().map(String::from).collect();
    b.vote_poll(&me, &room(), &msg(40), &ids).await.unwrap();
    let post = mock
        .requests_to(&format!("{POLL}/r1/5"))
        .into_iter()
        .find(|r| r.method == "POST")
        .unwrap();
    assert_eq!(post.json(), json!({ "optionIds": [0, 2] }));
}

#[tokio::test]
async fn a_closed_poll_takes_no_vote_and_a_message_without_poll_is_not_found() {
    let mock = polls_server(1, 1);
    let (b, me) = signed_in(&mock);
    let e = b
        .vote_poll(&me, &room(), &msg(40), &["0".to_string()])
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Conflict);
    // Closing a closed poll is what was asked for.
    b.close_poll(&me, &room(), &msg(40)).await.unwrap();
    assert!(
        mock.requests_to(&format!("{POLL}/r1/5"))
            .iter()
            .all(|r| r.method == "GET")
    );

    let mock = mock_with(&features());
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![ocs(
            &json!([{ "id": 41, "token": "r1", "message": "hi", "messageParameters": [] }])
                .to_string(),
        )],
    );
    let (b, me) = signed_in(&mock);
    let e = b
        .vote_poll(&me, &room(), &msg(41), &["0".to_string()])
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
    let e = b.close_poll(&me, &room(), &msg(0)).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
}

#[tokio::test]
async fn closing_deletes_the_poll_and_a_refusal_is_told() {
    let mock = polls_server(1, 0);
    let (b, me) = signed_in(&mock);
    b.close_poll(&me, &room(), &msg(40)).await.unwrap();
    assert!(
        mock.requests_to(&format!("{POLL}/r1/5"))
            .iter()
            .any(|r| r.method == "DELETE")
    );

    // Somebody else's poll: the server says no.
    let mock = polls_server_deleting(1, 0, resp(403, ""));
    let (b, me) = signed_in(&mock);
    let e = b.close_poll(&me, &room(), &msg(40)).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
}

#[tokio::test]
async fn votes_and_closing_of_other_people_become_poll_events() {
    let mock = mock_with(&features());
    let rooms = r#"[{"token":"r1","type":2,"displayName":"Demo Group","unreadMessages":0,"lastActivity":300,
        "lastMessage":{"id":40,"message":"{object}","actorId":"bob","actorType":"users"}}]"#;
    mock.on("GET", ROOMS, vec![ocs(rooms)]);
    let news = json!([
        { "id": 41, "token": "r1", "actorType": "users", "actorId": "bob", "message": "", "messageType": "system",
          "systemMessage": "poll_voted", "messageParameters": { "poll": { "type": "talk-poll", "id": "5", "name": "Lunch?" } },
          "parent": poll_message(40) },
        { "id": 42, "token": "r1", "actorType": "users", "actorId": "bob", "message": "", "messageType": "system",
          "systemMessage": "poll_closed", "messageParameters": [], "parent": poll_message(40) },
        // About no poll: nothing.
        { "id": 43, "token": "r1", "message": "", "messageType": "system",
          "systemMessage": "poll_voted", "messageParameters": [] },
        poll_message(44),
    ]);
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![
            resp(304, "").delayed(std::time::Duration::from_millis(30)),
            ocs(&news.to_string()),
            resp(304, ""),
        ],
    );
    mock.on(
        "GET",
        &format!("{POLL}/r1/5"),
        vec![
            ocs(&poll_json(0, 1).to_string()),
            ocs(&poll_json(1, 1).to_string()),
            ocs(&poll_json(1, 1).to_string()),
        ],
    );
    let (b, me) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    let mut s = b.events(&me).await.unwrap();
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    let e = wait_for(&mut s, |e| matches!(e, Event::PollChanged { .. })).await;
    let Event::PollChanged {
        conversation,
        message,
        poll,
    } = e
    else {
        unreachable!()
    };
    assert_eq!(
        (conversation, message.0.as_str(), poll.closed),
        (room(), "40", false)
    );
    assert_eq!(poll.options[0].votes, 2);
    let e = wait_for(&mut s, |e| matches!(e, Event::PollChanged { .. })).await;
    let Event::PollChanged { poll, .. } = e else {
        unreachable!()
    };
    assert!(poll.closed);
    // The new poll message arrives with its poll; the bookkeeping is not shown.
    let e = wait_for(&mut s, |e| matches!(e, Event::Message(_))).await;
    let Event::Message(m) = e else { unreachable!() };
    assert_eq!(m.id.0, "44");
    assert!(m.poll.is_some());
}

fn answer(v: Value) -> Vec<u8> {
    json!({ "ocs": { "meta": { "statuscode": 200 }, "data": v } })
        .to_string()
        .into_bytes()
}

#[test]
fn polls_are_read_from_the_variants_of_the_votes_field() {
    // Keyed by position, keyed `option-N`, a list, and nothing (hidden results).
    for votes in [
        json!({ "0": 3, "1": 1 }),
        json!({ "option-0": 3, "option-1": 1 }),
        json!([3, 1]),
        json!([]),
    ] {
        let p = parse_poll(&answer(
            json!({ "question": "Q", "options": ["a", "b"], "votes": votes,
            "status": 0, "maxVotes": 3, "votedSelf": [1] }),
        ))
        .unwrap();
        assert!(p.multiple && !p.closed);
        assert_eq!(p.options.len(), 2);
        assert!(p.options[1].mine && !p.options[0].mine);
        assert_eq!(
            p.options[0].votes,
            if votes.as_array().is_some_and(Vec::is_empty) {
                0
            } else {
                3
            }
        );
    }
}

#[test]
fn hostile_polls_are_bounded_or_refused() {
    let long = "x".repeat(50_000);
    let many: Vec<Value> = (0..5000).map(|i| json!(format!("o{i}"))).collect();
    let p = parse_poll(&answer(json!({ "question": long, "options": many,
        "votes": { "0": u64::MAX, "1": -4, "2": "many", "option-3": 2.5 },
        "votedSelf": [0, 999999, "x", -1, 18446744073709551615u64], "status": "open", "maxVotes": null })))
    .unwrap();
    assert_eq!(p.options.len(), 20);
    assert_eq!(p.question.chars().count(), 1000);
    assert_eq!(p.options[0].votes, u32::MAX);
    assert_eq!(
        (p.options[1].votes, p.options[2].votes, p.options[3].votes),
        (0, 0, 0)
    );
    assert!(p.options[0].mine && p.options.iter().filter(|o| o.mine).count() == 1);
    // Options that are no text are empty; no question, no options, no object: refused.
    let p = parse_poll(&answer(
        json!({ "question": "Q", "options": [1, null, {"a": 1}] }),
    ))
    .unwrap();
    assert!(p.options.iter().all(|o| o.text.is_empty()));
    for bad in [
        json!({ "question": "", "options": ["a"] }),
        json!({ "question": "Q", "options": [] }),
        json!({ "question": "Q" }),
        json!([]),
        json!("poll"),
        json!(null),
    ] {
        assert!(parse_poll(&answer(bad.clone())).is_err(), "{bad}");
    }
    assert!(parse_poll(b"not json").is_err());
    assert!(parse_poll(b"").is_err());
}

#[test]
fn the_poll_id_is_a_positive_number_from_a_talk_poll_parameter() {
    let m = |params: Value| -> ChatMessage {
        serde_json::from_value(json!({ "id": 1, "messageParameters": params })).unwrap()
    };
    assert_eq!(
        poll_id_of(&m(json!({ "object": { "type": "talk-poll", "id": "7" } }))),
        Some(7)
    );
    assert_eq!(
        poll_id_of(&m(json!({ "poll": { "type": "talk-poll", "id": 8 } }))),
        Some(8)
    );
    for bad in [
        json!({ "object": { "type": "file", "id": "7" } }),
        json!({ "object": { "type": "talk-poll", "id": "../7" } }),
        json!({ "object": { "type": "talk-poll", "id": "-3" } }),
        json!({ "object": { "type": "talk-poll", "id": "0" } }),
        json!({ "object": { "type": "talk-poll", "id": ["7"] } }),
        json!({ "object": { "type": "talk-poll" } }),
        json!({ "object": "talk-poll" }),
        json!([]),
        json!(null),
    ] {
        assert_eq!(poll_id_of(&m(bad.clone())), None, "{bad}");
    }
}
