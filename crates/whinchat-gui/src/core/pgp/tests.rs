//! The OpenPGP module with throwaway keys, a fake lookup and a key store in memory. No real
//! profile, no real keyring and no real server is touched; the one network test talks to a
//! server on 127.0.0.1.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use whinchat_pgp::keyring::Source;
use whinchat_pgp::testing::{generate, public_armor, secret_armor};
use whinchat_protocol::BoxFuture;

use super::*;
use crate::core::cache::MemoryKeyStore;

/// Answers what was put in, and remembers what was asked.
#[derive(Default)]
struct FakeFetch {
    answers: Mutex<HashMap<String, Result<Vec<u8>, FetchError>>>,
    asked: Mutex<Vec<String>>,
}

impl Fetcher for FakeFetch {
    fn get(&self, url: String) -> BoxFuture<'static, Result<Vec<u8>, FetchError>> {
        self.asked.lock().unwrap().push(url.clone());
        let a = self
            .answers
            .lock()
            .unwrap()
            .get(&url)
            .cloned()
            .unwrap_or(Err(FetchError::NotFound));
        Box::pin(async move { a })
    }
}

struct Rig {
    rt: tokio::runtime::Runtime,
    pgp: Arc<Pgp>,
    fetch: Arc<FakeFetch>,
    changes: Receiver<()>,
    traffic: Arc<Mutex<Vec<(String, String)>>>,
}

fn rig_with(path: Option<std::path::PathBuf>, keys: Option<Arc<MemoryKeyStore>>) -> Rig {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let fetch = Arc::new(FakeFetch::default());
    let (tx, changes): (Sender<()>, Receiver<()>) = channel();
    let tx = Mutex::new(tx);
    let pgp = Pgp::new(
        rt.handle().clone(),
        path,
        keys.map(|k| k as Arc<dyn KeyStore>),
        Wiring {
            fetcher: fetch.clone(),
            agent: Arc::new(NoAgent),
        },
        Arc::new(move || {
            let _ = tx.lock().unwrap().send(());
        }),
    );
    let traffic = Arc::new(Mutex::new(Vec::new()));
    let seen = traffic.clone();
    pgp.set_traffic_hook(Arc::new(move |host, feature, _, _| {
        seen.lock().unwrap().push((host.into(), feature.into()));
    }));
    Rig {
        rt,
        pgp,
        fetch,
        changes,
        traffic,
    }
}

fn rig() -> Rig {
    rig_with(None, None)
}

impl Rig {
    /// Waits until `cond` holds; every change of the module wakes it, no sleeping in between.
    fn wait(&self, cond: impl Fn() -> bool) {
        for _ in 0..200 {
            if cond() {
                return;
            }
            let _ = self.changes.recv_timeout(Duration::from_millis(100));
        }
        assert!(cond(), "timed out");
    }

    fn state_of(&self, text: &str) -> String {
        match self.pgp.row_view(text) {
            Some(v) => {
                let j: Value = serde_json::from_str(&v.json).unwrap();
                j["state"].as_str().unwrap().to_string()
            }
            None => "none".into(),
        }
    }

    fn notice_kind(&self) -> String {
        let v: Value = serde_json::from_str(&self.pgp.view_json(&[])).unwrap();
        v["notice"]["kind"].as_str().unwrap_or("").to_string()
    }

    fn view(&self, conv: &str) -> Value {
        serde_json::from_str(&self.pgp.view_json(&[(conv.to_string(), false)])).unwrap()
    }
}

/// Two people, each with a rig that holds the own key and the other's public key.
struct Duo {
    alice: Rig,
    bob: Rig,
    alice_fp: String,
    bob_fp: String,
}

fn fingerprint_of(rig: &Rig, kind: &str) -> String {
    let v: Value = serde_json::from_str(&rig.pgp.view_json(&[])).unwrap();
    v[kind][0]["fingerprint"].as_str().unwrap().to_string()
}

fn duo() -> Duo {
    let (a, b) = (
        generate("alice@example.invalid", None),
        generate("bob@example.invalid", None),
    );
    let (alice, bob) = (rig(), rig());
    for (rig, own, other) in [(&alice, &a, &b), (&bob, &b, &a)] {
        rig.pgp.set_enabled(true);
        rig.pgp
            .import_bytes(&secret_armor(own), ImportKind::Secret, Source::File);
        rig.pgp
            .import_bytes(&public_armor(other), ImportKind::Public, Source::File);
    }
    let (alice_fp, bob_fp) = (fingerprint_of(&alice, "own"), fingerprint_of(&bob, "own"));
    Duo {
        alice,
        bob,
        alice_fp,
        bob_fp,
    }
}

fn encrypt(from: &Rig, conv: &str, to_fp: &str, text: &str) -> Result<String, SendError> {
    from.pgp.set_conv(conv, true, &[to_fp.to_string()], None);
    from.rt.block_on(from.pgp.encrypt_message(conv, text))
}

const PLAIN: &str = "meet at the usual place at nine, bring the blue folder";

#[test]
fn nothing_happens_while_the_feature_is_off() {
    let r = rig();
    assert!(!r.pgp.enabled());
    let armor_like = format!(
        "-----BEGIN PGP MESSAGE-----\n\n{}\n-----END PGP MESSAGE-----",
        "A".repeat(200)
    );
    assert!(r.pgp.row_view(&armor_like).is_none());
    // Import, lookups and encryption are refused, and say why.
    r.pgp.import_bytes(b"x", ImportKind::Public, Source::File);
    assert_eq!(r.notice_kind(), "disabled");
    r.pgp.fetch_wkd("bob@example.invalid");
    assert!(r.fetch.asked.lock().unwrap().is_empty());
    assert!(!r.pgp.encrypts("a|c"));
}

