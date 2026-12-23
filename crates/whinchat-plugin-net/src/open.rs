//! The open mode: one GET of a page or a picture that the *person* chose by clicking a link
//! (link previews), run by the interface process. Same transport as the plugin mode (every
//! hop resolved, every address public, the connection pinned to the checked addresses,
//! TLS 1.2 or newer, no cookies, no credentials, no referrer, no compression; through the proxy of the network settings when one applies, see `egress`), with
//! these differences:
//!
//! * The host is not on a list. Any public DNS name is allowed, and so is a redirect to any
//!   other one, **but every hop passes the whole check again** (URL rules, resolution, the
//!   address check, the pin). A hop to a private address, a port other than 443, a downgrade
//!   to `http` or an address literal ends the request.
//! * The answer must be what the caller asked for (HTML, or a picture), by `Content-Type`.
//! * A page is read only up to the cap (the head of a page is all that is needed); a picture
//!   over its cap is refused.
//! * The request carries a generic `User-Agent` (no program name, no version), no
//!   `Accept-Language`, no `Referer`.

use url::{Host, Url};
use whinchat_plugins::host::MAX_URL_BYTES;

use crate::provider::{Expect, Scope, Spec};
use crate::{Fail, PluginHttp};

/// The most bytes of a page that are read (the head of the page is in there).
pub const MAX_PAGE_BYTES: usize = 256 * 1024;
/// The most bytes of a picture that are read; a longer one is refused.
pub const MAX_PICTURE_BYTES: usize = 2 * 1024 * 1024;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; LinkPreview)";
const ACCEPT_HTML: &str = "text/html,application/xhtml+xml;q=0.9";
const ACCEPT_IMAGE: &str = "image/png,image/jpeg,image/gif,image/webp";

/// What is fetched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A web page (`text/html` or `application/xhtml+xml`), cut at [`MAX_PAGE_BYTES`].
    Page,
    /// A picture (`image/*`) of at most [`MAX_PICTURE_BYTES`].
    Picture,
}

/// What came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub body: Vec<u8>,
    /// The host of the last hop (after redirects), lower case.
    pub host: String,
    /// The address of the last hop (after redirects): the base for relative addresses in the
    /// page.
    pub url: String,
}

/// The URL rules of the open mode: `https`, port 443, no credentials, a DNS name with at least
/// one dot (no address literal, no single label such as `localhost`), no `.local`,
/// `.localhost`, `.internal`, no control, blank or backslash. One trailing dot is dropped and
/// the fragment is cut. The address check of the resolver comes on top (`addr::is_public`).
#[allow(clippy::case_sensitive_file_extension_comparisons)] // host names, already lower case
pub fn check_open_url(raw: &[u8]) -> Option<Url> {
    if raw.is_empty() || raw.len() > MAX_URL_BYTES {
        return None;
    }
    let s = std::str::from_utf8(raw).ok()?;
    if s.bytes()
        .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\')
    {
        return None;
    }
    let mut url = Url::parse(s).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    if url.port().is_some_and(|p| p != 443) {
        return None;
    }
    let host = match url.host() {
        Some(Host::Domain(d)) => d.strip_suffix('.').unwrap_or(d).to_string(),
        _ => return None,
    };
    // `name.internal..` loses one dot above; a second one would hide the suffix checks below.
    if !host.contains('.')
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || host.ends_with(".local")
        || host.ends_with(".localhost")
        || host.ends_with(".internal")
        || host.ends_with(".home.arpa")
        // A name that is only digits and dots is an address in a spelling the resolver may accept.
        || host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return None;
    }
    url.set_host(Some(&host)).ok()?;
    url.set_fragment(None);
    // Percent-encoding and punycode make the normal form longer: it must fit the limit too, or
    // the URL that is passed on would not pass these rules again.
    (url.as_str().len() <= MAX_URL_BYTES).then_some(url)
}

/// The URL of a redirect, read against the URL that was requested; `None` when it breaks the
/// rules of [`check_open_url`].
pub fn next_hop_open(current: &Url, location: &[u8]) -> Option<Url> {
    if location.is_empty() || location.len() > MAX_URL_BYTES {
        return None;
    }
    let text = std::str::from_utf8(location).ok()?;
    if text
        .bytes()
        .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\')
    {
        return None;
    }
    let next = current.join(text).ok()?;
    check_open_url(next.as_str().as_bytes())
}

/// Does the `Content-Type` header fit what was asked for?
pub(crate) fn type_matches(expect: Expect, content_type: Option<&str>) -> bool {
    let essence = content_type
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().to_ascii_lowercase());
    match expect {
        Expect::Any => true,
        Expect::Html => matches!(
            essence.as_deref(),
            Some("text/html" | "application/xhtml+xml")
        ),
        Expect::Image => essence.as_deref().is_some_and(|e| e.starts_with("image/")),
    }
}

