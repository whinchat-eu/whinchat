// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Integration tests against a local Mattermost (`scripts/teamserver-instance.sh`; run all with
//! `sh scripts/teamserver-integration.sh`). Ignored by default; without the instance's env file
//! they skip, loudly. They trust only the instance's generated CA and never talk to any other
//! server.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use whinchat_backend_teamserver::TeamserverBackend;
use whinchat_backend_teamserver::test_support::backend;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    AccountId, AccountKind, AttachmentSource, AttachmentUpload, Backend, BoxStream,
    ConnectionState, ConversationId, ConversationKind, ErrorKind, Event, MessageId, MuteSetting,
    OutgoingMessage, Presence, PrivacySettings, ReactionAction, SecurityPolicy,
};

struct Instance {
    url: String,
    ca: Vec<u8>,
    team: String,
    users: HashMap<String, (String, String)>,
}

/// The instance's settings, or `None` (the test skips) without its env file.
fn instance() -> Option<Instance> {
    let path = std::env::var_os("WHINCHAT_TEAMSERVER_ENV").map_or_else(
        || {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/teamserver-instance/teamserver.env")
        },
        Into::into,
    );
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!(
            "SKIPPED: no Mattermost test instance (no env file; run scripts/teamserver-integration.sh)"
        );
        return None;
    };
    let vars: HashMap<&str, &str> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .collect();
    let ca = std::fs::read(vars.get("WHINCHAT_TEAMSERVER_CA")?).ok()?;
    let users = ["alice", "bob", "carol"]
        .into_iter()
        .filter_map(|u| {
            let k = u.to_uppercase();
            let get = |f: &str| {
                vars.get(format!("WHINCHAT_TEAMSERVER_{k}_{f}").as_str())
                    .map(|v| (*v).to_string())
            };
            Some((u.to_string(), (get("USER")?, get("PASSWORD")?)))
        })
        .collect::<HashMap<_, _>>();
    Some(Instance {
        url: (*vars.get("WHINCHAT_TEAMSERVER_URL")?).to_string(),
        ca,
        team: (*vars.get("WHINCHAT_TEAMSERVER_TEAM")?).to_string(),
        users,
    })
}

macro_rules! instance {
    () => {
        match instance() {
            Some(i) => i,
            None => return,
        }
    };
}

fn unique(what: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!("{what} {}-{}", std::process::id(), t.as_nanos())
}

/// The server's REST API, spoken directly: what a test needs to do as "another person" without
/// the backend under test (a second sign-in, a typing notice, a direct channel).
struct Raw {
    http: reqwest::Client,
    base: String,
    token: String,
    user_id: String,
}

impl Raw {
    async fn login(i: &Instance, who: &str) -> Self {
        whinchat_tls::install_default();
        let cert = reqwest::Certificate::from_pem(&i.ca).unwrap();
        let http = reqwest::Client::builder()
            .add_root_certificate(cert)
            .build()
            .unwrap();
        let (user, pw) = &i.users[who];
        let r = http
            .post(format!("{}/api/v4/users/login", i.url))
            .json(&json!({"login_id": user, "password": pw}))
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "login of {who}: {}", r.status());
        let token = r.headers()["token"].to_str().unwrap().to_string();
        let me: Value = r.json().await.unwrap();
        Self {
            http,
            base: format!("{}/api/v4", i.url),
            token,
            user_id: me["id"].as_str().unwrap().to_string(),
        }
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let mut r = self
            .http
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let r = r.send().await.unwrap();
        let status = r.status();
        let text = r.text().await.unwrap();
        assert!(status.is_success(), "{method} {path}: {status}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }
}

impl Instance {
    fn backend(&self, profile: &str, url: &str, policy: SecurityPolicy) -> TeamserverBackend {
        backend(profile, url, policy, Some(&self.ca), None).unwrap()
    }

    async fn login_at(&self, name: &str, url: &str) -> (TeamserverBackend, AccountId) {
        let b = self.backend(&format!("it-{name}"), url, SecurityPolicy::default());
        let (user, pw) = &self.users[name];
        let acc = b
            .sign_in_with_password(user, pw, AccountKind::Personal)
            .await
            .unwrap();
        (b, acc.id)
    }

