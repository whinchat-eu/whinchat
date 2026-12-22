//! Key management on the key list: export, generate, renew, revoke, backup text.
//! A child of `keyring` so it can reach the private records; no files, no clock.
//!
//! Secret key material never leaves as plain text from here except through
//! [`Keyring::export_secret`], which returns it as it is stored (still protected
//! by the key's own passphrase when it has one) in a buffer that is wiped on drop;
//! the caller puts it into an encrypted container before it touches a disk.

use std::time::{Duration, SystemTime};

use sequoia_openpgp::cert::prelude::*;
use sequoia_openpgp::crypto::Password;
use sequoia_openpgp::packet::{Packet, Signature};
use sequoia_openpgp::parse::Parse;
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
        key.decrypt_secret(&Password::from(passphrase))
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

    /// The secret key of a software key as stored (armored; still protected by
    /// its own passphrase when it has one). For the backup container only.
    pub fn export_secret(&self, fp: &str) -> Result<Zeroizing<String>, Error> {
        match self.own_cert(fp) {
            Some((OwnKind::Software, cert)) if cert.is_tsk() => armor_secret(&cert),
            Some(_) => Err(Error::NoSecret),
            None => Err(Error::UnknownOwnKey(fp.into())),
        }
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
        // expiry is set on the primary key below, where renewing sets it too.
        let (cert, _) = CertBuilder::general_purpose([user_id])
            .set_creation_time(now)
            .set_validity_period(None)
            .set_password(Some(Password::from(passphrase)))
            .generate()
            .map_err(|_| Error::Failed)?;
        let fp = fp_hex(&cert.fingerprint());
        // An expiry on the primary key ends the subkeys with it, so renewing needs one signature.
        let cert = match until {
            Some(t) => set_expiry(cert, &fp, passphrase, Some(t), now)?,
            None => cert,
        };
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
        let secret = r.export_secret(&fp).unwrap();
        assert!(secret.contains("PRIVATE KEY BLOCK"));
        // The stored secret is still locked: it does not open without the passphrase.
        let cert = Cert::from_bytes(secret.as_bytes()).unwrap();
        assert!(
            cert.keys()
                .secret()
                .all(|k| !k.key().has_unencrypted_secret())
        );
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
        let backup = r.export_secret(&fp).unwrap();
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
        assert!(matches!(r.export_secret(&fp), Err(Error::NoSecret)));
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
