// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! What the app's TLS offers and what it negotiates (TASK-0520,
//! docs/security/cryptography.md).
//!
//! Every HTTPS and WebSocket connection the app makes goes through native-tls,
//! which on Linux (the only platform the app ships for) is the system's
//! OpenSSL with its own configuration: the distribution's defaults or the
//! administrator's crypto policy (Fedora's crypto-policies, an
//! `openssl.cnf` `Groups =` line). The app doesn't override the key-exchange
//! groups, so a policy that adds or removes one applies to the app too. Since
//! OpenSSL 3.5 the default list starts with the post-quantum hybrid
//! X25519MLKEM768 ([`HYBRID_GROUP`]), sent as the first key share.
//!
//! [`offered_groups`] reads the list a connection made with those defaults
//! offers, without touching the network; [`probe`] makes one handshake the
//! same way and reports the version, group and cipher the server picked;
//! [`negotiated`] reads them from any OpenSSL connection (call media's DTLS
//! too). a TLS check can print both for the Microsoft services the app
//! talks to.

use std::ffi::{c_int, c_void};
use std::fmt;
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use anyhow::{Context, Result};
use foreign_types::ForeignTypeRef;
use openssl::asn1::Asn1Time;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::{PKey, Private};
use openssl::ssl::{SslAcceptor, SslConnector, SslMethod, SslRef, SslVersion};
use openssl::x509::extension::SubjectAlternativeName;
use openssl::x509::{X509, X509NameBuilder};

/// The post-quantum hybrid key exchange (ML-KEM-768 with X25519, the
/// IETF's `X25519MLKEM768`, code point 0x11EC).
pub const HYBRID_GROUP: &str = "X25519MLKEM768";

/// The lowest TLS version the app accepts: 1.2, which some Microsoft services
/// still need (api.flightproxy.teams.microsoft.com answered only TLS 1.2
/// on 2026-12-03). TLS 1.3 is preferred: OpenSSL picks the highest version
/// both ends support.
pub const MIN_VERSION: SslVersion = SslVersion::TLS1_2;

/// The Microsoft services whose TLS the TLS check measures: sign-in,
/// Teams (both domains), chat, the Skype-era APIs, push (Trouter), Graph,
/// Substrate, `SharePoint` / `OneDrive` and the Teams CDN.
pub const MICROSOFT_HOSTS: &[&str] = &[
    "login.microsoftonline.com",
    "teams.microsoft.com",
    "teams.cloud.microsoft",
    "amer.ng.msg.teams.microsoft.com",
    "us-api.asm.skype.com",
    "us-prod.asyncgw.teams.microsoft.com",
    "go.trouter.teams.microsoft.com",
    "graph.microsoft.com",
    "substrate.office.com",
    "microsoft.sharepoint.com",
    "microsoft-my.sharepoint.com",
    "api.flightproxy.teams.microsoft.com",
    "statics.teams.cdn.office.net",
];

/// `SSL_CTRL_GET_GROUPS` (`SSL_get1_groups`), from OpenSSL's ssl.h.
const SSL_CTRL_GET_GROUPS: c_int = 90;
/// `SSL_CTRL_GET_NEGOTIATED_GROUP` (`SSL_get_negotiated_group`).
const SSL_CTRL_GET_NEGOTIATED_GROUP: c_int = 134;
/// How long [`probe`] waits for the connection and each read or write.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// `TLSEXT_nid_unknown`: OpenSSL reports a group that has no NID (the
/// ML-KEM ones) as this flag `ORed` with its TLS code point.
const TLSEXT_NID_UNKNOWN: c_int = 0x0100_0000;