    async fn login(&self, name: &str) -> (TeamserverBackend, AccountId) {
        self.login_at(name, &self.url).await
    }
}

async fn next(s: &mut BoxStream<'static, Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(20), s.next())
        .await
        .expect("an event within 20 seconds")
        .expect("the stream is open")
}

async fn until<T>(s: &mut BoxStream<'static, Event>, want: impl Fn(&Event) -> Option<T>) -> T {
    loop {
        let e = next(s).await;
        if let Some(t) = want(&e) {
            return t;
        }
    }
}

async fn connected(s: &mut BoxStream<'static, Event>) {
    until(s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected)).then_some(())
    })
    .await;
}

async fn town(b: &TeamserverBackend, me: &AccountId, i: &Instance) -> ConversationId {
    b.conversations(me, 100)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.title == "General Talk" && c.kind == ConversationKind::Channel)
        .unwrap_or_else(|| panic!("no channel General Talk in team {}", i.team))
        .id
}

/// Switched off on the privacy page, checked on the server: with read receipts off reading a
/// channel leaves the server's read state as it was, and with attachments off no file arrives.
/// Then, read receipts on: the same call moves the read state (the check can see a request).
#[tokio::test]
#[ignore = "needs the local Mattermost (scripts/teamserver-integration.sh)"]
async fn switched_off_read_receipts_and_files_leave_the_server_alone() {
    let i = instance!();
    let (alice, a) = i.login("alice").await;
    let raw_a = Raw::login(&i, "alice").await;
    let raw_b = Raw::login(&i, "bob").await;
    let ch = town(&alice, &a, &i).await;
    let viewed = || async {
        raw_a
            .call(
                "GET",
                &format!("/channels/{}/members/{}", ch.0, raw_a.user_id),
                None,
            )
            .await["last_viewed_at"]
            .as_i64()
            .unwrap()
    };
    let off = PrivacySettings {
        read_receipts: false,
        disabled_features: [feature::ATTACHMENTS.to_string()].into(),
        ..PrivacySettings::default()
    };
    alice.set_privacy(&a, &off).await.unwrap();
    let post = json!({"channel_id": ch.0, "message": unique("unread for alice")});
    raw_b.call("POST", "/posts", Some(post)).await;
    let before = viewed().await;
    alice.mark_read(&a, &ch).await.unwrap();
    alice.mark_unread(&a, &ch, false).await.unwrap();
    assert_eq!(viewed().await, before, "the read state reached the server");
    let upload = AttachmentUpload {
        name: "switched-off.txt".into(),
        mime: "text/plain".into(),
        size: 3,
        bytes_source: AttachmentSource::Inline(b"off".to_vec()),
        voice: None,
    };
    assert_eq!(
        alice
            .send_attachment(&a, &ch, &upload)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );
    let posts = raw_a
        .call("GET", &format!("/channels/{}/posts?per_page=5", ch.0), None)
        .await;
    assert!(
        !posts.to_string().contains("switched-off.txt"),
        "a file reached the server"
    );
    alice
        .set_privacy(&a, &PrivacySettings::default())
        .await
        .unwrap();
    alice.mark_read(&a, &ch).await.unwrap();
    assert!(
        viewed().await > before,
        "read receipts on: the read state moves"
    );
}

