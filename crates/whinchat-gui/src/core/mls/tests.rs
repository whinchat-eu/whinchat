//! The glue: two installations (A and B) that pass wire texts by hand, the plan of a send, the
//! rows, the sealed file and its rollback, the policy.

use std::sync::Arc;

use super::{Body, Mls, Plan, Rule, Status};
use crate::core::cache::{KeyStore, MemoryKeyStore};

const CONV: &str = "talk:a1|c1";

fn mls(path: Option<std::path::PathBuf>, keys: Option<Arc<MemoryKeyStore>>) -> Arc<Mls> {
    let m = Mls::new(path, keys.map(|k| k as Arc<dyn KeyStore>), Arc::new(|| {}));
    m.set_enabled(true);
    m
}

/// A invites, B accepts: both active.
fn pair() -> (Arc<Mls>, Arc<Mls>) {
    let (a, b) = (mls(None, None), mls(None, None));
    let invite = a.start(CONV).unwrap();
    assert_eq!(b.row(CONV, &invite, false), Some(Body::Note("invitation")));
    let accept = b.accept(CONV).unwrap();
    assert_eq!(a.row(CONV, &accept, false), Some(Body::Note("started")));
    (a, b)
}

#[test]
fn off_by_default_and_a_wire_message_shows_only_its_hint() {
    let a = Mls::new(None, None, Arc::new(|| {}));
    assert!(!a.enabled());
    assert!(a.start(CONV).is_err());
    let other = mls(None, None);
    let invite = other.start(CONV).unwrap();
    assert!(
        matches!(a.row(CONV, &invite, false), Some(Body::Hint(h)) if h.starts_with("[Whinchat"))
    );
    assert_eq!(a.row(CONV, "plain text", false), None);
    assert_eq!(a.plan(CONV), Plan::Plain);
}

#[test]
fn consent_on_both_sides_then_text_both_ways_and_the_lock_level() {
    let (a, b) = (mls(None, None), mls(None, None));
    assert_eq!(a.plan(CONV), Plan::Plain);
    let invite = a.start(CONV).unwrap();
    // A waits: nothing goes out in plain text meanwhile.
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-waiting"));
    assert_eq!(a.row(CONV, &invite, true), Some(Body::Note("own-invite")));
    // B was only invited: B still writes in plain text until B accepts.
    b.row(CONV, &invite, false);
    assert_eq!(b.plan(CONV), Plan::Plain);
    assert_eq!(b.active(CONV), None);
    let accept = b.accept(CONV).unwrap();
    assert_eq!(b.active(CONV), Some(false));
    a.row(CONV, &accept, false);
    assert_eq!(a.plan(CONV), Plan::Encrypt);
    let m = a.encrypt(CONV, "hello").unwrap();
    assert!(!m.contains("hello"));
    // The own echo shows the remembered text; the other side decrypts it.
    assert_eq!(a.row(CONV, &m, true), Some(Body::Text("hello".into())));
    assert_eq!(b.row(CONV, &m, false), Some(Body::Text("hello".into())));
    // Shown again (history loaded again): the same text, not "already read".
    assert_eq!(b.row(CONV, &m, false), Some(Body::Text("hello".into())));
    // Both see the same safety number; verification is the person's mark.
    assert_eq!(a.safety_number(CONV), b.safety_number(CONV));
    let code = b.code_text(CONV).unwrap();
    assert_eq!(a.check_code(CONV, &code), Some(true));
    let last = code.chars().last().unwrap();
    let other = format!(
        "{}{}",
        &code[..code.len() - 1],
        if last == '0' { '1' } else { '0' }
    );
    assert_eq!(a.check_code(CONV, &other), Some(false));
    // The number typed with spaces counts too.
    assert_eq!(
        a.check_code(CONV, &a.safety_number(CONV).unwrap()),
        Some(true)
    );
    assert_eq!(a.check_code(CONV, "nonsense"), None);
    assert_eq!(a.set_level(CONV, "verified"), Ok(None));
    assert_eq!(a.active(CONV), Some(true));
}

#[test]
fn never_plain_text_while_a_session_holds_the_conversation() {
    let (a, b) = pair();
    // Switched off with a session: refused, not plain.
    a.set_enabled(false);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-off"));
    a.set_enabled(true);
    // Too long: refused with its reason.
    let long = "x".repeat(8001);
    assert_eq!(a.encrypt(CONV, &long), Err("error-mls-too-large"));
    // Out of step on B: refused until rebuilt.
    let _lost = a.renewal_for_test();
    for i in 0..3 {
        let m = a.encrypt(CONV, &format!("{i}")).unwrap();
        b.row(CONV, &m, false);
    }
    assert_eq!(b.plan(CONV), Plan::Refuse("error-mls-broken"));
    // Ending is explicit; afterwards plain text is allowed again.
    let end = b.end(CONV).unwrap();
    assert_eq!(b.plan(CONV), Plan::Plain);
    assert_eq!(a.row(CONV, &end, false), Some(Body::Note("ended")));
    // An end is not signed, so it does not open plain text on the other side: A ends too.
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-broken"));
    assert_eq!(a.conv_json(CONV, true)["phase"], "ended-by-peer");
    a.end(CONV).unwrap();
    assert_eq!(a.plan(CONV), Plan::Plain);
}

