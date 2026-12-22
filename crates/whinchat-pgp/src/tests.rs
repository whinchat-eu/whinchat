use std::io::Write;
use std::sync::atomic::Ordering;

use sequoia_openpgp::Cert;
use sequoia_openpgp::cert::prelude::*;
use sequoia_openpgp::crypto::{Password, mpi};
use sequoia_openpgp::packet::Key;
use sequoia_openpgp::packet::key::{PublicParts, UnspecifiedRole};
use sequoia_openpgp::serialize::stream::{
    Armorer, Compressor, Encryptor, LiteralWriter, Message, Signer,
};
use sequoia_openpgp::types::{CompressionAlgorithm, HashAlgorithm};
use zeroize::Zeroizing;

use crate::armor::{self, Armor};
use crate::engine::{self, Decrypted, Env, NoSecrets, Outcome, Secrets, Signature};
use crate::keyring::{Imported, Keyring, Resolution, Source, Trust};
use crate::keys::fp_hex;
use crate::testing::{FakeToken, generate, generate_p256, now, public_armor, secret_armor};
use crate::{Error, SecretKind};

struct Pw(&'static str);
impl Secrets for Pw {
    fn secret(&self, _: &str) -> Option<Zeroizing<String>> {
        Some(Zeroizing::new(self.0.to_string()))
    }
}

fn fp(c: &Cert) -> String {
    fp_hex(&c.fingerprint())
}

/// Alice has a software key in her list; Bob is her contact.
struct Pair {
    alice: Cert,
    bob: Cert,
    alice_ring: Keyring,
    bob_ring: Keyring,
}

fn pair() -> Pair {
    let alice = generate("alice@example.invalid", None);
    let bob = generate("bob@example.invalid", None);
    let mut alice_ring = Keyring::new();
    let mut bob_ring = Keyring::new();
    alice_ring
        .import_secret(&secret_armor(&alice), now())
        .unwrap();
    bob_ring.import_secret(&secret_armor(&bob), now()).unwrap();
    alice_ring
        .import_public(&public_armor(&bob), Source::File, now())
        .unwrap();
    bob_ring
        .import_public(&public_armor(&alice), Source::File, now())
        .unwrap();
    Pair {
        alice,
        bob,
        alice_ring,
        bob_ring,
    }
}

fn env<'a>(ring: &'a Keyring, secrets: &'a dyn Secrets) -> Env<'a> {
    Env {
        keyring: ring,
        secrets,
        token: None,
        now: now(),
    }
}

fn text_of(o: Outcome) -> Decrypted {
    match o {
        Outcome::Decrypted(d) => d,
        other => panic!("not decrypted: {other:?}"),
    }
}

fn block(text: &str) -> String {
    match &armor::find(text)[0].armor {
        Armor::Text(t) => t.clone(),
        Armor::TooLarge => panic!(),
    }
}

#[test]
fn round_trip_with_signature_through_the_detector() {
    let p = pair();
    let recipients = p
        .alice_ring
        .recipients(&[fp(&p.bob)], now())
        .unwrap()
        .into_iter()
        .chain([p.alice_ring.own_public(&fp(&p.alice), now()).unwrap()])
        .collect::<Vec<_>>();
    let armored = engine::encrypt(
        &env(&p.alice_ring, &NoSecrets),
        "hello Bob",
        &recipients,
        Some(&fp(&p.alice)),
    )
    .unwrap();
    assert!(armored.starts_with("-----BEGIN PGP MESSAGE-----"));
    // Sent as quoted text through a service, read back.
    let quoted: String = armored.lines().map(|l| format!("> {l}\r\n")).collect();
    let found = block(&format!("Bob wrote:\r\n{quoted}"));
    let d = text_of(engine::decrypt(&env(&p.bob_ring, &NoSecrets), &found));
    assert_eq!(d.text.as_str(), "hello Bob");
    assert_eq!(d.key, fp(&p.bob));
    match d.signature {
        Signature::Good {
            fingerprint,
            verified,
            ..
        } => {
            assert_eq!(fingerprint, fp(&p.alice));
            assert!(!verified);
        }
        other => panic!("{other:?}"),
    }
    // The sender can read it too (encrypted to self).
    assert!(matches!(
        engine::decrypt(&env(&p.alice_ring, &NoSecrets), &found),
        Outcome::Decrypted(_)
    ));
    // Verified trust shows.
    let mut ring = p.bob_ring;
    ring.set_trust(&fp(&p.alice), Trust::Verified);
    let d = text_of(engine::decrypt(&env(&ring, &NoSecrets), &found));
    assert!(matches!(
        d.signature,
        Signature::Good { verified: true, .. }
    ));
}

#[test]
fn unsigned_unknown_signer_and_wrong_recipient() {
    let p = pair();
    let carol = generate("carol@example.invalid", None);
    let mut carol_ring = Keyring::new();
    carol_ring
        .import_secret(&secret_armor(&carol), now())
        .unwrap();
    let to_bob = p.alice_ring.recipients(&[fp(&p.bob)], now()).unwrap();
    let plain = engine::encrypt(&env(&p.alice_ring, &NoSecrets), "x", &to_bob, None).unwrap();
    let d = text_of(engine::decrypt(&env(&p.bob_ring, &NoSecrets), &plain));
    assert_eq!(d.signature, Signature::None);
    // Not for Carol.
    assert_eq!(
        engine::decrypt(&env(&carol_ring, &NoSecrets), &plain),
        Outcome::NoKey
    );
    // Signed by a key Bob does not have.
    let signed = engine::encrypt(
        &env(&p.alice_ring, &NoSecrets),
        "x",
        &to_bob,
        Some(&fp(&p.alice)),
    )
    .unwrap();
    let mut bob_only = Keyring::new();
    bob_only
        .import_secret(&secret_armor(&p.bob), now())
        .unwrap();
    let d = text_of(engine::decrypt(&env(&bob_only, &NoSecrets), &signed));
    assert!(matches!(d.signature, Signature::UnknownKey { .. }));
}

#[test]
fn several_recipients_can_all_read() {
    let p = pair();
    let carol = generate("carol@example.invalid", None);
    let mut carol_ring = Keyring::new();
    carol_ring
        .import_secret(&secret_armor(&carol), now())
        .unwrap();
    let mut ring = p.alice_ring;
    ring.import_public(&public_armor(&carol), Source::File, now())
        .unwrap();
    let rec = ring.recipients(&[fp(&p.bob), fp(&carol)], now()).unwrap();
    let m = engine::encrypt(&env(&ring, &NoSecrets), "group", &rec, None).unwrap();
    for r in [&p.bob_ring, &carol_ring] {
        assert_eq!(
            text_of(engine::decrypt(&env(r, &NoSecrets), &m))
                .text
                .as_str(),
            "group"
        );
    }
}

#[test]
fn damaged_and_truncated_messages_are_invalid_never_plaintext() {
    let p = pair();
    let rec = p.alice_ring.recipients(&[fp(&p.bob)], now()).unwrap();
    let m = engine::encrypt(
        &env(&p.alice_ring, &NoSecrets),
        &"secret text ".repeat(50),
        &rec,
        None,
    )
    .unwrap();
    // Flip a byte in the middle of the body.
    let mut lines: Vec<String> = m.lines().map(String::from).collect();
    let mid = lines.len() / 2;
    let mut b = lines[mid].clone().into_bytes();
    b[10] = if b[10] == b'A' { b'B' } else { b'A' };
    lines[mid] = String::from_utf8(b).unwrap();
    let broken = lines.join("\n") + "\n";
    let found = armor::find(&broken);
    // A flipped byte may break the checksum line: either way it is not decrypted.
    for f in found {
        if let Armor::Text(t) = f.armor {
            assert_eq!(
                engine::decrypt(&env(&p.bob_ring, &NoSecrets), &t),
                Outcome::Invalid
            );
        }
    }
    // Truncated binary (cut inside the MDC), re-armored.
    let bin = {
        let mut r = sequoia_openpgp::armor::Reader::from_bytes(m.as_bytes(), None);
        let mut v = Vec::new();
        std::io::Read::read_to_end(&mut r, &mut v).unwrap();
        v
    };
    for cut in [1usize, 5, 12, 25] {
        let short = &bin[..bin.len() - cut];
        let mut out = Vec::new();
        {
            let mut w = sequoia_openpgp::armor::Writer::new(
                &mut out,
                sequoia_openpgp::armor::Kind::Message,
            )
            .unwrap();
            w.write_all(short).unwrap();
            w.finalize().unwrap();
        }
        let text = String::from_utf8(out).unwrap();
        let t = block(&text);
        assert_eq!(
            engine::decrypt(&env(&p.bob_ring, &NoSecrets), &t),
            Outcome::Invalid,
            "cut {cut}"
        );
    }
    // Garbage that is valid base64.
    let junk =
        block("-----BEGIN PGP MESSAGE-----\n\nAAAAAAAAAAAAAAAAAAAAAAAA\n-----END PGP MESSAGE-----");
    assert_eq!(
        engine::decrypt(&env(&p.bob_ring, &NoSecrets), &junk),
        Outcome::Invalid
    );
}

fn raw_message(recipient: &Cert, body: &[u8], compress: usize) -> String {
    let mut sink = Vec::new();
    let p = crate::policy::policy();
    {
        let message = Message::new(&mut sink);
        let message = Armorer::new(message).build().unwrap();
        let vc = recipient.with_policy(&p, now()).unwrap();
        let ka = vc.keys().for_transport_encryption().next().unwrap();
        let mut message = Encryptor::for_recipients(message, [ka]).build().unwrap();
        for _ in 0..compress {
            message = Compressor::new(message)
                .algo(CompressionAlgorithm::Zip)
                .build()
                .unwrap();
        }
        let mut message = LiteralWriter::new(message).build().unwrap();
        message.write_all(body).unwrap();
        message.finalize().unwrap();
    }
    block(&String::from_utf8(sink).unwrap())
}

#[test]
fn a_compression_bomb_stops_at_the_cap() {
    let p = pair();
    let bomb = raw_message(&p.bob, &vec![0u8; 8 * 1024 * 1024], 1);
    assert!(bomb.len() < 64 * 1024, "the bomb is small: {}", bomb.len());
    assert_eq!(
        engine::decrypt(&env(&p.bob_ring, &NoSecrets), &bomb),
        Outcome::TooLarge
    );
    // Nested compression layers do not get around it.
    let nested = raw_message(&p.bob, &vec![0u8; 4 * 1024 * 1024], 6);
    assert!(matches!(
        engine::decrypt(&env(&p.bob_ring, &NoSecrets), &nested),
        Outcome::TooLarge | Outcome::Invalid
    ));
    // A normal compressed message is fine.
    let ok = raw_message(&p.bob, b"compressed hello", 1);
    assert_eq!(
        text_of(engine::decrypt(&env(&p.bob_ring, &NoSecrets), &ok))
            .text
            .as_str(),
        "compressed hello"
    );
    // Binary content is not shown as text.
    let bin = raw_message(&p.bob, &[0xff, 0xfe, 0x00, 0x80], 0);
    assert_eq!(
        engine::decrypt(&env(&p.bob_ring, &NoSecrets), &bin),
        Outcome::NotText
    );
}

#[test]
fn the_plaintext_limit_holds_when_sending() {
    let p = pair();
    let rec = p.alice_ring.recipients(&[fp(&p.bob)], now()).unwrap();
    let big = "x".repeat(engine::MAX_PLAINTEXT + 1);
    assert_eq!(
        engine::encrypt(&env(&p.alice_ring, &NoSecrets), &big, &rec, None),
        Err(Error::TooLarge)
    );
    assert_eq!(
        engine::encrypt(&env(&p.alice_ring, &NoSecrets), "x", &[], None),
        Err(Error::NoRecipients)
    );
}

#[test]
fn a_passphrase_protected_key_asks_and_checks() {
    let alice = generate("alice@example.invalid", None);
    let bob = generate("bob@example.invalid", Some("correct horse"));
    let mut a = Keyring::new();
    a.import_public(&public_armor(&bob), Source::File, now())
        .unwrap();
    let mut b = Keyring::new();
    b.import_secret(&secret_armor(&bob), now()).unwrap();
    assert!(b.own_keys(now())[0].locked);
    let m = engine::encrypt(
        &env(&a, &NoSecrets),
        "hi",
        &a.recipients(&[fp(&bob)], now()).unwrap(),
        None,
    )
    .unwrap();
    match engine::decrypt(&env(&b, &NoSecrets), &m) {
        Outcome::NeedSecret {
            fingerprint,
            kind,
            wrong,
        } => {
            assert_eq!(
                (fingerprint, kind, wrong),
                (fp(&bob), SecretKind::Passphrase, false)
            );
        }
        o => panic!("{o:?}"),
    }
    assert!(matches!(
        engine::decrypt(&env(&b, &Pw("wrong")), &m),
        Outcome::NeedSecret { wrong: true, .. }
    ));
    assert_eq!(
        text_of(engine::decrypt(&env(&b, &Pw("correct horse")), &m))
            .text
            .as_str(),
        "hi"
    );
    // Signing with a locked key needs its passphrase too.
    let mut c = Keyring::new();
    c.import_secret(&secret_armor(&bob), now()).unwrap();
    c.import_public(&public_armor(&alice), Source::File, now())
        .unwrap();
    let rec = c.recipients(&[fp(&alice)], now()).unwrap();
    assert!(matches!(
        engine::encrypt(&env(&c, &NoSecrets), "x", &rec, Some(&fp(&bob))),
        Err(Error::NeedSecret(_, SecretKind::Passphrase))
    ));
    assert!(engine::encrypt(&env(&c, &Pw("correct horse")), "x", &rec, Some(&fp(&bob))).is_ok());
}

#[test]
fn the_token_path_with_a_fake_token_and_a_pin() {
    let alice = generate("alice@example.invalid", None);
    let token_cert = generate("tok@example.invalid", None);
    // The own key lives in the token: only the public key is in the list.
    let mut ring = Keyring::new();
    ring.import_agent_key(&public_armor(&token_cert), now())
        .unwrap();
    assert!(!ring.own_keys(now())[0].locked);
    let own = ring.own_public(&fp(&token_cert), now()).unwrap();
    let mut sender = Keyring::new();
    sender.import_secret(&secret_armor(&alice), now()).unwrap();
    let m = engine::encrypt(
        &env(&sender, &NoSecrets),
        "to the card",
        &[own],
        Some(&fp(&alice)),
    )
    .unwrap();
    ring.import_public(&public_armor(&alice), Source::File, now())
        .unwrap();
    let token = FakeToken {
        cert: token_cert.clone(),
        pin: "123456",
        calls: Default::default(),
    };
    let e = |s: &'static dyn Secrets| Env {
        keyring: &ring,
        secrets: s,
        token: Some(&token),
        now: now(),
    };
    static NONE: NoSecrets = NoSecrets;
    // Without a token offered, a message for the token key waits for an explicit request.
    let no_token = Env {
        keyring: &ring,
        secrets: &NONE,
        token: None,
        now: now(),
    };
    assert_eq!(
        engine::decrypt(&no_token, &m),
        Outcome::NeedToken {
            fingerprint: fp(&token_cert)
        }
    );
    assert_eq!(token.calls.load(Ordering::SeqCst), 0);
    match engine::decrypt(&e(&NONE), &m) {
        Outcome::NeedSecret {
            kind: SecretKind::Pin,
            wrong: false,
            ..
        } => {}
        o => panic!("{o:?}"),
    }
    static BAD: Pw = Pw("000000");
    assert!(matches!(
        engine::decrypt(&e(&BAD), &m),
        Outcome::NeedSecret {
            kind: SecretKind::Pin,
            wrong: true,
            ..
        }
    ));
    static GOOD: Pw = Pw("123456");
    let d = text_of(engine::decrypt(&e(&GOOD), &m));
    assert_eq!(d.text.as_str(), "to the card");
    assert!(matches!(d.signature, Signature::Good { .. }));
    assert!(token.calls.load(Ordering::SeqCst) >= 3);
    // Signing on the token.
    let mut alice_ring = Keyring::new();
    alice_ring
        .import_public(&public_armor(&token_cert), Source::File, now())
        .unwrap();
    let rec = alice_ring.recipients(&[fp(&token_cert)], now()).unwrap();
    let mut tok_ring = Keyring::new();
    tok_ring
        .import_agent_key(&public_armor(&token_cert), now())
        .unwrap();
    let env2 = Env {
        keyring: &tok_ring,
        secrets: &GOOD,
        token: Some(&token),
        now: now(),
    };
    let signed = engine::encrypt(&env2, "from the card", &rec, Some(&fp(&token_cert))).unwrap();
    // Without a token the agent key cannot sign.
    let env3 = Env {
        keyring: &tok_ring,
        secrets: &GOOD,
        token: None,
        now: now(),
    };
    assert!(matches!(
        engine::encrypt(&env3, "x", &rec, Some(&fp(&token_cert))),
        Err(Error::Token(_))
    ));
    let mut reader = Keyring::new();
    reader
        .import_secret(&secret_armor(&token_cert), now())
        .unwrap();
    let d = text_of(engine::decrypt(&env(&reader, &NoSecrets), &signed));
    assert_eq!(d.text.as_str(), "from the card");
    // The reader has the public key from its own list: signature is good.
    assert!(matches!(d.signature, Signature::Good { .. }));
}