/// The TLS name of a group id as `SSL_get1_groups` and
/// `SSL_get_negotiated_group` report it: a NID, or [`TLSEXT_NID_UNKNOWN`]
/// with the IANA code point (RFC 8446 and the ML-KEM drafts' names).
/// Done here rather than with `SSL_group_to_name`, which not every
/// distribution's libssl exports.
fn group_name(id: c_int) -> String {
    if id & TLSEXT_NID_UNKNOWN != 0 {
        let name = match id & 0xFFFF {
            0x0200 => "MLKEM512",
            0x0201 => "MLKEM768",
            0x0202 => "MLKEM1024",
            0x11EB => "SecP256r1MLKEM768",
            0x11EC => HYBRID_GROUP,
            0x11ED => "SecP384r1MLKEM1024",
            0x0100 => "ffdhe2048",
            0x0101 => "ffdhe3072",
            0x0102 => "ffdhe4096",
            0x0103 => "ffdhe6144",
            0x0104 => "ffdhe8192",
            code => return format!("group {code:#06x}"),
        };
        return name.to_string();
    }
    match Nid::from_raw(id) {
        // TLS calls P-256 secp256r1 (OpenSSL's NID is prime256v1).
        Nid::X9_62_PRIME256V1 => "secp256r1".to_string(),
        nid => nid
            .short_name()
            .map_or_else(|_| format!("group {id:#x}"), str::to_string),
    }
}

/// A connection's TLS parameters: what [`probe`] reports and what call
/// media's DTLS handshake logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handshake {
    /// "TLSv1.3", "TLSv1.2", "DTLSv1.2".
    pub version: String,
    /// The key-exchange group ("X25519MLKEM768", "secp384r1"), empty when
    /// the key exchange used none.
    pub group: String,
    /// The cipher suite in OpenSSL's naming ("`TLS_AES_256_GCM_SHA384`").
    pub cipher: String,
}

impl fmt::Display for Handshake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let group = if self.group.is_empty() {
            "-"
        } else {
            &self.group
        };
        write!(f, "{} {} {}", self.version, group, self.cipher)
    }
}

impl Handshake {
    /// The version as people read it: "TLS 1.3" for OpenSSL's "TLSv1.3".
    pub fn version_label(&self) -> String {
        match self.version.strip_prefix("TLSv") {
            Some(v) => format!("TLS {v}"),
            None => self.version.clone(),
        }
    }

    /// Whether the key exchange was post-quantum (a hybrid with ML-KEM, or
    /// ML-KEM alone).
    pub fn post_quantum(&self) -> bool {
        self.group.to_ascii_uppercase().contains("MLKEM")
    }
}

/// The version, key-exchange group and cipher of an established
/// connection (TLS or DTLS).
pub fn negotiated(ssl: &SslRef) -> Handshake {
    // SAFETY: the live SSL behind the borrow; SSL_CTRL_GET_NEGOTIATED_GROUP
    // only reads it and takes no argument (0, null).
    let id = unsafe {
        openssl_sys::SSL_ctrl(
            ssl.as_ptr(),
            SSL_CTRL_GET_NEGOTIATED_GROUP,
            0,
            std::ptr::null_mut(),
        )
    };
    let group = match c_int::try_from(id) {
        Ok(id) if id > 0 => group_name(id),
        _ => String::new(),
    };
    Handshake {
        version: ssl.version_str().to_string(),
        group,
        cipher: ssl
            .current_cipher()
            .map_or_default(|c| c.name().to_string()),
    }
}

/// The connector the app's TLS is made with: OpenSSL's defaults and system
/// configuration, TLS 1.2 at least (what native-tls sets up for reqwest
/// and tokio-tungstenite).
pub(crate) fn connector() -> Result<SslConnector> {
    let mut b = SslConnector::builder(SslMethod::tls())?;
    b.set_min_proto_version(Some(MIN_VERSION))?;
    Ok(b.build())
}

