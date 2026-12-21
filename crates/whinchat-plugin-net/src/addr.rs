//! Which addresses a plugin's request may reach. Only globally routable unicast addresses
//! pass; everything else (private, loopback, link-local, unique-local, CGNAT, multicast,
//! unspecified, documentation, benchmarking, reserved, and IPv6 forms that embed such an IPv4
//! address) is refused. The IPv6 rule is an allowlist (`2000::/3` minus a few ranges), so a
//! range nobody thought of is blocked, not allowed.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Whether a connection to `ip` is allowed.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0 // "this network", unspecified
        || a == 10
        || (a == 100 && (64..128).contains(&b)) // CGNAT
        || a == 127
        || (a == 169 && b == 254)
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 0 && c == 0) // IETF protocol assignments
        || (a == 192 && b == 0 && c == 2) // documentation
        || (a == 192 && b == 88 && c == 99) // 6to4 relay anycast (deprecated)
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19)) // benchmarking
        || (a == 198 && b == 51 && c == 100) // documentation
        || (a == 203 && b == 0 && c == 113) // documentation
        || a >= 224) // multicast, reserved, broadcast
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let o = ip.octets();
    // IPv4-mapped (::ffff:a.b.c.d): the IPv4 rules decide.
    if s[..5] == [0; 5] && s[5] == 0xffff {
        return is_public_v4(Ipv4Addr::new(o[12], o[13], o[14], o[15]));
    }
    // NAT64 (64:ff9b::/96): the embedded IPv4 address decides; the local-use prefix
    // 64:ff9b:1::/48 is never reachable from outside.
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0; 4] {
        return is_public_v4(Ipv4Addr::new(o[12], o[13], o[14], o[15]));
    }
    // 6to4 (2002::/16): the IPv4 address sits in bits 16..48.
    if s[0] == 0x2002 {
        return is_public_v4(Ipv4Addr::new(o[2], o[3], o[4], o[5]));
    }
    // Everything outside 2000::/3 is not global unicast: ::/8 (unspecified, loopback,
    // IPv4-compatible), fc00::/7 unique-local, fe80::/10 link-local, ff00::/8 multicast, ...
    if s[0] & 0xe000 != 0x2000 {
        return false;
    }
    !(s[0] == 0x2001 && (s[1] < 0x0200 || s[1] == 0x0db8) // 2001::/23 (Teredo, benchmarking, ORCHID, protocol assignments), documentation
        || (s[0] == 0x3fff && s[1] < 0x1000)) // documentation (3fff::/20)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn blocked_ipv4_ranges() {
        for s in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "10.255.255.255",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "127.255.255.254",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.1",
            "239.255.255.255",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!is_public(ip(s)), "{s}");
        }
    }

    #[test]
    fn public_ipv4_neighbours_of_the_blocked_ranges_pass() {
        for s in [
            "1.1.1.1",
            "9.255.255.255",
            "11.0.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "126.255.255.255",
            "128.0.0.1",
            "169.253.255.255",
            "169.255.0.1",
            "172.15.255.255",
            "172.32.0.1",
            "192.0.1.1",
            "192.0.3.1",
            "192.167.255.255",
            "192.169.0.1",
            "198.17.255.255",
            "198.20.0.1",
            "198.51.99.1",
            "198.51.101.1",
            "203.0.112.1",
            "203.0.114.1",
            "223.255.255.255",
            "93.184.216.34",
        ] {
            assert!(is_public(ip(s)), "{s}");
        }
    }

    #[test]
    fn blocked_ipv6_ranges() {
        for s in [
            "::",
            "::1",
            "::2",
            "::127.0.0.1", // IPv4-compatible
            "::10.0.0.1",
            "::8.8.8.8", // deprecated form of a public address: still refused
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "febf::1",
            "ff02::1",
            "ff00::",
            "2001::1", // Teredo
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "2001:2::1",        // benchmarking
            "2001:10::1",       // ORCHID
            "2001:20::1",       // ORCHIDv2
            "2001:1ff:ffff::1", // still inside 2001::/23
            "2001:db8::1",
            "2001:db8:ffff::1",
            "3fff::1",
            "3fff:fff::1",
            "4000::1",
            "5f00::1",
            "100::1",
            "1fff::1",
            "8000::1",
            "e000::1",
        ] {
            assert!(!is_public(ip(s)), "{s}");
        }
    }

    #[test]
    fn public_ipv6_passes() {
        for s in [
            "2606:4700:4700::1111",
            "2a00:1450:4001:81b::200e",
            "2001:200::1", // just past 2001::/23
            "2001:4860:4860::8888",
            "2001:dba::1",
            "2001:db9::1",
            "3ffe::1",
            "3fff:1000::1",
            "2003::1",
        ] {
            assert!(is_public(ip(s)), "{s}");
        }
    }

    /// The IPv6 forms that carry an IPv4 address are exactly as public as that address.
    #[test]
    fn embedded_ipv4_decides_for_mapped_6to4_and_nat64() {
        // Every first-octet and a spread of the rest, in a deterministic order.
        let mut x: u32 = 0x1234_5678;
        let mut samples: Vec<Ipv4Addr> = (0..=255u32)
            .map(|a| Ipv4Addr::from(a << 24 | 0x0001_0203))
            .collect();
        for _ in 0..20_000 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            samples.push(Ipv4Addr::from(x));
        }
        for extra in [
            "10.0.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "8.8.8.8",
        ] {
            samples.push(extra.parse().unwrap());
        }
        for v4 in samples {
            let want = is_public(IpAddr::V4(v4));
            let o = v4.octets();
            let mapped = Ipv6Addr::from([
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, o[0], o[1], o[2], o[3],
            ]);
            let nat64 = Ipv6Addr::from([
                0, 0x64, 0xff, 0x9b, 0, 0, 0, 0, 0, 0, 0, 0, o[0], o[1], o[2], o[3],
            ]);
            let sixtofour = Ipv6Addr::from([
                0x20, 0x02, o[0], o[1], o[2], o[3], 0, 1, 0, 0, 0, 0, 0, 0, 0, 1,
            ]);
            for (name, v6) in [("mapped", mapped), ("nat64", nat64), ("6to4", sixtofour)] {
                assert_eq!(is_public(IpAddr::V6(v6)), want, "{name} of {v4}");
            }
        }
    }

    #[test]
    fn the_local_use_nat64_prefix_is_refused() {
        assert!(!is_public(ip("64:ff9b:1::1")));
        assert!(!is_public(ip("64:ff9b:1::808:808")));
        assert!(is_public(ip("64:ff9b::808:808")));
        assert!(!is_public(ip("64:ff9b::a00:1")));
    }
}
