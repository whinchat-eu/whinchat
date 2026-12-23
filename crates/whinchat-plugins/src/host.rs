//! The host API a plugin can call, and the provider behind `http_get`.
//!
//! Imports of the module (`"whinchat"` namespace), all taking and returning `i32`:
//!
//! * `log(ptr, len)`: needs `log`. Text is cut at [`crate::Limits::max_log_bytes`] per call.
//! * `http_get(url_ptr, url_len, out_ptr, out_cap) -> i32`: needs `net.http_get`. Writes
//!   the response body to `out_ptr` and returns its length, or a negative `ERR_*` code.

use std::sync::Arc;

use url::{Host, Url};

pub const ERR_DENIED: i32 = -1;
pub const ERR_URL: i32 = -2;
pub const ERR_LIMIT: i32 = -3;
pub const ERR_PROVIDER: i32 = -4;
pub const ERR_TOO_LARGE: i32 = -5;
pub const ERR_MEMORY: i32 = -6;

/// Longest URL a plugin may pass.
pub const MAX_URL_BYTES: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// No network access is configured, or the request failed.
    Failed(String),
}

/// Does the actual GET. The interface's real one is `whinchat-plugin-net` (TLS 1.2+, redirects
/// only to listed hosts, checked and pinned addresses, size and time caps); tests supply
/// [`MockHttp`]. The URL has already passed [`check_url`]: https, port 443, host on the
/// plugin's allowlist.
pub trait HttpProvider: Send + Sync {
    fn get(&self, url: &Url, max_bytes: usize) -> Result<Vec<u8>, HttpError>;
}

/// The default: there is no network.
pub struct NoNetwork;

impl HttpProvider for NoNetwork {
    fn get(&self, _: &Url, _: usize) -> Result<Vec<u8>, HttpError> {
        Err(HttpError::Failed("no network provider configured".into()))
    }
}

/// A provider that answers from a closure, for tests and demos. Never touches the network.
type Handler = Box<dyn Fn(&Url) -> Result<Vec<u8>, HttpError> + Send + Sync>;

pub struct MockHttp {
    handler: Handler,
}

impl MockHttp {
    pub fn provider(
        handler: impl Fn(&Url) -> Result<Vec<u8>, HttpError> + Send + Sync + 'static,
    ) -> Arc<dyn HttpProvider> {
        Arc::new(MockHttp {
            handler: Box::new(handler),
        })
    }
}

impl HttpProvider for MockHttp {
    fn get(&self, url: &Url, _max_bytes: usize) -> Result<Vec<u8>, HttpError> {
        (self.handler)(url)
    }
}

/// Checks a URL a plugin wants to fetch: https only, no credentials, a DNS name (no IP
/// literal) that is on the allowlist exactly, port 443 only.
pub fn check_url(raw: &[u8], allowed_hosts: &[String]) -> Result<Url, i32> {
    if raw.len() > MAX_URL_BYTES {
        return Err(ERR_URL);
    }
    let s = std::str::from_utf8(raw).map_err(|_| ERR_URL)?;
    if s.bytes()
        .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\')
    {
        return Err(ERR_URL);
    }
    let mut url = Url::parse(s).map_err(|_| ERR_URL)?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err(ERR_URL);
    }
    if url.port().is_some_and(|p| p != 443) {
        return Err(ERR_URL);
    }
    // The `url` crate has lower-cased the name and turned IDNA into punycode; one trailing
    // dot ("host.example.") names the same host and is dropped, so every later step (the
    // allowlist, the request, the redirect check) sees one spelling.
    let host = match url.host() {
        Some(Host::Domain(d)) => d.strip_suffix('.').unwrap_or(d).to_string(),
        _ => return Err(ERR_URL),
    };
    if !allowed_hosts.contains(&host) {
        return Err(ERR_URL);
    }
    url.set_host(Some(&host)).map_err(|_| ERR_URL)?;
    // Percent-encoding and punycode make the normal form longer: it must fit the limit too, or
    // the interface refuses the URL that is passed on and the plugin hears of a failed request.
    if url.as_str().len() > MAX_URL_BYTES {
        return Err(ERR_URL);
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts() -> Vec<String> {
        vec!["gifs.example.invalid".into()]
    }

    #[test]
    fn url_rules() {
        assert!(check_url(b"https://gifs.example.invalid/v1/search?q=a", &hosts()).is_ok());
        assert!(check_url(b"https://GIFS.example.invalid:443/x", &hosts()).is_ok());
        for bad in [
            "http://gifs.example.invalid/",
            "https://gifs.example.invalid:8443/",
            "https://other.example.invalid/",
            "https://gifs.example.invalid.evil.invalid/",
            "https://evil.invalid/@gifs.example.invalid",
            "https://user:pw@gifs.example.invalid/",
            "https://user@gifs.example.invalid/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://2130706433/",
            "file:///etc/passwd",
            "ftp://gifs.example.invalid/",
            "https://gifs.example.invalid/ x",
            "https://gifs.example.invalid\\@evil.invalid/",
            "https://gifs.example.invalid/\n",
            "//gifs.example.invalid/",
            "",
        ] {
            assert_eq!(check_url(bad.as_bytes(), &hosts()), Err(ERR_URL), "{bad}");
        }
        // One trailing dot and an upper-case or IDNA spelling are the same host, and the URL
        // that comes back carries the one spelling.
        for same in [
            "https://gifs.example.invalid./x",
            "https://GIFS.Example.Invalid./x",
            "https://gifs.example.invalid%2e/x",
        ] {
            let u = check_url(same.as_bytes(), &hosts()).unwrap();
            assert_eq!(u.as_str(), "https://gifs.example.invalid/x", "{same}");
        }
        assert_eq!(
            check_url(b"https://gifs.example.invalid../x", &hosts()),
            Err(ERR_URL)
        );
        let idn = vec!["xn--bcher-kva.example.invalid".to_string()];
        assert!(check_url("https://Bücher.example.invalid/".as_bytes(), &idn).is_ok());
        assert_eq!(check_url(&[0xff, 0xfe], &hosts()), Err(ERR_URL));
        let long = format!("https://gifs.example.invalid/{}", "a".repeat(MAX_URL_BYTES));
        assert_eq!(check_url(long.as_bytes(), &hosts()), Err(ERR_URL));
    }

    #[test]
    fn the_normal_form_fits_the_limit_too() {
        // 2029 bytes as written, 6029 percent-encoded: the interface would refuse that URL.
        let wide = format!("https://gifs.example.invalid/{}", "é".repeat(1000));
        assert!(wide.len() <= MAX_URL_BYTES);
        assert_eq!(check_url(wide.as_bytes(), &hosts()), Err(ERR_URL));
        let ok = format!("https://gifs.example.invalid/{}", "é".repeat(100));
        let u = check_url(ok.as_bytes(), &hosts()).unwrap();
        assert_eq!(check_url(u.as_str().as_bytes(), &hosts()), Ok(u));
    }
}