/// A signer that damages the digest, so the signature does not match.
struct Corrupt(sequoia_openpgp::crypto::KeyPair);
impl sequoia_openpgp::crypto::Signer for Corrupt {
    fn public(&self) -> &Key<PublicParts, UnspecifiedRole> {
        self.0.public()
    }
    fn sign(&mut self, h: HashAlgorithm, d: &[u8]) -> sequoia_openpgp::Result<mpi::Signature> {
        let mut d = d.to_vec();
        d[0] ^= 1;
        self.0.sign(h, &d)
    }
}

fn signed_with(
    signer: impl sequoia_openpgp::crypto::Signer + Send + Sync + 'static,
    to: &Cert,
    time: Option<std::time::SystemTime>,
) -> String {
    let mut sink = Vec::new();
    let p = crate::policy::policy();
    {
        let message = Message::new(&mut sink);
        let message = Armorer::new(message).build().unwrap();
        let vc = to.with_policy(&p, now()).unwrap();
        let ka = vc.keys().for_transport_encryption().next().unwrap();
        let message = Encryptor::for_recipients(message, [ka]).build().unwrap();
        let mut s = Signer::new(message, signer).unwrap();
        if let Some(t) = time {
            s = s.creation_time(t);
        }
        let message = s.build().unwrap();
        let mut message = LiteralWriter::new(message).build().unwrap();
        message.write_all(b"signed text").unwrap();
        message.finalize().unwrap();
    }
    block(&String::from_utf8(sink).unwrap())
}

