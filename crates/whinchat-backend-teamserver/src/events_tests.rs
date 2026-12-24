// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The event stream against the scripted server: connection, frames, reconnect and resync.

use std::time::Duration;

use futures::StreamExt;
use whinchat_protocol::{
    Backend, BoxStream, ConnectionState, ConversationId, ErrorKind, Event, MessageId, Presence,
};
use whinchat_tls::netconf::{NetConf, OPT_PROXY};
use whinchat_tls::test_server::{MockProxy, ProxyBehaviour};

use crate::backend::TeamserverBackend;
use crate::mock::{Mock, resp};
use crate::secret::{MemoryStore, SecretStore};
use crate::tests::{
    LAX, TOKEN, account, bob, dm, env, id, me, post_json, post_list, roots_of, script, signed_in,
    stored, town,
};

type Events = BoxStream<'static, Event>;

async fn next(s: &mut Events) -> Option<Event> {
    tokio::time::timeout(Duration::from_secs(5), s.next())
        .await
        .expect("an event within five seconds")
}

/// The next event that `want` takes (the others, traffic records included, are skipped).
async fn until<T>(s: &mut Events, want: impl Fn(&Event) -> Option<T>) -> T {
    loop {
        let e = next(s).await.expect("the stream is open");
        if let Some(t) = want(&e) {
            return t;
        }
    }
}

async fn connected(s: &mut Events) {
    until(s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected)).then_some(())
    })
    .await;
}

async fn started(m: &Mock) -> (TeamserverBackend, Events) {
    let b = signed_in(m);
    let mut s = b.events(&account()).await.unwrap();
    connected(&mut s).await;
    (b, s)
}

fn frame(event: &str, data: serde_json::Value, channel: &str) -> String {
    serde_json::json!({"event": event, "data": data, "broadcast": {"channel_id": channel}, "seq": 1})
        .to_string()
}

fn posted(post: &str, channel: &str, mentions: &[String]) -> String {
    frame(
        "posted",
        serde_json::json!({"post": post, "mentions": serde_json::to_string(mentions).unwrap()}),
        channel,
    )
}