#[test]
fn a_message_is_encrypted_before_it_is_sent_and_read_on_the_other_side() {
    let d = duo();
    let armor = encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN).unwrap();
    assert!(armor.starts_with("-----BEGIN PGP MESSAGE-----"));
    assert!(!armor.contains("usual place"));
    // The own side reads the echo from what was sent, at once.
    assert_eq!(d.alice.state_of(&armor), "done");
    // The other side reads it in the background.
    assert_eq!(d.bob.state_of(&armor), "pending");
    d.bob.wait(|| d.bob.state_of(&armor) == "done");
    let v = d.bob.pgp.row_view(&armor).unwrap();
    assert_eq!(v.text, PLAIN);
    let j: Value = serde_json::from_str(&v.json).unwrap();
    // Signed by a key in the list that the person has not verified.
    assert_eq!(j["signature"]["state"], "good");
    assert_eq!(j["signature"]["verified"], false);
    d.bob.pgp.set_trust(&d.alice_fp, true);
    // Verified keys are known in the next reading (a new message).
    let armor2 = encrypt(&d.alice, "a|c", &d.bob_fp, "second").unwrap();
    d.bob.pgp.row_view(&armor2);
    d.bob.wait(|| d.bob.state_of(&armor2) == "done");
    let j: Value = serde_json::from_str(&d.bob.pgp.row_view(&armor2).unwrap().json).unwrap();
    assert_eq!(j["signature"]["verified"], true);
}

#[test]
fn text_beside_the_block_is_flagged_and_not_taken_as_encrypted() {
    let d = duo();
    let armor = encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN).unwrap();
    let wrapped = format!("see below\n> {}\ncheers", armor.replace('\n', "\n> "));
    d.bob.pgp.row_view(&wrapped);
    d.bob.wait(|| d.bob.state_of(&wrapped) == "done");
    let v = d.bob.pgp.row_view(&wrapped).unwrap();
    let j: Value = serde_json::from_str(&v.json).unwrap();
    assert_eq!(j["outside"], true);
    assert!(v.text.contains(PLAIN) && v.text.contains("see below"));
}

#[test]
fn a_message_for_another_key_and_damaged_ones_say_so() {
    let d = duo();
    let carol = generate("carol@example.invalid", None);
    let stranger = rig();
    stranger.pgp.set_enabled(true);
    stranger
        .pgp
        .import_bytes(&secret_armor(&carol), ImportKind::Secret, Source::File);
    let armor = encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN).unwrap();
    stranger.pgp.row_view(&armor);
    stranger.wait(|| stranger.state_of(&armor) == "no-key");
    // Flip a character in the body.
    let mut damaged: Vec<char> = armor.chars().collect();
    let at = damaged.len() / 2;
    damaged[at] = if damaged[at] == 'A' { 'B' } else { 'A' };
    let damaged: String = damaged.into_iter().collect();
    d.bob.pgp.row_view(&damaged);
    d.bob
        .wait(|| matches!(d.bob.state_of(&damaged).as_str(), "invalid" | "no-key"));
}

#[test]
fn a_failed_encryption_never_falls_back_to_plain_text() {
    let d = duo();
    // No recipient chosen.
    d.alice.pgp.set_conv("a|none", true, &[], None);
    assert!(d.alice.pgp.encrypts("a|none"));
    assert_eq!(
        d.alice
            .rt
            .block_on(d.alice.pgp.encrypt_message("a|none", PLAIN)),
        Err(SendError::NoRecipients)
    );
    // A recipient that is not in the list.
    let stray = "AB".repeat(20);
    d.alice.pgp.set_conv("a|stray", true, &[stray], None);
    assert_eq!(
        d.alice
            .rt
            .block_on(d.alice.pgp.encrypt_message("a|stray", PLAIN)),
        Err(SendError::UnknownRecipient)
    );
    // Too large.
    d.alice
        .pgp
        .set_conv("a|big", true, std::slice::from_ref(&d.bob_fp), None);
    let big = "x".repeat(whinchat_pgp::engine::MAX_PLAINTEXT + 1);
    assert_eq!(
        d.alice
            .rt
            .block_on(d.alice.pgp.encrypt_message("a|big", &big)),
        Err(SendError::TooLarge)
    );
    // Every refusal has a translated sentence.
    for e in [
        SendError::NoOwnKey,
        SendError::Locked,
        SendError::KeyChange,
        SendError::Token,
    ] {
        assert!(e.key().starts_with("error-pgp-"));
    }
}

#[test]
fn without_an_own_key_nothing_is_encrypted() {
    let r = rig();
    r.pgp.set_enabled(true);
    let bob = generate("bob@example.invalid", None);
    r.pgp
        .import_bytes(&public_armor(&bob), ImportKind::Public, Source::File);
    let fp = fingerprint_of(&r, "contacts");
    r.pgp.set_conv("a|c", true, &[fp], None);
    assert_eq!(
        r.rt.block_on(r.pgp.encrypt_message("a|c", PLAIN)),
        Err(SendError::NoOwnKey)
    );
}

#[test]
fn a_new_key_for_a_known_address_blocks_encryption_until_it_is_decided() {
    let d = duo();
    let impostor = generate("bob@example.invalid", None);
    d.alice.pgp.import_bytes(
        &public_armor(&impostor),
        ImportKind::Public,
        Source::Keyserver,
    );
    assert_eq!(d.alice.notice_kind(), "key-change");
    let v = d.alice.view("a|c");
    assert_eq!(v["pending"].as_array().unwrap().len(), 1);
    // The old key is still pinned, but nothing is encrypted to this address now.
    assert_eq!(
        encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN),
        Err(SendError::KeyChange)
    );
    // Reject: the old key works again.
    let new_fp = v["pending"][0]["new"]["fingerprint"]
        .as_str()
        .unwrap()
        .to_string();
    d.alice.pgp.resolve(&new_fp, "reject");
    assert!(encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN).is_ok());
    // Replace: the conversation follows to the new key.
    d.alice.pgp.import_bytes(
        &public_armor(&impostor),
        ImportKind::Public,
        Source::Keyserver,
    );
    d.alice.pgp.resolve(&new_fp, "replace");
    let v = d.alice.view("a|c");
    assert_eq!(
        v["convs"]["a|c"]["recipients"][0]["fingerprint"],
        new_fp.as_str()
    );
}

