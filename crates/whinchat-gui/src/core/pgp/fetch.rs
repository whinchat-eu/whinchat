//! The two kinds of request this feature makes, both only when the person asks:
//! a Web Key Directory lookup and a key server lookup. One HTTPS GET each,
//! through the same TLS setup as the update check (rustls through
//! `whinchat-tls`, TLS 1.2 or newer, the system's trust store, no setting that
//! turns the checks off), never following a redirect, with a size and a time
//! limit. The request carries no cookie, no identifier and no version.

use whinchat_protocol::BoxFuture;

/// The most bytes of an answer.
pub const MAX_BODY: usize = whinchat_pgp::keys::MAX_IMPORT_BYTES;
const USER_AGENT: &str = "whinchat-keys";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchError {
    NotFound,
    Failed,
}

/// Fetches what an address points to.
pub trait Fetcher: Send + Sync {
    fn get(&self, url: String) -> BoxFuture<'static, Result<Vec<u8>, FetchError>>;
}

/// The real thing.
pub struct Https;

impl Fetcher for Https {
    fn get(&self, url: String) -> BoxFuture<'static, Result<Vec<u8>, FetchError>> {
        // Plain HTTP is for a key server on this machine only (the address check
        // in `whinchat_pgp::discovery::ServerBase` lets nothing else through).
        let https_only = !is_loopback(&url);
        Box::pin(async move { fetch(url, https_only).await })
    }
}

pub(super) fn is_loopback(url: &str) -> bool {
    let rest = url.strip_prefix("http://").unwrap_or("");
    let host = rest.split(['/', ':']).next().unwrap_or("");
    host == "localhost" || host == "127.0.0.1" || rest.starts_with("[::1]")
}

pub(super) async fn fetch(url: String, https_only: bool) -> Result<Vec<u8>, FetchError> {
    whinchat_tls::install_default();
    let client = reqwest::Client::builder()
        .no_gzip()
        .user_agent(USER_AGENT)
        .https_only(https_only)
        .tls_version_min(reqwest::tls::Version::TLS_1_2)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|_| FetchError::Failed)?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| FetchError::Failed)?;
    match response.status().as_u16() {
        200 => {}
        404 => return Err(FetchError::NotFound),
        _ => return Err(FetchError::Failed),
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| FetchError::Failed)? {
        if body.len() + chunk.len() > MAX_BODY {
            return Err(FetchError::Failed);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
