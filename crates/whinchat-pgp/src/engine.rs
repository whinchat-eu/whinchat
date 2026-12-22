//! Encrypting, decrypting and verifying messages.
//!
//! Everything works on text in and text out. Rules that hold for every path:
//!
//! - the algorithm [`policy`](crate::policy) applies to keys, signatures and
//!   ciphers; messages without integrity protection are refused;
//! - plaintext is released only after the whole message was read and its
//!   integrity check passed, and never more than [`MAX_PLAINTEXT`] bytes (also
//!   after decompression, so a compression bomb stops there);
//! - a failure shows no detail beyond the coarse [`Outcome`], so the display
//!   is no oracle on where a message broke;
//! - secrets (passphrases, plaintext) are held in zeroizing buffers.

use std::io::{Read, Write};
use std::time::SystemTime;

use anyhow::anyhow;
use sequoia_openpgp::crypto::{Decryptor, KeyPair, SessionKey, Signer as CryptoSigner, mpi};
use sequoia_openpgp::packet::key::{PublicParts, UnspecifiedRole};
use sequoia_openpgp::packet::{Key, PKESK, SKESK};
use sequoia_openpgp::parse::Parse;
use sequoia_openpgp::parse::stream::{
    DecryptionHelper, DecryptorBuilder, MessageLayer, MessageStructure, VerificationError,
    VerificationHelper,
};
use sequoia_openpgp::serialize::stream::{Armorer, Encryptor, LiteralWriter, Message, Signer};
use sequoia_openpgp::types::{HashAlgorithm, RevocationStatus, SymmetricAlgorithm};
use sequoia_openpgp::{Cert, KeyHandle};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::keyring::{Keyring, OwnKind, Trust};
use crate::keys::{encryption_algorithm_allowed, fp_hex, secret_algorithm_allowed};
use crate::policy::policy;
use crate::{Error, SecretKind, armor};

/// The most plaintext bytes of one message, sent or read.
pub const MAX_PLAINTEXT: usize = 128 * 1024;

/// Passphrases and PINs the person typed for this call, by the fingerprint of
/// the own key. Never kept past the call.
pub trait Secrets {
    fn secret(&self, fingerprint: &str) -> Option<Zeroizing<String>>;
}

/// No secrets at hand.
pub struct NoSecrets;

impl Secrets for NoSecrets {
    fn secret(&self, _: &str) -> Option<Zeroizing<String>> {
        None
    }
}

/// A token or agent that does the secret operations of a key it holds.
pub trait Token: Send + Sync {
    fn decrypt(
        &self,
        key: &Key<PublicParts, UnspecifiedRole>,
        ciphertext: &mpi::Ciphertext,
        plaintext_len: Option<usize>,
        secret: Option<&str>,
    ) -> Result<SessionKey, Error>;

    fn sign(
        &self,
        key: &Key<PublicParts, UnspecifiedRole>,
        hash: HashAlgorithm,
        digest: &[u8],
        secret: Option<&str>,
    ) -> Result<mpi::Signature, Error>;
}

/// What an operation works with.
pub struct Env<'a> {
    pub keyring: &'a Keyring,
    pub secrets: &'a dyn Secrets,
    /// For own keys of kind [`OwnKind::Agent`].
    pub token: Option<&'a dyn Token>,
    pub now: SystemTime,
}

/// The state of the signature of a message, as shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Signature {
    /// Not signed.
    None,
    /// A valid signature of a key in the list.
    Good {
        fingerprint: String,
        user_id: Option<String>,
        /// The person verified this key's fingerprint.
        verified: bool,
    },
    /// The signature does not match, or is malformed.
    Bad,
    /// Signed by a key that is not in the list.
    UnknownKey { key_id: String },
    /// The signing key was expired.
    Expired { fingerprint: String },
    /// The signing key is revoked.
    Revoked { fingerprint: String },
    /// Made with an algorithm the policy refuses (for example SHA-1).
    Weak,
}

