// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The backend against the scripted fake of TDLib. No library is loaded and no
//! network is used; the API key pair below is made up.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use futures::StreamExt as _;
use serde_json::json;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    AccountId, AttachmentChunk, AttachmentId, AttachmentKind, AttachmentSource, AttachmentUpload,
    Backend, BackendFactory, BoxStream, ConnectionState, ConversationId, ConversationKind,
    ErrorKind, Event, Mention, MessageId, MuteSetting, NewPoll, OutgoingMessage, PrivacySettings,
    ProtectionLevel, ReactionAction, SecurityPolicy, SignInMethod, SignInOutcome, SignInPrompt,
    Verification,
};

use crate::backend::{TelegramBackend, TelegramFactory};
use crate::core::{Env, Timing};
use crate::fake::{
    ALICE, CHAT, CODE, Fake, ME, Media, PASSWORD, PHONE, SECRET_CHAT, STEP, TestKeyring,
};
use crate::secret::{
    CredentialSource, Credentials, FixedCredentials, MemoryStore, SecretStore as _,
};

const HASH: &str = "0123456789abcdef0123456789abcdef";

fn timing() -> Timing {
    Timing {
        request: Duration::from_secs(5),
        step: Duration::from_secs(5),
        confirm: Duration::from_millis(300),
        poll: Duration::from_millis(10),
        transfer: Duration::from_millis(400),
    }
}

/// A scratch data folder, removed at the end.
pub(crate) struct Dir(pub(crate) PathBuf);

impl Dir {
    pub(crate) fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "whinchat-telegram-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Rig {
    fake: Fake,
    dir: Dir,
    keyring: Arc<TestKeyring>,
}

impl Rig {
    fn new() -> Self {
        Self {
            fake: Fake::new(),
            dir: Dir::new(),
            keyring: Arc::new(TestKeyring::default()),
        }
    }

    fn env(&self, credentials: bool, keyring: bool) -> Env {
        let creds: Arc<dyn CredentialSource> = Arc::new(FixedCredentials(
            credentials.then(|| Credentials::new(4242, HASH).unwrap()),
        ));
        let store: Arc<dyn crate::secret::SecretStore> = if keyring {
            self.keyring.clone()
        } else {
            Arc::new(MemoryStore::default())
        };
        Env {
            td: self.fake.factory(),
            credentials: creds,
            key_store: store,
            root: Some(self.dir.0.clone()),
            timing: timing(),
            proxy: None,
        }
    }

    fn backend(&self) -> TelegramBackend {
        TelegramBackend::with_env("acct-1", self.env(true, true), SecurityPolicy::default())
            .unwrap()
    }

    /// A backend that finished the sign-in (no two-step password).
    async fn signed_in(&self) -> (TelegramBackend, AccountId) {
        let b = self.backend();
        let acc = sign_in(&b).await;
        (b, acc)
    }
}

async fn sign_in(b: &TelegramBackend) -> AccountId {
    let p = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap();
    let SignInOutcome::Next(p) = b.continue_sign_in(&p, PHONE).await.unwrap() else {
        panic!("a code is asked for");
    };
    match b.continue_sign_in(&p, CODE).await.unwrap() {
        SignInOutcome::Done(a) => a.id,
        SignInOutcome::Next(_) => panic!("no second step expected"),
    }
}

async fn next(s: &mut BoxStream<'static, Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(5), s.next())
        .await
        .expect("an event in time")
        .expect("the stream is open")
}

/// The next event that is not a connection change.
async fn next_content(s: &mut BoxStream<'static, Event>) -> Event {
    loop {
        let e = next(s).await;
        if !matches!(e, Event::Connection(_)) {
            return e;
        }
    }
}

fn kind<T>(r: Result<T, whinchat_protocol::Error>) -> ErrorKind {
    r.err().expect("an error").kind()
}

// ---- configuration ----

#[tokio::test]
async fn without_an_api_key_the_backend_is_not_configured_and_starts_nothing() {
    let rig = Rig::new();
    let b = TelegramBackend::with_env("acct-1", rig.env(false, true), SecurityPolicy::default())
        .unwrap();
    let e = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::SignInBlocked);
    assert!(e.message().contains("not configured") && e.message().contains("docs/telegram.md"));
    assert!(e.message().contains(crate::secret::ENV_API_ID));
    assert_eq!(rig.fake.world().clients, 0, "TDLib was not even started");
    assert!(b.accounts().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_profile_needs_a_plain_name() {
    let rig = Rig::new();
    for bad in ["", "../x", "a b"] {
        let r = TelegramBackend::with_env(bad, rig.env(true, true), SecurityPolicy::default());
        assert_eq!(r.unwrap_err().kind(), ErrorKind::InvalidInput, "{bad:?}");
    }
}

// ---- sign-in ----

#[tokio::test]
async fn the_sign_in_runs_phone_then_code_and_stores_the_session() {
    let rig = Rig::new();
    let b = rig.backend();
    let p = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap();
    assert_eq!(p.user_code.as_deref(), Some("phone"));
    assert!(p.needs_response && p.url.is_empty());
    // Nothing that is not a phone number goes to Telegram.
    assert_eq!(
        kind(b.continue_sign_in(&p, "call me").await),
        ErrorKind::InvalidInput
    );
    assert!(
        rig.fake
            .requests_of("setAuthenticationPhoneNumber")
            .is_empty()
    );
    // A well-formed number that Telegram does not take: the same prompt stays valid.
    assert_eq!(
        kind(b.continue_sign_in(&p, "+4915550000999").await),
        ErrorKind::InvalidInput
    );
    let SignInOutcome::Next(p) = b.continue_sign_in(&p, " +49 1555 0000001 ").await.unwrap() else {
        panic!("a code is asked for");
    };
    assert_eq!(p.user_code.as_deref(), Some("code"));
    assert_eq!(
        rig.fake
            .requests_of("setAuthenticationPhoneNumber")
            .last()
            .unwrap()["phone_number"],
        PHONE
    );
    assert_eq!(
        kind(b.continue_sign_in(&p, "99999").await),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(b.continue_sign_in(&p, "12 ab").await),
        ErrorKind::InvalidInput
    );
    let SignInOutcome::Done(account) = b.continue_sign_in(&p, "12 345").await.unwrap() else {
        panic!("done");
    };
    assert_eq!(
        (account.id.0.as_str(), account.display_name.as_str()),
        ("1000", "Demo User")
    );
    assert_eq!(b.accounts().await.unwrap(), vec![account]);

    // TDLib got the made-up key pair, an encrypted database in the profile's
    // own folder (mode 0700), and the key is in the keyring.
    let w = rig.fake.world();
    let params = &w.params_seen[0];
    assert_eq!(params["api_id"], 4242);
    assert_eq!(params["api_hash"], HASH);
    let key = params["database_encryption_key"].as_str().unwrap();
    assert!(key.len() >= 43);
    assert_eq!(rig.keyring.get().unwrap().as_deref(), Some(key));
    let db = PathBuf::from(params["database_directory"].as_str().unwrap());
    assert!(db.starts_with(&rig.dir.0) && db.ends_with("telegram/acct-1/db"));
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(
        std::fs::metadata(&db).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(params["use_secret_chats"], true);
    assert!(rig.dir.0.join("telegram/acct-1/profile.json").is_file());
}

#[tokio::test]
async fn a_two_step_password_is_a_third_prompt() {
    let rig = Rig::new();
    rig.fake.world().knobs.two_step = true;
    let b = rig.backend();
    let p = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap();
    let SignInOutcome::Next(p) = b.continue_sign_in(&p, PHONE).await.unwrap() else {
        panic!()
    };
    let SignInOutcome::Next(p) = b.continue_sign_in(&p, CODE).await.unwrap() else {
        panic!()
    };
    assert_eq!(p.user_code.as_deref(), Some("password"));
    assert_eq!(
        kind(b.continue_sign_in(&p, "").await),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(b.continue_sign_in(&p, "wrong").await),
        ErrorKind::InvalidInput
    );
    assert!(matches!(
        b.continue_sign_in(&p, PASSWORD).await.unwrap(),
        SignInOutcome::Done(_)
    ));
}

#[tokio::test]
async fn steps_out_of_order_and_old_prompts_are_refused() {
    let rig = Rig::new();
    let b = rig.backend();
    let p = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap();
    // A code while the phone number is asked for.
    let wrong_step = SignInPrompt {
        user_code: Some("code".into()),
        ..p.clone()
    };
    assert_eq!(
        kind(b.continue_sign_in(&wrong_step, CODE).await),
        ErrorKind::InvalidInput
    );
    // A prompt of an earlier sign-in.
    let old = SignInPrompt {
        id: p.id + 7,
        ..p.clone()
    };
    assert_eq!(
        kind(b.continue_sign_in(&old, PHONE).await),
        ErrorKind::InvalidInput
    );
    // The one-shot method of the trait is not how Telegram signs in.
    assert_eq!(
        kind(b.complete_sign_in(&p, Some("x")).await),
        ErrorKind::Unsupported
    );
    assert!(
        rig.fake
            .requests_of("setAuthenticationPhoneNumber")
            .is_empty()
    );
}

#[tokio::test]
async fn an_unsupported_sign_in_step_ends_the_sign_in_clearly() {
    let rig = Rig::new();
    rig.fake.world().knobs.register = true;
    let b = rig.backend();
    let p = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap();
    let e = b.continue_sign_in(&p, PHONE).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::SignInBlocked);
    assert!(e.message().contains("official app"));
}

#[tokio::test]
async fn too_old_a_tdlib_is_refused_before_any_login_data_is_sent() {
    let rig = Rig::new();
    rig.fake.world().knobs.version = "1.7.0".into();
    let b = rig.backend();
    let e = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
    assert!(e.message().contains("too old"));
    assert!(rig.fake.world().params_seen.is_empty());
}

#[tokio::test]
async fn a_flood_wait_is_rate_limiting() {
    let rig = Rig::new();
    rig.fake.world().knobs.fail.insert(
        "setAuthenticationPhoneNumber".into(),
        (420, "FLOOD_WAIT_300"),
    );
    let b = rig.backend();
    let p = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap();
    let e = b.continue_sign_in(&p, PHONE).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::RateLimited);
    assert!(e.is_retryable() && e.message().contains("300"));
}

#[tokio::test]
async fn a_hung_tdlib_is_a_network_error_not_a_hang() {
    let rig = Rig::new();
    rig.fake.world().knobs.mute = true;
    let mut env = rig.env(true, true);
    env.timing.step = Duration::from_millis(200);
    env.timing.request = Duration::from_millis(200);
    let b = TelegramBackend::with_env("acct-1", env, SecurityPolicy::default()).unwrap();
    let e = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Network);
}