fn keypair(c: &Cert) -> sequoia_openpgp::crypto::KeyPair {
    c.keys()
        .secret()
        .with_policy(&crate::policy::policy(), now())
        .for_signing()
        .next()
        .unwrap()
        .key()
        .clone()
        .into_keypair()
        .unwrap()
}

#[test]
fn signature_states_bad_expired_revoked() {
    let p = pair();
    // Bad.
    let bad = signed_with(Corrupt(keypair(&p.alice)), &p.bob, None);
    let d = text_of(engine::decrypt(&env(&p.bob_ring, &NoSecrets), &bad));
    assert_eq!(d.signature, Signature::Bad);
    // Expired: the signature is made after the signer's key expired.
    let past = now() - std::time::Duration::from_hours(960);
    let (short, _) = CertBuilder::general_purpose(["Short <short@example.invalid>"])
        .set_creation_time(past)
        .set_validity_period(std::time::Duration::from_hours(240))
        .generate()
        .unwrap();
    let late = signed_with(
        keypair(&short),
        &p.bob,
        Some(past + std::time::Duration::from_hours(480)),
    );
    let mut ring = p.bob_ring;
    ring.import_public(&public_armor(&short), Source::File, now())
        .unwrap();
    let d = text_of(engine::decrypt(&env(&ring, &NoSecrets), &late));
    assert!(
        matches!(d.signature, Signature::Expired { .. } | Signature::Bad),
        "{:?}",
        d.signature
    );
    // Revoked: Alice's revocation arrives after a good message.
    let good = signed_with(keypair(&p.alice), &p.bob, None);
    assert!(matches!(
        text_of(engine::decrypt(&env(&ring, &NoSecrets), &good)).signature,
        Signature::Good { .. }
    ));
    let rev = p
        .alice
        .revoke(
            &mut p
                .alice
                .primary_key()
                .key()
                .clone()
                .parts_into_secret()
                .unwrap()
                .into_keypair()
                .unwrap(),
            sequoia_openpgp::types::ReasonForRevocation::KeyCompromised,
            b"test",
        )
        .unwrap();
    let revoked_cert = p
        .alice
        .clone()
        .insert_packets(Some(sequoia_openpgp::Packet::from(rev)))
        .unwrap()
        .0;
    let out = ring
        .import_public(&public_armor(&revoked_cert), Source::File, now())
        .unwrap();
    assert!(matches!(out[0], Imported::Updated(_)), "{out:?}");
    let d = text_of(engine::decrypt(&env(&ring, &NoSecrets), &good));
    assert!(
        matches!(d.signature, Signature::Revoked { .. }),
        "{:?}",
        d.signature
    );
    // And the revoked key refuses new encryption.
    assert!(matches!(
        ring.recipients(&[fp(&p.alice)], now()),
        Err(Error::Revoked(_))
    ));
}

