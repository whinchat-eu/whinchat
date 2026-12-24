// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Integration tests against the local Synapse test instance
//! (`scripts/matrix-instance.sh`; run all with `sh scripts/matrix-integration.sh`).
//! Ignored by default; without the instance's env file they skip. They trust
//! only the instance's generated CA.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use futures::StreamExt;
use whinchat_backend_matrix::MatrixBackend;
use whinchat_backend_matrix::test_support::{TestFactory, backend};
use whinchat_protocol::{
    AccountId, AccountKind, AttachmentSource, AttachmentUpload, Backend, BackendFactory, BoxStream,
    CallEvent, CallId, CallKind, CallSecurity, CallSignal, ConnectionState, Conversation,
    ConversationId, ConversationKind, ErrorKind, Event, Mention, MuteSetting, OutgoingMessage,
    Presence, PrivacySettings, ReactionAction, RemoteEvent, SecurityPolicy, SignInMethod,
    Verification, VerificationState, option,
};

struct Instance {
    url: String,
    ca: Vec<u8>,
    users: HashMap<String, (String, String, String)>,
}

/// The instance's settings, or `None` (the test skips) without its env file.
fn instance() -> Option<Instance> {
    let path = std::env::var_os("WHINCHAT_MATRIX_ENV").map_or_else(
        || {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/matrix-instance/matrix.env")
        },
        Into::into,
    );
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("skipped: no Matrix test instance env file");
        return None;
    };
    let vars: HashMap<&str, &str> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .collect();
    let ca = std::fs::read(vars.get("WHINCHAT_MATRIX_CA")?).ok()?;
    // erin (the key backup test) is optional: an older instance has none.
    let users = ["alice", "bob", "carol", "dave", "erin"]
        .into_iter()
        .filter_map(|u| {
            let k = u.to_uppercase();
            let get = |f: &str| {
                vars.get(format!("WHINCHAT_MATRIX_{k}_{f}").as_str())
                    .map(|v| (*v).to_string())
            };
            Some((u.to_string(), (get("USER")?, get("PASSWORD")?, get("ID")?)))
        })
        .collect::<HashMap<_, _>>();
    if users.len() < 4 {
        return None;
    }
    Some(Instance {
        url: (*vars.get("WHINCHAT_MATRIX_URL")?).to_string(),
        ca,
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

fn scratch(what: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "matrix-it-{what}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

impl Instance {
    fn backend(&self, profile: &str, policy: SecurityPolicy) -> MatrixBackend {
        backend(
            profile,
            &self.url,
            policy,
            Some(&self.ca),
            Some(scratch(profile)),
        )
        .unwrap()
    }

    /// A signed-in backend for alice or bob.
    async fn login(&self, name: &str) -> (MatrixBackend, AccountId) {
        let b = self.backend(&format!("it-{name}"), SecurityPolicy::default());
        let (user, pw, _) = &self.users[name];
        let acc = b
            .sign_in_with_password(user, pw, AccountKind::Personal)
            .await
            .unwrap();
        (b, acc.id)
    }

    async fn alice(&self) -> (MatrixBackend, AccountId) {
        self.login("alice").await
    }

    async fn bob(&self) -> (MatrixBackend, AccountId) {
        self.login("bob").await
    }

    fn id(&self, name: &str) -> AccountId {
        AccountId(self.users[name].2.clone())
    }
}

fn unique(what: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!("{what} {}-{}", std::process::id(), t.as_nanos())
}

async fn room(b: &MatrixBackend, me: &AccountId, title: &str) -> ConversationId {
    let list = b.conversations(me, 100).await.unwrap();
    list.into_iter()
        .find(|c| c.title == title)
        .unwrap_or_else(|| panic!("no room {title}"))
        .id
}

async fn wait_for(s: &mut BoxStream<'static, Event>, mut f: impl FnMut(&Event) -> bool) -> Event {
    tokio::time::timeout(Duration::from_secs(60), async {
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

/// Starts the event stream and waits until the first sync is done.
async fn stream(b: &MatrixBackend, me: &AccountId) -> BoxStream<'static, Event> {
    let mut s = b.events(me).await.unwrap();
    wait_for(&mut s, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    s
}

fn text_event(text: &str) -> impl FnMut(&Event) -> bool + '_ {
    move |e| matches!(e, Event::Message(m) if m.text == text)
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn sign_in_and_out() {
    let i = instance!();
    let b = i.backend("it-login", SecurityPolicy::default());
    let (user, pw, id) = i.users["alice"].clone();
    assert!(b.accounts().await.unwrap().is_empty());
    // The browser and device-code methods are not offered.
    let e = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    let e = b
        .sign_in_with_password(&user, "not the password", AccountKind::Personal)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied);
    assert!(!e.message().contains("not the password"));
    let acc = b
        .sign_in_with_password(&user, &pw, AccountKind::Personal)
        .await
        .unwrap();
    assert_eq!(
        (acc.id.0.as_str(), acc.display_name.as_str()),
        (id.as_str(), "Demo alice")
    );
    assert_eq!(b.accounts().await.unwrap(), vec![acc.clone()]);
    // A second sign-in on the same instance is refused.
    assert_eq!(
        b.sign_in_with_password(&user, &pw, AccountKind::Personal)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Conflict
    );
    let caps = b.capabilities();
    assert!(caps.password_sign_in && caps.device_verification && caps.edit_messages);
    b.sign_out(&acc.id).await.unwrap();
    assert!(b.accounts().await.unwrap().is_empty());
    assert!(
        b.conversations(&acc.id, 5)
            .await
            .unwrap_err()
            .needs_sign_in()
    );
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn rooms_and_history() {
    let i = instance!();
    let (a, me) = i.alice().await;
    let list = a.conversations(&me, 100).await.unwrap();
    let kind = |t: &str| list.iter().find(|c| c.title == t).unwrap().kind;
    assert_eq!(kind("Demo Group"), ConversationKind::Group);
    assert_eq!(kind("Demo direct"), ConversationKind::Direct);
    assert_eq!(kind("Demo Secret"), ConversationKind::Group);
    assert!(
        list.windows(2)
            .all(|w| w[0].last_activity_ms >= w[1].last_activity_ms)
    );
    assert_eq!(a.conversations(&me, 1).await.unwrap().len(), 1);
    // The same rooms in pages of one, from the local store (paging and title search).
    let mut paged = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let p = a
            .conversations_page(&me, cursor.as_deref(), 1)
            .await
            .unwrap();
        paged.extend(p.conversations.into_iter().map(|c| c.id));
        cursor = p.next;
        if cursor.is_none() || paged.len() > list.len() {
            break;
        }
    }
    assert_eq!(paged, list.iter().map(|c| c.id.clone()).collect::<Vec<_>>());
    let found = a.search_conversations(&me, "demo secret", 5).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "Demo Secret");
    // A room without encryption says so; the encrypted one is checked in the
    // verification test.
    let sec = a
        .security(&me, Some(&room(&a, &me, "Demo Group").await))
        .await
        .unwrap();
    assert!(!sec.end_to_end.enabled);
    assert_eq!(sec.end_to_end.verification, Verification::NotApplicable);

    // Other tests keep adding to "Demo Group", so the seed messages fall out of
    // the newest page: send three and look for those at its end.
    let g = room(&a, &me, "Demo Group").await;
    let sent = [
        unique("history one"),
        unique("history two"),
        unique("history three"),
    ];
    for t in &sent {
        a.send_message(&me, &g, t).await.unwrap();
    }
    let m = a.messages(&me, &g, 50).await.unwrap();
    let texts: Vec<&str> = m.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts[texts.len() - 3..], [&*sent[0], &*sent[1], &*sent[2]]);
    let last = &m[m.len() - 3];
    assert!(last.from_me && last.sender.name == "Demo alice");
    assert!(m.windows(2).all(|w| w[0].sent_at_ms <= w[1].sent_at_ms));
    assert_eq!(a.messages(&me, &g, 2).await.unwrap().len(), 2);
    let preview = list.iter().find(|c| c.id == g).unwrap().preview.clone();
    assert!(preview.is_some());
    // Unknown conversation and wrong account.
    assert_eq!(
        a.messages(&me, &ConversationId("!nope:localhost".into()), 5)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        a.conversations(&AccountId("@other:localhost".into()), 5)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn send_receive_reply_and_mention() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let g = room(&a, &ame, "Demo Group").await;
    let gb = room(&b, &bme, "Demo Group").await;
    assert_eq!(g, gb);
    let mut sa = stream(&a, &ame).await;
    let mut sb = stream(&b, &bme).await;

    let ping = unique("ping");
    b.send_message(&bme, &g, &ping).await.unwrap();
    let Event::Message(m) = wait_for(&mut sa, text_event(&ping)).await else {
        unreachable!()
    };
    assert_eq!((m.sender.name.as_str(), m.from_me), ("Demo bob", false));
    assert_eq!(m.conversation, g);
    // bob's own message comes back to him as his.
    let Event::Message(own) = wait_for(&mut sb, text_event(&ping)).await else {
        unreachable!()
    };
    assert!(own.from_me);

    let answer = unique("pong");
    a.send_message_with(
        &ame,
        &g,
        &OutgoingMessage {
            text: format!("{answer} Demo bob"),
            reply_to: Some(m.id.clone()),
            mentions: vec![Mention {
                start: answer.chars().count() + 1,
                len: 8,
                account_or_user_id: i.id("bob"),
            }],
            format: None,
        },
    )
    .await
    .unwrap();
    let Event::Message(r) = wait_for(
        &mut sb,
        |e| matches!(e, Event::Message(m) if m.text.starts_with(&answer)),
    )
    .await
    else {
        unreachable!()
    };
    let q = r.reply_to.expect("a reply");
    assert_eq!(q.id, m.id);
    assert_eq!(q.sender_name.as_deref(), Some("Demo bob"));
    assert!(q.preview.unwrap().starts_with("ping "));
    assert_eq!(r.mentions.len(), 1);
    assert_eq!(r.mentions[0].account_or_user_id, i.id("bob"));
    // Bad requests.
    assert_eq!(
        a.send_message(&ame, &g, "  ").await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let outside = OutgoingMessage {
        text: "x".into(),
        mentions: vec![Mention {
            start: 5,
            len: 3,
            account_or_user_id: i.id("bob"),
        }],
        ..OutgoingMessage::default()
    };
    assert_eq!(
        a.send_message_with(&ame, &g, &outside)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn mute_and_mark_unread_are_kept_on_the_server() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let g = room(&a, &ame, "Demo Group").await;
    let _events = stream(&a, &ame).await;
    // Polls the list until the room shows what is asked (the push rule and the account
    // data come back with the next sync).
    async fn until(
        a: &MatrixBackend,
        me: &AccountId,
        g: &ConversationId,
        ok: fn(&Conversation) -> bool,
    ) {
        for _ in 0..80 {
            let list = a.conversations(me, 100).await.unwrap();
            if list.iter().any(|c| c.id == *g && ok(c)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        panic!("the room never showed the change");
    }
    a.set_muted(&ame, &g, MuteSetting::Forever).await.unwrap();
    until(&a, &ame, &g, |c| c.muted).await;
    a.set_muted(&ame, &g, MuteSetting::Off).await.unwrap();
    until(&a, &ame, &g, |c| !c.muted).await;
    // A mute with a time is a mute for good on Matrix; the caller takes it back.
    a.set_muted(&ame, &g, MuteSetting::Until(u64::MAX))
        .await
        .unwrap();
    until(&a, &ame, &g, |c| c.muted).await;
    a.set_muted(&ame, &g, MuteSetting::Off).await.unwrap();

    a.mark_unread(&ame, &g, true).await.unwrap();
    until(&a, &ame, &g, |c| c.unread >= 1).await;
    // Reading it takes the mark back.
    a.mark_read(&ame, &g).await.unwrap();
    until(&a, &ame, &g, |c| c.unread == 0).await;
}

/// A mark taken back right after it was set, before any sync brought it back, is taken back
/// on the server too (read there directly).
#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn a_mark_taken_back_at_once_is_gone_on_the_server() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let g = room(&a, &ame, "Demo Group").await;
    a.mark_unread(&ame, &g, true).await.unwrap();
    a.mark_unread(&ame, &g, false).await.unwrap();
    let http = raw_http(&i);
    let token = raw_login(&i, &http, "alice").await;
    let flag: serde_json::Value = http
        .get(format!(
            "{}/_matrix/client/v3/user/{}/rooms/{}/account_data/m.marked_unread",
            i.url,
            path_part(&ame.0),
            path_part(&g.0)
        ))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(flag["unread"], false, "{flag}");
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn edit_redact_and_react() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let g = room(&a, &ame, "Demo Group").await;
    let mut sa = stream(&a, &ame).await;
    let mut sb = stream(&b, &bme).await;

    let first = unique("draft");
    a.send_message(&ame, &g, &first).await.unwrap();
    let Event::Message(m) = wait_for(&mut sb, text_event(&first)).await else {
        unreachable!()
    };

    let second = unique("final");
    a.edit_message(&ame, &g, &m.id, &second, &[]).await.unwrap();
    let Event::MessageEdited(e) = wait_for(&mut sb, |e| matches!(e, Event::MessageEdited(_))).await
    else {
        unreachable!()
    };
    assert_eq!(
        (e.id.clone(), e.text.as_str(), e.edited),
        (m.id.clone(), second.as_str(), true)
    );
    // Someone else's message cannot be edited.
    assert_eq!(
        b.edit_message(&bme, &g, &m.id, "mine now", &[])
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );

    b.react(&bme, &g, &m.id, "👍", ReactionAction::Add)
        .await
        .unwrap();
    let Event::ReactionsChanged { reactions, .. } =
        wait_for(&mut sa, |e| matches!(e, Event::ReactionsChanged { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(
        (
            reactions[0].emoji.as_str(),
            reactions[0].count,
            reactions[0].mine
        ),
        ("👍", 1, false)
    );
    // The reaction can only be taken back once bob's own sync has brought it in.
    wait_for(
        &mut sb,
        |e| matches!(e, Event::ReactionsChanged { reactions, .. } if reactions.iter().any(|r| r.mine)),
    )
    .await;
    // The history shows the edit and the reaction.
    let hist = a.messages(&ame, &g, 20).await.unwrap();
    let h = hist.iter().find(|x| x.id == m.id).unwrap();
    assert_eq!(
        (h.text.as_str(), h.edited, h.reactions.len()),
        (second.as_str(), true, 1)
    );
    b.react(&bme, &g, &m.id, "👍", ReactionAction::Remove)
        .await
        .unwrap();
    let Event::ReactionsChanged { reactions, .. } = wait_for(
        &mut sa,
        |e| matches!(e, Event::ReactionsChanged { reactions, .. } if reactions.is_empty()),
    )
    .await
    else {
        unreachable!()
    };
    assert!(reactions.is_empty());

    a.delete_message(&ame, &g, &m.id).await.unwrap();
    let Event::MessageDeleted { message, .. } =
        wait_for(&mut sb, |e| matches!(e, Event::MessageDeleted { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(message, m.id);
    let hist = b.messages(&bme, &g, 20).await.unwrap();
    let h = hist.iter().find(|x| x.id == m.id).unwrap();
    assert!(h.deleted && h.text.is_empty());
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn encrypted_room_round_trip_and_verification() {
    let i = instance!();
    let (a, ame) = i.login("carol").await;
    let (b, bme) = i.login("dave").await;
    let secret = room(&a, &ame, "Demo Secret").await;
    let mut sa = stream(&a, &ame).await;
    let mut sb = stream(&b, &bme).await;

    // Encrypted at rest and in transit; the keys of bob are not verified yet.
    let sec = a.security(&ame, Some(&secret)).await.unwrap();
    assert!(sec.transport.secure && sec.transport.tls_version.as_deref() == Some("TLS 1.3"));
    assert!(sec.end_to_end.enabled);
    assert_eq!(sec.end_to_end.method.as_deref(), Some("Megolm/Olm"));
    assert_eq!(sec.end_to_end.verification, Verification::Unverified);

    let hello = unique("secret hello");
    a.send_message(&ame, &secret, &hello).await.unwrap();
    let Event::Message(m) = wait_for(&mut sb, text_event(&hello)).await else {
        unreachable!()
    };
    assert_eq!(
        (m.sender.name.as_str(), m.conversation.clone()),
        ("Demo carol", secret.clone())
    );
    let back = unique("secret back");
    b.send_message(&bme, &secret, &back).await.unwrap();
    wait_for(&mut sa, text_event(&back)).await;
    // The history of an encrypted room is readable by both.
    let hist = b.messages(&bme, &secret, 10).await.unwrap();
    assert!(hist.iter().any(|x| x.text == hello) && hist.iter().any(|x| x.text == back));

    // The member list shows dave with unverified keys, the own account not.
    let members = a.list_members(&ame, &secret).await.unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].person.id, bme);
    assert_eq!(members[0].verification, Verification::Unverified);
    // Emoji verification of alice and bob.
    let id = a.start_verification(&ame, &bme).await.unwrap();
    let ev = wait_for(
        &mut sb,
        |e| matches!(e, Event::Verification(v) if v.state == VerificationState::Requested),
    )
    .await;
    let Event::Verification(req) = ev else {
        unreachable!()
    };
    assert_eq!(
        (req.id.clone(), req.with.clone()),
        (id.clone(), ame.clone())
    );
    b.accept_verification(&bme, &id).await.unwrap();
    let Event::Verification(ea) = wait_for(&mut sa, |e| {
        matches!(e, Event::Verification(v) if matches!(v.state, VerificationState::EmojisReady(_)))
    })
    .await
    else {
        unreachable!()
    };
    let Event::Verification(eb) = wait_for(&mut sb, |e| {
        matches!(e, Event::Verification(v) if matches!(v.state, VerificationState::EmojisReady(_)))
    })
    .await
    else {
        unreachable!()
    };
    let (VerificationState::EmojisReady(xa), VerificationState::EmojisReady(xb)) =
        (ea.state, eb.state)
    else {
        unreachable!()
    };
    assert_eq!(xa.len(), 7);
    assert_eq!(xa, xb);
    assert_eq!(a.verification_emojis(&ame, &id).await.unwrap(), xa);
    a.confirm_verification(&ame, &id, true).await.unwrap();
    b.confirm_verification(&bme, &id, true).await.unwrap();
    wait_for(
        &mut sa,
        |e| matches!(e, Event::Verification(v) if v.state == VerificationState::Done),
    )
    .await;
    wait_for(
        &mut sb,
        |e| matches!(e, Event::Verification(v) if v.state == VerificationState::Done),
    )
    .await;
    // The signature of dave's keys is uploaded and read back a moment later.
    let mut seen = Verification::Unverified;
    for _ in 0..40 {
        seen = a
            .security(&ame, Some(&secret))
            .await
            .unwrap()
            .end_to_end
            .verification;
        if seen == Verification::Verified {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(seen, Verification::Verified);
    let members = a.list_members(&ame, &secret).await.unwrap();
    assert_eq!(members[0].verification, Verification::Verified);
    // Unknown verification ids.
    let nope = whinchat_protocol::VerificationId("nope".into());
    assert_eq!(
        a.cancel_verification(&ame, &nope).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn the_key_backup_is_opt_in_and_restores_on_a_second_device() {
    use whinchat_protocol::{KeyBackupState, RecoveryKey};
    let i = instance!();
    if !i.users.contains_key("erin") {
        eprintln!("skipped: the instance has no user erin (run `down`, `up`)");
        return;
    }
    let (a, ame) = i.login("erin").await;
    assert!(a.capabilities().key_backup);
    // Nothing is backed up until the person asks.
    assert_eq!(
        a.key_backup_state(&ame).await.unwrap(),
        KeyBackupState::Disabled
    );
    let key = a.enable_key_backup(&ame).await.unwrap();
    assert!(key.expose().len() > 20);
    assert!(!format!("{key:?}").contains(key.expose()));
    assert_eq!(
        a.key_backup_state(&ame).await.unwrap(),
        KeyBackupState::Enabled
    );
    // A second backup would replace the first: refused.
    assert_eq!(
        a.enable_key_backup(&ame).await.unwrap_err().kind(),
        ErrorKind::Conflict
    );

    // A new device lacks the secrets until the recovery key restores them.
    let b = i.backend("it-erin-2", SecurityPolicy::default());
    let (user, pw, _) = &i.users["erin"];
    b.sign_in_with_password(user, pw, AccountKind::Personal)
        .await
        .unwrap();
    // The event stream keeps the sync running (and the recovery state fresh).
    let _events = stream(&b, &ame).await;
    let mut state = KeyBackupState::Unknown;
    for _ in 0..40 {
        state = b.key_backup_state(&ame).await.unwrap();
        if state == KeyBackupState::Incomplete {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(state, KeyBackupState::Incomplete);
    let wrong =
        RecoveryKey::new("EsTc 1234 5678 9abc def0 1234 5678 9abc def0 1234 5678 9abc".into());
    assert_eq!(
        b.restore_key_backup(&ame, &wrong).await.unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        b.restore_key_backup(&ame, &RecoveryKey::new(String::new()))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    b.restore_key_backup(&ame, &key).await.unwrap();
    assert_eq!(
        b.key_backup_state(&ame).await.unwrap(),
        KeyBackupState::Enabled
    );
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn a_verification_can_be_declined() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let mut sa = stream(&a, &ame).await;
    let mut sb = stream(&b, &bme).await;
    let id = a.start_verification(&ame, &bme).await.unwrap();
    wait_for(
        &mut sb,
        |e| matches!(e, Event::Verification(v) if v.state == VerificationState::Requested),
    )
    .await;
    b.cancel_verification(&bme, &id).await.unwrap();
    wait_for(&mut sa, |e| matches!(e, Event::Verification(v) if matches!(v.state, VerificationState::Cancelled { .. }))).await;
    // A cancelled flow is no longer followed (verify.rs finishes it): it is gone, not pending.
    assert_eq!(
        a.verification_emojis(&ame, &id).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn unread_counts_and_mark_read() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let g = room(&a, &ame, "Demo Group").await;
    let mut sa = stream(&a, &ame).await;
    let before = a
        .conversations(&ame, 50)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == g)
        .unwrap()
        .unread;
    for n in 0..2 {
        b.send_message(&bme, &g, &unique(&format!("unread {n}")))
            .await
            .unwrap();
    }
    let want = before + 2;
    let Event::Unread { count, .. } = wait_for(
        &mut sa,
        |e| matches!(e, Event::Unread { conversation, count } if *conversation == g && *count >= want),
    )
    .await
    else {
        unreachable!()
    };
    assert!(count >= want);
    // Read receipts are off by default (private receipt): the unread count
    // still goes to zero.
    a.mark_read(&ame, &g).await.unwrap();
    wait_for(
        &mut sa,
        |e| matches!(e, Event::Unread { conversation, count: 0 } if *conversation == g),
    )
    .await;
    let now = a.conversations(&ame, 50).await.unwrap();
    assert_eq!(now.iter().find(|c| c.id == g).unwrap().unread, 0);
    // With read receipts allowed the public receipt works as well.
    a.set_privacy(
        &ame,
        &PrivacySettings {
            read_receipts: true,
            ..PrivacySettings::default()
        },
    )
    .await
    .unwrap();
    b.send_message(&bme, &g, &unique("again")).await.unwrap();
    wait_for(
        &mut sa,
        |e| matches!(e, Event::Unread { conversation, count } if *conversation == g && *count > 0),
    )
    .await;
    a.mark_read(&ame, &g).await.unwrap();
    wait_for(
        &mut sa,
        |e| matches!(e, Event::Unread { conversation, count: 0 } if *conversation == g),
    )
    .await;
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn typing_is_reported() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let g = room(&a, &ame, "Demo Group").await;
    let mut sa = stream(&a, &ame).await;
    // bob types: the trait has no outgoing typing, so use the client API.
    let (_, pw, bob_id) = i.users["bob"].clone();
    let http = reqwest::Client::builder()
        .add_root_certificate(reqwest::Certificate::from_pem(&i.ca).unwrap())
        .no_proxy()
        .build()
        .unwrap();
    let login: serde_json::Value = http
        .post(format!("{}/_matrix/client/v3/login", i.url))
        .json(&serde_json::json!({"type": "m.login.password",
            "identifier": {"type": "m.id.user", "user": "bob"}, "password": pw}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = login["access_token"].as_str().unwrap().to_string();
    let url = format!(
        "{}/_matrix/client/v3/rooms/{}/typing/{}",
        i.url,
        g.0.replace('!', "%21").replace(':', "%3A"),
        bob_id.replace('@', "%40").replace(':', "%3A")
    );
    for (typing, active) in [(true, true), (false, false)] {
        let body = if typing {
            serde_json::json!({"typing": true, "timeout": 10000})
        } else {
            serde_json::json!({"typing": false})
        };
        let r = http
            .put(&url)
            .bearer_auth(&token)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success());
        let Event::Typing {
            sender,
            conversation,
            ..
        } = wait_for(
            &mut sa,
            |e| matches!(e, Event::Typing { active: a, .. } if *a == active),
        )
        .await
        else {
            unreachable!()
        };
        assert_eq!(
            (sender.name.as_str(), conversation),
            ("Demo bob", g.clone())
        );
    }
    let _ = http
        .post(format!("{}/_matrix/client/v3/logout", i.url))
        .bearer_auth(&token)
        .json(&serde_json::json!({}))
        .send()
        .await;
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn attachments_up_and_down() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let mut sb = stream(&b, &bme).await;
    for title in ["Demo Group", "Demo Secret"] {
        let g = room(&a, &ame, title).await;
        // A small file inline.
        let small: Vec<u8> = (0..5000u32).map(|n| (n % 251) as u8).collect();
        let name = format!("small-{}.bin", std::process::id());
        a.send_attachment(
            &ame,
            &g,
            &AttachmentUpload {
                voice: None,
                name: name.clone(),
                mime: "application/octet-stream".into(),
                size: small.len() as u64,
                bytes_source: AttachmentSource::Inline(small.clone()),
            },
        )
        .await
        .unwrap();
        let Event::Message(m) = wait_for(
            &mut sb,
            |e| matches!(e, Event::Message(m) if m.attachments == [name.clone()]),
        )
        .await
        else {
            unreachable!()
        };
        let att = &m.attachment_info[0];
        assert_eq!(
            (att.size, att.mime.as_str()),
            (Some(5000), "application/octet-stream")
        );
        let got = download(&b, &bme, &g, &att.id, u64::MAX).await.unwrap();
        assert_eq!(got, small, "{title}");

        // A larger file by path from the staging folder, several chunks.
        let big: Vec<u8> = (0..200_000u32).map(|n| (n % 253) as u8).collect();
        let dir = a.staging_dir().expect("a staging folder");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("big.bin");
        std::fs::write(&file, &big).unwrap();
        let bigname = format!("big-{}.bin", std::process::id());
        a.send_attachment(
            &ame,
            &g,
            &AttachmentUpload {
                voice: None,
                name: bigname.clone(),
                mime: String::new(),
                size: big.len() as u64,
                bytes_source: AttachmentSource::Path(file.to_string_lossy().into_owned()),
            },
        )
        .await
        .unwrap();
        let Event::Message(m) = wait_for(
            &mut sb,
            |e| matches!(e, Event::Message(m) if m.attachments == [bigname.clone()]),
        )
        .await
        else {
            unreachable!()
        };
        let id = &m.attachment_info[0].id;
        assert_eq!(download(&b, &bme, &g, id, u64::MAX).await.unwrap(), big);
        // The caller's limit applies before anything moves.
        let e = b.fetch_attachment(&bme, &g, id, 1000).await.err().unwrap();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        // The message in the history carries the file as well.
        let hist = b.messages(&bme, &g, 10).await.unwrap();
        assert!(hist.iter().any(|x| x.attachments == [bigname.clone()]));
    }
}

async fn download(
    b: &MatrixBackend,
    me: &AccountId,
    conv: &ConversationId,
    id: &whinchat_protocol::AttachmentId,
    max: u64,
) -> Result<Vec<u8>, whinchat_protocol::Error> {
    let mut s = b.fetch_attachment(me, conv, id, max).await?;
    let mut out = Vec::new();
    while let Some(c) = s.next().await {
        let c = c?;
        assert_eq!(c.offset, out.len() as u64);
        assert!(c.data.len() <= whinchat_protocol::CHUNK_BYTES);
        out.extend_from_slice(&c.data);
    }
    Ok(out)
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn uploads_stay_inside_the_staging_folder() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let g = room(&a, &ame, "Demo Group").await;
    let dir = a.staging_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let outside = scratch("outside").join("secret.txt");
    std::fs::write(&outside, b"not for upload").unwrap();
    let upload = |path: &std::path::Path, size: u64| AttachmentUpload {
        voice: None,
        name: "x.txt".into(),
        mime: "text/plain".into(),
        size,
        bytes_source: AttachmentSource::Path(path.to_string_lossy().into_owned()),
    };
    let kind = |r: Result<(), whinchat_protocol::Error>| r.unwrap_err().kind();
    assert_eq!(
        kind(a.send_attachment(&ame, &g, &upload(&outside, 14)).await),
        ErrorKind::PermissionDenied
    );
    // A link inside the folder that points out of it.
    #[cfg(unix)]
    {
        let link = dir.join("link.txt");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert_eq!(
            kind(a.send_attachment(&ame, &g, &upload(&link, 14)).await),
            ErrorKind::PermissionDenied
        );
    }
    assert_eq!(
        kind(
            a.send_attachment(&ame, &g, &upload(&dir.join("../../x"), 1))
                .await
        ),
        ErrorKind::PermissionDenied
    );
    // Over the limit: refused before anything is read.
    let over = AttachmentUpload {
        voice: None,
        size: a.capabilities().max_attachment_bytes + 1,
        ..upload(&outside, 0)
    };
    assert_eq!(
        kind(a.send_attachment(&ame, &g, &over).await),
        ErrorKind::InvalidInput
    );
    let bad_name = AttachmentUpload {
        voice: None,
        name: "../evil".into(),
        ..upload(&outside, 14)
    };
    assert_eq!(
        kind(a.send_attachment(&ame, &g, &bad_name).await),
        ErrorKind::InvalidInput
    );
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn the_policy_blocks_plain_http() {
    let i = instance!();
    // http:// without the policy's permission: refused before anything is sent.
    let http_url = i.url.replacen("https://", "http://", 1);
    let e =
        MatrixBackend::with_server("it-http", &http_url, SecurityPolicy::default()).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
    // Allowed by the policy it builds, but a TLS port does not speak http.
    let lax = SecurityPolicy {
        allow_unprotected: true,
        ..SecurityPolicy::default()
    };
    let b = backend("it-http", &http_url, lax, Some(&i.ca), None).unwrap();
    let (user, pw, _) = &i.users["alice"];
    let e = b
        .sign_in_with_password(user, pw, AccountKind::Personal)
        .await
        .unwrap_err();
    assert!(
        matches!(e.kind(), ErrorKind::Network | ErrorKind::Service),
        "{e:?}"
    );
    // The data sheet lists exactly the homeserver.
    let sheet = b.data_sheet();
    assert!(sheet.lists("localhost") && !sheet.lists("matrix.org"));
    assert!(sheet.flows.iter().all(|f| !f.third_party));
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn transport_security_is_reported_and_enforced() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let info = a.security(&ame, None).await.unwrap();
    assert!(info.transport.secure);
    assert_eq!(info.transport.tls_version.as_deref(), Some("TLS 1.3"));
    assert!(info.transport.key_exchange.is_some());
    assert_eq!(info.transport.host, "localhost");
    let quantum = SecurityPolicy {
        require_quantum_safe: true,
        ..SecurityPolicy::default()
    };
    a.set_security_policy(&ame, &quantum).await.unwrap();
    let r = a.conversations(&ame, 5).await;
    if info.transport.post_quantum {
        assert!(r.is_ok());
    } else {
        assert_eq!(r.unwrap_err().kind(), ErrorKind::InsecureConnection);
    }
    a.set_security_policy(&ame, &SecurityPolicy::default())
        .await
        .unwrap();
    assert!(a.conversations(&ame, 5).await.is_ok());
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn presence_follows_the_privacy_settings() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    // Until the settings arrive the backend is restrictive: no presence.
    assert_eq!(
        a.set_presence(&ame, Some(Presence::Available))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );
    a.set_privacy(&ame, &PrivacySettings::default())
        .await
        .unwrap();
    // What reads back is the server's business: Synapse counts a syncing user as
    // online whatever was set (it flips the state back on its own schedule), so
    // only that every state is accepted and the answer is a known state is checked.
    for p in [Presence::Offline, Presence::Away, Presence::Available] {
        a.set_presence(&ame, Some(p)).await.unwrap();
        assert_ne!(a.presence(&ame).await.unwrap(), Presence::Unknown);
    }
    let mut off = PrivacySettings::default();
    off.disabled_features.insert("presence".into());
    a.set_privacy(&ame, &off).await.unwrap();
    assert_eq!(
        a.set_presence(&ame, None).await.unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
}

/// A sync that does not say otherwise marks the account online (`set_presence` of `/sync`), so
/// while presence is off (as it is until the interface's settings arrive) every sync must ask
/// the homeserver to keep the account offline. Other sessions of alice from earlier tests may
/// still count as online, so the check is that this session's syncs do not move alice's last
/// activity, which a sync that marks her online does.
#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn presence_off_keeps_a_syncing_account_offline_for_others() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let g = room(&a, &ame, "Demo Group").await;
    let http = raw_http(&i);
    let token = raw_login(&i, &http, "bob").await;
    // When alice was last active as bob sees it, in milliseconds since the epoch.
    let last_active = || async {
        let status: serde_json::Value = http
            .get(format!(
                "{}/_matrix/client/v3/presence/{}/status",
                i.url,
                path_part(&ame.0)
            ))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        status["last_active_ago"]
            .as_u64()
            .map(|ago| i64::try_from(now).unwrap() - i64::try_from(ago).unwrap())
    };
    let before = last_active().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut sa = stream(&a, &ame).await;
    // Messages that alice's syncs bring: sync requests ran.
    for what in ["presence-off", "presence-off again"] {
        let ping = unique(what);
        b.send_message(&bme, &g, &ping).await.unwrap();
        wait_for(&mut sa, text_event(&ping)).await;
    }
    let after = last_active().await;
    let moved = match (before, after) {
        (Some(x), Some(y)) => y - x > 1_500,
        (None, Some(_)) => true,
        _ => false,
    };
    assert!(
        !moved,
        "alice's syncs marked her active: {before:?} -> {after:?}"
    );
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn people_are_found_by_name() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let found = a.search_people(&ame, "bob", 5).await.unwrap();
    assert!(
        found
            .iter()
            .any(|p| p.id == i.id("bob") && p.display_name == "Demo bob")
    );
    assert!(a.search_people(&ame, "  ", 5).await.unwrap().is_empty());
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn a_restarted_instance_finds_its_sign_in() {
    let i = instance!();
    let dir = scratch("restart");
    let f = TestFactory::new(dir.clone(), Some(&i.ca)).unwrap();
    let mut opts = std::collections::BTreeMap::new();
    opts.insert(option::SERVER.to_string(), i.url.clone());
    let (user, pw, id) = i.users["alice"].clone();
    let first = f.create_with("acct-1", &opts).unwrap();
    let acc = first
        .sign_in_with_password(&user, &pw, AccountKind::Personal)
        .await
        .unwrap();
    assert_eq!(acc.id.0, id);
    assert!(f.has_sign_in("acct-1"));
    assert_eq!(f.profiles(), ["acct-1"]);
    assert!(f.profile_file("acct-1").exists());
    assert!(f.store_dir("acct-1").exists());
    // The profile file holds the server address and nothing else.
    let text = std::fs::read_to_string(f.profile_file("acct-1")).unwrap();
    assert!(!text.contains("token") && !text.contains(&pw), "{text}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(f.profile_file("acct-1"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let before = first.conversations(&acc.id, 10).await.unwrap().len();
    drop(first);

    // A new instance of the same profile: no server option, no password.
    let second = f.create("acct-1").unwrap();
    assert_eq!(second.accounts().await.unwrap()[0].id.0, id);
    assert_eq!(
        second.conversations(&acc.id, 10).await.unwrap().len(),
        before
    );

    // Another profile does not see it.
    let other = f.create_with("acct-2", &opts).unwrap();
    assert!(other.accounts().await.unwrap().is_empty());

    f.remove_profile("acct-1").unwrap();
    assert!(!f.has_sign_in("acct-1") && f.profiles().is_empty());
    assert!(!f.store_dir("acct-1").exists());
    f.remove_profile("acct-1").unwrap(); // nothing stored is no error
}

// ---- own devices, spaces and single sign-on ---------------------------------

fn raw_http(i: &Instance) -> reqwest::Client {
    reqwest::Client::builder()
        .add_root_certificate(reqwest::Certificate::from_pem(&i.ca).unwrap())
        .no_proxy()
        .build()
        .unwrap()
}

/// A raw password login (a second session the backend does not know about).
async fn raw_login(i: &Instance, http: &reqwest::Client, name: &str) -> String {
    let (user, pw, _) = &i.users[name];
    let login: serde_json::Value = http
        .post(format!("{}/_matrix/client/v3/login", i.url))
        .json(&serde_json::json!({"type": "m.login.password",
            "identifier": {"type": "m.id.user", "user": user}, "password": pw}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    login["access_token"].as_str().unwrap().to_string()
}

fn path_part(s: &str) -> String {
    s.replace('!', "%21")
        .replace('#', "%23")
        .replace(':', "%3A")
        .replace('@', "%40")
}

/// Creates a room (a space with `space`) and returns its id.
async fn raw_room(
    i: &Instance,
    http: &reqwest::Client,
    token: &str,
    name: &str,
    space: bool,
    invite: &[&str],
) -> String {
    let mut body = serde_json::json!({
        "name": name, "preset": "public_chat", "invite": invite,
    });
    if space {
        body["creation_content"] = serde_json::json!({"type": "m.space"});
    }
    let r: serde_json::Value = http
        .post(format!("{}/_matrix/client/v3/createRoom", i.url))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    r["room_id"]
        .as_str()
        .unwrap_or_else(|| panic!("no room created: {r}"))
        .to_string()
}

async fn raw_state(
    i: &Instance,
    http: &reqwest::Client,
    token: &str,
    room: &str,
    kind: &str,
    key: &str,
    content: serde_json::Value,
) {
    let r = http
        .put(format!(
            "{}/_matrix/client/v3/rooms/{}/state/{kind}/{}",
            i.url,
            path_part(room),
            path_part(key)
        ))
        .bearer_auth(token)
        .json(&content)
        .send()
        .await
        .unwrap();
    assert!(
        r.status().is_success(),
        "state event refused: {}",
        r.status()
    );
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn two_sessions_of_one_account_verify_each_other() {
    let i = instance!();
    if !i.users.contains_key("frank") {
        eprintln!("skipped: the instance has no user frank (run `down`, `up`)");
        return;
    }
    // The first session sets the cross-signing keys up at sign-in.
    let (a, me) = i.login("frank").await;
    let b = i.backend("it-frank-2", SecurityPolicy::default());
    let (user, pw, _) = &i.users["frank"];
    b.sign_in_with_password(user, pw, AccountKind::Personal)
        .await
        .unwrap();
    let mut sa = stream(&a, &me).await;
    let mut sb = stream(&b, &me).await;

    // The first session asks the other one; the other one sees the request.
    let id = a.start_verification(&me, &me).await.unwrap();
    let Event::Verification(req) = wait_for(
        &mut sb,
        |e| matches!(e, Event::Verification(v) if v.state == VerificationState::Requested),
    )
    .await
    else {
        unreachable!()
    };
    assert_eq!((req.id.clone(), req.with.clone()), (id.clone(), me.clone()));
    b.accept_verification(&me, &id).await.unwrap();
    let emojis = |ev: Event| match ev {
        Event::Verification(v) => match v.state {
            VerificationState::EmojisReady(x) => x,
            _ => unreachable!(),
        },
        _ => unreachable!(),
    };
    let ready = |e: &Event| matches!(e, Event::Verification(v) if matches!(v.state, VerificationState::EmojisReady(_)));
    let xa = emojis(wait_for(&mut sa, ready).await);
    let xb = emojis(wait_for(&mut sb, ready).await);
    assert_eq!(xa.len(), 7);
    assert_eq!(xa, xb);
    // A mismatch is answered with cancel, not with a confirmation: both
    // sides finish only when both confirm.
    a.confirm_verification(&me, &id, true).await.unwrap();
    b.confirm_verification(&me, &id, true).await.unwrap();
    let done =
        |e: &Event| matches!(e, Event::Verification(v) if v.state == VerificationState::Done);
    wait_for(&mut sa, done).await;
    wait_for(&mut sb, done).await;
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn a_mismatch_cancels_the_verification_of_both_sides() {
    let i = instance!();
    let (a, ame) = i.login("alice").await;
    let (b, bme) = i.login("bob").await;
    let mut sa = stream(&a, &ame).await;
    let mut sb = stream(&b, &bme).await;
    let id = a.start_verification(&ame, &bme).await.unwrap();
    wait_for(
        &mut sb,
        |e| matches!(e, Event::Verification(v) if v.state == VerificationState::Requested),
    )
    .await;
    b.accept_verification(&bme, &id).await.unwrap();
    let ready = |e: &Event| matches!(e, Event::Verification(v) if matches!(v.state, VerificationState::EmojisReady(_)));
    wait_for(&mut sa, ready).await;
    wait_for(&mut sb, ready).await;
    // "They do not match": nothing is verified, both sides are told.
    a.confirm_verification(&ame, &id, false).await.unwrap();
    let cancelled = |e: &Event| matches!(e, Event::Verification(v) if matches!(v.state, VerificationState::Cancelled { .. }));
    wait_for(&mut sa, cancelled).await;
    wait_for(&mut sb, cancelled).await;
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn spaces_are_listed_walked_and_joined() {
    let i = instance!();
    let http = raw_http(&i);
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let ta = raw_login(&i, &http, "alice").await;
    let bob_id = i.id("bob").0;

    // A space with a room and a nested space with a room of its own.
    let top = unique("Top space");
    let top_room = unique("Top room");
    let sub = unique("Sub space");
    let sub_room = unique("Sub room");
    let s_top = raw_room(&i, &http, &ta, &top, true, &[&bob_id]).await;
    let s_sub = raw_room(&i, &http, &ta, &sub, true, &[]).await;
    let r_top = raw_room(&i, &http, &ta, &top_room, false, &[]).await;
    let r_sub = raw_room(&i, &http, &ta, &sub_room, false, &[]).await;
    let via = serde_json::json!({"via": ["localhost"]});
    for (parent, child) in [(&s_top, &r_top), (&s_top, &s_sub), (&s_sub, &r_sub)] {
        raw_state(&i, &http, &ta, parent, "m.space.child", child, via.clone()).await;
    }
    // The room names its parent, too (the claim is accepted: the parent lists it).
    raw_state(
        &i,
        &http,
        &ta,
        &r_top,
        "m.space.parent",
        &s_top,
        via.clone(),
    )
    .await;
    let _sa = stream(&a, &ame).await;

    let find =
        |list: &[whinchat_protocol::Space], id: &str| list.iter().find(|s| s.id.0 == id).cloned();
    // The owner: both spaces, the nesting and the children.
    let mut spaces = Vec::new();
    for _ in 0..40 {
        spaces = a.list_spaces(&ame).await.unwrap();
        if find(&spaces, &s_top).is_some() && find(&spaces, &s_sub).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let top_space = find(&spaces, &s_top).expect("top space listed");
    assert_eq!(top_space.name, top);
    assert!(!top_space.invited);
    assert!(
        top_space.children.iter().any(|c| c.0 == r_top),
        "{spaces:?} {r_top}"
    );
    assert!(top_space.children.iter().any(|c| c.0 == s_sub));
    let sub_space = find(&spaces, &s_sub).expect("sub space listed");
    assert_eq!(
        sub_space
            .parents
            .iter()
            .map(|p| p.0.as_str())
            .collect::<Vec<_>>(),
        [s_top.as_str()]
    );
    // A space is not a conversation; its rooms are.
    let convs = a.conversations(&ame, 200).await.unwrap();
    assert!(!convs.iter().any(|c| c.title == top || c.title == sub));
    assert!(convs.iter().any(|c| c.title == top_room));

    // Bob is invited to the top space; the invitation is listed.
    let _sb = stream(&b, &bme).await;
    let mut invited = None;
    for _ in 0..40 {
        invited = find(&b.list_spaces(&bme).await.unwrap(), &s_top);
        if invited.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let invited = invited.expect("invitation listed");
    assert!(invited.invited);
    // The hierarchy lists what the server shows him, nothing joined yet.
    let rooms = b
        .space_hierarchy(&bme, &ConversationId(s_top.clone()), 100)
        .await
        .unwrap();
    let ids: Vec<&str> = rooms.iter().map(|r| r.id.0.as_str()).collect();
    for want in [&r_top, &s_sub, &r_sub] {
        assert!(ids.contains(&want.as_str()), "missing {want} in {ids:?}");
    }
    assert!(
        !ids.contains(&s_top.as_str()),
        "the root is not its own child"
    );
    assert!(rooms.iter().all(|r| !r.joined));
    let leaf = rooms.iter().find(|r| r.id.0 == r_top).unwrap();
    assert_eq!(leaf.name, top_room);
    assert_eq!(leaf.via, ["localhost"]);
    assert_eq!(
        rooms.iter().find(|r| r.id.0 == s_sub).unwrap().kind,
        whinchat_protocol::SpaceChildKind::Space
    );
    // Joining the room of a space: it is joined in the next listing.
    b.join_space_room(&bme, &ConversationId(r_top.clone()), &leaf.via)
        .await
        .unwrap();
    let again = b
        .space_hierarchy(&bme, &ConversationId(s_top.clone()), 100)
        .await
        .unwrap();
    assert!(again.iter().find(|r| r.id.0 == r_top).unwrap().joined);
    // The room shows in the conversation list once the sync has delivered it.
    let mut listed = false;
    for _ in 0..40 {
        listed = b
            .conversations(&bme, 200)
            .await
            .unwrap()
            .iter()
            .any(|c| c.title == top_room);
        if listed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(listed, "the joined room is not listed");
    // Hostile input is refused before it reaches the server.
    assert_eq!(
        b.space_hierarchy(&bme, &ConversationId("../x".into()), 10)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        b.join_space_room(&bme, &ConversationId("#alias:localhost".into()), &[])
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn single_sign_on_trades_a_login_token() {
    let i = instance!();
    if !i.users.contains_key("grace") {
        eprintln!("skipped: the instance has no user grace (run `down`, `up`)");
        return;
    }
    let http = raw_http(&i);
    // The test instance has no identity provider: only the password.
    let probe = i.backend("it-sso-probe", SecurityPolicy::default());
    let options = probe.sso_options().await.unwrap();
    assert!(options.password && !options.sso && options.providers.is_empty());

    // A login token as an identity provider's callback would deliver it: the
    // server issues one to a signed-in session (`login_via_existing_session`).
    let session = raw_login(&i, &http, "grace").await;
    let get_token = || async {
        let r: serde_json::Value = http
            .post(format!("{}/_matrix/client/v1/login/get_token", i.url))
            .bearer_auth(&session)
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        r["login_token"]
            .as_str()
            .expect("a login token")
            .to_string()
    };
    let redirect = "http://127.0.0.1:39001/sso/0123456789abcdef";

    // A callback with another path or without a token never reaches the server.
    let b = i.backend("it-sso", SecurityPolicy::default());
    let prompt = b.begin_sso_sign_in(None, redirect).await.unwrap();
    assert!(prompt.needs_response && prompt.url.contains("/login/sso/redirect"));
    let first = get_token().await;
    let wrong = format!("http://127.0.0.1:39001/sso/other?loginToken={first}");
    assert_eq!(
        b.complete_sign_in(&prompt, Some(&wrong))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::SignInDeclined
    );
    // The attempt is used up: a start is needed again.
    let prompt = b.begin_sso_sign_in(None, redirect).await.unwrap();
    assert_eq!(
        b.complete_sign_in(&prompt, Some(redirect))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::SignInDeclined
    );
    // A token the server did not issue is declined.
    let prompt = b.begin_sso_sign_in(None, redirect).await.unwrap();
    assert_eq!(
        b.complete_sign_in(&prompt, Some(&format!("{redirect}?loginToken=nope")))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::SignInDeclined
    );
    // The real token signs in; the same one a second time does not.
    let prompt = b.begin_sso_sign_in(None, redirect).await.unwrap();
    let acc = b
        .complete_sign_in(&prompt, Some(&format!("{redirect}?loginToken={first}")))
        .await
        .unwrap();
    assert_eq!(acc.id, i.id("grace"));
    assert_eq!(b.accounts().await.unwrap(), vec![acc.clone()]);
    // The sign-in works: the account can read its rooms.
    assert!(b.conversations(&acc.id, 10).await.is_ok());
    let again = b.begin_sso_sign_in(None, redirect).await.unwrap_err();
    assert_eq!(again.kind(), ErrorKind::Conflict);
    let c = i.backend("it-sso-2", SecurityPolicy::default());
    let prompt = c.begin_sso_sign_in(None, redirect).await.unwrap();
    assert_eq!(
        c.complete_sign_in(&prompt, Some(&format!("{redirect}?loginToken={first}")))
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::SignInDeclined
    );
}

// ---- calls --------------------------------------------------------------------

const SDP_OFFER: &str = "v=0\r\no=- 1 1 IN IP4 192.0.2.1\r\ns=-\r\nt=0 0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\n";
const SDP_VIDEO_OFFER: &str = "v=0\r\no=- 3 3 IN IP4 192.0.2.1\r\ns=-\r\nt=0 0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:1\r\n";
const SDP_ANSWER: &str = "v=0\r\no=- 2 2 IN IP4 192.0.2.2\r\ns=-\r\nt=0 0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\n";
const CANDIDATE: &str = "candidate:1 1 udp 2130706431 192.0.2.7 50000 typ host";

fn call_event(f: impl Fn(&CallEvent) -> bool) -> impl FnMut(&Event) -> bool {
    move |e| matches!(e, Event::Call(c) if f(c))
}

fn signal_is(call: &CallId, want: CallSignal) -> impl FnMut(&Event) -> bool {
    let call = call.clone();
    call_event(
        move |c| matches!(c, CallEvent::Signal { call: k, signal, .. } if *k == call && *signal == want),
    )
}

fn remote_is(call: &CallId, want: RemoteEvent) -> impl FnMut(&Event) -> bool {
    let call = call.clone();
    call_event(
        move |c| matches!(c, CallEvent::Remote { call: k, event } if *k == call && *event == want),
    )
}

/// A new private room of two (a call invitation is refused in a public room): `a`'s second
/// session creates it, the second person joins. An encrypted room starts with encryption on.
async fn room_of_two(
    i: &Instance,
    a: &str,
    b: &MatrixBackend,
    bme: &AccountId,
    encrypted: bool,
) -> ConversationId {
    let http = raw_http(i);
    let token = raw_login(i, &http, a).await;
    let mut body = serde_json::json!({
        "name": unique("Call room"), "preset": "private_chat", "invite": [bme.0],
    });
    if encrypted {
        body["initial_state"] = serde_json::json!([{
            "type": "m.room.encryption", "state_key": "",
            "content": {"algorithm": "m.megolm.v1.aes-sha2"},
        }]);
    }
    let made: serde_json::Value = http
        .post(format!("{}/_matrix/client/v3/createRoom", i.url))
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let conv = ConversationId(made["room_id"].as_str().expect("a room").to_string());
    b.join_space_room(bme, &conv, &["localhost".to_string()])
        .await
        .unwrap();
    conv
}

/// An invitation, ring, answer, candidates both ways and a hangup between two people.
async fn call_exchange(
    a: &MatrixBackend,
    ame: &AccountId,
    b: &MatrixBackend,
    bme: &AccountId,
    conv: &ConversationId,
) {
    let mut sa = stream(a, ame).await;
    let mut sb = stream(b, bme).await;
    // The server hands out no TURN here; that is an empty list, not an error.
    assert!(a.call_ice_servers(ame).await.unwrap().len() <= 1);

    let info = a.start_call(ame, conv, CallKind::Audio).await.unwrap();
    assert_eq!(info.security, CallSecurity::TransportOnly);
    // A second call in the same chat is refused.
    assert!(a.start_call(ame, conv, CallKind::Audio).await.is_err());
    a.send_call_signal(ame, &info.id, "", &CallSignal::Offer(SDP_OFFER.into()))
        .await
        .unwrap();

    let Event::Call(CallEvent::Incoming(ring)) =
        wait_for(&mut sb, call_event(|c| matches!(c, CallEvent::Incoming(_)))).await
    else {
        unreachable!()
    };
    assert_eq!(ring.id, info.id);
    assert_eq!(ring.conversation, *conv);
    assert_eq!(ring.kind, CallKind::Audio);
    assert!(!ring.peer.is_empty());
    wait_for(
        &mut sb,
        signal_is(&ring.id, CallSignal::Offer(SDP_OFFER.into())),
    )
    .await;

    // Bob answers: the answer, then his candidates.
    b.accept_call(bme, &ring.id, CallKind::Audio).await.unwrap();
    b.send_call_signal(bme, &ring.id, "", &CallSignal::Answer(SDP_ANSWER.into()))
        .await
        .unwrap();
    b.send_call_signal(bme, &ring.id, "", &CallSignal::Candidate(CANDIDATE.into()))
        .await
        .unwrap();
    b.send_call_signal(bme, &ring.id, "", &CallSignal::EndOfCandidates)
        .await
        .unwrap();
    wait_for(&mut sa, remote_is(&info.id, RemoteEvent::Accepted)).await;
    wait_for(
        &mut sa,
        signal_is(&info.id, CallSignal::Answer(SDP_ANSWER.into())),
    )
    .await;
    wait_for(
        &mut sa,
        signal_is(&info.id, CallSignal::Candidate(CANDIDATE.into())),
    )
    .await;
    wait_for(&mut sa, signal_is(&info.id, CallSignal::EndOfCandidates)).await;

    // Alice's candidates (collected, sent after a short wait) reach bob.
    a.send_call_signal(ame, &info.id, "", &CallSignal::Candidate(CANDIDATE.into()))
        .await
        .unwrap();
    a.send_call_signal(ame, &info.id, "", &CallSignal::EndOfCandidates)
        .await
        .unwrap();
    wait_for(
        &mut sb,
        signal_is(&ring.id, CallSignal::Candidate(CANDIDATE.into())),
    )
    .await;
    wait_for(&mut sb, signal_is(&ring.id, CallSignal::EndOfCandidates)).await;

    // Bob hangs up; alice learns it. A second hangup of a finished call is no error.
    b.hangup(bme, &ring.id).await.unwrap();
    wait_for(&mut sa, remote_is(&info.id, RemoteEvent::Hangup)).await;
    a.hangup(ame, &info.id).await.unwrap();
    b.hangup(bme, &ring.id).await.unwrap();

    // The next call in the same chat starts clean and is declined.
    let again = a.start_call(ame, conv, CallKind::Audio).await.unwrap();
    a.send_call_signal(ame, &again.id, "", &CallSignal::Offer(SDP_OFFER.into()))
        .await
        .unwrap();
    wait_for(
        &mut sb,
        call_event(|c| matches!(c, CallEvent::Incoming(i) if i.id == again.id)),
    )
    .await;
    b.decline_call(bme, &again.id).await.unwrap();
    wait_for(&mut sa, remote_is(&again.id, RemoteEvent::Declined)).await;

    // A video call (offered since the video calls): the offer with a video section rings as one.
    let video = a.start_call(ame, conv, CallKind::Video).await.unwrap();
    assert_eq!(video.kind, CallKind::Video);
    a.send_call_signal(
        ame,
        &video.id,
        "",
        &CallSignal::Offer(SDP_VIDEO_OFFER.into()),
    )
    .await
    .unwrap();
    let Event::Call(CallEvent::Incoming(ring)) = wait_for(
        &mut sb,
        call_event(|c| matches!(c, CallEvent::Incoming(i) if i.id == video.id)),
    )
    .await
    else {
        unreachable!()
    };
    assert_eq!(ring.kind, CallKind::Video);
    b.decline_call(bme, &ring.id).await.unwrap();
    wait_for(&mut sa, remote_is(&video.id, RemoteEvent::Declined)).await;
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn a_call_is_set_up_and_ended_through_the_homeserver() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let conv = room_of_two(&i, "alice", &b, &bme, false).await;
    call_exchange(&a, &ame, &b, &bme, &conv).await;
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn a_call_in_an_encrypted_room_signals_through_encrypted_events() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let conv = room_of_two(&i, "alice", &b, &bme, true).await;
    assert!(
        a.security(&ame, Some(&conv))
            .await
            .unwrap()
            .end_to_end
            .enabled
    );
    call_exchange(&a, &ame, &b, &bme, &conv).await;
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn two_calls_at_once_are_a_glare_and_the_smaller_user_id_wins() {
    let i = instance!();
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let conv = room_of_two(&i, "alice", &b, &bme, false).await;
    let mut sa = stream(&a, &ame).await;
    let mut sb = stream(&b, &bme).await;
    let ours = a.start_call(&ame, &conv, CallKind::Audio).await.unwrap();
    let theirs = b.start_call(&bme, &conv, CallKind::Audio).await.unwrap();
    let offer = CallSignal::Offer(SDP_OFFER.into());
    // (Bob's offer may find his call already given up when alice's invitation arrived first.)
    let (ra, rb) = tokio::join!(
        a.send_call_signal(&ame, &ours.id, "", &offer),
        b.send_call_signal(&bme, &theirs.id, "", &offer)
    );
    ra.unwrap();
    let _ = rb;
    // Bob (the larger id) gives up his call and is asked about alice's.
    wait_for(&mut sb, remote_is(&theirs.id, RemoteEvent::Hangup)).await;
    wait_for(
        &mut sb,
        call_event(|c| matches!(c, CallEvent::Incoming(i) if i.id == ours.id)),
    )
    .await;
    // Alice's call is still hers: bob answers it.
    b.accept_call(&bme, &ours.id, CallKind::Audio)
        .await
        .unwrap();
    b.send_call_signal(&bme, &ours.id, "", &CallSignal::Answer(SDP_ANSWER.into()))
        .await
        .unwrap();
    wait_for(&mut sa, remote_is(&ours.id, RemoteEvent::Accepted)).await;
}

#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn only_a_chat_of_two_can_be_called() {
    let i = instance!();
    let http = raw_http(&i);
    let (a, ame) = i.alice().await;
    let (b, bme) = i.bob().await;
    let token = raw_login(&i, &http, "alice").await;
    let third = raw_login(&i, &http, "carol").await;
    let made: serde_json::Value = http
        .post(format!("{}/_matrix/client/v3/createRoom", i.url))
        .bearer_auth(&token)
        .json(&serde_json::json!({
            "name": unique("Call room of three"), "preset": "private_chat",
            "invite": [bme.0, i.id("carol").0],
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let conv = ConversationId(made["room_id"].as_str().expect("a room").to_string());
    b.join_space_room(&bme, &conv, &["localhost".to_string()])
        .await
        .unwrap();
    let joined = http
        .post(format!(
            "{}/_matrix/client/v3/join/{}",
            i.url,
            conv.0.replace('!', "%21")
        ))
        .bearer_auth(&third)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert!(joined.status().is_success());
    assert_eq!(
        a.start_call(&ame, &conv, CallKind::Audio)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
}

/// The shared contract of the backends. Requests to the homeserver are not counted here: that
/// a switched-off call sends nothing is the unit test
/// `a_switched_off_feature_is_hidden_and_refused_before_any_request`.
#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn the_backend_keeps_the_contract() {
    use whinchat_protocol::contract::{self, Fixture};
    let i = instance!();
    let (a, ame) = i.alice().await;
    let g = room(&a, &ame, "Demo Group").await;
    let text = unique("contract own");
    a.send_message(&ame, &g, &text).await.unwrap();
    let bytes: Vec<u8> = (0..3000u32).map(|n| (n % 241) as u8).collect();
    let name = format!("contract-{}.bin", std::process::id());
    a.send_attachment(
        &ame,
        &g,
        &AttachmentUpload {
            voice: None,
            name: name.clone(),
            mime: "application/octet-stream".into(),
            size: bytes.len() as u64,
            bytes_source: AttachmentSource::Inline(bytes.clone()),
        },
    )
    .await
    .unwrap();
    let hist = a.messages(&ame, &g, 20).await.unwrap();
    let mine = hist
        .iter()
        .rev()
        .find(|m| m.text == text)
        .unwrap()
        .id
        .clone();
    let file = hist
        .iter()
        .rev()
        .find(|m| m.attachments == [name.clone()])
        .unwrap()
        .attachment_info[0]
        .id
        .clone();
    contract::all(&Fixture {
        backend: &a,
        account: ame.clone(),
        conversation: g,
        own_message: mine,
        attachment: Some((file, bytes)),
        requests: None,
    })
    .await;
}

/// The fault table of `docs/backend-contract.md` ("Faults") against Synapse: a fault proxy
/// between the backend and the instance, which the backend signs in through. The table is for a
/// read (the history of a room); a send is checked once (a fault ends it, it is not repeated).
#[tokio::test]
#[ignore = "needs the Matrix test instance"]
async fn the_fault_table_holds_for_reading_a_room() {
    use whinchat_tls::test_faults::{Fault, FaultProxy, table};
    let i = instance!();
    let upstream: std::net::SocketAddr = {
        let u = url::Url::parse(&i.url).unwrap();
        format!("127.0.0.1:{}", u.port().unwrap()).parse().unwrap()
    };
    let ca = whinchat_tls::pem_to_der(&i.ca).unwrap();
    let proxy = FaultProxy::https_to_https(upstream, &ca);
    let b = backend(
        "it-faults",
        &proxy.url(),
        SecurityPolicy::default(),
        Some(proxy.root_pem().as_bytes()),
        Some(scratch("faults")),
    )
    .unwrap();
    let (user, pw, _) = &i.users["alice"];
    let me = b
        .sign_in_with_password(user, pw, AccountKind::Personal)
        .await
        .unwrap()
        .id;
    let g = room(&b, &me, "Demo Group").await;
    let kind = |r: whinchat_protocol::Result<Vec<whinchat_protocol::Message>>| {
        r.map(|_| ()).map_err(|e| format!("{:?}", e.kind()))
    };
    kind(b.messages(&me, &g, 5).await).expect("the history without a fault");
    let body = |code: u16| {
        let errcode = match code {
            401 => "M_UNKNOWN_TOKEN",
            403 => "M_FORBIDDEN",
            429 => "M_LIMIT_EXCEEDED",
            _ => "M_UNKNOWN",
        };
        format!(r#"{{"errcode":"{errcode}","error":"fault"}}"#)
    };
    // A send under a server error is not repeated by the backend.
    let pattern = "/send/";
    let before = proxy.hits(pattern);
    proxy.inject(pattern, Fault::status(502), usize::MAX);
    let r = b.send_message(&me, &g, &unique("fault")).await;
    proxy.clear();
    eprintln!(
        "matrix send under 502: {:?}, {} tries",
        r.as_ref().map_err(whinchat_protocol::Error::kind),
        proxy.hits(pattern) - before
    );
    // The refused token last: the session may be over after it.
    let mut cases = table(body, Duration::from_secs(30));
    cases.sort_by_key(|c| c.name.starts_with("token expired"));
    let mut failed = Vec::new();
    for case in &cases {
        let o = proxy
            .run(case, "/messages", || async {
                kind(b.messages(&me, &g, 5).await)
            })
            .await;
        eprintln!("matrix {o}");
        if !o.pass {
            failed.push(o.to_string());
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}