#[test]
fn a_locked_key_asks_and_reads_after_the_passphrase() {
    let (a, b) = (
        generate("alice@example.invalid", None),
        generate("bob@example.invalid", Some("correct horse")),
    );
    let dir = tempfile::tempdir().unwrap();
    let alice = rig();
    let bob = rig_with(
        Some(dir.path().join("pgp-keys.bin")),
        Some(Arc::new(MemoryKeyStore::default())),
    );
    for (rig, own, other) in [(&alice, &a, &b), (&bob, &b, &a)] {
        rig.pgp.set_enabled(true);
        rig.pgp
            .import_bytes(&secret_armor(own), ImportKind::Secret, Source::File);
        rig.pgp
            .import_bytes(&public_armor(other), ImportKind::Public, Source::File);
    }
    let (bob_fp, bob_own) = (
        fingerprint_of(&alice, "contacts"),
        fingerprint_of(&bob, "own"),
    );
    let armor = encrypt(&alice, "a|c", &bob_fp, PLAIN).unwrap();
    bob.pgp.row_view(&armor);
    bob.wait(|| bob.state_of(&armor) == "locked");
    let j: Value = serde_json::from_str(&bob.pgp.row_view(&armor).unwrap().json).unwrap();
    assert_eq!(
        (j["kind"].as_str(), j["fingerprint"].as_str()),
        (Some("passphrase"), Some(bob_own.as_str()))
    );
    // A wrong passphrase is said to be wrong, and is not kept.
    bob.pgp.provide_secret(&bob_own, "wrong");
    bob.pgp.row_view(&armor);
    bob.wait(|| {
        let j: Value = serde_json::from_str(&bob.pgp.row_view(&armor).unwrap().json).unwrap();
        j["state"] == "locked" && j["wrong"] == true
    });
    bob.pgp.provide_secret(&bob_own, "correct horse");
    bob.pgp.row_view(&armor);
    bob.wait(|| bob.state_of(&armor) == "done");
    // Locking forgets the passphrase, what was read and the keys in memory; opening reads
    // the sealed list again, and the message has to be unlocked again.
    bob.pgp.lock_keys();
    assert!(!bob.pgp.enabled());
    assert!(bob.pgp.row_view(&armor).is_none());
    assert!(bob.view("")["own"].as_array().unwrap().is_empty());
    assert_eq!(
        bob.rt.block_on(bob.pgp.encrypt_message("a|c", PLAIN)),
        Err(SendError::Disabled)
    );
    // Nothing can change the list while it is locked, and nothing is written over it.
    bob.pgp.set_enabled(false);
    bob.pgp.unlock_keys();
    assert!(bob.pgp.enabled());
    assert_eq!(bob.view("")["own"].as_array().unwrap().len(), 1);
    bob.pgp.row_view(&armor);
    bob.wait(|| bob.state_of(&armor) == "locked");
}

#[test]
fn sending_with_a_locked_signing_key_asks_for_the_passphrase_and_sends_nothing_before() {
    let (a, b) = (
        generate("alice@example.invalid", Some("correct horse")),
        generate("bob@example.invalid", None),
    );
    let alice = rig();
    alice.pgp.set_enabled(true);
    alice
        .pgp
        .import_bytes(&secret_armor(&a), ImportKind::Secret, Source::File);
    alice
        .pgp
        .import_bytes(&public_armor(&b), ImportKind::Public, Source::File);
    let (own, bob) = (
        fingerprint_of(&alice, "own"),
        fingerprint_of(&alice, "contacts"),
    );
    assert_eq!(encrypt(&alice, "a|c", &bob, PLAIN), Err(SendError::Locked));
    let v = alice.view("a|c");
    assert_eq!(v["prompt"]["purpose"], "sign");
    assert_eq!(v["prompt"]["fingerprint"], own.as_str());
    assert_eq!(v["prompt"]["wrong"], false);
    // A wrong passphrase asks again and says so.
    alice.pgp.provide_secret(&own, "wrong");
    assert_eq!(
        alice.rt.block_on(alice.pgp.encrypt_message("a|c", PLAIN)),
        Err(SendError::Locked)
    );
    assert_eq!(alice.view("a|c")["prompt"]["wrong"], true);
    alice.pgp.provide_secret(&own, "correct horse");
    assert!(
        alice
            .rt
            .block_on(alice.pgp.encrypt_message("a|c", PLAIN))
            .is_ok()
    );
}

#[test]
fn a_conversation_set_to_encrypt_never_goes_out_in_the_clear_when_the_keys_are_away() {
    use crate::core::pgp::Plan;
    let r = rig();
    r.pgp.set_enabled(true);
    r.pgp.set_conv("a|c", true, &[], None);
    assert_eq!(r.pgp.plan("a|c"), Plan::Encrypt);
    assert_eq!(r.pgp.plan("a|other"), Plan::Plain);
    // The lock took the list: the conversation that was set to encrypt is refused.
    r.pgp.lock_keys();
    assert_eq!(r.pgp.plan("a|c"), Plan::Refuse(SendError::Unavailable));
    assert_eq!(r.pgp.plan("a|other"), Plan::Plain);
    r.pgp.unlock_keys();
    assert_eq!(r.pgp.plan("a|c"), Plan::Encrypt);
}

#[test]
fn locking_without_a_stored_list_keeps_the_keys_in_memory() {
    let r = rig();
    r.pgp.set_enabled(true);
    r.pgp.import_bytes(
        &secret_armor(&generate("alice@example.invalid", None)),
        ImportKind::Secret,
        Source::File,
    );
    // Nowhere else to read them from: wiping would lose them for good.
    r.pgp.lock_keys();
    r.pgp.unlock_keys();
    assert_eq!(r.view("")["own"].as_array().unwrap().len(), 1);
}