#[test]
fn an_end_or_a_blocked_key_from_the_service_never_opens_plain_text() {
    // The service sends an end in the other side's name.
    let (a, _b) = pair();
    let forged = whinchat_mls::wire::encode(whinchat_mls::wire::Kind::End, b"");
    assert_eq!(a.row(CONV, &forged, false), Some(Body::Note("ended")));
    assert_ne!(a.plan(CONV), Plan::Plain);
    // A key A blocked once (M) comes back while A has a session with B.
    let (a, m) = pair();
    let end = a.set_level(CONV, "blocked").unwrap().unwrap();
    m.row(CONV, &end, false);
    let b = mls(None, None);
    let invite = b.start(CONV).unwrap();
    a.row(CONV, &invite, false);
    b.row(CONV, &a.accept(CONV).unwrap(), false);
    assert_eq!(a.set_level(CONV, "verified"), Ok(None));
    let pinned = a.identities().1[0].1["fingerprint"].clone();
    let again = m.start(CONV).unwrap();
    a.row(CONV, &again, false);
    // Nothing in plain text, the invitation is gone, and B stays pinned and verified.
    assert_ne!(a.plan(CONV), Plan::Plain);
    let json = a.conv_json(CONV, true);
    assert_eq!(json["hasOffer"], false);
    assert_eq!(json["level"], "verified");
    assert_eq!(a.identities().1[0].1["fingerprint"], pinned);
    // So the session is rebuilt with B, not refused as blocked.
    let invite = a.start(CONV).unwrap();
    b.row(CONV, &invite, false);
    a.row(CONV, &b.accept(CONV).unwrap(), false);
    assert_eq!(a.active(CONV), Some(true));
}

#[test]
fn the_policy_can_forbid_or_require() {
    let (a, b) = pair();
    a.set_rule(Rule::Forbidden);
    assert!(!a.enabled());
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-off"));
    assert!(a.start("talk:a1|c2").is_err());
    a.set_rule(Rule::Required);
    assert!(a.enabled());
    // The person cannot switch it off or end the session.
    a.set_enabled(false);
    assert!(a.enabled());
    assert_eq!(a.end(CONV), Err("error-mls-required"));
    // An end from the other side does not open plain text.
    let end = b.end(CONV).unwrap();
    a.row(CONV, &end, false);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-broken"));
}

#[test]
fn a_key_change_resets_the_verification() {
    let (a, b) = pair();
    assert_eq!(a.set_level(CONV, "verified"), Ok(None));
    let first = a.identities().1[0].1["fingerprint"].clone();
    // B loses everything and starts again with a new identity.
    let b2 = mls(None, None);
    let _ = b;
    let invite = b2.start(CONV).unwrap();
    a.row(CONV, &invite, false);
    let accept = a.accept(CONV).unwrap();
    b2.row(CONV, &accept, false);
    let json = a.conv_json(CONV, true);
    assert_eq!(json["keyChanged"], true);
    assert_eq!(json["verified"], false);
    assert_eq!(json["level"], "unknown");
    assert_eq!(a.active(CONV), Some(false));
    // The key manager shows the new key and the old one with the level it had.
    let (own, ids) = a.identities();
    assert!(own.is_some());
    let id = &ids[0].1;
    assert_ne!(id["fingerprint"], first);
    assert_eq!(id["history"][0]["fingerprint"], first);
    assert_eq!(id["history"][0]["level"], "verified");
}

#[test]
fn a_blocked_identity_gets_no_session() {
    let (a, b) = pair();
    // Verified only after comparing in an active session; unknown names are refused.
    assert_eq!(a.set_level(CONV, "nonsense"), Err("error-mls-state"));
    assert_eq!(a.set_level("talk:a1|none", "seen"), Err("error-mls-state"));
    // Blocking ends the session and gives the end to send.
    let end = a.set_level(CONV, "blocked").unwrap().unwrap();
    assert_eq!(a.active(CONV), None);
    assert_eq!(a.plan(CONV), Plan::Plain);
    assert_eq!(b.row(CONV, &end, false), Some(Body::Note("ended")));
    assert_eq!(a.set_level(CONV, "verified"), Err("error-mls-state"));
    // No new session from this side, and an invitation of the blocked key is declined.
    assert_eq!(a.start(CONV), Err("error-mls-blocked"));
    let invite = b.start(CONV).unwrap();
    a.row(CONV, &invite, false);
    assert_eq!(a.conv_json(CONV, true)["phase"], "idle");
    assert_eq!(a.accept(CONV), Err("error-mls-blocked"));
    assert_eq!(a.conv_json(CONV, true)["level"], "blocked");
    // Back to "seen": a new session is possible again.
    assert_eq!(a.set_level(CONV, "seen"), Ok(None));
    let _ = b.end(CONV);
    let invite = a.start(CONV).unwrap();
    b.row(CONV, &invite, false);
    let accept = b.accept(CONV).unwrap();
    a.row(CONV, &accept, false);
    assert_eq!(a.active(CONV), Some(false));
    assert_eq!(a.identities().1[0].1["level"], "seen");
}