#[tokio::test]
#[ignore = "needs the local Mattermost (scripts/teamserver-integration.sh)"]
async fn sign_in_over_tls_and_what_the_connection_negotiated() {
    let i = instance!();
    let (b, me) = i.login("alice").await;
    assert_eq!(b.accounts().await.unwrap().len(), 1);
    let info = b.security(&me, None).await.unwrap();
    assert!(info.transport.secure);
    assert!(info.transport.tls_version.is_some(), "{info:?}");
    assert!(!info.end_to_end.enabled);
    eprintln!(
        "negotiated: {:?} {:?} post-quantum: {}",
        info.transport.tls_version, info.transport.key_exchange, info.transport.post_quantum
    );
    // The policy that requires a post-quantum key exchange is applied to the real connection:
    // it works exactly when the server negotiated one.
    let strict = SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: true,
    };
    let (user, pw) = &i.users["alice"];
    let q = i.backend("it-quantum", &i.url, strict);
    let r = q
        .sign_in_with_password(user, pw, AccountKind::Personal)
        .await;
    if info.transport.post_quantum {
        r.unwrap();
    } else {
        assert_eq!(r.unwrap_err().kind(), ErrorKind::InsecureConnection);
    }
    // A wrong password is refused and does not leave a sign-in behind.
    let w = i.backend("it-wrong", &i.url, SecurityPolicy::default());
    let e = w
        .sign_in_with_password(user, "not the password", AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    assert!(w.accounts().await.unwrap().is_empty());
    // Without the instance's CA nothing is trusted: the certificate is not accepted.
    let no_ca = backend("it-noca", &i.url, SecurityPolicy::default(), None, None).unwrap();
    assert!(
        no_ca
            .sign_in_with_password(user, pw, AccountKind::Personal)
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "needs the local Mattermost (scripts/teamserver-integration.sh)"]
async fn a_token_signs_in_like_a_personal_access_token() {
    let i = instance!();
    // A session token is a bearer token like a personal access token: the same path.
    let raw = Raw::login(&i, "bob").await;
    let b = i.backend("it-token", &i.url, SecurityPolicy::default());
    let acc = b
        .sign_in_with_password("[token]", &raw.token, AccountKind::Personal)
        .await
        .unwrap();
    assert_eq!(acc.id.0, raw.user_id);
    assert!(!b.conversations(&acc.id, 50).await.unwrap().is_empty());
    let bad = i.backend("it-badtoken", &i.url, SecurityPolicy::default());
    let e = bad
        .sign_in_with_password(
            "[token]",
            "0123456789abcdefghijklmnop",
            AccountKind::Personal,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
}

#[tokio::test]
#[ignore = "needs the local Mattermost (scripts/teamserver-integration.sh)"]
async fn messages_threads_edits_reactions_pins_unread_and_mute() {
    let i = instance!();
    let (alice, a) = i.login("alice").await;
    let (bob, b) = i.login("bob").await;
    let ch = town(&alice, &a, &i).await;
    // Bob has no unread posts of alice's yet that the test could confuse: read first.
    bob.mark_read(&b, &ch).await.unwrap();

    let text = unique("hello **world** from alice");
    alice.send_message(&a, &ch, &text).await.unwrap();
    let list = bob.messages(&b, &ch, 20).await.unwrap();
    let root = list.iter().rev().find(|m| m.text == text).unwrap().clone();
    assert!(!root.from_me && root.sender.name.to_lowercase().contains("alice"));

    // Unread count for bob; reading resets it; marking unread again brings one back.
    let unread = |c: &Vec<whinchat_protocol::Conversation>| {
        c.iter().find(|x| x.id == ch).map(|x| x.unread).unwrap()
    };
    assert_eq!(unread(&bob.conversations(&b, 50).await.unwrap()), 1);
    bob.mark_read(&b, &ch).await.unwrap();
    assert_eq!(unread(&bob.conversations(&b, 50).await.unwrap()), 0);
    bob.mark_unread(&b, &ch, true).await.unwrap();
    assert!(unread(&bob.conversations(&b, 50).await.unwrap()) >= 1);
    bob.mark_read(&b, &ch).await.unwrap();

    // A reply in the thread, from bob.
    let reply = OutgoingMessage {
        text: unique("an answer"),
        ..OutgoingMessage::default()
    };
    bob.send_in_thread(&b, &ch, &root.id, &reply).await.unwrap();
    let list = alice.messages(&a, &ch, 20).await.unwrap();
    let answer = list.iter().find(|m| m.text == reply.text).unwrap();
    assert_eq!(answer.thread_root.as_ref(), Some(&root.id));

    // Edit, react, pin, unpin, delete.
    let edited = OutgoingMessage {
        text: unique("edited"),
        ..OutgoingMessage::default()
    };
    alice
        .edit_message_with(&a, &ch, &root.id, &edited)
        .await
        .unwrap();
    bob.react(&b, &ch, &root.id, "👍", ReactionAction::Add)
        .await
        .unwrap();
    alice.pin_message(&a, &ch, &root.id).await.unwrap();
    let pinned = alice.list_pinned(&a, &ch).await.unwrap();
    assert!(
        pinned
            .iter()
            .any(|m| m.id == root.id && m.text == edited.text)
    );
    let now = alice.messages(&a, &ch, 20).await.unwrap();
    let m = now.iter().find(|m| m.id == root.id).unwrap();
    assert!(m.edited);
    assert_eq!(m.reactions[0].emoji, "👍");
    assert_eq!(m.reactions[0].count, 1);
    bob.react(&b, &ch, &root.id, "👍", ReactionAction::Remove)
        .await
        .unwrap();
    alice.unpin_message(&a, &ch, &root.id).await.unwrap();
    alice.delete_message(&a, &ch, &root.id).await.unwrap();
    let now = alice.messages(&a, &ch, 20).await.unwrap();
    assert!(now.iter().all(|m| m.id != root.id || m.deleted));

    // Mute and unmute (the server's own "mentions only").
    bob.set_muted(&b, &ch, MuteSetting::Forever).await.unwrap();
    let c = bob.conversations(&b, 50).await.unwrap();
    assert!(c.iter().find(|x| x.id == ch).unwrap().muted);
    bob.set_muted(&b, &ch, MuteSetting::Off).await.unwrap();
    let c = bob.conversations(&b, 50).await.unwrap();
    assert!(!c.iter().find(|x| x.id == ch).unwrap().muted);

    // Status.
    alice.set_presence(&a, Some(Presence::Away)).await.unwrap();
    assert_eq!(alice.presence(&a).await.unwrap(), Presence::Away);
    alice.set_presence(&a, None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs the local Mattermost (scripts/teamserver-integration.sh)"]
async fn people_teams_direct_channels_and_files() {
    let i = instance!();
    let (alice, a) = i.login("alice").await;
    let (bob, b) = i.login("bob").await;
    let people = alice.search_people(&a, "bob", 10).await.unwrap();
    assert!(people.iter().any(|p| p.id.0 == b.0), "{people:?}");

    let spaces = alice.list_spaces(&a).await.unwrap();
    assert!(spaces.iter().any(|s| s.name == "Demo Team"), "{spaces:?}");
    let team = spaces.iter().find(|s| s.name == "Demo Team").unwrap();
    let rooms = alice.space_hierarchy(&a, &team.id, 50).await.unwrap();
    assert!(rooms.iter().any(|r| r.name == "General Talk"));

    // A direct channel, made as the person would in the web interface.
    let raw_a = Raw::login(&i, "alice").await;
    let dm = raw_a
        .call(
            "POST",
            "/channels/direct",
            Some(json!([raw_a.user_id, b.0])),
        )
        .await;
    let dm_id = ConversationId(dm["id"].as_str().unwrap().to_string());
    // (The direct channel of two people is made once; what an earlier run left is read.)
    bob.mark_read(&b, &dm_id).await.unwrap();
    let text = unique("direct hello");
    alice.send_message(&a, &dm_id, &text).await.unwrap();
    let list = bob.conversations(&b, 50).await.unwrap();
    let c = list.iter().find(|c| c.id == dm_id).unwrap();
    assert_eq!(c.kind, ConversationKind::Direct);
    assert!(c.title.to_lowercase().contains("alice"), "{}", c.title);
    assert_eq!(c.unread, 1);
    bob.mark_read(&b, &dm_id).await.unwrap();

    // A file goes up and comes down with the same bytes.
    let bytes = b"synthetic file content\n".to_vec();
    let up = AttachmentUpload {
        name: "note.txt".into(),
        mime: "text/plain".into(),
        size: bytes.len() as u64,
        bytes_source: AttachmentSource::Inline(bytes.clone()),
        voice: None,
    };
    alice.send_attachment(&a, &dm_id, &up).await.unwrap();
    let msgs = bob.messages(&b, &dm_id, 10).await.unwrap();
    let with_file = msgs
        .iter()
        .rev()
        .find(|m| !m.attachment_info.is_empty())
        .unwrap();
    assert_eq!(with_file.attachment_info[0].name, "note.txt");
    let mut s = bob
        .fetch_attachment(&b, &dm_id, &with_file.attachment_info[0].id, 1 << 20)
        .await
        .unwrap();
    let mut got = Vec::new();
    while let Some(chunk) = s.next().await {
        got.extend(chunk.unwrap().data);
    }
    assert_eq!(got, bytes);
}

#[tokio::test]
#[ignore = "needs the local Mattermost (scripts/teamserver-integration.sh)"]
async fn the_event_stream_shows_posts_edits_reactions_deletes_and_typing() {
    let i = instance!();
    let (alice, a) = i.login("alice").await;
    let (bob, b) = i.login("bob").await;
    let ch = town(&alice, &a, &i).await;
    bob.mark_read(&b, &ch).await.unwrap();
    let mut s = bob.events(&b).await.unwrap();
    connected(&mut s).await;

    let text = unique("live post");
    alice.send_message(&a, &ch, &text).await.unwrap();
    let m = until(&mut s, |e| match e {
        Event::Message(m) if m.text == text => Some(m.clone()),
        _ => None,
    })
    .await;
    let count = until(&mut s, |e| match e {
        Event::Unread {
            conversation,
            count,
        } if *conversation == ch => Some(*count),
        _ => None,
    })
    .await;
    assert_eq!(count, 1);

    let edited = OutgoingMessage {
        text: unique("live edit"),
        ..OutgoingMessage::default()
    };
    alice
        .edit_message_with(&a, &ch, &m.id, &edited)
        .await
        .unwrap();
    let e = until(&mut s, |e| match e {
        Event::MessageEdited(x) if x.id == m.id => Some(x.clone()),
        _ => None,
    })
    .await;
    assert_eq!(e.text, edited.text);

    alice
        .react(&a, &ch, &m.id, "👍", ReactionAction::Add)
        .await
        .unwrap();
    let r = until(&mut s, |e| match e {
        Event::ReactionsChanged {
            message, reactions, ..
        } if *message == m.id && !reactions.is_empty() => Some(reactions.clone()),
        _ => None,
    })
    .await;
    assert_eq!(r[0].emoji, "👍");

    let raw_a = Raw::login(&i, "alice").await;
    raw_a
        .call(
            "POST",
            &format!("/users/{}/typing", raw_a.user_id),
            Some(json!({"channel_id": ch.0})),
        )
        .await;
    let typing = until(&mut s, |e| match e {
        Event::Typing {
            conversation,
            active: true,
            ..
        } if *conversation == ch => Some(()),
        _ => None,
    })
    .await;
    let () = typing;

    // A pin is an edit of the post on the wire: the list the interface read changes.
    alice.list_pinned(&a, &ch).await.unwrap();
    bob.list_pinned(&b, &ch).await.unwrap();
    alice.pin_message(&a, &ch, &m.id).await.unwrap();
    let pins = until(&mut s, |e| match e {
        Event::PinsChanged {
            conversation,
            pinned,
        } if *conversation == ch => Some(pinned.clone()),
        _ => None,
    })
    .await;
    assert!(pins.contains(&m.id));
    alice.unpin_message(&a, &ch, &m.id).await.unwrap();

    alice.delete_message(&a, &ch, &m.id).await.unwrap();
    let gone = until(&mut s, |e| match e {
        Event::MessageDeleted { message, .. } => Some(message.clone()),
        _ => None,
    })
    .await;
    assert_eq!(gone, m.id);

    // Read elsewhere: the viewed notice resets the count.
    let again = unique("one more");
    alice.send_message(&a, &ch, &again).await.unwrap();
    let again_msg = until(&mut s, |e| match e {
        Event::Message(m) if m.text == again => Some(m.clone()),
        _ => None,
    })
    .await;
    let raw_b = Raw::login(&i, "bob").await;
    raw_b
        .call(
            "POST",
            "/channels/members/me/view",
            Some(json!({"channel_id": ch.0})),
        )
        .await;
    let zero = until(&mut s, |e| match e {
        Event::Unread {
            conversation,
            count: 0,
        } if *conversation == ch => Some(()),
        _ => None,
    })
    .await;
    let () = zero;

    // Marked unread on another device: the count comes back.
    raw_b
        .call(
            "POST",
            &format!(
                "/users/{}/posts/{}/set_unread",
                raw_b.user_id, again_msg.id.0
            ),
            None,
        )
        .await;
    let back = until(&mut s, |e| match e {
        Event::Unread {
            conversation,
            count,
        } if *conversation == ch && *count > 0 => Some(*count),
        _ => None,
    })
    .await;
    assert!(back >= 1);
    raw_b
        .call(
            "POST",
            "/channels/members/me/view",
            Some(json!({"channel_id": ch.0})),
        )
        .await;
}

/// A byte pipe to the instance that can be cut and kept shut: what happens to a connection
/// when the network goes away, as far as the client can tell.
struct Pipe {
    port: u16,
    state: Arc<Mutex<(bool, Vec<tokio::task::AbortHandle>)>>,
}

impl Pipe {
    async fn start(target_port: u16) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state: Arc<Mutex<(bool, Vec<tokio::task::AbortHandle>)>> = Arc::default();
        let st = state.clone();
        tokio::spawn(async move {
            while let Ok((mut down, _)) = listener.accept().await {
                if st.lock().unwrap().0 {
                    continue; // shut: the connection is dropped at once
                }
                let Ok(mut up) = TcpStream::connect(("127.0.0.1", target_port)).await else {
                    continue;
                };
                let task = tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut down, &mut up).await;
                });
                st.lock().unwrap().1.push(task.abort_handle());
            }
        });
        Self { port, state }
    }

    fn cut(&self) {
        let mut st = self.state.lock().unwrap();
        st.0 = true;
        for h in st.1.drain(..) {
            h.abort();
        }
    }

    fn restore(&self) {
        self.state.lock().unwrap().0 = false;
    }
}

