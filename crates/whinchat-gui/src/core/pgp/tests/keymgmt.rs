//! Key management and trust levels through the module: every state transition of a contact's
//! key against the send path, the key change of a verified contact, own keys (make, renew,
//! revoke, back up, restore), the verification payload and the demo seeding. All keys are made
//! fresh; the files live in a temporary folder; nothing touches a real profile.

use super::*;
use whinchat_pgp::payload::KeyPayload;

const PASS: &str = "correct horse battery";

fn level_of(r: &Rig, fp: &str) -> String {
    let v: Value = serde_json::from_str(&r.pgp.view_json(&[])).unwrap();
    v["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["fingerprint"] == fp)
        .map_or_else(String::new, |c| c["trust"].as_str().unwrap().to_string())
}

fn contact_fps(r: &Rig) -> Vec<String> {
    let v: Value = serde_json::from_str(&r.pgp.view_json(&[])).unwrap();
    v["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["fingerprint"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn every_trust_level_against_the_send_path() {
    let d = duo();
    assert_eq!(level_of(&d.alice, &d.bob_fp), "unknown");
    // Unknown, seen and verified keys are used the same way: the level is the person's note.
    for level in ["seen", "verified", "unknown", "verified"] {
        d.alice.pgp.set_trust_level(&d.bob_fp, level);
        assert_eq!(level_of(&d.alice, &d.bob_fp), level);
        assert!(
            encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN).is_ok(),
            "{level}"
        );
    }
    // Blocked: nothing is encrypted to it, and nothing goes out in the clear instead.
    d.alice.pgp.set_trust_level(&d.bob_fp, "blocked");
    assert_eq!(level_of(&d.alice, &d.bob_fp), "blocked");
    assert_eq!(
        encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN),
        Err(SendError::Blocked)
    );
    assert_eq!(d.alice.pgp.plan("a|c"), Plan::Encrypt);
    assert_eq!(SendError::Blocked.key(), "error-pgp-blocked");
    // A level that does not exist changes nothing.
    d.alice.pgp.set_trust_level(&d.bob_fp, "trusted-a-lot");
    assert_eq!(level_of(&d.alice, &d.bob_fp), "blocked");
    // Unblocked, the key works again.
    d.alice.pgp.set_trust_level(&d.bob_fp, "seen");
    assert!(encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN).is_ok());
    // The old on/off switch only moves between verified and not verified.
    d.alice.pgp.set_trust(&d.bob_fp, true);
    assert_eq!(level_of(&d.alice, &d.bob_fp), "verified");
    d.alice.pgp.set_trust(&d.bob_fp, false);
    assert_eq!(level_of(&d.alice, &d.bob_fp), "unknown");
    d.alice.pgp.set_trust_level(&d.bob_fp, "blocked");
    d.alice.pgp.set_trust(&d.bob_fp, false);
    assert_eq!(level_of(&d.alice, &d.bob_fp), "blocked");
}

