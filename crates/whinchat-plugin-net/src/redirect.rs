//! Following a redirect: the `Location` of a response is hostile text. It is read against
//! the URL that was requested and must then pass the same rules as a URL the plugin passed
//! itself (https, port 443, no credentials, no IP literal, a host of the plugin's list).

use url::Url;
use whinchat_plugins::host::{MAX_URL_BYTES, check_url};

/// Redirects followed per request; the request after the third redirect is refused.
pub const MAX_REDIRECTS: usize = 3;

/// The URL to fetch next, or `None` when the redirect is not allowed.
pub fn next_hop(current: &Url, location: &[u8], allowed_hosts: &[String]) -> Option<Url> {
    if location.is_empty() || location.len() > MAX_URL_BYTES {
        return None;
    }
    let text = std::str::from_utf8(location).ok()?;
    // Same hygiene as for the plugin's own URL: `join` would percent-encode a space and
    // read a backslash as a slash.
    if text
        .bytes()
        .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\')
    {
        return None;
    }
    let mut next = current.join(text).ok()?;
    // A fragment is never sent; dropping it keeps the checked and the requested URL equal.
    next.set_fragment(None);
    check_url(next.as_str().as_bytes(), allowed_hosts).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts() -> Vec<String> {
        vec!["a.example.invalid".into(), "b.example.invalid".into()]
    }

    fn base() -> Url {
        Url::parse("https://a.example.invalid/v1/search?q=cat").unwrap()
    }

    #[test]
    fn a_redirect_inside_the_list_is_followed_and_resolved_against_the_request() {
        for (loc, want) in [
            ("/v2/x", "https://a.example.invalid/v2/x"),
            ("x", "https://a.example.invalid/v1/x"),
            ("?q=dog", "https://a.example.invalid/v1/search?q=dog"),
            (
                "https://b.example.invalid/y#frag",
                "https://b.example.invalid/y",
            ),
            ("//b.example.invalid/z", "https://b.example.invalid/z"),
            // The URL parser reads extra slashes as part of the authority; the host is the same.
            ("https:///a.example.invalid/", "https://a.example.invalid/"),
            (
                "https://B.EXAMPLE.INVALID./y",
                "https://b.example.invalid/y",
            ),
        ] {
            let got = next_hop(&base(), loc.as_bytes(), &hosts());
            assert_eq!(got.as_ref().map(Url::as_str), Some(want), "{loc}");
        }
    }

    #[test]
    fn every_other_redirect_is_refused() {
        let long = format!("/{}", "a".repeat(MAX_URL_BYTES));
        for loc in [
            "",
            "http://a.example.invalid/", // downgrade
            "//a.example.invalid:80/",   // other port
            "https://a.example.invalid:8443/",
            "https://c.example.invalid/", // host not on the list
            "https://a.example.invalid.evil.invalid/",
            "https://evil.invalid/@a.example.invalid",
            "https://user:pw@a.example.invalid/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://2130706433/",
            "https://a.example.invalid\\@evil.invalid/",
            "https://a.example.invalid/ x",
            "https://a.example.invalid/\r\nx: y",
            "ftp://a.example.invalid/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/plain,x",
            "https://",
            &long,
        ] {
            assert_eq!(next_hop(&base(), loc.as_bytes(), &hosts()), None, "{loc:?}");
        }
        assert_eq!(next_hop(&base(), &[0xff, 0xfe, 0x00], &hosts()), None);
    }
}
