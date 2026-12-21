//! The algorithm policy of every parse, encrypt, decrypt and verify call.
//!
//! Sequoia's standard policy with the weak parts switched off at once (no
//! cut-off date): SHA-1 and older hashes, DSA, ElGamal, 3DES, CAST5, IDEA,
//! Blowfish, and messages without integrity protection (the old SED packet).
//! RSA below 2048 bits is already refused by the standard policy.

use sequoia_openpgp::packet::Tag;
use sequoia_openpgp::policy::{AsymmetricAlgorithm, StandardPolicy};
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
    p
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
}