#[test]
fn a_blocked_key_that_comes_back_stays_blocked() {
    let (a, b) = pair();
    a.set_level(CONV, "blocked").unwrap();
    // A new key from the other side: a new identity, unknown, the blocked one in the history.
    let b2 = mls(None, None);
    let invite = b2.start(CONV).unwrap();
    a.row(CONV, &invite, false);
    assert_eq!(a.conv_json(CONV, true)["level"], "unknown");
    a.decline(CONV).unwrap();
    // The blocked key again: its invitation is dropped; the pin stays on the newer key.
    let _ = b.end(CONV);
    let invite = b.start(CONV).unwrap();
    a.row(CONV, &invite, false);
    assert_eq!(a.conv_json(CONV, true)["phase"], "idle");
    assert_eq!(a.conv_json(CONV, true)["hasOffer"], false);
    assert_eq!(a.accept(CONV), Err("error-mls-state"));
    assert_eq!(a.identities().1[0].1["history"][0]["level"], "blocked");
}

#[test]
fn a_replayed_or_reflected_ciphertext_is_not_shown_as_a_new_message() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = mls(None, None);
    let b = mls(Some(path.clone()), Some(keys.clone()));
    let invite = a.start(CONV).unwrap();
    b.row_of(CONV, Some("m1"), &invite, false);
    a.row_of(CONV, Some("m2"), &b.accept(CONV).unwrap(), false);
    let m = a.encrypt(CONV, "pay the invoice").unwrap();
    let text = Some(Body::Text("pay the invoice".into()));
    assert_eq!(b.row_of(CONV, Some("m3"), &m, false), text);
    // The same message again (history loaded again): the same text.
    assert_eq!(b.row_of(CONV, Some("m3"), &m, false), text);
    // The service shows the ciphertext again as a new message, also after a restart.
    let damaged = Some(Body::Note("damaged"));
    assert_eq!(b.row_of(CONV, Some("m9"), &m, false), damaged);
    drop(b);
    let b = mls(Some(path), Some(keys));
    assert_eq!(b.row_of(CONV, Some("m9"), &m, false), damaged);
    assert_eq!(b.row_of(CONV, Some("m3"), &m, false), text);
    // A's own message shown to A as one of B (a reflection), and B's as one of B's own.
    assert_eq!(a.row_of(CONV, Some("m3"), &m, false), damaged);
    assert_eq!(a.row_of(CONV, Some("m3"), &m, true), text);
    assert_eq!(b.row_of(CONV, Some("m3"), &m, true), damaged);
}

#[test]
fn the_sealed_file_keeps_sessions_and_a_rollback_never_reuses_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = mls(Some(path.clone()), Some(keys.clone()));
    let b = mls(None, None);
    let invite = a.start(CONV).unwrap();
    b.row(CONV, &invite, false);
    let accept = b.accept(CONV).unwrap();
    a.row(CONV, &accept, false);
    let m1 = a.encrypt(CONV, "one").unwrap();
    b.row(CONV, &m1, false);
    assert_eq!(a.status(), Status::Stored);
    // Nothing readable in the file.
    let raw = std::fs::read(&path).unwrap();
    assert!(!raw.windows(3).any(|w| w == b"one"));
    let backup = raw.clone();
    let m2 = a.encrypt(CONV, "two").unwrap();
    b.row(CONV, &m2, false);
    drop(a);
    // Opened again: the session goes on.
    let a = mls(Some(path.clone()), Some(keys.clone()));
    assert_eq!(a.plan(CONV), Plan::Encrypt);
    assert_eq!(a.row(CONV, &m1, true), Some(Body::Text("one".into())));
    let r = b.encrypt(CONV, "reply").unwrap();
    assert_eq!(a.row(CONV, &r, false), Some(Body::Text("reply".into())));
    drop(a);
    // The older copy is put back: its sessions are restored, never used.
    std::fs::write(&path, &backup).unwrap();
    let a = mls(Some(path.clone()), Some(keys.clone()));
    // A lost state for the sessions begun after the copy: nothing goes out until the person
    // starts again (`a_copy_put_back_never_opens_plain_text`).
    assert_eq!(a.status(), Status::Unreadable);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    a.forget_unreadable();
    assert_eq!(a.status(), Status::Stored);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-broken"));
    assert_eq!(a.conv_json(CONV, true)["phase"], "restored");
    assert!(a.encrypt(CONV, "with old keys").is_err());
    // The remembered texts survive; the session is rebuilt with the other side's consent.
    assert_eq!(a.row(CONV, &m1, true), Some(Body::Text("one".into())));
    let invite = a.start(CONV).unwrap();
    assert_eq!(b.row(CONV, &invite, false), Some(Body::Note("invitation")));
    assert_eq!(b.plan(CONV), Plan::Refuse("error-mls-broken"));
    let accept = b.accept(CONV).unwrap();
    a.row(CONV, &accept, false);
    let m3 = a.encrypt(CONV, "three").unwrap();
    assert_eq!(b.row(CONV, &m3, false), Some(Body::Text("three".into())));
    // A damaged file is set aside, and nothing goes out in plain text until the person
    // starts again.
    drop(a);
    std::fs::write(
        &path,
        b"WCMLS001garbage-garbage-garbage-garbage-garbage-garbage",
    )
    .unwrap();
    let a = mls(Some(path.clone()), Some(keys));
    assert_eq!(a.status(), Status::Unreadable);
    assert!(dir.path().join("mls-state.bin.unreadable").exists());
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    a.forget_unreadable();
    assert_eq!(a.plan(CONV), Plan::Plain);
}

