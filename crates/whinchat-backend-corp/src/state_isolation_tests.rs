// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One process, two accounts: everything that used to be a process-wide
//! global (language, policy snapshot, connection counters and watcher,
//! HTTP clients, pattern and name caches, tokens, traffic log, unread
//! tracker, credential store handle, portal secret) belongs to one backend
//! instance, and nothing one account does shows in the other. A local test
//! server stands in for the services.

use crate::api::{link_unfurl, messages};
use crate::auth::token_hosts::plain_client;
use crate::auth::{self, oauth};
use crate::config::{self, Config, test_config};
use crate::corp_backend::CorpBackend;
use crate::i18n;
use crate::instance::{self, Instance};
use crate::net;
use crate::policy;
use crate::security::Guard;
use crate::test_support::{MockServer, signed_in_web_config};
use crate::unread::UnreadTracker;

const URL: &str = "https://media.giphy.com/media/demo.gif";

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("whinchat-isolation-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A backend of a profile of its own, signed in with the test configuration.
fn backend(profile: &str) -> CorpBackend {
    let b = CorpBackend::with_profile(profile).unwrap();
    b.instance()
        .run(|| test_config::set(Some(signed_in_web_config())));
    b
}

#[test]
fn the_language_is_the_backends_own() {
    let (a, b) = (backend("iso-lang-a"), backend("iso-lang-b"));
    a.set_language("de_DE");
    b.set_language("fr");
    assert_eq!(
        (a.language().as_str(), b.language().as_str()),
        ("de-de", "fr")
    );
    // A third backend and the process-wide default keep English.
    assert_eq!(backend("iso-lang-c").language(), "");
    assert_eq!(i18n::locale(), "");
    b.set_language("");
    assert_eq!(a.language(), "de-de");
}

#[test]
fn the_policy_snapshot_is_the_backends_own_and_moves_only_on_reload() {
    let dir = scratch("policy");
    let locked = dir.join("locked.json");
    let open = dir.join("open.json");
    std::fs::write(&locked, r#"{"connectedExperiences": false}"#).unwrap();
    std::fs::write(&open, "{}").unwrap();
    let (a, b) = (backend("iso-pol-a"), backend("iso-pol-b"));
    let (ia, ib) = (a.instance(), b.instance());
    ia.run(|| policy::reload_from(std::slice::from_ref(&locked)));
    ib.run(|| policy::reload_from(std::slice::from_ref(&open)));
    let allowed =
        |i: &std::sync::Arc<Instance>| i.run(|| policy::current().connected_experiences_allowed());
    assert!(!allowed(ia));
    assert!(allowed(ib));
    // The guard asks its own instance's snapshot.
    assert!(!ia.run(|| Guard::current().feature_allowed("gifs")));
    assert!(ib.run(|| Guard::current().feature_allowed("gifs")));
    // A change of the file moves nobody by itself; a reload moves one.
    std::fs::write(&open, r#"{"connectedExperiences": false}"#).unwrap();
    assert!(allowed(ib));
    ib.run(|| policy::reload_from(std::slice::from_ref(&open)));
    assert!(!allowed(ib));
    std::fs::write(&locked, "{}").unwrap();
    assert!(!allowed(ia));
    assert!(!ia.run(|| policy::loaded().policy.is_empty()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn counters_clients_and_the_traffic_log_are_the_backends_own() {
    let server = MockServer::start();
    server.json("GET", URL, 200, serde_json::json!({}));
    let (a, b) = (backend("iso-net-a"), backend("iso-net-b"));
    let (ia, ib) = (a.instance().clone(), b.instance().clone());
    let (ca, cb) = (ia.run(plain_client), ib.run(plain_client));
    for _ in 0..2 {
        assert_eq!(ca.get(URL).send().await.unwrap().status(), 200);
    }
    // A's client opened (and counted) its connection; B's guard saw none.
    assert!(ia.run(net::connections) >= 1);
    assert_eq!(ib.run(net::connections), 0);
    assert!(!ia.run(|| Guard::current().traffic().recent()).is_empty());
    assert!(ib.run(|| Guard::current().traffic().recent()).is_empty());
    // The watcher that waits for the connection's closing record is A's.
    let (len_b, running_b) = ib.run(|| Guard::current().watching().lock().unwrap().state());
    assert_eq!((len_b, running_b), (0, false));
    // Requests are counted by the guard of the instance that sends them.
    ia.run(|| Guard::current().count_request());
    assert_eq!(
        (
            ia.run(|| Guard::current().requests()),
            ib.run(|| Guard::current().requests())
        ),
        (1, 0)
    );
    // B's own client counts for B only.
    assert_eq!(cb.get(URL).send().await.unwrap().status(), 200);
    assert!(ib.run(net::connections) >= 1);
    let a_before = ia.run(net::connections);
    assert_eq!(cb.get(URL).send().await.unwrap().status(), 200);
    assert_eq!(ia.run(net::connections), a_before);
}

#[tokio::test]
async fn caches_tokens_names_unread_and_secrets_are_the_backends_own() {
    let server = MockServer::start();
    server.mint_tokens();
    let (a, b) = (backend("iso-mem-a"), backend("iso-mem-b"));
    let (ia, ib) = (a.instance().clone(), b.instance().clone());

    // Tokens, brokered ones.
    instance::scope(ia.clone(), async {
        oauth::brokered_token("app", "https://app.example.invalid", "s", None)
            .await
            .unwrap();
    })
    .await;
    assert_eq!(ia.run(oauth::brokered_cached), 1);
    assert_eq!(ib.run(oauth::brokered_cached), 0);

    // The names cache.
    ia.run(|| messages::remember_name("8:orgid:x", "Demo Name"));
    assert!(ia.run(|| messages::cached_name("8:orgid:x")).is_some());
    assert!(ib.run(|| messages::cached_name("8:orgid:x")).is_none());

    // The unread tracker.
    ia.run(|| UnreadTracker::current().replace_all([("19:x@thread.v2".to_string(), 3)]));
    assert_eq!(ia.run(|| UnreadTracker::current().get("19:x@thread.v2")), 3);
    assert_eq!(ib.run(|| UnreadTracker::current().get("19:x@thread.v2")), 0);

    // The link apps' pattern cache.
    assert!(
        ia.run(|| link_unfurl::path_pattern("example.invalid/a/*"))
            .is_some()
    );
    assert_eq!(ia.run(link_unfurl::pattern_cache_len), 1);
    assert_eq!(ib.run(link_unfurl::pattern_cache_len), 0);

    // The credential store handle and the portal's secret.
    assert_eq!(ia.run(|| config::keyring_store_state(true)), Some(false));
    assert_eq!(ib.run(|| config::keyring_store_state(false)), None);
    assert!(ia.run(|| config::portal_secret_held(Some(b"0123456789abcdef"))));
    assert!(!ib.run(|| config::portal_secret_held(None)));

    // The stored sign-in: A signs out, B keeps its own.
    ia.run(|| auth::sign_out().unwrap());
    assert!(!ia.run(auth::has_credentials));
    assert!(ib.run(auth::has_credentials));
    assert!(ib.run(|| Config::load().is_ok()));
}

/// Counts the drops of the probes of dropped instances.
static DROPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Probe;

impl Drop for Probe {
    fn drop(&mut self) {
        DROPPED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

static PROBE: instance::Scoped<Probe> = instance::Scoped::new(|| Probe);

#[test]
fn the_values_of_an_instance_are_dropped_with_it() {
    use std::sync::atomic::Ordering::SeqCst;
    let before = DROPPED.load(SeqCst);
    let first = Instance::new(Some("iso-drop")).unwrap();
    first.run(|| {
        let _ = &*PROBE;
        messages::remember_name("8:orgid:y", "Demo");
    });
    let id = first.id();
    assert_eq!(DROPPED.load(SeqCst), before, "alive while held");
    drop(first);
    assert_eq!(
        DROPPED.load(SeqCst),
        before + 1,
        "dropped with the instance"
    );
    let again = Instance::new(Some("iso-drop")).unwrap();
    assert_ne!(again.id(), id, "a new instance");
    assert!(again.run(|| messages::cached_name("8:orgid:y")).is_none());
}

/// A host process serves one profile (`whinchat-host --profile name`): the
/// account's folder is exactly that profile's folder, below `profiles/`,
/// whatever other profiles exist beside it, and nothing that the account
/// does lists or opens them (the other folder here is unreadable, so a read
/// would fail).
#[cfg(unix)]
#[test]
fn an_account_works_in_exactly_its_own_profile_folder() {
    use std::os::unix::fs::PermissionsExt;
    let (a, b) = (
        CorpBackend::with_profile("iso-dir-a").unwrap(),
        CorpBackend::with_profile("iso-dir-b").unwrap(),
    );
    let dir = |x: &CorpBackend| x.instance().run(|| Config::config_dir().unwrap());
    let (da, db) = (dir(&a), dir(&b));
    assert_ne!(da, db);
    assert!(!da.starts_with(&db) && !db.starts_with(&da));
    assert_eq!(da.file_name().unwrap(), "iso-dir-a");
    assert_eq!(db.file_name().unwrap(), "iso-dir-b");
    let profiles = da.parent().unwrap();
    assert_eq!(profiles, db.parent().unwrap());
    assert_eq!(profiles.file_name().unwrap(), "profiles");
    assert_eq!(a.instance().profile().as_deref(), Some("iso-dir-a"));
    assert_eq!(
        a.instance()
            .run(|| config::profile_dir("iso-dir-a").unwrap()),
        da
    );
    // The other profile's folder: present, with a file, and closed.
    std::fs::create_dir_all(&db).unwrap();
    std::fs::write(db.join("config.toml"), "# demo\n").unwrap();
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Everything that resolves a path for A stays in A's folder.
    assert_eq!(a.instance().run(|| Config::config_dir().unwrap()), da);
    assert!(
        a.instance()
            .run(|| config::profile_dir("../iso-dir-b"))
            .is_err(),
        "a profile name is never a path"
    );
    // Listing is the one-shot form's job (`--list-profiles`) and reads names
    // only: it does not open a profile's folder.
    let listed = config::existing_profiles();
    assert!(listed.iter().any(|p| p == "iso-dir-b"));
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(&db).unwrap();
}