impl Signature {
    pub fn name(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Good { .. } => "good",
            Self::Bad => "bad",
            Self::UnknownKey { .. } => "unknown-key",
            Self::Expired { .. } => "expired",
            Self::Revoked { .. } => "revoked",
            Self::Weak => "weak",
        }
    }
}

/// A decrypted message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decrypted {
    pub text: Zeroizing<String>,
    pub signature: Signature,
    /// The own key that decrypted it.
    pub key: String,
}

/// The result of reading one armored message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Decrypted(Decrypted),
    /// Not encrypted to any own key.
    NoKey,
    /// An own key needs a passphrase or PIN; `wrong` when one was given and failed.
    NeedSecret {
        fingerprint: String,
        kind: SecretKind,
        wrong: bool,
    },
    /// The message is for an own key that lives in the agent or on a token, and no
    /// token was offered: the person has to ask for this on purpose (a PIN prompt or a
    /// touch should never be set off by an incoming message).
    NeedToken {
        fingerprint: String,
    },
    /// Damaged, manipulated, unsupported or refused by the policy.
    Invalid,
    /// More plaintext than [`MAX_PLAINTEXT`].
    TooLarge,
    /// The content is not text.
    NotText,
}

// ---- encrypting ----

struct TokenKey<'a> {
    token: &'a dyn Token,
    public: Key<PublicParts, UnspecifiedRole>,
    secret: Option<Zeroizing<String>>,
    /// Why the last operation failed (the parser swallows the error of a PKESK).
    last_error: Option<Error>,
}

impl CryptoSigner for TokenKey<'_> {
    fn public(&self) -> &Key<PublicParts, UnspecifiedRole> {
        &self.public
    }

    fn sign(
        &mut self,
        hash: HashAlgorithm,
        digest: &[u8],
    ) -> sequoia_openpgp::Result<mpi::Signature> {
        self.token
            .sign(
                &self.public,
                hash,
                digest,
                self.secret.as_ref().map(|s| s.as_str()),
            )
            .map_err(anyhow::Error::new)
    }
}

impl Decryptor for TokenKey<'_> {
    fn public(&self) -> &Key<PublicParts, UnspecifiedRole> {
        &self.public
    }

    fn decrypt(
        &mut self,
        ciphertext: &mpi::Ciphertext,
        plaintext_len: Option<usize>,
    ) -> sequoia_openpgp::Result<SessionKey> {
        let r = self.token.decrypt(
            &self.public,
            ciphertext,
            plaintext_len,
            self.secret.as_ref().map(|s| s.as_str()),
        );
        r.map_err(|e| {
            self.last_error = Some(e.clone());
            anyhow::Error::new(e)
        })
    }
}

/// The signing key of an own key: unlocked software key, or an agent.
enum OwnSigner<'a> {
    Pair(KeyPair),
    Token(TokenKey<'a>),
}

impl CryptoSigner for OwnSigner<'_> {
    fn public(&self) -> &Key<PublicParts, UnspecifiedRole> {
        match self {
            Self::Pair(p) => CryptoSigner::public(p),
            Self::Token(t) => CryptoSigner::public(t),
        }
    }

    fn sign(
        &mut self,
        hash: HashAlgorithm,
        digest: &[u8],
    ) -> sequoia_openpgp::Result<mpi::Signature> {
        match self {
            Self::Pair(p) => p.sign(hash, digest),
            Self::Token(t) => t.sign(hash, digest),
        }
    }
}

fn unlock(
    key: Key<sequoia_openpgp::packet::key::SecretParts, UnspecifiedRole>,
    owner: &str,
    env: &Env,
) -> Result<KeyPair, Error> {
    let key = if key.secret().is_encrypted() {
        let pw = env
            .secrets
            .secret(owner)
            .ok_or_else(|| Error::NeedSecret(owner.into(), SecretKind::Passphrase))?;
        crate::policy::decrypt_secret(key, pw.as_str())
            .map_err(|_| Error::NeedSecret(owner.into(), SecretKind::Passphrase))?
    } else {
        key
    };
    key.into_keypair().map_err(|_| Error::Failed)
}