#[test]
fn wkd_and_key_server_lookups_happen_only_on_request_and_are_logged() {
    let r = rig();
    r.pgp.set_enabled(true);
    let bob = generate("bob@example.invalid", None);
    let urls = whinchat_pgp::discovery::wkd_urls("bob@example.invalid").unwrap();
    // The advanced method has nothing, the direct one has the key.
    r.fetch
        .answers
        .lock()
        .unwrap()
        .insert(urls.direct.clone(), Ok(public_armor(&bob)));
    assert!(r.fetch.asked.lock().unwrap().is_empty());
    r.pgp.fetch_wkd("bob@example.invalid");
    r.wait(|| r.notice_kind() == "imported");
    assert_eq!(
        *r.fetch.asked.lock().unwrap(),
        vec![urls.advanced.clone(), urls.direct.clone()]
    );
    let seen = r.traffic.lock().unwrap().clone();
    assert!(seen.iter().all(|(_, f)| f == FEATURE_WKD));
    assert_eq!(seen.len(), 2);
    // The key server is off until the person turns it on.
    r.pgp.fetch_keyserver("bob@example.invalid");
    assert_eq!(r.notice_kind(), "disabled");
    let asked = r.fetch.asked.lock().unwrap().len();
    r.pgp
        .set_keyserver(true, "https://keys.example.invalid", "vks");
    r.pgp.fetch_keyserver("carol@example.invalid");
    r.wait(|| r.notice_kind() == "not-found");
    assert_eq!(
        r.fetch.asked.lock().unwrap()[asked],
        "https://keys.example.invalid/vks/v1/by-email/carol%40example.invalid"
    );
    assert!(
        r.traffic
            .lock()
            .unwrap()
            .iter()
            .any(|(h, f)| h == "keys.example.invalid" && f == FEATURE_KEYSERVER)
    );
    // An address that is not https is refused.
    r.pgp
        .set_keyserver(true, "http://keys.example.invalid", "vks");
    assert_eq!(r.notice_kind(), "bad-server");
    // A key for another address than the one asked for is not imported.
    r.fetch.answers.lock().unwrap().insert(
        "https://keys.example.invalid/vks/v1/by-email/dave%40example.invalid".into(),
        Ok(public_armor(&bob)),
    );
    r.pgp.fetch_keyserver("dave@example.invalid");
    r.wait(|| r.notice_kind() == "unknown-recipient");
}

#[test]
fn the_key_list_is_sealed_on_disk_and_an_old_copy_is_not_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let alice = generate("alice@example.invalid", None);
    {
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        r.pgp.set_enabled(true);
        r.pgp
            .import_bytes(&secret_armor(&alice), ImportKind::Secret, Source::File);
        assert_eq!(r.view("")["status"], "stored");
    }
    let first = std::fs::read(&path).unwrap();
    assert!(first.starts_with(b"WCPGP001"));
    let text = String::from_utf8_lossy(&first).into_owned();
    assert!(!text.contains("PRIVATE KEY") && !text.contains("example.invalid"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // A restart finds the key.
    let bob = generate("bob@example.invalid", None);
    {
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        assert!(r.pgp.enabled());
        assert_eq!(r.view("")["own"].as_array().unwrap().len(), 1);
        r.pgp
            .import_bytes(&public_armor(&bob), ImportKind::Public, Source::File);
    }
    // The first file put back: the keyring knows a later write, so it is not used.
    std::fs::write(&path, &first).unwrap();
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.view("")["status"], "rolled-back");
    assert!(r.view("")["own"].as_array().unwrap().is_empty());
    assert!(dir.path().join("pgp-keys.bin.unreadable").exists());
}

#[test]
fn an_altered_file_is_set_aside_and_without_a_keyring_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    {
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        r.pgp.set_enabled(true);
    }
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    let r = rig_with(Some(path.clone()), Some(keys));
    assert_eq!(r.view("")["status"], "unreadable");
    assert!(!r.pgp.enabled());
    // No keyring: memory only, and no file.
    let other = dir.path().join("none.bin");
    let r = rig_with(Some(other.clone()), None);
    r.pgp.set_enabled(true);
    assert_eq!(r.view("")["status"], "memory");
    assert!(!other.exists());
}

#[test]
fn the_keyring_is_not_asked_before_anything_is_stored_and_a_stored_file_is_never_overwritten_blind()
{
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    // Unused: no keyring entry is made or read.
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert!(keys.accounts().is_empty() && !path.exists());
    r.pgp.set_enabled(true);
    r.pgp.import_bytes(
        &secret_armor(&generate("alice@example.invalid", None)),
        ImportKind::Secret,
        Source::File,
    );
    drop(r);
    let stored = std::fs::read(&path).unwrap();
    // The keyring does not answer at the start: the list is in memory, and the file stays.
    keys.down.store(true, Ordering::SeqCst);
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.view("")["status"], "blocked");
    keys.down.store(false, Ordering::SeqCst);
    r.pgp.set_enabled(true);
    r.pgp.import_bytes(
        &public_armor(&generate("bob@example.invalid", None)),
        ImportKind::Public,
        Source::File,
    );
    assert_eq!(std::fs::read(&path).unwrap(), stored);
    // Opening again reads the old list.
    r.pgp.lock_keys();
    r.pgp.unlock_keys();
    assert_eq!(r.view("")["own"].as_array().unwrap().len(), 1);
    assert_eq!(r.view("")["status"], "stored");
}