fn texts(list: &[Event]) -> Vec<String> {
    list.iter()
        .filter_map(|e| match e {
            Event::Message(m) => Some(m.text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_socket_opens_with_the_token_in_the_header_only_and_posts_arrive() {
    let m = Mock::http().await;
    script(&m);
    let (_b, mut s) = started(&m).await;
    let up = &m.upgrades()[0];
    assert_eq!(up.path, "/api/v4/websocket");
    assert!(up.query.is_empty());
    assert_eq!(
        up.header("authorization"),
        Some(&*format!("Bearer {TOKEN}"))
    );

    let p = post_json("p9", &town(), &bob(), "hello **you**", 2500);
    assert!(m.ws_send(&posted(&p, &town(), &[me()])));
    let msg = until(&mut s, |e| match e {
        Event::Message(m) => Some(m.clone()),
        _ => None,
    })
    .await;
    assert_eq!(msg.text, "hello **you**");
    assert_eq!(msg.sender.name, "bob");
    assert!(msg.mentions_me && !msg.from_me);
    // The unread count follows the server's: 2 unread before, one more now.
    let (conv, count) = until(&mut s, |e| match e {
        Event::Unread {
            conversation,
            count,
        } => Some((conversation.clone(), *count)),
        _ => None,
    })
    .await;
    assert_eq!((conv, count), (ConversationId(town()), 3));
    // Our own posts are no unread.
    let own = post_json("p8", &town(), &me(), "mine", 2600);
    assert!(m.ws_send(&posted(&own, &town(), &[])));
    let msg = until(&mut s, |e| match e {
        Event::Message(m) => Some(m.clone()),
        _ => None,
    })
    .await;
    assert!(msg.from_me);
}

#[tokio::test]
async fn a_post_the_channel_list_already_counted_does_not_count_again() {
    let m = Mock::http().await;
    script(&m);
    let (_b, mut s) = started(&m).await;
    let unread = |e: &Event| match e {
        Event::Unread { count, .. } => Some(*count),
        _ => None,
    };

    // The post raced the read of the channel list (create_at 1000 is its last post): the 2 unread
    // of the list include it.
    let old = post_json("p6", &town(), &bob(), "raced", 1000);
    m.ws_send(&posted(&old, &town(), &[]));
    assert_eq!(until(&mut s, unread).await, 2);
    // A newer post counts, and the server sending it twice counts once.
    let fresh = post_json("p7", &town(), &bob(), "fresh", 2500);
    m.ws_send(&posted(&fresh, &town(), &[]));
    assert_eq!(until(&mut s, unread).await, 3);
    m.ws_send(&posted(&fresh, &town(), &[]));
    assert_eq!(until(&mut s, unread).await, 3);
}

#[tokio::test]
async fn edits_deletes_reactions_typing_presence_pins_and_reads_become_events() {
    let m = Mock::http().await;
    script(&m);
    let p1 = post_json("p1", &town(), &bob(), "old", 100);
    m.on(
        "GET",
        &format!("/posts/{}", id("p1")),
        vec![resp(
            200,
            &p1.replace(
                r#""metadata":{}"#,
                &format!(
                    r#""metadata":{{"reactions":[{{"user_id":"{}","post_id":"{}","emoji_name":"+1"}}]}}"#,
                    bob(),
                    id("p1")
                ),
            ),
        )],
    );
    m.on(
        "GET",
        &format!("/channels/{}/pinned", town()),
        vec![resp(200, &post_list(&[], &[]))],
    );
    let (b, mut s) = started(&m).await;

    let edited = p1
        .replace("\"old\"", "\"new\"")
        .replace(r#""edit_at":0"#, r#""edit_at":300"#);
    m.ws_send(&frame(
        "post_edited",
        serde_json::json!({"post": edited}),
        &town(),
    ));
    let e = until(&mut s, |e| match e {
        Event::MessageEdited(m) => Some(m.clone()),
        _ => None,
    })
    .await;
    assert_eq!(e.text, "new");
    assert!(e.edited);

    m.ws_send(&frame(
        "reaction_added",
        serde_json::json!({"reaction": serde_json::json!({"user_id": bob(), "post_id": id("p1"), "emoji_name": "+1"}).to_string()}),
        &town(),
    ));
    let r = until(&mut s, |e| match e {
        Event::ReactionsChanged {
            message, reactions, ..
        } => Some((message.clone(), reactions.clone())),
        _ => None,
    })
    .await;
    assert_eq!(r.0, MessageId(id("p1")));
    assert_eq!(r.1[0].emoji, "👍");

    m.ws_send(&frame(
        "typing",
        serde_json::json!({"user_id": bob(), "parent_id": ""}),
        &town(),
    ));
    let (who, active) = until(&mut s, |e| match e {
        Event::Typing { sender, active, .. } => Some((sender.name.clone(), *active)),
        _ => None,
    })
    .await;
    assert_eq!((who.as_str(), active), ("bob", true));
    // Typing of the own account is not reported.
    m.ws_send(&frame(
        "typing",
        serde_json::json!({"user_id": me()}),
        &town(),
    ));

    m.ws_send(&frame(
        "status_change",
        serde_json::json!({"user_id": bob(), "status": "away"}),
        "",
    ));
    let p = until(&mut s, |e| match e {
        Event::Presence { presence, .. } => Some(*presence),
        _ => None,
    })
    .await;
    assert_eq!(p, Presence::Away);

    // A pin shows as an edit of the post; the pinned list the interface read is updated.
    b.list_pinned(&account(), &ConversationId(town()))
        .await
        .unwrap();
    let pinned = p1.replace(r#""update_at":100"#, r#""is_pinned":true,"update_at":400"#);
    m.ws_send(&frame(
        "post_edited",
        serde_json::json!({"post": pinned}),
        &town(),
    ));
    let pins = until(&mut s, |e| match e {
        Event::PinsChanged { pinned, .. } => Some(pinned.clone()),
        _ => None,
    })
    .await;
    assert_eq!(pins, vec![MessageId(id("p1"))]);

    m.ws_send(&frame(
        "post_deleted",
        serde_json::json!({"post": p1}),
        &town(),
    ));
    let d = until(&mut s, |e| match e {
        Event::MessageDeleted { message, .. } => Some(message.clone()),
        _ => None,
    })
    .await;
    assert_eq!(d, MessageId(id("p1")));

    m.ws_send(&frame(
        "channel_viewed",
        serde_json::json!({"channel_id": town()}),
        "",
    ));
    let c = until(&mut s, |e| match e {
        Event::Unread { count, .. } => Some(*count),
        _ => None,
    })
    .await;
    assert_eq!(c, 0);
}

#[tokio::test]
async fn after_a_drop_the_missed_posts_come_once_and_the_seen_ones_not_again() {
    let m = Mock::http().await;
    script(&m);
    let (_b, mut s) = started(&m).await;

    let p2 = post_json("p2", &town(), &bob(), "live", 2500);
    m.ws_send(&posted(&p2, &town(), &[]));
    until(&mut s, |e| matches!(e, Event::Unread { .. }).then_some(())).await;

    // While the connection is down: one more post, and the server's counts moved on.
    let p3 = post_json("p3", &town(), &bob(), "missed", 3000);
    m.clear("GET", "/users/me/channels");
    m.on(
        "GET",
        "/users/me/channels",
        vec![resp(
            200,
            &format!(
                r#"[{{"id":"{t}","team_id":"{tm}","type":"O","display_name":"Town Square","name":"town-square","total_msg_count":7,"last_post_at":3000}},
                    {{"id":"{d}","team_id":"","type":"D","display_name":"","name":"{a}__{b}","total_msg_count":3,"last_post_at":2000}}]"#,
                t = town(),
                tm = crate::tests::team(),
                d = dm(),
                a = bob(),
                b = me()
            ),
        )],
    );
    m.on(
        "GET",
        &format!("/channels/{}/posts", town()),
        vec![resp(
            200,
            &post_list(&[p2.clone(), p3.clone()], &["p3", "p2"]),
        )],
    );
    // (The direct channel answers 404: it is skipped, the others are still read.)
    m.ws_drop();

    let mut seen = Vec::new();
    let mut reconnecting = false;
    let mut again = false;
    for _ in 0..50 {
        let e = next(&mut s).await.expect("open");
        match &e {
            Event::Connection(ConnectionState::Reconnecting) => reconnecting = true,
            Event::Connection(ConnectionState::Connected) => again = true,
            _ => {}
        }
        let done = matches!(&e, Event::Message(m) if m.text == "missed");
        seen.push(e);
        if done {
            break;
        }
    }
    assert!(reconnecting && again, "{seen:?}");
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::Unread { count: 4, .. })),
        "the server's count after the gap: {seen:?}"
    );
    assert_eq!(
        texts(&seen),
        vec!["missed".to_string()],
        "p2 is not shown twice"
    );
    assert_eq!(m.upgrades().len(), 2);

    // And on it goes; a post that is sent again by the server is still shown once.
    let p4 = post_json("p4", &town(), &bob(), "after", 3500);
    m.ws_send(&posted(&p4, &town(), &[]));
    m.ws_send(&posted(&p4, &town(), &[]));
    m.ws_send(&posted(
        &post_json("p5", &town(), &bob(), "last", 3600),
        &town(),
        &[],
    ));
    let mut later = Vec::new();
    for _ in 0..50 {
        let e = next(&mut s).await.expect("open");
        let done = matches!(&e, Event::Message(m) if m.text == "last");
        later.push(e);
        if done {
            break;
        }
    }
    assert_eq!(texts(&later), vec!["after".to_string(), "last".to_string()]);
}

#[tokio::test]
async fn a_channel_whose_missed_posts_cannot_be_read_does_not_stop_the_resync() {
    let m = Mock::http().await;
    script(&m);
    let (_b, mut s) = started(&m).await;

    // While the connection is down both channels get a post; the newest channel's answer is not
    // understood (or too large), the direct channel's is fine.
    m.clear("GET", "/users/me/channels");
    m.on(
        "GET",
        "/users/me/channels",
        vec![resp(
            200,
            &format!(
                r#"[{{"id":"{t}","team_id":"{tm}","type":"O","display_name":"Town Square","name":"town-square","total_msg_count":7,"last_post_at":3100}},
                    {{"id":"{d}","team_id":"","type":"D","display_name":"","name":"{a}__{b}","total_msg_count":4,"last_post_at":3000}}]"#,
                t = town(),
                tm = crate::tests::team(),
                d = dm(),
                a = bob(),
                b = me()
            ),
        )],
    );
    m.on(
        "GET",
        &format!("/channels/{}/posts", town()),
        vec![resp(200, "not json")],
    );
    let p3 = post_json("p3", &dm(), &bob(), "missed", 3000);
    // A post id the server does not make (27 characters) is not taken.
    let bad =
        post_json("p2", &dm(), &bob(), "bad", 2900).replace(&id("p2"), &format!("{}x", id("p2")));
    m.on(
        "GET",
        &format!("/channels/{}/posts", dm()),
        vec![resp(200, &post_list(&[bad, p3], &["p3"]))],
    );
    m.ws_drop();

    // (A message or an edit: the first read of the channels may have raced the new list.)
    let missed = until(&mut s, |e| match e {
        Event::Message(m) | Event::MessageEdited(m) => {
            assert_ne!(m.text, "bad");
            (m.text == "missed").then_some(())
        }
        _ => None,
    });
    tokio::time::timeout(Duration::from_secs(5), missed)
        .await
        .expect("the direct channel's missed post");
    // The connection stays: no further reconnect.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(m.upgrades().len(), 2);
}

#[tokio::test]
async fn a_channel_a_resync_could_not_read_is_read_from_its_own_point_by_the_next() {
    let m = Mock::http().await;
    script(&m);
    let (_b, mut s) = started(&m).await;
    // A live post first: the first read of the channels is done, the last post seen is 2500.
    let p2 = post_json("p2", &town(), &bob(), "live", 2500);
    m.ws_send(&posted(&p2, &town(), &[]));
    until(&mut s, |e| matches!(e, Event::Unread { .. }).then_some(())).await;

    m.clear("GET", "/users/me/channels");
    m.on(
        "GET",
        "/users/me/channels",
        vec![resp(
            200,
            &format!(
                r#"[{{"id":"{t}","team_id":"{tm}","type":"O","display_name":"Town Square","name":"town-square","total_msg_count":7,"last_post_at":3000}},
                    {{"id":"{d}","team_id":"","type":"D","display_name":"","name":"{a}__{b}","total_msg_count":4,"last_post_at":3100}}]"#,
                t = town(),
                tm = crate::tests::team(),
                d = dm(),
                a = bob(),
                b = me()
            ),
        )],
    );
    // The town channel cannot be read on the first reconnect, and can on the second; the direct
    // channel's newer post moves the last post seen past the town channel's missed one.
    let p3 = post_json("p3", &town(), &bob(), "missed", 3000);
    m.on(
        "GET",
        &format!("/channels/{}/posts", town()),
        vec![resp(200, "not json"), resp(200, &post_list(&[p3], &["p3"]))],
    );
    let p4 = post_json("p4", &dm(), &bob(), "direct", 3100);
    m.on(
        "GET",
        &format!("/channels/{}/posts", dm()),
        vec![resp(200, &post_list(&[p4], &["p4"]))],
    );
    m.ws_drop();
    let direct = until(&mut s, |e| match e {
        Event::Message(m) if m.text == "direct" => Some(()),
        _ => None,
    });
    tokio::time::timeout(Duration::from_secs(5), direct)
        .await
        .expect("the direct channel's post");
    assert!(m.until(Mock::ws_connected).await);
    m.ws_drop();

    let mut seen = Vec::new();
    let collect = async {
        loop {
            let e = next(&mut s).await.expect("open");
            let done =
                matches!(&e, Event::Message(m) | Event::MessageEdited(m) if m.text == "missed");
            seen.push(e);
            if done {
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), collect)
        .await
        .expect("the town channel's missed post");
    // Nothing more of it later.
    while let Ok(Some(e)) = tokio::time::timeout(Duration::from_millis(300), s.next()).await {
        seen.push(e);
    }
    assert_eq!(texts(&seen), vec!["missed".to_string()], "{seen:?}");
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, Event::MessageEdited(m) if m.text == "missed")),
        "{seen:?}"
    );
}

