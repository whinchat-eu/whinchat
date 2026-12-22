//! The errors of this crate. Texts name no key and no message content; the
//! interface maps each variant to a translated sentence.

use std::fmt;

/// What a secret is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    /// The passphrase of a secret key in a file.
    Passphrase,
    /// The PIN of a token, or the passphrase of a key in the GnuPG agent.
    Pin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Nothing was given.
    Empty,
    /// More data than the limits allow.
    TooLarge,
    /// More keys in one import than the limit allows.
    TooMany,
    /// The data does not parse.
    Malformed,
    /// A secret key of an algorithm this program does not use (see `docs/pgp.md`).
    UnsupportedSecret,
    /// No key without secret material was expected / the key has none.
    NoSecret,
    /// An unknown or unusable public key algorithm of a recipient.
    UnsupportedRecipient(String),
    NoRecipients,
    /// A recipient that is not in the key list.
    UnknownRecipient(String),
    /// The recipient's key is expired.
    Expired(String),
    /// The recipient's key is revoked.
    Revoked(String),
    /// The recipient's key cannot encrypt.
    NoEncryptionKey(String),
    /// The recipient's key is blocked by the person.
    Blocked(String),
    /// A different key was seen for this address and waits for the person.
    KeyChangePending(String),
    /// The own key cannot sign.
    NoSigningKey(String),
    /// The own key is not in the key list.
    UnknownOwnKey(String),
    /// A secret is needed for this key.
    NeedSecret(String, SecretKind),
    /// The token or the agent did not do the operation.
    Token(String),
    /// The message is not text (binary literal data) or not valid UTF-8.
    NotText,
    /// A passphrase that is too short for a new key or a backup.
    WeakPassphrase,
    /// Anything else; no detail on purpose.
    Failed,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("nothing to read"),
            Self::TooLarge => f.write_str("too large"),
            Self::TooMany => f.write_str("too many keys"),
            Self::Malformed => f.write_str("malformed data"),
            Self::UnsupportedSecret => f.write_str("secret key algorithm not supported"),
            Self::NoSecret => f.write_str("no secret key"),
            Self::UnsupportedRecipient(_) => f.write_str("recipient key algorithm not supported"),
            Self::NoRecipients => f.write_str("no recipient"),
            Self::UnknownRecipient(_) => f.write_str("unknown recipient"),
            Self::Expired(_) => f.write_str("key expired"),
            Self::Revoked(_) => f.write_str("key revoked"),
            Self::NoEncryptionKey(_) => f.write_str("no encryption key"),
            Self::Blocked(_) => f.write_str("key blocked"),
            Self::KeyChangePending(_) => f.write_str("key change waits for confirmation"),
            Self::NoSigningKey(_) => f.write_str("no signing key"),
            Self::UnknownOwnKey(_) => f.write_str("unknown own key"),
            Self::NeedSecret(..) => f.write_str("secret needed"),
            Self::Token(_) => f.write_str("token operation failed"),
            Self::NotText => f.write_str("not text"),
            Self::WeakPassphrase => f.write_str("passphrase too short"),
            Self::Failed => f.write_str("failed"),
        }
    }
}

impl std::error::Error for Error {}
