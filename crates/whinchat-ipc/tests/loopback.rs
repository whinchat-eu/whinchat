//! `serve` with a fake backend on one end of a socket pair and
//! `RemoteBackend` (or a raw frame writer) on the other.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use tokio::net::UnixStream;
use tokio::task::JoinHandle;
use whinchat_ipc::testing::{FAKE_ACCOUNT, FakeBackend, FakeFactory};
use whinchat_ipc::wire::{
    ATTACHMENT_WINDOW, CHUNK_ITEMS, EVENT_WINDOW, Frame, Hello, MAX_FRAME_BYTES, MAX_NESTED_ITEMS,
    Request, Response, STAND_IN_TEXT, WIRE_VERSION, Welcome, WireError, encode_frame, read_frame,
    write_encoded,
};
use whinchat_ipc::{
    BoxedStream, CloseReason, ConnectOptions, Link, RemoteBackend, ServeOptions, serve_with,
};
use whinchat_protocol::*;

type Served = JoinHandle<std::result::Result<(), WireError>>;

fn acct() -> AccountId {
    AccountId(FAKE_ACCOUNT.into())
}

fn conv() -> ConversationId {
    ConversationId("c0".into())
}

fn opts() -> ConnectOptions {
    ConnectOptions::new("fake", "p1")
}

async fn pair(backend: Arc<FakeBackend>, serve: ServeOptions) -> (RemoteBackend, Served) {
    let (a, b) = UnixStream::pair().unwrap();
    let served = tokio::spawn(serve_with(backend, b, serve));
    (
        RemoteBackend::connect(a, opts()).await.expect("connects"),
        served,
    )
}

async fn default_pair() -> (Arc<FakeBackend>, RemoteBackend, Served) {
    let backend = Arc::new(FakeBackend::default());
    let (remote, served) = pair(backend.clone(), ServeOptions::default()).await;
    (backend, remote, served)
}

