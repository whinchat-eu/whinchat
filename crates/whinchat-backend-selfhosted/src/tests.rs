// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The backend against a scripted local server (see `mock`).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use futures::StreamExt;
use whinchat_protocol::{
    AccountId, AccountKind, Backend, BackendFactory, BoxStream, ConnectionState, ConversationId,
    ConversationKind, ErrorKind, Event, Presence, PrivacySettings, SecurityPolicy, SignInMethod,
};

use crate::backend::{TalkBackend, TalkFactory};
use crate::client::{Env, Timing, lock};
use crate::mock::{Mock, Resp, ocs, resp};
use crate::secret::{MemoryStore, Secret, SecretStore, Stored};
use crate::server::Server;
use whinchat_tls::test_server::Offer;

const LAX: SecurityPolicy = SecurityPolicy {
    allow_unprotected: true,
    require_quantum_safe: false,
};
const PASSWORD: &str = "APP-SECRET-xyz-123";

fn fast() -> Timing {
    Timing {
        login_poll: Duration::from_millis(10),
        login_ttl: Duration::from_secs(10),
        refresh: Duration::from_millis(100),
        backoff_min: Duration::from_millis(10),
        backoff_max: Duration::from_millis(40),
        long_poll_secs: 30,
        min_cycle: Duration::from_millis(20),
        probe_retry: Duration::from_secs(300),
        call_ring: Duration::from_millis(400),
        call_pull_fails: 3,
        call_wait: Duration::from_secs(5),
        call_retry: Duration::from_millis(150),
    }
}

struct TmpDir(PathBuf);

impl TmpDir {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "whinchat-talk-test-{}-{}",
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

fn env(secrets: &Arc<MemoryStore>, dir: Option<&TmpDir>, roots: Vec<Vec<u8>>) -> Env {
    Env {
        secrets: secrets.clone(),
        state_dir: dir.map(|d| d.0.clone()),
        extra_roots: roots,
        direct: true,
        timing: fast(),
    }
}

fn stored(server: &str, user: &str) -> String {
    serde_json::to_string(&Stored {
        server: Server::parse(server, LAX).unwrap().as_str().to_string(),
        user: user.into(),
        display_name: format!("Demo {user}"),
        work: false,
        app_password: Secret::new(PASSWORD),
    })
    .unwrap()
}

/// A backend with a stored sign-in of `alice` on `mock`.
fn signed_in(mock: &Mock) -> (TalkBackend, AccountId, Arc<MemoryStore>) {
    signed_in_with(mock, |_| {})
}

fn signed_in_with(
    mock: &Mock,
    tweak: impl FnOnce(&mut Timing),
) -> (TalkBackend, AccountId, Arc<MemoryStore>) {
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&mock.url(), "alice")).unwrap();
    let roots = if mock.https {
        vec![mock.root_der.clone()]
    } else {
        Vec::new()
    };
    let mut e = env(&secrets, None, roots);
    tweak(&mut e.timing);
    let b = TalkBackend::build("p1", e, Some(&mock.url()), LAX).unwrap();
    (b, AccountId("alice".into()), secrets)
}

fn b64(s: &str) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in s.as_bytes().chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

const ROOMS: &str = "/ocs/v2.php/apps/spreed/api/v4/room";
const CAPS: &str = "/ocs/v2.php/cloud/capabilities";
const CHAT: &str = "/ocs/v2.php/apps/spreed/api/v1/chat";

fn rooms_json() -> String {
    r#"[
      {"token":"old","type":2,"displayName":"Demo Old","unreadMessages":0,"lastActivity":100,"lastMessage":[]},
      {"token":"r1","type":1,"displayName":"Demo Bob","unreadMessages":2,"lastActivity":300,"notificationLevel":1,
       "lastMessage":{"id":20,"message":"see you","actorId":"bob","actorType":"users","actorDisplayName":"Demo Bob"}},
      {"token":"r2","type":3,"displayName":"Demo Public","unreadMessages":0,"lastActivity":200,"notificationLevel":3,"lastMessage":[]}
    ]"#
    .to_string()
}

fn msg_json(id: i64, actor: &str, text: &str) -> String {
    format!(
        r#"{{"id":{id},"token":"r1","actorType":"users","actorId":"{actor}","actorDisplayName":"Demo {actor}","timestamp":1700000000,"message":"{text}","messageParameters":[],"messageType":"comment"}}"#
    )
}