#[test]
fn the_key_change_of_a_verified_contact_stops_every_send_until_it_is_confirmed() {
    let d = duo();
    d.alice.pgp.set_trust_level(&d.bob_fp, "verified");
    let impostor = generate("bob@example.invalid", None);
    d.alice.pgp.import_bytes(
        &public_armor(&impostor),
        ImportKind::Public,
        Source::Keyserver,
    );
    assert_eq!(d.alice.notice_kind(), "key-change");
    // The warning is in the view, the level stays what it was.
    let v: Value = serde_json::from_str(&d.alice.pgp.view_json(&[])).unwrap();
    let bob = v["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["fingerprint"] == d.bob_fp.as_str())
        .unwrap();
    assert_eq!(bob["change_pending"], true);
    assert_eq!(bob["trust"], "verified");
    // No encrypted send, and the conversation is still one that encrypts: no plain text.
    for _ in 0..2 {
        assert_eq!(
            encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN),
            Err(SendError::KeyChange)
        );
        assert_eq!(d.alice.pgp.plan("a|c"), Plan::Encrypt);
    }
    // Reject: the old key and its level are back in use.
    let new_fp = v["pending"][0]["new"]["fingerprint"]
        .as_str()
        .unwrap()
        .to_string();
    d.alice.pgp.resolve(&new_fp, "reject");
    assert_eq!(level_of(&d.alice, &d.bob_fp), "verified");
    assert!(encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN).is_ok());
    // Keep both: the new key starts unknown, the old one stays verified, sends work again.
    d.alice.pgp.import_bytes(
        &public_armor(&impostor),
        ImportKind::Public,
        Source::Keyserver,
    );
    assert!(encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN).is_err());
    d.alice.pgp.resolve(&new_fp, "keep-both");
    assert_eq!(level_of(&d.alice, &new_fp), "unknown");
    assert_eq!(level_of(&d.alice, &d.bob_fp), "verified");
    assert!(encrypt(&d.alice, "a|c", &d.bob_fp, PLAIN).is_ok());
}

#[test]
fn replacing_a_verified_key_gives_the_new_key_no_trust_and_blocked_stays_blocked() {
    let d = duo();
    d.alice.pgp.set_trust_level(&d.bob_fp, "verified");
    let new = generate("bob@example.invalid", None);
    d.alice
        .pgp
        .import_bytes(&public_armor(&new), ImportKind::Public, Source::Wkd);
    let new_fp = whinchat_pgp::keys::info(&new, std::time::SystemTime::now()).fingerprint;
    d.alice.pgp.resolve(&new_fp, "replace");
    assert_eq!(contact_fps(&d.alice), vec![new_fp.clone()]);
    assert_eq!(level_of(&d.alice, &new_fp), "unknown");
    // The conversation that chose the old key follows the replacement.
    assert!(encrypt(&d.alice, "a|c", &new_fp, PLAIN).is_ok());
    // A blocked key whose address gets a new key: the new one is only pending, nothing is sent.
    d.alice.pgp.set_trust_level(&new_fp, "blocked");
    let third = generate("bob@example.invalid", None);
    d.alice
        .pgp
        .import_bytes(&public_armor(&third), ImportKind::Public, Source::Wkd);
    assert!(encrypt(&d.alice, "a|c", &new_fp, PLAIN).is_err());
    assert_eq!(level_of(&d.alice, &new_fp), "blocked");
}

#[test]
fn trust_levels_and_origins_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pgp-keys.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let bob = generate("bob@example.invalid", None);
    let fp = whinchat_pgp::keys::info(&bob, std::time::SystemTime::now()).fingerprint;
    {
        let r = rig_with(Some(path.clone()), Some(keys.clone()));
        r.pgp.set_enabled(true);
        r.pgp.import_text(
            &String::from_utf8(public_armor(&bob)).unwrap(),
            ImportKind::Public,
        );
        r.pgp.set_trust_level(&fp, "blocked");
    }
    let r = rig_with(Some(path), Some(keys));
    let v = r.view("");
    assert_eq!(v["contacts"][0]["trust"], "blocked");
    // Pasted text is a manual import.
    assert_eq!(v["contacts"][0]["source"], "manual");
}

#[test]
fn a_new_key_is_protected_and_the_first_one_signs() {
    let r = rig();
    r.pgp.set_enabled(true);
    r.pgp
        .generate_key("Demo Person <demo@example.invalid>", "short", 365);
    assert_eq!(r.notice_kind(), "weak-passphrase");
    r.pgp.generate_key("", PASS, 365);
    assert_eq!(r.notice_kind(), "malformed");
    r.pgp
        .generate_key("Demo Person <demo@example.invalid>", PASS, 365);
    assert_eq!(r.notice_kind(), "generated");
    let v = r.view("");
    assert_eq!(v["own"].as_array().unwrap().len(), 1);
    assert_eq!(v["own"][0]["locked"], true);
    assert_eq!(v["config"]["ownKey"], v["own"][0]["fingerprint"]);
    // Switched off, nothing is made.
    let off = rig();
    off.pgp
        .generate_key("Demo Person <demo@example.invalid>", PASS, 365);
    assert_eq!(off.notice_kind(), "disabled");
    assert!(off.view("")["own"].as_array().unwrap().is_empty());
}