/// A sender whose clock is a little ahead (or a signature made a moment after the reader took its
/// time) is not a forgery; one from hours in the future still is.
#[test]
fn a_signature_from_a_clock_a_little_ahead_is_good_and_one_far_ahead_is_bad() {
    let p = pair();
    let ahead = signed_with(
        keypair(&p.alice),
        &p.bob,
        Some(now() + std::time::Duration::from_secs(60)),
    );
    let d = text_of(engine::decrypt(&env(&p.bob_ring, &NoSecrets), &ahead));
    assert!(
        matches!(d.signature, Signature::Good { .. }),
        "{:?}",
        d.signature
    );
    let far = signed_with(
        keypair(&p.alice),
        &p.bob,
        Some(now() + std::time::Duration::from_hours(2)),
    );
    let d = text_of(engine::decrypt(&env(&p.bob_ring, &NoSecrets), &far));
    assert_eq!(d.signature, Signature::Bad);
}

#[test]
fn a_known_key_that_gains_a_pinned_address_is_a_key_change() {
    use sequoia_openpgp::cert::prelude::*;
    let mut ring = Keyring::new();
    let bob = generate("bob@example.invalid", None);
    // One key with two addresses; the contact is stored with the first only.
    let (full, _) = CertBuilder::general_purpose([
        "Mallory <mallory@example.invalid>",
        "Bob <bob@example.invalid>",
    ])
    .generate()
    .unwrap();
    let thin = full
        .clone()
        .retain_userids(|u| u.userid().email().ok().flatten() == Some("mallory@example.invalid"));
    ring.import_public(&public_armor(&bob), Source::File, now())
        .unwrap();
    ring.import_public(&public_armor(&thin), Source::File, now())
        .unwrap();
    ring.set_trust(&fp(&thin), Trust::Verified);
    // An update that adds bob's address is no silent update: it waits, nothing is stored.
    let r = ring
        .import_public(&public_armor(&full), Source::Keyserver, now())
        .unwrap();
    assert_eq!(
        r,
        vec![Imported::KeyChange {
            email: "bob@example.invalid".into(),
            old: vec![fp(&bob)],
            new: fp(&full)
        }]
    );
    assert!(
        !ring
            .contact(&fp(&thin))
            .unwrap()
            .userids()
            .any(|u| u.userid().email().ok().flatten() == Some("bob@example.invalid"))
    );
    assert!(
        matches!(ring.recipients(&[fp(&bob)], now()), Err(Error::KeyChangePending(e)) if e == "bob@example.invalid")
    );
    // Again: still one waiting change.
    ring.import_public(&public_armor(&full), Source::Keyserver, now())
        .unwrap();
    assert_eq!(ring.pending(now()).len(), 1);
    // Reject leaves the key as it was and encryption to bob works again.
    let mut rejected = Keyring::from_bytes(&ring.to_bytes().unwrap()).unwrap();
    rejected
        .resolve(&fp(&full), Resolution::Reject, now())
        .unwrap();
    assert!(rejected.recipients(&[fp(&bob)], now()).is_ok());
    assert_eq!(rejected.contacts(now()).len(), 2);
    // Keep both: the same key is updated (no second entry), keeps its level, and both are usable.
    ring.resolve(&fp(&full), Resolution::KeepBoth, now())
        .unwrap();
    assert_eq!(ring.contacts(now()).len(), 2);
    assert_eq!(ring.trust_of(&fp(&full)), Some(Trust::Verified));
    assert!(ring.recipients(&[fp(&bob), fp(&full)], now()).is_ok());
}

