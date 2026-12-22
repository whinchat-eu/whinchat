//! Reading keys: parsing with bounds, and what the person is shown about a key.

use std::time::{SystemTime, UNIX_EPOCH};

use sequoia_openpgp::cert::prelude::*;
use sequoia_openpgp::packet::Key;
use sequoia_openpgp::packet::key::{PublicParts, UnspecifiedRole};
use sequoia_openpgp::parse::Parse;
use sequoia_openpgp::policy::Policy;
use sequoia_openpgp::types::{Curve, PublicKeyAlgorithm, RevocationStatus};
use sequoia_openpgp::{Cert, Fingerprint};
use serde::Serialize;

use crate::Error;
use crate::policy::policy;

/// The most bytes of key data read in one import.
pub const MAX_IMPORT_BYTES: usize = 1024 * 1024;
/// The most keys taken from one import.
pub const MAX_CERTS_PER_IMPORT: usize = 16;
/// The largest key (serialized) that is accepted; a key with thousands of
/// third-party signatures is not a key a person uses.
pub const MAX_CERT_BYTES: usize = 256 * 1024;

/// Whether a key can be used now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyState {
    Valid,
    Expired,
    Revoked,
    /// No valid self-signature under the policy, or no usable key at all.
    Invalid,
}

/// A name from a key or a code as shown to a person: no control characters and no characters
/// that reorder or hide text (a name must not read as another one), at most 256 characters.
pub fn shown_text(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !is_direction_mark(*c))
        .take(256)
        .collect()
}

/// Characters that reorder text or are invisible in it.
pub(crate) fn is_direction_mark(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
}

/// What the person sees of a key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeyInfo {
    /// Upper-case hex, no spaces.
    pub fingerprint: String,
    /// The user IDs that carry a valid self-signature.
    pub user_ids: Vec<String>,
    /// The addresses of those user IDs, lower case.
    pub emails: Vec<String>,
    pub created_ms: i64,
    pub expires_ms: Option<i64>,
    pub state: KeyState,
    /// A key that can encrypt now exists (valid, not expired, not revoked).
    pub can_encrypt: bool,
    pub can_sign: bool,
    pub algorithm: String,
    /// Holds secret key material.
    pub has_secret: bool,
}

