#![no_main]
//! The link-preview parsers of the decoder process: the HTML head reader (`page::parse`,
//! with its picture address resolution and the image path) and the URL rules of the open
//! fetch (`check_open_url`, `next_hop_open`) that the interface applies to every hop.
//! Invariants: no panic; strings are plain (no control or direction characters) and within
//! their caps; a picture address that comes out is `https`, without credentials, on a name
//! or a public IPv4 address; a URL that passes the open rules is `https`, port 443, a name
//! with a dot, no credentials, no fragment.
//!
//! Input: first byte selects the part, the rest is the payload (split at a `\0` where two
//! parts are needed).
use libfuzzer_sys::fuzz_target;
use url::{Host, Url};
use whinchat_decoder::page::parse;
use whinchat_plugin_net::open::{check_open_url, next_hop_open};

const BASE: &str = "https://news.example.invalid/story/1";

fn plain(s: &str, max: usize) {
    assert!(s.chars().count() <= max, "too long");
    assert!(
        !s.chars().any(|c| c.is_control()
            || ('\u{202a}'..='\u{202e}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c)
            || ('\u{200b}'..='\u{200f}').contains(&c)),
        "not plain: {s:?}"
    );
}

fn assert_open(u: &Url) {
    assert_eq!(u.scheme(), "https");
    assert!(u.username().is_empty() && u.password().is_none());
    assert!(u.port().is_none());
    assert!(u.fragment().is_none());
    match u.host() {
        Some(Host::Domain(d)) => assert!(d.contains('.') && !d.ends_with('.'), "{d}"),
        other => panic!("not a name: {other:?}"),
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    match mode % 3 {
        0 => {
            // A page, and a base address taken from the input when it has a `\0`.
            let (html, base) = match rest.iter().position(|b| *b == 0) {
                Some(i) => (
                    &rest[..i],
                    std::str::from_utf8(&rest[i + 1..]).unwrap_or(BASE),
                ),
                None => (rest, BASE),
            };
            if let Ok(p) = parse(html, b"", base) {
                let p = p.preview;
                if let Some(t) = &p.title {
                    plain(t, 200);
                }
                if let Some(t) = &p.description {
                    plain(t, 500);
                }
                if let Some(t) = &p.site_name {
                    plain(t, 100);
                }
                if let Some(u) = &p.image_url {
                    let u = Url::parse(u).expect("an address that parses");
                    assert_eq!(u.scheme(), "https");
                    assert!(u.username().is_empty() && u.password().is_none());
                    assert!(!matches!(u.host(), Some(Host::Ipv6(_)) | None));
                }
            }
        }
        1 => {
            // A picture (any bytes): refused or small; the decoder never panics.
            if let Ok(p) = parse(b"", rest, BASE) {
                if let Some(i) = p.image {
                    assert!(i.width <= 240 && i.height <= 240 && i.width > 0 && i.height > 0);
                }
            }
        }
        _ => {
            if let Some(u) = check_open_url(rest) {
                assert_open(&u);
                // The same URL is accepted again in its normal form.
                assert_eq!(check_open_url(u.as_str().as_bytes()).as_ref(), Some(&u));
            }
            let base = Url::parse("https://a.example.invalid/x/y").unwrap();
            if let Some(u) = next_hop_open(&base, rest) {
                assert_open(&u);
            }
        }
    }
});