/// The switch lives in the sealed file too: a state that is lost (damaged, deleted, or the
/// keyring did not answer) must not read as "off" and let a protected chat go out in plain
/// text. Opened without `set_enabled`, as the program opens it.
/// An older copy put back (the keyring counter is newer) is a lost state for the sessions it does
/// not know: a session begun after the copy, or a copy from before the switch was on, never
/// sends in plain text; the bar offers "start again".
#[test]
fn a_copy_put_back_never_opens_plain_text() {
    let later = "talk:a1|c2";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = Mls::new(
        Some(path.clone()),
        Some(keys.clone() as Arc<dyn KeyStore>),
        Arc::new(|| {}),
    );
    a.set_enabled(true);
    a.set_enabled(false);
    let off = std::fs::read(&path).unwrap();
    a.set_enabled(true);
    let b = mls(None, None);
    let invite = a.start(CONV).unwrap();
    b.row(CONV, &invite, false);
    let accept = b.accept(CONV).unwrap();
    a.row(CONV, &accept, false);
    let with_conv = std::fs::read(&path).unwrap();
    let c = mls(None, None);
    let invite = a.start(later).unwrap();
    c.row(later, &invite, false);
    let accept = c.accept(later).unwrap();
    a.row(later, &accept, false);
    assert_eq!(a.plan(later), Plan::Encrypt);
    drop(a);
    for (copy, what) in [
        (&with_conv, "session begun after the copy"),
        (&off, "copy from before the switch"),
    ] {
        std::fs::write(&path, copy).unwrap();
        let a = Mls::new(
            Some(path.clone()),
            Some(keys.clone() as Arc<dyn KeyStore>),
            Arc::new(|| {}),
        );
        assert!(a.plan(later) != Plan::Plain, "{what}");
        assert!(a.plan(CONV) != Plan::Plain, "{what}");
        assert!(a.enabled(), "{what}: the bar shows");
        assert_eq!(a.plan("matrix:m1|!room"), Plan::Plain, "{what}");
        // Starting again: the sessions of the copy stay restored, no old key is used.
        a.forget_unreadable();
        assert!(a.plan(CONV) != Plan::Encrypt, "{what}");
        drop(a);
    }
}