#[test]
fn a_lost_key_list_is_not_taken_for_an_empty_one_until_the_person_says_so() {
    use crate::core::pgp::Plan;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let alice = generate("alice@example.invalid", None);
    let bob = generate("bob@example.invalid", None);
    {
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        r.pgp.set_enabled(true);
        r.pgp
            .import_bytes(&secret_armor(&alice), ImportKind::Secret, Source::File);
        r.pgp.set_conv("a|old", true, &[], None);
        assert_eq!(r.view("")["status"], "stored");
    }
    let saved = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    // The keyring knows a write: the list is missing, not new.
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.view("")["status"], "missing");
    // Nothing is written over the loss, and OpenPGP sends nothing ...
    r.pgp.set_enabled(true);
    r.pgp
        .import_bytes(&public_armor(&bob), ImportKind::Public, Source::File);
    let bob_fp = fingerprint_of(&r, "contacts");
    assert!(!path.exists());
    assert_eq!(r.view("")["status"], "missing");
    assert_eq!(encrypt(&r, "a|c", &bob_fp, PLAIN), Err(SendError::Lost));
    assert_eq!(r.pgp.plan("a|c"), Plan::Refuse(SendError::Lost));
    // ... and no conversation sends: which ones were set to OpenPGP was in the lost list, so
    // "normal sending" could be plain text in one that was ("a|old"). Also behind the lock.
    assert_eq!(r.pgp.plan("a|old"), Plan::Refuse(SendError::Lost));
    assert_eq!(r.pgp.plan("a|other"), Plan::Refuse(SendError::Lost));
    r.pgp.lock_keys();
    assert_eq!(r.pgp.plan("a|old"), Plan::Refuse(SendError::Unavailable));
    r.pgp.unlock_keys();
    assert_eq!(r.pgp.plan("a|old"), Plan::Refuse(SendError::Lost));
    drop(r);
    // The copy put back is read as before.
    std::fs::write(&path, &saved).unwrap();
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.view("")["status"], "stored");
    assert_eq!(r.view("")["own"].as_array().unwrap().len(), 1);
    drop(r);
    // Without a copy, the person starts with an empty list: it is written and used.
    std::fs::remove_file(&path).unwrap();
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.view("")["status"], "missing");
    r.pgp.start_empty_list();
    assert_eq!(r.view("")["status"], "stored");
    assert!(path.exists());
    r.pgp.set_enabled(true);
    r.pgp
        .import_bytes(&public_armor(&bob), ImportKind::Public, Source::File);
    r.pgp
        .import_bytes(&secret_armor(&alice), ImportKind::Secret, Source::File);
    assert_eq!(r.pgp.plan("a|c"), Plan::Plain);
    assert!(encrypt(&r, "a|c", &bob_fp, PLAIN).is_ok());
    drop(r);
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.view("")["status"], "stored");
    // A profile that never had a list still starts without a warning.
    let fresh = rig_with(
        Some(dir.path().join("other.bin")),
        Some(Arc::new(MemoryKeyStore::default())),
    );
    assert_eq!(fresh.view("")["status"], "stored");
}

#[test]
fn deleting_everything_removes_the_file_and_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    r.pgp.set_enabled(true);
    assert!(path.exists() && !keys.accounts().is_empty());
    r.pgp.destroy();
    assert!(!path.exists());
    assert!(keys.accounts().is_empty());
    assert!(!r.pgp.enabled());
}

/// Deleting everything while the keyring does not answer leaves no block behind: the page says
/// the list is in memory, and sending does what that says (no refusal without a way out).
#[test]
fn deleting_everything_while_blocked_leaves_no_block() {
    use crate::core::pgp::Plan;
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    {
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        r.pgp.set_enabled(true);
    }
    let copy = std::fs::read(&path).unwrap();
    keys.down.store(true, Ordering::SeqCst);
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.view("")["status"], "blocked");
    r.pgp.destroy();
    assert!(!path.exists());
    // A copy put back in the same run (a backup, a sync) is read at the next start.
    std::fs::write(&path, &copy).unwrap();
    assert_eq!(r.view("")["status"], "memory");
    assert_eq!(r.pgp.plan("a|other"), Plan::Plain);
}

#[test]
fn hostile_texts_are_bounded() {
    let d = duo();
    // A huge text with no block, many blocks and a block that is too big.
    assert!(d.bob.pgp.row_view(&"a".repeat(2_000_000)).is_none());
    let one = "-----BEGIN PGP MESSAGE-----\n\nAAAAAAAA\n-----END PGP MESSAGE-----\n";
    assert_eq!(d.bob.state_of(&one.repeat(10)), "multiple");
    let big = format!(
        "-----BEGIN PGP MESSAGE-----\n\n{}\n-----END PGP MESSAGE-----",
        "A".repeat(300_000)
    );
    assert_eq!(d.bob.state_of(&big), "too-large");
    // Junk inside a block is reported, not trusted.
    d.bob.pgp.row_view(one);
    d.bob
        .wait(|| !matches!(d.bob.state_of(one).as_str(), "pending" | "done"));
    assert_ne!(d.bob.state_of(one), "done");
}

#[test]
fn the_readable_messages_in_memory_are_capped() {
    let d = duo();
    let mut last = String::new();
    for i in 0..(MAX_ENTRIES + 20) {
        last = encrypt(&d.alice, "a|c", &d.bob_fp, &format!("message {i}")).unwrap();
    }
    assert_eq!(d.alice.state_of(&last), "done");
    assert!(d.alice.pgp.lock().overlay.len() <= MAX_ENTRIES);
}

#[test]
fn the_conversation_hint_needs_every_recent_message_to_be_read() {
    let d = duo();
    let a1 = encrypt(&d.alice, "a|c", &d.bob_fp, "one").unwrap();
    let a2 = encrypt(&d.alice, "a|c", &d.bob_fp, "two").unwrap();
    assert!(d.alice.pgp.all_encrypted(&[&a1, &a2]));
    assert!(!d.alice.pgp.all_encrypted(&[&a1, "plain text"]));
    assert!(!d.alice.pgp.all_encrypted(&[&a1, &format!("before\n{a2}")]));
    assert!(!d.alice.pgp.all_encrypted(&[]));
}

#[test]
fn only_a_server_on_this_computer_may_be_asked_over_plain_http() {
    assert!(fetch::is_loopback("http://127.0.0.1:8080/x"));
    assert!(fetch::is_loopback("http://localhost/x"));
    assert!(!fetch::is_loopback("http://keys.example.invalid/x"));
    assert!(!fetch::is_loopback("https://127.0.0.1/x"));
}

mod network {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;
    use crate::core::netconf::test_net::{FakeResolver, direct, manual, proxy};

