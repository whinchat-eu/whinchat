// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Several [`CorpBackend`]s in one process: each with its own profile,
//! stored sign-in, token caches, caches, event hub and push channel, and
//! nothing passing between them. Every backend here has its own test
//! configuration ([`crate::config::test_config`]) in place of a profile on
//! disk and a local test server stands in for the services, so nothing
//! reaches the user's profile, the keyring or the network.

use std::time::Duration;

use futures::StreamExt;
use whinchat_protocol::{AccountId, Backend, BackendFactory, ErrorKind, Event};

use crate::auth;
use crate::auth::TokenStore;
use crate::config::{Config, test_config};
use crate::corp_backend::{CorpBackend, CorpFactory};
use crate::event_hub::{self, EventKind};
use crate::identity::AccountIdentity;
use crate::instance::{self, Instance};
use crate::test_support::{MockServer, signed_in_web_config};
use crate::trouter::{self, ListenOptions};

/// A work account of its own tenant.
fn account_config(name: &str, oid: &str, tenant: &str) -> Config {
    let mut c = signed_in_web_config();
    c.set_identity(AccountIdentity::work(
        oid,
        Some(tenant.into()),
        Some(format!("Demo {name}")),
        Some(format!("{name}@example.invalid")),
    ));
    c.tenant_id = Some(tenant.into());
    c
}

const OID_A: &str = "aaaaaaaa-0000-0000-0000-000000000001";
const OID_B: &str = "bbbbbbbb-0000-0000-0000-000000000002";
const TENANT_A: &str = "aaaaaaaa-1111-1111-1111-111111111111";
const TENANT_B: &str = "bbbbbbbb-2222-2222-2222-222222222222";

/// A backend of its own profile, signed in with `config`; its account id.
fn backend(profile: &str, config: Config) -> (CorpBackend, AccountId) {
    // (A profile has one instance: each test names its own, so tests side
    // by side keep to their own configuration.)
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let b = CorpBackend::with_profile(&format!("{profile}-{n}")).unwrap();
    let id = AccountId(config.self_mri().unwrap());
    b.instance().run(|| test_config::set(Some(config)));
    (b, id)
}

/// Two backends of different tenants.
fn two() -> (CorpBackend, AccountId, CorpBackend, AccountId) {
    let (a, ida) = backend("corp-a", account_config("a", OID_A, TENANT_A));
    let (b, idb) = backend("corp-b", account_config("b", OID_B, TENANT_B));
    (a, ida, b, idb)
}

fn chat_push(text: &str) -> String {
    format!(
        r#"{{"resourceType":"NewMessage","resource":{{"id":"1","messagetype":"Text","content":"{text}","from":"https://x/v1/users/ME/contacts/8:orgid:someone","originalarrivaltime":"2026-12-04T20:00:00.000Z","conversationLink":"https://x/v1/users/ME/conversations/19:a@thread.v2"}}}}"#
    )
}

/// The next message on the stream (a push loop with no service to reach
/// reports its own connection state meanwhile, and the traffic log's
/// records and the unread counts come too: none is of interest).
async fn next(s: &mut whinchat_protocol::BoxStream<'static, Event>) -> Option<Event> {
    let wait = async {
        loop {
            match s.next().await? {
                Event::Connection(_) | Event::Traffic(_) | Event::Unread { .. } => {}
                e => return Some(e),
            }
        }
    };
    tokio::time::timeout(Duration::from_millis(300), wait)
        .await
        .ok()
        .flatten()
}

