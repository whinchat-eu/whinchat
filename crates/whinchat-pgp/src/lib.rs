#![allow(clippy::doc_markdown)] // OpenPGP, GnuPG and key names read better without backticks
//! OpenPGP messages for Whinchat (experimental).
//!
//! A message is encrypted here, before a backend sees it, and decrypted here,
//! after a backend delivered it: the backends carry armored text and never see
//! plaintext or keys. See `docs/pgp.md`.

pub mod agent;
pub mod armor;
pub mod discovery;
pub mod engine;
pub mod error;
pub mod keyring;
pub mod keys;
pub mod payload;
pub mod policy;

pub use error::{Error, SecretKind};
/// A public or secret key, for the interface to hand from a lookup to the key list.
pub use sequoia_openpgp::Cert;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

#[cfg(test)]
mod tests;