async fn wait_for(s: &mut BoxStream<'static, Event>, mut f: impl FnMut(&Event) -> bool) -> Event {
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

mod calendar;

// ---------------------------------------------------------------- sign-in

fn flow(mock: &Mock, poll: Vec<Resp>) {
    let u = mock.url();
    mock.on(
        "POST",
        "/index.php/login/v2",
        vec![resp(
            200,
            &format!(
                r#"{{"poll":{{"token":"POLL-TOKEN-1","endpoint":"{u}/index.php/login/v2/poll"}},"login":"{u}/index.php/login/v2/flow/abc"}}"#
            ),
        )],
    );
    mock.on("POST", "/index.php/login/v2/poll", poll);
}

fn grant() -> Resp {
    resp(
        200,
        &format!(r#"{{"server":"x","loginName":"alice","appPassword":"{PASSWORD}"}}"#),
    )
}

fn fresh(
    mock: &Mock,
    dir: &TmpDir,
    tweak: impl FnOnce(&mut Timing),
) -> (TalkBackend, Arc<MemoryStore>) {
    let secrets = Arc::new(MemoryStore::default());
    let mut e = env(&secrets, Some(dir), Vec::new());
    tweak(&mut e.timing);
    (
        TalkBackend::build("p1", e, Some(&mock.url()), LAX).unwrap(),
        secrets,
    )
}

#[tokio::test]
async fn login_flow_signs_in_and_stores_the_password_only_in_the_store() {
    let mock = Mock::http();
    flow(&mock, vec![resp(404, "{}"), resp(404, "{}"), grant()]);
    mock.on(
        "GET",
        "/ocs/v2.php/cloud/user",
        vec![ocs(r#"{"id":"alice","displayname":"Demo Alice"}"#)],
    );
    let dir = TmpDir::new();
    let (b, secrets) = fresh(&mock, &dir, |_| {});

    assert!(b.accounts().await.unwrap().is_empty());
    let prompt = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    assert_eq!(
        prompt.url,
        format!("{}/index.php/login/v2/flow/abc", mock.url())
    );
    assert!(!prompt.needs_response && prompt.user_code.is_none());
    assert_eq!(prompt.expires_in_secs, Some(10));

    let account = b.complete_sign_in(&prompt, None).await.unwrap();
    assert_eq!(
        (account.id.0.as_str(), account.display_name.as_str()),
        ("alice", "Demo Alice")
    );
    assert_eq!(mock.requests_to("/index.php/login/v2/poll").len(), 3);
    let poll = &mock.requests_to("/index.php/login/v2/poll")[0];
    assert_eq!(poll.body, "token=POLL-TOKEN-1");
    // The user lookup carried the new credentials.
    let who = &mock.requests_to("/ocs/v2.php/cloud/user")[0];
    assert_eq!(
        who.header("authorization"),
        Some(format!("Basic {}", b64(&format!("alice:{PASSWORD}"))).as_str())
    );
    assert_eq!(who.header("ocs-apirequest"), Some("true"));

    // The password is in the store; the profile file holds the address only.
    assert!(secrets.get().unwrap().unwrap().contains(PASSWORD));
    let file = std::fs::read_to_string(dir.0.join("p1").join("profile.json")).unwrap();
    assert_eq!(file, format!(r#"{{"server":"{}"}}"#, mock.url()));
    for entry in std::fs::read_dir(dir.0.join("p1")).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!text.contains(PASSWORD) && !text.contains("POLL-TOKEN"));
    }
    assert_eq!(b.accounts().await.unwrap()[0].id, account.id);
}

#[tokio::test]
async fn login_flow_expires() {
    let mock = Mock::http();
    flow(&mock, vec![resp(404, "{}")]);
    let dir = TmpDir::new();
    let (b, secrets) = fresh(&mock, &dir, |t| t.login_ttl = Duration::from_millis(150));
    let p = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    let e = b.complete_sign_in(&p, None).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::SignInExpired);
    assert!(secrets.get().unwrap().is_none());
    // A sign-in can be finished once only.
    assert_eq!(
        b.complete_sign_in(&p, None).await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

#[tokio::test]
async fn login_flow_declined() {
    let mock = Mock::http();
    let refusal =
        r#"{"ocs":{"meta":{"status":"failure","statuscode":403,"message":"no"},"data":[]}}"#;
    flow(&mock, vec![resp(404, "{}"), resp(403, refusal)]);
    let dir = TmpDir::new();
    let (b, secrets) = fresh(&mock, &dir, |_| {});
    let p = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Work)
        .await
        .unwrap();
    let e = b.complete_sign_in(&p, None).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::SignInDeclined);
    assert!(secrets.get().unwrap().is_none() && !dir.0.join("p1").join("profile.json").exists());
}

#[tokio::test]
async fn login_flow_does_not_follow_the_server_to_another_host() {
    for (login, endpoint) in [
        ("https://evil.example.invalid/flow", "{u}/poll"),
        ("{u}/flow", "http://evil.example.invalid/poll"),
        ("{u}/flow", "not a url"),
    ] {
        let mock = Mock::http();
        let u = mock.url();
        mock.on(
            "POST",
            "/index.php/login/v2",
            vec![resp(
                200,
                &format!(
                    r#"{{"poll":{{"token":"T","endpoint":"{}"}},"login":"{}"}}"#,
                    endpoint.replace("{u}", &u),
                    login.replace("{u}", &u)
                ),
            )],
        );
        let dir = TmpDir::new();
        let (b, _) = fresh(&mock, &dir, |_| {});
        let e = b
            .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Service, "{login} {endpoint}");
    }
}

#[tokio::test]
async fn sign_in_needs_a_server_and_the_browser_method() {
    let secrets = Arc::new(MemoryStore::default());
    let b = TalkBackend::build(
        "p1",
        env(&secrets, None, vec![]),
        None,
        SecurityPolicy::default(),
    )
    .unwrap();
    let e = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    let mock = Mock::http();
    let (b, _, _) = signed_in(&mock);
    let e = b
        .begin_sign_in(SignInMethod::DeviceCode, AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
}

#[tokio::test]
async fn sign_out_revokes_and_removes_everything() {
    let mock = Mock::http();
    mock.on("DELETE", "/ocs/v2.php/core/apppassword", vec![ocs("[]")]);
    let dir = TmpDir::new();
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&mock.url(), "alice")).unwrap();
    std::fs::create_dir_all(dir.0.join("p1")).unwrap();
    std::fs::write(dir.0.join("p1").join("profile.json"), "{}").unwrap();
    let b = TalkBackend::build(
        "p1",
        env(&secrets, Some(&dir), vec![]),
        Some(&mock.url()),
        LAX,
    )
    .unwrap();
    let me = AccountId("alice".into());
    b.sign_out(&me).await.unwrap();
    assert_eq!(mock.requests_to("/ocs/v2.php/core/apppassword").len(), 1);
    assert!(secrets.get().unwrap().is_none());
    assert!(!dir.0.join("p1").join("profile.json").exists());
    assert!(b.accounts().await.unwrap().is_empty());
    assert_eq!(
        b.conversations(&me, 5).await.unwrap_err().kind(),
        ErrorKind::NotSignedIn
    );
}

// ------------------------------------------------------------ operations

#[tokio::test]
async fn conversations_are_listed_newest_first_with_unread_counts() {
    let mock = Mock::http();
    mock.on("GET", ROOMS, vec![ocs(&rooms_json())]);
    let (b, me, _) = signed_in(&mock);
    let list = b.conversations(&me, 2).await.unwrap();
    assert_eq!(
        list.iter().map(|c| c.id.0.as_str()).collect::<Vec<_>>(),
        ["r1", "r2"]
    );
    assert_eq!(
        (list[0].kind, list[0].unread, list[0].muted),
        (ConversationKind::Direct, 2, false)
    );
    assert_eq!(list[0].preview.as_deref(), Some("see you"));
    assert_eq!(list[0].last_activity_ms, Some(300_000));
    assert_eq!(
        (list[1].kind, list[1].muted),
        (ConversationKind::Channel, true)
    );

    let r = &mock.requests_to(ROOMS)[0];
    assert_eq!(r.header("ocs-apirequest"), Some("true"));
    assert_eq!(r.header("accept"), Some("application/json"));
    // The program's name without its version (Nextcloud names the session after it).
    assert_eq!(r.header("user-agent"), Some("Whinchat"));
    assert_eq!(
        r.header("authorization"),
        Some(format!("Basic {}", b64(&format!("alice:{PASSWORD}"))).as_str())
    );
}

#[tokio::test]
async fn messages_come_oldest_first_without_bookkeeping() {
    let mock = Mock::http();
    let noise = r#"{"id":12,"actorType":"users","actorId":"bob","message":"","messageType":"system","systemMessage":"reaction","messageParameters":[]}"#;
    let body = format!(
        "[{},{noise},{}]",
        msg_json(13, "alice", "third"),
        msg_json(11, "bob", "first")
    );
    mock.on("GET", &format!("{CHAT}/r1"), vec![ocs(&body)]);
    mock.on("GET", &format!("{CHAT}/r2"), vec![resp(304, "")]);
    let (b, me, _) = signed_in(&mock);
    let m = b
        .messages(&me, &ConversationId("r1".into()), 50)
        .await
        .unwrap();
    assert_eq!(
        m.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        ["first", "third"]
    );
    assert_eq!((m[0].from_me, m[1].from_me), (false, true));
    assert_eq!(m[0].conversation.0, "r1");
    let q = &mock.requests_to(&format!("{CHAT}/r1"))[0];
    assert!(
        q.has_query("lookIntoFuture=0")
            && q.has_query("limit=50")
            && q.has_query("setReadMarker=0")
    );
    assert!(
        b.messages(&me, &ConversationId("r2".into()), 5)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn rich_text_and_files_are_readable() {
    let mock = Mock::http();
    let body = r#"[{"id":1,"actorType":"users","actorId":"bob","actorDisplayName":"Demo Bob","timestamp":5,
        "message":"Hi {mention-user1} {file}","messageType":"comment",
        "messageParameters":{"mention-user1":{"type":"user","id":"alice","name":"Demo Alice"},
                             "file":{"type":"file","name":"plan.pdf"}}}]"#;
    mock.on("GET", &format!("{CHAT}/r1"), vec![ocs(body)]);
    let (b, me, _) = signed_in(&mock);
    let m = b
        .messages(&me, &ConversationId("r1".into()), 5)
        .await
        .unwrap();
    assert_eq!(m[0].text, "Hi @Demo Alice plan.pdf");
    assert_eq!(m[0].attachments, ["plan.pdf"]);
}

#[tokio::test]
async fn sending_posts_the_text() {
    let mock = Mock::http();
    mock.on("POST", &format!("{CHAT}/r1"), vec![resp(201, "{}")]);
    let (b, me, _) = signed_in(&mock);
    let c = ConversationId("r1".into());
    b.send_message(&me, &c, "Hello there").await.unwrap();
    let r = &mock.requests_to(&format!("{CHAT}/r1"))[0];
    assert_eq!(r.method, "POST");
    assert_eq!(r.json()["message"], "Hello there");
    // Local checks: nothing goes out.
    for bad in ["", "  \n"] {
        assert_eq!(
            b.send_message(&me, &c, bad).await.unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    let long = "x".repeat(32_001);
    assert_eq!(
        b.send_message(&me, &c, &long).await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let evil = ConversationId("../../x".into());
    assert_eq!(
        b.send_message(&me, &evil, "hi").await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(mock.requests().len(), 1);
    // The server's own limit.
    mock.on("POST", &format!("{CHAT}/big"), vec![resp(413, "{}")]);
    let big = ConversationId("big".into());
    assert_eq!(
        b.send_message(&me, &big, "x").await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

#[tokio::test]
async fn mark_read_sends_the_marker_only_when_receipts_are_on() {
    let mock = Mock::http();
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![ocs(&format!("[{}]", msg_json(42, "bob", "x")))],
    );
    mock.on("POST", &format!("{CHAT}/r1/read"), vec![ocs("[]")]);
    let (b, me, _) = signed_in(&mock);
    let c = ConversationId("r1".into());
    b.mark_read(&me, &c).await.unwrap();
    let r = &mock.requests_to(&format!("{CHAT}/r1/read"))[0];
    assert_eq!(r.json()["lastReadMessage"], 42);

    let before = mock.requests().len();
    let off = PrivacySettings {
        read_receipts: false,
        ..PrivacySettings::default()
    };
    b.set_privacy(&me, &off).await.unwrap();
    b.mark_read(&me, &c).await.unwrap();
    assert_eq!(
        mock.requests().len(),
        before,
        "no request while receipts are off"
    );
    b.set_privacy(&me, &PrivacySettings::default())
        .await
        .unwrap();
    b.mark_read(&me, &c).await.unwrap();
    assert_eq!(mock.requests_to(&format!("{CHAT}/r1/read")).len(), 2);
}

#[tokio::test]
async fn presence_reads_and_sets_the_status() {
    let mock = Mock::http();
    let st = "/ocs/v2.php/apps/user_status/api/v1/user_status";
    mock.on(
        "GET",
        st,
        vec![
            ocs(r#"{"userId":"alice","message":null,"icon":null,"clearAt":null,"status":"dnd","statusIsUserDefined":true}"#),
            ocs(r#"{"status":"away"}"#),
            // As the server answers a person without a status.
            resp(
                404,
                r#"{"ocs":{"meta":{"status":"failure","statuscode":404,"message":"No status for the current user"},"data":[]}}"#,
            ),
            // The status app is off: not an OCS answer.
            resp(404, "<html>not found</html>"),
        ],
    );
    mock.on("PUT", &format!("{st}/status"), vec![ocs("[]")]);
    let (b, me, _) = signed_in(&mock);
    assert_eq!(b.presence(&me).await.unwrap(), Presence::DoNotDisturb);
    assert_eq!(b.presence(&me).await.unwrap(), Presence::Away);
    assert_eq!(b.presence(&me).await.unwrap(), Presence::Available);
    assert_eq!(b.presence(&me).await.unwrap(), Presence::Unknown);

    for (p, want) in [
        (Some(Presence::Available), "online"),
        (Some(Presence::Busy), "dnd"),
        (Some(Presence::Away), "away"),
        (Some(Presence::Offline), "invisible"),
        (None, "online"),
    ] {
        b.set_presence(&me, p).await.unwrap();
        let sent = mock.requests_to(&format!("{st}/status")).pop().unwrap();
        assert_eq!(sent.json()["statusType"], want);
    }
    assert_eq!(
        b.set_presence(&me, Some(Presence::Unknown))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );

    // Switched off: the status host is not contacted.
    let n = mock.requests().len();
    let off = PrivacySettings {
        disabled_features: ["presence".to_string()].into(),
        ..PrivacySettings::default()
    };
    b.set_privacy(&me, &off).await.unwrap();
    assert_eq!(b.presence(&me).await.unwrap(), Presence::Unknown);
    assert_eq!(
        b.set_presence(&me, None).await.unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    assert_eq!(mock.requests().len(), n);
}

#[tokio::test]
async fn statuses_map_to_error_kinds_without_leaking() {
    let mock = Mock::http();
    let (b, me, _) = signed_in(&mock);
    for (status, kind) in [
        (401, ErrorKind::SessionExpired),
        (403, ErrorKind::PermissionDenied),
        (404, ErrorKind::NotFound),
        (429, ErrorKind::RateLimited),
        (400, ErrorKind::InvalidInput),
        (503, ErrorKind::Network),
        (418, ErrorKind::Service),
    ] {
        // The body echoes what must never reach the error.
        mock.on(
            "GET",
            ROOMS,
            vec![resp(status, &format!(r#"{{"error":"{PASSWORD}"}}"#))],
        );
        let e = b.conversations(&me, 5).await.unwrap_err();
        assert_eq!(e.kind(), kind, "{status}");
        assert!(!e.message().contains(PASSWORD) && !e.message().contains("alice"));
        mock.routes_clear();
    }
}

#[tokio::test]
async fn an_unreachable_server_is_a_network_error() {
    let mock = Mock::http();
    let (b, me, _) = signed_in(&mock);
    drop(mock);
    let e = b.conversations(&me, 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Network);
    assert!(e.is_retryable() && !e.message().contains("127.0.0.1"));
}

#[tokio::test]
async fn an_account_the_instance_does_not_hold_is_refused() {
    let mock = Mock::http();
    let (b, _, _) = signed_in(&mock);
    let other = AccountId("mallory".into());
    assert_eq!(
        b.conversations(&other, 5).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(mock.requests().is_empty());
}

// --------------------------------------------------------------- events

#[tokio::test]
async fn events_deliver_messages_unread_counts_and_traffic() {
    let mock = Mock::http();
    mock.on(
        "GET",
        ROOMS,
        vec![
            ocs(&rooms_json()),
            ocs(&rooms_json()),
            ocs(&rooms_json().replace(r#""unreadMessages":2"#, r#""unreadMessages":5"#)),
        ],
    );
    let noise = r#"{"id":22,"actorType":"users","actorId":"bob","message":"","messageType":"system","systemMessage":"reaction_deleted","messageParameters":[]}"#;
    let new = format!("[{},{noise}]", msg_json(21, "bob", "hello"));
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![
            resp(304, "").delayed(Duration::from_millis(50)),
            ocs(&new),
            resp(304, "").delayed(Duration::from_millis(50)),
        ],
    );
    let (b, me, _) = signed_in(&mock);
    // A request before the stream: its record is kept for the stream.
    b.conversations(&me, 1).await.unwrap();
    let mut s = b.events(&me).await.unwrap();
    let first = s.next().await.unwrap();
    assert!(matches!(first, Event::Traffic(ref t) if t.feature == "messages"));
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    let e = wait_for(&mut s, |e| matches!(e, Event::Unread { count: 2, .. })).await;
    assert_eq!(
        e,
        Event::Unread {
            conversation: ConversationId("r1".into()),
            count: 2
        }
    );
    let e = wait_for(&mut s, |e| matches!(e, Event::Message(_))).await;
    let Event::Message(m) = e else { unreachable!() };
    assert_eq!(
        (m.text.as_str(), m.id.0.as_str(), m.from_me),
        ("hello", "21", false)
    );
    // The refresh sees the new total.
    wait_for(&mut s, |e| matches!(e, Event::Unread { count: 5, .. })).await;
    // The next poll starts after the newest id, bookkeeping included.
    let polls = mock.requests_to(&format!("{CHAT}/r1"));
    assert!(polls[0].has_query("lookIntoFuture=1") && polls[0].has_query("timeout=30"));
    assert!(polls[0].has_query("lastKnownMessageId=20"));
    for _ in 0..50 {
        let polls = mock.requests_to(&format!("{CHAT}/r1"));
        if polls.iter().any(|p| p.has_query("lastKnownMessageId=22")) {
            return;
        }
        settle(50).await;
    }
    panic!("no poll started after the bookkeeping message");
}

#[tokio::test]
async fn events_reconnect_with_backoff_after_failures() {
    let mock = Mock::http();
    mock.on(
        "GET",
        ROOMS,
        vec![resp(503, "{}"), resp(503, "{}"), ocs(&rooms_json())],
    );
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![
            resp(500, "{}"),
            resp(429, "{}"),
            ocs(&format!("[{}]", msg_json(30, "bob", "back"))),
            resp(304, "").delayed(Duration::from_millis(50)),
        ],
    );
    let (b, me, _) = signed_in(&mock);
    let mut s = b.events(&me).await.unwrap();
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Reconnecting))
    })
    .await;
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    // The room's long poll fails twice, then delivers.
    wait_for(
        &mut s,
        |e| matches!(e, Event::Message(m) if m.text == "back"),
    )
    .await;
    assert!(mock.requests_to(&format!("{CHAT}/r1")).len() >= 3);
}

#[tokio::test]
async fn events_end_when_the_session_is_rejected_or_the_backend_goes() {
    let mock = Mock::http();
    mock.on("GET", ROOMS, vec![resp(401, "{}")]);
    let (b, me, _) = signed_in(&mock);
    let mut s = b.events(&me).await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(10), async {
        while s.next().await.is_some() {}
    })
    .await;
    assert!(end.is_ok(), "the stream ends after a 401");

    let mock = Mock::http();
    mock.on("GET", ROOMS, vec![ocs(&rooms_json())]);
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![resp(304, "").delayed(Duration::from_millis(30))],
    );
    let (b, me, _) = signed_in(&mock);
    let mut s = b.events(&me).await.unwrap();
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    drop(b);
    let end = tokio::time::timeout(Duration::from_secs(10), async {
        while s.next().await.is_some() {}
    })
    .await;
    assert!(end.is_ok(), "the stream ends when the backend is dropped");
}

// -------------------------------------------------- security and privacy

#[tokio::test]
async fn http_servers_need_the_policy() {
    let mock = Mock::http();
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let secrets = Arc::new(MemoryStore::default());
    let e = TalkBackend::build(
        "p1",
        env(&secrets, None, vec![]),
        Some(&mock.url()),
        SecurityPolicy::default(),
    )
    .err()
    .unwrap();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);

    let (b, me, _) = signed_in(&mock);
    let strict = SecurityPolicy::default();
    b.set_security_policy(&me, &strict).await.unwrap();
    let e = b.conversations(&me, 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
    assert!(mock.requests().is_empty(), "nothing was sent");
    let info = b.security(&me, None).await.unwrap();
    assert!(!info.transport.secure);
    b.set_security_policy(&me, &LAX).await.unwrap();
    b.conversations(&me, 5).await.unwrap();
}

#[tokio::test]
async fn security_reports_what_was_negotiated() {
    let mock = Mock::https();
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let (b, me, _) = signed_in(&mock);
    // No connection yet: the first question makes one that ends after its
    // handshake (once, then it is kept).
    let info = b.security(&me, None).await.unwrap();
    assert!(info.transport.secure && info.transport.tls_version.is_some());
    assert_eq!(info.transport.host, "127.0.0.1");
    b.conversations(&me, 5).await.unwrap();
    b.security(&me, None).await.unwrap();
    // One handshake-only connection and two for the requests (the room list
    // and the capabilities); the answer was kept, and the handshake-only one
    // sent no request.
    assert_eq!(mock.accepted.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert_eq!(mock.requests().len(), 2);
    let info = b
        .security(&me, Some(&ConversationId("r1".into())))
        .await
        .unwrap();
    let v = info.transport.tls_version.clone().unwrap();
    assert!(v == "TLS 1.3" || v == "TLS 1.2", "{v}");
    assert!(info.transport.key_exchange.is_some());
    assert!(!info.end_to_end.enabled && info.end_to_end.method.is_none());
    assert_eq!(
        info.end_to_end.verification,
        whinchat_protocol::Verification::NotApplicable
    );
    assert_eq!(info.level(), whinchat_protocol::ProtectionLevel::Encrypted);
}

#[tokio::test]
async fn an_untrusted_certificate_is_refused() {
    let mock = Mock::https();
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&mock.url(), "alice")).unwrap();
    // No extra root: the self-signed certificate is not trusted.
    let b = TalkBackend::build("p1", env(&secrets, None, vec![]), Some(&mock.url()), LAX).unwrap();
    let e = b
        .conversations(&AccountId("alice".into()), 5)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Network);
    assert!(mock.requests().is_empty());
}

#[tokio::test]
async fn the_hybrid_group_is_offered_and_can_be_required() {
    // Only the hybrid is accepted: the handshake succeeds only if it is offered.
    let mock = Mock::https_offering(Offer::HybridOnly);
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let (b, me, _) = signed_in(&mock);
    let strict_pq = SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: true,
    };
    b.set_security_policy(&me, &strict_pq).await.unwrap();
    b.conversations(&me, 5).await.unwrap();
    // The real connection's handshake: no further connection is made.
    let before = mock.accepted.load(Ordering::SeqCst);
    let t = b.security(&me, None).await.unwrap().transport;
    assert_eq!(mock.accepted.load(Ordering::SeqCst), before);
    assert_eq!(
        (
            t.tls_version.as_deref(),
            t.key_exchange.as_deref(),
            t.post_quantum
        ),
        (Some("TLS 1.3"), Some("X25519MLKEM768"), true)
    );

    // A server without it is refused when the policy requires it, before
    // the request is written.
    let mock = Mock::https_offering(Offer::ClassicalOnly);
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let (b, me, _) = signed_in(&mock);
    b.set_security_policy(&me, &strict_pq).await.unwrap();
    let e = b.conversations(&me, 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
    assert!(e.message().contains("post-quantum"), "{e}");
    assert!(mock.requests().is_empty());
    // security() still says what that server negotiates (a handshake-only
    // connection is checked against the policy too, so it is refused after
    // noting its result).
    let t = b.security(&me, None).await.unwrap().transport;
    assert!(!t.post_quantum && t.key_exchange.is_some());
    // Not required: the same server works.
    b.set_security_policy(&me, &LAX).await.unwrap();
    b.conversations(&me, 5).await.unwrap();
}

#[tokio::test]
async fn tls_1_2_works() {
    let mock = Mock::https_offering(Offer::Tls12Only);
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let (b, me, _) = signed_in(&mock);
    b.conversations(&me, 5).await.unwrap();
    assert_eq!(
        b.security(&me, None)
            .await
            .unwrap()
            .transport
            .tls_version
            .as_deref(),
        Some("TLS 1.2")
    );
}

#[tokio::test]
async fn nothing_secret_shows_in_debug_or_errors() {
    let mock = Mock::http();
    flow(&mock, vec![grant()]);
    mock.on(
        "GET",
        "/ocs/v2.php/cloud/user",
        vec![ocs(r#"{"id":"alice","displayname":"Demo Alice"}"#)],
    );
    let dir = TmpDir::new();
    let (b, _) = fresh(&mock, &dir, |_| {});
    let p = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    let a = b.complete_sign_in(&p, None).await.unwrap();
    let mut shown = vec![
        format!("{b:?}"),
        format!("{a:?}"),
        format!("{:?}", b.capabilities()),
    ];
    for st in [401, 403, 500] {
        mock.on("GET", ROOMS, vec![resp(st, PASSWORD)]);
        let e = b.conversations(&a.id, 3).await.unwrap_err();
        shown.push(format!("{e} {e:?}"));
        mock.routes_clear();
    }
    let e = Server::parse(
        &format!("https://alice:{PASSWORD}@cloud.example.invalid"),
        LAX,
    )
    .unwrap_err();
    shown.push(format!("{e} {e:?}"));
    shown.push(format!("{:?}", Secret::new(PASSWORD)));
    for s in shown {
        assert!(!s.contains(PASSWORD) && !s.contains("POLL-TOKEN"), "{s}");
    }
}

#[tokio::test]
async fn every_contacted_host_is_in_the_data_sheet() {
    let mock = Mock::http();
    mock.on("GET", ROOMS, vec![ocs(&rooms_json())]);
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![
            // messages(), then mark_read's lookup, then the long poll.
            ocs(&format!("[{}]", msg_json(5, "bob", "x"))),
            ocs(&format!("[{}]", msg_json(5, "bob", "x"))),
            ocs(&format!("[{}]", msg_json(6, "bob", "y"))),
            resp(304, "").delayed(Duration::from_millis(30)),
        ],
    );
    mock.on("POST", &format!("{CHAT}/r1"), vec![resp(201, "{}")]);
    mock.on("POST", &format!("{CHAT}/r1/read"), vec![ocs("[]")]);
    mock.on(
        "GET",
        "/ocs/v2.php/apps/user_status/api/v1/user_status",
        vec![ocs(r#"{"status":"online"}"#)],
    );
    mock.on(
        "PUT",
        "/ocs/v2.php/apps/user_status/api/v1/user_status/status",
        vec![ocs("[]")],
    );
    flow(&mock, vec![grant()]);
    mock.on(
        "GET",
        "/ocs/v2.php/cloud/user",
        vec![ocs(r#"{"id":"alice","displayname":"A"}"#)],
    );
    mock.on("DELETE", "/ocs/v2.php/core/apppassword", vec![ocs("[]")]);
    let dir = TmpDir::new();
    let (b, _) = fresh(&mock, &dir, |_| {});
    let p = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    let me = b.complete_sign_in(&p, None).await.unwrap().id;
    let c = ConversationId("r1".into());
    b.conversations(&me, 5).await.unwrap();
    b.messages(&me, &c, 5).await.unwrap();
    b.send_message(&me, &c, "hi").await.unwrap();
    b.mark_read(&me, &c).await.unwrap();
    b.presence(&me).await.unwrap();
    b.set_presence(&me, None).await.unwrap();
    let mut s = b.events(&me).await.unwrap();
    let mut records = Vec::new();
    wait_for(&mut s, |e| {
        if let Event::Traffic(t) = e {
            records.push(t.clone());
        }
        matches!(e, Event::Message(_))
    })
    .await;
    b.sign_out(&me).await.unwrap();
    // Signing out ends the stream; what is left in it is read to the end.
    while let Some(e) = tokio::time::timeout(Duration::from_secs(10), s.next())
        .await
        .expect("the stream ends")
    {
        if let Event::Traffic(t) = e {
            records.push(t);
        }
    }

    let sheet = b.data_sheet();
    assert_eq!(sheet.backend, "talk");
    assert!(
        sheet
            .flows
            .iter()
            .all(|f| !f.third_party && f.hosts == ["127.0.0.1"])
    );
    let features: Vec<&str> = sheet.flows.iter().map(|f| f.feature.as_str()).collect();
    // What the server saw.
    for r in mock.requests() {
        let host = r.header("host").unwrap().rsplit_once(':').unwrap().0;
        assert!(sheet.lists(host), "{host}");
    }
    // What the backend reported.
    assert!(records.len() > 8);
    for t in &records {
        assert!(sheet.lists(&t.host), "{}", t.host);
        assert!(features.contains(&t.feature.as_str()), "{}", t.feature);
    }
}

#[tokio::test]
async fn traffic_records_name_host_feature_and_sizes_but_no_content() {
    let mock = Mock::http();
    mock.on("POST", &format!("{CHAT}/r1"), vec![resp(201, "{}")]);
    let (b, me, _) = signed_in(&mock);
    b.send_message(&me, &ConversationId("r1".into()), "a secret sentence")
        .await
        .unwrap();
    let mut s = b.events(&me).await.unwrap();
    let Event::Traffic(t) = s.next().await.unwrap() else {
        panic!("traffic first")
    };
    assert_eq!(
        (t.host.as_str(), t.feature.as_str()),
        ("127.0.0.1", "messages")
    );
    assert_eq!(t.category, whinchat_protocol::DataCategory::Messages);
    assert!(t.bytes_out > "a secret sentence".len() as u64 && t.bytes_in == 2);
    assert!(!format!("{t:?}").contains("secret sentence"));
}

// ------------------------------------------------- instances and factory

#[tokio::test]
async fn instances_share_nothing() {
    let (m1, m2) = (Mock::http(), Mock::http());
    m1.on(
        "GET",
        ROOMS,
        vec![ocs(
            r#"[{"token":"one","type":2,"displayName":"Demo One"}]"#,
        )],
    );
    m2.on(
        "GET",
        ROOMS,
        vec![ocs(
            r#"[{"token":"two","type":2,"displayName":"Demo Two"}]"#,
        )],
    );
    let (s1, s2) = (
        Arc::new(MemoryStore::default()),
        Arc::new(MemoryStore::default()),
    );
    s1.set(&stored(&m1.url(), "alice")).unwrap();
    s2.set(&stored(&m2.url(), "carol")).unwrap();
    let a = TalkBackend::build("pa", env(&s1, None, vec![]), Some(&m1.url()), LAX).unwrap();
    let c = TalkBackend::build("pc", env(&s2, None, vec![]), Some(&m2.url()), LAX).unwrap();
    let (ida, idc) = (AccountId("alice".into()), AccountId("carol".into()));
    assert_eq!(a.conversations(&ida, 5).await.unwrap()[0].title, "Demo One");
    assert_eq!(c.conversations(&idc, 5).await.unwrap()[0].title, "Demo Two");
    assert_eq!(
        a.conversations(&idc, 5).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(c.accounts().await.unwrap()[0].id, idc);
    // (The room list and the server's capabilities, once.)
    assert_eq!((m1.requests().len(), m2.requests().len()), (2, 2));
    // Policy and privacy are per instance too.
    a.set_security_policy(&ida, &SecurityPolicy::default())
        .await
        .unwrap();
    assert_eq!(
        a.conversations(&ida, 5).await.unwrap_err().kind(),
        ErrorKind::InsecureConnection
    );
    assert!(c.conversations(&idc, 5).await.is_ok());
    assert_eq!(a.data_sheet().flows[0].hosts, ["127.0.0.1"]);
}

#[tokio::test]
async fn a_password_stored_for_another_server_is_never_sent() {
    let (m1, m2) = (Mock::http(), Mock::http());
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&m1.url(), "alice")).unwrap();
    let b = TalkBackend::build("p1", env(&secrets, None, vec![]), Some(&m2.url()), LAX).unwrap();
    assert!(b.accounts().await.unwrap().is_empty());
    let e = b
        .conversations(&AccountId("alice".into()), 5)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotSignedIn);
    assert!(m1.requests().is_empty() && m2.requests().is_empty());
}

#[test]
fn the_factory_finds_profiles_again() {
    let dir = TmpDir::new();
    let f = TalkFactory {
        state_dir: Some(dir.0.clone()),
        secrets: |_| Arc::new(MemoryStore::default()),
    };
    assert_eq!(BackendFactory::id(&f), "talk");
    assert!(f.profiles().is_empty());
    for p in ["work", "home"] {
        std::fs::create_dir_all(dir.0.join(p)).unwrap();
    }
    std::fs::write(
        dir.0.join("work/profile.json"),
        r#"{"server":"https://cloud.example.invalid/nc/"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.0.join("home/profile.json"),
        r#"{"server":"https://home.example.invalid"}"#,
    )
    .unwrap();
    // Not profiles: a file of the old layout, a folder without the file, other files.
    std::fs::write(dir.0.join("old.json"), "{}").unwrap();
    std::fs::create_dir_all(dir.0.join("no-file")).unwrap();
    std::fs::write(dir.0.join("notes.txt"), "x").unwrap();
    assert_eq!(f.profiles(), ["home", "work"]);
    let b = f.create("work").unwrap();
    assert_eq!(b.id(), "talk");
    assert_eq!(b.data_sheet().flows[0].hosts, ["cloud.example.invalid"]);
    assert_eq!(
        f.create("../x").err().unwrap().kind(),
        ErrorKind::InvalidInput
    );
    let e = f.create_for_server(
        "p",
        "http://cloud.example.invalid",
        SecurityPolicy::default(),
    );
    assert_eq!(e.err().unwrap().kind(), ErrorKind::InsecureConnection);
    let b = f
        .create_for_server("p", "Cloud.Example.invalid", SecurityPolicy::default())
        .unwrap();
    assert_eq!(b.data_sheet().flows[0].hosts, ["cloud.example.invalid"]);
    let caps = b.capabilities();
    assert!(
        caps.presence
            && caps.read_receipts
            && caps.attachments
            && !caps.typing_indicator
            && !caps.calls
    );
}

// ------------------------------------------------ review round: hardening

fn rooms_with(activity: &[(&str, i64)]) -> String {
    let rooms: Vec<String> = activity
        .iter()
        .map(|(t, a)| {
            format!(r#"{{"token":"{t}","type":2,"displayName":"Demo {t}","lastActivity":{a},"lastMessage":[]}}"#)
        })
        .collect();
    format!("[{}]", rooms.join(","))
}

async fn settle(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

fn pq() -> SecurityPolicy {
    SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: true,
    }
}

/// A TCP server that takes connections and closes them: every TLS handshake fails.
fn deaf_server() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n2 = n.clone();
    std::thread::spawn(move || {
        for _ in l.incoming().flatten() {
            n2.fetch_add(1, Ordering::SeqCst);
        }
    });
    (port, n)
}

#[tokio::test]
async fn a_server_that_fails_the_handshake_is_not_reached_and_nothing_is_vouched_for() {
    let (port, accepted) = deaf_server();
    let server = format!("https://127.0.0.1:{port}");
    let secrets = Arc::new(MemoryStore::default());
    secrets.set(&stored(&server, "alice")).unwrap();
    let b = TalkBackend::build("p1", env(&secrets, None, vec![]), Some(&server), pq()).unwrap();
    let me = AccountId("alice".into());
    for _ in 0..3 {
        let e = b.conversations(&me, 5).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Network);
    }
    // (The first call also tries the server's capabilities once, which a
    // failure keeps from repeating for the retry time.)
    assert_eq!(accepted.load(Ordering::SeqCst), 4);
    // security() makes one handshake-only attempt, and does not repeat a
    // failed one for the retry time.
    let t = b.security(&me, None).await.unwrap().transport;
    assert!(t.secure && t.tls_version.is_none() && t.key_exchange.is_none() && !t.post_quantum);
    b.security(&me, None).await.unwrap();
    assert_eq!(accepted.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn an_unprotected_server_cannot_meet_a_quantum_safe_policy() {
    let mock = Mock::http();
    mock.on("GET", ROOMS, vec![ocs("[]")]);
    let (b, me, _) = signed_in(&mock);
    b.set_security_policy(
        &me,
        &SecurityPolicy {
            allow_unprotected: true,
            require_quantum_safe: true,
        },
    )
    .await
    .unwrap();
    let e = b.conversations(&me, 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
    assert!(mock.requests().is_empty());
}

#[tokio::test]
async fn room_tokens_from_the_server_never_reach_a_path() {
    let mock = Mock::http();
    mock.on(
        "GET",
        ROOMS,
        vec![ocs(&rooms_with(&[
            ("good1", 5),
            ("a/../b", 9),
            ("x?y=1", 8),
            ("", 7),
        ]))],
    );
    mock.on(
        "GET",
        &format!("{CHAT}/good1"),
        vec![resp(304, "").delayed(Duration::from_millis(30))],
    );
    let (b, me, _) = signed_in(&mock);
    let list = b.conversations(&me, 10).await.unwrap();
    assert_eq!(
        list.iter().map(|c| c.id.0.as_str()).collect::<Vec<_>>(),
        ["good1"]
    );
    let mut s = b.events(&me).await.unwrap();
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    settle(200).await;
    assert!(
        mock.requests()
            .iter()
            .all(|r| r.path == ROOMS || r.path == CAPS || r.path == format!("{CHAT}/good1")),
        "{:?}",
        mock.requests()
    );
}

#[tokio::test]
async fn rooms_that_leave_the_top_are_no_longer_polled() {
    let mock = Mock::http();
    let names: Vec<String> = (0..11).map(|i| format!("t{i}")).collect();
    let phase = |up: bool| -> String {
        let a: Vec<(&str, i64)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.as_str(), if up { 100 + i as i64 } else { 100 - i as i64 }))
            .collect();
        rooms_with(&a)
    };
    // t0 is the quietest room first, then the most active one.
    mock.on(
        "GET",
        ROOMS,
        vec![ocs(&phase(true)), ocs(&phase(true)), ocs(&phase(false))],
    );
    for n in &names {
        mock.on(
            "GET",
            &format!("{CHAT}/{n}"),
            vec![resp(304, "").delayed(Duration::from_millis(20))],
        );
    }
    let (b, me, _) = signed_in(&mock);
    let mut s = b.events(&me).await.unwrap();
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    settle(150).await;
    let polls = |n: &str| mock.requests_to(&format!("{CHAT}/{n}")).len();
    assert_eq!((polls("t0"), polls("t10") > 0), (0, true));
    // After the next refreshes t10 has left the top ten and t0 is in it.
    settle(500).await;
    let (a, b0) = (polls("t10"), polls("t0"));
    assert!(b0 > 0, "t0 is polled now");
    settle(300).await;
    assert_eq!(polls("t10"), a, "t10 is not polled any more");
    assert!(polls("t0") > b0);
}

#[tokio::test]
async fn a_room_that_is_gone_is_forgotten_and_tried_again_later() {
    let mock = Mock::http();
    mock.on("GET", ROOMS, vec![ocs(&rooms_with(&[("gone", 5)]))]);
    mock.on("GET", &format!("{CHAT}/gone"), vec![resp(404, "{}")]);
    let (b, me, _) = signed_in(&mock);
    let mut s = b.events(&me).await.unwrap();
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    settle(450).await;
    // One poll per refresh (100 ms), not one per ever-running task.
    let n = mock.requests_to(&format!("{CHAT}/gone")).len();
    assert!((2..=8).contains(&n), "{n}");
}

#[tokio::test]
async fn dropping_the_event_stream_stops_all_polling() {
    let mock = Mock::http();
    mock.on("GET", ROOMS, vec![ocs(&rooms_json())]);
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![resp(304, "").delayed(Duration::from_millis(30))],
    );
    let (b, me, _) = signed_in(&mock);
    let mut s = b.events(&me).await.unwrap();
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    drop(s);
    settle(300).await;
    let n = mock.requests().len();
    settle(500).await;
    assert_eq!(
        mock.requests().len(),
        n,
        "the backend itself is still alive"
    );
    drop(b);
}

#[tokio::test]
async fn an_old_stream_failing_does_not_stop_the_new_one() {
    let mock = Mock::http();
    // The first stream's room list is slow and then rejected; the second is fine.
    mock.on(
        "GET",
        ROOMS,
        vec![
            resp(401, "{}").delayed(Duration::from_millis(300)),
            ocs(&rooms_json()),
        ],
    );
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![resp(304, "").delayed(Duration::from_millis(30))],
    );
    let (b, me, _) = signed_in(&mock);
    let _old = b.events(&me).await.unwrap();
    settle(50).await;
    let mut new = b.events(&me).await.unwrap();
    wait_for(&mut new, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    settle(500).await;
    // Still alive: later refreshes keep coming and the stream is open.
    let n = mock.requests_to(ROOMS).len();
    settle(300).await;
    assert!(mock.requests_to(ROOMS).len() > n);
    let polled = tokio::time::timeout(Duration::from_millis(50), new.next()).await;
    assert!(!matches!(polled, Ok(None)), "the new stream ended");
}

/// A store that refuses writes (a locked keyring) or deletes.
#[derive(Default)]
struct Flaky {
    inner: MemoryStore,
    fail_set: std::sync::atomic::AtomicBool,
    fail_delete: std::sync::atomic::AtomicBool,
}

impl SecretStore for Flaky {
    fn get(&self) -> Result<Option<String>, String> {
        self.inner.get()
    }
    fn set(&self, json: &str) -> Result<(), String> {
        if self.fail_set.load(Ordering::SeqCst) {
            return Err("locked".into());
        }
        self.inner.set(json)
    }
    fn delete(&self) -> Result<(), String> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err("locked".into());
        }
        self.inner.delete()
    }
    fn is_keyring(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn a_locked_keyring_leaves_the_sign_in_in_memory_and_sign_out_is_all_or_nothing() {
    let mock = Mock::http();
    flow(&mock, vec![grant()]);
    mock.on(
        "GET",
        "/ocs/v2.php/cloud/user",
        vec![ocs(r#"{"id":"alice","displayname":"A"}"#)],
    );
    mock.on("DELETE", "/ocs/v2.php/core/apppassword", vec![ocs("[]")]);
    let dir = TmpDir::new();
    let flaky = Arc::new(Flaky::default());
    flaky.fail_set.store(true, Ordering::SeqCst);
    let mut e = env(&Arc::new(MemoryStore::default()), Some(&dir), vec![]);
    e.secrets = flaky.clone();
    e.timing = fast();
    let b = TalkBackend::build("p1", e, Some(&mock.url()), LAX).unwrap();
    assert!(b.uses_keyring());
    let p = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    let a = b.complete_sign_in(&p, None).await.unwrap();
    // Signed in, in memory: not revoked, not on disk, said so.
    assert!(mock.requests_to("/ocs/v2.php/core/apppassword").is_empty());
    assert!(!b.uses_keyring());
    assert_eq!(b.accounts().await.unwrap()[0].id, a.id);
    assert!(!dir.0.join("p1").join("profile.json").exists());
    assert!(flaky.get().unwrap().is_none());
    // Signing out of a memory-only sign-in works though the keyring stays locked.
    flaky.fail_delete.store(true, Ordering::SeqCst);
    b.sign_out(&a.id).await.unwrap();
    assert!(b.accounts().await.unwrap().is_empty());

    // With a working keyring, a failing delete keeps profile and sign-in.
    flaky.fail_set.store(false, Ordering::SeqCst);
    flaky.fail_delete.store(false, Ordering::SeqCst);
    let p = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    let a = b.complete_sign_in(&p, None).await.unwrap();
    assert!(dir.0.join("p1").join("profile.json").exists() && b.uses_keyring());
    flaky.fail_delete.store(true, Ordering::SeqCst);
    let e = b.sign_out(&a.id).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Service);
    assert!(
        dir.0.join("p1").join("profile.json").exists(),
        "the profile stays while the secret does"
    );
    assert_eq!(b.accounts().await.unwrap().len(), 1);
    flaky.fail_delete.store(false, Ordering::SeqCst);
    b.sign_out(&a.id).await.unwrap();
    assert!(!dir.0.join("p1").join("profile.json").exists() && flaky.get().unwrap().is_none());
}

#[tokio::test]
async fn the_login_poll_backs_off_on_proxy_pages_and_rate_limits_but_not_on_refusals() {
    // A proxy's 403, a 429 and a 503 are waited out; the grant then works.
    let mock = Mock::http();
    flow(
        &mock,
        vec![
            resp(403, "<html>blocked</html>"),
            resp(429, "{}"),
            resp(503, "{}"),
            grant(),
        ],
    );
    mock.on(
        "GET",
        "/ocs/v2.php/cloud/user",
        vec![ocs(r#"{"id":"alice","displayname":"A"}"#)],
    );
    let dir = TmpDir::new();
    let (b, _) = fresh(&mock, &dir, |_| {});
    let p = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    b.complete_sign_in(&p, None).await.unwrap();
    assert_eq!(mock.requests_to("/index.php/login/v2/poll").len(), 4);

    // Without end: it gives up after a few tries with the status' kind.
    let mock = Mock::http();
    flow(&mock, vec![resp(403, "<html>blocked</html>")]);
    let (b, _) = fresh(&mock, &dir, |_| {});
    let p = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    let e = b.complete_sign_in(&p, None).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    assert_eq!(mock.requests_to("/index.php/login/v2/poll").len(), 6);
}

#[tokio::test]
async fn unfinished_sign_ins_are_bounded_and_expire() {
    let mock = Mock::http();
    flow(&mock, vec![resp(404, "{}")]);
    let dir = TmpDir::new();
    let (b, _) = fresh(&mock, &dir, |_| {});
    let mut first = None;
    for _ in 0..12 {
        let p = b
            .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
            .await
            .unwrap();
        first.get_or_insert(p);
    }
    assert_eq!(lock(&b.inner.pending).len(), 8);
    // The oldest was dropped: it cannot be completed any more.
    let e = b.complete_sign_in(&first.unwrap(), None).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);

    let (b, _) = fresh(&mock, &dir, |t| t.login_ttl = Duration::from_millis(30));
    b.begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    settle(60).await;
    b.begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    assert_eq!(lock(&b.inner.pending).len(), 1);
}

#[cfg(unix)]
#[test]
fn the_profile_file_is_private_and_written_whole() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TmpDir::new();
    let nested = dir.0.join("a").join("talk");
    let mock = Mock::http();
    let secrets = Arc::new(MemoryStore::default());
    let b = TalkBackend::build(
        "p1",
        env(&secrets, Some(&TmpDir(nested.clone())), vec![]),
        Some(&mock.url()),
        LAX,
    )
    .unwrap();
    b.inner.write_profile();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&nested.join("p1").join("profile.json")), 0o600);
    assert_eq!(mode(&nested), 0o700);
    assert_eq!(mode(&nested.join("p1")), 0o700);
    // No temporary file is left behind.
    let names: Vec<_> = std::fs::read_dir(nested.join("p1"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["profile.json"]);
}

#[tokio::test]
async fn the_factory_takes_server_and_policy_from_the_options_and_removes_a_profile() {
    use std::sync::OnceLock;
    use whinchat_protocol::option;
    static SECRETS: OnceLock<Arc<MemoryStore>> = OnceLock::new();
    let dir = TmpDir::new();
    let f = TalkFactory {
        state_dir: Some(dir.0.clone()),
        secrets: |_| SECRETS.get_or_init(Default::default).clone(),
    };
    let mut options = std::collections::BTreeMap::new();
    options.insert(
        option::SERVER.to_string(),
        "http://cloud.example.invalid".into(),
    );
    // The policy of the options is in force at the first request.
    assert_eq!(
        f.create_with("p", &options).err().unwrap().kind(),
        ErrorKind::InsecureConnection
    );
    options.insert(option::ALLOW_UNPROTECTED.to_string(), "true".into());
    assert!(f.create_with("p", &options).is_ok());
    // No server: the profile file decides.
    let file = f.profile_file("p").unwrap();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    // A staging folder with a file is part of the profile's folder.
    std::fs::create_dir_all(f.staging_path("p").unwrap()).unwrap();
    std::fs::write(f.staging_path("p").unwrap().join("up.bin"), "x").unwrap();
    std::fs::write(&file, r#"{"server":"https://cloud.example.invalid"}"#).unwrap();
    let b = f
        .create_with("p", &std::collections::BTreeMap::new())
        .unwrap();
    assert_eq!(b.data_sheet().flows[0].hosts, ["cloud.example.invalid"]);
    assert!(f.profile_file("../x").is_none());

    SECRETS.get_or_init(Default::default).set("{}").unwrap();
    std::fs::create_dir_all(dir.0.join("keep")).unwrap();
    std::fs::write(dir.0.join("keep/profile.json"), "{}").unwrap();
    assert_eq!(
        f.remove_profile("../x").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        f.remove_profile("").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    f.remove_profile("p").unwrap();
    assert!(!file.exists() && dir.0.join("keep/profile.json").exists());
    assert!(!dir.0.join("p").exists(), "the folder and its staging go");
    assert_eq!(SECRETS.get().unwrap().get().unwrap(), None);
    // Nothing stored is no error.
    f.remove_profile("p").unwrap();
}

/// An MLS session of the interface (docs/mls.md) between this account and another Whinchat user:
/// its wire messages go to Talk and come back unchanged, and the other side reads them.
#[tokio::test]
async fn mls_wire_messages_travel_unchanged_and_decrypt() {
    use whinchat_mls::{Event, Identity, MAX_PLAINTEXT, Session};
    let (a_id, b_id) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let (mut a, mut b) = (Session::new(), Session::new());
    let invite = a.invite(&a_id).unwrap();
    b.receive(&invite, false);
    let accept = b.accept(&b_id).unwrap();
    a.receive(&accept, false);
    let hello = a.encrypt(&a_id, "hello over Talk").unwrap();
    let reply = b.encrypt(&b_id, "reply over Talk").unwrap();

    let mock = Mock::http();
    mock.on(
        "POST",
        &format!("{CHAT}/r1"),
        vec![resp(201, "{}"), resp(201, "{}"), resp(201, "{}")],
    );
    let row = |id: u32, actor: &str, text: &str| {
        serde_json::json!({"id": id, "actorType": "users", "actorId": actor, "actorDisplayName": actor,
            "timestamp": id, "message": text, "messageType": "comment", "messageParameters": []})
    };
    let history = serde_json::Value::Array(vec![
        row(1, "alice", &invite),
        row(2, "bob", &accept),
        row(3, "alice", &hello),
        row(4, "bob", &reply),
    ]);
    mock.on(
        "GET",
        &format!("{CHAT}/r1"),
        vec![ocs(&history.to_string())],
    );
    let (backend, me, _) = signed_in(&mock);
    let c = ConversationId("r1".into());
    for text in [&invite, &hello] {
        backend.send_message(&me, &c, text).await.unwrap();
    }
    let sent = mock.requests_to(&format!("{CHAT}/r1"));
    assert_eq!(sent[0].json()["message"], invite.as_str());
    assert_eq!(sent[1].json()["message"], hello.as_str());
    let got = backend.messages(&me, &c, 10).await.unwrap();
    let texts: Vec<&str> = got.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, [&invite, &accept, &hello, &reply]);
    // A person without Whinchat reads the hint line first.
    assert!(got[2].text.starts_with("[Whinchat: encrypted message."));
    // The other side reads what came back from the service.
    let mut b2 = Session::load(&b.save()).unwrap();
    assert_eq!(
        b2.receive(&got[2].text, false)[0].1,
        Event::Text("hello over Talk".into())
    );
    assert_eq!(
        a.receive(&got[3].text, false)[0].1,
        Event::Text("reply over Talk".into())
    );
    // The longest text fits Talk's limit.
    let big = a.encrypt(&a_id, &"x".repeat(MAX_PLAINTEXT)).unwrap();
    assert!(big.chars().count() <= 32_000);
    backend.send_message(&me, &c, &big).await.unwrap();
}