async fn eventually(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..500 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

fn calls(b: &FakeBackend) -> Vec<String> {
    b.calls.lock().unwrap().clone()
}

#[tokio::test]
async fn every_trait_method_works_over_the_wire() {
    let (backend, r, _served) = default_pair().await;
    let (a, c, m) = (acct(), conv(), MessageId("m1".into()));

    assert_eq!(r.id(), "fake");
    assert_eq!(r.capabilities(), FakeBackend::caps());
    assert_eq!(r.data_sheet().backend, "fake");
    r.refresh_static().await.unwrap();
    assert_eq!(r.accounts().await.unwrap(), vec![FakeBackend::account()]);
    let prompt = r
        .begin_sign_in(SignInMethod::DeviceCode, AccountKind::Work)
        .await
        .unwrap();
    assert_eq!(prompt.user_code.as_deref(), Some("ABCD-1234"));
    assert_eq!(
        r.complete_sign_in(&prompt, Some("addr")).await.unwrap(),
        FakeBackend::account()
    );
    // A stepwise sign-in: a prompt comes back until the last input.
    match r.continue_sign_in(&prompt, "first").await.unwrap() {
        SignInOutcome::Next(p) => assert_eq!(p.user_code.as_deref(), Some("code")),
        SignInOutcome::Done(_) => panic!("one more input expected"),
    }
    assert_eq!(
        r.continue_sign_in(&prompt, "last").await.unwrap(),
        SignInOutcome::Done(FakeBackend::account())
    );
    assert_eq!(r.conversations(&a, 10).await.unwrap().len(), 10);
    let msgs = r.messages(&a, &c, 300).await.unwrap();
    assert_eq!(msgs.len(), 250);
    assert_eq!(msgs[7], FakeBackend::message(7));
    r.send_message(&a, &c, "hi").await.unwrap();
    r.mark_read(&a, &c).await.unwrap();
    assert_eq!(r.presence(&a).await.unwrap(), Presence::Available);
    r.set_presence(&a, Some(Presence::Away)).await.unwrap();
    assert_eq!(
        r.security(&a, None).await.unwrap().level(),
        ProtectionLevel::Encrypted
    );
    assert_eq!(
        r.security(&a, Some(&c)).await.unwrap().transport.host,
        "chat.example.invalid"
    );
    let privacy = PrivacySettings {
        read_receipts: false,
        ..PrivacySettings::default()
    };
    r.set_privacy(&a, &privacy).await.unwrap();
    let policy = SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: true,
    };
    r.set_security_policy(&a, &policy).await.unwrap();
    assert_eq!(backend.privacy.lock().unwrap().as_ref(), Some(&privacy));
    assert_eq!(*backend.policy.lock().unwrap(), Some(policy));

    // Optional methods.
    let upload = AttachmentUpload {
        voice: None,
        name: "f".into(),
        mime: String::new(),
        size: 3,
        bytes_source: AttachmentSource::Inline(vec![1, 2, 3]),
    };
    r.send_attachment(&a, &c, &upload).await.unwrap();
    let max = r.capabilities().max_attachment_bytes;
    let chunks: Vec<_> = r
        .fetch_attachment(&a, &c, &AttachmentId("x".into()), max)
        .await
        .unwrap()
        .collect()
        .await;
    assert_eq!(chunks.len(), 4);
    let thumb: Vec<_> = r
        .fetch_thumbnail(&a, &c, &AttachmentId("x".into()), max)
        .await
        .unwrap()
        .collect()
        .await;
    assert_eq!(thumb.len(), 1);
    let msg = OutgoingMessage {
        text: "q".into(),
        reply_to: Some(m.clone()),
        mentions: Vec::new(),
        format: None,
    };
    r.send_message_with(&a, &c, &msg).await.unwrap();
    r.edit_message(&a, &c, &m, "new", &[Mention::default()])
        .await
        .unwrap();
    // An edit with formatting crosses the wire with its document.
    let rich = OutgoingMessage {
        text: "bold".into(),
        format: Some(whinchat_protocol::richtext::Document::parse(
            "**bold**",
            &[],
            false,
        )),
        ..OutgoingMessage::default()
    };
    r.edit_message_with(&a, &c, &m, &rich).await.unwrap();
    r.delete_message(&a, &c, &m).await.unwrap();
    r.react(&a, &c, &m, "+1", ReactionAction::Add)
        .await
        .unwrap();
    r.mark_unread(&a, &c, true).await.unwrap();
    r.set_muted(&a, &c, MuteSetting::Until(5)).await.unwrap();
    assert_eq!(r.search_people(&a, "de", 10).await.unwrap().len(), 3);
    r.send_in_thread(&a, &c, &m, &msg).await.unwrap();
    r.pin_message(&a, &c, &m).await.unwrap();
    r.unpin_message(&a, &c, &m).await.unwrap();
    assert_eq!(r.list_pinned(&a, &c).await.unwrap()[0].id.0, "pinned");
    let poll = NewPoll {
        question: "lunch".into(),
        options: vec!["a".into(), "b".into()],
        multiple: false,
    };
    r.create_poll(&a, &c, &poll).await.unwrap();
    r.vote_poll(&a, &c, &m, &["1".to_string(), "2".to_string()])
        .await
        .unwrap();
    r.close_poll(&a, &c, &m).await.unwrap();
    let call = r.start_call(&a, &c, CallKind::Video).await.unwrap();
    assert_eq!((call.id.0.as_str(), call.kind), ("call-1", CallKind::Video));
    r.accept_call(&a, &call.id, CallKind::Audio).await.unwrap();
    r.send_call_signal(&a, &call.id, "s1", &CallSignal::Offer("v=0".into()))
        .await
        .unwrap();
    r.decline_call(&a, &call.id).await.unwrap();
    r.hangup(&a, &call.id).await.unwrap();
    assert_eq!(r.call_ice_servers(&a).await.unwrap().len(), 1);
    let signed = r
        .sign_in_with_password(
            "@demo:example.invalid",
            "demo-password",
            AccountKind::Personal,
        )
        .await
        .unwrap();
    assert_eq!(signed.id.0, FAKE_ACCOUNT);
    let other = AccountId("@other:example.invalid".into());
    let v = r.start_verification(&a, &other).await.unwrap();
    r.accept_verification(&a, &v).await.unwrap();
    assert_eq!(
        r.verification_emojis(&a, &v).await.unwrap()[0].description,
        "Dog"
    );
    r.confirm_verification(&a, &v, true).await.unwrap();
    r.cancel_verification(&a, &v).await.unwrap();
    let conv = ConversationId("c1".into());
    assert_eq!(
        r.list_members(&a, &conv).await.unwrap()[0].verification,
        Verification::Unverified
    );
    assert_eq!(
        r.key_backup_state(&a).await.unwrap(),
        KeyBackupState::Disabled
    );
    let key = r.enable_key_backup(&a).await.unwrap();
    assert!(!format!("{key:?}").contains("DEMO"));
    r.restore_key_backup(&a, &key).await.unwrap();
    assert!(r.sso_options().await.unwrap().sso);
    let sso = r
        .begin_sso_sign_in(Some("demo"), "http://127.0.0.1:9/cb")
        .await
        .unwrap();
    assert!(sso.needs_response);
    let space = r.list_spaces(&a).await.unwrap().remove(0);
    let rooms = r.space_hierarchy(&a, &space.id, 10).await.unwrap();
    assert!(!rooms[0].joined);
    r.join_space_room(&a, &rooms[0].id, &rooms[0].via)
        .await
        .unwrap();
    let cals = r.list_calendars(&a).await.unwrap();
    assert!(cals[0].primary);
    let range = TimeRange {
        start_ms: 10,
        end_ms: 20,
    };
    assert_eq!(r.list_events(&a, range).await.unwrap()[0].end_ms, 20);
    let ev = CalendarEvent::default();
    assert_eq!(r.create_event(&a, &ev).await.unwrap().id.0, "e-new");
    assert_eq!(
        r.update_event(&a, &ev).await.unwrap().etag.as_deref(),
        Some("2")
    );
    r.delete_event(
        &a,
        &CalendarId("k".into()),
        &CalendarEventId("e".into()),
        Some("2"),
    )
    .await
    .unwrap();

    // A backend error keeps its kind.
    assert_eq!(
        r.send_message(&a, &c, "fail").await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    r.sign_out(&a).await.unwrap();
    assert!(r.ping().await.unwrap() < Duration::from_secs(1));

    let seen = calls(&backend);
    for name in [
        "accounts",
        "begin_sign_in",
        "complete_sign_in:addr",
        "continue_sign_in:first",
        "continue_sign_in:last",
        "conversations:10",
        "messages:300",
        "send_message:hi",
        "mark_read",
        "presence",
        "set_presence:Some(Away)",
        "security:-",
        "security:c0",
        "set_privacy",
        "set_security_policy",
        "send_attachment:f",
        "fetch_attachment",
        "fetch_thumbnail",
        "send_message_with:q",
        "edit_message:new",
        "edit_message_with:bold:true",
        "delete_message",
        "react:+1:Add",
        "mark_unread:true",
        "set_muted:Until(5)",
        "search_people:de",
        "send_in_thread:m1:q",
        "pin_message",
        "unpin_message",
        "list_pinned",
        "create_poll:lunch",
        "vote_poll:1,2",
        "close_poll",
        "start_call",
        "accept_call",
        "send_call_signal",
        "decline_call",
        "hangup",
        "call_ice_servers",
        "sign_in_with_password:@demo:example.invalid",
        "start_verification:@other:example.invalid",
        "accept_verification:v1",
        "verification_emojis",
        "confirm_verification:true",
        "cancel_verification",
        "list_members",
        "key_backup_state",
        "enable_key_backup",
        "restore_key_backup",
        "sso_options",
        "begin_sso_sign_in:demo",
        "list_spaces",
        "space_hierarchy",
        "join_space_room",
        "list_calendars",
        "list_events",
        "create_event",
        "update_event",
        "delete_event:2",
        "sign_out",
    ] {
        assert!(
            seen.iter().any(|s| s == name),
            "the backend did not see {name}: {seen:?}"
        );
    }
}

#[tokio::test]
async fn optional_methods_stay_unsupported_through_the_wire() {
    let backend = Arc::new(FakeBackend {
        optional: false,
        ..FakeBackend::default()
    });
    let (r, _served) = pair(backend, ServeOptions::default()).await;
    let (a, c, m) = (acct(), conv(), MessageId("m".into()));
    let kind = |e: Error| e.kind();
    assert_eq!(
        kind(r.edit_message(&a, &c, &m, "t", &[]).await.unwrap_err()),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(r.list_calendars(&a).await.unwrap_err()),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(
            r.sign_in_with_password("u", "p", AccountKind::Personal)
                .await
                .unwrap_err()
        ),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(r.start_verification(&a, &a).await.unwrap_err()),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(r.key_backup_state(&a).await.unwrap_err()),
        ErrorKind::Unsupported
    );
    for e in [
        r.pin_message(&a, &c, &m).await.unwrap_err(),
        r.unpin_message(&a, &c, &m).await.unwrap_err(),
        r.list_pinned(&a, &c).await.unwrap_err(),
        r.create_poll(&a, &c, &NewPoll::default())
            .await
            .unwrap_err(),
        r.vote_poll(&a, &c, &m, &[]).await.unwrap_err(),
        r.close_poll(&a, &c, &m).await.unwrap_err(),
        r.send_in_thread(&a, &c, &m, &OutgoingMessage::default())
            .await
            .unwrap_err(),
        r.start_call(&a, &c, CallKind::Audio).await.unwrap_err(),
        r.accept_call(&a, &CallId("k".into()), CallKind::Audio)
            .await
            .unwrap_err(),
        r.decline_call(&a, &CallId("k".into())).await.unwrap_err(),
        r.hangup(&a, &CallId("k".into())).await.unwrap_err(),
        r.send_call_signal(&a, &CallId("k".into()), "p", &CallSignal::EndOfCandidates)
            .await
            .unwrap_err(),
        r.call_ice_servers(&a).await.unwrap_err(),
    ] {
        assert_eq!(kind(e), ErrorKind::Unsupported);
    }
    assert_eq!(
        kind(r.sso_options().await.unwrap_err()),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(r.list_spaces(&a).await.unwrap_err()),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(r.search_people(&a, "q", 3).await.unwrap_err()),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(
            r.fetch_attachment(&a, &c, &AttachmentId("x".into()), 1 << 30)
                .await
                .err()
                .unwrap()
        ),
        ErrorKind::Unsupported
    );
}

#[tokio::test]
async fn many_calls_share_one_connection() {
    let (_b, r, _s) = default_pair().await;
    let r = Arc::new(r);
    let tasks: Vec<_> = (0..100)
        .map(|i| {
            let r = r.clone();
            tokio::spawn(async move {
                if i % 2 == 0 {
                    r.conversations(&acct(), i + 1).await.unwrap().len()
                } else {
                    r.messages(&acct(), &conv(), i + 1).await.unwrap().len()
                }
            })
        })
        .collect();
    for (i, t) in tasks.into_iter().enumerate() {
        assert_eq!(t.await.unwrap(), (i + 1).min(250));
    }
}

#[tokio::test]
async fn dropping_a_call_cancels_it_in_the_backend() {
    let (backend, r, _s) = default_pair().await;
    let r = Arc::new(r);
    let hung = {
        let r = r.clone();
        tokio::spawn(async move { r.send_message(&acct(), &conv(), "hang").await })
    };
    eventually("the call to reach the backend", || {
        calls(&backend).iter().any(|c| c == "send_message:hang")
    })
    .await;
    assert_eq!(backend.cancelled.load(Ordering::SeqCst), 0);
    hung.abort(); // drops the client future: sends Cancel
    eventually("the cancellation", || {
        backend.cancelled.load(Ordering::SeqCst) == 1
    })
    .await;
    // The connection is fine afterwards.
    assert!(r.accounts().await.is_ok());
}

#[tokio::test]
async fn lists_arrive_in_chunks_and_collect_to_the_whole() {
    let backend = Arc::new(FakeBackend {
        list_size: 5000,
        ..FakeBackend::default()
    });
    let (r, _s) = pair(backend, ServeOptions::default()).await;
    let mut chunks = r.messages_chunked(&acct(), &conv(), 5000);
    let first = chunks.next().await.unwrap().unwrap();
    assert_eq!(first.len(), CHUNK_ITEMS);
    assert_eq!(first[0], FakeBackend::message(0));
    let mut total = first.len();
    let mut n = 1;
    let mut last_id = None;
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.unwrap();
        assert!(chunk.len() <= CHUNK_ITEMS);
        total += chunk.len();
        n += 1;
        last_id = chunk.last().map(|m| m.id.0.clone());
    }
    assert_eq!((total, n), (5000, 50));
    assert_eq!(last_id.as_deref(), Some("m4999"));
    // The trait method gives the same list in one piece.
    assert_eq!(
        r.messages(&acct(), &conv(), 5000).await.unwrap().len(),
        5000
    );
    // The limit holds.
    assert_eq!(r.conversations(&acct(), 7).await.unwrap().len(), 7);
    let c: Vec<_> = r.conversations_chunked(&acct(), 150).collect().await;
    assert_eq!(c.len(), 2);
}

