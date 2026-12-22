//! Which candidates of the other side the interface accepts, before the media process sees them
//! and before the pump sends anything there (`docs/calls-architecture.md`, section 5).
//!
//! * Never: loopback, link-local, unspecified, multicast, broadcast and the metadata services of
//!   cloud platforms ([`whinchat_media::sdp::address_is_allowed`]), whatever type the candidate
//!   claims. The same rule holds for what this device announces (the local candidates).
//! * A private network (RFC 1918, carrier NAT, unique-local IPv6) only when the account's own
//!   server is in a private network, or the person allowed it for the account. Otherwise a
//!   participant could make this device send connectivity checks into its own network. The type
//!   (`host`, `srflx`, `relay`) is the peer's claim and changes nothing.
//! * What is accepted becomes a peer of the session in the pump: datagrams go only there.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use whinchat_media::sdp::{address_is_private, validate_candidate};
use whinchat_plugin_net::Egress;
use whinchat_tls::route::Route;

use super::io::Dialer;

/// The address of a candidate line of the other side, when the interface accepts it.
#[must_use]
pub fn admit(line: &str, private_ok: bool) -> Option<SocketAddr> {
    let c = validate_candidate(line.trim()).ok()?;
    if address_is_private(c.addr) && !private_ok {
        return None;
    }
    Some(SocketAddr::new(c.addr.to_canonical(), c.port))
}

/// An SDP without the candidate lines that [`admit`] refuses, and the addresses of those it
/// keeps. Every other line stays as it is.
#[must_use]
pub fn admit_sdp(sdp: &str, private_ok: bool) -> (String, Vec<SocketAddr>) {
    let mut out = String::with_capacity(sdp.len());
    let mut peers = Vec::new();
    for line in sdp.split_inclusive('\n') {
        let bare = line.trim_end();
        if bare.starts_with("a=candidate:") {
            match admit(bare, private_ok) {
                Some(a) => peers.push(a),
                None => continue,
            }
        }
        out.push_str(line);
    }
    (out, peers)
}

/// Whether a candidate of this device may be announced (the media process checks the same; this
/// is the interface's own check of what leaves).
#[must_use]
pub fn local_ok(line: &str) -> bool {
    validate_candidate(line.trim()).is_ok()
}

/// An SDP of this device without candidate lines that must not be announced.
#[must_use]
pub fn local_sdp(sdp: &str) -> String {
    sdp.split_inclusive('\n')
        .filter(|l| {
            let bare = l.trim_end();
            !bare.starts_with("a=candidate:") || local_ok(bare)
        })
        .collect()
}

/// The host part of an account's server (`https://host:port/path`, `host:port`, `[v6]`, `host`).
fn host_of(server: &str) -> &str {
    let s = server.split_once("://").map_or(server, |(_, r)| r);
    let s = s.split(['/', '?', '#']).next().unwrap_or("");
    let s = s.rsplit_once('@').map_or(s, |(_, h)| h);
    if let Some(v6) = s.strip_prefix('[') {
        return v6.split(']').next().unwrap_or("");
    }
    match s.split_once(':') {
        // A bare IPv6 address has more than one colon.
        Some((h, p)) if !p.contains(':') => h,
        _ => s,
    }
}

/// A special-use name (RFC 6761) that names no network.
fn special_use(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    ["localhost", "invalid", "test", "example"]
        .iter()
        .any(|t| h == *t || h.ends_with(&format!(".{t}")))
}

/// Whether the account's server is in a private network: every address it resolves to is a
/// private one. A name that does not resolve (in two seconds) is not. A name is resolved here only
/// when the network settings connect to it directly: through a proxy the proxy resolves it, and
/// asking the local resolver would tell the local network which server this device uses.
pub async fn server_is_private(server: Option<&str>, egress: &Egress, dialer: &dyn Dialer) -> bool {
    let Some(host) = server.map(host_of).filter(|h| !h.is_empty()) else {
        return false;
    };
    let ips: Vec<IpAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![ip]
    } else if special_use(host) || !matches!(egress.route(host), Ok(Route::Direct)) {
        // (RFC 6761: no resolver is asked for these.)
        return false;
    } else {
        match tokio::time::timeout(Duration::from_secs(2), dialer.resolve(host)).await {
            Ok(Ok(ips)) => ips,
            _ => return false,
        }
    };
    !ips.is_empty() && ips.iter().all(|ip| address_is_private(*ip))
}