#[tokio::test]
async fn the_session_survives_a_restart_with_the_same_key() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    drop(b);
    let b2 = rig.backend();
    // No prompt: TDLib opens its database with the key from the keyring.
    let accounts = b2.accounts().await.unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, acc);
    let w = rig.fake.world();
    assert_eq!(w.params_seen.len(), 2);
    assert_eq!(
        w.params_seen[0]["database_encryption_key"],
        w.params_seen[1]["database_encryption_key"]
    );
    drop(w);
    assert_eq!(
        rig.fake.requests_of("close").len(),
        1,
        "the first client was closed"
    );
}

#[tokio::test]
async fn without_a_keyring_nothing_is_kept() {
    let rig = Rig::new();
    let b = TelegramBackend::with_env("acct-1", rig.env(true, false), SecurityPolicy::default())
        .unwrap();
    let acc = sign_in(&b).await;
    assert_eq!(b.accounts().await.unwrap().len(), 1);
    assert!(
        !rig.dir.0.join("telegram/acct-1/profile.json").exists(),
        "no marker without a keyring"
    );
    drop(b);
    let b2 = TelegramBackend::with_env("acct-1", rig.env(true, false), SecurityPolicy::default())
        .unwrap();
    assert!(b2.accounts().await.unwrap().is_empty());
    assert_ne!(acc.0, "");
}

#[tokio::test]
async fn a_lost_session_asks_to_sign_in_again() {
    let rig = Rig::new();
    let (b, _) = rig.signed_in().await;
    drop(b);
    rig.fake.world().signed_in = false; // the server revoked the session
    let b2 = rig.backend();
    assert_eq!(kind(b2.accounts().await), ErrorKind::SessionExpired);
}

#[tokio::test]
async fn sign_out_removes_everything_stored() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    b.sign_out(&acc).await.unwrap();
    assert_eq!(rig.fake.requests_of("logOut").len(), 1);
    assert!(!rig.fake.world().signed_in);
    assert!(rig.keyring.get().unwrap().is_none());
    assert!(!rig.dir.0.join("telegram/acct-1/profile.json").exists());
    assert!(!rig.dir.0.join("telegram/acct-1/db").exists());
    assert!(b.accounts().await.unwrap().is_empty());
    assert_eq!(kind(b.sign_out(&acc).await), ErrorKind::NotSignedIn);
}

// ---- reading ----

#[tokio::test]
async fn the_conversations_come_with_kind_title_unread_and_preview() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let list = b.conversations(&acc, 50).await.unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id.0, CHAT.to_string());
    assert_eq!(list[0].title, "Alice Example");
    assert_eq!(list[0].kind, ConversationKind::Direct);
    assert_eq!(list[0].unread, 2);
    assert_eq!(list[0].preview.as_deref(), Some("How are you?"));
    assert!(list[0].last_activity_ms.is_some());
    assert_eq!(b.conversations(&acc, 1).await.unwrap().len(), 1);
    // Another account is not this one.
    assert_eq!(
        kind(b.conversations(&AccountId("7".into()), 5).await),
        ErrorKind::NotFound
    );
}

#[tokio::test]
async fn a_short_load_of_tdlib_is_no_end_of_the_list() {
    let rig = Rig::new();
    rig.fake.add_groups(5);
    rig.fake.world().knobs.load_step = Some(2);
    let (b, acc) = rig.signed_in().await;
    let mut cursor: Option<String> = None;
    let mut seen = Vec::new();
    for _ in 0..8 {
        let p = b
            .conversations_page(&acc, cursor.as_deref(), 3)
            .await
            .unwrap();
        seen.extend(p.conversations.into_iter().map(|c| c.id.0));
        cursor = p.next;
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none(), "the list ends after the 404 of TDLib");
    assert_eq!(seen.len(), 7, "{seen:?}");
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 7, "no chat twice");
}

#[tokio::test]
async fn the_chat_list_comes_in_pages_and_the_service_searches_titles() {
    let rig = Rig::new();
    rig.fake.add_groups(5);
    let (b, acc) = rig.signed_in().await;
    assert!(b.capabilities().conversation_paging && b.capabilities().conversation_search);
    // Seven chats in pages of three.
    let mut cursor: Option<String> = None;
    let mut seen = Vec::new();
    for _ in 0..5 {
        let p = b
            .conversations_page(&acc, cursor.as_deref(), 3)
            .await
            .unwrap();
        seen.extend(p.conversations.into_iter().map(|c| c.id.0));
        cursor = p.next;
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none(), "the list ends");
    assert_eq!(seen.len(), 7, "{seen:?}");
    seen.dedup();
    assert_eq!(seen.len(), 7, "no chat twice");
    // One `loadChats` per page, never a burst.
    assert!(rig.fake.requests_of("loadChats").len() <= 4);
    for bad in ["x", "-3", "99999999"] {
        assert_eq!(
            kind(b.conversations_page(&acc, Some(bad), 3).await),
            ErrorKind::InvalidInput,
            "{bad}"
        );
    }
    let found = b.search_conversations(&acc, "group 3", 10).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "Group 3");
    assert_eq!(
        rig.fake.requests_of("searchChatsOnServer")[0]["query"],
        "group 3"
    );
    assert!(
        b.search_conversations(&acc, "  ", 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        kind(b.conversations_page(&AccountId("7".into()), None, 3).await),
        ErrorKind::NotFound
    );
}

#[tokio::test]
async fn messages_are_oldest_first_with_names_and_survive_a_short_first_answer() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    rig.fake.world().knobs.short_history = true;
    let conv = ConversationId(CHAT.to_string());
    let list = b.messages(&acc, &conv, 10).await.unwrap();
    let texts: Vec<_> = list.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["Hello from Alice", "Hi Alice", "How are you?"]);
    assert_eq!(list[0].sender.name, "Alice Example");
    assert_eq!(list[0].sender.id, Some(AccountId(ALICE.to_string())));
    assert!(!list[0].from_me && list[1].from_me);
    assert!(list[0].sent_at_ms.is_some());
    // A window smaller than the history keeps the newest ones.
    let two = b.messages(&acc, &conv, 2).await.unwrap();
    assert_eq!(two.len(), 2);
    assert_eq!(two[1].text, "How are you?");
    assert_eq!(
        kind(b.messages(&acc, &ConversationId("x".into()), 5).await),
        ErrorKind::InvalidInput
    );
}

// ---- writing ----

#[tokio::test]
async fn a_message_is_sent_and_confirmed() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let mut events = b.events(&acc).await.unwrap();
    b.send_message(&acc, &conv, "Good, thanks").await.unwrap();
    let req = rig.fake.requests_of("sendMessage").pop().unwrap();
    assert_eq!(req["chat_id"], CHAT);
    assert_eq!(req["input_message_content"]["text"]["text"], "Good, thanks");
    // The own message arrives once, as sent (not as the pending local copy).
    let Event::Message(m) = next_content(&mut events).await else {
        panic!("a message")
    };
    assert!(m.from_me && m.text == "Good, thanks");
    assert!(m.id.0.parse::<i64>().unwrap() > 10 * STEP);
    assert!(
        b.messages(&acc, &conv, 10)
            .await
            .unwrap()
            .iter()
            .any(|x| x.id == m.id)
    );
}

#[tokio::test]
async fn replies_and_mentions_are_sent_with_utf16_offsets() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let msg = OutgoingMessage {
        format: None,
        text: "😀 hi @Alice".into(),
        reply_to: Some(MessageId(STEP.to_string())),
        mentions: vec![Mention {
            start: 5,
            len: 6,
            account_or_user_id: AccountId(ALICE.to_string()),
        }],
    };
    b.send_message_with(&acc, &conv, &msg).await.unwrap();
    let req = rig.fake.requests_of("sendMessage").pop().unwrap();
    assert_eq!(req["reply_to"]["@type"], "inputMessageReplyToMessage");
    assert_eq!(req["reply_to"]["message_id"], STEP);
    let e = &req["input_message_content"]["text"]["entities"][0];
    assert_eq!(
        (e["offset"].as_i64(), e["length"].as_i64()),
        (Some(6), Some(6))
    );
    assert_eq!(e["type"]["user_id"], ALICE);
    // What was sent reads back as the same quote and mention.
    let sent = b.messages(&acc, &conv, 1).await.unwrap().pop().unwrap();
    assert_eq!(sent.mentions, msg.mentions);
    assert_eq!(sent.reply_to.unwrap().id.0, STEP.to_string());
}

#[tokio::test]
async fn bad_messages_never_reach_telegram() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    assert_eq!(
        kind(b.send_message(&acc, &conv, "  ").await),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(b.send_message(&acc, &conv, &"x".repeat(4097)).await),
        ErrorKind::InvalidInput
    );
    let bad_mention = OutgoingMessage {
        text: "hi".into(),
        mentions: vec![Mention {
            start: 0,
            len: 9,
            account_or_user_id: AccountId("5".into()),
        }],
        ..OutgoingMessage::default()
    };
    assert_eq!(
        kind(b.send_message_with(&acc, &conv, &bad_mention).await),
        ErrorKind::InvalidInput
    );
    let bad_reply = OutgoingMessage {
        text: "hi".into(),
        reply_to: Some(MessageId("-3".into())),
        ..OutgoingMessage::default()
    };
    assert_eq!(
        kind(b.send_message_with(&acc, &conv, &bad_reply).await),
        ErrorKind::InvalidInput
    );
    assert!(rig.fake.requests_of("sendMessage").is_empty());
}

#[tokio::test]
async fn a_refused_send_reports_why() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    rig.fake.world().knobs.reject_send = Some((403, "CHAT_WRITE_FORBIDDEN"));
    let conv = ConversationId(CHAT.to_string());
    assert_eq!(
        kind(b.send_message(&acc, &conv, "hi").await),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        kind(
            b.send_message(&acc, &ConversationId("999".into()), "hi")
                .await
        ),
        ErrorKind::NotFound
    );
}

