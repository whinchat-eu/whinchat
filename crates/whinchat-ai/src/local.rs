//! Which addresses the summary client may talk to: this machine, or (only when the person
//! confirmed "this is another machine on my network") a private address of the local network.
//! Never a public address. This is the opposite sense of the plugin provider's classifier
//! (`whinchat_plugin_net::addr::is_public`, which lets only public addresses through): an
//! address that class lets through is always [`Class::Refused`] here.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::{Host, Url};
use whinchat_plugin_net::addr::is_public;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// This machine (`127.0.0.0/8`, `::1`).
    Loopback,
    /// A private address of a local network: RFC 1918, shared address space (VPN overlays),
    /// link-local, unique-local.
    Lan,
    /// Everything else: public, unspecified (`0.0.0.0` reaches this machine on Linux, so it is
    /// not let through as "some other host"), multicast, broadcast, documentation, reserved.
    Refused,
}

pub fn classify(ip: IpAddr) -> Class {
    if is_public(ip) {
        return Class::Refused;
    }
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => classify_v6(v6),
    }
}

fn classify_v4(ip: Ipv4Addr) -> Class {
    let [a, b, ..] = ip.octets();
    if a == 127 {
        Class::Loopback
    } else if a == 10
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 168)
        || (a == 169 && b == 254)
        || (a == 100 && (64..128).contains(&b))
    {
        Class::Lan
    } else {
        Class::Refused
    }
}