#[cfg(test)]
mod tests {
    use super::super::io::{BoxFut, Datagram, Stream};
    use super::*;

    fn cand(addr: &str, typ: &str) -> String {
        format!("candidate:1 1 udp 2130706431 {addr} 50000 typ {typ}")
    }

    #[test]
    fn never_loopback_link_local_multicast_or_metadata_whatever_the_type() {
        for addr in [
            "127.0.0.1",
            "::1",
            "169.254.169.254",
            "169.254.3.4",
            "fe80::1",
            "0.0.0.0",
            "::",
            "224.0.0.251",
            "ff02::fb",
            "255.255.255.255",
            "fd00:ec2::254",
            "100.100.100.200",
            "168.63.129.16",
            "::ffff:127.0.0.1",
        ] {
            for typ in ["host", "srflx", "prflx", "relay"] {
                for private_ok in [false, true] {
                    assert_eq!(admit(&cand(addr, typ), private_ok), None, "{addr} {typ}");
                }
            }
        }
    }

    #[test]
    fn private_networks_only_when_allowed() {
        for addr in [
            "10.0.0.7",
            "172.16.5.4",
            "192.168.1.20",
            "100.64.1.2",
            "fd12::7",
        ] {
            for typ in ["host", "srflx", "relay"] {
                assert_eq!(admit(&cand(addr, typ), false), None, "{addr} {typ}");
                let ip: IpAddr = addr.parse().unwrap();
                assert_eq!(
                    admit(&cand(addr, typ), true),
                    Some(SocketAddr::new(ip, 50000)),
                    "{addr} {typ}"
                );
            }
        }
        // Public addresses (and the documentation range of the end-to-end tests) always.
        for addr in ["93.184.216.34", "2606:2800:220:1::1", "192.0.2.10"] {
            assert!(admit(&cand(addr, "host"), false).is_some(), "{addr}");
        }
        assert_eq!(
            admit(
                &format!("a={}", cand("::ffff:93.184.216.34", "host")),
                false
            ),
            Some("93.184.216.34:50000".parse().unwrap())
        );
    }

    #[test]
    fn an_sdp_keeps_its_lines_but_the_refused_candidates() {
        let sdp = format!(
            "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na={}\r\na={}\r\na={}\r\na=end-of-candidates\r\n",
            cand("192.168.1.20", "host"),
            cand("93.184.216.34", "srflx"),
            cand("127.0.0.1", "relay"),
        );
        let (out, peers) = admit_sdp(&sdp, false);
        assert_eq!(peers, ["93.184.216.34:50000".parse().unwrap()]);
        assert!(
            !out.contains("192.168.1.20") && !out.contains("127.0.0.1"),
            "{out}"
        );
        assert!(out.starts_with("v=0\r\nm=audio") && out.ends_with("a=end-of-candidates\r\n"));
        let (out, peers) = admit_sdp(&sdp, true);
        assert_eq!(peers.len(), 2);
        assert!(out.contains("192.168.1.20"));
        // What this device announces: private yes, loopback no.
        let local = local_sdp(&sdp);
        assert!(local.contains("192.168.1.20") && !local.contains("127.0.0.1"));
        assert!(local_ok(&cand("10.0.0.2", "host")));
        assert!(!local_ok(&cand("169.254.169.254", "host")));
    }

    #[test]
    fn the_host_of_a_server() {
        for (s, h) in [
            ("https://cloud.example.com/index.php", "cloud.example.com"),
            ("cloud.example.com:8443", "cloud.example.com"),
            ("https://user@cloud.example.com:8443/x", "cloud.example.com"),
            ("[fd12::1]:443", "fd12::1"),
            ("https://[fd12::1]/", "fd12::1"),
            ("fd12::1", "fd12::1"),
            ("10.1.2.3", "10.1.2.3"),
            ("", ""),
        ] {
            assert_eq!(host_of(s), h, "{s}");
        }
    }

