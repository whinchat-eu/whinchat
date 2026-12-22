//! Key management on the key list: export, generate, renew, revoke, backup text.
//! A child of `keyring` so it can reach the private records; no files, no clock.
//!
//! Secret key material never leaves as plain text from here except through
//! [`Keyring::export_secret`], which returns it still protected by the key's own
//! passphrase (when it has one) in a buffer that is wiped on drop; the caller puts it
//! into an encrypted container before it touches a disk.

use std::time::{Duration, SystemTime};

use sequoia_openpgp::cert::prelude::*;
use sequoia_openpgp::crypto::{Password, S2K};
use sequoia_openpgp::packet::Key;
use sequoia_openpgp::packet::key::{KeyRole, SecretParts};
use sequoia_openpgp::packet::{Packet, Signature};
use sequoia_openpgp::parse::Parse;
use sequoia_openpgp::types::{AEADAlgorithm, SymmetricAlgorithm};
use sequoia_openpgp::types::{ReasonForRevocation, SignatureType};
use sequoia_openpgp::{Cert, PacketPile};
use zeroize::Zeroizing;

use super::{Keyring, Own, OwnKind, armor_public, armor_secret, own_fp, read_cert};
use crate::keys::{self, fp_hex, ms};
use crate::policy::policy;
use crate::{Error, SecretKind};

/// The shortest passphrase for a new key (characters, not bytes).
pub const MIN_PASSPHRASE_CHARS: usize = 12;
/// The longest validity of a new or renewed key, in days (ten years).
pub const MAX_VALIDITY_DAYS: u32 = 3650;
/// The largest revocation certificate read.
pub const MAX_REVOCATION_BYTES: usize = 64 * 1024;

fn check_passphrase(p: &str) -> Result<(), Error> {
    if p.len() > 1024 || p.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(Error::WeakPassphrase);
    }
    Ok(())
}

fn expiry(now: SystemTime, days: u32) -> Result<Option<SystemTime>, Error> {
    match days {
        0 => Ok(None),
        d if d <= MAX_VALIDITY_DAYS => Ok(Some(now + Duration::from_secs(u64::from(d) * 86_400))),
        _ => Err(Error::Malformed),
    }
}

/// The signer of the primary key, unlocked with `passphrase`.
fn primary_signer(
    cert: &Cert,
    fp: &str,
    passphrase: &str,
) -> Result<sequoia_openpgp::crypto::KeyPair, Error> {
    let key = cert
        .primary_key()
        .key()
        .clone()
        .parts_into_secret()
        .map_err(|_| Error::NoSecret)?;
    let key = if key.secret().is_encrypted() {
        crate::policy::decrypt_secret(key, passphrase)
            .map_err(|_| Error::NeedSecret(fp.into(), SecretKind::Passphrase))?
    } else {
        key
    };
    key.into_keypair().map_err(|_| Error::Failed)
}

impl Keyring {
    fn own_index(&self, fp: &str) -> Option<usize> {
        self.own.iter().position(|o| own_fp(o) == fp)
    }

    /// The public key of a contact or an own key, armored, for sharing.
    pub fn export_public(&self, fp: &str) -> Result<String, Error> {
        let cert = self
            .contact(fp)
            .or_else(|| self.own_cert(fp).map(|(_, c)| c))
            .ok_or_else(|| Error::UnknownRecipient(fp.into()))?;
        armor_public(&cert).map(|z| z.to_string())
    }

    /// The secret key of a software key, armored, for the backup container (which is meant
    /// to be read by other programs too). A part stored with Argon2/OCB is unlocked with
    /// `passphrase` and locked again, with the same passphrase, the way GnuPG 2.4 reads it
    /// ([`for_export`]); the stored key does not change. A part in another protection (or
    /// none) is exported as it is, so `passphrase` is only needed for the first kind.
    pub fn export_secret(&self, fp: &str, passphrase: &str) -> Result<Zeroizing<String>, Error> {
        Self::for_export(&self.stored_secret(fp)?, fp, passphrase)
    }

