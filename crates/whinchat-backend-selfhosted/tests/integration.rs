// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Integration tests against the local Nextcloud Talk test instance
//! (`scripts/talk-instance.sh`; run all with `sh scripts/talk-integration.sh`).
//! Ignored by default; without the instance's env file they skip. They trust
//! only the instance's generated CA.

use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt;
use whinchat_backend_selfhosted::TalkBackend;
use whinchat_backend_selfhosted::test_support::backend;
use whinchat_protocol::{
    AccountId, AccountKind, AttachmentChunk, AttachmentSource, AttachmentUpload, Backend,
    BoxStream, ConnectionState, ConversationId, ConversationKind, ErrorKind, Event, Presence,
    PrivacySettings, SecurityPolicy, SignInMethod,
};

struct Instance {
    url: String,
    ca: Vec<u8>,
    users: HashMap<String, (String, String)>,
}

/// The instance's settings, or `None` (the test skips) without its env file.
fn instance() -> Option<Instance> {
    let path = std::env::var_os("WHINCHAT_TALK_ENV").map_or_else(
        || {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/talk-instance/talk.env")
        },
        Into::into,
    );
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("skipped: no Talk test instance env file");
        return None;
    };
    let vars: HashMap<&str, &str> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .collect();
    let ca = std::fs::read(vars.get("WHINCHAT_TALK_CA")?).ok()?;
    let users = ["alice", "bob"]
        .into_iter()
        .map(|u| {
            let k = u.to_uppercase();
            let user = vars.get(format!("WHINCHAT_TALK_{k}_USER").as_str())?;
            let pw = vars.get(format!("WHINCHAT_TALK_{k}_APP_PASSWORD").as_str())?;
            Some((u.to_string(), ((*user).to_string(), (*pw).to_string())))
        })
        .collect::<Option<_>>()?;
    Some(Instance {
        url: (*vars.get("WHINCHAT_TALK_URL")?).to_string(),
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

impl Instance {
    fn login(&self, name: &str, policy: SecurityPolicy) -> (TalkBackend, AccountId) {
        let (user, pw) = &self.users[name];
        let b = backend(
            &format!("it-{name}"),
            &self.url,
            policy,
            Some(&self.ca),
            Some((user, pw)),
        )
        .unwrap();
        (b, AccountId(user.clone()))
    }

    fn alice(&self) -> (TalkBackend, AccountId) {
        self.login("alice", SecurityPolicy::default())
    }

    fn bob(&self) -> (TalkBackend, AccountId) {
        self.login("bob", SecurityPolicy::default())
    }
}

fn unique(what: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!("{what} {}-{}", std::process::id(), t.as_nanos())
}

async fn room(b: &TalkBackend, me: &AccountId, title: &str) -> ConversationId {
    let list = b.conversations(me, 100).await.unwrap();
    list.into_iter()
        .find(|c| c.title == title)
        .unwrap_or_else(|| panic!("no room {title}"))
        .id
}

async fn wait_for(s: &mut BoxStream<'static, Event>, mut f: impl FnMut(&Event) -> bool) -> Event {
    tokio::time::timeout(Duration::from_secs(30), async {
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
#[ignore = "needs the Talk test instance"]
async fn rooms_and_history() {
    let i = instance!();
    let (a, me) = i.alice();
    let list = a.conversations(&me, 100).await.unwrap();
    let kind = |t: &str| list.iter().find(|c| c.title == t).unwrap().kind;
    assert_eq!(kind("Demo Group"), ConversationKind::Group);
    assert_eq!(kind("Demo Public"), ConversationKind::Channel);
    assert_eq!(kind("Demo bob"), ConversationKind::Direct);
    assert_eq!(kind("Note to self"), ConversationKind::Notes);
    assert!(
        list.windows(2)
            .all(|w| w[0].last_activity_ms >= w[1].last_activity_ms)
    );
    assert_eq!(a.conversations(&me, 2).await.unwrap().len(), 2);

    let g = room(&a, &me, "Demo Group").await;
    let m = a.messages(&me, &g, 50).await.unwrap();
    let texts: Vec<&str> = m.iter().map(|m| m.text.as_str()).collect();
    let pos = |t: &str| texts.iter().position(|x| *x == t).unwrap();
    assert!(pos("Demo message one") < pos("Demo message two"));
    assert!(pos("Demo message two") < pos("Demo message three"));
    assert!(
        m.iter()
            .find(|m| m.text == "Demo message one")
            .unwrap()
            .from_me
    );
    // System messages are readable text, not placeholders.
    assert!(
        texts.iter().any(|t| t.starts_with("You added ")),
        "{texts:?}"
    );
    assert!(texts.iter().all(|t| !t.contains('{')), "{texts:?}");
    assert_eq!(a.messages(&me, &g, 2).await.unwrap().len(), 2);
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn send_and_read_back() {
    let i = instance!();
    let (a, me) = i.alice();
    let g = room(&a, &me, "Demo Group").await;
    let text = unique("hello from the integration test");
    a.send_message(&me, &g, &text).await.unwrap();
    let m = a.messages(&me, &g, 5).await.unwrap();
    let last = m.last().unwrap();
    assert_eq!(last.text, text);
    assert!(last.from_me);
    assert_eq!(last.sender.id.as_ref().unwrap(), &me);
    assert!(last.sent_at_ms.unwrap() > 1_700_000_000_000);
    assert_eq!(
        a.send_message(&me, &g, "  ").await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn two_instances_exchange_messages_over_the_event_streams() {
    let i = instance!();
    let ((a, ida), (b, idb)) = (i.alice(), i.bob());
    let (mut sa, mut sb) = (a.events(&ida).await.unwrap(), b.events(&idb).await.unwrap());
    wait_for(&mut sa, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    wait_for(&mut sb, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;
    let ga = room(&a, &ida, "Demo Group").await;
    let gb = room(&b, &idb, "Demo Group").await;
    assert_eq!(ga, gb, "one room, one token for both");

    let hi = unique("alice says");
    a.send_message(&ida, &ga, &hi).await.unwrap();
    let Event::Message(m) =
        wait_for(&mut sb, |e| matches!(e, Event::Message(m) if m.text == hi)).await
    else {
        unreachable!()
    };
    assert!(!m.from_me && m.sender.id == Some(ida.clone()));
    let Event::Message(m) =
        wait_for(&mut sa, |e| matches!(e, Event::Message(m) if m.text == hi)).await
    else {
        unreachable!()
    };
    assert!(
        m.from_me,
        "alice's own message arrives on her stream as hers"
    );

    let back = unique("bob answers");
    b.send_message(&idb, &gb, &back).await.unwrap();
    let Event::Message(m) = wait_for(
        &mut sa,
        |e| matches!(e, Event::Message(m) if m.text == back),
    )
    .await
    else {
        unreachable!()
    };
    assert!(!m.from_me && m.sender.id == Some(idb.clone()));
    // Nothing was lost or duplicated: alice's history holds both once.
    let h = a.messages(&ida, &ga, 10).await.unwrap();
    assert_eq!(
        h.iter().filter(|x| x.text == hi || x.text == back).count(),
        2
    );
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn unread_counts_and_mark_read() {
    let i = instance!();
    let ((a, ida), (b, idb)) = (i.alice(), i.bob());
    let g = room(&a, &ida, "Demo Group").await;
    a.mark_read(&ida, &g).await.unwrap();
    let mut sa = a.events(&ida).await.unwrap();
    wait_for(&mut sa, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await;

    let gb = room(&b, &idb, "Demo Group").await;
    b.send_message(&idb, &gb, &unique("unread one"))
        .await
        .unwrap();
    b.send_message(&idb, &gb, &unique("unread two"))
        .await
        .unwrap();
    let e = wait_for(
        &mut sa,
        |e| matches!(e, Event::Unread { conversation, count } if *conversation == g && *count >= 2),
    )
    .await;
    let Event::Unread { count, .. } = e else {
        unreachable!()
    };
    let listed = a.conversations(&ida, 100).await.unwrap();
    assert_eq!(listed.iter().find(|c| c.id == g).unwrap().unread, count);

    // Receipts off: no marker, the room stays unread.
    let off = PrivacySettings {
        read_receipts: false,
        ..PrivacySettings::default()
    };
    a.set_privacy(&ida, &off).await.unwrap();
    a.mark_read(&ida, &g).await.unwrap();
    let still = a.conversations(&ida, 100).await.unwrap();
    assert!(still.iter().find(|c| c.id == g).unwrap().unread >= 2);

    a.set_privacy(&ida, &PrivacySettings::default())
        .await
        .unwrap();
    a.mark_read(&ida, &g).await.unwrap();
    let after = a.conversations(&ida, 100).await.unwrap();
    assert_eq!(after.iter().find(|c| c.id == g).unwrap().unread, 0);
    wait_for(
        &mut sa,
        |e| matches!(e, Event::Unread { conversation, count: 0 } if *conversation == g),
    )
    .await;
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn presence_both_ways() {
    let i = instance!();
    let (a, me) = i.alice();
    for (set, want) in [
        (Presence::DoNotDisturb, Presence::DoNotDisturb),
        (Presence::Away, Presence::Away),
        (Presence::Available, Presence::Available),
        (Presence::Busy, Presence::DoNotDisturb),
        (Presence::Offline, Presence::Offline),
    ] {
        a.set_presence(&me, Some(set)).await.unwrap();
        assert_eq!(a.presence(&me).await.unwrap(), want, "{set:?}");
    }
    a.set_presence(&me, Some(Presence::DoNotDisturb))
        .await
        .unwrap();
    a.set_presence(&me, None).await.unwrap();
    assert_eq!(a.presence(&me).await.unwrap(), Presence::Available);
    // Another person sees alice's status through the same API; bob's own
    // status is independent.
    let (b, idb) = i.bob();
    assert_ne!(b.presence(&idb).await.unwrap(), Presence::DoNotDisturb);
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn traffic_hosts_are_all_in_the_data_sheet() {
    let i = instance!();
    let (a, me) = i.alice();
    let g = room(&a, &me, "Demo Group").await;
    a.messages(&me, &g, 5).await.unwrap();
    a.presence(&me).await.unwrap();
    a.mark_read(&me, &g).await.unwrap();
    let mut s = a.events(&me).await.unwrap();
    let mut records = Vec::new();
    let mut connected = false;
    wait_for(&mut s, |e| {
        if let Event::Traffic(t) = e {
            records.push(t.clone());
        }
        connected |= matches!(e, Event::Connection(ConnectionState::Connected));
        connected && records.len() > 6
    })
    .await;
    let sheet = a.data_sheet();
    assert_eq!(sheet.backend, "talk");
    assert!(sheet.flows.iter().all(|f| !f.third_party));
    for t in &records {
        assert!(sheet.lists(&t.host), "{}", t.host);
        assert!(
            sheet.flows.iter().any(|f| f.feature == t.feature),
            "{}",
            t.feature
        );
        assert!(t.bytes_out > 0 || t.feature == "messages");
    }
    // Nothing but the server was contacted: localhost for this instance.
    assert!(records.iter().all(|t| t.host == "localhost"));
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn errors_map_to_kinds() {
    let i = instance!();
    let (a, me) = i.alice();
    let nowhere = ConversationId("doesnotexist".into());
    assert_eq!(
        a.messages(&me, &nowhere, 5).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        a.send_message(&me, &nowhere, "x").await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        a.mark_read(&me, &nowhere).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );

    // One wrong password only: the server's brute-force protection counts them.
    let wrong = "not-the-app-password-0000";
    let b = backend(
        "it-wrong",
        &i.url,
        SecurityPolicy::default(),
        Some(&i.ca),
        Some((&me.0, wrong)),
    )
    .unwrap();
    let e = b.conversations(&me, 5).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::SessionExpired);
    assert!(e.needs_sign_in() && !e.message().contains(wrong));
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn the_event_stream_ends_when_the_app_password_is_rejected() {
    let i = instance!();
    let (a, me) = i.alice();
    let wrong = backend(
        "it-wrong2",
        &i.url,
        SecurityPolicy::default(),
        Some(&i.ca),
        Some((&me.0, "also-wrong-000")),
    )
    .unwrap();
    let mut s = wrong.events(&me).await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(30), async {
        while s.next().await.is_some() {}
    })
    .await;
    assert!(end.is_ok());
    drop(a);
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn transport_security_and_policy() {
    let i = instance!();
    let (a, me) = i.alice();
    a.conversations(&me, 1).await.unwrap();
    let t = a.security(&me, None).await.unwrap().transport;
    eprintln!(
        "negotiated: {} {} (post-quantum: {})",
        t.tls_version.as_deref().unwrap_or("?"),
        t.key_exchange.as_deref().unwrap_or("?"),
        t.post_quantum
    );
    assert!(t.secure && t.host == "localhost");
    assert!(matches!(
        t.tls_version.as_deref(),
        Some("TLS 1.3" | "TLS 1.2")
    ));
    let e2e = a.security(&me, None).await.unwrap().end_to_end;
    assert!(!e2e.enabled && e2e.verification == whinchat_protocol::Verification::NotApplicable);

    // Requiring a post-quantum key exchange: allowed exactly when it was negotiated.
    let pq = SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: true,
    };
    let (strict, id) = i.login("alice", pq);
    let r = strict.conversations(&id, 1).await;
    if t.post_quantum {
        r.unwrap();
    } else {
        assert_eq!(r.unwrap_err().kind(), ErrorKind::InsecureConnection);
    }

    // An http:// address for this server is refused by the default policy.
    let http = i.url.replacen("https://", "http://", 1);
    let e = backend(
        "it-http",
        &http,
        SecurityPolicy::default(),
        Some(&i.ca),
        None,
    )
    .err()
    .unwrap();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);

    // Only the generated CA is trusted: without it the handshake fails.
    let (user, pw) = &i.users["alice"];
    let untrusted = backend(
        "it-untrusted",
        &i.url,
        SecurityPolicy::default(),
        None,
        Some((user, pw)),
    )
    .unwrap();
    assert_eq!(
        untrusted.conversations(&me, 1).await.unwrap_err().kind(),
        ErrorKind::Network
    );
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn the_login_flow_starts_and_stays_pending_until_the_person_agrees() {
    let i = instance!();
    let b = backend(
        "it-login",
        &i.url,
        SecurityPolicy::default(),
        Some(&i.ca),
        None,
    )
    .unwrap();
    assert!(b.accounts().await.unwrap().is_empty());
    let p = b
        .begin_sign_in(SignInMethod::Browser, AccountKind::Personal)
        .await
        .unwrap();
    assert!(
        p.url.starts_with(&format!("{}/login/v2/flow/", i.url)),
        "{}",
        p.url
    );
    assert!(!p.needs_response && p.expires_in_secs == Some(1200));
    // Nobody agrees: the poll answers 404 and the sign-in keeps waiting.
    let waited = tokio::time::timeout(Duration::from_secs(5), b.complete_sign_in(&p, None)).await;
    assert!(waited.is_err(), "the sign-in must still be pending");
}

/// A 1x1 PNG, built by hand so that the test carries no binary file.
fn tiny_png() -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let chunk = |v: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
        v.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        v.extend(&body);
        let mut crc = 0xFFFF_FFFFu32;
        for b in &body {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        v.extend((!crc).to_be_bytes());
    };
    chunk(&mut v, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]);
    // zlib: stored block with one filter byte and three zero samples, Adler-32 = 0x00040001.
    chunk(
        &mut v,
        b"IDAT",
        &[
            0x78, 0x01, 0x01, 0x04, 0x00, 0xFB, 0xFF, 0, 0, 0, 0, 0x00, 0x04, 0x00, 0x01,
        ],
    );
    chunk(&mut v, b"IEND", &[]);
    v
}

async fn read_all(
    mut s: BoxStream<'static, whinchat_protocol::Result<AttachmentChunk>>,
) -> whinchat_protocol::Result<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(c) = s.next().await {
        let c = c?;
        assert_eq!(c.offset as usize, out.len());
        out.extend(c.data);
    }
    Ok(out)
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn an_attachment_goes_from_alice_to_bob() {
    let i = instance!();
    let (a, me) = i.alice();
    let (b, bob) = i.bob();
    let g = room(&a, &me, "Demo Group").await;
    let png = tiny_png();
    let name = format!("{}.png", unique("picture"));
    let up = AttachmentUpload {
        name: format!("../{name}"),
        mime: "image/png".into(),
        size: png.len() as u64,
        bytes_source: AttachmentSource::Inline(png.clone()),
    };
    a.send_attachment(&me, &g, &up).await.unwrap();

    // Bob sees the message with one attachment under a safe name.
    let g_bob = room(&b, &bob, "Demo Group").await;
    let msgs = b.messages(&bob, &g_bob, 10).await.unwrap();
    let m = msgs
        .iter()
        .rev()
        .find(|m| {
            m.attachment_info
                .iter()
                .any(|x| x.size == Some(png.len() as u64))
        })
        .expect("the attachment message");
    let info = &m.attachment_info[0];
    assert!(!info.name.contains(['/', '\\']), "{}", info.name);
    assert_eq!(info.mime, "image/png");
    assert!(info.thumbnail_available);

    // Bob downloads the very bytes, bounded and in order.
    let s = b
        .fetch_attachment(&bob, &g_bob, &info.id, 1 << 20)
        .await
        .unwrap();
    assert_eq!(read_all(s).await.unwrap(), png);
    // A bound below the size is refused, not cut off silently.
    let e = match b.fetch_attachment(&bob, &g_bob, &info.id, 10).await {
        Err(e) => e,
        Ok(s) => read_all(s).await.unwrap_err(),
    };
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // The preview comes only on its own call.
    let t = b
        .fetch_thumbnail(&bob, &g_bob, &info.id, 1 << 20)
        .await
        .unwrap();
    assert!(!read_all(t).await.unwrap().is_empty());
}

#[tokio::test]
#[ignore = "needs the Talk test instance"]
async fn attachment_limits_hold_against_the_real_server() {
    let i = instance!();
    let (a, me) = i.alice();
    let g = room(&a, &me, "Demo Group").await;
    let too_big = AttachmentUpload {
        name: "big.bin".into(),
        mime: "application/octet-stream".into(),
        size: whinchat_protocol::MAX_ATTACHMENT_BYTES + 1,
        bytes_source: AttachmentSource::Inline(Vec::new()),
    };
    assert_eq!(
        a.send_attachment(&me, &g, &too_big)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    // Declared and real size must agree.
    let lying = AttachmentUpload {
        name: "lie.txt".into(),
        mime: "text/plain".into(),
        size: 100,
        bytes_source: AttachmentSource::Inline(b"short".to_vec()),
    };
    assert_eq!(
        a.send_attachment(&me, &g, &lying).await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    // Unknown attachment ids fail closed.
    let bogus = whinchat_protocol::AttachmentId("d1:bogus".into());
    assert!(a.fetch_attachment(&me, &g, &bogus, 1024).await.is_err());
}