#[test]
fn key_change_for_a_known_address_waits_and_blocks_encryption() {
    let mut ring = Keyring::new();
    let old = generate("dana@example.invalid", None);
    let new = generate("dana@example.invalid", None);
    assert_eq!(
        ring.import_public(&public_armor(&old), Source::File, now())
            .unwrap(),
        vec![Imported::Added(fp(&old))]
    );
    // Same key again: unchanged.
    assert_eq!(
        ring.import_public(&public_armor(&old), Source::File, now())
            .unwrap(),
        vec![Imported::Unchanged(fp(&old))]
    );
    ring.set_trust(&fp(&old), Trust::Verified);
    let r = ring
        .import_public(&public_armor(&new), Source::Wkd, now())
        .unwrap();
    assert_eq!(
        r,
        vec![Imported::KeyChange {
            email: "dana@example.invalid".into(),
            old: vec![fp(&old)],
            new: fp(&new)
        }]
    );
    // The new key is not a contact, and encrypting to the old one is blocked until decided.
    assert!(ring.contact(&fp(&new)).is_none());
    assert!(
        matches!(ring.recipients(&[fp(&old)], now()), Err(Error::KeyChangePending(e)) if e == "dana@example.invalid")
    );
    let pv = ring.pending(now());
    assert_eq!(
        (pv.len(), pv[0].old.len(), pv[0].new.fingerprint.as_str()),
        (1, 1, fp(&new).as_str())
    );
    assert!(ring.contacts(now())[0].change_pending);
    // The same key again does not queue a second change.
    ring.import_public(&public_armor(&new), Source::Wkd, now())
        .unwrap();
    assert_eq!(ring.pending(now()).len(), 1);
    // Survives a save and load.
    let bytes = ring.to_bytes().unwrap();
    let mut ring = Keyring::from_bytes(&bytes).unwrap();
    assert_eq!(ring.pending(now()).len(), 1);
    // Reject: old stays, encryption works again.
    let mut keep = Keyring::from_bytes(&ring.to_bytes().unwrap()).unwrap();
    keep.resolve(&fp(&new), Resolution::Reject, now()).unwrap();
    assert!(keep.recipients(&[fp(&old)], now()).is_ok());
    assert!(keep.contact(&fp(&new)).is_none());
    // Replace: the new key is used, unverified; the old one is gone.
    let gone = ring.resolve(&fp(&new), Resolution::Replace, now()).unwrap();
    assert_eq!(gone, vec![fp(&old)]);
    assert!(ring.contact(&fp(&old)).is_none());
    assert_eq!(ring.trust_of(&fp(&new)), Some(Trust::Unknown));
    assert!(ring.recipients(&[fp(&new)], now()).is_ok());
    assert!(ring.pending(now()).is_empty());
}

