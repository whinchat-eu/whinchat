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
    AccountId, Backend, BackendFactory, BoxStream, ConnectionState, ConversationId,
    ConversationKind, ErrorKind, Event, Mention, MessageId, OutgoingMessage, PrivacySettings,
    ProtectionLevel, ReactionAction, SecurityPolicy, SignInMethod, SignInOutcome, SignInPrompt,
    Verification,
};

use crate::backend::{TelegramBackend, TelegramFactory};
use crate::core::{Env, Timing};
use crate::fake::{ALICE, CHAT, CODE, Fake, PASSWORD, PHONE, SECRET_CHAT, STEP, TestKeyring};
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
    }
}

/// A scratch data folder, removed at the end.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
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
    assert!(db.starts_with(&rig.dir.0) && db.ends_with("profiles/acct-1/telegram-db"));
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(
        std::fs::metadata(&db).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(params["use_secret_chats"], true);
    assert!(rig.dir.0.join("telegram/acct-1.json").is_file());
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
        !rig.dir.0.join("telegram/acct-1.json").exists(),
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
    assert!(!rig.dir.0.join("telegram/acct-1.json").exists());
    assert!(!rig.dir.0.join("profiles/acct-1/telegram-db").exists());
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
    assert!(!c.attachments && c.max_attachment_bytes == 0);
    assert!(!c.calendar && !c.calendar_read && !c.calendar_write);
    assert!(!c.people_search && !c.typing_indicator && !c.presence && !c.calls && !c.link_previews);
    let conv = ConversationId(CHAT.to_string());
    assert_eq!(
        kind(b.search_people(&acc, "a", 5).await),
        ErrorKind::Unsupported
    );
    assert_eq!(kind(b.list_calendars(&acc).await), ErrorKind::Unsupported);
    assert_eq!(
        kind(
            b.fetch_attachment(&acc, &conv, &whinchat_protocol::AttachmentId("a".into()), 1)
                .await
        ),
        ErrorKind::Unsupported
    );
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
    assert_eq!(crate::profile::list(&rig.dir.0), ["acct-9"]);
    assert_eq!(
        factory.remove_profile("../x").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    factory.remove_profile("acct-9").unwrap();
    assert!(!db.exists() && crate::profile::list(&rig.dir.0).is_empty());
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