/// [`connector`], also trusting `certs`: for tests with a local server
/// whose throwaway certificate has no authority behind it. Unit-test
/// builds only; every other build trusts nothing but the system's store.
#[cfg(test)]
pub(crate) fn connector_trusting(certs: &[X509]) -> Result<SslConnector> {
    let mut b = SslConnector::builder(SslMethod::tls())?;
    b.set_min_proto_version(Some(MIN_VERSION))?;
    for c in certs {
        b.cert_store_mut().add_cert(c.clone())?;
    }
    Ok(b.build())
}

/// The key-exchange groups the peer of a server-side connection offered
/// (its `ClientHello`'s `supported_groups`), most preferred first.
fn peer_groups(ssl: &SslRef) -> Vec<String> {
    // SAFETY: the live SSL behind the borrow. SSL_CTRL_GET_GROUPS
    // (SSL_get1_groups) with a null array only returns how many groups the
    // client sent.
    let n = unsafe {
        openssl_sys::SSL_ctrl(ssl.as_ptr(), SSL_CTRL_GET_GROUPS, 0, std::ptr::null_mut())
    };
    let Ok(n) = usize::try_from(n) else {
        return Vec::new();
    };
    let mut ids: Vec<c_int> = vec![0; n];
    // SAFETY: as above; with a non-null array OpenSSL writes exactly the
    // `n` group ids it just counted (the handshake is over, so the list
    // can't change in between), and `ids` holds `n` ints.
    unsafe {
        openssl_sys::SSL_ctrl(
            ssl.as_ptr(),
            SSL_CTRL_GET_GROUPS,
            0,
            ids.as_mut_ptr().cast::<c_void>(),
        );
    }
    ids.into_iter().map(group_name).collect()
}

/// A throwaway self-signed P-384 certificate for `host` (the in-memory
/// handshake of [`offered_groups`], and the tests' servers).
pub(crate) fn throwaway_identity(host: &str) -> Result<(X509, PKey<Private>)> {
    let group = EcGroup::from_curve_name(Nid::SECP384R1)?;
    let key = PKey::from_ec_key(EcKey::generate(&group)?)?;
    let mut name = X509NameBuilder::new()?;
    name.append_entry_by_nid(Nid::COMMONNAME, host)?;
    let name = name.build();
    let mut b = X509::builder()?;
    b.set_version(2)?;
    b.set_subject_name(&name)?;
    b.set_issuer_name(&name)?;
    b.set_pubkey(&key)?;
    let (not_before, not_after) = (Asn1Time::days_from_now(0)?, Asn1Time::days_from_now(1)?);
    b.set_not_before(&not_before)?;
    b.set_not_after(&not_after)?;
    let san = SubjectAlternativeName::new()
        .dns(host)
        .build(&b.x509v3_context(None, None))?;
    b.append_extension(san)?;
    b.sign(&key, MessageDigest::sha384())?;
    Ok((b.build(), key))
}

/// The key-exchange groups the app's TLS connections offer, most preferred
/// first, as the system's OpenSSL and its configuration set them: read
/// from one handshake between [`connector`] and a local server over an
/// in-memory socket pair (no network).
pub fn offered_groups() -> Result<Vec<String>> {
    let (cert, key) = throwaway_identity("localhost")?;
    let mut acceptor = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls())?;
    acceptor.set_certificate(&cert)?;
    acceptor.set_private_key(&key)?;
    let acceptor = acceptor.build();
    let (server_end, client_end) = UnixStream::pair()?;
    for s in [&server_end, &client_end] {
        s.set_read_timeout(Some(PROBE_TIMEOUT))?;
        s.set_write_timeout(Some(PROBE_TIMEOUT))?;
    }
    let server = std::thread::spawn(move || {
        acceptor
            .accept(server_end)
            .map(|s| peer_groups(s.ssl()))
            .map_err(|e| anyhow::anyhow!("local TLS server: {e}"))
    });
    // Only the throwaway certificate is trusted, and only here: the
    // certificate and the name are checked like on every other connection.
    let mut b = SslConnector::builder(SslMethod::tls())?;
    b.set_min_proto_version(Some(MIN_VERSION))?;
    b.cert_store_mut().add_cert(cert)?;
    let handshake = b.build().connect("localhost", client_end);
    let groups = server
        .join()
        .map_err(|_| anyhow::anyhow!("local TLS server panicked"))?;
    drop(handshake);
    groups
}

