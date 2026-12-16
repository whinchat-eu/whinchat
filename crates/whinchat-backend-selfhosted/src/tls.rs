// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the TLS handshake with the server negotiated.
//!
//! reqwest (native-tls, the system's OpenSSL, TLS 1.2 at least, the system's
//! key-exchange groups: X25519MLKEM768 first since OpenSSL 3.5) does not
//! report the negotiated group, so [`probe`] makes one handshake of its own
//! the same way and reads version and group. The group naming and the
//! `SSL_ctrl` read follow whinchat-backend-corp's `tls` module; the two can
//! share one helper later.

use std::ffi::c_int;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use foreign_types::ForeignTypeRef;
use openssl::nid::Nid;
use openssl::ssl::{SslConnector, SslMethod, SslRef, SslVersion};
use openssl::x509::X509;

/// The post-quantum hybrid key exchange, code point 0x11EC.
pub const HYBRID_GROUP: &str = "X25519MLKEM768";
/// The lowest TLS version accepted.
pub const MIN_VERSION: SslVersion = SslVersion::TLS1_2;

/// `SSL_CTRL_GET_NEGOTIATED_GROUP` from OpenSSL's ssl.h.
const SSL_CTRL_GET_NEGOTIATED_GROUP: c_int = 134;
/// `TLSEXT_nid_unknown`: groups without a NID carry their code point.
const TLSEXT_NID_UNKNOWN: c_int = 0x0100_0000;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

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
        Nid::X9_62_PRIME256V1 => "secp256r1".to_string(),
        nid => nid
            .short_name()
            .map_or_else(|_| format!("group {id:#x}"), str::to_string),
    }
}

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

fn negotiated(ssl: &SslRef) -> Handshake {
    // SAFETY: the live SSL behind the borrow; the control only reads it.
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
    let version = match ssl.version_str() {
        "TLSv1.3" => "TLS 1.3".to_string(),
        "TLSv1.2" => "TLS 1.2".to_string(),
        other => other.to_string(),
    };
    Handshake { version, group }
}

/// One TLS handshake with `host:port`, checked against the system's trust
/// store plus `extra_roots` (DER; for tests and private authorities).
/// Blocking: call it from `spawn_blocking`.
pub fn probe(host: &str, port: u16, extra_roots: &[Vec<u8>]) -> Result<Handshake, String> {
    let mut b = SslConnector::builder(SslMethod::tls()).map_err(|e| e.to_string())?;
    b.set_min_proto_version(Some(MIN_VERSION))
        .map_err(|e| e.to_string())?;
    for der in extra_roots {
        let cert = X509::from_der(der).map_err(|e| e.to_string())?;
        b.cert_store_mut()
            .add_cert(cert)
            .map_err(|e| e.to_string())?;
    }
    let connector = b.build();
    // "localhost" may resolve to ::1 first while the server listens on IPv4.
    let tcp = (host, port)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .find_map(|a| TcpStream::connect_timeout(&a, PROBE_TIMEOUT).ok())
        .ok_or("no address could be reached")?;
    tcp.set_read_timeout(Some(PROBE_TIMEOUT)).ok();
    tcp.set_write_timeout(Some(PROBE_TIMEOUT)).ok();
    let tls = connector
        .connect(host, tcp)
        .map_err(|e| format!("TLS handshake failed: {e}"))?;
    Ok(negotiated(tls.ssl()))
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
    use super::proxy_applies;
    use std::collections::HashMap;

    fn applies(env: &[(&str, &str)], host: &str) -> bool {
        let m: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        proxy_applies(&|k| m.get(k).cloned(), host)
    }

    #[test]
    fn a_proxy_applies_unless_no_proxy_names_the_host() {
        assert!(!applies(&[], "cloud.example.invalid"));
        assert!(!applies(&[("HTTPS_PROXY", "  ")], "cloud.example.invalid"));
        assert!(applies(
            &[("https_proxy", "http://p.invalid:3128")],
            "cloud.example.invalid"
        ));
        assert!(applies(
            &[("ALL_PROXY", "socks5://p.invalid:9050")],
            "cloud.example.invalid"
        ));
        let p = ("HTTPS_PROXY", "http://p.invalid:3128");
        assert!(!applies(
            &[p, ("NO_PROXY", "example.invalid")],
            "cloud.example.invalid"
        ));
        assert!(!applies(
            &[p, ("no_proxy", "a.invalid, .example.invalid")],
            "cloud.example.invalid"
        ));
        assert!(!applies(&[p, ("NO_PROXY", "*")], "cloud.example.invalid"));
        assert!(applies(
            &[p, ("NO_PROXY", "other.invalid")],
            "cloud.example.invalid"
        ));
        assert!(applies(
            &[p, ("NO_PROXY", "ple.invalid")],
            "cloud.example.invalid"
        ));
        assert!(applies(&[p, ("NO_PROXY", "10.0.0.0/8")], "10.1.2.3"));
    }
}
