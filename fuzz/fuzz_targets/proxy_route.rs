#![no_main]
//! What decides whether a connection may go through a proxy: the host and URL classifier
//! (`check_host`, `check_target`), the policy deny list (`denied`) and the `NO_PROXY`
//! matcher (`no_proxy_matches`). The invariants: whatever passes is a plain DNS name (no
//! address in any spelling, no internal suffix, no four numbers in a row), is stable when
//! checked again, and a URL that passes is `https` on the default port without a login.
//! Any text: never a panic.
use std::net::IpAddr;

use libfuzzer_sys::fuzz_target;
use url::{Host, Url};
use whinchat_plugin_net::egress::{check_host, check_target, denied};
use whinchat_tls::route::no_proxy_matches;

fn assert_plain_name(name: &str) {
    assert!(name.is_ascii() && !name.is_empty() && !name.ends_with('.'));
    assert!(name.parse::<IpAddr>().is_err(), "{name}");
    let labels: Vec<&str> = name.split('.').collect();
    assert!(
        labels.len() >= 2 && labels.iter().all(|l| !l.is_empty()),
        "{name}"
    );
    let last = labels[labels.len() - 1];
    assert!(!last.bytes().all(|b| b.is_ascii_digit()), "{name}");
    assert!(
        !last
            .strip_prefix("0x")
            .is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit())),
        "{name}"
    );
    for local in ["localhost", "local", "internal", "lan", "arpa"] {
        assert_ne!(last, local, "{name}");
    }
    // The URL parser must not read it as an address either.
    if let Ok(u) = Url::parse(&format!("https://{name}/")) {
        assert!(matches!(u.host(), Some(Host::Domain(_))), "{name}");
    }
    assert_eq!(check_host(name).as_deref(), Ok(name));
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(name) = check_host(text) {
        assert_plain_name(&name);
    }
    if let Ok(url) = Url::parse(text)
        && let Ok(host) = check_target(&url)
    {
        assert_eq!(url.scheme(), "https");
        assert!(url.username().is_empty() && url.password().is_none());
        assert!(url.port().is_none());
        assert_plain_name(&host);
    }
    // A list and a host out of one input.
    let (list, host) = text.split_once('\n').unwrap_or((text, "a.example.com"));
    let _ = no_proxy_matches(list, host);
    assert!(!no_proxy_matches("", host));
    let _ = denied(&[list.to_string()], host);
});