#[tokio::test]
async fn a_list_with_many_reactions_comes_in_smaller_chunks_and_keeps_the_connection() {
    // 100 messages with 300 reactions each are 30 100 elements, more than the client takes in
    // one frame.
    let backend = Arc::new(FakeBackend {
        nested: 300,
        ..FakeBackend::default()
    });
    let (r, _s) = pair(backend, ServeOptions::default()).await;
    let mut chunks = r.messages_chunked(&acct(), &conv(), 250);
    let mut total = 0;
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.unwrap();
        assert!(chunk.len() * 301 <= MAX_NESTED_ITEMS);
        assert!(chunk.iter().all(|m| m.reactions.len() == 300));
        total += chunk.len();
    }
    assert_eq!(total, 250);
    assert_eq!(r.conversations(&acct(), 3).await.unwrap().len(), 3);

    // A message above the limit on its own comes as its stand-in, and the connection stays.
    let backend = Arc::new(FakeBackend {
        nested: MAX_NESTED_ITEMS,
        ..FakeBackend::default()
    });
    let (r, _s) = pair(backend, ServeOptions::default()).await;
    let got = r.messages(&acct(), &conv(), 5).await.unwrap();
    assert_eq!(got.len(), 5);
    assert!(
        got.iter()
            .all(|m| m.text == STAND_IN_TEXT && m.reactions.is_empty())
    );
    assert_eq!(r.conversations(&acct(), 3).await.unwrap().len(), 3);
}