/// A state this version does not read in full is lost, never a fresh start: a file of a newer
/// version, or a session in it that does not load (of a newer version, say), does not let a
/// protected conversation send in plain text.
#[test]
fn a_state_of_another_version_never_opens_plain_text() {
    use base64::Engine as _;
    let session = base64::engine::general_purpose::STANDARD.encode(br#"{"v":2}"#);
    let one = format!(
        r#"{{"v":1,"enabled":true,"convs":{{"{CONV}":{{"session":"{session}","pin":null,"key_changed":false,"shown":[]}}}}}}"#
    );
    for (body, what) in [
        (r#"{"v":2,"enabled":true}"#.to_string(), "a newer file"),
        (one, "a session that does not load"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mls-state.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let (mut store, _, _) =
            super::store::Store::open(Some(path.clone()), Some(keys.clone() as Arc<dyn KeyStore>));
        assert_eq!(store.save(body.as_bytes()), Status::Stored);
        let a = Mls::new(Some(path), Some(keys as Arc<dyn KeyStore>), Arc::new(|| {}));
        assert_eq!(a.status(), Status::Unreadable, "{what}");
        assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"), "{what}");
        assert_eq!(a.plan("matrix:m1|!room"), Plan::Plain, "{what}");
    }
}

/// While the state is lost, switching the feature off does not let plain text out either: a
/// known session refuses then too (`error-mls-off`). Only "start again" lifts it, and it can be
/// reached without a one-to-one chat (the settings page).
#[test]
fn switching_off_a_lost_state_does_not_send_plain_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = mls(Some(path.clone()), Some(keys.clone()));
    drop(a);
    std::fs::write(
        &path,
        b"WCMLS001damaged-damaged-damaged-damaged-damaged-dam",
    )
    .unwrap();
    let a = Mls::new(Some(path), Some(keys as Arc<dyn KeyStore>), Arc::new(|| {}));
    assert_eq!(a.status(), Status::Unreadable);
    a.set_enabled(false);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    a.forget_unreadable();
    assert_eq!(a.plan(CONV), Plan::Plain);
}

#[test]
fn a_lost_state_never_opens_plain_text() {
    let raw = |path: &std::path::Path, keys: &Arc<MemoryKeyStore>| {
        Mls::new(
            Some(path.to_path_buf()),
            Some(keys.clone() as Arc<dyn KeyStore>),
            Arc::new(|| {}),
        )
    };
    let active = |path: &std::path::Path, keys: &Arc<MemoryKeyStore>| {
        let a = mls(Some(path.to_path_buf()), Some(keys.clone()));
        let b = mls(None, None);
        let invite = a.start(CONV).unwrap();
        b.row(CONV, &invite, false);
        let accept = b.accept(CONV).unwrap();
        a.row(CONV, &accept, false);
        assert_eq!(a.plan(CONV), Plan::Encrypt);
        assert_eq!(a.status(), Status::Stored);
    };
    let other = "matrix:m1|!room";
    // Damaged file.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    active(&path, &keys);
    std::fs::write(
        &path,
        b"WCMLS001damaged-damaged-damaged-damaged-damaged-dam",
    )
    .unwrap();
    let a = raw(&path, &keys);
    assert_eq!(a.status(), Status::Unreadable);
    assert!(a.enabled(), "the bar with \"start again\" shows");
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    // A backend that never holds a session is not held up.
    assert_eq!(a.plan(other), Plan::Plain);
    // Whatever happens next writes nothing over the loss and keeps the block.
    let _ = a.start(CONV);
    a.forget_account("talk:a1");
    assert_eq!(a.status(), Status::Unreadable);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    a.forget_unreadable();
    assert_eq!(a.plan(CONV), Plan::Plain);
    // Deleted file: the keyring's counter says there was one.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    active(&path, &keys);
    std::fs::remove_file(&path).unwrap();
    let a = raw(&path, &keys);
    assert_eq!(a.status(), Status::Unreadable);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    // Starting again goes on with the counter, so the deleted copy put back is a rollback.
    a.forget_unreadable();
    assert_eq!(a.status(), Status::Stored);
    // The keyring did not answer at the start.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    active(&path, &keys);
    keys.down.store(true, std::sync::atomic::Ordering::SeqCst);
    let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = told.clone();
    let a = Mls::new(
        Some(path.clone()),
        Some(keys.clone() as Arc<dyn KeyStore>),
        Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }),
    );
    assert_eq!(a.status(), Status::Unreadable);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    // Nothing is begun that the file read later would replace.
    assert_eq!(a.start(other), Err("error-mls-unreadable"));
    assert_eq!(a.accept(CONV), Err("error-mls-unreadable"));
    // Once it answers, the next send reads the file, and the interface is told.
    keys.down.store(false, std::sync::atomic::Ordering::SeqCst);
    let before = told.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(a.plan(CONV), Plan::Encrypt);
    assert_eq!(a.status(), Status::Stored);
    assert!(told.load(std::sync::atomic::Ordering::SeqCst) > before);
    // The seal opens but the content is not a state this version reads.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let (mut store, _, _) =
        super::store::Store::open(Some(path.clone()), Some(keys.clone() as Arc<dyn KeyStore>));
    assert_eq!(store.save(br#"{"v":"one"}"#), Status::Stored);
    let a = raw(&path, &keys);
    assert_eq!(a.status(), Status::Unreadable);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    // A person who never used it: no file, no keyring entry, still off and plain.
    let dir = tempfile::tempdir().unwrap();
    let a = raw(
        &dir.path().join("mls-state.bin"),
        &Arc::new(MemoryKeyStore::default()),
    );
    assert_eq!(a.status(), Status::Stored);
    assert!(!a.enabled());
    assert_eq!(a.plan(CONV), Plan::Plain);
}

#[test]
fn key_renewal_goes_out_before_the_fiftieth_message() {
    let (a, b) = pair();
    for i in 0..whinchat_mls::session::RENEW_AFTER {
        assert_eq!(a.renewal(CONV), None);
        let m = a.encrypt(CONV, &format!("{i}")).unwrap();
        b.row(CONV, &m, false);
    }
    let commit = a.renewal(CONV).unwrap();
    a.renewal_done(CONV, true);
    assert_eq!(a.row(CONV, &commit, true), Some(Body::Note("own-renewal")));
    assert_eq!(b.row(CONV, &commit, false), Some(Body::Note("renewed")));
    let m = a.encrypt(CONV, "after").unwrap();
    assert_eq!(b.row(CONV, &m, false), Some(Body::Text("after".into())));
}

#[test]
fn hostile_rows_change_nothing() {
    let (a, b) = pair();
    for bad in [
        "whinchat-mls:1:msg:AAAA".to_string(),
        "whinchat-mls:1:invite:AAAA".into(),
        "whinchat-mls:1:accept:AAAA".into(),
        format!("whinchat-mls:1:msg:{}", "A".repeat(70_000)),
        "whinchat-mls:1:end:AAAA".into(),
    ] {
        let _ = b.row(CONV, &bad, false);
        assert_eq!(b.plan(CONV), Plan::Encrypt, "{bad:.40}");
    }
    let m = a.encrypt(CONV, "still fine").unwrap();
    assert_eq!(
        b.row(CONV, &m, false),
        Some(Body::Text("still fine".into()))
    );
}

/// One look at the conversation, as the rows do it: the wire messages are read first, then the
/// plain-text ones are checked. Returns the ids marked "not end-to-end encrypted".
fn look(m: &Mls, list: &[(&str, &str, bool)]) -> Vec<String> {
    for (id, text, from_me) in list {
        m.row_of(CONV, Some(id), text, *from_me);
    }
    let plain: Vec<(&str, &str)> = list.iter().map(|(id, t, _)| (*id, *t)).collect();
    let mut out: Vec<String> = m
        .unprotected(CONV, &plain)
        .into_iter()
        .map(String::from)
        .collect();
    out.sort();
    out
}

#[test]
fn plain_text_that_comes_during_a_session_is_marked_and_older_history_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = mls(None, None);
    let b = mls(Some(path.clone()), Some(keys.clone()));
    let invite = a.start(CONV).unwrap();
    let mut list = vec![
        ("p0", "older plain text", false),
        ("w1", invite.as_str(), false),
        ("p1", "plain text while invited", false),
    ];
    // Invited, then looked at again: nothing is marked.
    assert!(look(&b, &list).is_empty());
    assert!(look(&b, &list).is_empty());
    let accept = b.accept(CONV).unwrap();
    a.row_of(CONV, Some("w2"), &accept, false);
    list.push(("w2", accept.as_str(), true));
    // The service puts a plain text into the active session.
    list.push(("p2", "injected by the service", false));
    assert_eq!(look(&b, &list), ["p2"]);
    // Older history that loads in front later is not marked.
    list.insert(0, ("p00", "much older plain text", false));
    assert_eq!(look(&b, &list), ["p2"]);
    // The mark is sealed with the state and survives a restart; what comes next is marked too.
    drop(b);
    let b = mls(Some(path), Some(keys));
    list.push(("p3", "another one", true));
    assert_eq!(look(&b, &list), ["p2", "p3"]);
    // A window with nothing seen before (more came than it holds): all of it is new.
    assert_eq!(
        look(&b, &[("q1", "x", false), ("q2", "y", false)]),
        ["q1", "q2"]
    );
    // Ended by the person: plain text is expected again, the old marks stay.
    b.end(CONV).unwrap();
    list.push(("p4", "after the end", false));
    assert_eq!(look(&b, &list), ["p2", "p3"]);
    // The inviter looks only after the acceptance came: what the other side wrote before it
    // accepted is not marked, what follows the acceptance is.
    let list = [
        ("w1", invite.as_str(), true),
        ("r1", "plain text before the acceptance", false),
        ("w2", accept.as_str(), false),
        ("r2", "injected by the service", false),
    ];
    assert_eq!(look(&a, &list), ["r2"]);
    // A conversation without a session marks nothing.
    assert!(a.unprotected("talk:a1|other", &[("x", "plain")]).is_empty());
}

impl Mls {
    /// A row without a message id of the service (the tests that do not look at replays).
    fn row(&self, conv: &str, text: &str, from_me: bool) -> Option<Body> {
        self.row_of(conv, None, text, from_me)
    }

    /// Test only: a renewal applied on this side, as if the other side never got it.
    fn renewal_for_test(&self) -> Option<String> {
        let mut g = self.lock();
        let id = whinchat_mls::Identity::from_bytes(&g.identity.as_ref()?.to_bytes())?;
        let c = g.convs.get_mut(CONV)?;
        let out = c.s.begin_renewal(&id).ok()?;
        c.s.confirm_renewal().ok()?;
        Some(out)
    }
}

/// The file was gone while the keyring did not answer at the start: that looks like a profile
/// that never used the feature. When the keyring answers at the first write and knows of a file,
/// the state is lost: that write does not turn it into a fresh one, and the next start still
/// shows it.
#[test]
fn a_lost_state_the_keyring_tells_of_only_later_never_turns_fresh() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    {
        let (a, b) = (mls(Some(path.clone()), Some(keys.clone())), mls(None, None));
        b.row(CONV, &a.start(CONV).unwrap(), false);
        a.row(CONV, &b.accept(CONV).unwrap(), false);
        assert_eq!(a.plan(CONV), Plan::Encrypt);
    }
    std::fs::remove_file(&path).unwrap();
    keys.down.store(true, Ordering::SeqCst);
    let open = || {
        Mls::new(
            Some(path.clone()),
            Some(keys.clone() as Arc<dyn KeyStore>),
            Arc::new(|| {}),
        )
    };
    let a = open();
    keys.down.store(false, Ordering::SeqCst);
    a.set_enabled(true);
    assert_eq!(a.status(), Status::Unreadable);
    assert!(!path.exists());
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    drop(a);
    let a = open();
    assert_eq!(a.status(), Status::Unreadable);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
}