pub(crate) fn ms(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

/// The fingerprint as shown: upper-case hex in groups of four.
pub fn spaced(fp: &str) -> String {
    let mut out = String::with_capacity(fp.len() + fp.len() / 4);
    for (i, c) in fp.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// A fingerprint typed or pasted by a person (spaces, `0x`, any case) in the
/// stored form; `None` unless it is 40 or 64 hex digits.
pub fn normalize_fingerprint(s: &str) -> Option<String> {
    let t: String = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .trim_start_matches("0x")
        .to_ascii_uppercase();
    ((t.len() == 40 || t.len() == 64) && t.chars().all(|c| c.is_ascii_hexdigit())).then_some(t)
}

pub(crate) fn fp_hex(f: &Fingerprint) -> String {
    f.to_hex()
}

/// The algorithm of a public key in words.
pub fn algorithm_name(key: &Key<PublicParts, UnspecifiedRole>) -> String {
    #[allow(deprecated)]
    match key.pk_algo() {
        PublicKeyAlgorithm::RSAEncryptSign
        | PublicKeyAlgorithm::RSAEncrypt
        | PublicKeyAlgorithm::RSASign => {
            format!("RSA {}", key.mpis().bits().unwrap_or(0))
        }
        PublicKeyAlgorithm::EdDSA => "Ed25519".into(),
        PublicKeyAlgorithm::Ed25519 => "Ed25519 (v6)".into(),
        PublicKeyAlgorithm::X25519 => "X25519".into(),
        PublicKeyAlgorithm::ECDH => match key.mpis() {
            sequoia_openpgp::crypto::mpi::PublicKey::ECDH { curve, .. } => match curve {
                Curve::Cv25519 => "Curve25519".into(),
                c => format!("ECDH {c}"),
            },
            _ => "ECDH".into(),
        },
        PublicKeyAlgorithm::ECDSA => "ECDSA".into(),
        a => format!("{a}"),
    }
}

/// Whether the secret key of this algorithm may be used by this program.
/// Only Curve25519 keys are: the RSA and NIST-curve code of the pure-Rust
/// backend is not constant time (docs/pgp.md), so such keys stay with the
/// GnuPG agent or a token, which do the secret operation themselves.
pub fn secret_algorithm_allowed(key: &Key<PublicParts, UnspecifiedRole>) -> bool {
    match key.pk_algo() {
        PublicKeyAlgorithm::EdDSA | PublicKeyAlgorithm::Ed25519 | PublicKeyAlgorithm::X25519 => {
            true
        }
        PublicKeyAlgorithm::ECDH => matches!(
            key.mpis(),
            sequoia_openpgp::crypto::mpi::PublicKey::ECDH {
                curve: Curve::Cv25519,
                ..
            }
        ),
        _ => false,
    }
}

/// Whether a message may be encrypted to a key of this algorithm. RSA only
/// takes a public operation, Curve25519 is the common case; NIST and
/// Brainpool ECDH would need a secret ephemeral key on the variable-time path.
pub fn encryption_algorithm_allowed(key: &Key<PublicParts, UnspecifiedRole>) -> bool {
    #[allow(deprecated)]
    match key.pk_algo() {
        PublicKeyAlgorithm::RSAEncryptSign | PublicKeyAlgorithm::RSAEncrypt => true,
        _ => secret_algorithm_allowed(key),
    }
}

/// Parses keys from armored or binary data. Never more than
/// [`MAX_CERTS_PER_IMPORT`] keys; each must be at most [`MAX_CERT_BYTES`].
/// Keys that do not parse are an error (the whole import), not skipped.
pub fn parse_certs(data: &[u8]) -> Result<Vec<Cert>, Error> {
    if data.is_empty() {
        return Err(Error::Empty);
    }
    if data.len() > MAX_IMPORT_BYTES {
        return Err(Error::TooLarge);
    }
    let parser = CertParser::from_bytes(data).map_err(|_| Error::Malformed)?;
    let mut out = Vec::new();
    for cert in parser {
        let cert = cert.map_err(|_| Error::Malformed)?;
        if out.len() == MAX_CERTS_PER_IMPORT {
            return Err(Error::TooMany);
        }
        let size = sequoia_openpgp::serialize::MarshalInto::serialized_len(&cert);
        if size > MAX_CERT_BYTES {
            return Err(Error::TooLarge);
        }
        out.push(cert);
    }
    if out.is_empty() {
        return Err(Error::Malformed);
    }
    Ok(out)
}

/// The e-mail addresses of the user IDs of `cert` that have a valid self-signature.
pub fn emails(cert: &Cert, now: SystemTime) -> Vec<String> {
    let p = policy();
    let Ok(vc) = cert.with_policy(&p, now) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for ua in vc.userids() {
        if let Ok(Some(e)) = ua.userid().email_normalized() {
            let e = e.to_ascii_lowercase();
            if !out.contains(&e) {
                out.push(e);
            }
        }
    }
    out
}

fn revoked(cert: &Cert, p: &dyn Policy, now: SystemTime) -> bool {
    matches!(cert.revocation_status(p, now), RevocationStatus::Revoked(_))
}

/// The state of a key at `now`.
pub fn state_of(cert: &Cert, now: SystemTime) -> KeyState {
    let p = policy();
    if revoked(cert, &p, now) {
        return KeyState::Revoked;
    }
    match cert.with_policy(&p, now) {
        Ok(vc) => {
            if vc.alive().is_err() {
                KeyState::Expired
            } else {
                KeyState::Valid
            }
        }
        Err(_) => KeyState::Invalid,
    }
}

/// What a key shows about itself at `now`.
pub fn info(cert: &Cert, now: SystemTime) -> KeyInfo {
    let p = policy();
    let state = state_of(cert, now);
    let mut user_ids = Vec::new();
    let (mut can_encrypt, mut can_sign) = (false, false);
    let mut expires_ms = None;
    if let Ok(vc) = cert.with_policy(&p, now) {
        for ua in vc.userids() {
            let s = String::from_utf8_lossy(ua.userid().value()).into_owned();
            // A user ID is shown as text; control characters would only confuse.
            user_ids.push(shown_text(&s));
            if user_ids.len() == 16 {
                break;
            }
        }
        expires_ms = vc.primary_key().key_expiration_time().map(ms);
        if state == KeyState::Valid {
            can_encrypt = vc
                .keys()
                .alive()
                .revoked(false)
                .supported()
                .for_transport_encryption()
                .any(|k| {
                    encryption_algorithm_allowed(k.key().parts_as_public().role_as_unspecified())
                });
            can_sign = vc
                .keys()
                .alive()
                .revoked(false)
                .supported()
                .for_signing()
                .next()
                .is_some();
        }
    }
    let primary = cert
        .primary_key()
        .key()
        .parts_as_public()
        .role_as_unspecified();
    KeyInfo {
        fingerprint: fp_hex(&cert.fingerprint()),
        user_ids,
        emails: emails(cert, now),
        created_ms: ms(cert.primary_key().key().creation_time()),
        expires_ms,
        state,
        can_encrypt,
        can_sign,
        algorithm: algorithm_name(primary),
        has_secret: cert.is_tsk(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_are_normalized_and_spaced() {
        let fp = "AB".repeat(20);
        assert_eq!(
            normalize_fingerprint(&format!("0x{}", fp.to_lowercase())),
            Some(fp.clone())
        );
        assert_eq!(
            normalize_fingerprint(&spaced(&fp).to_lowercase()),
            Some(fp.clone())
        );
        assert_eq!(normalize_fingerprint("abcd"), None);
        assert_eq!(normalize_fingerprint(&"zz".repeat(20)), None);
        assert_eq!(spaced("ABCDEF012"), "ABCD EF01 2");
    }

    #[test]
    fn a_name_cannot_reorder_or_hide_itself() {
        assert_eq!(
            shown_text("Al\u{202e}ice\u{200b} <a@b>\u{7}"),
            "Alice <a@b>"
        );
        assert_eq!(shown_text(&"x".repeat(300)).len(), 256);
    }

    #[test]
    fn hostile_key_data_is_refused() {
        assert!(matches!(parse_certs(b""), Err(Error::Empty)));
        assert!(matches!(
            parse_certs(&vec![0u8; MAX_IMPORT_BYTES + 1]),
            Err(Error::TooLarge)
        ));
        assert!(matches!(parse_certs(b"not a key"), Err(Error::Malformed)));
        assert!(parse_certs(&[0xc6, 0x05, 0x04, 0x00, 0x00, 0x00, 0x00]).is_err());
    }
}
