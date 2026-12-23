// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The TLS the backends make their connections with, and what a real
//! connection negotiated.
//!
//! # Stack
//!
//! rustls with the aws-lc-rs provider. Its default key-exchange list starts
//! with the post-quantum hybrid X25519MLKEM768 ([`HYBRID_GROUP`]) and sends it
//! as the first key share; the classical groups follow, so servers without
//! ML-KEM still work. TLS 1.3 is preferred, TLS 1.2 is the lowest version
//! (rustls does not implement anything older). The server certificate is
//! checked against the system's trust store (`rustls-platform-verifier`:
//! `rustls-native-certs` on Linux, so a corporate CA that the administrator
//! installed applies) and the host name. There is no switch to turn the
//! verification off.
//!
//! # What was negotiated
//!
//! reqwest hides the TLS session of a connection, so the provider is wrapped
//! ([`install_default`]): the key-exchange groups report the group and the
//! protocol version they complete to the connection's [`observed`] scope.
//! A connector layer runs the inner connector inside that scope and gets the
//! [`Handshake`] of the connection it just opened, before any request data is
//! written. A connection made with [`client_config`] directly (the WebSocket)
//! is read with [`handshake_of`].

use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::{
    ActiveKeyExchange, CompletedKeyExchange, CryptoProvider, SharedSecret, SupportedKxGroup,
};
use rustls::ffdhe_groups::FfdheGroup;
use rustls::pki_types::CertificateDer;
use rustls::{
    ClientConfig, CommonState, Error, NamedGroup, ProtocolVersion, SupportedProtocolVersion,
};
use rustls_platform_verifier::Verifier;

/// The post-quantum hybrid key exchange (ML-KEM-768 with X25519, the IETF's
/// `X25519MLKEM768`, code point 0x11EC).
pub const HYBRID_GROUP: &str = "X25519MLKEM768";

/// What a connection's TLS handshake settled on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handshake {
    /// "TLS 1.3" or "TLS 1.2".
    pub version: String,
    /// The key-exchange group ("X25519MLKEM768", "X25519", "secp256r1").
    pub group: String,
    /// The cipher suite ("`TLS13_AES_256_GCM_SHA384`"); only known for
    /// connections read with [`handshake_of`].
    pub cipher: Option<String>,
}

impl Handshake {
    /// Whether the key exchange was post-quantum (a hybrid with ML-KEM, or
    /// ML-KEM alone).
    pub fn post_quantum(&self) -> bool {
        self.group.to_ascii_uppercase().contains("MLKEM")
    }
}

impl std::fmt::Display for Handshake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.version, self.group)?;
        match &self.cipher {
            Some(c) => write!(f, " {c}"),
            None => Ok(()),
        }
    }
}

fn version_label(v: ProtocolVersion) -> String {
    match v {
        ProtocolVersion::TLSv1_3 => "TLS 1.3".to_string(),
        ProtocolVersion::TLSv1_2 => "TLS 1.2".to_string(),
        other => format!("{other:?}"),
    }
}

/// What the finished handshake of a client connection negotiated, read from
/// the rustls connection itself (`None` while it is not finished).
pub fn handshake_of(conn: &CommonState) -> Option<Handshake> {
    Some(Handshake {
        version: version_label(conn.protocol_version()?),
        group: format!("{:?}", conn.negotiated_key_exchange_group()?.name()),
        cipher: conn
            .negotiated_cipher_suite()
            .map(|s| format!("{:?}", s.suite())),
    })
}

tokio::task_local! {
    static SLOT: Arc<Mutex<Option<Handshake>>>;
}

/// Runs `f` and returns what the last TLS handshake made inside it
/// negotiated (the origin's, when a proxy's own TLS came first). `None`:
/// no handshake happened (not TLS), or it was not seen (the wrapped
/// provider is not the process default, see [`install_default`]).
///
/// The handshake has to run in the task that polls `f`: a connector that
/// hands it to a task of its own is not seen.
pub async fn observed<F: Future>(f: F) -> (F::Output, Option<Handshake>) {
    let slot = Arc::new(Mutex::new(None));
    let out = SLOT.scope(Arc::clone(&slot), f).await;
    let seen = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    (out, seen)
}

fn note(group: NamedGroup, version: ProtocolVersion) {
    let _ = SLOT.try_with(|slot| {
        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(Handshake {
            version: version_label(version),
            group: format!("{group:?}"),
            cipher: None,
        });
    });
}

/// A key exchange that reports the group it completes with.
struct Active(Box<dyn ActiveKeyExchange>);

impl ActiveKeyExchange for Active {
    fn complete(self: Box<Self>, peer_pub_key: &[u8]) -> Result<SharedSecret, Error> {
        let group = self.0.group();
        let secret = self.0.complete(peer_pub_key)?;
        // (`complete` is the TLS 1.3 path; TLS 1.2 goes through the next one.)
        note(group, ProtocolVersion::TLSv1_3);
        Ok(secret)
    }