/// "Delete all local data" removes the lost state with everything else: the profile is new
/// afterwards, and its chats are not held up by a state that is gone for good.
#[test]
fn deleting_all_data_ends_the_block_of_a_lost_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    drop(mls(Some(path.clone()), Some(keys.clone())));
    std::fs::write(
        &path,
        b"WCMLS001damaged-damaged-damaged-damaged-damaged-dam",
    )
    .unwrap();
    let a = Mls::new(Some(path), Some(keys as Arc<dyn KeyStore>), Arc::new(|| {}));
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    a.destroy();
    assert_ne!(a.status(), Status::Unreadable);
    assert_eq!(a.plan(CONV), Plan::Plain);
}

/// A session in a conversation whose feature is off (by the person, or by the policy, where the
/// switch cannot be turned on again) refuses every send; ending it is the way out.
#[test]
fn a_session_that_is_switched_off_can_still_be_ended() {
    for rule in [Rule::Free, Rule::Forbidden] {
        let (a, b) = pair();
        if rule == Rule::Free {
            a.set_enabled(false);
        } else {
            a.set_rule(rule);
        }
        assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-off"));
        // Starting or accepting stays refused while it is off.
        assert_eq!(a.start("talk:a1|c2"), Err("error-mls-off"));
        let end = a.end(CONV).unwrap();
        assert_eq!(a.plan(CONV), Plan::Plain);
        b.row(CONV, &end, false);
        assert_ne!(b.plan(CONV), Plan::Plain);
    }
}

/// A state set aside keeps its copy when a later state is set aside too.
#[test]
fn a_second_state_set_aside_never_replaces_the_first_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let mut copies = Vec::new();
    for n in 0..2u8 {
        let bad = [b"WCMLS001".as_slice(), &[n; 64]].concat();
        std::fs::write(&path, &bad).unwrap();
        let a = mls(Some(path.clone()), Some(keys.clone()));
        assert_eq!(a.status(), Status::Unreadable);
        copies.push(bad);
    }
    let kept: Vec<Vec<u8>> = crate::core::profilecheck::asides_of(&path)
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    for c in &copies {
        assert!(kept.contains(c), "a copy is gone: {kept:?}");
    }
}

