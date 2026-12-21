#![no_main]
//! What decides where a plugin's request may go: the URL and host matcher (`check_url`), the
//! parser of a redirect's `Location` (`next_hop`) and the address classifier (`is_public`).
//! The invariants: whatever passes is https, on the default port, without credentials, and its
//! host is exactly one of the allowed names; the IPv6 forms that embed an IPv4 address are
//! exactly as public as that address.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use libfuzzer_sys::fuzz_target;
use url::{Host, Url};
use whinchat_plugin_net::addr::is_public;
use whinchat_plugin_net::redirect::next_hop;
use whinchat_plugins::host::check_url;

fn assert_allowed(u: &Url, hosts: &[String]) {
    assert_eq!(u.scheme(), "https");
    assert!(u.username().is_empty() && u.password().is_none());
    assert!(u.port().is_none());
    match u.host() {
        Some(Host::Domain(d)) => assert!(hosts.iter().any(|h| h == d), "{d}"),
        other => panic!("not a name: {other:?}"),
    }
}

fuzz_target!(|data: &[u8]| {
    let hosts: Vec<String> = vec!["a.example.invalid".into(), "xn--bcher-kva.example.invalid".into()];
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    match mode % 3 {
        0 => {
            if let Ok(u) = check_url(rest, &hosts) {
                assert_allowed(&u, &hosts);
                // The checked URL is a fixed point of the check.
                assert_eq!(check_url(u.as_str().as_bytes(), &hosts).unwrap(), u);
            }
        }
        1 => {
            let base = Url::parse("https://a.example.invalid/v1/search?q=x").unwrap();
            if let Some(u) = next_hop(&base, rest, &hosts) {
                assert_allowed(&u, &hosts);
            }
        }
        _ => {
            if rest.len() < 16 {
                return;
            }
            let o: [u8; 16] = rest[..16].try_into().unwrap();
            let v4 = Ipv4Addr::new(o[0], o[1], o[2], o[3]);
            let want = is_public(IpAddr::V4(v4));
            let mapped = Ipv6Addr::from([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, o[0], o[1], o[2], o[3]]);
            let sixtofour = Ipv6Addr::from([0x20, 0x02, o[0], o[1], o[2], o[3], o[4], o[5], o[6], o[7], o[8], o[9], o[10], o[11], o[12], o[13]]);
            let nat64 = Ipv6Addr::from([0, 0x64, 0xff, 0x9b, 0, 0, 0, 0, 0, 0, 0, 0, o[0], o[1], o[2], o[3]]);
            assert_eq!(is_public(IpAddr::V6(mapped)), want);
            assert_eq!(is_public(IpAddr::V6(nat64)), want);
            assert_eq!(
                is_public(IpAddr::V6(sixtofour)),
                is_public(IpAddr::V4(Ipv4Addr::new(o[0], o[1], o[2], o[3])))
            );
            // Anything outside 2000::/3 is refused, except the two forms that embed an IPv4
            // address (their IPv4 part decides).
            let is_mapped = o[..10] == [0; 10] && o[10] == 0xff && o[11] == 0xff;
            let is_nat64 = o[..4] == [0, 0x64, 0xff, 0x9b] && o[4..12] == [0; 8];
            if o[0] & 0xe0 != 0x20 && !is_mapped && !is_nat64 {
                assert!(!is_public(IpAddr::V6(Ipv6Addr::from(o))));
            }
        }
    }
});