fn members(n: usize, name_len: usize) -> Vec<Member> {
    (0..n)
        .map(|i| Member {
            person: Person {
                id: AccountId(format!("p{i}@example.invalid")),
                display_name: "x".repeat(name_len),
                detail: None,
            },
            verification: Verification::Unverified,
        })
        .collect()
}

#[tokio::test]
async fn a_member_list_too_long_for_a_frame_arrives_cut_and_marked() {
    for (list, most) in [
        // More people than one frame may hold elements.
        (members(MAX_NESTED_ITEMS + 5, 1), MAX_NESTED_ITEMS),
        // Few people, but more bytes than one frame.
        (members(100, 64 * 1024), MAX_FRAME_BYTES / (64 * 1024)),
    ] {
        let backend = Arc::new(FakeBackend {
            members: list,
            ..FakeBackend::default()
        });
        let (r, _s) = pair(backend, ServeOptions::default()).await;
        let (got, cut) = r.list_members_cut(&acct(), &conv()).await.unwrap();
        assert!(cut);
        assert!(!got.is_empty() && got.len() <= most, "{}", got.len());
        assert_eq!(
            r.list_members(&acct(), &conv()).await.unwrap().len(),
            got.len()
        );
    }
    // A list that fits is whole and not marked.
    let backend = Arc::new(FakeBackend {
        members: members(MAX_NESTED_ITEMS, 1),
        ..FakeBackend::default()
    });
    let (r, _s) = pair(backend, ServeOptions::default()).await;
    let (got, cut) = r.list_members_cut(&acct(), &conv()).await.unwrap();
    assert_eq!((got.len(), cut), (MAX_NESTED_ITEMS, false));
}

#[tokio::test]
async fn a_member_list_the_backend_cut_stays_marked_over_the_wire() {
    let backend = Arc::new(FakeBackend {
        members: members(3, 1),
        members_cut: true,
        ..FakeBackend::default()
    });
    let (r, _s) = pair(backend, ServeOptions::default()).await;
    let (got, cut) = r.list_members_cut(&acct(), &conv()).await.unwrap();
    assert_eq!((got.len(), cut), (3, true));
}

#[tokio::test]
async fn a_request_the_host_would_refuse_fails_alone_and_keeps_the_connection() {
    let (_backend, r, served) = default_pair().await;
    let generation = r.generation();
    let msg = OutgoingMessage {
        text: "q".into(),
        mentions: vec![Mention::default(); MAX_NESTED_ITEMS + 1],
        ..OutgoingMessage::default()
    };
    let err = r
        .send_message_with(&acct(), &conv(), &msg)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert_eq!(r.conversations(&acct(), 3).await.unwrap().len(), 3);
    assert_eq!(r.generation(), generation);
    assert!(!served.is_finished());
}

#[tokio::test]
async fn one_message_above_the_limit_does_not_cost_the_rest_of_the_list() {
    let backend = Arc::new(FakeBackend {
        list_size: 3,
        huge_message: Some(1),
        ..FakeBackend::default()
    });
    let (r, _s) = pair(backend, ServeOptions::default()).await;
    let got = r.messages(&acct(), &conv(), 3).await.unwrap();
    let ids: Vec<_> = got.iter().map(|m| m.id.0.as_str()).collect();
    // The count stays: a shorter answer would look like the start of the history.
    assert_eq!(ids, ["m0", "m1", "m2"]);
    assert_eq!(got[1].text, STAND_IN_TEXT);
    assert_eq!(got[1].sender, FakeBackend::message(1).sender);
    assert_eq!(got[0], FakeBackend::message(0));
}

fn page_of_titles(titles: &[usize]) -> ConversationPage {
    ConversationPage {
        conversations: titles
            .iter()
            .enumerate()
            .map(|(i, &len)| Conversation {
                title: "t".repeat(len),
                ..FakeBackend::conversation(i)
            })
            .collect(),
        next: Some("next".into()),
    }
}

#[tokio::test]
async fn a_conversation_page_keeps_a_conversation_too_large_for_a_frame_as_its_stand_in() {
    let page = page_of_titles(&[10, 5 * 1024 * 1024, 10]);
    let backend = Arc::new(FakeBackend {
        page: Some(page.clone()),
        ..FakeBackend::default()
    });
    let (r, _s) = pair(backend, ServeOptions::default()).await;
    let got = r.conversations_page(&acct(), None, 3).await.unwrap();
    assert_eq!(got.next.as_deref(), Some("next"));
    assert_eq!(got.conversations.len(), 3);
    assert_eq!(got.conversations[0], page.conversations[0]);
    assert_eq!(got.conversations[2], page.conversations[2]);
    let small = &got.conversations[1];
    assert_eq!(small.id, page.conversations[1].id);
    assert!(small.title.len() <= 1024 && page.conversations[1].title.starts_with(&small.title));
}

#[tokio::test]
async fn a_conversation_page_too_large_as_a_whole_comes_as_stand_ins() {
    // Each conversation fits a frame, all of them together do not.
    let page = page_of_titles(&[30 * 1024; MAX_PAGE]);
    let backend = Arc::new(FakeBackend {
        page: Some(page.clone()),
        ..FakeBackend::default()
    });
    let (r, _s) = pair(backend, ServeOptions::default()).await;
    let got = r.conversations_page(&acct(), None, MAX_PAGE).await.unwrap();
    assert_eq!(got.next.as_deref(), Some("next"));
    let ids: Vec<_> = got.conversations.iter().map(|c| &c.id).collect();
    let want: Vec<_> = page.conversations.iter().map(|c| &c.id).collect();
    assert_eq!(ids, want);
    assert!(got.conversations.iter().all(|c| c.title.len() <= 1024));
}