#[tokio::test]
async fn a_post_in_a_channel_the_account_has_left_again_keeps_the_connection() {
    let m = Mock::http().await;
    script(&m);
    let (_b, mut s) = started(&m).await;
    // An unknown channel: its state answers 404 (the account was taken out again).
    let gone = post_json("p6", &id("gone"), &bob(), "gone", 2500);
    m.ws_send(&posted(&gone, &id("gone"), &[]));
    m.ws_send(&frame("post_unread", serde_json::json!({}), &id("gone")));
    let after = post_json("p7", &town(), &bob(), "after", 2600);
    m.ws_send(&posted(&after, &town(), &[]));
    until(&mut s, |e| match e {
        Event::Message(m) if m.text == "after" => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(m.upgrades().len(), 1);
}

#[tokio::test]
async fn a_refused_socket_is_tried_again_with_a_wait_until_it_works() {
    let m = Mock::http().await;
    script(&m);
    m.ws_refuse(Some(503));
    let b = signed_in(&m);
    let mut s = b.events(&account()).await.unwrap();
    assert!(matches!(
        until(&mut s, |e| matches!(e, Event::Connection(_))
            .then(|| e.clone()))
        .await,
        Event::Connection(ConnectionState::Reconnecting)
    ));
    assert!(m.until(|m| m.upgrades().len() >= 3).await);
    m.ws_refuse(None);
    connected(&mut s).await;
    assert!(m.ws_connected());
}

#[tokio::test]
async fn a_rejected_token_ends_the_stream() {
    let m = Mock::http().await;
    script(&m);
    m.ws_refuse(Some(401));
    let b = signed_in(&m);
    let mut s = b.events(&account()).await.unwrap();
    loop {
        match next(&mut s).await {
            None => break,
            Some(Event::Connection(ConnectionState::Connected)) => panic!("connected"),
            Some(_) => {}
        }
    }
    assert_eq!(
        m.upgrades().len(),
        1,
        "no retry with a token that is refused"
    );
}

#[tokio::test]
async fn the_stream_is_connected_only_after_the_hello() {
    let m = Mock::http().await;
    script(&m);
    m.ws_silent(true);
    let b = signed_in(&m);
    let mut s = b.events(&account()).await.unwrap();
    assert!(m.until(Mock::ws_connected).await);
    let waited = tokio::time::timeout(Duration::from_millis(300), async {
        while let Some(e) = s.next().await {
            if matches!(e, Event::Connection(ConnectionState::Connected)) {
                return;
            }
        }
    })
    .await;
    assert!(waited.is_err(), "no Connected without a hello");
    m.ws_send(r#"{"event":"hello","data":{},"seq":0}"#);
    connected(&mut s).await;
}

#[tokio::test]
async fn garbage_frames_are_skipped() {
    let m = Mock::http().await;
    script(&m);
    let (_b, mut s) = started(&m).await;
    for junk in [
        "not json",
        "{}",
        r#"{"event":"posted","data":{"post":"{broken"}}"#,
        r#"{"event":"posted","data":{"post":{"id":""}}}"#,
        r#"{"event":"typing","data":{}}"#,
        "[1,2]",
    ] {
        m.ws_send(junk);
    }
    m.ws_send(&posted(
        &post_json("p6", &town(), &bob(), "fine", 2700),
        &town(),
        &[],
    ));
    let msg = until(&mut s, |e| match e {
        Event::Message(m) => Some(m.clone()),
        _ => None,
    })
    .await;
    assert_eq!(msg.text, "fine");
}

#[tokio::test]
async fn the_socket_goes_through_the_proxy_when_one_is_set() {
    let m = Mock::http().await;
    script(&m);
    let proxy = MockProxy::start(
        ProxyBehaviour::Tunnel,
        std::net::SocketAddr::from(([127, 0, 0, 1], m.port)),
    );
    let secrets = std::sync::Arc::new(MemoryStore::default());
    secrets.set(&stored(&m.url(), TOKEN)).unwrap();
    let mut options = std::collections::BTreeMap::new();
    options.insert(OPT_PROXY.to_string(), proxy.url());
    let mut e = env(&secrets, None, roots_of(&m));
    e.net = NetConf::from_options(&options);
    let b = TeamserverBackend::build("p", e, Some(&m.url()), LAX).unwrap();
    let mut s = b.events(&account()).await.unwrap();
    connected(&mut s).await;
    assert_eq!(proxy.connects(), vec![format!("127.0.0.1:{}", m.port)]);
}

#[tokio::test]
async fn the_socket_needs_a_proxy_when_the_policy_says_so() {
    let m = Mock::http().await;
    script(&m);
    let secrets = std::sync::Arc::new(MemoryStore::default());
    secrets.set(&stored(&m.url(), TOKEN)).unwrap();
    let mut options = std::collections::BTreeMap::new();
    options.insert(
        whinchat_tls::netconf::OPT_REQUIRE_PROXY.to_string(),
        "true".to_string(),
    );
    let mut e = env(&secrets, None, Vec::new());
    e.net = NetConf::from_options(&options);
    let b = TeamserverBackend::build("p", e, Some(&m.url()), LAX).unwrap();
    // The event stream itself starts; its connections never go out.
    let mut s = b.events(&account()).await.unwrap();
    let _ = tokio::time::timeout(Duration::from_millis(200), s.next()).await;
    assert_eq!(m.accepted(), 0);
    assert!(m.upgrades().is_empty());
    let err = crate::ws::connect(&b.inner, &b.inner.session().await.unwrap())
        .await
        .err()
        .unwrap();
    assert_eq!(err.kind(), ErrorKind::InsecureConnection);
}