    /// The secret key of a software key as stored (armored, still locked); fast, no key work.
    /// Give it to [`Keyring::for_export`] (slow: it unlocks and locks again) off the lock.
    pub fn stored_secret(&self, fp: &str) -> Result<Zeroizing<String>, Error> {
        match self.own_cert(fp) {
            Some((OwnKind::Software, cert)) if cert.is_tsk() => armor_secret(&cert),
            Some(_) => Err(Error::NoSecret),
            None => Err(Error::UnknownOwnKey(fp.into())),
        }
    }

    /// The export form of a [`Keyring::stored_secret`] text (see [`Keyring::export_secret`]).
    pub fn for_export(
        stored: &str,
        fp: &str,
        passphrase: &str,
    ) -> Result<Zeroizing<String>, Error> {
        let cert = read_cert(stored).ok_or(Error::Malformed)?;
        armor_secret(&for_export(cert, fp, passphrase)?)
    }

    /// Makes a new Curve25519 key for `user_id` (`Name <address>`), protected by
    /// `passphrase`, valid for `days` days (0: no expiry). Returns its fingerprint.
    pub fn generate_own(
        &mut self,
        user_id: &str,
        passphrase: &str,
        days: u32,
        now: SystemTime,
    ) -> Result<String, Error> {
        let user_id = user_id.trim();
        if user_id.is_empty()
            || user_id.chars().count() > 256
            || user_id.chars().any(char::is_control)
        {
            return Err(Error::Malformed);
        }
        check_passphrase(passphrase)?;
        let until = expiry(now, days)?;
        if self.own.len() >= super::MAX_OWN {
            return Err(Error::TooMany);
        }
        // No validity on the builder (its default is three years, also on the subkeys); the
        // expiry is set on the primary key below, where renewing sets it too. No password on
        // the builder either (it would use the iterated S2K): `protect` locks the keys after.
        // The key is dated a second back, so the expiry signature below (dated `now`) is strictly
        // newer than the builder's: with equal times the one that wins is a matter of chance.
        let (cert, _) = CertBuilder::general_purpose([user_id])
            .set_creation_time(now.checked_sub(Duration::from_secs(1)).unwrap_or(now))
            .set_validity_period(None)
            .generate()
            .map_err(|_| Error::Failed)?;
        let fp = fp_hex(&cert.fingerprint());
        // An expiry on the primary key ends the subkeys with it, so renewing needs one signature.
        let cert = match until {
            Some(t) => set_expiry(cert, &fp, passphrase, Some(t), now)?,
            None => cert,
        };
        let cert = protect(cert, passphrase)?;
        self.own.push(Own {
            cert: armor_secret(&cert)?,
            kind: OwnKind::Software,
            added_ms: ms(now),
        });
        Ok(fp)
    }

    /// Sets a new expiry (`days` from now; 0: none) on a software key.
    pub fn renew_own(
        &mut self,
        fp: &str,
        passphrase: &str,
        days: u32,
        now: SystemTime,
    ) -> Result<(), Error> {
        let until = expiry(now, days)?;
        let i = self
            .own_index(fp)
            .ok_or_else(|| Error::UnknownOwnKey(fp.into()))?;
        if self.own[i].kind != OwnKind::Software {
            return Err(Error::NoSecret);
        }
        let cert = read_cert(&self.own[i].cert).ok_or(Error::Malformed)?;
        let cert = set_expiry(cert, fp, passphrase, until, now)?;
        self.own[i].cert = armor_secret(&cert)?;
        Ok(())
    }