#[test]
fn renewing_and_revoking_need_the_passphrase() {
    let r = rig();
    r.pgp.set_enabled(true);
    r.pgp
        .generate_key("Demo Person <demo@example.invalid>", PASS, 30);
    let fp = fingerprint_of(&r, "own");
    r.pgp.renew_key(&fp, "not the passphrase", 365);
    assert_eq!(r.notice_kind(), "wrong-passphrase");
    r.pgp.renew_key(&fp, PASS, 365);
    assert_eq!(r.notice_kind(), "renewed");
    r.pgp.revoke_key(&fp, "not the passphrase");
    assert_eq!(r.notice_kind(), "wrong-passphrase");
    assert_eq!(r.view("")["own"][0]["state"], "valid");
    r.pgp.revoke_key(&fp, PASS);
    assert_eq!(r.notice_kind(), "revoked-own");
    assert_eq!(r.view("")["own"][0]["state"], "revoked");
}

#[test]
fn the_backup_is_an_encrypted_file_and_never_holds_the_key_in_the_clear() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("key-backup.age");
    let r = rig();
    r.pgp.set_enabled(true);
    r.pgp
        .generate_key("Demo Person <demo@example.invalid>", PASS, 365);
    let fp = fingerprint_of(&r, "own");
    // A short backup passphrase and a missing path write nothing.
    r.pgp.backup_key(&fp, file.to_str().unwrap(), "short", PASS);
    r.wait(|| r.notice_kind() == "weak-passphrase");
    assert!(!file.exists());
    r.pgp.backup_key(&fp, "", "a long enough passphrase", PASS);
    assert_eq!(r.notice_kind(), "write-failed");
    r.pgp.backup_key(
        "0000",
        file.to_str().unwrap(),
        "a long enough passphrase",
        PASS,
    );
    assert_eq!(r.notice_kind(), "unknown-own-key");
    // The key's own passphrase is needed to lock the copy for other programs.
    r.pgp.backup_key(
        &fp,
        file.to_str().unwrap(),
        "a long enough passphrase",
        "not the key passphrase",
    );
    r.wait(|| r.notice_kind() == "wrong-passphrase");
    assert!(!file.exists());
    r.pgp.backup_key(
        &fp,
        file.to_str().unwrap(),
        "a long enough passphrase",
        PASS,
    );
    r.wait(|| r.notice_kind() == "backup-written");
    let bytes = std::fs::read(&file).unwrap();
    assert!(bytes.starts_with(b"age-encryption.org/v1"));
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("PRIVATE KEY") && !text.contains("example.invalid"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // Another profile restores it: a wrong passphrase first, then the right one.
    let other = rig();
    other.pgp.set_enabled(true);
    other
        .pgp
        .restore_key(file.to_str().unwrap(), "a wrong passphrase!!", false);
    other.wait(|| other.notice_kind() == "wrong-passphrase");
    assert!(other.view("")["own"].as_array().unwrap().is_empty());
    other
        .pgp
        .restore_key(file.to_str().unwrap(), "a long enough passphrase", false);
    other.wait(|| other.notice_kind() == "restored");
    assert_eq!(fingerprint_of(&other, "own"), fp);
    // It is still locked by its own passphrase after the restore.
    assert_eq!(other.view("")["own"][0]["locked"], true);
    // A normal backup asks nothing about memory; one that asks for more than 256 MiB is
    // opened only once that was allowed, more than 1 GiB never (all refused before the work).
    assert_eq!(Pgp::backup_cost(file.to_str().unwrap()), 0);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let factor = text
        .lines()
        .nth(1)
        .unwrap()
        .rsplit(' ')
        .next()
        .unwrap()
        .to_string();
    for (n, cost) in [(19, 512), (21, -1)] {
        let patched = dir.path().join(format!("heavy-{n}.age"));
        let mut b = bytes.clone();
        let at = text.find(&format!(" {factor}\n")).unwrap();
        b.splice(at + 1..at + 1 + factor.len(), n.to_string().bytes());
        std::fs::write(&patched, &b).unwrap();
        assert_eq!(Pgp::backup_cost(patched.to_str().unwrap()), cost);
        other
            .pgp
            .set_notice(super::super::keys::notice("none", "", 0));
        let started = std::time::Instant::now();
        other.pgp.restore_key(
            patched.to_str().unwrap(),
            "a long enough passphrase",
            n > 20,
        );
        other.wait(|| other.notice_kind() == "work-factor");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
    // Not a backup: refused.
    let plain = dir.path().join("plain.txt");
    std::fs::write(&plain, b"hello").unwrap();
    other
        .pgp
        .restore_key(plain.to_str().unwrap(), "a long enough passphrase", false);
    assert_eq!(other.notice_kind(), "malformed");
}

#[test]
fn a_key_in_the_agent_is_not_backed_up() {
    let dir = tempfile::tempdir().unwrap();
    let c = generate("agent@example.invalid", None);
    let r = rig();
    r.pgp.set_enabled(true);
    r.pgp
        .import_bytes(&public_armor(&c), ImportKind::Agent, Source::File);
    let fp = fingerprint_of(&r, "own");
    r.pgp.backup_key(
        &fp,
        dir.path().join("b.age").to_str().unwrap(),
        "a long enough passphrase",
        PASS,
    );
    assert_eq!(r.notice_kind(), "no-secret");
    assert!(!dir.path().join("b.age").exists());
}

#[test]
fn the_public_key_is_exported_without_secrets_and_a_revocation_certificate_is_applied() {
    let dir = tempfile::tempdir().unwrap();
    let d = duo();
    let text = d.alice.pgp.public_key_text(&d.bob_fp);
    assert!(text.contains("PUBLIC KEY BLOCK") && !text.contains("PRIVATE"));
    assert_eq!(d.alice.pgp.public_key_text("0000"), "");
    let out = dir.path().join("bob.asc");
    d.alice
        .pgp
        .export_public_file(&d.bob_fp, out.to_str().unwrap());
    assert_eq!(d.alice.notice_kind(), "exported");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), text);
    // Bob's revocation certificate (made by Bob's own key) arrives as a file.
    let bob = generate("bob2@example.invalid", None);
    let bob_fp = whinchat_pgp::keys::info(&bob, std::time::SystemTime::now()).fingerprint;
    d.alice
        .pgp
        .import_bytes(&public_armor(&bob), ImportKind::Public, Source::File);
    let file = dir.path().join("rev.rev");
    std::fs::write(&file, whinchat_pgp::testing::revocation_certificate(&bob)).unwrap();
    d.alice.pgp.apply_revocation_file(file.to_str().unwrap());
    assert_eq!(d.alice.notice_kind(), "revocation-applied");
    let v = d.alice.view("");
    let state = v["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["fingerprint"] == bob_fp.as_str())
        .unwrap()["state"]
        .clone();
    assert_eq!(state, "revoked");
    // A revoked key is refused by the send path with its own reason.
    assert_eq!(
        encrypt(&d.alice, "a|c", &bob_fp, PLAIN),
        Err(SendError::Revoked)
    );
    d.alice.pgp.apply_revocation(b"junk");
    assert_eq!(d.alice.notice_kind(), "malformed");
    d.alice.pgp.apply_revocation_file("/nonexistent/never");
    assert_eq!(d.alice.notice_kind(), "unreadable-file");
}

