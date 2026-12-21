//! The optional update check: asks the GitHub releases API of this project
//! whether a newer version exists and says so. It never downloads or installs
//! anything.
//!
//! Off by default; the person opts in. What leaves the device: one HTTPS GET
//! to `api.github.com` (the releases of [`UPDATE_REPO`]) with the generic
//! User-Agent [`USER_AGENT`], and nothing else: no identifier, no version of
//! this program, no account data. At most one request in 24 hours, counted
//! from the last attempt (a failed one counts too) and kept in a file, so a
//! restart does not ask again. Failures are quiet. The request is made by a
//! [`ReleaseProvider`]; tests use a mock, so no test ever reaches the network.

use std::path::Path;

use serde_json::{Value, json};
use whinchat_protocol::{BoxFuture, DataCategory, DataFlow, DataSheet};

use super::fsutil;
pub use super::update_parse::{Available, Version, newest_above, release_url_ok};

/// The repository whose releases are asked, `owner/name`. It is the private
/// repository of the project today; its releases are not visible without
/// sign-in, so GitHub answers 404, which counts as "no update". The public
/// slug is set here when the project is released.
pub const UPDATE_REPO: &str = "whinchat-eu/whinchat";
/// The only host the check contacts.
pub const API_HOST: &str = "api.github.com";
/// The only identification the request carries.
pub const USER_AGENT: &str = "whinchat-update-check";
/// The key of the flow in the data sheet and the traffic log.
pub const FEATURE: &str = "updates";
/// The least time between two requests.
pub const MIN_INTERVAL_MS: i64 = 24 * 60 * 60 * 1000;
/// The most an answer may be.
pub const MAX_BODY: usize = 256 * 1024;
const MAX_FILE: u64 = 16 * 1024;

/// How a request failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchError {
    /// 404: no releases visible (a private repository, or none yet).
    NotFound,
    /// Anything else (network, status, size). Quiet.
    Failed,
}

/// Fetches the releases of the project: the JSON text of the answer of
/// `GET https://api.github.com/repos/<repo>/releases?per_page=10`.
pub trait ReleaseProvider: Send + Sync {
    fn releases(&self, repo: &str) -> BoxFuture<'_, Result<String, FetchError>>;
}

/// The data sheet of what the application itself sends (apart from the
/// accounts): the update check, an optional flow to a third party.
pub fn data_sheet() -> DataSheet {
    DataSheet {
        backend: "app".into(),
        flows: vec![DataFlow {
            feature: FEATURE.into(),
            hosts: vec![API_HOST.into()],
            categories: vec![DataCategory::Metadata],
            third_party: true,
            optional: true,
        }],
    }
}

// ---- what is kept between runs ----

/// The file `update-state.json`: the opt-in, the last attempt and the notice.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stored {
    pub enabled: bool,
    /// When the last request was made (ms since the epoch); 0 for never.
    pub last_check_ms: i64,
    pub available: Option<Available>,
    /// The version the person dismissed.
    pub dismissed: String,
}

impl Stored {
    pub fn load(path: &Path) -> Self {
        let Some(v) = fsutil::read_bounded(path, MAX_FILE)
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        else {
            return Self::default();
        };
        let version = v
            .get("version")
            .and_then(Value::as_str)
            .and_then(Version::parse)
            .map(|x| x.text());
        let url = v
            .get("url")
            .and_then(Value::as_str)
            .filter(|u| release_url_ok(u, UPDATE_REPO));
        Self {
            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(false),
            last_check_ms: v
                .get("lastCheckMs")
                .and_then(Value::as_i64)
                .filter(|t| *t >= 0)
                .unwrap_or(0),
            available: version.zip(url).map(|(version, url)| Available {
                version,
                url: url.to_string(),
            }),
            dismissed: v
                .get("dismissed")
                .and_then(Value::as_str)
                .and_then(Version::parse)
                .map_or_else(String::new, |x| x.text()),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let v = json!({
            "enabled": self.enabled, "lastCheckMs": self.last_check_ms,
            "version": self.available.as_ref().map(|a| a.version.as_str()),
            "url": self.available.as_ref().map(|a| a.url.as_str()),
            "dismissed": self.dismissed,
        });
        let text = serde_json::to_string_pretty(&v)? + "\n";
        fsutil::write_private_atomic(path, text.as_bytes())
    }

    /// Whether a request may be made at `now_ms`: the check is on and the
    /// last attempt is a day old (a clock that went back counts as due).
    pub fn due(&self, now_ms: i64) -> bool {
        self.enabled
            && (self.last_check_ms == 0
                || now_ms < self.last_check_ms
                || now_ms - self.last_check_ms >= MIN_INTERVAL_MS)
    }
}

/// The address of the releases request. `None` for a repository name that is
/// not `owner/name`, or when the host is not in the application's data sheet:
/// like any other connection, this one only goes to a host the sheet lists.
pub fn releases_url(repo: &str) -> Option<String> {
    let ok = repo.split('/').count() == 2
        && repo.split('/').all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        });
    let url = format!("https://{API_HOST}/repos/{repo}/releases?per_page=10");
    let host = url.strip_prefix("https://")?.split('/').next()?;
    (ok && data_sheet().lists(host)).then_some(url)
}