#[tokio::test]
async fn offline_a_message_is_queued_and_arrives_when_sent() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    rig.fake.world().knobs.offline = true;
    let conv = ConversationId(CHAT.to_string());
    let mut events = b.events(&acc).await.unwrap();
    // TDLib keeps it; the call does not fail and does not wait for ever.
    b.send_message(&acc, &conv, "later").await.unwrap();
    assert_eq!(
        rig.fake.requests_of("sendMessage").len(),
        1,
        "sent once, never retried here"
    );
    // No event for the local copy.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), next_content(&mut events))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_queued_message_that_fails_later_shows_as_failed() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    rig.fake.world().knobs.offline = true;
    let conv = ConversationId(CHAT.to_string());
    let mut events = b.events(&acc).await.unwrap();
    b.send_message(&acc, &conv, "later").await.unwrap();
    // Back online, Telegram refuses it (the person was restricted meanwhile).
    rig.fake.push(
        &json!({"@type": "updateMessageSendFailed", "old_message_id": 77,
        "error": {"code": 403, "message": "CHAT_WRITE_FORBIDDEN"},
        "message": {"@type": "message", "id": 78, "chat_id": CHAT, "date": 1_700_000_000,
            "is_outgoing": true, "sender_id": {"@type": "messageSenderUser", "user_id": ME},
            "sending_state": {"@type": "messageSendingStateFailed"},
            "content": {"@type": "messageText", "text": {"@type": "formattedText",
                "text": "later", "entities": []}}}}),
    );
    let Event::Message(m) = next_content(&mut events).await else {
        panic!("the failed message")
    };
    assert!(m.failed && m.from_me && m.text == "later");
    assert_eq!(
        rig.fake.requests_of("sendMessage").len(),
        1,
        "never sent again"
    );
}

#[tokio::test]
async fn a_message_that_failed_at_once_is_an_error() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    rig.fake.world().knobs.failed_at_once = true;
    let conv = ConversationId(CHAT.to_string());
    assert_eq!(
        kind(b.send_message(&acc, &conv, "hi").await),
        ErrorKind::PermissionDenied
    );
}

#[tokio::test]
async fn edit_delete_and_react_follow_the_privacy_switches() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let mine = MessageId((2 * STEP).to_string());
    let caps = b.capabilities();
    assert!(
        caps.edit_messages
            && caps.delete_messages
            && caps.reactions
            && caps.replies
            && caps.mentions
    );
    let mut events = b.events(&acc).await.unwrap();

    b.edit_message(&acc, &conv, &mine, "Hi Alice!", &[])
        .await
        .unwrap();
    let Event::MessageEdited(m) = next_content(&mut events).await else {
        panic!("edited")
    };
    assert!(m.edited && m.text == "Hi Alice!" && m.id == mine && m.from_me);

    b.react(&acc, &conv, &mine, "👍", ReactionAction::Add)
        .await
        .unwrap();
    let Event::ReactionsChanged {
        reactions, message, ..
    } = next_content(&mut events).await
    else {
        panic!("reactions")
    };
    assert_eq!(message, mine);
    assert_eq!(
        (
            reactions[0].emoji.as_str(),
            reactions[0].count,
            reactions[0].mine
        ),
        ("👍", 1, true)
    );
    b.react(&acc, &conv, &mine, "👍", ReactionAction::Remove)
        .await
        .unwrap();
    let Event::ReactionsChanged { reactions, .. } = next_content(&mut events).await else {
        panic!()
    };
    assert!(reactions.is_empty());
    assert_eq!(
        kind(b.react(&acc, &conv, &mine, "", ReactionAction::Add).await),
        ErrorKind::InvalidInput
    );

    b.delete_message(&acc, &conv, &mine).await.unwrap();
    assert_eq!(rig.fake.requests_of("deleteMessages")[0]["revoke"], true);
    let Event::MessageDeleted {
        message,
        conversation,
    } = next_content(&mut events).await
    else {
        panic!("deleted")
    };
    assert_eq!((message, conversation), (mine.clone(), conv.clone()));

    // Switched off: hidden, and refused before any request.
    let mut settings = PrivacySettings::default();
    settings.disabled_features.insert(feature::REACTIONS.into());
    settings.disabled_features.insert(feature::EDIT.into());
    b.set_privacy(&acc, &settings).await.unwrap();
    let caps = b.capabilities();
    assert!(!caps.reactions && !caps.edit_messages && !caps.delete_messages);
    let before = rig.fake.world().requests.len();
    assert_eq!(
        kind(b.react(&acc, &conv, &mine, "👍", ReactionAction::Add).await),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        kind(b.edit_message(&acc, &conv, &mine, "x", &[]).await),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        kind(b.delete_message(&acc, &conv, &mine).await),
        ErrorKind::PermissionDenied
    );
    assert_eq!(rig.fake.world().requests.len(), before);
}

#[tokio::test]
async fn reading_a_chat_is_reported_only_when_allowed() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    b.conversations(&acc, 10).await.unwrap(); // fills the chat cache
    let mut events = b.events(&acc).await.unwrap();
    let off = PrivacySettings {
        read_receipts: false,
        ..PrivacySettings::default()
    };
    b.set_privacy(&acc, &off).await.unwrap();
    b.mark_read(&acc, &conv).await.unwrap();
    assert!(rig.fake.requests_of("viewMessages").is_empty());
    b.set_privacy(&acc, &PrivacySettings::default())
        .await
        .unwrap();
    b.mark_read(&acc, &conv).await.unwrap();
    let view = rig.fake.requests_of("viewMessages").pop().unwrap();
    assert_eq!(view["message_ids"][0], 3 * STEP);
    let Event::Unread {
        conversation,
        count,
    } = next_content(&mut events).await
    else {
        panic!()
    };
    assert_eq!((conversation, count), (conv, 0));
}

#[tokio::test]
async fn a_chat_is_marked_unread_and_muted_on_the_service() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let caps = b.capabilities();
    assert!(caps.mark_unread && caps.mute_chats);
    let find = |list: Vec<whinchat_protocol::Conversation>| {
        list.into_iter().find(|c| c.id == conv).unwrap()
    };
    // Read chat: marked as unread counts as one, and reading takes the count away again.
    b.conversations(&acc, 10).await.unwrap();
    let mut events = b.events(&acc).await.unwrap();
    b.mark_unread(&acc, &conv, true).await.unwrap();
    let ask = rig
        .fake
        .requests_of("toggleChatIsMarkedAsUnread")
        .pop()
        .unwrap();
    assert_eq!(
        (
            ask["chat_id"].as_i64(),
            ask["is_marked_as_unread"].as_bool()
        ),
        (Some(CHAT), Some(true))
    );
    let Event::Unread {
        conversation,
        count,
    } = next_content(&mut events).await
    else {
        panic!("unread")
    };
    assert_eq!((conversation, count >= 1), (conv.clone(), true));
    assert!(find(b.conversations(&acc, 10).await.unwrap()).unread >= 1);
    b.mark_unread(&acc, &conv, false).await.unwrap();
    let Event::Unread { count, .. } = next_content(&mut events).await else {
        panic!("unread")
    };
    assert_eq!(count, find(b.conversations(&acc, 10).await.unwrap()).unread);

    // Muted for a time: seconds, never zero; for good: the largest value; off: zero.
    let in_an_hour = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
        + 3_600_000;
    b.set_muted(&acc, &conv, MuteSetting::Until(in_an_hour))
        .await
        .unwrap();
    let ask = rig
        .fake
        .requests_of("setChatNotificationSettings")
        .pop()
        .unwrap();
    let secs = ask["notification_settings"]["mute_for"].as_i64().unwrap();
    assert!((3_590..=3_600).contains(&secs), "{secs}");
    assert_eq!(ask["notification_settings"]["use_default_mute_for"], false);
    assert!(find(b.conversations(&acc, 10).await.unwrap()).muted);
    b.set_muted(&acc, &conv, MuteSetting::Forever)
        .await
        .unwrap();
    let ask = rig
        .fake
        .requests_of("setChatNotificationSettings")
        .pop()
        .unwrap();
    assert_eq!(
        ask["notification_settings"]["mute_for"],
        i64::from(i32::MAX)
    );
    // A time in the past is still a mute of one second, not "off".
    b.set_muted(&acc, &conv, MuteSetting::Until(1))
        .await
        .unwrap();
    let ask = rig
        .fake
        .requests_of("setChatNotificationSettings")
        .pop()
        .unwrap();
    assert_eq!(ask["notification_settings"]["mute_for"], 1);
    b.set_muted(&acc, &conv, MuteSetting::Off).await.unwrap();
    let ask = rig
        .fake
        .requests_of("setChatNotificationSettings")
        .pop()
        .unwrap();
    assert_eq!(ask["notification_settings"]["mute_for"], 0);
    assert!(!find(b.conversations(&acc, 10).await.unwrap()).muted);
    // A chat id that is not one never reaches TDLib.
    let before = rig.fake.world().requests.len();
    assert_eq!(
        kind(b.mark_unread(&acc, &ConversationId("x".into()), true).await),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(
            b.set_muted(&acc, &ConversationId("x".into()), MuteSetting::Forever)
                .await
        ),
        ErrorKind::InvalidInput
    );
    assert_eq!(rig.fake.world().requests.len(), before);
}

// ---- events ----

#[tokio::test]
async fn updates_become_events() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let mut events = b.events(&acc).await.unwrap();

    let m = rig.fake.incoming(CHAT, "Are you there?");
    let Event::Message(got) = next_content(&mut events).await else {
        panic!("message")
    };
    assert_eq!(got.text, "Are you there?");
    assert_eq!(
        (got.conversation.clone(), got.sender.name.as_str()),
        (conv.clone(), "Alice Example")
    );
    assert!(!got.from_me);
    assert_eq!(got.id.0, m["id"].to_string());

    rig.fake.push(
        &json!({"@type": "updateChatReadInbox", "chat_id": CHAT, "unread_count": 3,
        "last_read_inbox_message_id": 0}),
    );
    assert!(matches!(next_content(&mut events).await,
        Event::Unread { count: 3, conversation } if conversation == conv));

    rig.fake
        .push(&json!({"@type": "updateUserStatus", "user_id": ALICE,
        "status": {"@type": "userStatusOnline", "expires": 1}}));
    assert!(matches!(
        next_content(&mut events).await,
        Event::Presence {
            presence: whinchat_protocol::Presence::Available,
            ..
        }
    ));

    // A deletion from the local cache only is not a deletion on the server.
    rig.fake
        .push(&json!({"@type": "updateDeleteMessages", "chat_id": CHAT,
        "message_ids": [5], "is_permanent": false, "from_cache": true}));
    rig.fake
        .push(&json!({"@type": "updateDeleteMessages", "chat_id": CHAT,
        "message_ids": [6], "is_permanent": true, "from_cache": false}));
    assert!(matches!(next_content(&mut events).await,
        Event::MessageDeleted { message, .. } if message.0 == "6"));

    // Garbage and unknown updates are ignored.
    rig.fake
        .push(&json!({"@type": "updateSomethingNew", "x": [1, 2]}));
    rig.fake
        .push(&json!({"@type": "updateNewMessage", "message": {"id": "x"}}));
    rig.fake.push(&json!({"@type": "updateChatReadInbox"}));
    rig.fake.incoming(CHAT, "still working");
    assert!(
        matches!(next_content(&mut events).await, Event::Message(m) if m.text == "still working")
    );
}