    /// Key lookups are made under the network settings and the policy, like every other path:
    /// the proxy in force is used, `require_proxy` and `deny_hosts` hold, and a mail domain
    /// that is an address or an internal name reaches nothing.
    #[tokio::test]
    async fn lookups_follow_the_proxy_and_the_policy_and_no_internal_target() {
        let r = FakeResolver {
            known: vec![
                ("keys.example.com", "93.184.216.34"),
                ("wiki.corp", "10.0.0.5"),
            ],
            ..FakeResolver::default()
        };
        let get = |e: whinchat_plugin_net::Egress, url: &'static str| {
            let r = &r;
            async move { fetch::fetch_via(&e, r, &|ip| ip, url.into(), true).await }
        };
        let (purl, seen) = proxy();
        assert_eq!(
            get(manual(&purl, true), "https://keys.example.com/pks/lookup").await,
            Err(FetchError::Failed)
        );
        assert_eq!(
            seen.lock().unwrap().clone(),
            ["CONNECT keys.example.com:443 HTTP/1.1"]
        );
        assert!(r.asked.lock().unwrap().is_empty(), "the proxy resolves");
        // The addresses that `wkd_urls` makes of such mail domains.
        for url in [
            "https://127.0.0.1/.well-known/openpgpkey/hu/x?l=bob",
            "https://openpgpkey.127.0.0.1/.well-known/openpgpkey/127.0.0.1/hu/x",
            "https://wiki.corp/.well-known/openpgpkey/hu/x?l=bob",
            "https://openpgpkey.wiki.corp/x",
        ] {
            for e in [direct(false, &[]), manual(&purl, false)] {
                assert_eq!(get(e, url).await, Err(FetchError::Failed), "{url}");
            }
        }
        assert_eq!(
            seen.lock().unwrap().len(),
            1,
            "the proxy was asked only once"
        );
        // `require_proxy` without a proxy, and a denied host.
        assert_eq!(
            get(direct(true, &[]), "https://keys.example.com/x").await,
            Err(FetchError::Failed)
        );
        assert_eq!(
            get(
                direct(false, &["keys.example.com"]),
                "https://keys.example.com/x"
            )
            .await,
            Err(FetchError::Failed)
        );
    }

    /// A server on loopback that answers every request with `reply(request line)`.
    fn serve(reply: impl Fn(&str) -> Vec<u8> + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut b).is_ok_and(|n| n == 1) {
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let _ = stream.write_all(&reply(head.lines().next().unwrap_or("")));
            }
        });
        base
    }

    fn http(status: &str, extra: &str, body: &[u8]) -> Vec<u8> {
        let mut v = format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n",
            body.len()
        )
        .into_bytes();
        v.extend_from_slice(body);
        v
    }

    #[tokio::test]
    async fn answers_are_read_bounded_and_redirects_are_not_followed() {
        let body = b"key bytes".to_vec();
        let base = serve(move |line| {
            if line.contains("/ok") {
                http("200 OK", "", &body)
            } else if line.contains("/gone") {
                http("404 Not Found", "", b"")
            } else if line.contains("/redirect") {
                http(
                    "302 Found",
                    "location: http://127.0.0.1:9/elsewhere\r\n",
                    b"",
                )
            } else {
                http("200 OK", "", &vec![b'x'; fetch::MAX_BODY + 1])
            }
        });
        assert_eq!(
            fetch::fetch(format!("{base}/ok"), false).await,
            Ok(b"key bytes".to_vec())
        );
        assert_eq!(
            fetch::fetch(format!("{base}/gone"), false).await,
            Err(FetchError::NotFound)
        );
        assert_eq!(
            fetch::fetch(format!("{base}/redirect"), false).await,
            Err(FetchError::Failed)
        );
        assert_eq!(
            fetch::fetch(format!("{base}/big"), false).await,
            Err(FetchError::Failed)
        );
        // Plain http is refused when https is required.
        assert_eq!(
            fetch::fetch(format!("{base}/ok"), true).await,
            Err(FetchError::Failed)
        );
    }

    #[test]
    fn a_lookup_against_a_local_key_server_imports_the_key() {
        let bob = generate("bob@example.invalid", None);
        let armored = public_armor(&bob);
        let base = serve(move |line| {
            assert!(
                line.starts_with("GET /vks/v1/by-email/bob%40example.invalid"),
                "{line}"
            );
            http("200 OK", "", &armored)
        });
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (tx, rx) = channel::<()>();
        let tx = Mutex::new(tx);
        let pgp = Pgp::new(
            rt.handle().clone(),
            None,
            None,
            Wiring {
                fetcher: Arc::new(Https),
                agent: Arc::new(NoAgent),
            },
            Arc::new(move || {
                let _ = tx.lock().unwrap().send(());
            }),
        );
        pgp.set_enabled(true);
        pgp.set_keyserver(true, &base, "vks");
        pgp.fetch_keyserver("bob@example.invalid");
        for _ in 0..100 {
            let v: Value = serde_json::from_str(&pgp.view_json(&[])).unwrap();
            if v["notice"]["kind"] == "imported" {
                assert_eq!(v["contacts"].as_array().unwrap().len(), 1);
                assert_eq!(v["contacts"][0]["source"], "keyserver");
                return;
            }
            let _ = rx.recv_timeout(Duration::from_millis(100));
        }
        panic!("no answer");
    }
}

mod keymgmt;

/// OpenPGP switched off as a whole: a conversation set to OpenPGP does not fall back to plain
/// text (its button is gone from the composer, nothing in it says so). It refuses with the reason;
/// the others send as usual.
#[test]
fn switched_off_as_a_whole_a_conversation_set_to_it_sends_nothing() {
    use crate::core::pgp::Plan;
    let r = rig();
    r.pgp.set_enabled(true);
    r.pgp.set_conv("a|c", true, &[], None);
    assert_eq!(r.pgp.plan("a|c"), Plan::Encrypt);
    r.pgp.set_enabled(false);
    assert_eq!(r.pgp.plan("a|c"), Plan::Refuse(SendError::Disabled));
    assert_eq!(r.pgp.plan("a|other"), Plan::Plain);
    // Off for the conversation (with the feature on again), then off as a whole: plain.
    r.pgp.set_enabled(true);
    r.pgp.set_conv("a|c", false, &[], None);
    r.pgp.set_enabled(false);
    assert_eq!(r.pgp.plan("a|c"), Plan::Plain);
}

