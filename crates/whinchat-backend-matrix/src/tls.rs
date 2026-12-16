// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the TLS handshake with the homeserver negotiated.
//!
//! The SDK's HTTP client (reqwest on rustls with aws-lc-rs, TLS 1.2 at least,
//! the system's trust store plus the roots of the test or the organisation)
//! does not report the TLS session of a request. So [`probe`] makes one
//! handshake of its own the same way (the same provider, the same verifier)
//! and reads version and key-exchange group from the finished rustls
//! connection. The probe is the only part that looks at the group; it is
//! cached by the caller. When the shared `whinchat-tls` crate is merged the
//! probe can use its `client_config` and `handshake_of` instead.

use std::sync::Arc;
use std::time::Duration;

use rustls::ClientConfig;
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls_platform_verifier::Verifier;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Version and key-exchange group of an established connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handshake {
    /// "TLS 1.3" or "TLS 1.2".
    pub version: String,
    /// The group, for example "X25519MLKEM768"; empty when unknown.
    pub group: String,
}

impl Handshake {
    pub fn post_quantum(&self) -> bool {
        self.group.to_ascii_uppercase().contains("MLKEM")
    }
}

/// The rustls configuration of the probe: aws-lc-rs (the hybrid group first),
/// TLS 1.2 and 1.3, the system's roots plus `extra_roots` (DER).
fn config(extra_roots: &[Vec<u8>]) -> Result<ClientConfig, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let roots = extra_roots
        .iter()
        .map(|d| CertificateDer::from(d.clone()))
        .collect::<Vec<_>>();
    let verifier: Arc<dyn ServerCertVerifier> = Arc::new(
        Verifier::new_with_extra_roots(roots, Arc::clone(&provider))
            .map_err(|e| format!("The trust store could not be read: {e}"))?,
    );
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS setup: {e}"))?
        .dangerous() // the verifier is the platform's: chain and host name
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth())
}

/// One TLS handshake with `host:port`, checked against the system's trust
/// store plus `extra_roots`.
pub async fn probe(host: &str, port: u16, extra_roots: &[Vec<u8>]) -> Result<Handshake, String> {
    let connector = TlsConnector::from(Arc::new(config(extra_roots)?));
    let name = ServerName::try_from(host.to_string()).map_err(|_| "The host name is invalid")?;
    // "localhost" may resolve to ::1 first while the server listens on IPv4.
    let addrs = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| e.to_string())?;
    let mut tcp = None;
    for a in addrs {
        if let Ok(Ok(s)) = timeout(PROBE_TIMEOUT, TcpStream::connect(a)).await {
            tcp = Some(s);
            break;
        }
    }
    let tcp = tcp.ok_or("no address could be reached")?;
    let tls = timeout(PROBE_TIMEOUT, connector.connect(name, tcp))
        .await
        .map_err(|_| "TLS handshake timed out".to_string())?
        .map_err(|e| format!("TLS handshake failed: {e}"))?;
    let conn = tls.get_ref().1;
    let version = match conn.protocol_version() {
        Some(rustls::ProtocolVersion::TLSv1_3) => "TLS 1.3".to_string(),
        Some(rustls::ProtocolVersion::TLSv1_2) => "TLS 1.2".to_string(),
        Some(other) => format!("{other:?}"),
        None => return Err("no TLS version was negotiated".into()),
    };
    let group = conn
        .negotiated_key_exchange_group()
        .map_or_else(String::new, |g| format!("{:?}", g.name()));
    Ok(Handshake { version, group })
}