#[tokio::test]
async fn a_message_event_too_large_for_a_frame_comes_as_its_stand_in() {
    let (backend, r, _s) = default_pair().await;
    let mut events = r.events(&acct()).await.unwrap();
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Connected))
    ));
    backend.push_event(&Event::Message(Message {
        reactions: vec![Reaction::default(); MAX_NESTED_ITEMS + 1],
        ..FakeBackend::message(7)
    }));
    match tokio::time::timeout(Duration::from_secs(5), events.next()).await {
        Ok(Some(Event::Message(m))) => {
            assert_eq!((m.id.0.as_str(), m.text.as_str()), ("m7", STAND_IN_TEXT));
        }
        other => panic!("no stand-in: {other:?}"),
    }
}

#[tokio::test]
async fn an_answer_with_too_many_elements_is_cut_or_refused_and_keeps_the_connection() {
    let backend = Arc::new(FakeBackend {
        nested: MAX_NESTED_ITEMS + 5,
        ..FakeBackend::default()
    });
    let (r, _s) = pair(backend, ServeOptions::default()).await;
    // The spaces answer is cut to what one frame holds.
    let spaces = r.list_spaces(&acct()).await.unwrap();
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0].children.len(), MAX_NESTED_ITEMS - 1);
    // Another answer above the limit is an error, not silence.
    let a = acct();
    let hierarchy = r.space_hierarchy(&a, &spaces[0].id, 10);
    let err = tokio::time::timeout(Duration::from_secs(5), hierarchy)
        .await
        .expect("an answer")
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Service);
    assert_eq!(r.conversations(&acct(), 3).await.unwrap().len(), 3);
}

#[tokio::test]
async fn attachments_stream_in_bounded_chunks_with_credit() {
    // Many more chunks than the window: stalls forever if credit is broken.
    let size = CHUNK_BYTES_TIMES(ATTACHMENT_WINDOW as usize * 5) + 17;
    let backend = Arc::new(FakeBackend {
        attachment_size: size,
        ..FakeBackend::default()
    });
    let (r, _s) = pair(backend, ServeOptions::default()).await;
    let mut stream = r
        .fetch_attachment(&acct(), &conv(), &AttachmentId("x".into()), u64::MAX)
        .await
        .unwrap();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.unwrap();
        assert_eq!(chunk.offset as usize, bytes.len());
        assert!(chunk.data.len() <= CHUNK_BYTES);
        bytes.extend(chunk.data);
    }
    assert_eq!(bytes.len(), size);
    assert!(bytes.iter().enumerate().all(|(i, b)| *b == (i % 251) as u8));
    // Above the caller's limit: refused before any byte.
    let err = r
        .fetch_attachment(&acct(), &conv(), &AttachmentId("x".into()), 10)
        .await
        .err()
        .unwrap();
    assert_eq!(err.kind(), ErrorKind::InvalidInput);
}

#[allow(non_snake_case)]
fn CHUNK_BYTES_TIMES(n: usize) -> usize {
    n * CHUNK_BYTES
}

fn message_event(i: usize) -> Event {
    Event::Message(FakeBackend::message(i))
}

fn traffic_event(i: usize) -> Event {
    Event::Traffic(TrafficRecord {
        time_ms: i as i64,
        host: "h.example.invalid".into(),
        feature: "f".into(),
        category: DataCategory::Metadata,
        bytes_out: 1,
        bytes_in: 1,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_consumer_loses_traffic_but_never_messages() {
    let backend = Arc::new(FakeBackend::default());
    let serve = ServeOptions {
        event_queue: 64,
        resync_after: Duration::from_secs(60),
        ..ServeOptions::default()
    };
    let (r, _s) = pair(backend.clone(), serve).await;
    let mut events = r.events(&acct()).await.unwrap();
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Connected))
    ));
    let (messages, traffic) = (3000, 3000);
    for i in 0..messages {
        backend.push_event(&message_event(i));
        backend.push_event(&traffic_event(i));
        backend.push_event(&Event::Typing {
            conversation: conv(),
            sender: Sender::default(),
            active: true,
        });
    }
    // The consumer does not read while everything is pushed.
    tokio::time::sleep(Duration::from_millis(300)).await;
    backend.push_event(&Event::Unread {
        conversation: conv(),
        count: 99,
    });
    let (mut got_messages, mut got_traffic) = (Vec::new(), 0);
    while let Some(e) = events.next().await {
        match e {
            Event::Message(m) => got_messages.push(m.id.0),
            Event::Traffic(_) => got_traffic += 1,
            Event::Unread { .. } => break,
            _ => {}
        }
        if got_messages.len() % 64 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await; // slow
        }
    }
    let expected: Vec<String> = (0..messages).map(|i| format!("m{i}")).collect();
    assert_eq!(got_messages, expected, "no message lost or reordered");
    assert!(
        got_traffic < traffic,
        "traffic records are dropped under pressure ({got_traffic})"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_consumer_stalled_too_long_gets_a_resync_not_silent_loss() {
    let backend = Arc::new(FakeBackend::default());
    let serve = ServeOptions {
        event_queue: 8,
        resync_after: Duration::from_millis(100),
        ..ServeOptions::default()
    };
    let (r, _s) = pair(backend.clone(), serve).await;
    let mut events = r.events(&acct()).await.unwrap();
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Connected))
    ));
    for i in 0..2000 {
        backend.push_event(&message_event(i));
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    backend.push_event(&Event::Unread {
        conversation: conv(),
        count: 1,
    });
    let mut states = Vec::new();
    let mut messages = 0;
    while let Some(e) = events.next().await {
        match e {
            Event::Connection(s) => states.push(s),
            Event::Message(_) => messages += 1,
            Event::Unread { .. } => break,
            _ => {}
        }
    }
    assert!(
        messages < 2000,
        "events were discarded ({messages} arrived)"
    );
    assert!(
        states
            .windows(2)
            .any(|w| w == [ConnectionState::Reconnecting, ConnectionState::Connected]),
        "the interface was told to fetch again: {states:?}"
    );
}

