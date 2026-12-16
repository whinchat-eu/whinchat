// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A local TLS server for tests (feature `test-server`, never in a release):
//! a certificate authority that signs a certificate for whatever name a
//! client asks for (SNI), and server configurations that offer only the
//! post-quantum hybrid, only classical groups, or only TLS 1.2.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ServerConfig, version};

/// The test's certificate authority.
pub struct Authority {
    ca_der: Vec<u8>,
    ca_pem: String,
    issuer: Issuer<'static, KeyPair>,
    issued: Mutex<HashMap<String, Arc<CertifiedKey>>>,
}

impl std::fmt::Debug for Authority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Authority")
    }
}

impl Authority {
    pub fn new() -> Arc<Self> {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "Whinchat test authority");
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let key = KeyPair::generate().unwrap();
        let ca = params.self_signed(&key).unwrap();
        Arc::new(Self {
            ca_der: ca.der().to_vec(),
            ca_pem: ca.pem(),
            issuer: Issuer::new(params, key),
            issued: Mutex::new(HashMap::new()),
        })
    }

    /// The authority's certificate, DER.
    pub fn ca_der(&self) -> Vec<u8> {
        self.ca_der.clone()
    }

    /// The authority's certificate, PEM.
    pub fn ca_pem(&self) -> String {
        self.ca_pem.clone()
    }

    /// A certificate valid for `names` (DNS names or IP addresses).
    fn leaf(&self, names: &[&str]) -> Arc<CertifiedKey> {
        let host = names.join(",");
        let mut issued = self.issued.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(k) = issued.get(&host) {
            return k.clone();
        }
        let params =
            CertificateParams::new(names.iter().map(ToString::to_string).collect::<Vec<_>>())
                .unwrap();
        let key = KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &self.issuer).unwrap();
        let signing = aws_lc_rs::default_provider()
            .key_provider
            .load_private_key(PrivateKeyDer::from(PrivatePkcs8KeyDer::from(
                key.serialize_der(),
            )))
            .unwrap();
        let k = Arc::new(CertifiedKey::new(
            vec![CertificateDer::from(cert.der().to_vec())],
            signing,
        ));
        issued.insert(host, k.clone());
        k
    }
}

impl ResolvesServerCert for Authority {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        // (A client that connects to an address sends no name.)
        Some(match hello.server_name() {
            Some(name) => self.leaf(&[name]),
            None => self.leaf(&["localhost", "127.0.0.1"]),
        })
    }
}

/// Which key exchange and TLS versions a test server offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// aws-lc-rs' defaults: the hybrid, then the classical groups; TLS 1.3 and 1.2.
    Everything,
    /// Only X25519MLKEM768: a classical-only client cannot connect.
    HybridOnly,
    /// Only X25519 and the NIST curves: no post-quantum group.
    ClassicalOnly,
    /// Classical groups and TLS 1.2 only.
    Tls12Only,
}

/// A server configuration that always presents one certificate, valid for
/// `names` only, whatever name the client asks for (a name mismatch).
pub fn server_config_for(authority: &Arc<Authority>, names: &[&str]) -> Arc<ServerConfig> {
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Fixed(authority.leaf(names))));
    Arc::new(config)
}

#[derive(Debug)]
struct Fixed(Arc<CertifiedKey>);

impl ResolvesServerCert for Fixed {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

/// A server configuration for `offer` with `authority`'s certificates.
pub fn server_config(authority: &Arc<Authority>, offer: Offer) -> Arc<ServerConfig> {
    let mut provider: CryptoProvider = aws_lc_rs::default_provider();
    match offer {
        Offer::Everything => {}
        Offer::HybridOnly => provider.kx_groups = vec![aws_lc_rs::kx_group::X25519MLKEM768],
        Offer::ClassicalOnly | Offer::Tls12Only => {
            provider.kx_groups = vec![
                aws_lc_rs::kx_group::X25519,
                aws_lc_rs::kx_group::SECP256R1,
                aws_lc_rs::kx_group::SECP384R1,
            ];
        }
    }
    let versions: &[&rustls::SupportedProtocolVersion] = if offer == Offer::Tls12Only {
        &[&version::TLS12]
    } else {
        &[&version::TLS13, &version::TLS12]
    };
    let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(authority.clone());
    Arc::new(config)
}
pub use rustls;