/// Encrypts `plaintext` to `recipients` (public keys; add the own key to read
/// the message later) and signs it with the own key `sign_with` when given.
/// The result is canonical armor.
pub fn encrypt(
    env: &Env,
    plaintext: &str,
    recipients: &[Cert],
    sign_with: Option<&str>,
) -> Result<String, Error> {
    if recipients.is_empty() {
        return Err(Error::NoRecipients);
    }
    if plaintext.len() > MAX_PLAINTEXT {
        return Err(Error::TooLarge);
    }
    let p = policy();
    let mut chosen = Vec::new();
    for cert in recipients {
        let fp = fp_hex(&cert.fingerprint());
        let vc = cert
            .with_policy(&p, env.now)
            .map_err(|_| Error::NoEncryptionKey(fp.clone()))?;
        if matches!(vc.revocation_status(), RevocationStatus::Revoked(_)) {
            return Err(Error::Revoked(fp));
        }
        if vc.alive().is_err() {
            return Err(Error::Expired(fp));
        }
        let ka = vc
            .keys()
            .alive()
            .revoked(false)
            .supported()
            .for_transport_encryption()
            .find(|k| encryption_algorithm_allowed(k.key().parts_as_public().role_as_unspecified()))
            .ok_or_else(|| Error::NoEncryptionKey(fp.clone()))?;
        chosen.push(ka);
    }
    // The signing key: a software key is unlocked here, an agent key does it itself.
    let mut signer: Option<OwnSigner<'_>> = None;
    if let Some(fp) = sign_with {
        let (kind, cert) = env
            .keyring
            .own_cert(fp)
            .ok_or_else(|| Error::UnknownOwnKey(fp.into()))?;
        let vc = cert
            .with_policy(&p, env.now)
            .map_err(|_| Error::NoSigningKey(fp.into()))?;
        let ka = vc
            .keys()
            .alive()
            .revoked(false)
            .supported()
            .for_signing()
            .find(|k| match kind {
                OwnKind::Software => {
                    k.key().has_secret()
                        && secret_algorithm_allowed(k.key().parts_as_public().role_as_unspecified())
                }
                OwnKind::Agent => true,
            })
            .ok_or_else(|| Error::NoSigningKey(fp.into()))?;
        match kind {
            OwnKind::Software => {
                let key = ka
                    .key()
                    .clone()
                    .parts_into_secret()
                    .map_err(|_| Error::NoSecret)?;
                signer = Some(OwnSigner::Pair(unlock(
                    key.role_into_unspecified(),
                    fp,
                    env,
                )?));
            }
            OwnKind::Agent => {
                let token = env.token.ok_or_else(|| Error::Token("no agent".into()))?;
                signer = Some(OwnSigner::Token(TokenKey {
                    token,
                    public: ka.key().parts_as_public().role_as_unspecified().clone(),
                    secret: env.secrets.secret(fp),
                    last_error: None,
                }));
            }
        }
    }
    let mut sink = Vec::new();
    {
        let message = Message::new(&mut sink);
        let message = Armorer::new(message)
            .kind(sequoia_openpgp::armor::Kind::Message)
            .build()
            .map_err(|_| Error::Failed)?;
        let message = Encryptor::for_recipients(
            message,
            chosen
                .iter()
                .cloned()
                .map(sequoia_openpgp::serialize::stream::Recipient::from),
        )
        .build()
        .map_err(|_| Error::Failed)?;
        let message = match signer {
            Some(s) => Signer::new(message, s)
                .map_err(|_| Error::Failed)?
                .build()
                .map_err(|e| signing_error(&e, sign_with.unwrap_or_default()))?,
            None => message,
        };
        let mut message = LiteralWriter::new(message)
            .build()
            .map_err(|_| Error::Failed)?;
        message
            .write_all(plaintext.as_bytes())
            .map_err(|e| signing_error(&anyhow::Error::new(e), sign_with.unwrap_or_default()))?;
        message
            .finalize()
            .map_err(|e| signing_error(&e, sign_with.unwrap_or_default()))?;
    }
    let text = String::from_utf8(sink).map_err(|_| Error::Failed)?;
    // The result is parsed by the receiver's detector: keep it inside its limits.
    match armor::find(&text).as_slice() {
        [b] if matches!(b.armor, armor::Armor::Text(_)) => {}
        _ => return Err(Error::TooLarge),
    }
    Ok(text)
}