#[tokio::test]
async fn presence_events_follow_the_privacy_switch() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let mut events = b.events(&acc).await.unwrap();
    let mut settings = PrivacySettings::default();
    settings.disabled_features.insert(feature::PRESENCE.into());
    b.set_privacy(&acc, &settings).await.unwrap();
    rig.fake
        .push(&json!({"@type": "updateUserStatus", "user_id": ALICE,
        "status": {"@type": "userStatusOnline"}}));
    rig.fake.incoming(CHAT, "marker");
    assert!(matches!(next_content(&mut events).await, Event::Message(_)));
}

#[tokio::test]
async fn the_connection_state_is_reported_and_a_reconnect_is_seen() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let mut events = b.events(&acc).await.unwrap();
    let state = |t: &str| json!({"@type": "updateConnectionState", "state": {"@type": t}});
    rig.fake.push(&state("connectionStateConnecting"));
    assert_eq!(
        next(&mut events).await,
        Event::Connection(ConnectionState::Reconnecting)
    );
    // The same state twice is one event.
    rig.fake.push(&state("connectionStateWaitingForNetwork"));
    rig.fake.push(&state("connectionStateReady"));
    assert_eq!(
        next(&mut events).await,
        Event::Connection(ConnectionState::Connected)
    );
    // A new subscriber learns the current state first.
    let mut late = b.events(&acc).await.unwrap();
    assert_eq!(
        next(&mut late).await,
        Event::Connection(ConnectionState::Connected)
    );
}

#[tokio::test]
async fn a_closed_client_is_started_again_by_the_next_call() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    assert_eq!(rig.fake.world().clients, 1);
    rig.fake.push(&json!({"@type": "updateAuthorizationState",
        "authorization_state": {"@type": "authorizationStateClosed"}}));
    // The database says signed in, so the new client opens it without a prompt.
    let list = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match b.conversations(&acc, 5).await {
                Ok(l) if rig.fake.world().clients == 2 => return l,
                _ => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    })
    .await
    .expect("restarted in time");
    assert_eq!(list.len(), 2);
    assert_eq!(rig.fake.world().clients, 2);
}

#[tokio::test]
async fn a_request_on_a_client_that_closes_fails_at_once_not_after_the_timeout() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    rig.fake.world().knobs.mute = true; // the next request is never answered
    let call = b.conversations(&acc, 5);
    let close = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        rig.fake.push(&json!({"@type": "updateAuthorizationState",
            "authorization_state": {"@type": "authorizationStateClosed"}}));
    };
    let started = std::time::Instant::now();
    let (result, ()) = tokio::join!(call, close);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Network);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "no wait for the 5 s timeout"
    );
}

// ---- protection ----

#[tokio::test]
async fn cloud_chats_are_encrypted_and_secret_chats_are_end_to_end() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    b.conversations(&acc, 10).await.unwrap();
    let cloud = b
        .security(&acc, Some(&ConversationId(CHAT.to_string())))
        .await
        .unwrap();
    assert_eq!(cloud.level(), ProtectionLevel::Encrypted);
    assert!(cloud.transport.secure && !cloud.transport.post_quantum);
    assert_eq!(cloud.transport.tls_version.as_deref(), Some("MTProto 2.0"));
    assert!(!cloud.end_to_end.enabled);
    let secret = b
        .security(&acc, Some(&ConversationId(SECRET_CHAT.to_string())))
        .await
        .unwrap();
    assert_eq!(secret.level(), ProtectionLevel::EndToEnd);
    assert_eq!(secret.end_to_end.verification, Verification::Unverified);
    assert_eq!(
        b.security(&acc, None).await.unwrap().level(),
        ProtectionLevel::Encrypted
    );
    assert_eq!(
        kind(b.security(&AccountId("7".into()), None).await),
        ErrorKind::NotFound
    );
}

#[tokio::test]
async fn a_post_quantum_requirement_refuses_everything() {
    let rig = Rig::new();
    let strict = SecurityPolicy {
        require_quantum_safe: true,
        ..SecurityPolicy::default()
    };
    let b = TelegramBackend::with_env("acct-1", rig.env(true, true), strict).unwrap();
    let e = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
    assert_eq!(rig.fake.world().clients, 0);

    // The rule set later closes a client that is up.
    let (b, acc) = rig.signed_in().await;
    b.set_security_policy(&acc, &strict).await.unwrap();
    assert_eq!(rig.fake.requests_of("close").len(), 1);
    assert_eq!(
        kind(b.conversations(&acc, 5).await),
        ErrorKind::InsecureConnection
    );
    assert_eq!(
        kind(
            b.send_message(&acc, &ConversationId(CHAT.to_string()), "x")
                .await
        ),
        ErrorKind::InsecureConnection
    );
    b.set_security_policy(&acc, &SecurityPolicy::default())
        .await
        .unwrap();
    assert!(b.conversations(&acc, 5).await.is_ok());
}

// ---- what is offered ----

#[tokio::test]
async fn the_backend_offers_only_what_the_tests_prove() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let c = b.capabilities();
    assert!(c.stepwise_sign_in && c.read_receipts);
    assert!(c.attachments && c.max_attachment_bytes == whinchat_protocol::MAX_ATTACHMENT_BYTES);
    assert!(!c.calendar && !c.calendar_read && !c.calendar_write);
    assert!(!c.people_search && !c.typing_indicator && !c.presence && !c.calls && !c.link_previews);
    assert_eq!(
        kind(b.search_people(&acc, "a", 5).await),
        ErrorKind::Unsupported
    );
    assert_eq!(kind(b.list_calendars(&acc).await), ErrorKind::Unsupported);
    assert_eq!(
        kind(b.set_presence(&acc, None).await),
        ErrorKind::Unsupported
    );
    assert_eq!(
        b.presence(&acc).await.unwrap(),
        whinchat_protocol::Presence::Unknown
    );
}

#[test]
fn the_data_sheet_lists_every_host_and_no_key() {
    let rig = Rig::new();
    let b = rig.backend();
    let sheet = b.data_sheet();
    assert_eq!(sheet.backend, "telegram");
    for h in crate::DATA_CENTERS
        .iter()
        .chain(crate::CONFIG_FALLBACK_HOSTS)
    {
        assert!(
            sheet.flows.iter().flat_map(|f| &f.hosts).any(|x| x == h),
            "{h}"
        );
    }
    assert!(sheet.lists("web.telegram.org") && sheet.lists("dns.google"));
    let files = sheet
        .flows
        .iter()
        .find(|f| f.feature == feature::ATTACHMENTS)
        .unwrap();
    assert!(files.optional && files.categories == [whinchat_protocol::DataCategory::Files]);
    assert!(!sheet.lists("example.invalid"));
    let fallback = sheet
        .flows
        .iter()
        .find(|f| f.feature == "config-fallback")
        .unwrap();
    assert!(fallback.third_party);
    // The first-party flows are all Telegram's own.
    assert!(
        sheet
            .flows
            .iter()
            .filter(|f| f.feature != "config-fallback")
            .all(|f| !f.third_party)
    );
    let text = format!("{sheet:?}");
    assert!(!text.contains(HASH));
}

#[tokio::test]
async fn no_secret_reaches_an_error_or_a_debug_output() {
    let rig = Rig::new();
    rig.fake.world().knobs.two_step = true;
    let b = rig.backend();
    let mut seen = vec![format!("{b:?}")];
    let p = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap();
    seen.push(format!(
        "{:?}",
        b.continue_sign_in(&p, "+4915550000999").await
    ));
    let SignInOutcome::Next(p) = b.continue_sign_in(&p, PHONE).await.unwrap() else {
        panic!()
    };
    seen.push(format!("{:?}", b.continue_sign_in(&p, "11111").await));
    let SignInOutcome::Next(p) = b.continue_sign_in(&p, CODE).await.unwrap() else {
        panic!()
    };
    seen.push(format!(
        "{:?}",
        b.continue_sign_in(&p, "wrong password").await
    ));
    seen.push(format!("{:?}", b.continue_sign_in(&p, PASSWORD).await));
    let all = seen.join("\n");
    for secret in [
        HASH,
        PHONE,
        "4915550000999",
        CODE,
        "11111",
        PASSWORD,
        "wrong password",
    ] {
        assert!(!all.contains(secret), "{secret} leaked");
    }
    assert!(!format!("{:?}", Credentials::new(1, HASH).unwrap()).contains(HASH));
}

// ---- the factory ----

#[test]
fn the_factory_lists_and_removes_profiles() {
    let rig = Rig::new();
    let env_rig = (rig.dir.0.clone(), rig.keyring.clone(), rig.fake.clone());
    let factory = TelegramFactory::with_env(move |_| Env {
        td: env_rig.2.factory(),
        credentials: Arc::new(FixedCredentials(None)),
        key_store: env_rig.1.clone(),
        root: Some(env_rig.0.clone()),
        timing: timing(),
        proxy: None,
    });
    assert_eq!(factory.id(), "telegram");
    assert_eq!(
        factory.create("").err().unwrap().kind(),
        ErrorKind::InvalidInput
    );
    assert!(factory.create("acct-9").is_ok());
    // A stored profile: a marker, a database folder and a key.
    crate::profile::write_marker(&rig.dir.0, "acct-9").unwrap();
    let db = crate::core::profile_data(&rig.dir.0, "acct-9");
    std::fs::create_dir_all(&db).unwrap();
    rig.keyring.set("key").unwrap();
    // A folder without a marker (the sandbox makes it before a sign-in) is no profile.
    std::fs::create_dir_all(rig.dir.0.join("telegram/no-marker")).unwrap();
    std::fs::create_dir_all(rig.dir.0.join("telegram/acct-9/staging")).unwrap();
    std::fs::write(rig.dir.0.join("telegram/acct-9/staging/up.bin"), "x").unwrap();
    assert_eq!(crate::profile::list(&rig.dir.0), ["acct-9"]);
    assert_eq!(
        factory.remove_profile("../x").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    factory.remove_profile("acct-9").unwrap();
    assert!(!db.exists() && crate::profile::list(&rig.dir.0).is_empty());
    assert!(
        !rig.dir.0.join("telegram/acct-9").exists(),
        "database, marker and staging go"
    );
    assert!(
        rig.dir.0.join("telegram/no-marker").exists(),
        "the others stay"
    );
    assert!(rig.keyring.get().unwrap().is_none());
    // Nothing stored is not an error.
    factory.remove_profile("acct-9").unwrap();
}

#[tokio::test]
async fn an_unreadable_keyring_leaves_the_database_alone() {
    struct Broken;
    impl crate::secret::SecretStore for Broken {
        fn get(&self) -> Result<Option<String>, String> {
            Err("locked".into())
        }
        fn set(&self, _: &str) -> Result<(), String> {
            Err("locked".into())
        }
        fn delete(&self) -> Result<(), String> {
            Ok(())
        }
        fn is_keyring(&self) -> bool {
            true
        }
    }
    let rig = Rig::new();
    let db = crate::core::profile_data(&rig.dir.0, "acct-1");
    std::fs::create_dir_all(&db).unwrap();
    std::fs::write(db.join("td.binlog"), b"x").unwrap();
    let mut env = rig.env(true, true);
    env.key_store = Arc::new(Broken);
    let b = TelegramBackend::with_env("acct-1", env, SecurityPolicy::default()).unwrap();
    let e = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Service);
    assert!(db.join("td.binlog").is_file(), "nothing was deleted");
    assert_eq!(rig.fake.world().clients, 0);
}

