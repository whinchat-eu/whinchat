//! The address a preview is made for: the one the person clicked, with tracking parameters
//! taken out, checked by the same rules the fetch applies (`whinchat_plugin_net::open`). The
//! host this gives is exactly the one that is contacted first, so the label before the click
//! and the fetch cannot disagree.
//!
//! shortcut: the tracking list here is a small local one; the shared tracker remover
//! (`core::tracker::clean`) replaces `strip_tracking` when both are merged.

use whinchat_plugin_net::open::check_open_url;

/// Names (exact) and prefixes (`utm_`) of query parameters that only identify the sender's
/// campaign or the click.
const EXACT: &[&str] = &[
    "fbclid",
    "gclid",
    "dclid",
    "gbraid",
    "wbraid",
    "msclkid",
    "yclid",
    "twclid",
    "ttclid",
    "igshid",
    "mc_eid",
    "mc_cid",
    "_hsenc",
    "_hsmi",
    "mkt_tok",
    "ref_src",
    "ref_url",
    "s_cid",
    "oly_enc_id",
    "vero_id",
    "__s",
];
const PREFIXES: &[&str] = &["utm_", "pk_", "mtm_", "hsa_"];

fn is_tracking(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    EXACT.contains(&n.as_str()) || PREFIXES.iter().any(|p| n.starts_with(p))
}

/// `url` without tracking parameters. Everything else (the order, the spelling, the fragment)
/// stays as it was; an address without a query is returned unchanged.
pub fn strip_tracking(url: &str) -> String {
    let (before_fragment, fragment) = match url.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (url, None),
    };
    let Some((base, query)) = before_fragment.split_once('?') else {
        return url.to_string();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|p| !p.is_empty() && !is_tracking(p.split('=').next().unwrap_or("")))
        .collect();
    let mut out = base.to_string();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// A link that may be previewed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The address that is fetched (no tracking parameters, no fragment); also the key of the
    /// preview in the cache.
    pub url: String,
    /// The host of that address: the first server that is contacted.
    pub host: String,
}

impl Target {
    /// `None` when the address is no `https` address of a public-looking name (it is never
    /// fetched; the person can still open it, with the confirmation of the message view).
    pub fn of(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let url = check_open_url(strip_tracking(raw).as_bytes())?;
        Some(Self {
            host: url.host_str()?.to_string(),
            url: url.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracking_parameters_go_and_the_rest_stays() {
        for (from, to) in [
            (
                "https://e.example.invalid/a?x=1&utm_source=n&y=2&fbclid=abc&z#frag",
                "https://e.example.invalid/a?x=1&y=2&z#frag",
            ),
            (
                "https://e.example.invalid/?utm_source=a&UTM_Medium=b",
                "https://e.example.invalid/",
            ),
            ("https://e.example.invalid/p", "https://e.example.invalid/p"),
            (
                "https://e.example.invalid/p#utm_source=x",
                "https://e.example.invalid/p#utm_source=x",
            ),
            (
                "https://e.example.invalid/p?q=utm_source",
                "https://e.example.invalid/p?q=utm_source",
            ),
        ] {
            assert_eq!(strip_tracking(from), to, "{from}");
            // Stripping twice changes nothing more.
            assert_eq!(strip_tracking(to), to);
        }
    }

    #[test]
    fn a_target_is_checked_and_names_the_host() {
        let t = Target::of(" https://News.Example.com./a/b?utm_campaign=x&id=7#top ").unwrap();
        assert_eq!(t.host, "news.example.com");
        assert_eq!(t.url, "https://news.example.com/a/b?id=7");
        for bad in [
            "http://example.com/",
            "https://127.0.0.1/",
            "https://localhost/",
            "https://example.com:8443/",
            "https://u:p@example.com/",
            "javascript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
            "",
            "example.com",
        ] {
            assert_eq!(Target::of(bad), None, "{bad:?}");
        }
    }
}