/// Both sides pressed "Start" at once (V2 in `docs/mls.md`): `a` and `b` each send an invitation
/// and read the other's. Returns (the side that answers the other's invitation, the side whose
/// invitation stands).
fn cross(a: Arc<Mls>, b: Arc<Mls>) -> (Arc<Mls>, Arc<Mls>) {
    let (ia, ib) = (a.start(CONV).unwrap(), b.start(CONV).unwrap());
    a.row(CONV, &ib, false);
    b.row(CONV, &ia, false);
    let phase = |m: &Mls| m.conv_json(CONV, true)["phase"].clone();
    match (phase(&a).as_str(), phase(&b).as_str()) {
        (Some("invited"), Some("inviting")) => (a, b),
        (Some("inviting"), Some("invited")) => (b, a),
        other => panic!("{other:?}"),
    }
}

/// Crossed invitations never accept by themselves, never send plain text on either side, and
/// keep that over a restart; only the person's acceptance starts the session.
#[test]
fn crossed_invitations_never_accept_by_themselves_or_open_plain_text() {
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeyStore::default());
    let (pa, pb) = (dir.path().join("a.bin"), dir.path().join("b.bin"));
    let (a, b) = (
        mls(Some(pa.clone()), Some(keys.clone())),
        mls(Some(pb.clone()), Some(Arc::new(MemoryKeyStore::default()))),
    );
    let (answers, stands) = cross(a.clone(), b.clone());
    // No automatic acceptance: no session on either side.
    assert_eq!(answers.active(CONV), None);
    assert_eq!(stands.active(CONV), None);
    // Nothing in plain text: the side that pressed "Start" and now answers is held up too.
    assert_eq!(stands.plan(CONV), Plan::Refuse("error-mls-waiting"));
    assert_eq!(answers.plan(CONV), Plan::Refuse("error-mls-crossed"));
    assert_eq!(answers.conv_json(CONV, true)["crossed"], true);
    // A restart keeps it.
    if Arc::ptr_eq(&answers, &a) {
        drop((a, answers));
        let again = Mls::new(Some(pa), Some(keys as Arc<dyn KeyStore>), Arc::new(|| {}));
        assert_eq!(again.plan(CONV), Plan::Refuse("error-mls-crossed"));
        // The person accepts: both sides are active.
        stands.row(CONV, &again.accept(CONV).unwrap(), false);
        assert_eq!(again.plan(CONV), Plan::Encrypt);
    } else {
        stands.row(CONV, &answers.accept(CONV).unwrap(), false);
        assert_eq!(answers.plan(CONV), Plan::Encrypt);
    }
    assert_eq!(stands.plan(CONV), Plan::Encrypt);
}

/// What can happen to the side that answers crossed invitations before it accepts: the person
/// declines, an end arrives (anyone can send one), the feature is switched off, the invitation of
/// a blocked key comes. None of it sends plain text; only ending it here does.
#[test]
fn a_crossed_invitation_falls_back_to_plain_text_only_by_the_person() {
    // Declined by the person: the own invitation still stands.
    let (answers, _) = cross(mls(None, None), mls(None, None));
    answers.decline(CONV).unwrap();
    assert_eq!(answers.conv_json(CONV, true)["phase"], "inviting");
    assert_eq!(answers.plan(CONV), Plan::Refuse("error-mls-waiting"));
    answers.end(CONV).unwrap();
    assert_eq!(answers.plan(CONV), Plan::Plain);
    // An end arrives: the chat stays closed, as for a session.
    let (answers, _) = cross(mls(None, None), mls(None, None));
    let forged = whinchat_mls::wire::encode(whinchat_mls::wire::Kind::End, b"");
    answers.row(CONV, &forged, false);
    assert_ne!(answers.plan(CONV), Plan::Plain);
    // Switched off: refused, and the bar offers the end.
    let (answers, _) = cross(mls(None, None), mls(None, None));
    answers.set_enabled(false);
    assert_eq!(answers.plan(CONV), Plan::Refuse("error-mls-off"));
    answers.end(CONV).unwrap();
    assert_eq!(answers.plan(CONV), Plan::Plain);
    // The invitation of a key blocked before crosses the own one: it is dropped, and the own
    // invitation still holds the chat.
    let (a, m) = pair();
    let end = a.set_level(CONV, "blocked").unwrap().unwrap();
    m.row(CONV, &end, false);
    let b = mls(None, None);
    let invite = b.start(CONV).unwrap();
    a.row(CONV, &invite, false);
    b.row(CONV, &a.accept(CONV).unwrap(), false);
    a.end(CONV).unwrap();
    let _ = a.start(CONV).unwrap();
    for _ in 0..32 {
        a.row(CONV, &m.start(CONV).unwrap(), false);
        assert_ne!(a.plan(CONV), Plan::Plain);
        assert_eq!(a.conv_json(CONV, true)["hasOffer"], false);
    }
}