#[tokio::test]
async fn a_missing_keyring_keeps_a_stored_database() {
    let rig = Rig::new();
    crate::profile::write_marker(&rig.dir.0, "acct-1").unwrap();
    let db = crate::core::profile_data(&rig.dir.0, "acct-1");
    std::fs::create_dir_all(&db).unwrap();
    std::fs::write(db.join("td.binlog"), b"x").unwrap();
    // No keyring: the database key comes from a memory store.
    let b = TelegramBackend::with_env("acct-1", rig.env(true, false), SecurityPolicy::default())
        .unwrap();
    assert_eq!(b.accounts().await.unwrap_err().kind(), ErrorKind::Service);
    assert!(db.join("td.binlog").is_file(), "nothing was deleted");
    assert_eq!(rig.fake.world().clients, 0);
}

// ---- files (EXPERIMENTAL) ----

const MIB: usize = 1024 * 1024;

/// A recognisable body of `n` bytes that starts like a PDF.
fn pdf(n: usize) -> Vec<u8> {
    let mut v = b"%PDF-1.7\n".to_vec();
    v.extend((0..n.saturating_sub(v.len())).map(|i| u8::try_from(i % 251).unwrap()));
    v
}

const JPEG: &[u8] = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00 synthetic preview";

fn upload(name: &str, source: AttachmentSource, size: u64) -> AttachmentUpload {
    AttachmentUpload {
        voice: None,
        name: name.into(),
        mime: "application/pdf".into(),
        size,
        bytes_source: source,
    }
}

/// A file in the profile's staging folder.
fn staged(b: &TelegramBackend, name: &str, data: &[u8]) -> PathBuf {
    let p = b.staging_dir().unwrap().join(name);
    std::fs::write(&p, data).unwrap();
    p
}

fn by_path(p: &std::path::Path) -> AttachmentSource {
    AttachmentSource::Path(p.to_string_lossy().into_owned())
}

async fn collect(
    mut s: BoxStream<'static, Result<AttachmentChunk, whinchat_protocol::Error>>,
) -> Result<Vec<AttachmentChunk>, whinchat_protocol::Error> {
    let mut out = Vec::new();
    while let Some(c) = tokio::time::timeout(Duration::from_secs(5), s.next())
        .await
        .expect("a chunk in time")
    {
        out.push(c?);
    }
    Ok(out)
}

/// Waits until `check` holds (the work of a dropped stream runs in a task).
async fn eventually(what: &str, check: impl Fn() -> bool) {
    for _ in 0..500 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("not in time: {what}");
}

fn leftovers(b: &TelegramBackend) -> Vec<String> {
    std::fs::read_dir(b.staging_dir().unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".send-"))
        .collect()
}

#[tokio::test]
async fn files_follow_the_privacy_switch() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let up = upload("a.pdf", AttachmentSource::Inline(pdf(20)), 20);
    let mut settings = PrivacySettings::default();
    settings
        .disabled_features
        .insert(feature::ATTACHMENTS.into());
    b.set_privacy(&acc, &settings).await.unwrap();
    let caps = b.capabilities();
    assert!(!caps.attachments && caps.max_attachment_bytes == 0 && !caps.voice_messages);
    let before = rig.fake.world().requests.len();
    assert_eq!(
        kind(b.send_attachment(&acc, &conv, &up).await),
        ErrorKind::PermissionDenied
    );
    let id = AttachmentId("m1".into());
    assert_eq!(
        kind(b.fetch_attachment(&acc, &conv, &id, MIB as u64).await),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        kind(b.fetch_thumbnail(&acc, &conv, &id, MIB as u64).await),
        ErrorKind::PermissionDenied
    );
    assert_eq!(rig.fake.world().requests.len(), before);
}

#[tokio::test]
async fn a_recording_goes_out_as_a_voice_note_with_length_and_waveform_and_comes_back_as_audio() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    assert!(b.capabilities().voice_messages);
    let mut events = b.events(&acc).await.unwrap();
    let ogg = b"OggS-not-really-but-bytes".to_vec();
    let mut up = upload(
        "voice-message.ogg",
        AttachmentSource::Inline(ogg.clone()),
        ogg.len() as u64,
    );
    up.mime = "audio/ogg".into();
    up.voice = Some(whinchat_protocol::VoiceMeta {
        duration_ms: 2001,
        waveform: vec![0, 255, 128],
    });
    b.send_attachment(&acc, &conv, &up).await.unwrap();
    let req = rig.fake.requests_of("sendMessage").pop().unwrap();
    let c = &req["input_message_content"];
    assert_eq!(c["@type"], "inputMessageVoiceNote");
    assert_eq!(c["duration"], 3, "rounded up to whole seconds");
    assert!(c["waveform"].as_str().is_some_and(|w| !w.is_empty()));
    assert_eq!(rig.fake.world().uploads[0].1, ogg);
    assert!(leftovers(&b).is_empty());
    let Event::Message(m) = next_content(&mut events).await else {
        panic!("a message")
    };
    assert!(m.from_me);
    assert_eq!(m.attachment_info.len(), 1);
    let a = &m.attachment_info[0];
    assert_eq!(a.kind, whinchat_protocol::AttachmentKind::Audio);
    assert_eq!(a.mime, "audio/ogg");
    // Without voice details the same file stays a document.
    let plain = upload("note.pdf", AttachmentSource::Inline(pdf(20)), 20);
    b.send_attachment(&acc, &conv, &plain).await.unwrap();
    let req = rig.fake.requests_of("sendMessage").pop().unwrap();
    assert_eq!(
        req["input_message_content"]["@type"],
        "inputMessageDocument"
    );
}

#[tokio::test]
async fn a_file_is_sent_from_the_staging_folder_under_a_safe_name() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let mut events = b.events(&acc).await.unwrap();
    let data = pdf(150_000);
    let path = staged(&b, "picked.tmp", &data);
    b.send_attachment(
        &acc,
        &conv,
        &upload("../q1: plan?.pdf", by_path(&path), data.len() as u64),
    )
    .await
    .unwrap();
    let req = rig.fake.requests_of("sendMessage").pop().unwrap();
    assert_eq!(req["chat_id"], CHAT);
    assert_eq!(
        req["input_message_content"]["@type"],
        "inputMessageDocument"
    );
    let (name, sent) = rig.fake.world().uploads[0].clone();
    assert_eq!(sent, data);
    assert_eq!(
        name,
        whinchat_protocol::sanitize_filename("../q1: plan?.pdf")
    );
    assert!(!name.contains(['/', ':', '?']));
    // Telegram's confirmation arrives as the own message, with its file.
    let Event::Message(m) = next_content(&mut events).await else {
        panic!("a message")
    };
    assert!(m.from_me);
    assert_eq!(m.attachment_info.len(), 1);
    assert_eq!(m.attachment_info[0].name, name);
    assert_eq!(m.attachment_info[0].size, Some(data.len() as u64));
    // The copy is gone, the person's staged file is not.
    assert!(leftovers(&b).is_empty());
    assert!(path.exists());
    // Small files may come inline.
    b.send_attachment(
        &acc,
        &conv,
        &upload("note.txt", AttachmentSource::Inline(b"hello".to_vec()), 5),
    )
    .await
    .unwrap();
    assert_eq!(
        rig.fake.world().uploads[1],
        ("note.txt".to_string(), b"hello".to_vec())
    );
    assert!(leftovers(&b).is_empty());
    // The staging folder is private.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(b.staging_dir().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }
}

