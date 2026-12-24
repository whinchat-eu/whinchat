// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The backend against a scripted local server (see `mock`): the REST side.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use futures::StreamExt;
use whinchat_protocol::{
    AccountId, AccountKind, AttachmentId, AttachmentSource, AttachmentUpload, Backend,
    BackendFactory, ConversationId, ConversationKind, ErrorKind, MessageId, MuteSetting,
    OutgoingMessage, Presence, PrivacySettings, ReactionAction, SecurityPolicy, SignInMethod,
};
use whinchat_tls::netconf::NetConf;
use whinchat_tls::test_server::Offer;

use crate::backend::{TeamserverBackend, TeamserverFactory};
use crate::client::{Env, Timing, lock};
use crate::mock::{Mock, resp};
use crate::secret::{MemoryStore, Secret, SecretStore, Stored};
use crate::server::Server;

pub const LAX: SecurityPolicy = SecurityPolicy {
    allow_unprotected: true,
    require_quantum_safe: false,
};
pub const TOKEN: &str = "SESSION-TOKEN-never-in-logs-123";

/// An id as the server makes them: 26 characters of a-z and 0-9.
pub fn id(tag: &str) -> String {
    assert!(
        tag.len() <= 26
            && tag
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    );
    format!("{tag:x<26}")
}

pub fn fast() -> Timing {
    Timing {
        backoff_min: Duration::from_millis(10),
        backoff_max: Duration::from_millis(40),
        rate_unit: Duration::from_millis(10),
        rate_wait_max: Duration::from_secs(1),
        rate_retries: 3,
        ws_idle: Duration::from_secs(10),
        probe_retry: Duration::from_secs(300),
        send_window: Duration::from_secs(1),
    }
}

pub struct TmpDir(pub PathBuf);

impl TmpDir {
    pub fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "whinchat-teamserver-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn env(secrets: &Arc<MemoryStore>, dir: Option<&TmpDir>, roots: Vec<Vec<u8>>) -> Env {
    Env {
        secrets: secrets.clone(),
        state_dir: dir.map(|d| d.0.clone()),
        extra_roots: roots,
        direct: true,
        net: NetConf::default(),
        timing: fast(),
    }
}

pub fn me() -> String {
    id("me")
}
pub fn bob() -> String {
    id("bob")
}
pub fn team() -> String {
    id("team")
}
pub fn town() -> String {
    id("town")
}
pub fn dm() -> String {
    id("dm")
}

pub fn stored(server: &str, token: &str) -> String {
    serde_json::to_string(&Stored {
        server: Server::parse(server, LAX).unwrap().as_str().to_string(),
        user_id: me(),
        username: "me".into(),
        display_name: "Me Myself".into(),
        token: Secret::new(token),
        personal_token: false,
    })
    .unwrap()
}

pub fn roots_of(mock: &Mock) -> Vec<Vec<u8>> {
    if mock.root_der.is_empty() {
        Vec::new()
    } else {
        vec![mock.root_der.clone()]
    }
}

pub fn signed_in(mock: &Mock) -> TeamserverBackend {
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&mock.url(), TOKEN)).unwrap();
    TeamserverBackend::build(
        "p",
        env(&secrets, None, roots_of(mock)),
        Some(&mock.url()),
        LAX,
    )
    .unwrap()
}

pub fn account() -> AccountId {
    AccountId(me())
}

pub fn user_json(id: &str, name: &str) -> String {
    format!(r#"{{"id":"{id}","username":"{name}","first_name":"","last_name":"","nickname":""}}"#)
}

/// The routes of an account with one team, a public channel and a direct channel to bob. The
/// public channel has 5 posts of which 3 are read; the direct one has none unread.
pub fn script(m: &Mock) {
    m.on(
        "GET",
        "/users/me/teams",
        vec![resp(
            200,
            &format!(
                r#"[{{"id":"{}","display_name":"Demo Team","name":"demo","delete_at":0}}]"#,
                team()
            ),
        )],
    );
    m.on(
        "GET",
        "/users/me/channels",
        vec![resp(
            200,
            &format!(
                r#"[{{"id":"{t}","team_id":"{tm}","type":"O","display_name":"Town Square","name":"town-square","total_msg_count":5,"last_post_at":1000}},
                    {{"id":"{d}","team_id":"","type":"D","display_name":"","name":"{a}__{b}","total_msg_count":3,"last_post_at":2000}}]"#,
                t = town(),
                tm = team(),
                d = dm(),
                a = bob(),
                b = me()
            ),
        )],
    );
    m.on(
        "GET",
        &format!("/users/me/teams/{}/channels/members", team()),
        vec![resp(
            200,
            &format!(
                r#"[{{"channel_id":"{t}","user_id":"{u}","msg_count":3,"notify_props":{{"mark_unread":"all"}}}},
                    {{"channel_id":"{d}","user_id":"{u}","msg_count":3,"notify_props":{{"mark_unread":"mention"}}}}]"#,
                t = town(),
                d = dm(),
                u = me()
            ),
        )],
    );
    m.on(
        "POST",
        "/users/ids",
        vec![resp(
            200,
            &format!("[{},{}]", user_json(&bob(), "bob"), user_json(&me(), "me")),
        )],
    );
}

pub fn post_json(post: &str, channel: &str, user: &str, text: &str, at: i64) -> String {
    format!(
        r#"{{"id":"{}","channel_id":"{channel}","user_id":"{user}","message":"{text}","create_at":{at},"update_at":{at},"edit_at":0,"delete_at":0,"root_id":"","type":"","props":{{}},"file_ids":[],"metadata":{{}}}}"#,
        id(post)
    )
}