/// Maps a failure while signing back to the secret that was missing.
fn signing_error(e: &anyhow::Error, fp: &str) -> Error {
    match e.chain().find_map(|c| c.downcast_ref::<Error>().cloned()) {
        // A token does not know the fingerprint of the key it works for.
        Some(Error::NeedSecret(f, kind)) if f.is_empty() => Error::NeedSecret(fp.into(), kind),
        Some(e) => e,
        None => Error::Failed,
    }
}

// ---- decrypting and verifying ----

enum Fail {
    NoKey,
    /// A key matched, but the message did not open with it (damaged or manipulated).
    Damaged,
    /// The key is on a token and none was offered.
    Token(String),
    Need(String, SecretKind, bool),
}

impl std::fmt::Debug for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("fail")
    }
}
impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("fail")
    }
}
impl std::error::Error for Fail {}

struct Helper<'a> {
    env: &'a Env<'a>,
    certs: Vec<Cert>,
    own: Vec<(OwnKind, Cert)>,
    need: Option<(String, SecretKind, bool)>,
    need_token: Option<String>,
    tried: bool,
    used: Option<String>,
    signature: Signature,
}

impl VerificationHelper for Helper<'_> {
    fn get_certs(&mut self, ids: &[KeyHandle]) -> sequoia_openpgp::Result<Vec<Cert>> {
        Ok(self
            .certs
            .iter()
            .filter(|c| {
                c.keys().any(|k| {
                    ids.iter()
                        .any(|h| h.aliases(KeyHandle::from(k.key().fingerprint())))
                })
            })
            .cloned()
            .collect())
    }

    fn check(&mut self, structure: MessageStructure) -> sequoia_openpgp::Result<()> {
        let mut state = Signature::None;
        let mut good: Option<Signature> = None;
        for layer in structure {
            let MessageLayer::SignatureGroup { results } = layer else {
                continue;
            };
            for r in results {
                match r {
                    Ok(g) => {
                        let cert = g.ka.cert();
                        let fp = fp_hex(&cert.fingerprint());
                        // A key that is revoked now is shown as revoked, whatever the
                        // time of the signature: a revocation is a warning to the reader.
                        if matches!(
                            cert.revocation_status(&policy(), self.env.now),
                            RevocationStatus::Revoked(_)
                        ) {
                            state = worse(state, Signature::Revoked { fingerprint: fp });
                        } else if good.is_none() {
                            let user_id = cert.userids().next().map(|u| {
                                crate::keys::shown_text(&String::from_utf8_lossy(
                                    u.userid().value(),
                                ))
                            });
                            let verified = self.env.keyring.trust_of(&fp) == Some(Trust::Verified);
                            good = Some(Signature::Good {
                                fingerprint: fp,
                                user_id,
                                verified,
                            });
                        }
                    }
                    Err(e) => state = worse(state, bad_state(&e, self.env.now)),
                }
            }
        }
        // A bad signature is never hidden by a good one beside it.
        self.signature = match (state, good) {
            (Signature::Bad, _) => Signature::Bad,
            (_, Some(g)) => g,
            (s, None) => s,
        };
        Ok(())
    }
}