    /// Revokes a software key with its own secret (no reason text).
    pub fn revoke_own(&mut self, fp: &str, passphrase: &str, now: SystemTime) -> Result<(), Error> {
        let i = self
            .own_index(fp)
            .ok_or_else(|| Error::UnknownOwnKey(fp.into()))?;
        if self.own[i].kind != OwnKind::Software {
            return Err(Error::NoSecret);
        }
        let cert = read_cert(&self.own[i].cert).ok_or(Error::Malformed)?;
        let mut signer = primary_signer(&cert, fp, passphrase)?;
        let sig = CertRevocationBuilder::new()
            .set_reason_for_revocation(ReasonForRevocation::Unspecified, b"")
            .and_then(|b| b.set_signature_creation_time(now))
            .and_then(|b| b.build(&mut signer, &cert, None))
            .map_err(|_| Error::Failed)?;
        let (cert, _) = cert
            .insert_packets(Packet::from(sig))
            .map_err(|_| Error::Failed)?;
        if keys::state_of(&cert, now) != keys::KeyState::Revoked {
            return Err(Error::Failed);
        }
        self.own[i].cert = armor_secret(&cert)?;
        Ok(())
    }

    /// Applies a revocation certificate (armored or binary) to the key it belongs
    /// to, a contact's or an own one. Returns the fingerprint of the key that is
    /// now revoked; a certificate that revokes none of the keys is an error.
    pub fn apply_revocation(&mut self, data: &[u8], now: SystemTime) -> Result<String, Error> {
        if data.is_empty() {
            return Err(Error::Empty);
        }
        if data.len() > MAX_REVOCATION_BYTES {
            return Err(Error::TooLarge);
        }
        let pile = PacketPile::from_bytes(data).map_err(|_| Error::Malformed)?;
        let sigs: Vec<Signature> = pile
            .into_children()
            .filter_map(|p| match p {
                Packet::Signature(s) if s.typ() == SignatureType::KeyRevocation => Some(s),
                _ => None,
            })
            .take(8)
            .collect();
        if sigs.is_empty() {
            return Err(Error::Malformed);
        }
        for sig in &sigs {
            for i in 0..self.contacts.len() {
                let Some(cert) = read_cert(&self.contacts[i].cert) else {
                    continue;
                };
                if let Some(done) = revoked_by(&cert, sig, now) {
                    let fp = fp_hex(&done.fingerprint());
                    self.contacts[i].cert = armor_public(&done)?;
                    return Ok(fp);
                }
            }
            for i in 0..self.own.len() {
                let Some(cert) = read_cert(&self.own[i].cert) else {
                    continue;
                };
                if let Some(done) = revoked_by(&cert, sig, now) {
                    let fp = fp_hex(&done.fingerprint());
                    self.own[i].cert = if self.own[i].kind == OwnKind::Software {
                        armor_secret(&done)?
                    } else {
                        armor_public(&done)?
                    };
                    return Ok(fp);
                }
            }
        }
        Err(Error::Malformed)
    }
}

/// `cert` with `sig` merged in, when that makes it revoked (and it was not).
fn revoked_by(cert: &Cert, sig: &Signature, now: SystemTime) -> Option<Cert> {
    if keys::state_of(cert, now) == keys::KeyState::Revoked {
        return None;
    }
    let handle = sequoia_openpgp::KeyHandle::from(cert.fingerprint());
    if !sig.get_issuers().iter().any(|h| h.aliases(&handle)) {
        return None;
    }
    let (merged, _) = cert
        .clone()
        .insert_packets(Packet::from(sig.clone()))
        .ok()?;
    (keys::state_of(&merged, now) == keys::KeyState::Revoked).then_some(merged)
}

/// Argon2id for the secret keys made here (RFC 9580, S2K type 4): RFC 9106's second
/// recommendation, 3 passes, 4 lanes, 2^16 KiB (64 MiB), well inside [`policy`]'s limits.
const ARGON2: (u8, u8, u8) = (3, 4, 16);

