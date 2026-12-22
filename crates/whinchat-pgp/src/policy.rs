//! The algorithm policy of every parse, encrypt, decrypt and verify call.
//!
//! Sequoia's standard policy with the weak parts switched off at once (no
//! cut-off date): SHA-1 and older hashes, DSA, ElGamal, 3DES, CAST5, IDEA,
//! Blowfish, and messages without integrity protection (the old SED packet).
//! RSA below 2048 bits is already refused by the standard policy.
//!
//! The Argon2 work a secret key may ask for is bounded tighter than Sequoia's default (which
//! allows 2 GiB): a key is unlocked for every message it signs or opens, and a key from a file
//! must not be able to stall the program. At most 256 MiB with 8 passes, or 64 MiB with 32.

use sequoia_openpgp::crypto::Password;
use sequoia_openpgp::packet::key::{KeyRole, SecretParts};
use sequoia_openpgp::packet::{Key, Tag};
use sequoia_openpgp::policy::{Argon2Limit, AsymmetricAlgorithm, StandardPolicy};
use sequoia_openpgp::types::{HashAlgorithm, SymmetricAlgorithm};

/// The policy; cheap to build, so each call makes its own.
pub fn policy() -> StandardPolicy<'static> {
    let mut p = StandardPolicy::new();
    for h in [
        HashAlgorithm::MD5,
        HashAlgorithm::SHA1,
        HashAlgorithm::RipeMD,
    ] {
        p.reject_hash(h);
    }
    #[allow(deprecated)]
    for s in [
        SymmetricAlgorithm::Unencrypted,
        SymmetricAlgorithm::IDEA,
        SymmetricAlgorithm::TripleDES,
        SymmetricAlgorithm::CAST5,
        SymmetricAlgorithm::Blowfish,
    ] {
        p.reject_symmetric_algo(s);
    }
    for a in [
        AsymmetricAlgorithm::RSA1024,
        AsymmetricAlgorithm::DSA1024,
        AsymmetricAlgorithm::DSA2048,
        AsymmetricAlgorithm::DSA3072,
        AsymmetricAlgorithm::DSA4096,
        AsymmetricAlgorithm::ElGamal1024,
        AsymmetricAlgorithm::ElGamal2048,
        AsymmetricAlgorithm::ElGamal3072,
        AsymmetricAlgorithm::ElGamal4096,
    ] {
        p.reject_asymmetric_algo(a);
    }
    // Never read data that is not integrity protected.
    p.reject_packet_tag(Tag::SED);
    p.clear_argon2_limits();
    // `m` is the log2 of the memory in KiB: 18 is 256 MiB, 16 is 64 MiB.
    p.limit_argon2(Argon2Limit::new(None, 8, None, 18));
    p.limit_argon2(Argon2Limit::new(None, 32, None, 16));
    p
}

/// Unlocks a secret key under [`policy`]: an Argon2 S2K beyond the limits is refused before any
/// work is done (Sequoia's `decrypt_secret` uses no policy at all).
pub(crate) fn decrypt_secret<R: KeyRole>(
    key: Key<SecretParts, R>,
    passphrase: &str,
) -> sequoia_openpgp::Result<Key<SecretParts, R>> {
    let (public, mut secret) = key.take_secret();
    secret.decrypt_in_place_with_policy(&public, &Password::from(passphrase), &policy())?;
    Ok(public.add_secret(secret).0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sequoia_openpgp::policy::Policy;

    #[test]
    #[allow(deprecated)]
    fn the_weak_parts_are_refused() {
        let p = policy();
        assert!(
            p.packet(&sequoia_openpgp::Packet::Unknown(
                sequoia_openpgp::packet::Unknown::new(Tag::SED, anyhow::anyhow!("x"))
            ))
            .is_err()
        );
        assert!(
            p.symmetric_algorithm(SymmetricAlgorithm::TripleDES)
                .is_err()
        );
        assert!(p.symmetric_algorithm(SymmetricAlgorithm::AES256).is_ok());
        assert!(
            p.asymmetric_algo_cutoff(AsymmetricAlgorithm::DSA3072)
                .is_some()
        );
    }

    #[test]
    fn argon2_work_is_bounded() {
        use sequoia_openpgp::crypto::S2K;
        use sequoia_openpgp::policy::S2KContext;
        let p = policy();
        let ok = |t, m| {
            p.s2k(&S2K::argon2(t, 4, m).unwrap(), S2KContext::Key)
                .is_ok()
        };
        // What Whinchat makes, and the largest that is taken.
        assert!(ok(3, 16) && ok(8, 18) && ok(32, 16));
        // 512 MiB, 2 GiB (RFC 9106's first recommendation), 4 TiB, too many passes.
        assert!(!ok(1, 19) && !ok(1, 21) && !ok(1, 32) && !ok(9, 18) && !ok(33, 16));
    }
}