    fn complete_for_tls_version(
        self: Box<Self>,
        peer_pub_key: &[u8],
        tls_version: &SupportedProtocolVersion,
    ) -> Result<SharedSecret, Error> {
        let group = self.0.group();
        let secret = self.0.complete_for_tls_version(peer_pub_key, tls_version)?;
        note(group, tls_version.version);
        Ok(secret)
    }

    fn hybrid_component(&self) -> Option<(NamedGroup, &[u8])> {
        self.0.hybrid_component()
    }

    fn complete_hybrid_component(
        self: Box<Self>,
        peer_pub_key: &[u8],
    ) -> Result<SharedSecret, Error> {
        // The server chose the classical half of the hybrid.
        let group = self.0.hybrid_component().map(|(g, _)| g);
        let secret = self.0.complete_hybrid_component(peer_pub_key)?;
        if let Some(group) = group {
            note(group, ProtocolVersion::TLSv1_3);
        }
        Ok(secret)
    }

    fn pub_key(&self) -> &[u8] {
        self.0.pub_key()
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        self.0.ffdhe_group()
    }

    fn group(&self) -> NamedGroup {
        self.0.group()
    }
}

#[derive(Debug)]
struct Group(&'static dyn SupportedKxGroup);

impl SupportedKxGroup for Group {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        Ok(Box::new(Active(self.0.start()?)))
    }

    fn start_and_complete(&self, peer_pub_key: &[u8]) -> Result<CompletedKeyExchange, Error> {
        self.0.start_and_complete(peer_pub_key)
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        self.0.ffdhe_group()
    }

    fn name(&self) -> NamedGroup {
        self.0.name()
    }

    fn fips(&self) -> bool {
        self.0.fips()
    }

    fn usable_for_version(&self, version: ProtocolVersion) -> bool {
        self.0.usable_for_version(version)
    }
}

/// aws-lc-rs' default provider (X25519MLKEM768 first) with each key-exchange
/// group reporting to [`observed`].
pub fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER
        .get_or_init(|| {
            let mut p = rustls::crypto::aws_lc_rs::default_provider();
            // (Leaked once: the provider lives as long as the process.)
            p.kx_groups = p
                .kx_groups
                .iter()
                .map(|g| &*Box::leak(Box::new(Group(*g))) as &'static dyn SupportedKxGroup)
                .collect();
            Arc::new(p)
        })
        .clone()
}

/// Makes [`provider`] the process's rustls default, which reqwest builds its
/// TLS from. Call it before the first HTTP client is built. Returns whether
/// the default is ours: when another provider got there first the handshakes
/// are not seen by [`observed`], and callers that depend on them must refuse.
pub fn install_default() -> bool {
    let _ = CryptoProvider::clone(&provider()).install_default();
    // (The installed copy shares our leaked groups.)
    CryptoProvider::get_default()
        .is_some_and(|d| std::ptr::addr_eq(d.kx_groups[0], provider().kx_groups[0]))
}

/// The DER of the first certificate in `pem` (a root certificate for a
/// private authority, or a test's); `None` when there is none.
pub fn pem_to_der(pem: &[u8]) -> Option<Vec<u8>> {
    use rustls::pki_types::pem::PemObject;
    CertificateDer::from_pem_slice(pem)
        .ok()
        .map(|c| c.as_ref().to_vec())
}

/// A rustls client configuration for connections made directly (the
/// WebSocket): [`provider`], TLS 1.2 and 1.3, the system's trust store plus
/// `extra_roots` (DER; private authorities and tests), no client
/// certificate, no ALPN.
pub fn client_config(extra_roots: &[Vec<u8>]) -> Result<Arc<ClientConfig>, String> {
    let provider = provider();
    // (The roots of the own CA setting come with every client, besides the caller's.)
    let roots = extra_roots
        .iter()
        .cloned()
        .chain(netconf::extra_roots())
        .map(CertificateDer::from)
        .collect::<Vec<_>>();
    let verifier: Arc<dyn ServerCertVerifier> = Arc::new(
        Verifier::new_with_extra_roots(roots, Arc::clone(&provider))
            .map_err(|e| format!("The system's trust store could not be read: {e}"))?,
    );
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS setup: {e}"))?
        // (The verifier is the platform's: certificate chain and host name.)
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

pub mod netconf;
pub mod route;

#[cfg(feature = "test-server")]
pub mod test_server;

#[cfg(feature = "test-server")]
pub mod test_faults;

#[cfg(test)]
mod netconf_tests;
#[cfg(test)]
mod route_tests;
#[cfg(test)]
mod tests;