#[tokio::test]
async fn a_file_that_is_too_large_is_refused_before_it_is_read_or_requested() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let max = whinchat_protocol::MAX_ATTACHMENT_BYTES;
    let before = rig.fake.world().requests.len();
    // Announced above the limit: even a path that does not exist is not looked at.
    let ghost = by_path(&b.staging_dir().unwrap().join("ghost.bin"));
    assert_eq!(
        kind(
            b.send_attachment(&acc, &conv, &upload("a.bin", ghost, max + 1))
                .await
        ),
        ErrorKind::InvalidInput
    );
    // A sparse file above the limit, announced as such, and announced as small.
    let big = staged(&b, "big.bin", b"");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&big)
        .unwrap()
        .set_len(max + 1)
        .unwrap();
    assert_eq!(
        kind(
            b.send_attachment(&acc, &conv, &upload("a.bin", by_path(&big), max + 1))
                .await
        ),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(
            b.send_attachment(&acc, &conv, &upload("a.bin", by_path(&big), 10))
                .await
        ),
        ErrorKind::InvalidInput
    );
    // Inline above 1 MiB, and inline that is not the size announced.
    let inline = vec![0u8; MIB + 1];
    assert_eq!(
        kind(
            b.send_attachment(
                &acc,
                &conv,
                &upload("a.bin", AttachmentSource::Inline(inline), (MIB + 1) as u64)
            )
            .await
        ),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(
            b.send_attachment(
                &acc,
                &conv,
                &upload("a.bin", AttachmentSource::Inline(vec![1, 2, 3]), 2)
            )
            .await
        ),
        ErrorKind::InvalidInput
    );
    // Nothing reached Telegram, nothing was copied.
    assert_eq!(rig.fake.world().requests.len(), before);
    assert!(rig.fake.world().uploads.is_empty());
    assert!(leftovers(&b).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn only_files_inside_the_staging_folder_are_sent() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let staging = b.staging_dir().unwrap();
    let outside = rig.dir.0.join("outside-secret.txt");
    std::fs::write(&outside, b"synthetic secret").unwrap();
    std::os::unix::fs::symlink(&outside, staging.join("link-out.txt")).unwrap();
    std::os::unix::fs::symlink(&rig.dir.0, staging.join("dir-out")).unwrap();
    let dotdot = format!("{}/../../../outside-secret.txt", staging.display());
    for p in [
        outside.to_string_lossy().into_owned(),
        dotdot,
        staging.join("link-out.txt").to_string_lossy().into_owned(),
        staging
            .join("dir-out/outside-secret.txt")
            .to_string_lossy()
            .into_owned(),
        "/etc/hostname".to_string(),
    ] {
        let r = b
            .send_attachment(&acc, &conv, &upload("x.txt", AttachmentSource::Path(p), 16))
            .await;
        assert_eq!(kind(r), ErrorKind::PermissionDenied);
    }
    // A folder is not a file; a file that is not there is not found.
    assert_eq!(
        kind(
            b.send_attachment(
                &acc,
                &conv,
                &upload(
                    "x.txt",
                    AttachmentSource::Path(staging.to_string_lossy().into_owned()),
                    0
                )
            )
            .await
        ),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(
            b.send_attachment(
                &acc,
                &conv,
                &upload("x.txt", AttachmentSource::Path("missing.txt".into()), 0)
            )
            .await
        ),
        ErrorKind::NotFound
    );
    assert!(rig.fake.requests_of("sendMessage").is_empty());
    // A relative path is taken from the staging folder.
    staged(&b, "in.txt", b"0123456789abcdef");
    b.send_attachment(
        &acc,
        &conv,
        &upload("x.txt", AttachmentSource::Path("in.txt".into()), 16),
    )
    .await
    .unwrap();
    assert_eq!(rig.fake.world().uploads[0].1, b"0123456789abcdef");
}

#[tokio::test]
async fn a_refused_or_queued_file_is_handled_cleanly() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let up = || upload("a.pdf", AttachmentSource::Inline(pdf(64)), 64);
    // Telegram refuses: the error is reported and the copy is gone.
    rig.fake.world().knobs.reject_send = Some((400, "CHAT_WRITE_FORBIDDEN"));
    assert_eq!(
        kind(b.send_attachment(&acc, &conv, &up()).await),
        ErrorKind::PermissionDenied
    );
    assert!(leftovers(&b).is_empty());
    // Offline: TDLib keeps the upload, so its copy stays for it.
    {
        let mut w = rig.fake.world();
        w.knobs.reject_send = None;
        w.knobs.offline = true;
    }
    b.send_attachment(&acc, &conv, &up()).await.unwrap();
    assert_eq!(leftovers(&b).len(), 1);
    // Signing out removes the staging folder with it.
    b.sign_out(&acc).await.unwrap();
    assert!(!rig.dir.0.join("telegram/acct-1/staging").exists());
}

#[tokio::test]
async fn a_received_file_shows_name_size_and_kind_and_downloads_nothing() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let mut events = b.events(&acc).await.unwrap();
    let doc = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan/../q1.pdf",
            mime: "application/pdf",
            bytes: pdf(1000),
            thumbnail: Some(JPEG.to_vec()),
        },
    );
    let Event::Message(m) = next_content(&mut events).await else {
        panic!("a message")
    };
    assert_eq!(m.id.0, doc["id"].to_string());
    let [a] = &m.attachment_info[..] else {
        panic!("one attachment")
    };
    assert_eq!(a.id.0, format!("m{}", m.id.0));
    assert_eq!(
        a.name,
        whinchat_protocol::sanitize_filename("plan/../q1.pdf")
    );
    assert!(!a.name.contains('/'));
    assert_eq!(a.mime, "application/pdf");
    assert_eq!(a.size, Some(1000));
    assert_eq!(a.kind, AttachmentKind::Document);
    assert!(a.thumbnail_available);
    assert_eq!(m.attachments, vec![a.name.clone()]);
    // A photo: the large size is the file, the small one the preview.
    rig.fake.incoming_media(
        CHAT,
        Media::Photo {
            small: JPEG.to_vec(),
            large: vec![0xff; 5000],
        },
    );
    let Event::Message(p) = next_content(&mut events).await else {
        panic!("a message")
    };
    let [a] = &p.attachment_info[..] else {
        panic!("one attachment")
    };
    assert_eq!(
        (a.kind, a.size, a.thumbnail_available),
        (AttachmentKind::Image, Some(5000), true)
    );
    assert_eq!(a.name, "photo.jpg");
    // The history lists both; a text message has none.
    let list = b.messages(&acc, &conv, 10).await.unwrap();
    assert_eq!(
        list.iter()
            .filter(|m| !m.attachment_info.is_empty())
            .count(),
        2
    );
    assert!(list[0].attachment_info.is_empty());
    // Nothing was downloaded, and TDLib's own auto-download is switched off.
    eventually("auto-download off", || {
        rig.fake.requests_of("setAutoDownloadSettings").len() == 4
    })
    .await;
    for r in rig.fake.requests_of("setAutoDownloadSettings") {
        assert_eq!(r["settings"]["is_auto_download_enabled"], false);
    }
    for t in ["downloadFile", "getFile"] {
        assert!(rig.fake.requests_of(t).is_empty(), "{t}");
    }
}

#[tokio::test]
async fn a_click_downloads_the_file_as_a_stream_of_chunks() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let data = pdf(150_000);
    let m = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan.pdf",
            mime: "application/pdf",
            bytes: data.clone(),
            thumbnail: None,
        },
    );
    let list = b.messages(&acc, &conv, 10).await.unwrap();
    let id = list.last().unwrap().attachment_info[0].id.clone();
    assert!(rig.fake.requests_of("downloadFile").is_empty());
    let stream = b
        .fetch_attachment(&acc, &conv, &id, 10 * MIB as u64)
        .await
        .unwrap();
    let req = rig.fake.requests_of("downloadFile");
    assert_eq!(req.len(), 1);
    let file_id = m["content"]["document"]["document"]["id"].clone();
    assert_eq!(req[0]["file_id"], file_id);
    let chunks = collect(stream).await.unwrap();
    assert_eq!(chunks.len(), 3);
    let mut offset = 0u64;
    let mut got = Vec::new();
    for c in &chunks {
        assert_eq!(c.offset, offset);
        assert!(c.data.len() <= whinchat_protocol::CHUNK_BYTES && !c.data.is_empty());
        offset += c.data.len() as u64;
        got.extend_from_slice(&c.data);
    }
    assert_eq!(got, data);
    // TDLib's plaintext copy is deleted once the stream is over.
    eventually("the copy deleted", || {
        !rig.fake.requests_of("deleteFile").is_empty()
    })
    .await;
    let files = rig.fake.files_dir().unwrap();
    eventually("the copy gone", || {
        std::fs::read_dir(files.join("documents")).is_ok_and(|d| d.count() == 0)
    })
    .await;
    // A second click works the same.
    let again = collect(
        b.fetch_attachment(&acc, &conv, &id, u64::MAX)
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(again.len(), 3);
}

#[tokio::test]
async fn a_dropped_stream_still_cleans_up() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let m = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan.pdf",
            mime: "application/pdf",
            bytes: pdf(300_000),
            thumbnail: None,
        },
    );
    let id = AttachmentId(format!("m{}", m["id"]));
    let mut stream = b
        .fetch_attachment(&acc, &conv, &id, u64::MAX)
        .await
        .unwrap();
    assert!(stream.next().await.unwrap().is_ok());
    drop(stream);
    eventually("the copy deleted", || {
        !rig.fake.requests_of("deleteFile").is_empty()
    })
    .await;
}

#[tokio::test]
async fn a_file_above_the_limit_is_not_requested() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let m = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan.pdf",
            mime: "application/pdf",
            bytes: pdf(2000),
            thumbnail: None,
        },
    );
    let id = AttachmentId(format!("m{}", m["id"]));
    assert_eq!(
        kind(b.fetch_attachment(&acc, &conv, &id, 1999).await),
        ErrorKind::InvalidInput
    );
    assert!(rig.fake.requests_of("downloadFile").is_empty());
    assert!(b.fetch_attachment(&acc, &conv, &id, 2000).await.is_ok());
}

#[tokio::test]
async fn a_download_that_is_not_what_was_announced_fails() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let page = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan.pdf",
            mime: "application/pdf",
            bytes: b"<html><script>synthetic</script></html>".to_vec(),
            thumbnail: None,
        },
    );
    // HTML that claims to be a PDF.
    let id = AttachmentId(format!("m{}", page["id"]));
    let r = collect(
        b.fetch_attachment(&acc, &conv, &id, u64::MAX)
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(kind(r), ErrorKind::InvalidInput);
    // A file that is shorter than the message said.
    rig.fake.world().knobs.short_download = true;
    let m = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "b.pdf",
            mime: "application/pdf",
            bytes: pdf(500),
            thumbnail: None,
        },
    );
    let id = AttachmentId(format!("m{}", m["id"]));
    assert_eq!(
        kind(b.fetch_attachment(&acc, &conv, &id, u64::MAX).await),
        ErrorKind::Service
    );
}

#[tokio::test]
async fn a_download_outside_tdlibs_folder_is_refused_and_left_alone() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    rig.fake.world().knobs.download_outside = true;
    let m = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan.pdf",
            mime: "application/pdf",
            bytes: pdf(500),
            thumbnail: None,
        },
    );
    let id = AttachmentId(format!("m{}", m["id"]));
    assert_eq!(
        kind(b.fetch_attachment(&acc, &conv, &id, u64::MAX).await),
        ErrorKind::PermissionDenied
    );
    // Not ours: TDLib is not asked to delete it.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(rig.fake.requests_of("deleteFile").is_empty());
}