#[tokio::test]
async fn an_event_the_client_would_refuse_becomes_a_resync_and_keeps_the_connection() {
    let (backend, r, _s) = default_pair().await;
    let mut events = r.events(&acct()).await.unwrap();
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Connected))
    ));
    // More reactions than one frame may hold, and a call hint with a too long id.
    backend.push_event(&Event::ReactionsChanged {
        conversation: conv(),
        message: MessageId("m1".into()),
        reactions: vec![Reaction::default(); MAX_NESTED_ITEMS + 1],
    });
    backend.push_event(&Event::Call(CallEvent::Notice(CallNotice {
        conversation: ConversationId("c".repeat(calls::MAX_CALL_TEXT + 1)),
        kind: CallKind::Audio,
        peer: String::new(),
        what: NoticeKind::InProgress,
    })));
    backend.push_event(&Event::Unread {
        conversation: conv(),
        count: 1,
    });
    let mut got = Vec::new();
    loop {
        match tokio::time::timeout(Duration::from_secs(5), events.next()).await {
            Ok(Some(Event::Unread { .. })) => break,
            Ok(Some(e)) => got.push(e),
            other => panic!("no event after {got:?}: {other:?}"),
        }
    }
    assert_eq!(
        got,
        [ConnectionState::Reconnecting, ConnectionState::Connected]
            .repeat(2)
            .into_iter()
            .map(Event::Connection)
            .collect::<Vec<_>>()
    );
    assert_eq!(r.conversations(&acct(), 3).await.unwrap().len(), 3);
}

#[tokio::test]
async fn refused_events_do_not_use_up_the_credit_window() {
    let (backend, r, _s) = default_pair().await;
    let mut events = r.events(&acct()).await.unwrap();
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Connected))
    ));
    // More refused events than the window holds: each one must give its credit back.
    let refused = EVENT_WINDOW as usize + 44;
    for _ in 0..refused {
        backend.push_event(&Event::Call(CallEvent::Notice(CallNotice {
            conversation: ConversationId("c".repeat(calls::MAX_CALL_TEXT + 1)),
            kind: CallKind::Audio,
            peer: String::new(),
            what: NoticeKind::InProgress,
        })));
    }
    backend.push_event(&Event::Unread {
        conversation: conv(),
        count: 1,
    });
    let mut resyncs = 0;
    loop {
        match tokio::time::timeout(Duration::from_secs(5), events.next()).await {
            Ok(Some(Event::Unread { .. })) => break,
            Ok(Some(Event::Connection(ConnectionState::Reconnecting))) => resyncs += 1,
            Ok(Some(Event::Connection(ConnectionState::Connected))) => {}
            other => panic!("no event after {resyncs} resyncs: {other:?}"),
        }
    }
    assert_eq!(resyncs, refused);
}

// --- raw protocol ------------------------------------------------------------

struct Raw(UnixStream);

