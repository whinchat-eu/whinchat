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

use std::cmp::Ordering;
use std::path::Path;

use serde_json::{Value, json};
use whinchat_protocol::{BoxFuture, DataCategory, DataFlow, DataSheet};

use super::fsutil;

/// The repository whose releases are asked, `owner/name`. It is the private
/// repository of the project today; its releases are not visible without
/// sign-in, so GitHub answers 404, which counts as "no update". The public
/// slug is set here when the project is released.
pub const UPDATE_REPO: &str = "chrweiss123/whinchat";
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

// ---- versions ----

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pre {
    Num(u64),
    Text(String),
}

impl Ord for Pre {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            // Numbers rank below text.
            (Self::Num(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Num(_)) => Ordering::Greater,
        }
    }
}

impl PartialOrd for Pre {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A semantic version (`1.2.3`, `1.2.3-alpha.1`); build metadata is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<Pre>,
}

impl Version {
    /// `v1.2.3-rc.1+build5` and `1.2.3` parse; anything else does not.
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        let t = t.strip_prefix('v').unwrap_or(t);
        let t = t.split('+').next()?;
        let (core, pre) = match t.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (t, None),
        };
        let mut nums = core.split('.');
        let mut core3 = [0u64; 3];
        for slot in &mut core3 {
            let part = nums.next()?;
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *slot = part.parse().ok()?;
        }
        if nums.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(p) => p
                .split('.')
                .map(|id| {
                    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    {
                        None
                    } else if id.bytes().all(|b| b.is_ascii_digit()) {
                        id.parse().ok().map(Pre::Num)
                    } else {
                        Some(Pre::Text(id.to_string()))
                    }
                })
                .collect::<Option<Vec<_>>>()?,
        };
        Some(Self { core: core3, pre })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    /// `1.2.3` or `1.2.3-alpha.1`, as shown.
    pub fn text(&self) -> String {
        let mut s = format!("{}.{}.{}", self.core[0], self.core[1], self.core[2]);
        if !self.pre.is_empty() {
            s.push('-');
            let ids: Vec<String> = self
                .pre
                .iter()
                .map(|p| match p {
                    Pre::Num(n) => n.to_string(),
                    Pre::Text(t) => t.clone(),
                })
                .collect();
            s.push_str(&ids.join("."));
        }
        s
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core.cmp(&other.core).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                // A release is above its own pre-releases.
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// ---- reading the answer ----

/// A newer version that exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Available {
    pub version: String,
    /// The page of the release on GitHub: always `https://github.com/<repo>/releases/...`.
    pub url: String,
}

fn safe_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
}

/// `url` when it is a page of the project's releases, else `None`.
pub fn release_url_ok(url: &str, repo: &str) -> bool {
    let prefix = format!("https://github.com/{repo}/releases");
    url.strip_prefix(&prefix).is_some_and(|rest| {
        (rest.is_empty() || rest.starts_with('/')) && !url.chars().any(char::is_control)
    }) && url.len() <= 300
}

/// The newest release above `current` in the answer of the releases API.
/// Pre-releases count only for a program that is a pre-release itself;
/// drafts never. Anything unreadable gives `None`.
pub fn newest_above(current: &Version, body: &str, repo: &str) -> Option<Available> {
    let v: Value = serde_json::from_str(body).ok()?;
    let list = match &v {
        Value::Array(a) => a.as_slice(),
        Value::Object(_) => std::slice::from_ref(&v),
        _ => return None,
    };
    let mut best: Option<(Version, String, String)> = None;
    for r in list.iter().take(100) {
        let flag = |k: &str| r.get(k).and_then(Value::as_bool).unwrap_or(false);
        let Some(tag) = r
            .get("tag_name")
            .and_then(Value::as_str)
            .filter(|t| safe_tag(t))
        else {
            continue;
        };
        let Some(ver) = Version::parse(tag) else {
            continue;
        };
        if flag("draft")
            || ((flag("prerelease") || ver.is_prerelease()) && !current.is_prerelease())
        {
            continue;
        }
        if ver <= *current || best.as_ref().is_some_and(|(b, _, _)| ver <= *b) {
            continue;
        }
        let url = r
            .get("html_url")
            .and_then(Value::as_str)
            .filter(|u| release_url_ok(u, repo))
            .map_or_else(
                || format!("https://github.com/{repo}/releases/tag/{tag}"),
                str::to_string,
            );
        best = Some((ver, tag.to_string(), url));
    }
    best.map(|(ver, _, url)| Available {
        version: ver.text(),
        url,
    })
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
        Box::pin(async move {
            let url = url.ok_or(FetchError::Failed)?;
            // reqwest builds its TLS from the process default.
            whinchat_tls::install_default();
            let client = reqwest::Client::builder()
                // Read as sent, whichever crate of the build turns reqwest's `gzip` on.
                .no_gzip()
                .user_agent(USER_AGENT)
                .https_only(true)
                .tls_version_min(reqwest::tls::Version::TLS_1_2)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .map_err(|_| FetchError::Failed)?;
            let mut response = client
                .get(url)
                .header("Accept", "application/vnd.github+json")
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
            String::from_utf8(body).map_err(|_| FetchError::Failed)
        })
    }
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
}