/// Whether the proxy settings in `get` (environment lookups) send requests
/// to the https server `host` through a proxy: `HTTPS_PROXY` or
/// `ALL_PROXY` (either case) is set and `NO_PROXY` does not name the host.
/// A `NO_PROXY` entry that is not a host name or domain (a CIDR range) is
/// not understood, so the proxy then counts as applying. Platform proxy
/// settings (macOS, Windows) are not read here.
pub fn proxy_applies(get: &dyn Fn(&str) -> Option<String>, host: &str) -> bool {
    let set = |k: &str| get(k).is_some_and(|v| !v.trim().is_empty());
    if !["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .into_iter()
        .any(set)
    {
        return false;
    }
    let host = host.to_ascii_lowercase();
    let no_proxy = get("NO_PROXY")
        .or_else(|| get("no_proxy"))
        .unwrap_or_default();
    !no_proxy
        .split(',')
        .map(|e| e.trim().to_ascii_lowercase())
        .any(|e| {
            let e = e.trim_start_matches("*.").trim_start_matches('.');
            e == "*" || (!e.is_empty() && (host == e || host.ends_with(&format!(".{e}"))))
        })
}

#[cfg(test)]
mod tests {
    use super::{Handshake, probe, proxy_applies};
    use std::collections::HashMap;
    use std::sync::Arc;

    use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair, KeyUsagePurpose};
    use rustls::ServerConfig;
    use rustls::crypto::aws_lc_rs;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    /// A TLS server on 127.0.0.1 with a certificate for `localhost` from its
    /// own authority; returns the port and the authority's certificate (DER).
    /// `groups` limits the key exchange the server offers (`None`: all).
    async fn server(
        groups: Option<Vec<&'static dyn rustls::crypto::SupportedKxGroup>>,
    ) -> (u16, Vec<u8>) {
        let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let ca_key = KeyPair::generate().unwrap();
        let ca_cert = ca.self_signed(&ca_key).unwrap();
        let issuer = Issuer::new(ca, ca_key);
        let key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec!["localhost".to_string()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();
        let mut provider = aws_lc_rs::default_provider();
        if let Some(g) = groups {
            provider.kx_groups = g;
        }
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(leaf.der().to_vec())],
                PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der())),
            )
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let _ = acceptor.accept(tcp).await;
                });
            }
        });
        (port, ca_cert.der().to_vec())
    }

    #[tokio::test]
    async fn the_probe_reports_the_post_quantum_hybrid() {
        let (port, ca) = server(None).await;
        let hs = probe("localhost", port, &[ca]).await.unwrap();
        assert_eq!(hs.version, "TLS 1.3");
        assert_eq!(hs.group, "X25519MLKEM768");
        assert!(hs.post_quantum());
    }

    #[tokio::test]
    async fn the_probe_reports_a_classical_group_as_not_post_quantum() {
        let (port, ca) = server(Some(vec![aws_lc_rs::kx_group::X25519])).await;
        let hs = probe("localhost", port, &[ca]).await.unwrap();
        assert_eq!(
            hs,
            Handshake {
                version: "TLS 1.3".into(),
                group: "X25519".into()
            }
        );
        assert!(!hs.post_quantum());
    }

    #[tokio::test]
    async fn the_probe_refuses_a_certificate_nobody_trusts() {
        let (port, _ca) = server(None).await;
        assert!(probe("localhost", port, &[]).await.is_err());
    }

    fn applies(env: &[(&str, &str)], host: &str) -> bool {
        let m: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        proxy_applies(&|k| m.get(k).cloned(), host)
    }

    #[test]
    fn a_proxy_applies_unless_no_proxy_names_the_host() {
        assert!(!applies(&[], "matrix.example.invalid"));
        assert!(!applies(&[("HTTPS_PROXY", "  ")], "matrix.example.invalid"));
        assert!(applies(
            &[("https_proxy", "http://p.invalid:3128")],
            "matrix.example.invalid"
        ));
        assert!(applies(
            &[("ALL_PROXY", "socks5://p.invalid:9050")],
            "matrix.example.invalid"
        ));
        let p = ("HTTPS_PROXY", "http://p.invalid:3128");
        assert!(!applies(
            &[p, ("NO_PROXY", "example.invalid")],
            "matrix.example.invalid"
        ));
        assert!(!applies(
            &[p, ("no_proxy", "a.invalid, .example.invalid")],
            "matrix.example.invalid"
        ));
        assert!(!applies(&[p, ("NO_PROXY", "*")], "matrix.example.invalid"));
        assert!(applies(
            &[p, ("NO_PROXY", "other.invalid")],
            "matrix.example.invalid"
        ));
        assert!(applies(
            &[p, ("NO_PROXY", "ple.invalid")],
            "matrix.example.invalid"
        ));
        assert!(applies(&[p, ("NO_PROXY", "10.0.0.0/8")], "10.1.2.3"));
    }
}