/// A lost list (gone, unreadable, or an older copy put back) keeps refusing every send through
/// whatever the person does on the key page next (switch on, import a key, set a conversation,
/// forget an account): those writes would start a new, empty list in which no conversation is set
/// to OpenPGP, so the ones that were would send in the clear. Only "start with an empty key list"
/// ends the block.
#[test]
fn only_starting_with_an_empty_list_ends_the_block_of_a_lost_one() {
    use crate::core::pgp::Plan;
    let refused = Plan::Refuse(SendError::Lost);
    let bob = generate("bob@example.invalid", None);
    for how in ["unreadable", "rolled-back", "missing"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pgp-keys.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        {
            let r = rig_with(Some(path.clone()), Some(keys.clone()));
            r.pgp.set_enabled(true);
            r.pgp.set_conv("a|old", true, &[], None);
        }
        let older = std::fs::read(&path).unwrap();
        {
            let r = rig_with(Some(path.clone()), Some(keys.clone()));
            r.pgp.set_conv("a|new", true, &[], None);
        }
        match how {
            "unreadable" => {
                let mut bytes = std::fs::read(&path).unwrap();
                let last = bytes.len() - 1;
                bytes[last] ^= 1;
                std::fs::write(&path, &bytes).unwrap();
            }
            "rolled-back" => std::fs::write(&path, &older).unwrap(),
            _ => std::fs::remove_file(&path).unwrap(),
        }
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        assert_eq!(r.view("")["status"], how);
        assert_eq!(r.pgp.plan("a|old"), refused, "{how}");
        // What the person may do next on the key page.
        r.pgp.set_enabled(true);
        r.pgp
            .import_bytes(&public_armor(&bob), ImportKind::Public, Source::File);
        r.pgp.set_conv("p:x|c", true, &[], None);
        r.pgp.forget_account("p:x");
        assert_eq!(r.view("")["status"], how, "{how}");
        assert_eq!(r.pgp.plan("a|old"), refused, "{how}");
        drop(r);
        // A restart does not end it either.
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        assert_eq!(r.pgp.plan("a|old"), refused, "{how}");
        // The person's decision does.
        r.pgp.start_empty_list();
        assert_eq!(r.view("")["status"], "stored", "{how}");
        assert_eq!(r.pgp.plan("a|old"), Plan::Plain, "{how}");
    }
}

/// The list was gone while the keyring did not answer at the start: that looks like a profile
/// that never had one. When the keyring answers at the first write and knows of a list, the
/// list is missing: that write does not turn the loss into a fresh, empty list (in which no
/// conversation is set to OpenPGP), and the next start still shows it.
#[test]
fn a_lost_list_the_keyring_tells_of_only_later_is_never_turned_into_a_fresh_one() {
    use crate::core::pgp::Plan;
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    {
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        r.pgp.set_enabled(true);
        r.pgp.set_conv("a|old", true, &[], None);
    }
    std::fs::remove_file(&path).unwrap();
    keys.down.store(true, Ordering::SeqCst);
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    keys.down.store(false, Ordering::SeqCst);
    r.pgp.set_enabled(true);
    assert_eq!(r.view("")["status"], "missing");
    assert!(!path.exists());
    assert_eq!(r.pgp.plan("a|old"), Plan::Refuse(SendError::Lost));
    drop(r);
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.view("")["status"], "missing");
    assert_eq!(r.pgp.plan("a|old"), Plan::Refuse(SendError::Lost));
}

/// While the keyring does not answer, the list in memory is not the stored one: what is set in
/// it is dropped when the keyring answers and the stored list is read. A conversation set to
/// OpenPGP then would send in the clear, so none is set meanwhile. The person has a way out:
/// starting with an empty list for this run, which keeps the stored file for the next start.
#[test]
fn while_the_keyring_does_not_answer_nothing_is_set_that_would_be_dropped_and_there_is_a_way_out() {
    use crate::core::pgp::Plan;
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    {
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        r.pgp.set_enabled(true);
        r.pgp.set_conv("a|old", true, &[], None);
    }
    let stored = std::fs::read(&path).unwrap();
    keys.down.store(true, Ordering::SeqCst);
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.view("")["status"], "blocked");
    r.pgp.set_enabled(true);
    assert_eq!(r.view("")["status"], "blocked");
    r.pgp.set_conv("a|new", true, &[], None);
    assert_eq!(r.view("a|new")["convs"]["a|new"]["enabled"], false);
    assert_eq!(r.pgp.plan("a|new"), Plan::Refuse(SendError::Lost));
    keys.down.store(false, Ordering::SeqCst);
    assert_eq!(r.pgp.plan("a|old"), Plan::Encrypt);
    drop(r);
    // The keyring stays away: starting with an empty list lifts the block for this run only.
    keys.down.store(true, Ordering::SeqCst);
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.pgp.plan("a|other"), Plan::Refuse(SendError::Lost));
    r.pgp.start_empty_list();
    assert_eq!(r.view("")["status"], "memory");
    assert_eq!(r.pgp.plan("a|other"), Plan::Plain);
    keys.down.store(false, Ordering::SeqCst);
    r.pgp.set_enabled(true);
    assert_eq!(std::fs::read(&path).unwrap(), stored);
    drop(r);
    let r = rig_with(Some(path.clone()), Some(keys.clone()));
    assert_eq!(r.view("")["status"], "stored");
    assert_eq!(r.pgp.plan("a|old"), Plan::Encrypt);
}

/// A list set aside keeps its copy when a later list is set aside too: the first copy may be
/// the only one with the person's secret keys (an older copy put back, then a new list begun).
#[test]
fn a_second_list_set_aside_never_replaces_the_first_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let alice = generate("alice@example.invalid", None);
    {
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        r.pgp.set_enabled(true);
        r.pgp
            .import_bytes(&secret_armor(&alice), ImportKind::Secret, Source::File);
    }
    let first = std::fs::read(&path).unwrap();
    {
        // A later write, then the first file is put back: set aside, and a new list is begun.
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        r.pgp.set_enabled(false);
    }
    std::fs::write(&path, &first).unwrap();
    {
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        assert_eq!(r.view("")["status"], "rolled-back");
        r.pgp.start_empty_list();
        r.pgp.set_enabled(true);
        assert_eq!(r.view("")["status"], "stored");
    }
    // The new list does not open either.
    let mut second = std::fs::read(&path).unwrap();
    let last = second.len() - 1;
    second[last] ^= 1;
    std::fs::write(&path, &second).unwrap();
    let r = rig_with(Some(path.clone()), Some(keys));
    assert_eq!(r.view("")["status"], "unreadable");
    let copies: Vec<Vec<u8>> = crate::core::profilecheck::asides_of(&path)
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    assert!(copies.contains(&first), "the first copy is gone");
    assert!(copies.contains(&second), "the second copy is gone");
}

