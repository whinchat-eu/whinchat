// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! TDLib's own proxy setting. TDLib opens its sockets itself and ignores the
//! proxy variables of the environment, so a proxy policy (the program's
//! network settings) reaches Telegram only if it is handed to TDLib as a
//! request. [`apply_proxy`] makes that request from a [`ProxyPolicy`]; the
//! engine sends it right after `setTdlibParameters` (the only point where TDLib
//! takes it) and holds back every sign-in prompt until TDLib answered.
//!
//! TDLib keeps proxies in its database: `addProxy` with `enable` makes the new
//! one the active one, `disableProxy` turns the active one off. The engine sends
//! one of the two at every start, so a proxy of an earlier run never stays
//! active unnoticed.

use std::fmt;

use serde_json::{Value, json};
use whinchat_protocol::{Error, ErrorKind, Result};

use crate::secret::Secret;

/// What the network settings say about Telegram's connection.
#[derive(Clone)]
pub enum ProxyPolicy {
    /// No proxy: TDLib connects directly (and a proxy it still has stored is turned off).
    Direct,
    /// An HTTP proxy that takes `CONNECT` (what the policy proxy is).
    Http {
        host: String,
        port: u16,
        /// User name and password of the proxy, from the secret store.
        credentials: Option<(String, Secret)>,
    },
    /// The setting does not check out: nothing may connect.
    Blocked,
}

impl fmt::Debug for ProxyPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Direct => f.write_str("ProxyPolicy::Direct"),
            Self::Http { .. } => f.write_str("ProxyPolicy::Http(<redacted>)"),
            Self::Blocked => f.write_str("ProxyPolicy::Blocked"),
        }
    }
}

fn refused(why: &str) -> Error {
    Error::new(
        ErrorKind::InsecureConnection,
        format!("Telegram is not started: {why}"),
    )
}

/// A host name, an IPv4 address or an IPv6 address (`::1` or `[::1]`): no
/// space, quote, slash or control character that could change what TDLib reads.
fn valid_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'[' | b']')
        })
}

/// The TDLib request that applies `policy`.
///
/// * `Direct`: `{"@type":"disableProxy"}`
/// * `Http`: `{"@type":"addProxy","server":"<host>","port":<port>,"enable":true,
///   "type":{"@type":"proxyTypeHttp","username":"..","password":"..","http_only":false}}`
///   (`http_only` is false: Telegram's protocol needs the `CONNECT` method)
///
/// # Errors
/// `InsecureConnection` for `Blocked` and for a host, port or credentials that
/// cannot be right: nothing falls back to a direct connection.
pub fn apply_proxy(policy: &ProxyPolicy) -> Result<Value> {
    match policy {
        ProxyPolicy::Direct => Ok(json!({"@type": "disableProxy"})),
        ProxyPolicy::Blocked => Err(refused("the proxy setting is not valid")),
        ProxyPolicy::Http {
            host,
            port,
            credentials,
        } => {
            if !valid_host(host) || *port == 0 {
                return Err(refused("the proxy address is not valid"));
            }
            let (user, pass) = credentials
                .as_ref()
                .map_or(("", ""), |(u, p)| (u.as_str(), p.expose()));
            if user.len() > 255 || pass.len() > 255 || user.contains('\0') || pass.contains('\0') {
                return Err(refused("the proxy credentials are not valid"));
            }
            Ok(
                json!({"@type": "addProxy", "server": host, "port": port, "enable": true,
                "type": {"@type": "proxyTypeHttp", "username": user, "password": pass,
                    "http_only": false}}),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_turns_the_proxy_off() {
        assert_eq!(
            apply_proxy(&ProxyPolicy::Direct).unwrap(),
            json!({"@type": "disableProxy"})
        );
    }

    #[test]
    fn an_http_proxy_is_added_and_enabled() {
        let p = ProxyPolicy::Http {
            host: "proxy.example.invalid".into(),
            port: 3128,
            credentials: Some(("demo".into(), Secret::new("demo-pass"))),
        };
        assert_eq!(
            apply_proxy(&p).unwrap(),
            json!({"@type": "addProxy", "server": "proxy.example.invalid", "port": 3128,
                "enable": true, "type": {"@type": "proxyTypeHttp", "username": "demo",
                "password": "demo-pass", "http_only": false}})
        );
        // Without credentials the fields are empty, not missing.
        let p = ProxyPolicy::Http {
            host: "[::1]".into(),
            port: 8080,
            credentials: None,
        };
        let v = apply_proxy(&p).unwrap();
        assert_eq!(v["type"]["username"], "");
        assert!(!format!("{p:?}").contains("::1"));
    }

    #[test]
    fn a_setting_that_does_not_check_out_never_becomes_a_direct_connection() {
        let bad = |host: &str, port: u16| ProxyPolicy::Http {
            host: host.into(),
            port,
            credentials: None,
        };
        for p in [
            ProxyPolicy::Blocked,
            bad("", 80),
            bad("a b", 80),
            bad("a\"b", 80),
            bad("http://x", 80),
            bad("host", 0),
            bad(&"h".repeat(300), 80),
            ProxyPolicy::Http {
                host: "h".into(),
                port: 1,
                credentials: Some(("u".repeat(300), Secret::new("p"))),
            },
            ProxyPolicy::Http {
                host: "h".into(),
                port: 1,
                credentials: Some(("u".into(), Secret::new("p\0"))),
            },
        ] {
            let e = apply_proxy(&p).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::InsecureConnection, "{p:?}");
            // The refusal never repeats the address or a credential.
            assert!(!e.message().contains("a b") && !e.message().contains('\0'));
        }
    }
}
