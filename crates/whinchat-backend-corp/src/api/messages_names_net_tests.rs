// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! System events, forwarded messages and reactions named, against the
//! local test server.

use super::*;
use crate::test_support::MockServer;
use serde_json::json;

const MT: &str = "https://teams.microsoft.com/api/mt/amer";

fn mri() -> String {
    format!("8:orgid:{}", uuid::Uuid::new_v4())
}

#[tokio::test]
async fn events_forwards_and_reactions_get_their_peoples_names() {
    let server = MockServer::start();
    server.mint_tokens();
    let client = server.sign_in();
    let (pat, ann, bob, fay, rae) = (mri(), mri(), mri(), mri(), mri());
    let profiles = format!("{MT}/beta/users/fetchShortProfile");
    server.json(
        "POST",
        &profiles,
        200,
        json!({"value": [
            {"mri": ann, "displayName": "Ann"},
            {"mri": fay, "displayName": "Fay"},
            {"mri": rae, "displayName": "Rae"},
        ]}),
    );
    server.json(
        "POST",
        "https://graph.microsoft.com/v1.0/$batch",
        200,
        json!({"responses": []}),
    );
    let mut out = vec![
        MessageView {
            sender: "Pat".into(),
            sender_mri: pat.clone(),
            ..Default::default()
        },
        MessageView {
            event: Some(ChatEvent {
                kind: "AddMember".into(),
                actor: ann.clone(),
                targets: vec![bob.clone(), "8:teamsvisitor:v1".into()],
                names: [("8:teamsvisitor:v1".to_string(), "Visitor".to_string())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            }),
            ..Default::default()
        },
        MessageView {
            forward: Some(Forwarded {
                sender_mri: fay.clone(),
                ..Default::default()
            }),
            ..Default::default()
        },
        MessageView {
            reactions: vec![Reaction {
                key: "like".into(),
                users: vec![Reactor {
                    mri: rae.clone(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        },
    ];
    name_events(&client, "19:meeting_names@thread.v2", &mut out).await;
    // A sender's name kept, to show only: it's what their client sent, not
    // a name a lookup found.
    assert_eq!(shown_name(&pat).as_deref(), Some("Pat"));
    assert_eq!(cached_name(&pat), None, "a sent name is no looked-up name");
    let event = out[1].event.as_ref().unwrap();
    assert!(out[1].text.contains("Ann"), "{}", out[1].text);
    assert_eq!(event.unverified, vec!["Visitor".to_string()]);
    assert_eq!(out[2].forward.as_ref().unwrap().sender_name, "Fay");
    assert_eq!(out[3].reactions[0].users[0].name, "Rae");
    // Asked for once, together: the event's people, the forward's sender
    // and who reacted (not the visitor the event named).
    let asked = server.requests_to(&profiles);
    assert_eq!(asked.len(), 1);
    let body = asked[0].json().to_string();
    for m in [&ann, &bob, &fay, &rae] {
        assert!(body.contains(m.as_str()), "{m} in {body}");
    }
    assert!(!body.contains("teamsvisitor"));

    // Known now: nothing asked again; someone nobody found is unknown.
    let mut again = vec![MessageView {
        forward: Some(Forwarded {
            sender_mri: fay.clone(),
            ..Default::default()
        }),
        ..Default::default()
    }];
    name_events(&client, "19:chat@thread.v2", &mut again).await;
    assert_eq!(again[0].forward.as_ref().unwrap().sender_name, "Fay");
    assert_eq!(server.requests_to(&profiles).len(), 1);
    assert!(person_name(&client, &bob).await.is_none());
    assert_eq!(person_name(&client, &fay).await.as_deref(), Some("Fay"));
}

/// The name a history message came with is the sender's client's: it isn't
/// kept as their name, so it doesn't name their later messages.
#[tokio::test]
async fn a_name_sent_in_the_history_does_not_name_later_messages() {
    let server = MockServer::start();
    let client = server.sign_in();
    let mallory = mri();
    let chat = "19:sent-names@thread.v2";
    let url = "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19%3Asent-names%40thread.v2/messages";
    let message = |id: &str, name: &str| {
        json!({"id": id, "messagetype": "RichText/Html", "content": "<p>pay this</p>",
            "imdisplayname": name, "from": format!("https://x/v1/users/ME/contacts/{mallory}"),
            "originalarrivaltime": "2026-11-20T10:00:00.000Z",
            "conversationLink": format!("https://x/v1/users/ME/conversations/{chat}")})
    };
    server.json(
        "GET",
        url,
        200,
        json!({"messages": [message("1", "The Boss")]}),
    );
    read_timeline_page(&client, chat, 50, None).await.unwrap();
    let push = crate::event_hub::Event {
        kind: crate::event_hub::EventKind::Chat,
        json: json!({"eventMessages": [{"resourceType": "NewMessage", "resource": message("2", "Mallory")}]})
            .to_string(),
    };
    let got = crate::corp_backend::events_from(&push, None, false);
    let [whinchat_protocol::Event::Message(m)] = got.as_slice() else {
        panic!("{got:?}");
    };
    assert_eq!(m.sender.name, "Mallory");
}