    /// A resolver that knows two names and writes down what it was asked.
    #[derive(Debug, Default)]
    struct Names(std::sync::Mutex<Vec<String>>);

    impl Dialer for Names {
        fn resolve<'a>(&'a self, host: &'a str) -> BoxFut<'a, std::io::Result<Vec<IpAddr>>> {
            self.0.lock().unwrap().push(host.to_string());
            Box::pin(async move {
                match host {
                    "nas.example.com" => Ok(vec!["192.168.1.5".parse().unwrap()]),
                    "cloud.example.com" => Ok(vec!["93.184.216.34".parse().unwrap()]),
                    _ => Err(std::io::ErrorKind::NotFound.into()),
                }
            })
        }
        fn udp_socket(
            &self,
            _: IpAddr,
        ) -> BoxFut<'_, std::io::Result<std::sync::Arc<dyn Datagram>>> {
            Box::pin(async { Err(std::io::ErrorKind::Unsupported.into()) })
        }
        fn tcp(&self, _: SocketAddr) -> BoxFut<'_, std::io::Result<Box<dyn Stream>>> {
            Box::pin(async { Err(std::io::ErrorKind::Unsupported.into()) })
        }
        fn tls<'a>(
            &'a self,
            _: &'a str,
            _: Box<dyn Stream>,
        ) -> BoxFut<'a, std::io::Result<Box<dyn Stream>>> {
            Box::pin(async { Err(std::io::ErrorKind::Unsupported.into()) })
        }
    }

    fn egress(proxy: whinchat_tls::netconf::ProxyMode, require: bool) -> Egress {
        Egress::new(
            whinchat_tls::netconf::NetConf {
                proxy,
                require_proxy: require,
                ..Default::default()
            },
            None,
            Vec::new(),
        )
    }

    fn direct() -> Egress {
        egress(whinchat_tls::netconf::ProxyMode::Direct, false)
    }

    #[tokio::test]
    async fn a_server_in_a_private_network() {
        let (e, n) = (direct(), Names::default());
        let private = |s: &'static str| server_is_private(Some(s), &e, &n);
        assert!(private("https://10.1.2.3/").await);
        assert!(private("[fd12::1]:443").await);
        assert!(!private("https://93.184.216.34/").await);
        assert!(!private("127.0.0.1").await);
        assert!(!server_is_private(None, &e, &n).await);
        assert!(!private("").await);
        assert!(private("https://nas.example.com/").await);
        assert!(!private("https://cloud.example.com/").await);
        assert!(!private("https://gone.example.com/").await);
        // Special-use names are not resolved.
        assert!(!private("https://chat.example.invalid").await);
        assert!(!private("hs.test:8448").await);
        assert!(!private("localhost").await);
        assert_eq!(
            *n.0.lock().unwrap(),
            ["nas.example.com", "cloud.example.com", "gone.example.com"]
        );
    }

    /// Through a proxy (or with a proxy required but none set) the name is not given to the local
    /// resolver: the proxy resolves it, and nothing else may learn it.
    #[tokio::test]
    async fn a_server_behind_a_proxy_is_not_resolved_here() {
        let proxy = whinchat_tls::netconf::ProxyMode::Manual {
            url: "http://proxy.example.com:3128".into(),
            no_proxy: String::new(),
            auth: false,
        };
        let n = Names::default();
        for e in [
            egress(proxy, false),
            egress(whinchat_tls::netconf::ProxyMode::Direct, true),
            egress(whinchat_tls::netconf::ProxyMode::Blocked, false),
        ] {
            assert!(!server_is_private(Some("https://nas.example.com/"), &e, &n).await);
            // A literal names no one: it still counts.
            assert!(server_is_private(Some("https://10.1.2.3/"), &e, &n).await);
        }
        assert!(n.0.lock().unwrap().is_empty(), "{:?}", n.0.lock().unwrap());
    }
}