/// EN-18: a profile that never used OpenPGP is never held up, whatever the keyring does at the
/// start or later, and with a keyring entry whose first write never reached the disk.
#[test]
fn a_profile_that_never_used_openpgp_is_never_held_up() {
    use crate::core::cache::{DataKey, KeyRecord};
    use crate::core::pgp::Plan;
    use std::sync::atomic::Ordering;
    for how in [
        "answers",
        "later",
        "never",
        "no-keyring",
        "first-write-lost",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pgp-keys.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        if how == "first-write-lost" {
            let key = DataKey::generate().unwrap();
            keys.store("pgp-v1", &KeyRecord { key, counter: 0 })
                .unwrap();
        }
        keys.down
            .store(matches!(how, "later" | "never"), Ordering::SeqCst);
        let keys = (how != "no-keyring").then_some(keys);
        for _ in 0..2 {
            let r = rig_with(Some(path.clone()), keys.clone());
            if how == "later" {
                keys.as_ref().unwrap().down.store(false, Ordering::SeqCst);
            }
            let status = r.view("")["status"].clone();
            assert!(status == "stored" || status == "memory", "{how}: {status}");
            for conv in ["a|c", "talk:a1|c1"] {
                assert_eq!(r.pgp.plan(conv), Plan::Plain, "{how}");
            }
            r.pgp.lock_keys();
            assert_eq!(r.pgp.plan("a|c"), Plan::Plain, "{how}");
            r.pgp.unlock_keys();
            assert_eq!(r.pgp.plan("a|c"), Plan::Plain, "{how}");
            assert!(!path.exists(), "{how}");
        }
    }
}

/// EN-18: in every state that holds sending up (the list gone, not opening, an older copy, the
/// keyring not answering) nothing is sent, and receiving and reading go on: a message shows as
/// it arrived (the switch was in the list), and is read with a key put in memory meanwhile.
#[test]
fn receiving_and_reading_go_on_while_sending_is_held_up() {
    use crate::core::pgp::Plan;
    use std::sync::atomic::Ordering;
    let alice = generate("alice@example.invalid", None);
    let bob = generate("bob@example.invalid", None);
    let b = rig();
    b.pgp.set_enabled(true);
    b.pgp
        .import_bytes(&secret_armor(&bob), ImportKind::Secret, Source::File);
    b.pgp
        .import_bytes(&public_armor(&alice), ImportKind::Public, Source::File);
    let alice_fp = fingerprint_of(&b, "contacts");
    let armor = encrypt(&b, "b|c", &alice_fp, PLAIN).unwrap();
    for how in ["missing", "unreadable", "rolled-back", "blocked"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pgp-keys.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        {
            let r = rig_with(Some(path.clone()), Some(keys.clone()));
            r.pgp.set_enabled(true);
            r.pgp
                .import_bytes(&secret_armor(&alice), ImportKind::Secret, Source::File);
            r.pgp.set_conv("a|c", true, &[], None);
            r.wait(|| r.state_of(&armor) == "done");
        }
        let older = std::fs::read(&path).unwrap();
        {
            let r = rig_with(Some(path.clone()), Some(keys.clone()));
            r.pgp.set_conv("a|new", true, &[], None);
        }
        match how {
            "missing" => std::fs::remove_file(&path).unwrap(),
            "unreadable" => {
                let mut bytes = std::fs::read(&path).unwrap();
                let last = bytes.len() - 1;
                bytes[last] ^= 1;
                std::fs::write(&path, &bytes).unwrap();
            }
            "rolled-back" => std::fs::write(&path, &older).unwrap(),
            _ => keys.down.store(true, Ordering::SeqCst),
        }
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        assert_eq!(r.view("")["status"], how);
        let refused = Plan::Refuse(SendError::Lost);
        assert_eq!(r.pgp.plan("a|c"), refused, "{how}");
        assert_eq!(r.pgp.plan("a|other"), refused, "{how}");
        assert_eq!(refused, Plan::Refuse(SendError::Lost));
        assert_eq!(SendError::Lost.key(), "error-pgp-lost");
        // Shown as it arrived.
        assert!(r.pgp.row_view(&armor).is_none(), "{how}");
        r.pgp.set_enabled(true);
        if how == "blocked" {
            // Nothing is taken in while the keyring does not answer: shown as not readable.
            r.pgp
                .import_bytes(&secret_armor(&alice), ImportKind::Secret, Source::File);
            r.wait(|| r.state_of(&armor) == "no-key");
        } else {
            r.pgp
                .import_bytes(&secret_armor(&alice), ImportKind::Secret, Source::File);
            r.wait(|| r.state_of(&armor) == "done");
            assert_eq!(r.pgp.row_view(&armor).unwrap().text, PLAIN, "{how}");
            assert_eq!(
                encrypt(&r, "a|c", &fingerprint_of(&r, "own"), PLAIN),
                Err(SendError::Lost),
                "{how}"
            );
        }
        assert_eq!(r.pgp.plan("a|c"), refused, "{how}");
    }
}

#[test]
fn a_key_list_too_large_to_read_back_is_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys: Arc<dyn crate::core::cache::KeyStore> = Arc::new(MemoryKeyStore::default());
    let (mut store, mut file, _) = store::Store::open(Some(path.clone()), Some(keys.clone()));
    assert_eq!(store.save(&mut file), Status::Stored);
    let stored = std::fs::read(&path).unwrap();
    file.conv
        .insert("x".repeat(81 * 1024 * 1024), store::ConvSettings::default());
    assert_eq!(store.save(&mut file), Status::Memory);
    assert_eq!(std::fs::read(&path).unwrap(), stored);
    let (_, _, status) = store::Store::open(Some(path), Some(keys));
    assert_eq!(status, Status::Stored);
}
