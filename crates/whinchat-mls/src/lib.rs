#![allow(clippy::doc_markdown)] // names such as OpenMLS and RustCrypto are not code
//! Whinchat-to-Whinchat encryption with MLS (RFC 9420), EXPERIMENTAL and not externally
//! audited. One-to-one sessions carried as ordinary chat messages; see `docs/mls.md`.
//!
//! OpenMLS does the cryptography (pure-Rust RustCrypto provider). This crate adds the text
//! form of the messages (`wire`) and the session state machine (`session`); it does no I/O.

pub mod session;
pub mod wire;

pub use session::{
    Broken, Error, Event, Identity, MAX_PLAINTEXT, Phase, Session, Unreadable, safety_number,
};

#[cfg(test)]
mod tests;