/// A crossed invitation from another key (the service can make one with a smaller reference)
/// never changes the key silently: the conversation says the key changed, the verification is
/// gone, the old key stays in the history with its level, and nothing is sent until the person
/// decides.
#[test]
fn a_crossed_invitation_from_another_key_is_never_a_silent_key_change() {
    let (a, b) = pair();
    assert_eq!(a.set_level(CONV, "verified"), Ok(None));
    let first = a.identities().1[0].1["fingerprint"].clone();
    b.row(CONV, &a.end(CONV).unwrap(), false);
    let mut crossed = false;
    for _ in 0..64 {
        // A fresh own invitation each round: its reference against a fresh foreign one is a coin
        // toss, so all 64 rounds lose with 2^-64. One own reference for all rounds lost them all
        // in about 1 of 65 runs (a reference near zero is smaller than nearly every other).
        let _ = a.start(CONV).unwrap();
        let m = mls(None, None);
        a.row(CONV, &m.start(CONV).unwrap(), false);
        assert_ne!(a.plan(CONV), Plan::Plain);
        assert_eq!(a.active(CONV), None, "never accepted by itself");
        if a.conv_json(CONV, true)["phase"] == "invited" {
            crossed = true;
            break;
        }
        // Not crossed: the pin and its level stay.
        assert_eq!(a.conv_json(CONV, true)["level"], "verified");
        assert_eq!(a.identities().1[0].1["fingerprint"], first);
    }
    assert!(crossed);
    let json = a.conv_json(CONV, true);
    assert_eq!(json["keyChanged"], true);
    assert_eq!(json["verified"], false);
    assert_eq!(json["level"], "unknown");
    let id = &a.identities().1[0].1;
    assert_ne!(id["fingerprint"], first);
    assert_eq!(id["history"][0]["fingerprint"], first);
    assert_eq!(id["history"][0]["level"], "verified");
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-crossed"));
}

/// EN-18 for MLS: a profile that never used it is never held up, whatever the keyring does.
#[test]
fn a_profile_that_never_used_mls_is_never_held_up() {
    use std::sync::atomic::Ordering;
    for how in ["answers", "later", "never", "no-keyring"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mls-state.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        keys.down
            .store(matches!(how, "later" | "never"), Ordering::SeqCst);
        let keys = (how != "no-keyring").then_some(keys);
        for _ in 0..2 {
            let a = Mls::new(
                Some(path.clone()),
                keys.clone().map(|k| k as Arc<dyn KeyStore>),
                Arc::new(|| {}),
            );
            if how == "later" {
                keys.as_ref().unwrap().down.store(false, Ordering::SeqCst);
            }
            assert_ne!(a.status(), Status::Unreadable, "{how}");
            assert_eq!(a.plan(CONV), Plan::Plain, "{how}");
            assert_eq!(a.plan(CONV), Plan::Plain, "{how}");
            assert!(!path.exists(), "{how}");
        }
    }
}

/// EN-18 for MLS: in every lost state nothing is sent, and receiving goes on: a message of a
/// session that is no longer known shows as not readable, one of a session still in memory is
/// read.
#[test]
fn receiving_goes_on_while_a_lost_state_holds_sending_up() {
    use std::sync::atomic::Ordering;
    for how in ["damaged", "deleted", "keyring", "older"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mls-state.bin");
        let keys = Arc::new(MemoryKeyStore::default());
        let b = mls(None, None);
        let older = {
            let a = mls(Some(path.clone()), Some(keys.clone()));
            b.row(CONV, &a.start(CONV).unwrap(), false);
            a.row(CONV, &b.accept(CONV).unwrap(), false);
            let older = std::fs::read(&path).unwrap();
            a.row(CONV, &b.encrypt(CONV, "first").unwrap(), false);
            older
        };
        match how {
            "damaged" => std::fs::write(&path, b"WCMLS001damaged-damaged-damaged-damaged").unwrap(),
            "deleted" => std::fs::remove_file(&path).unwrap(),
            "keyring" => keys.down.store(true, Ordering::SeqCst),
            _ => std::fs::write(&path, &older).unwrap(),
        }
        let a = Mls::new(
            Some(path.clone()),
            Some(keys.clone() as Arc<dyn KeyStore>),
            Arc::new(|| {}),
        );
        assert_eq!(a.status(), Status::Unreadable, "{how}");
        assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"), "{how}");
        let m = b.encrypt(CONV, "second").unwrap();
        assert!(
            matches!(a.row(CONV, &m, false), Some(Body::Note(_))),
            "{how}"
        );
        assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"), "{how}");
    }
    // A session built in this run while the keyring did not answer, then the keyring tells of a
    // lost state: the session in memory still reads, and nothing is sent.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mls-state.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    drop(mls(Some(path.clone()), Some(keys.clone())));
    std::fs::remove_file(&path).unwrap();
    keys.down.store(true, Ordering::SeqCst);
    let a = mls(Some(path.clone()), Some(keys.clone()));
    let b = mls(None, None);
    b.row(CONV, &a.start(CONV).unwrap(), false);
    a.row(CONV, &b.accept(CONV).unwrap(), false);
    assert_eq!(a.plan(CONV), Plan::Encrypt);
    keys.down.store(false, Ordering::SeqCst);
    assert_eq!(a.plan(CONV), Plan::Refuse("error-mls-unreadable"));
    let m = b.encrypt(CONV, "still read").unwrap();
    assert_eq!(
        a.row(CONV, &m, false),
        Some(Body::Text("still read".into()))
    );
}