/// The real provider: one HTTPS request to the GitHub API. It sends no
/// account data and no token (the interface process holds none); TLS is the
/// backends' (rustls through `whinchat-tls`, 1.2 at least, system trust store,
/// no switch to turn the check off).
pub struct Github;

impl ReleaseProvider for Github {
    fn releases(&self, repo: &str) -> BoxFuture<'_, Result<String, FetchError>> {
        let url = releases_url(repo);
        Box::pin(async move { fetch(url.ok_or(FetchError::Failed)?, true).await })
    }
}

/// One GET of `url`, never following a redirect, reading at most [`MAX_BODY`].
/// `https_only` is `false` for the tests' loopback server only.
async fn fetch(url: String, https_only: bool) -> Result<String, FetchError> {
    fetch_via(
        &whinchat_plugin_net::Egress::current(),
        &whinchat_plugin_net::SystemResolver,
        &|ip| ip,
        url,
        https_only,
    )
    .await
}

/// [`fetch`] under explicit settings (tests).
async fn fetch_via(
    egress: &whinchat_plugin_net::Egress,
    resolver: &dyn whinchat_plugin_net::Resolve,
    dial: &(dyn Fn(std::net::IpAddr) -> std::net::IpAddr + Sync),
    url: String,
    https_only: bool,
) -> Result<String, FetchError> {
    // reqwest builds its TLS from the process default.
    whinchat_tls::install_default();
    let builder = reqwest::Client::builder()
        // Read as sent, whichever crate of the build turns reqwest's `gzip` on.
        .no_gzip()
        .user_agent(USER_AGENT)
        .https_only(https_only)
        .tls_version_min(reqwest::tls::Version::TLS_1_2)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15));
    // The proxy, `require_proxy`, `deny_hosts` and the address checks of the network
    // settings apply to it like to every other path (`netconf::guard`).
    let builder = super::netconf::guard(builder, &url, !https_only, egress, resolver, dial)
        .await
        .map_err(|_| FetchError::Failed)?;
    let client = builder.build().map_err(|_| FetchError::Failed)?;
    let mut response = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| FetchError::Failed)?;
    match response.status().as_u16() {
        200 => {}
        404 => return Err(FetchError::NotFound),
        // Rate limit (403, 429), a redirect (3xx) and the rest: quiet failure.
        _ => return Err(FetchError::Failed),
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| FetchError::Failed)? {
        if body.len() + chunk.len() > MAX_BODY {
            return Err(FetchError::Failed);
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).map_err(|_| FetchError::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap_or_else(|| panic!("{s}"))
    }

    #[test]
    fn versions_compare_by_semver_precedence() {
        // The order of the semver specification, lowest first.
        let order = [
            "0.1.0-alpha",
            "0.1.0-alpha.1",
            "0.1.0-alpha.beta",
            "0.1.0-beta",
            "0.1.0-beta.2",
            "0.1.0-beta.11",
            "0.1.0-rc.1",
            "0.1.0",
            "0.1.1",
            "0.2.0",
            "1.0.0",
            "1.0.10",
            "1.10.0",
        ];
        for pair in order.windows(2) {
            assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
            assert!(v(pair[1]) > v(pair[0]));
        }
        assert!(v("0.1.0-alpha.1") < v("0.1.0"));
        assert_eq!(v("v1.2.3"), v("1.2.3"));
        assert_eq!(
            v("1.2.3+build.7"),
            v("1.2.3"),
            "build metadata does not count"
        );
        assert_eq!(v("1.2.3-rc.1+x").text(), "1.2.3-rc.1");
        assert!(v("2.0.0") > v("1.99.99"));
    }

    #[test]
    fn what_is_not_a_version_is_refused() {
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "a.b.c",
            "1.2.x",
            "1..3",
            "-1.2.3",
            "1.2.3-",
            "1.2.3-a..b",
            "1.2.3-ä",
            "latest",
            "1.2.99999999999999999999",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad:?}");
        }
    }

    fn release(tag: &str, pre: bool, draft: bool) -> Value {
        json!({"tag_name": tag, "prerelease": pre, "draft": draft,
               "html_url": format!("https://github.com/{UPDATE_REPO}/releases/tag/{tag}")})
    }

    fn body(list: &[Value]) -> String {
        Value::Array(list.to_vec()).to_string()
    }

    #[test]
    fn the_newest_stable_release_above_the_running_one_is_offered() {
        let cur = v("0.1.0");
        let b = body(&[
            release("v0.3.0-rc.1", true, false),
            release("v0.2.0", false, false),
            release("v0.9.0", false, true),
            release("v0.1.5", false, false),
            release("v0.1.0", false, false),
        ]);
        let a = newest_above(&cur, &b, UPDATE_REPO).unwrap();
        assert_eq!(a.version, "0.2.0");
        assert_eq!(
            a.url,
            format!("https://github.com/{UPDATE_REPO}/releases/tag/v0.2.0")
        );
        // Nothing newer: no notice.
        assert!(newest_above(&v("0.2.0"), &b, UPDATE_REPO).is_none());
        assert!(newest_above(&v("1.0.0"), &b, UPDATE_REPO).is_none());
    }

    #[test]
    fn pre_releases_are_offered_to_pre_releases_only() {
        let b = body(&[
            release("v0.1.0-alpha.2", true, false),
            release("v0.1.0-alpha.1", true, false),
        ]);
        assert!(newest_above(&v("0.0.9"), &b, UPDATE_REPO).is_none());
        assert_eq!(
            newest_above(&v("0.1.0-alpha.1"), &b, UPDATE_REPO)
                .unwrap()
                .version,
            "0.1.0-alpha.2"
        );
        // The release of the same number is newer than its alpha.
        let b = body(&[release("v0.1.0", false, false)]);
        assert_eq!(
            newest_above(&v("0.1.0-alpha.1"), &b, UPDATE_REPO)
                .unwrap()
                .version,
            "0.1.0"
        );
    }

    #[test]
    fn a_foreign_link_is_replaced_and_junk_gives_nothing() {
        let evil =
            json!([{"tag_name":"v9.0.0","html_url":"https://evil.example.invalid/x"}]).to_string();
        let a = newest_above(&v("0.1.0"), &evil, UPDATE_REPO).unwrap();
        assert!(release_url_ok(&a.url, UPDATE_REPO), "{}", a.url);
        let tricky = json!([{"tag_name":"v9.0.0","html_url":format!("https://github.com/{UPDATE_REPO}-evil/releases")}]).to_string();
        assert!(release_url_ok(
            &newest_above(&v("0.1.0"), &tricky, UPDATE_REPO).unwrap().url,
            UPDATE_REPO
        ));
        for junk in [
            "",
            "not json",
            "42",
            "null",
            "[]",
            "[1,2]",
            r#"[{"tag_name":"../../x"}]"#,
            r#"{"message":"Not Found"}"#,
        ] {
            assert!(
                newest_above(&v("0.1.0"), junk, UPDATE_REPO).is_none(),
                "{junk}"
            );
        }
        assert!(release_url_ok(
            &format!("https://github.com/{UPDATE_REPO}/releases"),
            UPDATE_REPO
        ));
        assert!(!release_url_ok(
            &format!("http://github.com/{UPDATE_REPO}/releases"),
            UPDATE_REPO
        ));
        assert!(!release_url_ok(
            "https://github.com/x/y/releases",
            UPDATE_REPO
        ));
    }

    #[test]
    fn the_data_sheet_lists_the_one_host_as_an_optional_third_party_flow() {
        let s = data_sheet();
        assert_eq!(s.flows.len(), 1);
        let f = &s.flows[0];
        assert_eq!(
            (f.feature.as_str(), f.optional, f.third_party),
            ("updates", true, true)
        );
        assert_eq!(f.hosts, ["api.github.com"]);
        assert!(s.lists("api.github.com") && !s.lists("github.com") && !s.lists("example.invalid"));
    }

    #[test]
    fn the_request_goes_only_to_the_host_of_the_data_sheet() {
        let url = releases_url(UPDATE_REPO).unwrap();
        assert!(url.starts_with("https://api.github.com/repos/"));
        assert!(url.ends_with("/releases?per_page=10"));
        for bad in ["", "x", "a/b/c", "a/../b", "a/b c", "a/b?x=1", "/b", "a/"] {
            assert!(releases_url(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn the_request_is_due_after_a_day_and_only_when_on() {
        let mut s = Stored {
            enabled: true,
            ..Stored::default()
        };
        assert!(s.due(1_000), "never asked");
        s.last_check_ms = 1_000_000;
        assert!(!s.due(1_000_000 + MIN_INTERVAL_MS - 1));
        assert!(s.due(1_000_000 + MIN_INTERVAL_MS));
        assert!(s.due(500), "a clock that went back");
        s.enabled = false;
        assert!(!s.due(1_000_000 + 10 * MIN_INTERVAL_MS));
    }

    #[test]
    fn the_state_file_round_trips_and_distrusts_its_content() {
        let dir = super::super::settings::temp_dir("update-state");
        let path = dir.join("update-state.json");
        assert_eq!(Stored::load(&path), Stored::default());
        let s = Stored {
            enabled: true,
            last_check_ms: 12345,
            available: Some(Available {
                version: "0.2.0".into(),
                url: format!("https://github.com/{UPDATE_REPO}/releases/tag/v0.2.0"),
            }),
            dismissed: "0.1.9".into(),
        };
        s.save(&path).unwrap();
        assert_eq!(Stored::load(&path), s);
        std::fs::write(
            &path,
            r#"{"enabled":"yes","lastCheckMs":-5,"version":"1.0.0","url":"https://evil.example.invalid/","dismissed":"x"}"#,
        )
        .unwrap();
        assert_eq!(Stored::load(&path), Stored::default());
    }

    // ---- the request against a local mock server (127.0.0.1, any free port) ----

    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    /// A server on loopback: `reply` gets the request line and writes the
    /// answer to the stream. Returns the base URL and the number of requests.
    fn serve(
        reply: impl Fn(&str, &mut std::net::TcpStream) + Send + 'static,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                count.fetch_add(1, AtomicOrdering::SeqCst);
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut b).is_ok_and(|n| n == 1) {
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                reply(head.lines().next().unwrap_or(""), &mut stream);
            }
        });
        (base, hits)
    }

    fn respond(stream: &mut std::net::TcpStream, status: &str, extra: &str, body: &[u8]) {
        let head = format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    }

    fn list(tags: &[(&str, bool)]) -> String {
        let l: Vec<Value> = tags
            .iter()
            .map(|(t, pre)| release(t, *pre, false))
            .collect();
        Value::Array(l).to_string()
    }

    #[tokio::test]
    async fn a_normal_answer_is_read_and_stable_builds_skip_pre_releases() {
        let body = list(&[
            ("v0.2.0-alpha.1", true),
            ("v0.1.5", false),
            ("v0.1.0", false),
        ]);
        let (base, hits) = serve(move |line, s| {
            assert!(line.starts_with("GET /repos/"), "{line}");
            respond(
                s,
                "200 OK",
                "content-type: application/json\r\n",
                body.as_bytes(),
            );
        });
        let text = fetch(format!("{base}/repos/o/r/releases"), false)
            .await
            .unwrap();
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 1);
        // A stable build is offered the stable release only.
        let a = newest_above(&v("0.1.0"), &text, UPDATE_REPO).unwrap();
        assert_eq!(a.version, "0.1.5");
        // An alpha build sees the newer alpha.
        let a = newest_above(&v("0.1.0-alpha.1"), &text, UPDATE_REPO).unwrap();
        assert_eq!(a.version, "0.2.0-alpha.1");
    }

    #[tokio::test]
    async fn rate_limit_not_found_and_server_errors_fail_quietly() {
        for (status, extra, want) in [
            (
                "403 Forbidden",
                "x-ratelimit-remaining: 0\r\n",
                FetchError::Failed,
            ),
            (
                "429 Too Many Requests",
                "retry-after: 60\r\n",
                FetchError::Failed,
            ),
            ("500 Internal Server Error", "", FetchError::Failed),
            ("404 Not Found", "", FetchError::NotFound),
        ] {
            let (base, hits) = serve(move |_, s| respond(s, status, extra, b"{\"message\":\"x\"}"));
            assert_eq!(
                fetch(format!("{base}/x"), false).await,
                Err(want),
                "{status}"
            );
            assert_eq!(hits.load(AtomicOrdering::SeqCst), 1, "no retry");
        }
    }

    #[tokio::test]
    async fn a_malformed_answer_gives_no_notice() {
        for junk in [
            &b"{not json"[..],
            b"[{\"tag_name\":",
            b"\xff\xfe",
            b"<html>",
        ] {
            let (base, _) = serve(move |_, s| respond(s, "200 OK", "", junk));
            match fetch(format!("{base}/x"), false).await {
                Ok(text) => assert!(newest_above(&v("0.1.0"), &text, UPDATE_REPO).is_none()),
                Err(e) => assert_eq!(e, FetchError::Failed),
            }
        }
    }

    #[tokio::test]
    async fn a_huge_answer_is_refused_without_reading_it_all() {
        let (base, _) = serve(|_, s| {
            let head = "HTTP/1.1 200 OK\r\ncontent-length: 1073741824\r\nconnection: close\r\n\r\n";
            let _ = s.write_all(head.as_bytes());
            let chunk = vec![b' '; 64 * 1024];
            // The client hangs up after MAX_BODY; the write then fails and ends the loop.
            for _ in 0..16_384 {
                if s.write_all(&chunk).is_err() {
                    return;
                }
            }
        });
        assert_eq!(
            fetch(format!("{base}/x"), false).await,
            Err(FetchError::Failed)
        );
    }

    #[tokio::test]
    async fn a_redirect_to_another_host_is_not_followed() {
        let (other, other_hits) = serve(|_, s| respond(s, "200 OK", "", b"[]"));
        let target = format!("{other}/stolen");
        let (base, hits) = serve(move |_, s| {
            respond(s, "302 Found", &format!("location: {target}\r\n"), b"");
        });
        assert_eq!(
            fetch(format!("{base}/x"), false).await,
            Err(FetchError::Failed)
        );
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(
            other_hits.load(AtomicOrdering::SeqCst),
            0,
            "the other host is never asked"
        );
    }

    #[tokio::test]
    async fn the_check_follows_the_proxy_and_the_policy_of_the_network_settings() {
        use crate::core::netconf::test_net::{FakeResolver, direct, manual, proxy};
        let r = FakeResolver {
            known: vec![(API_HOST, "93.184.216.34")],
            ..FakeResolver::default()
        };
        let url = || format!("https://{API_HOST}/repos/o/r/releases");
        let (purl, seen) = proxy();
        assert_eq!(
            fetch_via(&manual(&purl, true), &r, &|ip| ip, url(), true).await,
            Err(FetchError::Failed)
        );
        assert_eq!(
            seen.lock().unwrap().clone(),
            [format!("CONNECT {API_HOST}:443 HTTP/1.1")]
        );
        assert!(r.asked.lock().unwrap().is_empty());
        // The policy wants a proxy and none applies; the host is denied.
        for e in [direct(true, &[]), direct(false, &["api.github.com"])] {
            assert_eq!(
                fetch_via(&e, &r, &|ip| ip, url(), true).await,
                Err(FetchError::Failed)
            );
        }
        assert!(
            r.asked.lock().unwrap().is_empty(),
            "no lookup, no connection"
        );
    }

    #[tokio::test]
    async fn plain_http_is_refused_before_any_connection() {
        let (base, hits) = serve(|_, s| respond(s, "200 OK", "", b"[]"));
        assert_eq!(
            fetch(format!("{base}/x"), true).await,
            Err(FetchError::Failed)
        );
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 0);
    }

    #[test]
    fn the_real_provider_asks_one_https_url_on_the_one_host() {
        let url = releases_url(UPDATE_REPO).unwrap();
        assert!(url.starts_with("https://api.github.com/repos/"));
        // The notice carries a link to read, nothing to download or run.
        let a = newest_above(&v("0.1.0"), &list(&[("v0.2.0", false)]), UPDATE_REPO).unwrap();
        assert!(a.url.starts_with("https://github.com/") && a.url.contains("/releases"));
    }

    #[test]
    fn alpha_versions_order_numerically_below_the_release() {
        let order = [
            "0.1.0-alpha.1",
            "0.1.0-alpha.2",
            "0.1.0-alpha.10",
            "0.1.0-beta.1",
            "0.1.0",
        ];
        for p in order.windows(2) {
            assert!(v(p[0]) < v(p[1]), "{} < {}", p[0], p[1]);
        }
        // Offered in that order, too.
        let b = list(&[
            ("v0.1.0", false),
            ("v0.1.0-alpha.2", true),
            ("v0.1.0-alpha.1", true),
        ]);
        assert_eq!(
            newest_above(&v("0.1.0-alpha.1"), &b, UPDATE_REPO)
                .unwrap()
                .version,
            "0.1.0"
        );
        let b = list(&[("v0.1.0-alpha.2", true), ("v0.1.0-alpha.1", true)]);
        assert_eq!(
            newest_above(&v("0.1.0-alpha.1"), &b, UPDATE_REPO)
                .unwrap()
                .version,
            "0.1.0-alpha.2"
        );
        assert!(newest_above(&v("0.1.0-alpha.2"), &b, UPDATE_REPO).is_none());
        assert!(newest_above(&v("0.1.0"), &b, UPDATE_REPO).is_none());
    }
}