#[test]
fn expired_and_unusable_recipients_are_refused_with_the_reason() {
    let past = now() - std::time::Duration::from_hours(960);
    let (short, _) = CertBuilder::general_purpose(["Old <old@example.invalid>"])
        .set_creation_time(past)
        .set_validity_period(std::time::Duration::from_hours(240))
        .generate()
        .unwrap();
    let mut ring = Keyring::new();
    ring.import_public(&public_armor(&short), Source::File, now())
        .unwrap();
    assert!(matches!(
        ring.recipients(&[fp(&short)], now()),
        Err(Error::Expired(_))
    ));
    assert!(matches!(
        ring.recipients(&["AB".repeat(20)], now()),
        Err(Error::UnknownRecipient(_))
    ));
    assert_eq!(
        ring.contacts(now())[0].key.state,
        crate::keys::KeyState::Expired
    );
    // The sender-side engine refuses too, not only the list.
    assert!(matches!(
        engine::encrypt(&env(&ring, &NoSecrets), "x", &[short], None),
        Err(Error::Expired(_))
    ));
}

#[test]
fn secret_key_import_rules() {
    let mut ring = Keyring::new();
    let p256 = generate_p256("nist@example.invalid");
    assert_eq!(
        ring.import_secret(&secret_armor(&p256), now()),
        Err(Error::UnsupportedSecret)
    );
    let ok = generate("eve@example.invalid", None);
    assert_eq!(
        ring.import_secret(&public_armor(&ok), now()),
        Err(Error::NoSecret)
    );
    assert!(ring.import_secret(&secret_armor(&ok), now()).is_ok());
    // A secret key given as a contact import drops its secret part.
    let other = generate("fay@example.invalid", None);
    ring.import_public(&secret_armor(&other), Source::File, now())
        .unwrap();
    assert!(!ring.contacts(now())[0].key.has_secret);
    // The list never writes a NIST key's secret into its bytes, and wipes on request.
    assert_eq!(ring.drop_secret_keys(), 1);
    assert!(ring.own_keys(now()).is_empty());
    // Encrypting to a NIST-curve recipient is refused (public ops only on the safe set).
    let mut r2 = Keyring::new();
    r2.import_public(&public_armor(&p256), Source::File, now())
        .unwrap();
    assert!(r2.recipients(&[fp(&p256)], now()).is_err());
}

#[test]
fn hostile_stored_lists_are_refused() {
    assert!(Keyring::from_bytes(b"").is_err());
    assert!(Keyring::from_bytes(b"{\"v\":2}").is_err());
    assert!(
        Keyring::from_bytes(b"{\"v\":1,\"contacts\":[{\"cert\":1}],\"own\":[],\"pending\":[]}")
            .is_err()
    );
    // A contact entry with junk armor is skipped, not trusted.
    let k = Keyring::from_bytes(
        b"{\"v\":1,\"contacts\":[{\"cert\":\"junk\"}],\"own\":[],\"pending\":[]}",
    )
    .unwrap();
    assert!(k.contacts(now()).is_empty());
    let _ = (Password::from("x"), Compressor::new);
}