fn rank(s: &Signature) -> u8 {
    match s {
        Signature::None => 0,
        Signature::UnknownKey { .. } => 1,
        Signature::Expired { .. } => 2,
        Signature::Revoked { .. } => 3,
        Signature::Weak => 4,
        Signature::Bad | Signature::Good { .. } => 5,
    }
}

fn worse(a: Signature, b: Signature) -> Signature {
    if rank(&b) > rank(&a) { b } else { a }
}

fn bad_state(e: &VerificationError, now: SystemTime) -> Signature {
    let p = policy();
    match e {
        VerificationError::MissingKey { sig } => Signature::UnknownKey {
            key_id: sig
                .get_issuers()
                .first()
                .map_or_default(sequoia_openpgp::KeyHandle::to_hex),
        },
        VerificationError::UnboundKey { .. } | VerificationError::BadKey { .. } => {
            let cert = match e {
                VerificationError::UnboundKey { cert, .. } => (*cert).clone(),
                VerificationError::BadKey { ka, .. } => ka.cert().clone(),
                _ => unreachable!(),
            };
            let fp = fp_hex(&cert.fingerprint());
            if matches!(
                cert.revocation_status(&p, now),
                RevocationStatus::Revoked(_)
            ) {
                Signature::Revoked { fingerprint: fp }
            } else if cert
                .with_policy(&p, now)
                .is_ok_and(|vc| vc.alive().is_err())
            {
                Signature::Expired { fingerprint: fp }
            } else {
                Signature::Bad
            }
        }
        VerificationError::BadSignature { error, .. } => {
            // A hash the policy refuses is "weak", not "forged".
            let text = format!("{error:#}").to_lowercase();
            if text.contains("polic") || text.contains("not accepted") || text.contains("rejected")
            {
                Signature::Weak
            } else {
                Signature::Bad
            }
        }
        _ => Signature::Bad,
    }
}

/// How many recipient entries of one message are tried against the own keys.
const MAX_PKESK_TRIED: usize = 32;

impl DecryptionHelper for Helper<'_> {
    fn decrypt(
        &mut self,
        pkesks: &[PKESK],
        _skesks: &[SKESK],
        sym_algo: Option<SymmetricAlgorithm>,
        decrypt: &mut dyn FnMut(Option<SymmetricAlgorithm>, &SessionKey) -> bool,
    ) -> sequoia_openpgp::Result<Option<Cert>> {
        // Passwords are not offered: only keys decrypt. A message names a recipient key once
        // per recipient; thousands of them would cost one passphrase derivation each, so the
        // count that is tried is bounded.
        for pkesk in pkesks.iter().take(MAX_PKESK_TRIED) {
            for (kind, cert) in &self.own {
                let owner = fp_hex(&cert.fingerprint());
                for ka in cert.keys() {
                    let handle = KeyHandle::from(ka.key().fingerprint());
                    let wanted = match pkesk.recipient() {
                        Some(r) => r.aliases(&handle),
                        None => true,
                    };
                    if !wanted {
                        continue;
                    }
                    let public = ka.key().parts_as_public().role_as_unspecified().clone();
                    let session = match kind {
                        OwnKind::Software => {
                            let Ok(secret) = ka.key().clone().parts_into_secret() else {
                                continue;
                            };
                            if !secret_algorithm_allowed(&public) {
                                continue;
                            }
                            let supplied = self.env.secrets.secret(&owner);
                            let key = if secret.secret().is_encrypted() {
                                let Some(pw) = supplied else {
                                    self.need =
                                        Some((owner.clone(), SecretKind::Passphrase, false));
                                    continue;
                                };
                                if let Ok(k) = crate::policy::decrypt_secret(
                                    secret.role_into_unspecified(),
                                    pw.as_str(),
                                ) {
                                    k
                                } else {
                                    self.need = Some((owner.clone(), SecretKind::Passphrase, true));
                                    continue;
                                }
                            } else {
                                secret.role_into_unspecified()
                            };
                            let Ok(mut pair) = key.into_keypair() else {
                                continue;
                            };
                            self.tried = true;
                            pkesk.decrypt(&mut pair, sym_algo)
                        }
                        OwnKind::Agent => {
                            let Some(token) = self.env.token else {
                                self.need_token = Some(owner.clone());
                                continue;
                            };
                            let mut tk = TokenKey {
                                token,
                                public,
                                secret: self.env.secrets.secret(&owner),
                                last_error: None,
                            };
                            self.tried = true;
                            let got = pkesk.decrypt(&mut tk, sym_algo);
                            if got.is_none()
                                && let Some(Error::NeedSecret(_, kind)) = &tk.last_error
                            {
                                self.need = Some((owner.clone(), *kind, tk.secret.is_some()));
                            }
                            got
                        }
                    };
                    if let Some((algo, sk)) = session
                        && decrypt(algo, &sk)
                    {
                        self.used = Some(owner);
                        return Ok(Some(cert.clone()));
                    }
                }
            }
        }
        Err(anyhow!(match self.need.take() {
            Some((fp, kind, wrong)) => Fail::Need(fp, kind, wrong),
            None if self.need_token.is_some() =>
                Fail::Token(self.need_token.take().unwrap_or_default()),
            None if self.tried => Fail::Damaged,
            None => Fail::NoKey,
        }))
    }
}