#[tokio::test]
async fn the_preview_is_a_small_picture_and_only_a_picture() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let with = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan.pdf",
            mime: "application/pdf",
            bytes: pdf(3000),
            thumbnail: Some(JPEG.to_vec()),
        },
    );
    let id = AttachmentId(format!("m{}", with["id"]));
    let chunks = collect(
        b.fetch_thumbnail(&acc, &conv, &id, MIB as u64)
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(chunks.concat_data(), JPEG);
    let asked = rig.fake.requests_of("downloadFile");
    assert_eq!(
        asked[0]["file_id"],
        with["content"]["document"]["thumbnail"]["file"]["id"]
    );
    // The preview of a photo is its small size.
    let photo = rig.fake.incoming_media(
        CHAT,
        Media::Photo {
            small: JPEG.to_vec(),
            large: vec![0xff; 5000],
        },
    );
    let id = AttachmentId(format!("m{}", photo["id"]));
    let chunks = collect(
        b.fetch_thumbnail(&acc, &conv, &id, MIB as u64)
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(chunks.concat_data(), JPEG);
    // A preview that is not a bitmap is refused.
    let bad = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan.pdf",
            mime: "application/pdf",
            bytes: pdf(3000),
            thumbnail: Some(b"<svg onload=synthetic()>".to_vec()),
        },
    );
    let id = AttachmentId(format!("m{}", bad["id"]));
    let r = collect(
        b.fetch_thumbnail(&acc, &conv, &id, MIB as u64)
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(kind(r), ErrorKind::InvalidInput);
    // No preview: not found.
    let none = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan.pdf",
            mime: "application/pdf",
            bytes: pdf(3000),
            thumbnail: None,
        },
    );
    let id = AttachmentId(format!("m{}", none["id"]));
    assert_eq!(
        kind(b.fetch_thumbnail(&acc, &conv, &id, MIB as u64).await),
        ErrorKind::NotFound
    );
}

#[tokio::test]
async fn an_unknown_attachment_is_not_found() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let before = rig.fake.requests_of("getMessage").len();
    // Not an id of this backend: no request at all.
    for bad in [
        "",
        "x",
        "m",
        "m0",
        "m-1",
        "m+5",
        "m1x",
        "5",
        "m99999999999999999999",
    ] {
        let id = AttachmentId(bad.into());
        assert_eq!(
            kind(b.fetch_attachment(&acc, &conv, &id, u64::MAX).await),
            ErrorKind::NotFound,
            "{bad}"
        );
    }
    assert_eq!(rig.fake.requests_of("getMessage").len(), before);
    // A message that is not there, a message without a file, and a file of
    // another chat's message.
    for id in ["m123".to_string(), format!("m{STEP}")] {
        let id = AttachmentId(id);
        assert_eq!(
            kind(b.fetch_attachment(&acc, &conv, &id, u64::MAX).await),
            ErrorKind::NotFound
        );
        assert_eq!(
            kind(b.fetch_thumbnail(&acc, &conv, &id, u64::MAX).await),
            ErrorKind::NotFound
        );
    }
    let m = rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan.pdf",
            mime: "application/pdf",
            bytes: pdf(100),
            thumbnail: None,
        },
    );
    let id = AttachmentId(format!("m{}", m["id"]));
    let other = ConversationId(SECRET_CHAT.to_string());
    assert_eq!(
        kind(b.fetch_attachment(&acc, &other, &id, u64::MAX).await),
        ErrorKind::NotFound
    );
    assert!(rig.fake.requests_of("downloadFile").is_empty());
}

trait ConcatData {
    fn concat_data(&self) -> Vec<u8>;
}

impl ConcatData for Vec<AttachmentChunk> {
    fn concat_data(&self) -> Vec<u8> {
        self.iter().flat_map(|c| c.data.clone()).collect()
    }
}

#[test]
fn the_staging_folder_is_the_one_the_front_end_names() {
    // The interface copies a file to `paths::staging_path("telegram", p)`; the backend
    // must accept paths in exactly that folder, whatever the root.
    let root = std::path::Path::new("/x/data/whinchat");
    assert_eq!(
        crate::core::staging_path(root, "home_1"),
        whinchat_protocol::paths::telegram_staging_in(root, "home_1")
    );
    assert_eq!(
        crate::core::staging_path(root, "home_1").unwrap(),
        root.join("telegram/home_1/staging")
    );
    for bad in ["", "..", "a/b"] {
        assert_eq!(crate::core::staging_path(root, bad), None, "{bad:?}");
    }
    assert_eq!(
        TelegramBackend::staging_path("home_1"),
        whinchat_protocol::paths::staging_path("telegram", "home_1")
    );
    for bad in ["", "..", "a/b", "a b"] {
        assert_eq!(TelegramBackend::staging_path(bad), None, "{bad:?}");
    }
}

// ---- pinned messages ----

#[tokio::test]
async fn messages_are_pinned_listed_oldest_first_and_unpinned() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    assert!(b.capabilities().pins, "pinning is offered");
    assert!(
        b.list_pinned(&acc, &conv).await.unwrap().is_empty(),
        "nothing is pinned at first"
    );
    let first = MessageId(STEP.to_string());
    let second = MessageId((2 * STEP).to_string());
    b.pin_message(&acc, &conv, &second).await.unwrap();
    b.pin_message(&acc, &conv, &first).await.unwrap();
    let req = rig.fake.requests_of("pinChatMessage").pop().unwrap();
    assert_eq!(req["chat_id"], CHAT);
    assert_eq!(req["message_id"], STEP);
    assert_eq!(req["disable_notification"], true, "nobody is pinged");
    assert_eq!(req["only_for_self"], false);
    let pins = b.list_pinned(&acc, &conv).await.unwrap();
    let ids: Vec<&str> = pins.iter().map(|m| m.id.0.as_str()).collect();
    assert_eq!(ids, [first.0.as_str(), second.0.as_str()], "oldest first");
    let asked = rig.fake.requests_of("searchChatMessages").pop().unwrap();
    assert_eq!(asked["filter"]["@type"], "searchMessagesFilterPinned");
    assert!(asked["limit"].as_i64().unwrap() <= 50);
    b.unpin_message(&acc, &conv, &second).await.unwrap();
    let req = rig.fake.requests_of("unpinChatMessage").pop().unwrap();
    assert_eq!(req["message_id"], 2 * STEP);
    let pins = b.list_pinned(&acc, &conv).await.unwrap();
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].id, first);
}

#[tokio::test]
async fn pinning_checks_its_input_and_shows_what_telegram_refuses() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    for bad in ["", "x", "-3", "0", "1.5"] {
        let r = b.pin_message(&acc, &conv, &MessageId(bad.into())).await;
        assert_eq!(kind(r), ErrorKind::InvalidInput, "{bad:?}");
    }
    let r = b
        .pin_message(
            &acc,
            &ConversationId("not a chat".into()),
            &MessageId("1".into()),
        )
        .await;
    assert_eq!(kind(r), ErrorKind::InvalidInput);
    assert!(rig.fake.requests_of("pinChatMessage").is_empty());
    // A message that is not there.
    let r = b
        .pin_message(&acc, &conv, &MessageId("999999999".into()))
        .await;
    assert_eq!(kind(r), ErrorKind::NotFound);
    // Only an administrator may pin in a group: Telegram's refusal is the error.
    rig.fake
        .world()
        .knobs
        .fail
        .insert("pinChatMessage".into(), (400, "CHAT_ADMIN_REQUIRED"));
    let r = b
        .pin_message(&acc, &conv, &MessageId(STEP.to_string()))
        .await;
    assert_eq!(kind(r), ErrorKind::PermissionDenied);
    // The list of a chat that does not exist.
    let r = b.list_pinned(&acc, &ConversationId("99999".into())).await;
    assert!(r.is_err() || r.unwrap().is_empty());
}

// ---- polls ----

#[tokio::test]
async fn a_poll_is_sent_anonymous_and_arrives_as_a_message_with_its_poll() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    assert!(b.capabilities().polls);
    let conv = ConversationId(CHAT.to_string());
    let mut events = b.events(&acc).await.unwrap();
    let poll = NewPoll {
        question: " Lunch? ".into(),
        options: vec!["Pizza".into(), " Soup".into()],
        multiple: true,
    };
    b.create_poll(&acc, &conv, &poll).await.unwrap();
    let req = rig.fake.requests_of("sendMessage").pop().unwrap();
    let c = &req["input_message_content"];
    assert_eq!(c["@type"], "inputMessagePoll");
    assert_eq!(c["question"], "Lunch?");
    assert_eq!(c["options"], json!(["Pizza", "Soup"]));
    assert_eq!(c["is_anonymous"], true, "nobody's votes are named");
    assert_eq!(c["type"]["allow_multiple_answers"], true);
    // The server's copy comes back as a message with the poll.
    let list = b.messages(&acc, &conv, 50).await.unwrap();
    let m = list.last().unwrap();
    let p = m.poll.as_ref().expect("a poll");
    assert_eq!((m.text.as_str(), p.question.as_str()), ("Lunch?", "Lunch?"));
    assert!(p.multiple && !p.closed);
    let texts: Vec<_> = p
        .options
        .iter()
        .map(|o| (o.id.as_str(), o.text.as_str()))
        .collect();
    assert_eq!(texts, [("0", "Pizza"), ("1", "Soup")]);
    let _ = next_content(&mut events).await;
}

#[tokio::test]
async fn votes_go_out_as_positions_and_updates_become_poll_events() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let mut events = b.events(&acc).await.unwrap();
    let m = rig
        .fake
        .incoming_poll(CHAT, "Where?", &["Park", "Pool", "Pier"], false);
    let id = MessageId(m["id"].to_string());
    let Event::Message(got) = next_content(&mut events).await else {
        panic!("message")
    };
    assert_eq!(
        got.poll.as_ref().unwrap().options.len(),
        3,
        "the formatted shape is read too"
    );
    b.vote_poll(&acc, &conv, &id, &["1".to_string()])
        .await
        .unwrap();
    let req = rig.fake.requests_of("setPollAnswer").pop().unwrap();
    assert_eq!(
        (req["chat_id"].as_i64(), req["option_ids"].clone()),
        (Some(CHAT), json!([1]))
    );
    let Event::PollChanged {
        conversation,
        message,
        poll,
    } = next_content(&mut events).await
    else {
        panic!("poll")
    };
    assert_eq!((conversation, message), (conv.clone(), id.clone()));
    let mine: Vec<_> = poll.options.iter().map(|o| (o.votes, o.mine)).collect();
    assert_eq!(mine, [(0, false), (1, true), (0, false)]);
    // Withdrawing the vote.
    b.vote_poll(&acc, &conv, &id, &[]).await.unwrap();
    assert_eq!(
        rig.fake.requests_of("setPollAnswer").pop().unwrap()["option_ids"],
        json!([])
    );
    let Event::PollChanged { poll, .. } = next_content(&mut events).await else {
        panic!("poll")
    };
    assert!(poll.options.iter().all(|o| o.votes == 0 && !o.mine));
    // A poll that is not known (another chat's id) says nothing.
    rig.fake.push(
        &json!({"@type": "updatePoll", "poll": {"id": 12345, "question": "x",
        "options": [{"text": "a"}]}}),
    );
    rig.fake.incoming(CHAT, "marker");
    assert!(matches!(next_content(&mut events).await, Event::Message(m) if m.text == "marker"));
}