pub fn post_list(posts: &[String], ids: &[&str]) -> String {
    let order: Vec<String> = ids.iter().map(|i| format!("\"{}\"", id(i))).collect();
    let map: Vec<String> = posts
        .iter()
        .map(|p| {
            let v: serde_json::Value = serde_json::from_str(p).unwrap();
            format!("\"{}\":{p}", v["id"].as_str().unwrap())
        })
        .collect();
    format!(
        r#"{{"order":[{}],"posts":{{{}}}}}"#,
        order.join(","),
        map.join(",")
    )
}

#[tokio::test]
async fn the_channel_list_comes_in_pages_and_the_title_search_finds_all() {
    let m = Mock::http().await;
    script(&m);
    let b = signed_in(&m);
    assert!(b.capabilities().conversation_paging && b.capabilities().conversation_search);
    let p = b.conversations_page(&account(), None, 1).await.unwrap();
    assert_eq!(p.conversations[0].id, ConversationId(dm()), "newest first");
    let next = p.next.expect("a second page");
    let teams = m.requests_to("/users/me/teams").len();
    let p = b
        .conversations_page(&account(), Some(&next), 1)
        .await
        .unwrap();
    assert_eq!(p.conversations[0].title, "Town Square");
    assert_eq!(p.next, None);
    // The second page came from the list of the first: no further request.
    assert_eq!(m.requests_to("/users/me/teams").len(), teams);
    for bad in ["x", "-1", "1x"] {
        let e = b
            .conversations_page(&account(), Some(bad), 1)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{bad}");
    }
    let found = b
        .search_conversations(&account(), "town", 10)
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "Town Square");
    // After a sign-out the kept list is gone.
    b.sign_out(&account()).await.ok();
    assert!(
        b.conversations_page(&account(), Some(&next), 1)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn conversations_come_with_kind_title_unread_and_mute() {
    let m = Mock::http().await;
    script(&m);
    let b = signed_in(&m);
    let list = b.conversations(&account(), 50).await.unwrap();
    assert_eq!(list.len(), 2);
    // Newest first: the direct channel (2000) before the public one (1000).
    assert_eq!(list[0].id, ConversationId(dm()));
    assert_eq!(list[0].kind, ConversationKind::Direct);
    assert_eq!(list[0].title, "bob");
    assert_eq!(list[0].unread, 0);
    assert!(list[0].muted);
    assert_eq!(list[1].title, "Town Square");
    assert_eq!(list[1].unread, 2);
    assert!(!list[1].muted);
    // Every request carried the token in the header and nowhere else, and named the program
    // without its version.
    for r in m.requests() {
        assert_eq!(r.header("authorization"), Some(&*format!("Bearer {TOKEN}")));
        assert!(!r.query.contains(TOKEN) && !r.path.contains(TOKEN));
        assert_eq!(r.header("user-agent"), Some("Whinchat"));
    }
}

#[tokio::test]
async fn messages_are_oldest_first_with_names_and_threads() {
    let m = Mock::http().await;
    script(&m);
    let mut reply = post_json("p2", &town(), &bob(), "answer", 20);
    reply = reply.replace(r#""root_id":"""#, &format!(r#""root_id":"{}""#, id("p1")));
    let list = post_list(
        &[post_json("p1", &town(), &me(), "first", 10), reply],
        &["p2", "p1"],
    );
    m.on(
        "GET",
        &format!("/channels/{}/posts", town()),
        vec![resp(200, &list)],
    );
    let b = signed_in(&m);
    let msgs = b
        .messages(&account(), &ConversationId(town()), 10)
        .await
        .unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].text, "first");
    assert!(msgs[0].from_me);
    assert_eq!(msgs[1].sender.name, "bob");
    assert_eq!(msgs[1].thread_root, Some(MessageId(id("p1"))));
}

/// `page` and `per_page` of a request.
fn paging(req: &crate::mock::Req) -> (usize, usize) {
    let get = |k: &str| {
        req.query
            .split('&')
            .find_map(|p| p.strip_prefix(k)?.strip_prefix('='))
            .and_then(|v| v.parse().ok())
            .unwrap()
    };
    (get("page"), get("per_page"))
}

#[tokio::test]
async fn long_history_of_the_longest_posts_comes_in_pages_that_fit() {
    let m = Mock::http().await;
    script(&m);
    // 300 posts with the longest text, every character escaped by the server (6 bytes): a
    // page of 200 is larger than the largest answer read. The server counts the offset as
    // page times page size.
    let text = "\\u003c".repeat(16_383);
    m.on_fn("GET", &format!("/channels/{}/posts", town()), move |req| {
        let (page, per) = paging(req);
        let n: Vec<usize> = (page * per..((page + 1) * per).min(300))
            .map(|i| 300 - i)
            .collect();
        let tags: Vec<String> = n.iter().map(|n| format!("p{n}")).collect();
        let posts: Vec<String> = n
            .iter()
            .zip(&tags)
            .map(|(n, t)| post_json(t, &town(), &bob(), &text, *n as i64))
            .collect();
        let ids: Vec<&str> = tags.iter().map(String::as_str).collect();
        resp(200, &post_list(&posts, &ids))
    });
    let b = signed_in(&m);
    let msgs = b
        .messages(&account(), &ConversationId(town()), 250)
        .await
        .unwrap();
    assert_eq!(msgs.len(), 250);
    assert_eq!(msgs[0].id, MessageId(id("p51")));
    assert_eq!(msgs[249].id, MessageId(id("p300")));
    let pages: Vec<usize> = m
        .requests_to(&format!("/channels/{}/posts", town()))
        .iter()
        .map(|r| paging(r).1)
        .collect();
    assert!(pages.iter().all(|p| *p == 50), "{pages:?}");
}