/// Locks every secret key of `cert` with `passphrase`: Argon2id and AES-256 in OCB mode (S2K
/// usage 253, the AEAD protection RFC 9580 defines for v4 keys as well). The key stays a v4 key,
/// so its fingerprint and the public key the contacts see do not change.
fn protect(cert: Cert, passphrase: &str) -> Result<Cert, Error> {
    let pw = Password::from(passphrase);
    let packets = cert
        .into_tsk()
        .into_packets()
        .map(|p| match p {
            Packet::SecretKey(k) => lock(k, &pw).map(Packet::SecretKey),
            Packet::SecretSubkey(k) => lock(k, &pw).map(Packet::SecretSubkey),
            p => Ok(p),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Cert::from_packets(packets.into_iter()).map_err(|_| Error::Failed)
}

fn lock<R: KeyRole>(key: Key<SecretParts, R>, pw: &Password) -> Result<Key<SecretParts, R>, Error> {
    let (t, p, m) = ARGON2;
    let s2k = S2K::argon2(t, p, m).map_err(|_| Error::Failed)?;
    let (public, mut secret) = key.take_secret();
    secret
        .encrypt_in_place_with(
            &public,
            s2k,
            SymmetricAlgorithm::AES256,
            Some(AEADAlgorithm::OCB),
            pw,
        )
        .map_err(|_| Error::Failed)?;
    Ok(public.add_secret(secret).0)
}

/// `cert` with every part that is locked with AEAD or Argon2 (what [`protect`] makes) locked
/// again with the iterated and salted S2K: SHA-256 over the most bytes OpenPGP can express
/// (65 011 712), AES-256, S2K usage 254 with the SHA-1 check. That is what GnuPG 2.4 imports;
/// it does not read usage 253 or Argon2. A wrong passphrase is `NeedSecret`.
fn for_export(cert: Cert, fp: &str, passphrase: &str) -> Result<Cert, Error> {
    let packets = cert
        .into_tsk()
        .into_packets()
        .map(|p| match p {
            Packet::SecretKey(k) => relock(k, fp, passphrase).map(Packet::SecretKey),
            Packet::SecretSubkey(k) => relock(k, fp, passphrase).map(Packet::SecretSubkey),
            p => Ok(p),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Cert::from_packets(packets.into_iter()).map_err(|_| Error::Failed)
}

fn relock<R: KeyRole>(
    key: Key<SecretParts, R>,
    fp: &str,
    passphrase: &str,
) -> Result<Key<SecretParts, R>, Error> {
    use sequoia_openpgp::packet::key::SecretKeyMaterial;
    use sequoia_openpgp::types::HashAlgorithm;
    let modern = matches!(key.secret(), SecretKeyMaterial::Encrypted(e)
        if e.aead_algo().is_some() || matches!(e.s2k(), S2K::Argon2 { .. }));
    if !modern {
        return Ok(key);
    }
    let open = crate::policy::decrypt_secret(key, passphrase)
        .map_err(|_| Error::NeedSecret(fp.into(), SecretKind::Passphrase))?;
    let s2k = S2K::new_iterated(HashAlgorithm::SHA256, 0x3e0_0000).map_err(|_| Error::Failed)?;
    let (public, mut secret) = open.take_secret();
    secret
        .encrypt_in_place_with(
            &public,
            s2k,
            SymmetricAlgorithm::AES256,
            None,
            &Password::from(passphrase),
        )
        .map_err(|_| Error::Failed)?;
    Ok(public.add_secret(secret).0)
}

fn set_expiry(
    cert: Cert,
    fp: &str,
    passphrase: &str,
    until: Option<SystemTime>,
    now: SystemTime,
) -> Result<Cert, Error> {
    let mut signer = primary_signer(&cert, fp, passphrase)?;
    let p = policy();
    let sigs = {
        let vc = cert.with_policy(&p, now).map_err(|_| Error::Failed)?;
        vc.primary_key()
            .set_expiration_time(&mut signer, until)
            .map_err(|_| Error::Failed)?
    };
    let packets: Vec<Packet> = sigs.into_iter().map(Packet::from).collect();
    cert.insert_packets(packets)
        .map(|(c, _)| c)
        .map_err(|_| Error::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyring::{Source, Trust};
    use crate::keys::KeyState;
    use crate::testing::{generate, public_armor};
    use sequoia_openpgp::serialize::SerializeInto;

    const PASS: &str = "correct horse battery";

    fn now() -> SystemTime {
        SystemTime::now()
    }

    fn ring_with_key(days: u32) -> (Keyring, String) {
        let mut r = Keyring::new();
        let fp = r
            .generate_own("Demo Person <demo@example.invalid>", PASS, days, now())
            .unwrap();
        (r, fp)
    }

    fn own_state(r: &Keyring, t: SystemTime) -> (KeyState, Option<i64>) {
        let k = &r.own_keys(t)[0].key;
        (k.state, k.expires_ms)
    }

    #[test]
    fn a_generated_key_is_protected_and_can_be_exported() {
        let (r, fp) = ring_with_key(365);
        assert_eq!(ring_with_key(0).0.own_keys(now())[0].key.expires_ms, None);
        let v = &r.own_keys(now())[0];
        assert!(v.locked, "the secret key is protected by the passphrase");
        assert!(v.key.expires_ms.is_some());
        let public = r.export_public(&fp).unwrap();
        assert!(public.contains("BEGIN PGP PUBLIC KEY BLOCK"));
        assert!(!public.contains("PRIVATE"));
        let secret = r.export_secret(&fp, PASS).unwrap();
        assert!(secret.contains("PRIVATE KEY BLOCK"));
        // The stored secret is still locked: it does not open without the passphrase.
        let cert = Cert::from_bytes(secret.as_bytes()).unwrap();
        assert!(
            cert.keys()
                .secret()
                .all(|k| !k.key().has_unencrypted_secret())
        );
    }

    /// Every secret part of `cert`: its protection, after checking that it unlocks with
    /// [`PASS`] and not with another passphrase.
    fn protections(cert: &Cert) -> Vec<sequoia_openpgp::packet::key::Encrypted> {
        use sequoia_openpgp::packet::key::SecretKeyMaterial;
        cert.keys()
            .secret()
            .map(|ka| {
                let key = ka.key().clone();
                assert_eq!(key.version(), 4, "a v4 key: the public key is what it was");
                let SecretKeyMaterial::Encrypted(e) = key.secret().clone() else {
                    panic!("an unprotected secret key");
                };
                assert!(crate::policy::decrypt_secret(key.clone(), "wrong passphrase!").is_err());
                assert!(
                    crate::policy::decrypt_secret(key, PASS)
                        .unwrap()
                        .has_unencrypted_secret()
                );
                e
            })
            .collect()
    }

    #[test]
    fn a_new_key_is_stored_with_argon2_and_exported_the_way_gnupg_reads_it() {
        use sequoia_openpgp::crypto::mpi::SecretKeyChecksum;
        use sequoia_openpgp::types::HashAlgorithm;
        let (mut r, fp) = ring_with_key(365);
        // Stored: Argon2id and AES-256/OCB (S2K usage 253) on all three parts.
        let stored = protections(&read_cert(&r.own[0].cert).unwrap());
        assert_eq!(stored.len(), 3, "the primary key and both subkeys");
        for e in &stored {
            assert!(
                matches!(
                    e.s2k(),
                    S2K::Argon2 {
                        t: 3,
                        p: 4,
                        m: 16,
                        ..
                    }
                ),
                "{:?}",
                e.s2k()
            );
            assert_eq!(e.algo(), SymmetricAlgorithm::AES256);
            assert_eq!(e.aead_algo(), Some(AEADAlgorithm::OCB));
        }
        // Exported: the same passphrase, iterated and salted SHA-256, AES-256, no AEAD and the
        // SHA-1 check, which is S2K usage 254.
        assert!(matches!(
            r.export_secret(&fp, "wrong passphrase!"),
            Err(Error::NeedSecret(..))
        ));
        let secret = r.export_secret(&fp, PASS).unwrap();
        let cert = Cert::from_bytes(secret.as_bytes()).unwrap();
        assert_eq!(fp_hex(&cert.fingerprint()), fp);
        let exported = protections(&cert);
        assert_eq!(exported.len(), 3);
        for e in &exported {
            assert!(
                matches!(e.s2k(), S2K::Iterated { hash: HashAlgorithm::SHA256, hash_bytes, .. } if *hash_bytes >= 0x3e0_0000),
                "{:?}",
                e.s2k()
            );
            assert_eq!(e.algo(), SymmetricAlgorithm::AES256);
            assert_eq!(e.aead_algo(), None);
            assert_eq!(e.checksum(), Some(SecretKeyChecksum::SHA1));
        }
        // The stored key did not change.
        assert_eq!(
            protections(&read_cert(&r.own[0].cert).unwrap())[0].s2k(),
            stored[0].s2k()
        );
        // The export imports into another list and the key signs there.
        let mut other = Keyring::new();
        assert_eq!(other.import_secret(secret.as_bytes(), now()).unwrap(), fp);
        other.revoke_own(&fp, PASS, now()).unwrap();
        assert_eq!(own_state(&other, now()).0, KeyState::Revoked);
        // Restored over the key the list holds, it keeps the stronger protection it has.
        r.import_secret(secret.as_bytes(), now()).unwrap();
        assert!(
            protections(&read_cert(&r.own[0].cert).unwrap())
                .iter()
                .all(|e| matches!(e.s2k(), S2K::Argon2 { .. }))
        );
    }

    #[test]
    fn a_key_of_the_older_kind_still_imports_and_unlocks() {
        // Keys made before Argon2 (and by GnuPG) use the iterated and salted S2K.
        let old = generate("old@example.invalid", Some(PASS));
        let text = old.as_tsk().armored().to_vec().unwrap();
        let mut r = Keyring::new();
        let fp = r.import_secret(&text, now()).unwrap();
        r.revoke_own(&fp, PASS, now()).unwrap();
        assert_eq!(own_state(&r, now()).0, KeyState::Revoked);
    }

    #[test]
    fn a_secret_key_that_asks_for_too_much_argon2_work_is_refused_without_the_work() {
        use sequoia_openpgp::packet::key::Encrypted;
        // A file of nobody's making: Argon2 with 2^30 KiB (1 TiB) and with 512 MiB. Nothing
        // is derived: building the packets costs nothing, the policy refuses before the work.
        for m in [30, 19] {
            let cert = generate("big@example.invalid", None);
            fn hostile<R: KeyRole>(k: Key<SecretParts, R>, m: u8) -> Key<SecretParts, R> {
                let s2k = S2K::Argon2 {
                    salt: [0; 16],
                    t: 1,
                    p: 1,
                    m,
                };
                let e = Encrypted::new_aead(
                    s2k,
                    SymmetricAlgorithm::AES256,
                    AEADAlgorithm::OCB,
                    vec![0; 15].into(),
                    vec![0; 64].into(),
                );
                k.take_secret().0.add_secret(e.into()).0
            }
            let packets: Vec<Packet> = cert
                .clone()
                .into_tsk()
                .into_packets()
                .map(|p| match p {
                    Packet::SecretKey(k) => Packet::SecretKey(hostile(k, m)),
                    Packet::SecretSubkey(k) => Packet::SecretSubkey(hostile(k, m)),
                    p => p,
                })
                .collect();
            let cert = Cert::from_packets(packets.into_iter()).unwrap();
            let started = std::time::Instant::now();
            let key = cert
                .primary_key()
                .key()
                .clone()
                .parts_into_secret()
                .unwrap();
            assert!(crate::policy::decrypt_secret(key, PASS).is_err());
            let text = cert.as_tsk().armored().to_vec().unwrap();
            let mut r = Keyring::new();
            assert!(matches!(
                r.import_secret(&text, now()),
                Err(Error::UnsupportedSecret)
            ));
            assert!(r.own_keys(now()).is_empty());
            assert!(started.elapsed() < Duration::from_secs(5));
        }
    }

    #[test]
    fn weak_passphrases_and_bad_names_are_refused() {
        let mut r = Keyring::new();
        assert!(matches!(
            r.generate_own("A <a@example.invalid>", "short", 0, now()),
            Err(Error::WeakPassphrase)
        ));
        for bad in ["", "   ", "a\nb"] {
            assert!(matches!(
                r.generate_own(bad, PASS, 0, now()),
                Err(Error::Malformed)
            ));
        }
        assert!(matches!(
            r.generate_own("A <a@example.invalid>", PASS, MAX_VALIDITY_DAYS + 1, now()),
            Err(Error::Malformed)
        ));
        assert!(r.own_keys(now()).is_empty());
    }

    #[test]
    fn renewing_moves_the_expiry_and_needs_the_passphrase() {
        let (mut r, fp) = ring_with_key(30);
        let later = now() + Duration::from_hours(1440);
        assert_eq!(own_state(&r, later).0, KeyState::Expired);
        assert!(matches!(
            r.renew_own(&fp, "wrong passphrase!", 365, now()),
            Err(Error::NeedSecret(..))
        ));
        assert_eq!(own_state(&r, later).0, KeyState::Expired);
        // The key was made in this second: the renewal must be a second newer to win.
        std::thread::sleep(Duration::from_millis(1100));
        r.renew_own(&fp, PASS, 365, now()).unwrap();
        assert_eq!(own_state(&r, later).0, KeyState::Valid);
        // Signatures are dated to the second; a newer one has to be a second newer to win.
        std::thread::sleep(Duration::from_millis(1100));
        r.renew_own(&fp, PASS, 0, now()).unwrap();
        assert_eq!(own_state(&r, later).1, None);
        // No expiry means none on the subkeys either (the builder's default is three years).
        let far = now() + Duration::from_hours(24 * 365 * 5);
        assert_eq!(own_state(&r, far).0, KeyState::Valid);
        assert!(r.own_keys(far)[0].key.can_encrypt);
    }

    #[test]
    fn revoking_an_own_key_needs_the_passphrase_and_sticks() {
        let (mut r, fp) = ring_with_key(0);
        assert!(r.revoke_own(&fp, "nope nope nope nope", now()).is_err());
        assert_eq!(own_state(&r, now()).0, KeyState::Valid);
        r.revoke_own(&fp, PASS, now()).unwrap();
        assert_eq!(own_state(&r, now()).0, KeyState::Revoked);
        assert!(matches!(r.own_public(&fp, now()), Err(Error::Revoked(_))));
    }

    #[test]
    fn restoring_an_older_backup_does_not_undo_a_revocation() {
        let (mut r, fp) = ring_with_key(0);
        let backup = r.export_secret(&fp, PASS).unwrap();
        r.revoke_own(&fp, PASS, now()).unwrap();
        assert_eq!(own_state(&r, now()).0, KeyState::Revoked);
        // The backup was made before the revocation; the list keeps what it knows.
        assert_eq!(r.import_secret(backup.as_bytes(), now()).unwrap(), fp);
        assert_eq!(r.own_keys(now()).len(), 1);
        assert_eq!(own_state(&r, now()).0, KeyState::Revoked);
        assert!(matches!(r.own_public(&fp, now()), Err(Error::Revoked(_))));
        // A key the list does not hold yet is added as it is.
        let mut other = Keyring::new();
        assert_eq!(other.import_secret(backup.as_bytes(), now()).unwrap(), fp);
        assert_eq!(own_state(&other, now()).0, KeyState::Valid);
    }

    #[test]
    fn a_revocation_certificate_revokes_a_contact_and_only_the_right_one() {
        let bob = generate("bob@example.invalid", None);
        let eve = generate("eve@example.invalid", None);
        let mut r = Keyring::new();
        for c in [&bob, &eve] {
            r.import_public(&public_armor(c), Source::File, now())
                .unwrap();
        }
        let bytes = crate::testing::revocation_certificate(&bob);
        let fp = r.apply_revocation(&bytes, now()).unwrap();
        assert_eq!(fp, fp_hex(&bob.fingerprint()));
        let states: Vec<_> = r
            .contacts(now())
            .into_iter()
            .map(|c| (c.key.fingerprint, c.key.state))
            .collect();
        assert!(states.contains(&(fp_hex(&bob.fingerprint()), KeyState::Revoked)));
        assert!(states.contains(&(fp_hex(&eve.fingerprint()), KeyState::Valid)));
        // Again, garbage, and a certificate of a key we do not hold: errors, nothing changes.
        assert!(r.apply_revocation(&bytes, now()).is_err());
        assert!(matches!(r.apply_revocation(b"", now()), Err(Error::Empty)));
        assert!(r.apply_revocation(b"not a certificate", now()).is_err());
        assert!(matches!(
            r.apply_revocation(&vec![0u8; MAX_REVOCATION_BYTES + 1], now()),
            Err(Error::TooLarge)
        ));
        let stranger = generate("x@example.invalid", None);
        assert!(
            r.apply_revocation(&crate::testing::revocation_certificate(&stranger), now())
                .is_err()
        );
        assert_eq!(
            r.trust_of(&fp_hex(&eve.fingerprint())),
            Some(Trust::Unknown)
        );
    }

    #[test]
    fn a_key_in_the_agent_cannot_be_backed_up_renewed_or_revoked_here() {
        let c = generate("agent@example.invalid", None);
        let mut r = Keyring::new();
        let fp = r.import_agent_key(&public_armor(&c), now()).unwrap();
        assert!(matches!(r.export_secret(&fp, PASS), Err(Error::NoSecret)));
        assert!(matches!(
            r.renew_own(&fp, PASS, 10, now()),
            Err(Error::NoSecret)
        ));
        assert!(matches!(
            r.revoke_own(&fp, PASS, now()),
            Err(Error::NoSecret)
        ));
        assert!(r.export_public(&fp).is_ok());
    }

    #[test]
    fn trust_levels_move_freely_and_a_blocked_key_is_never_a_recipient() {
        let bob = generate("bob@example.invalid", None);
        let fp = fp_hex(&bob.fingerprint());
        let mut r = Keyring::new();
        r.import_public(&public_armor(&bob), Source::Manual, now())
            .unwrap();
        assert_eq!(r.trust_of(&fp), Some(Trust::Unknown));
        for t in [Trust::Seen, Trust::Verified, Trust::Unknown] {
            assert!(r.set_trust(&fp, t));
            assert_eq!(r.trust_of(&fp), Some(t));
            assert!(r.recipients(std::slice::from_ref(&fp), now()).is_ok());
        }
        assert!(r.set_trust(&fp, Trust::Blocked));
        assert!(matches!(
            r.recipients(std::slice::from_ref(&fp), now()),
            Err(Error::Blocked(_))
        ));
        // Blocking survives a save and a load; so does the origin.
        let back = Keyring::from_bytes(&r.to_bytes().unwrap()).unwrap();
        assert_eq!(back.trust_of(&fp), Some(Trust::Blocked));
        assert_eq!(back.contacts(now())[0].source, Source::Manual);
        assert!(r.set_trust(&fp, Trust::Seen));
        assert!(r.recipients(&[fp], now()).is_ok());
        assert_eq!(Trust::parse("blocked"), Some(Trust::Blocked));
        assert_eq!(Trust::parse("x"), None);
    }

    #[test]
    fn a_list_written_before_the_levels_still_reads() {
        let bob = generate("bob@example.invalid", None);
        let mut r = Keyring::new();
        r.import_public(&public_armor(&bob), Source::File, now())
            .unwrap();
        let text = String::from_utf8(r.to_bytes().unwrap().to_vec()).unwrap();
        let old = text.replace("\"trust\":\"unknown\"", "\"trust\":\"unverified\"");
        assert_ne!(old, text);
        let back = Keyring::from_bytes(old.as_bytes()).unwrap();
        assert_eq!(back.contacts(now())[0].trust, Trust::Unknown);
    }
}