#[tokio::test]
#[ignore = "needs the local Mattermost (scripts/teamserver-integration.sh)"]
async fn after_a_cut_connection_the_missed_posts_come_once_and_none_is_lost() {
    let i = instance!();
    let target: u16 = i.url.rsplit(':').next().unwrap().parse().unwrap();
    let pipe = Pipe::start(target).await;
    let (alice, a) = i.login("alice").await;
    let (bob, b) = i
        .login_at("bob", &format!("https://localhost:{}", pipe.port))
        .await;
    let ch = town(&alice, &a, &i).await;
    bob.mark_read(&b, &ch).await.unwrap();
    let mut s = bob.events(&b).await.unwrap();
    connected(&mut s).await;

    let before = unique("before the cut");
    alice.send_message(&a, &ch, &before).await.unwrap();
    until(&mut s, |e| {
        matches!(e, Event::Message(m) if m.text == before).then_some(())
    })
    .await;

    pipe.cut();
    until(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Reconnecting)).then_some(())
    })
    .await;
    // Posts while bob is cut off, one of them edited and one deleted again.
    let missed: Vec<String> = (0..3).map(|n| unique(&format!("missed {n}"))).collect();
    let mut ids = Vec::new();
    for t in &missed {
        alice.send_message(&a, &ch, t).await.unwrap();
    }
    let list = alice.messages(&a, &ch, 10).await.unwrap();
    for t in &missed {
        ids.push(list.iter().find(|m| &m.text == t).unwrap().id.clone());
    }
    alice.delete_message(&a, &ch, &ids[2]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    pipe.restore();

    let mut seen: Vec<String> = Vec::new();
    let mut deleted: Vec<MessageId> = Vec::new();
    let mut last_count = None;
    // Everything arrives within a bounded time; then a marker post shows the stream is live.
    let marker = unique("marker after the cut");
    let mut marker_sent = false;
    loop {
        let e = next(&mut s).await;
        match e {
            Event::Connection(ConnectionState::Connected) if !marker_sent => {
                marker_sent = true;
                alice.send_message(&a, &ch, &marker).await.unwrap();
            }
            Event::Message(m) => {
                seen.push(m.text.clone());
                if m.text == marker {
                    break;
                }
            }
            Event::MessageDeleted { message, .. } => deleted.push(message),
            Event::Unread {
                conversation,
                count,
            } if conversation == ch => {
                last_count = Some(count);
            }
            _ => {}
        }
    }
    for t in &missed[..2] {
        assert_eq!(seen.iter().filter(|x| *x == t).count(), 1, "{t}: {seen:?}");
    }
    assert_eq!(
        seen.iter().filter(|x| **x == before).count(),
        0,
        "a post seen before the cut is not shown again"
    );
    // The deleted one is either not shown at all or shown once and then deleted.
    let shown = seen.iter().filter(|x| **x == missed[2]).count();
    assert!(
        shown == 0 || deleted.contains(&ids[2]),
        "{seen:?} {deleted:?}"
    );
    assert!(
        last_count.is_some(),
        "the unread count was brought up to date"
    );
}