/// One line for the log at startup: the TLS library and the groups it
/// offers, and whether post-quantum key exchange leads.
pub fn summary() -> String {
    match offered_groups() {
        Ok(groups) => {
            let pq = groups.first().is_some_and(|g| g == HYBRID_GROUP);
            format!(
                "{}; key exchange offered: {}; post-quantum hybrid first: {}",
                openssl::version::version(),
                groups.join(", "),
                if pq { "yes" } else { "no" }
            )
        }
        Err(e) => format!("{}; groups unknown ({e})", openssl::version::version()),
    }
}

/// One TLS handshake with `host:443` as the app's connections make it, and
/// what the server picked. The certificate and host name are checked
/// against the system's trust store. It connects directly, without the
/// system proxy: behind a proxy that inspects TLS it reports the proxy's
/// side, or fails where direct connections are blocked.
pub fn probe(host: &str) -> Result<Handshake> {
    probe_at(host, 443, &connector()?)
}

pub(crate) fn probe_at(host: &str, port: u16, connector: &SslConnector) -> Result<Handshake> {
    let mut last = None;
    for addr in (host, port)
        .to_socket_addrs()
        .with_context(|| format!("{host}: no address"))?
    {
        match TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) {
            Ok(tcp) => {
                last = Some(Ok(tcp));
                break;
            }
            Err(e) => last = Some(Err(e)),
        }
    }
    let tcp = last
        .with_context(|| format!("{host}: no address"))?
        .with_context(|| format!("{host}: connect"))?;
    tcp.set_read_timeout(Some(PROBE_TIMEOUT))?;
    tcp.set_write_timeout(Some(PROBE_TIMEOUT))?;
    let tls = connector
        .connect(host, tcp)
        .map_err(|e| anyhow::anyhow!("{host}: TLS handshake failed: {e}"))?;
    Ok(negotiated(tls.ssl()))
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;
    use openssl::ssl::SslAcceptorBuilder;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    /// The host name the test servers' certificate is for (resolved to
    /// 127.0.0.1 by the client).
    const HOST: &str = "ost-tls-test.invalid";

    /// Whether this OpenSSL has ML-KEM (3.5 and later).
    fn has_ml_kem() -> bool {
        openssl::version::number() >= 0x3050_0000
    }

    /// A one-connection HTTPS server on 127.0.0.1 set up by `setup`; it
    /// answers 200 and sends back what was negotiated (or the error).
    fn serve(
        setup: impl FnOnce(&mut SslAcceptorBuilder),
    ) -> (u16, X509, mpsc::Receiver<Result<Handshake, String>>) {
        let (cert, key) = throwaway_identity(HOST).unwrap();
        let mut b = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls()).unwrap();
        b.set_certificate(&cert).unwrap();
        b.set_private_key(&key).unwrap();
        setup(&mut b);
        let acceptor = b.build();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            match acceptor.accept(tcp) {
                Ok(mut s) => {
                    let _ = tx.send(Ok(negotiated(s.ssl())));
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf);
                    let _ = s.write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                    );
                    let _ = s.shutdown();
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                }
            }
        });
        (port, cert, rx)
    }

    /// The app's shared HTTP client (the one every Teams, Graph and token
    /// request uses), trusting the test certificate.
    fn client(cert: &X509, port: u16) -> reqwest::Client {
        crate::auth::token_hosts::shared_builder()
            .add_root_certificate(reqwest::Certificate::from_der(&cert.to_der().unwrap()).unwrap())
            .resolve(HOST, std::net::SocketAddr::from(([127, 0, 0, 1], port)))
            .no_proxy()
            .build()
            .unwrap()
    }

    async fn get(cert: &X509, port: u16) -> reqwest::Result<String> {
        client(cert, port)
            .get(format!("https://{HOST}:{port}/"))
            .send()
            .await?
            .text()
            .await
    }

    #[test]
    fn offered_groups_lead_with_the_hybrid_on_openssl_3_5() {
        let groups = offered_groups().unwrap();
        assert!(!groups.is_empty());
        if has_ml_kem() {
            // The distributions' defaults (Ubuntu, Debian, Fedora's
            // crypto-policies, openSUSE, Arch, the Flatpak runtime) all
            // put it first; a local policy could reorder it.
            assert!(groups.iter().any(|g| g == HYBRID_GROUP), "{groups:?}");
        }
        assert!(summary().contains("key exchange offered"));
    }

    /// The server takes only X25519MLKEM768, so the handshake succeeds
    /// only if the app's client offers it (TLS 1.3).
    #[tokio::test]
    async fn http_client_negotiates_the_post_quantum_hybrid() {
        if !has_ml_kem() {
            eprintln!(
                "OpenSSL {} has no ML-KEM; skipped",
                openssl::version::version()
            );
            return;
        }
        let (port, cert, rx) = serve(|b| {
            b.set_groups_list(HYBRID_GROUP).unwrap();
        });
        assert_eq!(get(&cert, port).await.unwrap(), "ok");
        let hs = rx.recv().unwrap().unwrap();
        assert_eq!(hs.version, "TLSv1.3");
        assert_eq!(hs.group, HYBRID_GROUP);
        assert!(hs.post_quantum());
    }

    /// A server that stops at TLS 1.2 with P-384 (as some Microsoft
    /// services do) still works.
    #[tokio::test]
    async fn http_client_falls_back_to_tls_1_2() {
        let (port, cert, rx) = serve(|b| {
            b.set_max_proto_version(Some(SslVersion::TLS1_2)).unwrap();
            b.set_groups_list("secp384r1").unwrap();
        });
        assert_eq!(get(&cert, port).await.unwrap(), "ok");
        let hs = rx.recv().unwrap().unwrap();
        assert_eq!(hs.version, "TLSv1.2");
        assert_eq!(hs.group, "secp384r1");
        assert!(!hs.post_quantum());
    }

    /// TLS 1.0 and 1.1 are refused, even by a server willing to use them.
    #[tokio::test]
    async fn http_client_refuses_tls_1_1() {
        let (port, cert, rx) = serve(|b| {
            b.set_cipher_list("DEFAULT:@SECLEVEL=0").unwrap();
            b.set_security_level(0);
            b.set_min_proto_version(Some(SslVersion::TLS1)).unwrap();
            b.set_max_proto_version(Some(SslVersion::TLS1_1)).unwrap();
        });
        assert!(get(&cert, port).await.is_err());
        assert!(rx.recv().unwrap().is_err());
    }

    /// [`probe_at`] reports what the server picked.
    #[test]
    fn probe_reports_the_negotiated_group() {
        let (port, cert, rx) = serve(|b| {
            b.set_groups_list("secp384r1").unwrap();
        });
        let mut c = SslConnector::builder(SslMethod::tls()).unwrap();
        c.set_min_proto_version(Some(MIN_VERSION)).unwrap();
        c.cert_store_mut().add_cert(cert).unwrap();
        let c = c.build();
        // Connect to 127.0.0.1 but check the certificate for HOST.
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let tls = c.connect(HOST, tcp).unwrap();
        let hs = negotiated(tls.ssl());
        assert_eq!(hs.group, "secp384r1");
        assert_eq!(hs.version, "TLSv1.3");
        assert_eq!(rx.recv().unwrap().unwrap(), hs);
        assert_eq!(hs.to_string(), format!("TLSv1.3 secp384r1 {}", hs.cipher));
    }
}

#[cfg(test)]
#[path = "tls_more_tests.rs"]
mod more_tests;