#[test]
fn the_verification_payload_is_compared_and_never_imports_or_marks_anything() {
    let d = duo();
    let uid = "Demo Bob <bob@example.invalid>";
    let qr: Value = serde_json::from_str(&d.alice.pgp.qr_json(&d.bob_fp)).unwrap();
    let payload = qr["payload"].as_str().unwrap().to_string();
    assert!(payload.starts_with("whinchat-key:1?fp="));
    assert!(qr["rows"].as_array().unwrap().len() >= 21);
    assert_eq!(d.alice.pgp.qr_json("nope"), "");
    let kind = |r: &Rig, text: &str| {
        r.pgp.check_payload(text);
        let v: Value = serde_json::from_str(&r.pgp.view_json(&[])).unwrap();
        (
            v["notice"]["kind"].as_str().unwrap().to_string(),
            v["notice"]["fingerprint"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        )
    };
    assert_eq!(
        kind(&d.alice, &payload),
        ("payload-match".into(), d.bob_fp.clone())
    );
    // Alice's own code, shown to her.
    let own: Value = serde_json::from_str(&d.alice.pgp.qr_json(&d.alice_fp)).unwrap();
    assert_eq!(
        kind(&d.alice, own["payload"].as_str().unwrap()).0,
        "payload-own"
    );
    // A stranger's code, and a code for Bob's address with another fingerprint.
    let unknown =
        KeyPayload::encode(&"AB".repeat(20), Some("Demo Eve <eve@example.invalid>")).unwrap();
    assert_eq!(kind(&d.alice, &unknown).0, "payload-unknown");
    let forged = KeyPayload::encode(&"CD".repeat(20), Some(uid)).unwrap();
    assert_eq!(kind(&d.alice, &forged).0, "payload-mismatch");
    // Hostile text.
    for bad in ["", "hello", "whinchat-key:9?fp=00", &"A".repeat(100_000)] {
        assert_eq!(kind(&d.alice, bad).0, "payload-invalid");
    }
    // Checking changed nothing: same keys, same levels.
    assert_eq!(contact_fps(&d.alice), vec![d.bob_fp.clone()]);
    assert_eq!(level_of(&d.alice, &d.bob_fp), "unknown");
    // A text file works the same way; a missing one is unreadable.
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("code.txt");
    std::fs::write(&f, format!("{payload}\n")).unwrap();
    d.alice.pgp.check_payload_file(f.to_str().unwrap());
    assert_eq!(d.alice.notice_kind(), "payload-match");
    d.alice.pgp.check_payload_file("/nonexistent/never");
    assert_eq!(d.alice.notice_kind(), "unreadable-file");
}

#[test]
fn the_demo_list_is_filled_only_in_a_demo_run_and_only_once() {
    let r = rig();
    r.pgp.seed_demo();
    assert!(
        r.view("")["own"].as_array().unwrap().is_empty(),
        "not a demo run"
    );
    r.pgp.allow_demo();
    r.pgp.seed_demo();
    let v = r.view("");
    assert_eq!(v["own"].as_array().unwrap().len(), 1);
    let levels: Vec<&str> = v["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["trust"].as_str().unwrap())
        .collect();
    for want in ["unknown", "seen", "verified", "blocked"] {
        assert!(levels.contains(&want), "{want}");
    }
    let sources: Vec<&str> = v["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["source"].as_str().unwrap())
        .collect();
    for want in ["file", "wkd", "keyserver", "received", "manual"] {
        assert!(sources.contains(&want), "{want}");
    }
    assert!(
        v["contacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["state"] == "expired")
    );
    assert_eq!(v["pending"].as_array().unwrap().len(), 1);
    // Once: a second call adds nothing.
    let n = v["contacts"].as_array().unwrap().len();
    r.pgp.seed_demo();
    assert_eq!(r.view("")["contacts"].as_array().unwrap().len(), n);
}