/// Reads one armored message (canonical armor from [`armor::find`]).
pub fn decrypt(env: &Env, armored: &str) -> Outcome {
    let p = policy();
    let helper = Helper {
        env,
        certs: env.keyring.all_public(),
        own: env.keyring.own_certs(),
        need: None,
        need_token: None,
        tried: false,
        used: None,
        signature: Signature::None,
    };
    let Ok(builder) = DecryptorBuilder::from_bytes(armored.as_bytes()) else {
        return Outcome::Invalid;
    };
    // An explicit time turns off the clock skew tolerance of the library: a signature made by a
    // clock a few seconds ahead (or a second after `env.now`) would read as forged. Its default
    // tolerance is kept (the library uses this time only for the signature's own time checks).
    let time = env.now + sequoia_openpgp::packet::signature::subpacket::CLOCK_SKEW_TOLERANCE;
    let mut d = match builder.with_policy(&p, Some(time), helper) {
        Ok(d) => d,
        Err(e) => return failure(&e),
    };
    let mut buf = Zeroizing::new(Vec::new());
    let mut limited = (&mut d).take(MAX_PLAINTEXT as u64 + 1);
    let read = limited.read_to_end(&mut buf);
    if buf.len() > MAX_PLAINTEXT {
        return Outcome::TooLarge;
    }
    if read.is_err() {
        return Outcome::Invalid;
    }
    let helper = d.into_helper();
    // A message that was only signed (or plain) is read by the same decryptor; it is not an
    // encrypted message, and it must not be shown as one.
    if helper.used.is_none() {
        return Outcome::Invalid;
    }
    let Ok(text) = String::from_utf8(std::mem::take(&mut *buf)) else {
        return Outcome::NotText;
    };
    Outcome::Decrypted(Decrypted {
        text: Zeroizing::new(text),
        signature: helper.signature,
        key: helper.used.unwrap_or_default(),
    })
}

fn failure(e: &anyhow::Error) -> Outcome {
    match e.chain().find_map(|c| c.downcast_ref::<Fail>()) {
        Some(Fail::Need(fingerprint, kind, wrong)) => Outcome::NeedSecret {
            fingerprint: fingerprint.clone(),
            kind: *kind,
            wrong: *wrong,
        },
        Some(Fail::NoKey) => Outcome::NoKey,
        Some(Fail::Damaged) => Outcome::Invalid,
        Some(Fail::Token(fingerprint)) => Outcome::NeedToken {
            fingerprint: fingerprint.clone(),
        },
        None => Outcome::Invalid,
    }
}