impl Raw {
    async fn send(&mut self, f: &Frame) {
        write_encoded(&mut self.0, &encode_frame(f).unwrap())
            .await
            .unwrap();
    }
    async fn recv(&mut self) -> Option<Frame> {
        tokio::time::timeout(Duration::from_secs(5), read_frame(&mut self.0))
            .await
            .expect("no frame in time")
            .ok()
            .flatten()
    }
    async fn hello(
        &mut self,
        version: u32,
        backend: &str,
        profile: &str,
        account: Option<AccountId>,
    ) -> Welcome {
        self.send(&Frame::Hello(Hello {
            wire_version: version,
            backend: backend.into(),
            profile: profile.into(),
            account,
        }))
        .await;
        match self.recv().await {
            Some(Frame::Welcome(w)) => w,
            other => panic!("no welcome: {other:?}"),
        }
    }
    async fn call(&mut self, id: u64, request: Request) -> Response {
        self.send(&Frame::Request { id, request }).await;
        loop {
            match self.recv().await.expect("answer") {
                Frame::Response { id: rid, response } if rid == id => return response,
                Frame::Data { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    }
}

async fn raw(serve: ServeOptions) -> (Raw, Served, Arc<FakeBackend>) {
    let backend = Arc::new(FakeBackend::default());
    let (a, b) = UnixStream::pair().unwrap();
    (
        Raw(a),
        tokio::spawn(serve_with(backend.clone(), b, serve)),
        backend,
    )
}

#[tokio::test]
async fn the_version_backend_and_profile_must_match() {
    let serve = ServeOptions {
        profile: Some("p1".into()),
        ..ServeOptions::default()
    };
    for (version, backend, profile) in [
        (WIRE_VERSION + 1, "fake", "p1"),
        (WIRE_VERSION, "other", "p1"),
        (WIRE_VERSION, "fake", "p2"),
    ] {
        let (mut c, served, _) = raw(serve.clone()).await;
        assert!(
            matches!(
                c.hello(version, backend, profile, None).await,
                Welcome::Rejected { .. }
            ),
            "{version} {backend} {profile}"
        );
        assert!(matches!(
            served.await.unwrap(),
            Err(WireError::Handshake(_))
        ));
    }
    let (mut c, _served, _) = raw(serve).await;
    assert!(matches!(
        c.hello(WIRE_VERSION, "fake", "p1", None).await,
        Welcome::Accepted { .. }
    ));
}

#[tokio::test]
async fn the_client_reports_a_refused_handshake() {
    let backend = Arc::new(FakeBackend::default());
    let (a, b) = UnixStream::pair().unwrap();
    tokio::spawn(serve_with(
        backend,
        b,
        ServeOptions {
            profile: Some("p1".into()),
            ..ServeOptions::default()
        },
    ));
    let mut o = opts();
    o.profile = "p2".into();
    let err = RemoteBackend::connect(a, o).await.err().expect("refused");
    assert_eq!(err.kind(), ErrorKind::Network);
}

#[tokio::test]
async fn a_hello_is_required_first() {
    let (mut c, served, _) = raw(ServeOptions::default()).await;
    c.send(&Frame::Ping { nonce: 1 }).await;
    assert!(matches!(
        served.await.unwrap(),
        Err(WireError::Handshake(_))
    ));
}

#[tokio::test]
async fn oversized_and_garbage_frames_close_the_connection() {
    use tokio::io::AsyncWriteExt;
    // A length above the limit: refused from the header, nothing is read.
    let (mut c, served, _) = raw(ServeOptions::default()).await;
    c.hello(WIRE_VERSION, "fake", "p", None).await;
    c.0.write_all(&((MAX_FRAME_BYTES + 1) as u32).to_be_bytes())
        .await
        .unwrap();
    assert!(matches!(served.await.unwrap(), Err(WireError::TooLarge(_))));

    // Garbage of a plausible length.
    let (mut c, served, _) = raw(ServeOptions::default()).await;
    c.hello(WIRE_VERSION, "fake", "p", None).await;
    let junk = vec![0xAB; 64];
    c.0.write_all(&(junk.len() as u32).to_be_bytes())
        .await
        .unwrap();
    c.0.write_all(&junk).await.unwrap();
    assert!(matches!(
        served.await.unwrap(),
        Err(WireError::Malformed(_))
    ));

    // A frame that stops half way: the stream ends, no hang.
    let (mut c, served, _) = raw(ServeOptions::default()).await;
    c.hello(WIRE_VERSION, "fake", "p", None).await;
    c.0.write_all(&100u32.to_be_bytes()).await.unwrap();
    c.0.write_all(&[1, 2, 3]).await.unwrap();
    drop(c);
    assert!(matches!(served.await.unwrap(), Err(WireError::Io(_))));

    // A frame only the server may send.
    let (mut c, served, _) = raw(ServeOptions::default()).await;
    c.hello(WIRE_VERSION, "fake", "p", None).await;
    c.send(&Frame::Response {
        id: 1,
        response: Response::Unit,
    })
    .await;
    assert!(matches!(
        served.await.unwrap(),
        Err(WireError::Malformed(_))
    ));
}

#[tokio::test]
async fn a_call_for_another_account_never_reaches_the_backend() {
    // Named in the handshake.
    let (mut c, _served, backend) = raw(ServeOptions::default()).await;
    c.hello(WIRE_VERSION, "fake", "p", Some(acct())).await;
    let other = AccountId("other@example.invalid".into());
    let r = c
        .call(
            1,
            Request::Conversations {
                account: other.clone(),
                limit: 5,
            },
        )
        .await;
    assert!(
        matches!(&r, Response::Err(e) if e.kind() == ErrorKind::NotFound),
        "{r:?}"
    );
    let r = c
        .call(
            2,
            Request::Conversations {
                account: acct(),
                limit: 5,
            },
        )
        .await;
    assert!(matches!(r, Response::Done { total: 5 }), "{r:?}");
    assert_eq!(calls(&backend), vec!["conversations:5".to_string()]);

    // Learned from the first account the backend reports.
    let (mut c, _served, backend) = raw(ServeOptions::default()).await;
    c.hello(WIRE_VERSION, "fake", "p", None).await;
    assert!(matches!(
        c.call(1, Request::Accounts).await,
        Response::Accounts(_)
    ));
    let r = c
        .call(
            2,
            Request::SendMessage {
                account: other.clone(),
                conversation: conv(),
                text: "x".into(),
            },
        )
        .await;
    assert!(matches!(&r, Response::Err(e) if e.kind() == ErrorKind::NotFound));
    assert!(
        !calls(&backend)
            .iter()
            .any(|s| s.starts_with("send_message"))
    );
    // Signing out frees the binding.
    assert!(matches!(
        c.call(3, Request::SignOut { account: acct() }).await,
        Response::Unit
    ));
    let r = c.call(4, Request::Events { account: other }).await;
    assert!(
        matches!(&r, Response::Err(e) if e.kind() == ErrorKind::NotFound),
        "the backend itself refuses: {r:?}"
    );
}

#[tokio::test]
async fn the_factory_requests_cover_the_own_profile_only() {
    let serve = ServeOptions {
        profile: Some("known".into()),
        factory: Some(Arc::new(FakeFactory)),
        ..ServeOptions::default()
    };
    let (mut c, _served, _) = raw(serve).await;
    c.hello(WIRE_VERSION, "fake", "known", None).await;
    assert_eq!(
        c.call(1, Request::FactoryId).await,
        Response::Text("fake".into())
    );
    assert_eq!(
        c.call(
            2,
            Request::FactoryCreate {
                profile: "known".into(),
                options: Default::default()
            }
        )
        .await,
        Response::Unit
    );
    assert!(matches!(
        c.call(
            3,
            Request::FactoryCreate {
                profile: "other".into(),
                options: Default::default()
            }
        )
        .await,
        Response::Err(_)
    ));
    // The factory knows two profiles; only the own one is reported.
    assert_eq!(
        c.call(4, Request::FactoryProfiles).await,
        Response::Strings(vec!["known".into()])
    );
    assert_eq!(
        c.call(
            5,
            Request::FactoryRemoveProfile {
                profile: "known".into()
            }
        )
        .await,
        Response::Unit
    );
    assert!(matches!(
        c.call(
            6,
            Request::FactoryRemoveProfile {
                profile: "other".into()
            }
        )
        .await,
        Response::Err(_)
    ));
    // A request id in use is refused, a cancel for an unknown id is harmless.
    c.send(&Frame::Request {
        id: 7,
        request: Request::SendMessage {
            account: acct(),
            conversation: conv(),
            text: "hang".into(),
        },
    })
    .await;
    c.send(&Frame::Request {
        id: 7,
        request: Request::Id,
    })
    .await;
    assert!(matches!(
        c.recv().await,
        Some(Frame::Response {
            id: 7,
            response: Response::Err(_)
        })
    ));
    c.send(&Frame::Cancel { id: 99 }).await;
    c.send(&Frame::Cancel { id: 7 }).await;
    assert_eq!(c.call(8, Request::Id).await, Response::Text("fake".into()));
    c.send(&Frame::Shutdown).await;
    assert!(matches!(c.recv().await, Some(Frame::Shutdown)));
}

#[tokio::test]
async fn dropping_the_client_ends_the_server_cleanly() {
    let (_b, r, served) = default_pair().await;
    drop(r);
    let result = tokio::time::timeout(Duration::from_secs(5), served)
        .await
        .expect("serve ends")
        .unwrap();
    assert!(result.is_ok(), "{result:?}");
}

#[tokio::test]
async fn a_server_that_goes_away_fails_the_calls_with_a_retryable_error() {
    let (backend, r, served) = default_pair().await;
    let r = Arc::new(r);
    let pending = {
        let r = r.clone();
        tokio::spawn(async move { r.send_message(&acct(), &conv(), "hang").await })
    };
    eventually("the call to arrive", || {
        calls(&backend).iter().any(|c| c == "send_message:hang")
    })
    .await;
    served.abort();
    let err = pending.await.unwrap().unwrap_err();
    assert!(err.is_retryable(), "{err:?}");
    assert_eq!(err.kind(), ErrorKind::Network);
}

// --- restart and heartbeat ------------------------------------------------------

/// Hands out the streams a test pushes.
struct TestLink {
    next: tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<BoxedStream>>,
    closed: Mutex<Vec<(u64, CloseReason)>>,
}

impl Link for TestLink {
    fn next_stream(&self, after: u64) -> BoxFuture<'_, Option<(u64, BoxedStream)>> {
        Box::pin(async move { self.next.lock().await.recv().await.map(|s| (after + 1, s)) })
    }
    fn on_closed(&self, generation: u64, reason: &CloseReason) {
        self.closed
            .lock()
            .unwrap()
            .push((generation, reason.clone()));
    }
}

fn test_link() -> (
    Arc<TestLink>,
    tokio::sync::mpsc::UnboundedSender<BoxedStream>,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    (
        Arc::new(TestLink {
            next: tokio::sync::Mutex::new(rx),
            closed: Mutex::new(Vec::new()),
        }),
        tx,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn events_and_settings_survive_a_restart_of_the_process() {
    let (link, streams) = test_link();
    let first = Arc::new(FakeBackend::default());
    let (a, b) = UnixStream::pair().unwrap();
    let served = tokio::spawn(serve_with(first.clone(), b, ServeOptions::default()));
    streams.send(Box::new(a)).unwrap();
    let r = Arc::new(RemoteBackend::new(opts(), link.clone(), None));
    r.ready().await.unwrap();
    let account = acct();

    let privacy = PrivacySettings {
        typing_indicator: false,
        ..PrivacySettings::default()
    };
    let policy = SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: true,
    };
    r.set_privacy(&account, &privacy).await.unwrap();
    r.set_security_policy(&account, &policy).await.unwrap();
    let mut events = r.events(&account).await.unwrap();
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Connected))
    ));
    first.push_event(&message_event(1));
    assert!(matches!(events.next().await, Some(Event::Message(_))));
    let pending = {
        let r = r.clone();
        tokio::spawn(async move { r.send_message(&acct(), &conv(), "hang").await })
    };
    eventually("the call to arrive", || {
        calls(&first).iter().any(|c| c == "send_message:hang")
    })
    .await;

    // The process dies.
    served.abort();
    let err = pending.await.unwrap().unwrap_err();
    assert!(
        err.is_retryable(),
        "in-flight calls fail retryably: {err:?}"
    );
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Reconnecting))
    ));
    eventually("the link to be told", || {
        !link.closed.lock().unwrap().is_empty()
    })
    .await;
    assert_eq!(link.closed.lock().unwrap()[0], (1, CloseReason::Eof));

    // The supervisor starts a new one.
    let second = Arc::new(FakeBackend::default());
    let (a, b) = UnixStream::pair().unwrap();
    tokio::spawn(serve_with(second.clone(), b, ServeOptions::default()));
    streams.send(Box::new(a)).unwrap();
    // The events continue on the same stream, from the new process.
    assert!(matches!(
        events.next().await,
        Some(Event::Connection(ConnectionState::Connected))
    ));
    second.push_event(&message_event(2));
    match events.next().await {
        Some(Event::Message(m)) => assert_eq!(m.id.0, "m2"),
        other => panic!("{other:?}"),
    }
    // The settings were handed to the new process before anything else.
    assert_eq!(second.privacy.lock().unwrap().as_ref(), Some(&privacy));
    assert_eq!(*second.policy.lock().unwrap(), Some(policy));
    assert!(r.accounts().await.is_ok());
    assert_eq!(r.generation(), Some(2));
}