fn classify_v6(ip: Ipv6Addr) -> Class {
    let s = ip.segments();
    let o = ip.octets();
    if ip == Ipv6Addr::LOCALHOST {
        Class::Loopback
    } else if s[..5] == [0; 5] && s[5] == 0xffff {
        classify_v4(Ipv4Addr::new(o[12], o[13], o[14], o[15]))
    } else if s[0] & 0xfe00 == 0xfc00 || s[0] & 0xffc0 == 0xfe80 {
        Class::Lan
    } else {
        Class::Refused
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointError {
    /// Not an http(s) address of the allowed shape.
    Syntax,
    /// A public address (or a name that is not `localhost` and no LAN confirmation).
    NotLocal,
}

/// The base address of a model server, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    /// A literal address, if the host is one (no name lookup then).
    pub literal: Option<IpAddr>,
    /// Whether the person confirmed that the server is another machine of their network.
    pub allow_lan: bool,
}

impl Endpoint {
    /// `http(s)://host[:port][/]`: no credentials, query, fragment or path. A literal address
    /// must be loopback, or private with `allow_lan`; a name must be `localhost` (or end in
    /// `.localhost`), or any name with `allow_lan` (the addresses it resolves to are checked
    /// at request time, all of them).
    ///
    /// FUZZ: entry point (`ai_endpoint`).
    pub fn parse(input: &str, allow_lan: bool) -> Result<Self, EndpointError> {
        if input.len() > 512 || input.chars().any(char::is_control) {
            return Err(EndpointError::Syntax);
        }
        let u = Url::parse(input.trim()).map_err(|_| EndpointError::Syntax)?;
        if !matches!(u.scheme(), "http" | "https")
            || !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
            || !matches!(u.path(), "" | "/")
        {
            return Err(EndpointError::Syntax);
        }
        let port = u.port_or_known_default().ok_or(EndpointError::Syntax)?;
        let (host, literal) = match u.host().ok_or(EndpointError::Syntax)? {
            Host::Ipv4(ip) => (ip.to_string(), Some(IpAddr::V4(ip))),
            Host::Ipv6(ip) => (ip.to_string(), Some(IpAddr::V6(ip))),
            Host::Domain(d) => (d.to_ascii_lowercase(), None),
        };
        if let Some(ip) = literal {
            match classify(ip) {
                Class::Loopback => {}
                Class::Lan if allow_lan => {}
                _ => return Err(EndpointError::NotLocal),
            }
        } else {
            let local = host == "localhost" || host.ends_with(".localhost");
            if !local && !allow_lan {
                return Err(EndpointError::NotLocal);
            }
        }
        Ok(Self {
            scheme: u.scheme().to_string(),
            host,
            port,
            literal,
            allow_lan,
        })
    }

    /// The address a chat request goes to.
    pub fn chat_url(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        format!("{}://{host}:{}/v1/chat/completions", self.scheme, self.port)
    }

    /// Whether an address the name resolved to may be used.
    pub fn address_ok(&self, ip: IpAddr) -> bool {
        match classify(ip) {
            Class::Loopback => true,
            Class::Lan => self.allow_lan,
            Class::Refused => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn classes() {
        for s in ["127.0.0.1", "127.9.9.9", "::1", "::ffff:127.0.0.1"] {
            assert_eq!(classify(ip(s)), Class::Loopback, "{s}");
        }
        for s in [
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.20",
            "169.254.1.1",
            "100.64.0.1",
            "fd12:3456::1",
            "fe80::1",
            "::ffff:192.168.1.1",
        ] {
            assert_eq!(classify(ip(s)), Class::Lan, "{s}");
        }
        for s in [
            "0.0.0.0",
            "8.8.8.8",
            "93.184.216.34",
            "172.32.0.1",
            "192.0.2.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "ff02::1",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:0808:0808::1",
        ] {
            assert_eq!(classify(ip(s)), Class::Refused, "{s}");
        }
    }

    /// The opposite sense: nothing the plugin provider may reach is accepted here.
    #[test]
    fn nothing_public_is_ever_local() {
        let mut x: u32 = 0x00c0_ffee;
        for i in 0..100_000u32 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v4 = Ipv4Addr::from(if i < 256 { i << 24 | 0x0101 } else { x });
            let v6s = [
                Ipv6Addr::from([
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0xff,
                    0xff,
                    (x >> 24) as u8,
                    (x >> 16) as u8,
                    (x >> 8) as u8,
                    x as u8,
                ]),
                Ipv6Addr::from((u128::from(x) << 96) | u128::from(i)),
            ];
            for a in [IpAddr::V4(v4), IpAddr::V6(v6s[0]), IpAddr::V6(v6s[1])] {
                if is_public(a) {
                    assert_eq!(classify(a), Class::Refused, "{a}");
                }
            }
        }
    }

    #[test]
    fn endpoints() {
        let e = Endpoint::parse("http://127.0.0.1:8080", false).unwrap();
        assert_eq!(e.chat_url(), "http://127.0.0.1:8080/v1/chat/completions");
        let e = Endpoint::parse("http://[::1]:8080/", false).unwrap();
        assert_eq!(e.chat_url(), "http://[::1]:8080/v1/chat/completions");
        assert_eq!(
            Endpoint::parse("http://localhost", false)
                .unwrap()
                .chat_url(),
            "http://localhost:80/v1/chat/completions"
        );
        assert!(Endpoint::parse("https://llm.localhost:8443", false).is_ok());
        // LAN: only with the confirmation, and only private addresses.
        assert_eq!(
            Endpoint::parse("http://192.168.1.20:8080", false),
            Err(EndpointError::NotLocal)
        );
        assert!(Endpoint::parse("http://192.168.1.20:8080", true).is_ok());
        assert!(Endpoint::parse("http://nas.example.invalid:8080", true).is_ok());
        assert_eq!(
            Endpoint::parse("http://nas.example.invalid:8080", false),
            Err(EndpointError::NotLocal)
        );
        // Public: refused even with the confirmation.
        for s in [
            "http://8.8.8.8",
            "https://93.184.216.34:443",
            "http://0.0.0.0:8080",
            "http://[2606:4700::1111]",
        ] {
            assert_eq!(
                Endpoint::parse(s, true),
                Err(EndpointError::NotLocal),
                "{s}"
            );
        }
        for s in [
            "",
            "localhost:8080",
            "ftp://localhost",
            "http://user:pw@localhost",
            "http://localhost/v1",
            "http://localhost/?a=1",
            "http://localhost/#x",
            "http://127.0.0.1\n",
            "file:///x",
            "http://",
        ] {
            assert_eq!(
                Endpoint::parse(s, true),
                Err(EndpointError::Syntax),
                "{s:?}"
            );
        }
        // Tricks with the address notation do not get past the parser's normalisation.
        for s in ["http://2130706433", "http://0x7f.1", "http://127.1"] {
            let e = Endpoint::parse(s, false);
            if let Ok(e) = e {
                assert_eq!(e.literal, Some(ip("127.0.0.1")), "{s}");
            }
        }
    }
}
