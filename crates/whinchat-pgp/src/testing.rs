//! Throwaway keys and a fake token for tests (here and in the interface).
//! Nothing here is a real key: each call makes a new one.

use std::time::SystemTime;

use sequoia_openpgp::Cert;
use sequoia_openpgp::cert::prelude::*;
use sequoia_openpgp::crypto::{Decryptor, KeyPair, Password, SessionKey, Signer, mpi};
use sequoia_openpgp::packet::Key;
use sequoia_openpgp::packet::key::{PublicParts, UnspecifiedRole};
use sequoia_openpgp::serialize::SerializeInto;
use sequoia_openpgp::types::HashAlgorithm;

use crate::engine::Token;
use crate::{Error, SecretKind};

/// A new Curve25519 key for `address`, optionally protected by `passphrase`.
pub fn generate(address: &str, passphrase: Option<&str>) -> Cert {
    let mut b = CertBuilder::general_purpose([format!("Test Person <{address}>")]);
    if let Some(p) = passphrase {
        b = b.set_password(Some(Password::from(p)));
    }
    b.generate().expect("generate").0
}

/// A NIST P-256 key (not allowed as an own secret key).
pub fn generate_p256(address: &str) -> Cert {
    CertBuilder::general_purpose([format!("Test Person <{address}>")])
        .set_cipher_suite(CipherSuite::P256)
        .generate()
        .expect("generate")
        .0
}

pub fn public_armor(c: &Cert) -> Vec<u8> {
    c.clone()
        .strip_secret_key_material()
        .armored()
        .to_vec()
        .expect("armor")
}

pub fn secret_armor(c: &Cert) -> Vec<u8> {
    c.as_tsk().armored().to_vec().expect("armor")
}

/// The revocation certificate (binary) of a key made by [`generate`], signed by the key itself.
pub fn revocation_certificate(c: &Cert) -> Vec<u8> {
    use sequoia_openpgp::packet::Packet;
    use sequoia_openpgp::types::ReasonForRevocation;
    let mut signer = c
        .primary_key()
        .key()
        .clone()
        .parts_into_secret()
        .expect("secret")
        .into_keypair()
        .expect("unlocked");
    let sig = CertRevocationBuilder::new()
        .set_reason_for_revocation(ReasonForRevocation::KeyRetired, b"")
        .expect("reason")
        .build(&mut signer, c, None)
        .expect("revocation");
    Packet::from(sig).to_vec().expect("serialize")
}

pub fn now() -> SystemTime {
    SystemTime::now()
}

/// A fake token: holds a software key and does its operations, wanting a PIN.
pub struct FakeToken {
    pub cert: Cert,
    pub pin: &'static str,
    pub calls: std::sync::atomic::AtomicUsize,
}

impl FakeToken {
    fn pair(&self, public: &Key<PublicParts, UnspecifiedRole>) -> Result<KeyPair, Error> {
        let ka = self
            .cert
            .keys()
            .find(|k| k.key().fingerprint() == public.fingerprint())
            .ok_or(Error::Token("not on the token".into()))?;
        ka.key()
            .clone()
            .parts_into_secret()
            .and_then(|k| k.role_into_unspecified().into_keypair())
            .map_err(|_| Error::Token("no secret".into()))
    }

    fn check(&self, secret: Option<&str>) -> Result<(), Error> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let fp = self.cert.fingerprint().to_hex();
        match secret {
            Some(s) if s == self.pin => Ok(()),
            _ => Err(Error::NeedSecret(fp, SecretKind::Pin)),
        }
    }
}

impl Token for FakeToken {
    fn decrypt(
        &self,
        key: &Key<PublicParts, UnspecifiedRole>,
        ciphertext: &mpi::Ciphertext,
        plaintext_len: Option<usize>,
        secret: Option<&str>,
    ) -> Result<SessionKey, Error> {
        self.check(secret)?;
        self.pair(key)?
            .decrypt(ciphertext, plaintext_len)
            .map_err(|_| Error::Token("decrypt".into()))
    }

    fn sign(
        &self,
        key: &Key<PublicParts, UnspecifiedRole>,
        hash: HashAlgorithm,
        digest: &[u8],
        secret: Option<&str>,
    ) -> Result<mpi::Signature, Error> {
        self.check(secret)?;
        self.pair(key)?
            .sign(hash, digest)
            .map_err(|_| Error::Token("sign".into()))
    }
}

/// The encryption subkey of a key, as a public key packet.
pub fn encryption_key(c: &Cert) -> Key<PublicParts, UnspecifiedRole> {
    let p = crate::policy::policy();
    let vc = c.with_policy(&p, now()).expect("valid");
    let ka = vc.keys().for_transport_encryption().next().expect("subkey");
    ka.key().parts_as_public().role_as_unspecified().clone()
}