#[tokio::test]
async fn a_silent_process_is_declared_dead_after_three_missed_pings() {
    let (link, streams) = test_link();
    let (a, mut peer) = UnixStream::pair().unwrap();
    streams.send(Box::new(a)).unwrap();
    // A peer that shakes hands and then says nothing.
    tokio::spawn(async move {
        let _ = read_frame(&mut peer).await;
        let welcome = Welcome::Accepted {
            wire_version: WIRE_VERSION,
            backend: "fake".into(),
            profile: "p1".into(),
            capabilities: Capabilities::default(),
            data_sheet: FakeBackend::default().data_sheet(),
            sandbox: Default::default(),
        };
        write_encoded(&mut peer, &encode_frame(&Frame::Welcome(welcome)).unwrap())
            .await
            .unwrap();
        std::future::pending::<()>().await;
    });
    let mut o = opts();
    o.ping_interval = Duration::from_millis(40);
    let r = RemoteBackend::new(o, link.clone(), None);
    r.ready().await.unwrap();
    let t = std::time::Instant::now();
    eventually("the heartbeat to fail", || {
        !link.closed.lock().unwrap().is_empty()
    })
    .await;
    assert_eq!(link.closed.lock().unwrap()[0].1, CloseReason::Heartbeat);
    assert!(
        t.elapsed() >= Duration::from_millis(100),
        "three intervals of silence first"
    );
    assert_eq!(r.accounts().await.unwrap_err().kind(), ErrorKind::Network);
}

#[tokio::test]
async fn capabilities_are_empty_before_the_handshake_and_refresh_waits_for_it() {
    let (link, streams) = test_link();
    let r = RemoteBackend::new(opts(), link, None);
    assert_eq!(r.capabilities(), Capabilities::default());
    let (a, b) = UnixStream::pair().unwrap();
    tokio::spawn(serve_with(
        Arc::new(FakeBackend::default()),
        b,
        ServeOptions::default(),
    ));
    streams.send(Box::new(a)).unwrap();
    // The trait method answers once the process has connected.
    Backend::refresh_capabilities(&r).await.unwrap();
    assert_eq!(r.capabilities(), FakeBackend::caps());
}