#[tokio::test]
async fn a_history_page_without_its_posts_ends_the_paging() {
    let m = Mock::http().await;
    script(&m);
    // The order names posts the page does not hold.
    m.on_fn("GET", &format!("/channels/{}/posts", town()), |req| {
        let (_, per) = paging(req);
        let order: Vec<String> = (0..per)
            .map(|i| format!("\"{}\"", id(&format!("x{i}"))))
            .collect();
        resp(
            200,
            &format!(r#"{{"order":[{}],"posts":{{}}}}"#, order.join(",")),
        )
    });
    let b = signed_in(&m);
    let msgs = tokio::time::timeout(
        Duration::from_secs(5),
        b.messages(&account(), &ConversationId(town()), 250),
    )
    .await
    .expect("the call ends")
    .unwrap();
    assert!(msgs.is_empty());
    assert_eq!(
        m.requests_to(&format!("/channels/{}/posts", town())).len(),
        1
    );
}

#[tokio::test]
async fn a_send_carries_one_pending_id_and_a_retry_repeats_it() {
    let m = Mock::http().await;
    script(&m);
    let count = Arc::new(AtomicU32::new(0));
    let c = count.clone();
    // The first answer is lost (the connection ends without one), the second works.
    m.on_fn("POST", "/posts", move |req| {
        if c.fetch_add(1, Ordering::SeqCst) == 0 {
            // An answer that is not a valid HTTP answer ends in a network error.
            return resp(200, "").header("content-length", "5");
        }
        let v = req.json();
        resp(
            200,
            &post_json("pnew", v["channel_id"].as_str().unwrap(), &me(), "hello", 5),
        )
    });
    let b = signed_in(&m);
    b.send_message(&account(), &ConversationId(town()), "hello")
        .await
        .unwrap();
    let posts = m.requests_to("/posts");
    assert_eq!(posts.len(), 2, "one retry");
    let ids: Vec<String> = posts
        .iter()
        .map(|r| r.json()["pending_post_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids[0], ids[1], "the same pending_post_id");
    assert!(ids[0].starts_with(&me()));
    assert_eq!(posts[0].json()["message"], "hello");
}

#[tokio::test]
async fn a_send_is_not_repeated_once_the_server_may_have_forgotten_its_pending_id() {
    let m = Mock::http().await;
    script(&m);
    // The answer is lost late: after the window (1 s in the tests) in which the server still
    // knows the pending id, a repeat would make a second post.
    m.on_fn("POST", "/posts", |_| {
        std::thread::sleep(Duration::from_millis(1200));
        resp(200, "").header("content-length", "5")
    });
    let b = signed_in(&m);
    let e = b
        .send_message(&account(), &ConversationId(town()), "hello")
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Network);
    assert_eq!(m.requests_to("/posts").len(), 1, "no repeat");
}

#[tokio::test]
async fn a_thread_reply_names_the_root_and_a_quote_is_refused() {
    let m = Mock::http().await;
    script(&m);
    m.on_fn("POST", "/posts", |_| {
        resp(200, &post_json("pnew", &town(), &me(), "x", 5))
    });
    let b = signed_in(&m);
    let msg = OutgoingMessage {
        text: "in the thread".into(),
        ..OutgoingMessage::default()
    };
    b.send_in_thread(
        &account(),
        &ConversationId(town()),
        &MessageId(id("p1")),
        &msg,
    )
    .await
    .unwrap();
    assert_eq!(m.requests_to("/posts")[0].json()["root_id"], id("p1"));
    let quote = OutgoingMessage {
        text: "q".into(),
        reply_to: Some(MessageId(id("p1"))),
        ..OutgoingMessage::default()
    };
    let e = b
        .send_message_with(&account(), &ConversationId(town()), &quote)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    assert_eq!(m.requests_to("/posts").len(), 1, "nothing sent for a quote");
}

#[tokio::test]
async fn edit_delete_react_pin_read_mute_and_status_use_the_documented_calls() {
    let m = Mock::http().await;
    script(&m);
    for (method, path) in [
        ("PUT", format!("/posts/{}/patch", id("p1"))),
        ("DELETE", format!("/posts/{}", id("p1"))),
        ("POST", "/reactions".to_string()),
        (
            "DELETE",
            format!("/users/{}/posts/{}/reactions/+1", me(), id("p1")),
        ),
        ("POST", format!("/posts/{}/pin", id("p1"))),
        ("POST", format!("/posts/{}/unpin", id("p1"))),
        ("POST", "/channels/members/me/view".to_string()),
        (
            "PUT",
            format!("/channels/{}/members/{}/notify_props", town(), me()),
        ),
        ("PUT", "/users/me/status".to_string()),
    ] {
        m.on(method, &path, vec![resp(200, "{}")]);
    }
    let b = signed_in(&m);
    let (a, c, p) = (account(), ConversationId(town()), MessageId(id("p1")));
    let edit = OutgoingMessage {
        text: "new text".into(),
        ..OutgoingMessage::default()
    };
    b.edit_message_with(&a, &c, &p, &edit).await.unwrap();
    assert_eq!(
        m.requests_to(&format!("/posts/{}/patch", id("p1")))[0].json()["message"],
        "new text"
    );
    b.delete_message(&a, &c, &p).await.unwrap();
    b.react(&a, &c, &p, "👍", ReactionAction::Add)
        .await
        .unwrap();
    let r = m.requests_to("/reactions")[0].json();
    assert_eq!(r["emoji_name"], "+1");
    assert_eq!(r["post_id"], id("p1"));
    assert_eq!(r["user_id"], me());
    b.react(&a, &c, &p, "👍", ReactionAction::Remove)
        .await
        .unwrap();
    b.pin_message(&a, &c, &p).await.unwrap();
    b.unpin_message(&a, &c, &p).await.unwrap();
    b.mark_read(&a, &c).await.unwrap();
    assert_eq!(
        m.requests_to("/channels/members/me/view")[0].json()["channel_id"],
        town()
    );
    b.set_muted(&a, &c, MuteSetting::Forever).await.unwrap();
    b.set_muted(&a, &c, MuteSetting::Off).await.unwrap();
    let mutes = m.requests_to(&format!(
        "/channels/{}/members/{}/notify_props",
        town(),
        me()
    ));
    assert_eq!(mutes[0].json()["mark_unread"], "mention");
    assert_eq!(mutes[1].json()["mark_unread"], "all");
    b.set_presence(&a, Some(Presence::DoNotDisturb))
        .await
        .unwrap();
    assert_eq!(m.requests_to("/users/me/status")[0].json()["status"], "dnd");
    // Ids that are no ids never reach the network.
    let n = m.requests().len();
    let e = b
        .delete_message(&a, &c, &MessageId("../../x".into()))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
    assert_eq!(m.requests().len(), n);
}

#[tokio::test]
async fn a_429_is_waited_out_and_sent_again() {
    let m = Mock::http().await;
    m.on(
        "GET",
        "/users/me/teams",
        vec![
            resp(429, "{}").header("Retry-After", "1"),
            resp(429, "{}").header("X-Ratelimit-Reset", "1"),
            resp(200, "[]"),
        ],
    );
    m.on("GET", "/users/me/channels", vec![resp(200, "[]")]);
    m.on("GET", "/users/me/channel_members", vec![resp(200, "[]")]);
    let b = signed_in(&m);
    assert!(b.conversations(&account(), 5).await.unwrap().is_empty());
    assert_eq!(m.requests_to("/users/me/teams").len(), 3);
}

#[tokio::test]
async fn a_server_that_keeps_saying_429_ends_in_rate_limited_after_a_few_tries() {
    let m = Mock::http().await;
    m.on(
        "GET",
        "/users/me/teams",
        vec![resp(429, "{}").header("Retry-After", "1")],
    );
    let b = signed_in(&m);
    let e = b.conversations(&account(), 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::RateLimited);
    assert_eq!(m.requests_to("/users/me/teams").len(), 4, "1 + 3 retries");
}

#[tokio::test]
async fn a_wait_longer_than_the_limit_fails_at_once_and_a_spent_budget_is_respected() {
    let m = Mock::http().await;
    m.on(
        "GET",
        "/users/me/teams",
        vec![resp(429, "{}").header("Retry-After", "3600")],
    );
    let b = signed_in(&m);
    let e = b.conversations(&account(), 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::RateLimited);
    assert_eq!(m.requests_to("/users/me/teams").len(), 1);

    // Remaining 0 with a long reset: the next request is not sent, it fails as limited.
    let m = Mock::http().await;
    m.on(
        "GET",
        "/users/me/teams",
        vec![
            resp(200, "[]")
                .header("X-Ratelimit-Remaining", "0")
                .header("X-Ratelimit-Reset", "3600"),
        ],
    );
    m.on("GET", "/users/me/channel_members", vec![resp(200, "[]")]);
    m.on("GET", "/users/me/channels", vec![resp(200, "[]")]);
    let b = signed_in(&m);
    let e = b.conversations(&account(), 5).await;
    // The first call reads teams (budget now spent) and fails on its next request.
    assert_eq!(e.unwrap_err().kind(), ErrorKind::RateLimited);
    let n = m.requests().len();
    let e = b.conversations(&account(), 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::RateLimited);
    assert_eq!(
        m.requests().len(),
        n,
        "nothing sent while the budget is spent"
    );
}

#[tokio::test]
async fn password_sign_in_keeps_the_session_token_out_of_everything_but_the_store() {
    let m = Mock::http().await;
    m.on_fn("POST", "/users/login", |req| {
        let v = req.json();
        assert_eq!(v["login_id"], "alice");
        assert_eq!(v["password"], "pw-123");
        assert!(v.get("token").is_none());
        resp(200, &user_json(&me(), "alice")).header("Token", TOKEN)
    });
    let secrets = Arc::new(MemoryStore::default());
    let dir = TmpDir::new();
    let b = TeamserverBackend::build(
        "p",
        env(&secrets, Some(&dir), Vec::new()),
        Some(&m.url()),
        LAX,
    )
    .unwrap();
    assert!(b.accounts().await.unwrap().is_empty());
    let acct = b
        .sign_in_with_password("alice", "pw-123", AccountKind::Personal)
        .await
        .unwrap();
    assert_eq!(acct.id, account());
    assert_eq!(acct.display_name, "alice");
    // The token is in the store; the profile file holds the address only.
    assert!(secrets.get().unwrap().unwrap().contains(TOKEN));
    let file = std::fs::read_to_string(crate::profile::path(&dir.0, "p")).unwrap();
    assert!(!file.contains(TOKEN) && !file.contains("pw-123"));
    // Nothing the person can see or log names the token.
    assert!(!format!("{b:?}").contains(TOKEN));
    assert!(!format!("{:?}", lock(&b.inner.state).session).contains(TOKEN));
    // A later request uses it; a restart finds the sign-in again.
    m.on("GET", "/users/me/teams", vec![resp(200, "[]")]);
    m.on("GET", "/users/me/channels", vec![resp(200, "[]")]);
    m.on("GET", "/users/me/channel_members", vec![resp(200, "[]")]);
    b.conversations(&acct.id, 5).await.unwrap();
    let again =
        TeamserverBackend::build("p", env(&secrets, Some(&dir), Vec::new()), None, LAX).unwrap();
    assert_eq!(again.accounts().await.unwrap().len(), 1);
    // Sign-out ends the session, forgets the token and removes the profile.
    m.on("POST", "/users/logout", vec![resp(200, "{}")]);
    b.sign_out(&acct.id).await.unwrap();
    assert_eq!(m.requests_to("/users/logout").len(), 1);
    assert!(secrets.get().unwrap().is_none());
    assert!(!crate::profile::path(&dir.0, "p").exists());
    assert!(b.accounts().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_user_id_that_is_no_id_is_not_taken_into_the_session() {
    let m = Mock::http().await;
    m.on(
        "POST",
        "/users/login",
        vec![resp(200, &user_json("../../x", "alice")).header("Token", TOKEN)],
    );
    let secrets = Arc::new(MemoryStore::default());
    let b = TeamserverBackend::build("p", env(&secrets, None, Vec::new()), Some(&m.url()), LAX)
        .unwrap();
    let e = b
        .sign_in_with_password("alice", "pw-123", AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Service);
    assert!(secrets.get().unwrap().is_none());
    assert!(b.accounts().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_redirect_is_never_followed_so_the_token_stays_with_the_server() {
    let elsewhere = Mock::http().await;
    elsewhere.on("GET", "/users/me/teams", vec![resp(200, "[]")]);
    let m = Mock::http().await;
    m.on(
        "GET",
        "/users/me/teams",
        vec![resp(302, "").header(
            "Location",
            &format!("{}/api/v4/users/me/teams", elsewhere.url()),
        )],
    );
    let b = signed_in(&m);
    let e = b.conversations(&account(), 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Service);
    assert!(elsewhere.requests().is_empty());
    assert_eq!(m.requests_to("/users/me/teams").len(), 1);
}

#[tokio::test]
async fn a_wrong_password_is_refused_without_echoing_it() {
    let m = Mock::http().await;
    m.on(
        "POST",
        "/users/login",
        vec![resp(
            401,
            r#"{"id":"api.user.login.invalid_credentials_email_username","message":"Enter a valid email or username and/or password."}"#,
        )],
    );
    let secrets = Arc::new(MemoryStore::default());
    let b = TeamserverBackend::build("p", env(&secrets, None, Vec::new()), Some(&m.url()), LAX)
        .unwrap();
    let e = b
        .sign_in_with_password("alice", "super-secret-pw", AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    assert!(!e.to_string().contains("super-secret-pw"));
    assert!(secrets.get().unwrap().is_none());
    assert!(b.accounts().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_second_factor_is_asked_for_only_when_the_server_wants_it() {
    let m = Mock::http().await;
    m.on_fn("POST", "/users/login", |req| {
        let v = req.json();
        match v.get("token").and_then(|t| t.as_str()) {
            None => resp(
                401,
                r#"{"id":"mfa.validate_token.authenticate.app_error","message":"x"}"#,
            ),
            Some("123456") => {
                assert_eq!(v["password"], "pw words");
                resp(200, &user_json(&me(), "alice")).header("Token", TOKEN)
            }
            Some(_) => resp(
                401,
                r#"{"id":"mfa.validate_token.authenticate.app_error","message":"x"}"#,
            ),
        }
    });
    let secrets = Arc::new(MemoryStore::default());
    let b = TeamserverBackend::build("p", env(&secrets, None, Vec::new()), Some(&m.url()), LAX)
        .unwrap();
    // No code in the field: the person is told what to type.
    let e = b
        .sign_in_with_password("alice", "pw words", AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // A wrong code is a refusal.
    let e = b
        .sign_in_with_password("alice", "pw words 000000", AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    // The right one signs in.
    b.sign_in_with_password("alice", "pw words 123456", AccountKind::Personal)
        .await
        .unwrap();
    assert_eq!(b.accounts().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_personal_access_token_is_checked_kept_and_not_revoked_at_sign_out() {
    let m = Mock::http().await;
    m.on_fn("GET", "/users/me", |req| {
        if req.header("authorization") == Some("Bearer PAT-abc") {
            resp(200, &user_json(&me(), "alice"))
        } else {
            resp(401, r#"{"id":"api.context.session_expired.app_error"}"#)
        }
    });
    let secrets = Arc::new(MemoryStore::default());
    let b = TeamserverBackend::build("p", env(&secrets, None, Vec::new()), Some(&m.url()), LAX)
        .unwrap();
    let e = b
        .sign_in_with_password("[token]", "wrong", AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    let acct = b
        .sign_in_with_password("[token]", "PAT-abc", AccountKind::Personal)
        .await
        .unwrap();
    assert!(secrets.get().unwrap().unwrap().contains("PAT-abc"));
    b.sign_out(&acct.id).await.unwrap();
    assert!(
        m.requests_to("/users/logout").is_empty(),
        "the token is the person's to revoke"
    );
    assert!(secrets.get().unwrap().is_none());
}

#[tokio::test]
async fn an_expired_session_says_so() {
    let m = Mock::http().await;
    m.on(
        "GET",
        "/users/me/teams",
        vec![resp(
            401,
            r#"{"id":"api.context.session_expired.app_error"}"#,
        )],
    );
    let b = signed_in(&m);
    let e = b.conversations(&account(), 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::SessionExpired);
    assert!(!e.to_string().contains(TOKEN));
}

#[tokio::test]
async fn a_server_that_is_not_https_needs_the_policy_and_nothing_is_sent_before() {
    let m = Mock::http().await;
    script(&m);
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&m.url(), TOKEN)).unwrap();
    let strict = SecurityPolicy::default();
    let e = TeamserverBackend::build("p", env(&secrets, None, Vec::new()), Some(&m.url()), strict)
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
    // A policy that is tightened later stops the requests of an existing instance.
    let b = signed_in(&m);
    b.set_security_policy(&account(), &strict).await.unwrap();
    let e = b.conversations(&account(), 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
    assert!(m.requests().is_empty());
    assert_eq!(m.accepted(), 0);
}

#[tokio::test]
async fn require_proxy_without_a_proxy_refuses_every_connection() {
    let m = Mock::http().await;
    script(&m);
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&m.url(), TOKEN)).unwrap();
    let mut options = std::collections::BTreeMap::new();
    options.insert(
        whinchat_tls::netconf::OPT_REQUIRE_PROXY.to_string(),
        "true".to_string(),
    );
    let mut e = env(&secrets, None, Vec::new());
    e.net = NetConf::from_options(&options);
    let b = TeamserverBackend::build("p", e, Some(&m.url()), LAX).unwrap();
    let err = b.conversations(&account(), 5).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InsecureConnection);
    assert_eq!(m.accepted(), 0, "no connection was made");
}

#[tokio::test]
async fn https_works_with_the_test_root_and_a_server_without_it_is_refused() {
    let m = Mock::https().await;
    script(&m);
    let b = signed_in(&m);
    assert_eq!(b.conversations(&account(), 5).await.unwrap().len(), 2);
    // Without the root the certificate is not trusted: there is no switch to ignore that.
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&m.url(), TOKEN)).unwrap();
    let b = TeamserverBackend::build("p", env(&secrets, None, Vec::new()), Some(&m.url()), LAX)
        .unwrap();
    let e = b.conversations(&account(), 5).await.unwrap_err();
    assert!(!e.to_string().is_empty());
    assert!(
        m.requests().len() == 4,
        "only the first, trusted run got through"
    );
}

#[tokio::test]
async fn require_quantum_safe_refuses_a_server_without_the_key_exchange() {
    let strict = SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: true,
    };
    let m = Mock::https_offering(Offer::Everything).await;
    script(&m);
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&m.url(), TOKEN)).unwrap();
    let b = TeamserverBackend::build(
        "p",
        env(&secrets, None, vec![m.root_der.clone()]),
        Some(&m.url()),
        strict,
    )
    .unwrap();
    assert!(b.conversations(&account(), 5).await.is_ok());

    let m = Mock::https_offering(Offer::ClassicalOnly).await;
    script(&m);
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&m.url(), TOKEN)).unwrap();
    let b = TeamserverBackend::build(
        "p",
        env(&secrets, None, vec![m.root_der.clone()]),
        Some(&m.url()),
        strict,
    )
    .unwrap();
    let e = b.conversations(&account(), 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
    assert!(m.requests().is_empty(), "no request was written");
}

#[tokio::test]
async fn the_data_sheet_names_the_server_and_security_says_what_it_knows() {
    let m = Mock::http().await;
    script(&m);
    let b = signed_in(&m);
    let sheet = b.data_sheet();
    assert_eq!(sheet.backend, "teamserver");
    assert!(!sheet.flows.is_empty());
    for f in &sheet.flows {
        assert_eq!(f.hosts, vec!["127.0.0.1".to_string()], "{}", f.feature);
        assert!(!f.third_party);
    }
    let info = b.security(&account(), None).await.unwrap();
    assert!(!info.transport.secure);
    assert!(!info.end_to_end.enabled);
    let caps = b.capabilities();
    assert!(caps.threads && caps.pins && caps.spaces && caps.mute_chats && caps.reactions);
    assert!(!caps.polls && !caps.sso_sign_in && !caps.replies);
}

#[tokio::test]
async fn a_switched_off_feature_is_refused_before_any_request() {
    let m = Mock::http().await;
    script(&m);
    let b = signed_in(&m);
    let privacy = PrivacySettings {
        disabled_features: ["reactions".to_string(), "edit".to_string()].into(),
        ..PrivacySettings::default()
    };
    b.set_privacy(&account(), &privacy).await.unwrap();
    let (a, c, p) = (account(), ConversationId(town()), MessageId(id("p1")));
    let e = b
        .react(&a, &c, &p, "👍", ReactionAction::Add)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    let e = b.edit_message(&a, &c, &p, "x", &[]).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    assert!(m.requests().is_empty());
    assert!(!b.capabilities().reactions);
}

/// The switch "read receipts" of the privacy settings: off, reading a channel (also taking
/// back "unread") tells the server nothing.
#[tokio::test]
async fn read_receipts_off_send_no_read_state() {
    let m = Mock::http().await;
    script(&m);
    let b = signed_in(&m);
    let privacy = PrivacySettings {
        read_receipts: false,
        ..PrivacySettings::default()
    };
    b.set_privacy(&account(), &privacy).await.unwrap();
    let (a, c) = (account(), ConversationId(town()));
    let before = m.requests().len();
    b.mark_read(&a, &c).await.unwrap();
    b.mark_unread(&a, &c, false).await.unwrap();
    assert_eq!(m.requests().len(), before, "{:?}", m.requests());
}

#[tokio::test]
async fn an_upload_answer_larger_than_any_answer_is_refused() {
    let m = Mock::http().await;
    script(&m);
    // A valid answer, padded past the largest answer body read.
    m.on(
        "POST",
        "/files",
        vec![resp(
            200,
            &format!(
                r#"{{"file_infos":[{{"id":"{}","name":"a.txt","size":5}}],"pad":"{}"}}"#,
                id("f1"),
                "x".repeat(17 << 20)
            ),
        )],
    );
    m.on(
        "POST",
        "/posts",
        vec![resp(200, &post_json("pnew", &town(), &me(), "", 5))],
    );
    let b = signed_in(&m);
    let up = AttachmentUpload {
        name: "a.txt".into(),
        mime: "text/plain".into(),
        size: 5,
        bytes_source: AttachmentSource::Inline(b"hello".to_vec()),
        voice: None,
    };
    let e = b
        .send_attachment(&account(), &ConversationId(town()), &up)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Service);
    assert!(m.requests_to("/posts").is_empty());
}

#[tokio::test]
async fn a_file_goes_up_raw_and_comes_down_checked() {
    let m = Mock::http().await;
    script(&m);
    m.on(
        "POST",
        "/files",
        vec![resp(
            200,
            &format!(
                r#"{{"file_infos":[{{"id":"{}","name":"a.txt","size":5}}],"client_ids":[]}}"#,
                id("f1")
            ),
        )],
    );
    m.on_fn("POST", "/posts", |req| {
        assert_eq!(req.json()["file_ids"][0], id("f1"));
        resp(200, &post_json("pnew", &town(), &me(), "", 5))
    });
    let b = signed_in(&m);
    let up = AttachmentUpload {
        name: "a.txt".into(),
        mime: "text/plain".into(),
        size: 5,
        bytes_source: AttachmentSource::Inline(b"hello".to_vec()),
        voice: None,
    };
    b.send_attachment(&account(), &ConversationId(town()), &up)
        .await
        .unwrap();
    let r = &m.requests_to("/files")[0];
    assert_eq!(r.body, b"hello");
    assert!(r.has_query(&format!("channel_id={}", town())));
    assert!(r.has_query("filename=a.txt"));
    // A file larger than it says is refused, and so is one over the limit.
    let lying = AttachmentUpload {
        size: 3,
        ..up.clone()
    };
    assert!(
        b.send_attachment(&account(), &ConversationId(town()), &lying)
            .await
            .is_err()
    );
    let huge = AttachmentUpload {
        size: crate::files::MAX_BYTES + 1,
        ..up
    };
    assert_eq!(
        b.send_attachment(&account(), &ConversationId(town()), &huge)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    // Download.
    m.on(
        "GET",
        &format!("/files/{}/info", id("f1")),
        vec![resp(
            200,
            &format!(
                r#"{{"id":"{}","name":"a.txt","size":5,"mime_type":"text/plain"}}"#,
                id("f1")
            ),
        )],
    );
    m.on(
        "GET",
        &format!("/files/{}", id("f1")),
        vec![
            resp(200, "")
                .bytes(b"hello")
                .header("Content-Type", "text/plain"),
        ],
    );
    let mut s = b
        .fetch_attachment(
            &account(),
            &ConversationId(town()),
            &AttachmentId(id("f1")),
            1000,
        )
        .await
        .unwrap();
    let mut got = Vec::new();
    while let Some(chunk) = s.next().await {
        got.extend(chunk.unwrap().data);
    }
    assert_eq!(got, b"hello");
    // Over the caller's limit: refused before the body is requested.
    let e = b
        .fetch_attachment(
            &account(),
            &ConversationId(town()),
            &AttachmentId(id("f1")),
            3,
        )
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
}

#[tokio::test]
async fn teams_are_spaces_and_a_public_channel_can_be_joined() {
    let m = Mock::http().await;
    script(&m);
    m.on(
        "GET",
        &format!("/teams/{}/channels", team()),
        vec![resp(
            200,
            &format!(
                r#"[{{"id":"{}","team_id":"{}","type":"O","display_name":"Off Topic","name":"off-topic","purpose":"chat"}}]"#,
                id("off"),
                team()
            ),
        )],
    );
    m.on(
        "POST",
        &format!("/channels/{}/members", id("off")),
        vec![resp(201, "{}")],
    );
    let b = signed_in(&m);
    let spaces = b.list_spaces(&account()).await.unwrap();
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0].name, "Demo Team");
    assert!(spaces[0].children.contains(&ConversationId(town())));
    let rooms = b
        .space_hierarchy(&account(), &ConversationId(team()), 10)
        .await
        .unwrap();
    assert_eq!(rooms.len(), 1);
    b.join_space_room(&account(), &ConversationId(id("off")), &[])
        .await
        .unwrap();
    assert_eq!(
        m.requests_to(&format!("/channels/{}/members", id("off")))[0].json()["user_id"],
        me()
    );
}

#[tokio::test]
async fn team_and_space_room_names_lose_hidden_characters() {
    let m = Mock::http().await;
    // Registered first, so these answers win over the ones of `script`.
    m.on(
        "GET",
        "/users/me/teams",
        vec![resp(
            200,
            &format!(
                r#"[{{"id":"{}","display_name":"De\u202emo Team","name":"demo","delete_at":0}}]"#,
                team()
            ),
        )],
    );
    m.on(
        "GET",
        &format!("/teams/{}/channels", team()),
        vec![resp(
            200,
            &format!(
                r#"[{{"id":"{}","team_id":"{}","type":"O","display_name":"Off\u202eTopic","name":"off-topic","purpose":"chat\nhere"}}]"#,
                id("off"),
                team()
            ),
        )],
    );
    script(&m);
    let b = signed_in(&m);
    let spaces = b.list_spaces(&account()).await.unwrap();
    assert_eq!(spaces[0].name, "Demo Team");
    let rooms = b
        .space_hierarchy(&account(), &ConversationId(team()), 10)
        .await
        .unwrap();
    assert_eq!(rooms[0].name, "OffTopic");
    assert_eq!(rooms[0].topic.as_deref(), Some("chathere"));
}

#[tokio::test]
async fn the_factory_reads_the_server_from_the_options_and_removes_a_profile() {
    let dir = TmpDir::new();
    let factory = TeamserverFactory {
        state_dir: Some(dir.0.clone()),
        secrets: |_| Arc::new(MemoryStore::default()),
    };
    assert_eq!(factory.id(), "teamserver");
    let mut options = std::collections::BTreeMap::new();
    options.insert(
        "server".to_string(),
        "https://chat.example.invalid/mm".to_string(),
    );
    let b = factory.create_with("one", &options).unwrap();
    assert_eq!(b.id(), "teamserver");
    // Without a server nothing can be done, and the error says why.
    let none = factory.create("two").unwrap();
    assert!(none.conversations(&AccountId("x".into()), 1).await.is_err());
    // Names that are no profile names are refused.
    assert!(factory.create("../x").is_err());
    assert_eq!(factory.profile_folder("one").unwrap(), dir.0.join("one"));
    factory.remove_profile("one").unwrap();
}

#[tokio::test]
async fn browser_sign_in_is_not_offered() {
    let m = Mock::http().await;
    let b = signed_in(&m);
    let e = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    assert!(!b.capabilities().sso_sign_in);
}

/// An MLS session of the interface (docs/mls.md) in a Mattermost direct channel: the wire messages
/// go out and come back unchanged, the other side reads them, and the longest one fits.
#[tokio::test]
async fn mls_wire_messages_travel_unchanged_and_decrypt() {
    use whinchat_mls::{Event, Identity, MAX_PLAINTEXT, Session};
    let (a_id, b_id) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let (mut a, mut b) = (Session::new(), Session::new());
    let invite = a.invite(&a_id).unwrap();
    b.receive(&invite, false);
    let accept = b.accept(&b_id).unwrap();
    a.receive(&accept, false);
    let hello = a.encrypt(&a_id, "hello over Mattermost").unwrap();
    let reply = b.encrypt(&b_id, "reply over Mattermost").unwrap();

    let m = Mock::http().await;
    script(&m);
    let post = |tag: &str, user: &str, text: &str, at: i64| {
        post_json(tag, &dm(), user, "PLACEHOLDER", at)
            .replace("\"PLACEHOLDER\"", &serde_json::to_string(text).unwrap())
    };
    m.on_fn("POST", "/posts", move |req| {
        let v = req.json();
        resp(200, &post("pnew", &me(), v["message"].as_str().unwrap(), 5))
    });
    let list = post_list(
        &[
            post("p1", &me(), &invite, 10),
            post("p2", &bob(), &accept, 20),
            post("p3", &me(), &hello, 30),
            post("p4", &bob(), &reply, 40),
        ],
        &["p4", "p3", "p2", "p1"],
    );
    m.on(
        "GET",
        &format!("/channels/{}/posts", dm()),
        vec![resp(200, &list)],
    );
    let backend = signed_in(&m);
    let c = ConversationId(dm());
    backend.send_message(&account(), &c, &hello).await.unwrap();
    assert_eq!(m.requests_to("/posts")[0].json()["message"], hello.as_str());
    let got = backend.messages(&account(), &c, 10).await.unwrap();
    let texts: Vec<&str> = got.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, [&invite, &accept, &hello, &reply]);
    let mut b2 = Session::load(&b.save()).unwrap();
    assert_eq!(
        b2.receive(&got[2].text, false)[0].1,
        Event::Text("hello over Mattermost".into())
    );
    assert_eq!(
        a.receive(&got[3].text, false)[0].1,
        Event::Text("reply over Mattermost".into())
    );
    // Mattermost keeps at most 16383 characters in a post.
    let big = a.encrypt(&a_id, &"x".repeat(MAX_PLAINTEXT)).unwrap();
    assert!(big.chars().count() <= 16_383, "{}", big.chars().count());
}