#[test]
fn profile_names_are_checked_where_a_backend_is_made() {
    for bad in [
        "..",
        "a/b",
        "a\\b",
        "../x",
        ".",
        "a b",
        "Foo",
        "CON",
        "nul",
        "com1",
        "lpt9",
        &"x".repeat(65),
    ] {
        let e = CorpBackend::with_profile(bad).err().unwrap();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{bad:?}");
        assert_eq!(
            CorpFactory.create(bad).err().unwrap().kind(),
            ErrorKind::InvalidInput
        );
    }
    // The first account's profile is never removed through the factory.
    for bad in ["", "..", "a/b"] {
        assert_eq!(
            CorpFactory.remove_profile(bad).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert!(CorpBackend::with_profile("account2").is_ok());
    // The first account's profile.
    assert!(CorpBackend::with_profile("").is_ok());
    let made = CorpFactory.create("account3").unwrap();
    assert_eq!((made.id(), CorpFactory.id()), ("corp", "corp"));
}

#[tokio::test]
async fn a_backend_answers_only_for_the_account_it_holds() {
    let _server = MockServer::start();
    let (a, ida, b, idb) = two();
    let stranger = AccountId("8:orgid:99999999-0000-0000-0000-000000000009".into());
    let c = whinchat_protocol::ConversationId("19:x@thread.v2".into());
    for (backend, other) in [(&a, &idb), (&b, &ida), (&a, &stranger)] {
        assert_eq!(
            backend.conversations(other, 5).await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            backend.messages(other, &c, 5).await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            backend
                .send_message(other, &c, "x")
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            backend.presence(other).await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            backend.set_presence(other, None).await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            backend.sign_out(other).await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            backend.events(other).await.err().unwrap().kind(),
            ErrorKind::NotFound
        );
    }
    // Nothing stored, nothing held.
    let empty = CorpBackend::with_profile("corp-empty").unwrap();
    empty
        .instance()
        .run(|| test_config::set(Some(Config::default())));
    assert_eq!(
        empty.sign_out(&ida).await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    // Neither was signed out by the refusals.
    assert!(a.instance().run(auth::has_credentials) && b.instance().run(auth::has_credentials));
}

#[tokio::test]
async fn signing_out_one_backend_leaves_the_other_signed_in() {
    let (a, ida, b, _idb) = two();
    let before = (
        a.instance().run(auth::session),
        b.instance().run(auth::session),
    );
    a.sign_out(&ida).await.unwrap();
    assert!(!a.instance().run(auth::has_credentials));
    assert!(b.instance().run(auth::has_credentials));
    let after = (
        a.instance().run(auth::session),
        b.instance().run(auth::session),
    );
    assert_eq!(after.0, before.0 + 1);
    assert_eq!(after.1, before.1, "B's session moved on");
    // B's stored sign-in is as it was.
    let held = b.instance().run(|| Config::load().unwrap());
    assert_eq!(held.tenant_id().as_deref(), Some(TENANT_B));
    assert_eq!(held.get_refresh_token().as_deref(), Some("test-refresh"));
}

#[tokio::test]
async fn event_streams_of_two_backends_stay_apart() {
    let _server = MockServer::start();
    let (a, ida, b, idb) = two();
    let mut sa = a.events(&ida).await.unwrap();
    let mut sb = b.events(&idb).await.unwrap();
    // A push into A's hub reaches A's stream only.
    a.instance()
        .run(|| event_hub::publish(EventKind::Chat, chat_push("to a")));
    let Some(Event::Message(m)) = next(&mut sa).await else {
        panic!("A gets its message");
    };
    assert_eq!(m.text, "to a");
    assert!(next(&mut sb).await.is_none(), "B saw A's event");
    // And the other way, interleaved.
    b.instance()
        .run(|| event_hub::publish(EventKind::Chat, chat_push("to b")));
    a.instance()
        .run(|| event_hub::publish(EventKind::Chat, chat_push("to a again")));
    let Some(Event::Message(m)) = next(&mut sb).await else {
        panic!("B gets its message");
    };
    assert_eq!(m.text, "to b");
    let Some(Event::Message(m)) = next(&mut sa).await else {
        panic!("A gets its message");
    };
    assert_eq!(m.text, "to a again");
    // A signs out: its stream ends; B's goes on.
    a.sign_out(&ida).await.unwrap();
    assert!(next(&mut sa).await.is_none());
    b.instance()
        .run(|| event_hub::publish(EventKind::Chat, chat_push("still b")));
    let Some(Event::Message(m)) = next(&mut sb).await else {
        panic!("B's stream ended with A's sign-out");
    };
    assert_eq!(m.text, "still b");
    // Dropping B ends its stream.
    drop(b);
    assert!(next(&mut sb).await.is_none());
}

#[test]
fn state_kept_by_the_api_is_per_backend() {
    use crate::api::{client::chat_gate, messages};
    let (a, _, b, _) = two();
    let url = "https://chat.example.invalid/v1/users/ME/conversations";
    a.instance().run(|| {
        chat_gate::note(url, 429, Some(Duration::from_secs(30)));
        messages::remember_name("8:orgid:x", "Demo Name");
    });
    assert!(a.instance().run(|| chat_gate::remaining(url)) > Duration::ZERO);
    assert_eq!(
        b.instance().run(|| chat_gate::remaining(url)),
        Duration::ZERO
    );
    assert_eq!(
        a.instance()
            .run(|| messages::cached_name("8:orgid:x"))
            .as_deref(),
        Some("Demo Name")
    );
    assert_eq!(
        b.instance().run(|| messages::cached_name("8:orgid:x")),
        None
    );
    // The process-wide default instance has none of it either.
    assert_eq!(messages::cached_name("8:orgid:x"), None);
    assert_eq!(chat_gate::remaining(url), Duration::ZERO);
}

#[tokio::test]
async fn minted_and_brokered_tokens_are_kept_and_cleared_per_backend() {
    let server = MockServer::start();
    server.mint_tokens();
    let (a, _, b, _) = two();
    let minted = || {
        server
            .requests_to("https://login.microsoftonline.com/")
            .len()
    };
    let mint = |x: &CorpBackend| {
        let i = x.instance().clone();
        async move {
            instance::scope(i, async {
                auth::oauth::access_token_for("api://demo/.default")
                    .await
                    .unwrap();
                auth::oauth::brokered_token("app", "https://app.example.invalid", "s", None)
                    .await
                    .unwrap();
            })
            .await;
        }
    };
    mint(&a).await;
    mint(&b).await;
    assert_eq!(minted(), 4, "each backend mints its own");
    mint(&a).await;
    mint(&b).await;
    assert_eq!(minted(), 4, "each reuses its own");
    // A signs out and in again: its tokens go, B's stay.
    a.instance().run(|| auth::sign_out().unwrap());
    a.instance()
        .run(|| test_config::set(Some(account_config("a", OID_A, TENANT_A))));
    mint(&b).await;
    assert_eq!(minted(), 4, "B's tokens were cleared by A's sign-out");
    mint(&a).await;
    assert_eq!(minted(), 6, "A's tokens were not cleared");
}

#[tokio::test]
async fn the_brokered_token_cache_is_bounded() {
    let server = MockServer::start();
    server.mint_tokens();
    let (a, _, b, _) = two();
    instance::scope(a.instance().clone(), async {
        for n in 0..auth::token_cache::MAX_ENTRIES + 20 {
            auth::oauth::brokered_token(
                "app",
                "https://app.example.invalid",
                "s",
                Some(&format!("{{\"n\":{n}}}")),
            )
            .await
            .unwrap();
            assert!(auth::oauth::brokered_cached() <= auth::token_cache::MAX_ENTRIES);
        }
        assert_eq!(
            auth::oauth::brokered_cached(),
            auth::token_cache::MAX_ENTRIES
        );
    })
    .await;
    // Another backend's cache is not the one that filled up.
    assert_eq!(b.instance().run(auth::oauth::brokered_cached), 0);
}

#[tokio::test]
async fn the_push_loop_ends_when_its_account_signs_out() {
    // (no service answers: every attempt fails and is retried until then)
    let _server = MockServer::start();
    let (a, _, b, _) = two();
    let never = std::future::pending::<()>;
    let run = |x: &CorpBackend| {
        tokio::spawn(instance::scope(
            x.instance().clone(),
            trouter::listen(ListenOptions::CHAT_ONLY, never),
        ))
    };
    let (la, lb) = (run(&a), run(&b));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !la.is_finished() && !lb.is_finished(),
        "ended while signed in"
    );
    a.instance().run(|| auth::sign_out().unwrap());
    let ended = tokio::time::timeout(Duration::from_secs(5), la)
        .await
        .expect("the loop of the signed-out account ends")
        .unwrap();
    assert!(ended.is_ok());
    // B keeps trying: A's sign-out is not B's.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!lb.is_finished(), "B's loop ended with A's sign-out");
    // B's sign-in ends (the service refused its refresh token): its loop
    // ends too, without a retry.
    b.instance()
        .run(|| test_config::set(Some(Config::default())));
    let ended = tokio::time::timeout(Duration::from_secs(5), lb)
        .await
        .expect("the loop of the account with no sign-in ends")
        .unwrap();
    assert!(ended.is_ok());
}

#[tokio::test]
async fn the_push_loop_ends_when_a_new_sign_in_replaces_its_session() {
    let _server = MockServer::start();
    let (a, _, _b, _) = two();
    let l = tokio::spawn(instance::scope(
        a.instance().clone(),
        trouter::listen(ListenOptions::CHAT_ONLY, std::future::pending::<()>),
    ));
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Signed out and straight in again: still signed in, but not the
    // session the loop started with.
    a.instance().run(|| auth::sign_out().unwrap());
    a.instance()
        .run(|| test_config::set(Some(account_config("a", OID_A, TENANT_A))));
    tokio::time::timeout(Duration::from_secs(5), l)
        .await
        .expect("the loop of the old session ends")
        .unwrap()
        .unwrap();
}

/// A push loop that ended by itself with its sign-in leaves the backend
/// free to start the next one; a sign-in that finishes while an event
/// stream is open does.
#[tokio::test]
async fn the_push_loop_starts_again_after_a_new_sign_in() {
    let _server = MockServer::start();
    let (a, ida, _b, _) = two();
    let _stream = a.events(&ida).await.unwrap();
    assert!(a.push_loop_running());
    // The sign-in ends (not through this backend): the loop ends by itself.
    a.instance().run(|| auth::sign_out().unwrap());
    for _ in 0..100 {
        if !a.push_loop_running() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!a.push_loop_running(), "the loop is still noted as running");
    // A new sign-in: the open stream gets its loop again, once.
    a.instance()
        .run(|| test_config::set(Some(account_config("a", OID_A, TENANT_A))));
    a.restart_after_sign_in();
    assert!(a.push_loop_running());
    a.restart_after_sign_in();
    assert!(a.push_loop_running());
    // Without an open stream nothing starts.
    let c = CorpBackend::with_profile("corp-quiet").unwrap();
    c.restart_after_sign_in();
    assert!(!c.push_loop_running());
}

#[tokio::test]
async fn the_push_loop_does_not_start_without_a_sign_in() {
    let _server = MockServer::start();
    let a = CorpBackend::with_profile("corp-none").unwrap();
    a.instance()
        .run(|| test_config::set(Some(Config::default())));
    let e = instance::scope(
        a.instance().clone(),
        trouter::listen(ListenOptions::CHAT_ONLY, std::future::pending::<()>),
    )
    .await
    .unwrap_err();
    assert!(format!("{e}").contains("Not signed in"));
}

#[test]
fn profiles_are_listed_from_the_folders_that_exist() {
    let base = std::env::temp_dir().join(format!("whinchat-profiles-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    assert!(crate::config::profiles_in(&base).is_empty());
    for d in [
        "account3", "account2", "bad name", "x..y", ".hidden", "Upper", "con", "com3",
    ] {
        std::fs::create_dir_all(base.join("profiles").join(d)).unwrap();
    }
    std::fs::write(base.join("profiles").join("a-file"), "").unwrap();
    assert_eq!(crate::config::profiles_in(&base), ["account2", "account3"]);
    std::fs::write(base.join("config.toml"), "").unwrap();
    assert_eq!(
        crate::config::profiles_in(&base),
        ["", "account2", "account3"]
    );
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn the_default_instance_is_not_a_backend_of_its_own() {
    let d = Instance::process();
    assert!(d.is_default());
    assert!(
        !CorpBackend::with_profile("x")
            .unwrap()
            .instance()
            .is_default()
    );
    assert_eq!(CorpBackend::new().instance().id(), d.id());
}

/// A profile has one instance while it lives: a second backend made for it
/// shares its refresh lock, caches and push loop, not a copy of them.
#[test]
fn a_profile_has_one_instance_while_it_lives() {
    let first = Instance::new(Some("one-instance")).unwrap();
    let second = CorpBackend::with_profile("one-instance").unwrap();
    assert_eq!(first.id(), second.instance().id());
    let other = Instance::new(Some("another-instance")).unwrap();
    assert_ne!(first.id(), other.id());
    // The default profile is the process's instance, however it is asked for.
    let process = Instance::process();
    let named = process.profile().unwrap_or_default();
    assert_eq!(Instance::new(Some(&named)).unwrap().id(), process.id());
    // Once nothing holds it, the profile gets a new one.
    let old = first.id();
    drop((first, second));
    assert_ne!(Instance::new(Some("one-instance")).unwrap().id(), old);
}

/// What an instance's backend kept of the account (tokens, names) goes with
/// the backend, also while another holder keeps the instance alive.
#[tokio::test]
async fn dropping_a_backend_forgets_what_it_kept() {
    let server = MockServer::start();
    server.mint_tokens();
    let (a, _, b, _) = two();
    let (ia, ib) = (a.instance().clone(), b.instance().clone());
    for i in [&ia, &ib] {
        instance::scope(i.clone(), async {
            auth::oauth::brokered_token("app", "https://app.example.invalid", "s", None)
                .await
                .unwrap();
            crate::api::messages::remember_name("8:orgid:x", "Demo Name");
        })
        .await;
    }
    assert_eq!(ia.run(auth::oauth::brokered_cached), 1);
    drop(a);
    assert_eq!(ia.run(auth::oauth::brokered_cached), 0);
    assert_eq!(
        ia.run(|| crate::api::messages::cached_name("8:orgid:x")),
        None
    );
    // B's are still there.
    assert_eq!(ib.run(auth::oauth::brokered_cached), 1);
    assert!(
        ib.run(|| crate::api::messages::cached_name("8:orgid:x"))
            .is_some()
    );
}
