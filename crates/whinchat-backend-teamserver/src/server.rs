// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The address of the Mattermost server: validated and normalised once, so
//! the rest of the crate only ever sees a safe base URL.

use std::net::IpAddr;

use url::{Host, Url};
use whinchat_protocol::{Error, ErrorKind, Result, SecurityPolicy};

/// A validated server address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    url: Url,
}

fn invalid(text: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, text)
}

impl Server {
    /// Parses what the person typed. A missing scheme means `https://`.
    /// Refuses credentials in the address, other schemes, unusable hosts
    /// and (unless `policy` allows it) `http://`. Query and fragment are
    /// dropped, trailing slashes too; a sub-path (`/chat`) stays.
    pub fn parse(input: &str, policy: SecurityPolicy) -> Result<Self> {
        let input = input.trim();
        if input.is_empty() || input.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(invalid("The server address is empty or contains blanks"));
        }
        let with_scheme = if input.contains("://") {
            input.to_string()
        } else {
            format!("https://{input}")
        };
        let mut url =
            Url::parse(&with_scheme).map_err(|_| invalid("The server address is not valid"))?;
        match url.scheme() {
            "https" => {}
            "http" if policy.allow_unprotected => {}
            "http" => {
                return Err(Error::new(
                    ErrorKind::InsecureConnection,
                    "The server address uses http://; the security policy requires https://",
                ));
            }
            _ => return Err(invalid("The server address must start with https://")),
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(invalid("The server address must not contain credentials"));
        }
        if url.port() == Some(0) {
            return Err(invalid("The server address has an invalid port"));
        }
        let odd = match url.host() {
            None => true,
            Some(Host::Domain(d)) => d.is_empty() || d.ends_with('.') && d.len() == 1,
            Some(Host::Ipv4(ip)) => is_odd_ip(IpAddr::V4(ip)),
            Some(Host::Ipv6(ip)) => is_odd_ip(IpAddr::V6(ip)),
        };
        if odd {
            return Err(invalid("The server address has an unusable host"));
        }
        url.set_query(None);
        url.set_fragment(None);
        let path = url.path().trim_end_matches('/').to_string();
        url.set_path(&path);
        Ok(Self { url })
    }

    /// The host without port, as the data sheet lists it.
    pub fn host(&self) -> String {
        self.url.host_str().unwrap_or_default().to_string()
    }

    pub fn is_https(&self) -> bool {
        self.url.scheme() == "https"
    }

    pub fn port(&self) -> u16 {
        self.url.port_or_known_default().unwrap_or(443)
    }

    /// The normalised address, for the profile file.
    pub fn as_str(&self) -> &str {
        self.url.as_str().trim_end_matches('/')
    }

    /// The full address of `path` (starting with `/`) on this server.
    pub fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.as_str())
    }

    /// The address of `path` (starting with `/`) below the REST API, `/api/v4`.
    pub fn api(&self, path: &str) -> String {
        self.endpoint(&format!("/api/v4{path}"))
    }

    /// The address of the event WebSocket: `wss://` for `https://`, `ws://` for `http://`.
    pub fn websocket_url(&self) -> String {
        let rest = self.api("/websocket");
        match rest.strip_prefix("https://") {
            Some(r) => format!("wss://{r}"),
            None => format!("ws://{}", rest.trim_start_matches("http://")),
        }
    }

    /// Whether `other` has the same scheme, host and port: the only place
    /// the server may point the client to (poll endpoint, login page).
    pub fn same_origin(&self, other: &Url) -> bool {
        self.url.scheme() == other.scheme()
            && self.url.host() == other.host()
            && self.url.port_or_known_default() == other.port_or_known_default()
    }
}

fn is_odd_ip(ip: IpAddr) -> bool {
    ip.is_unspecified() || ip.is_multicast() || matches!(ip, IpAddr::V4(v4) if v4.is_broadcast())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STRICT: SecurityPolicy = SecurityPolicy {
        allow_unprotected: false,
        require_quantum_safe: false,
    };
    const LAX: SecurityPolicy = SecurityPolicy {
        allow_unprotected: true,
        require_quantum_safe: false,
    };

    #[test]
    fn normalises_the_address() {
        let s = Server::parse(" Chat.Example.invalid/ ", STRICT).unwrap();
        assert_eq!(s.as_str(), "https://chat.example.invalid");
        assert_eq!(s.host(), "chat.example.invalid");
        let s = Server::parse("https://chat.example.invalid:8443/nc/?a=1#x", STRICT).unwrap();
        assert_eq!(s.as_str(), "https://chat.example.invalid:8443/nc");
        assert_eq!(
            s.api("/users/me"),
            "https://chat.example.invalid:8443/nc/api/v4/users/me"
        );
        assert_eq!(
            s.websocket_url(),
            "wss://chat.example.invalid:8443/nc/api/v4/websocket"
        );
        assert_eq!(s.port(), 8443);
    }

    #[test]
    fn refuses_odd_addresses() {
        for bad in [
            "",
            "   ",
            "https://",
            "ftp://chat.example.invalid",
            "https://user:pw@chat.example.invalid",
            "https://user@chat.example.invalid",
            "https://chat.example.invalid:0",
            "https://0.0.0.0",
            "https://224.0.0.1",
            "https://[::]",
            "https://a b.example.invalid",
            "javascript:alert(1)",
        ] {
            let e = Server::parse(bad, LAX).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::InvalidInput, "{bad}");
        }
    }

    #[test]
    fn credentials_never_reach_the_error_text() {
        let e = Server::parse("https://alice:hunter2@chat.example.invalid", STRICT).unwrap_err();
        assert!(!e.message().contains("hunter2") && !e.message().contains("alice"));
    }

    #[test]
    fn http_needs_the_policy() {
        let e = Server::parse("http://chat.example.invalid", STRICT).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InsecureConnection);
        let s = Server::parse("http://127.0.0.1:8080", LAX).unwrap();
        assert!(!s.is_https());
        assert_eq!(s.port(), 8080);
        assert_eq!(s.websocket_url(), "ws://127.0.0.1:8080/api/v4/websocket");
    }

    #[test]
    fn origin_check_compares_scheme_host_and_port() {
        let s = Server::parse("https://chat.example.invalid", STRICT).unwrap();
        let ok = Url::parse("https://chat.example.invalid:443/x").unwrap();
        assert!(s.same_origin(&ok));
        for other in [
            "http://chat.example.invalid/x",
            "https://evil.example.invalid/x",
            "https://chat.example.invalid:444/x",
        ] {
            assert!(!s.same_origin(&Url::parse(other).unwrap()), "{other}");
        }
    }
}
