//! The cryptography of the engine: pure Rust, no C library.
//!
//! `srtp.rs`, `sha1.rs`, `sha256.rs` and `dtls.rs` are the glue of `str0m-rust-crypto` 0.7.0
//! (Martin Algesten and the str0m authors, MIT OR Apache-2.0) between str0m's crypto traits and
//! `RustCrypto` and `dimpl`, copied here because that crate switches on `dimpl`'s `rcgen` feature,
//! which pulls in a C crypto library (AWS-LC) for one job only: making the self-signed DTLS
//! certificate. `cert.rs` does that job with `RustCrypto` (P-256, ECDSA with SHA-256). Everything
//! else is as upstream, apart from the certificate call in `dtls.rs`. Check upstream again when
//! str0m is updated.

mod cert;
// Upstream's code, copied as it is: it follows its own style, not ours.
#[allow(clippy::pedantic, clippy::style)]
mod dtls;
#[allow(clippy::pedantic, clippy::style)]
mod sha1;
#[allow(clippy::pedantic, clippy::style)]
mod sha256;
#[allow(clippy::pedantic, clippy::style, clippy::collapsible_if)]
mod srtp;

use str0m_proto::crypto::CryptoProvider;

use dtls::RustCryptoDtlsProvider;
use sha1::{RustCryptoSha1HmacProvider, RustCryptoSha1Provider};
use sha256::RustCryptoSha256Provider;
use srtp::RustCryptoSrtpProvider;

/// The crypto provider the engine gives str0m: DTLS 1.2 by `dimpl`, SRTP with AES-128-CM and
/// SHA-1, or AES-GCM, SHA-1 HMAC for STUN, SHA-1 and SHA-256 for fingerprints.
#[must_use]
pub fn provider() -> CryptoProvider {
    static SRTP: RustCryptoSrtpProvider = RustCryptoSrtpProvider;
    static SHA1_HMAC: RustCryptoSha1HmacProvider = RustCryptoSha1HmacProvider;
    static SHA1: RustCryptoSha1Provider = RustCryptoSha1Provider;
    static SHA256: RustCryptoSha256Provider = RustCryptoSha256Provider;
    static DTLS: RustCryptoDtlsProvider = RustCryptoDtlsProvider;

    CryptoProvider {
        srtp_provider: &SRTP,
        sha1_hmac_provider: &SHA1_HMAC,
        sha1_provider: &SHA1,
        sha256_provider: &SHA256,
        dtls_provider: &DTLS,
    }
}