#[tokio::test]
async fn bad_votes_are_refused_before_telegram_hears_of_them_and_closing_ends_the_poll() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let single =
        MessageId(rig.fake.incoming_poll(CHAT, "One?", &["a", "b"], false)["id"].to_string());
    let many =
        MessageId(rig.fake.incoming_poll(CHAT, "Many?", &["a", "b"], true)["id"].to_string());
    let v = |xs: &[&str]| xs.iter().map(ToString::to_string).collect::<Vec<_>>();
    for bad in [v(&["0", "1"]), v(&["2"]), v(&["x"]), v(&["-1"])] {
        let r = b.vote_poll(&acc, &conv, &single, &bad).await;
        assert_eq!(kind(r), ErrorKind::InvalidInput, "{bad:?}");
    }
    assert!(rig.fake.requests_of("setPollAnswer").is_empty());
    b.vote_poll(&acc, &conv, &many, &v(&["0", "1", "1"]))
        .await
        .unwrap();
    assert_eq!(
        rig.fake.requests_of("setPollAnswer")[0]["option_ids"],
        json!([0, 1])
    );
    // Not a poll, not a message.
    let r = b
        .vote_poll(&acc, &conv, &MessageId(STEP.to_string()), &v(&["0"]))
        .await;
    assert_eq!(kind(r), ErrorKind::NotFound);
    let r = b
        .vote_poll(&acc, &conv, &MessageId("0".into()), &v(&["0"]))
        .await;
    assert_eq!(kind(r), ErrorKind::InvalidInput);
    // Closing; closing again is what was asked for, and voting is over.
    b.close_poll(&acc, &conv, &single).await.unwrap();
    b.close_poll(&acc, &conv, &single).await.unwrap();
    assert_eq!(rig.fake.requests_of("stopPoll").len(), 1);
    let r = b.vote_poll(&acc, &conv, &single, &v(&["0"])).await;
    assert_eq!(kind(r), ErrorKind::Conflict);
    // Telegram refuses the poll of somebody else.
    rig.fake
        .world()
        .knobs
        .fail
        .insert("stopPoll".into(), (400, "MESSAGE_AUTHOR_REQUIRED"));
    let r = b.close_poll(&acc, &conv, &many).await;
    assert!(r.is_err());
    // An invalid poll never goes out.
    let bad = NewPoll {
        question: "q".into(),
        options: vec!["only".into()],
        multiple: false,
    };
    let before = rig.fake.requests_of("sendMessage").len();
    assert_eq!(
        kind(b.create_poll(&acc, &conv, &bad).await),
        ErrorKind::InvalidInput
    );
    assert_eq!(rig.fake.requests_of("sendMessage").len(), before);
}

// ---- reactions ----

#[tokio::test]
async fn a_reaction_goes_out_as_an_emoji_type_and_a_bad_one_never_does() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    let target = MessageId(STEP.to_string());
    b.react(&acc, &conv, &target, "👍", ReactionAction::Add)
        .await
        .unwrap();
    let add = rig.fake.requests_of("addMessageReaction").pop().unwrap();
    assert_eq!(add["chat_id"], CHAT);
    assert_eq!(add["message_id"], STEP);
    assert_eq!(
        add["reaction_type"],
        json!({"@type": "reactionTypeEmoji", "emoji": "👍"})
    );
    b.react(&acc, &conv, &target, "👍", ReactionAction::Remove)
        .await
        .unwrap();
    assert_eq!(rig.fake.requests_of("removeMessageReaction").len(), 1);
    for bad in ["", "a\nb", &"x".repeat(40)] {
        let r = b
            .react(&acc, &conv, &target, bad, ReactionAction::Add)
            .await;
        assert_eq!(kind(r), ErrorKind::InvalidInput, "{bad:?}");
    }
    let r = b
        .react(
            &acc,
            &conv,
            &MessageId("0".into()),
            "👍",
            ReactionAction::Add,
        )
        .await;
    assert_eq!(kind(r), ErrorKind::InvalidInput);
    assert_eq!(rig.fake.requests_of("addMessageReaction").len(), 1);
}

// ---- calls (a hint only) ----

#[tokio::test]
async fn a_call_that_rings_is_a_hint_and_the_call_api_is_never_used() {
    use whinchat_protocol::{CallEvent, CallKind, NoticeKind};
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    // No calls are offered: the interface shows no button and no answer.
    let c = b.capabilities();
    assert!(!c.call_audio && !c.call_video && !c.call_screen_share && !c.call_group);
    let mut events = b.events(&acc).await.unwrap();
    let call = |update: &str, outgoing: bool, state: serde_json::Value| {
        json!({"@type": update, "call": {"@type": "call", "id": 77, "user_id": ALICE,
            "is_outgoing": outgoing, "is_video": true, "state": state}})
    };
    // Somebody else's call that this account placed elsewhere says nothing.
    rig.fake.push(&call(
        "updateNewCall",
        true,
        json!({"@type": "callStatePending", "is_created": true, "is_received": true}),
    ));
    rig.fake.push(&call(
        "updateNewCall",
        false,
        json!({"@type": "callStatePending", "is_created": true, "is_received": false}),
    ));
    let Event::Call(CallEvent::Notice(n)) = next_content(&mut events).await else {
        panic!("a hint was expected first");
    };
    assert_eq!(n.what, NoticeKind::Ringing);
    assert_eq!(n.kind, CallKind::Video);
    assert_eq!(n.conversation.0, ALICE.to_string());
    assert_eq!(n.peer, "Alice Example");
    rig.fake.push(&call(
        "updateCall",
        false,
        json!({"@type": "callStateDiscarded", "reason": {"@type": "callDiscardReasonMissed"},
            "need_rating": false, "need_debug_information": false, "need_log": false}),
    ));
    let Event::Call(CallEvent::Notice(n)) = next_content(&mut events).await else {
        panic!("the end was expected");
    };
    assert_eq!(n.what, NoticeKind::Missed);
    // The call's service message in the chat is a hint of its end, too (and a message).
    rig.fake
        .push(&json!({"@type": "updateNewMessage", "message": {
        "@type": "message", "id": 1 << 21, "chat_id": ALICE, "date": 1_700_000_100,
        "is_outgoing": false,
        "sender_id": {"@type": "messageSenderUser", "user_id": ALICE},
        "content": {"@type": "messageCall", "is_video": false,
            "discard_reason": {"@type": "callDiscardReasonHungUp"}, "duration": 12}}}));
    let mut got_hint = false;
    for _ in 0..2 {
        match next_content(&mut events).await {
            Event::Call(CallEvent::Notice(n)) => {
                assert_eq!(n.what, NoticeKind::Ended);
                got_hint = true;
            }
            Event::Message(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(got_hint);
    // Nothing of TDLib's call API was ever sent.
    for call_request in [
        "acceptCall",
        "discardCall",
        "createCall",
        "sendCallSignalingData",
        "sendCallRating",
        "sendCallDebugInformation",
        "sendCallLog",
    ] {
        assert!(
            rig.fake.requests_of(call_request).is_empty(),
            "{call_request}"
        );
    }
    assert!(
        b.accept_call(
            &acc,
            &whinchat_protocol::CallId("77".into()),
            CallKind::Audio
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn the_backend_keeps_the_contract() {
    use whinchat_protocol::contract::{self, Fixture};
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    b.conversations(&acc, 10).await.unwrap(); // fills the chat cache
    let data = pdf(150_000);
    rig.fake.incoming_media(
        CHAT,
        Media::Document {
            name: "plan.pdf",
            mime: "application/pdf",
            bytes: data.clone(),
            thumbnail: None,
        },
    );
    let list = b.messages(&acc, &conv, 10).await.unwrap();
    let id = list.last().unwrap().attachment_info[0].id.clone();
    // Removing TDLib's local copy after a download goes nowhere, and it runs late.
    let requests = || {
        rig.fake
            .world()
            .requests
            .iter()
            .filter(|r| r["@type"] != "deleteFile")
            .count()
    };
    contract::all(&Fixture {
        backend: &b,
        account: acc.clone(),
        conversation: conv,
        own_message: MessageId((2 * STEP).to_string()),
        attachment: Some((id, data)),
        requests: Some(&requests),
    })
    .await;
}

/// The fault table of `docs/backend-contract.md` ("Faults") as far as it applies to TDLib, which
/// carries the connection itself (no HTTP, no certificate of ours): its errors, a hung TDLib
/// and a lost network. Each call ends in time with the right kind; a send is never repeated.
#[tokio::test]
async fn the_fault_table_holds_as_far_as_tdlib_reaches() {
    let rig = Rig::new();
    let (b, acc) = rig.signed_in().await;
    let conv = ConversationId(CHAT.to_string());
    for (code, text, want) in [
        (401, "AUTH_KEY_UNREGISTERED", ErrorKind::SessionExpired),
        (401, "SESSION_REVOKED", ErrorKind::SessionExpired),
        (403, "CHAT_WRITE_FORBIDDEN", ErrorKind::PermissionDenied),
        (
            429,
            "Too Many Requests: retry after 999999",
            ErrorKind::RateLimited,
        ),
        (420, "FLOOD_WAIT_999999", ErrorKind::RateLimited),
        (500, "Internal Server Error", ErrorKind::Network),
        (502, "Bad Gateway", ErrorKind::Network),
    ] {
        rig.fake.world().knobs.fail.clear();
        rig.fake
            .world()
            .knobs
            .fail
            .insert("getChatHistory".into(), (code, text));
        let started = std::time::Instant::now();
        let e = b.messages(&acc, &conv, 10).await.unwrap_err();
        assert_eq!(e.kind(), want, "{code} {text}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{code}: in time"
        );
        let before = rig.fake.requests_of("sendMessage").len();
        rig.fake
            .world()
            .knobs
            .fail
            .insert("sendMessage".into(), (code, text));
        let e = b.send_message(&acc, &conv, "x").await.unwrap_err();
        assert_eq!(e.kind(), want, "send: {code} {text}");
        assert_eq!(
            rig.fake.requests_of("sendMessage").len() - before,
            1,
            "{code}: sent once"
        );
    }
    rig.fake.world().knobs.fail.clear();
    b.messages(&acc, &conv, 10).await.unwrap();
}