impl PluginHttp {
    /// One GET of `url` in the open mode (see the module documentation). `client` is the key of
    /// the rate limit and the name in the connection log lines (one per hop, host only).
    ///
    /// # Errors
    /// [`Fail::Url`] for a URL (or a redirect) that breaks the rules, [`Fail::Limit`],
    /// [`Fail::Blocked`] for a name with a non-public address, [`Fail::TooLarge`] for a
    /// picture over its cap, [`Fail::Failed`] for the rest (no answer, status, certificate,
    /// compression, wrong content type, time).
    pub async fn get_open(&self, client: &str, url: &[u8], kind: Kind) -> Result<Fetched, Fail> {
        let first = check_open_url(url).ok_or(Fail::Url)?;
        let _slot = self
            .gate
            .enter(client, std::time::Instant::now())
            .map_err(|_| Fail::Limit)?;
        let spec = match kind {
            Kind::Page => Spec {
                max: MAX_PAGE_BYTES,
                truncate: true,
                expect: Expect::Html,
                user_agent: USER_AGENT,
                accept: Some(ACCEPT_HTML),
            },
            Kind::Picture => Spec {
                max: MAX_PICTURE_BYTES,
                truncate: false,
                expect: Expect::Image,
                user_agent: USER_AGENT,
                accept: Some(ACCEPT_IMAGE),
            },
        };
        tokio::time::timeout(self.total, self.follow(client, Scope::Open, spec, first))
            .await
            .unwrap_or(Err(Fail::Failed))
            .map(|a| Fetched {
                body: a.body,
                host: a.url.host_str().unwrap_or_default().to_string(),
                url: a.url.to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_looking_https_names_pass() {
        for ok in [
            "https://example.com/",
            "https://Example.COM./a/b?c=d#frag",
            "https://sub.example.co.uk:443/x",
            "https://xn--bcher-kva.example/",
        ] {
            let u = check_open_url(ok.as_bytes()).unwrap_or_else(|| panic!("{ok}"));
            assert!(u.fragment().is_none(), "{ok}");
        }
        for bad in [
            "",
            "http://example.com/",
            "https://example.com:8443/",
            "https://user@example.com/",
            "https://user:pw@example.com/",
            "https://localhost/",
            "https://intranet/",
            "https://printer.local/",
            "https://a.localhost/",
            "https://router.home.arpa/",
            "https://x.internal/",
            "https://x.internal../",
            "https://example.com../",
            "https://127.0.0.1/",
            "https://2130706433/",
            "https://0x7f.1/",
            "https://[::1]/",
            "https://1.2.3.4/",
            "ftp://example.com/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,x",
            "https://example.com/a b",
            "https://example.com/\n",
            "https://example.com\\@evil.invalid/",
            "//example.com/",
            "https://.example.com/",
            "https://a..example.com/",
        ] {
            assert!(check_open_url(bad.as_bytes()).is_none(), "{bad:?}");
        }
        assert!(check_open_url(&[0xff, 0xfe]).is_none());
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL_BYTES));
        assert!(check_open_url(long.as_bytes()).is_none());
    }

    #[test]
    fn the_normal_form_passes_the_rules_again() {
        // Found by fuzzing: a URL within the limit whose percent-encoded normal form was not
        // was accepted, and the URL passed on was then refused by these same rules.
        let quoted = format!("https://example.com/{}", "\"".repeat(MAX_URL_BYTES / 2));
        assert!(quoted.len() <= MAX_URL_BYTES);
        assert!(check_open_url(quoted.as_bytes()).is_none());
        let wide = format!("https://example.com/{}", "\u{fc}".repeat(MAX_URL_BYTES / 4));
        assert!(check_open_url(wide.as_bytes()).is_none());
        for ok in [
            format!("https://example.com/{}", "\"".repeat(100)),
            "https://B\u{fc}cher.example/\u{fc}?q=\u{fc}#f".to_string(),
            format!("https://example.com/{}", "a".repeat(MAX_URL_BYTES - 20)),
        ] {
            let u = check_open_url(ok.as_bytes()).expect(&ok);
            assert!(u.as_str().len() <= MAX_URL_BYTES);
            assert_eq!(check_open_url(u.as_str().as_bytes()), Some(u));
        }
    }

    #[test]
    fn a_redirect_may_leave_the_host_but_not_the_rules() {
        let base = Url::parse("https://a.example.com/x/y").unwrap();
        assert_eq!(
            next_hop_open(&base, b"/z").unwrap().as_str(),
            "https://a.example.com/z"
        );
        assert_eq!(
            next_hop_open(&base, b"https://b.example.org/p#f")
                .unwrap()
                .as_str(),
            "https://b.example.org/p"
        );
        for bad in [
            "http://b.example.org/",
            "https://b.example.org:8443/",
            "https://127.0.0.1/",
            "https://localhost/",
            "https://u:p@b.example.org/",
            "javascript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
            "",
            "https://b.example.org/ x",
        ] {
            assert!(next_hop_open(&base, bad.as_bytes()).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn the_content_type_must_fit() {
        assert!(type_matches(Expect::Any, None));
        assert!(type_matches(Expect::Html, Some("text/html; charset=utf-8")));
        assert!(type_matches(Expect::Html, Some("Application/XHTML+xml")));
        assert!(!type_matches(Expect::Html, Some("image/png")));
        assert!(!type_matches(Expect::Html, Some("text/plain")));
        assert!(!type_matches(Expect::Html, None));
        assert!(type_matches(Expect::Image, Some("image/png")));
        assert!(!type_matches(Expect::Image, Some("text/html")));
        assert!(!type_matches(Expect::Image, None));
    }
}
