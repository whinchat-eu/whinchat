//! The settings of the crash reports: a small JSON file in the configuration folder.
//!
//! Everything defaults to "off" and "empty": no local report is written, there is no upload
//! address, host names are not included. `policy_locked` is **not** stored: a policy layer
//! sets it at run time (see `docs/crash-reports.md`).

use std::path::Path;

use serde::{Deserialize, Serialize};
use url::Url;

pub const FILE: &str = "crash-reports.json";
const MAX_FILE: u64 = 8 * 1024;
pub const MAX_URL_BYTES: usize = 512;
/// How long reports are kept, in days (the default and the bounds of the setting).
pub const DEFAULT_RETENTION_DAYS: u32 = 14;
pub const MAX_RETENTION_DAYS: u32 = 365;

/// What the person chose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Keep a local report when something crashes. Default off: nothing is written.
    pub keep_local: bool,
    /// Add the host names of the person's servers to a report at review time (the box in the
    /// review dialog starts from this).
    pub include_hosts: bool,
    /// Where "Send" posts a report. Empty by default; `https` only (see [`validate_upload_url`]).
    pub upload_url: String,
    /// Reports older than this are deleted.
    pub retention_days: u32,
    /// A policy forbids crash reports (set at run time, never read from or written to the file).
    #[serde(skip)]
    pub crash_reports_policy_locked: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keep_local: false,
            include_hosts: false,
            upload_url: String::new(),
            retention_days: DEFAULT_RETENTION_DAYS,
            crash_reports_policy_locked: false,
        }
    }
}

impl Settings {
    /// The hook of the policy layer: crash reports are allowed unless a policy says no. While
    /// this is false nothing is recorded, nothing can be reviewed or sent, and the page shows why.
    pub fn crash_reports_allowed(&self) -> bool {
        !self.crash_reports_policy_locked
    }

    /// Whether a crash is recorded now.
    pub fn recording(&self) -> bool {
        self.keep_local && self.crash_reports_allowed()
    }

    /// Reads the file; a missing, broken or oversized file gives the defaults, and so does each
    /// value that is wrong on its own. The upload address is kept only if it is valid.
    pub fn load(path: &Path) -> Self {
        let Some(text) = read_bounded(path) else {
            return Self::default();
        };
        let mut s: Self = serde_json::from_str(&text).unwrap_or_default();
        s.crash_reports_policy_locked = false;
        s.retention_days = s.retention_days.clamp(1, MAX_RETENTION_DAYS);
        if !s.upload_url.is_empty() && validate_upload_url(&s.upload_url).is_err() {
            s.upload_url.clear();
        }
        s
    }

    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).unwrap_or_default();
        text.push('\n');
        text
    }

    /// The host of the upload address, or `""`.
    pub fn upload_host(&self) -> String {
        validate_upload_url(&self.upload_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default()
    }
}

fn read_bounded(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_FILE + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_FILE).then_some(text)
}

/// Why an upload address is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlError {
    TooLong,
    /// Not an address at all.
    Invalid,
    /// Only `https`.
    NotHttps,
    /// A user name or password in the address.
    Credentials,
    /// A query or a fragment: a token in the address would sit in the settings file.
    QueryOrFragment,
    /// No host, or a host that is not a name or an address.
    NoHost,
}

impl UrlError {
    /// The key of the text the settings page shows (`crash-url-error-<key>`).
    pub fn key(self) -> &'static str {
        match self {
            Self::TooLong => "long",
            Self::Invalid => "invalid",
            Self::NotHttps => "https",
            Self::Credentials => "credentials",
            Self::QueryOrFragment => "query",
            Self::NoHost => "host",
        }
    }
}

/// An upload address: `https`, a host, no credentials, no query, no fragment, no control or blank
/// characters, at most [`MAX_URL_BYTES`]. The empty address is "no upload" and is not valid here.
pub fn validate_upload_url(raw: &str) -> Result<Url, UrlError> {
    let raw = raw.trim();
    if raw.len() > MAX_URL_BYTES {
        return Err(UrlError::TooLong);
    }
    if raw.is_empty()
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(UrlError::Invalid);
    }
    let url = Url::parse(raw).map_err(|_| UrlError::Invalid)?;
    if url.scheme() != "https" {
        return Err(UrlError::NotHttps);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlError::Credentials);
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(UrlError::QueryOrFragment);
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(UrlError::NoHost);
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_off_and_empty() {
        let s = Settings::default();
        assert!(!s.keep_local && !s.include_hosts && s.upload_url.is_empty());
        assert!(!s.recording());
        assert!(s.crash_reports_allowed());
        assert_eq!(s.retention_days, DEFAULT_RETENTION_DAYS);
    }

    #[test]
    fn a_policy_lock_stops_recording_and_is_never_stored() {
        let mut s = Settings {
            keep_local: true,
            ..Settings::default()
        };
        assert!(s.recording());
        s.crash_reports_policy_locked = true;
        assert!(!s.recording() && !s.crash_reports_allowed());
        assert!(!s.to_json().contains("olicy"), "{}", s.to_json());
        // A file that says it is locked (or unlocked) changes nothing: the policy layer decides.
        let dir = std::env::temp_dir().join(format!("wc-crash-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join(FILE);
        std::fs::write(&f, r#"{"keepLocal":true,"crashReportsPolicyLocked":true}"#).unwrap();
        assert!(!Settings::load(&f).crash_reports_policy_locked);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn load_survives_garbage_and_checks_the_address() {
        let dir = std::env::temp_dir().join(format!("wc-crash-cfg2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join(FILE);
        assert_eq!(Settings::load(&f), Settings::default());
        std::fs::write(&f, "not json").unwrap();
        assert_eq!(Settings::load(&f), Settings::default());
        std::fs::write(&f, vec![b' '; 100_000]).unwrap();
        assert_eq!(Settings::load(&f), Settings::default());
        std::fs::write(
            &f,
            r#"{"keepLocal":true,"uploadUrl":"http://x.example.invalid/","retentionDays":99999}"#,
        )
        .unwrap();
        let s = Settings::load(&f);
        assert!(s.keep_local && s.upload_url.is_empty());
        assert_eq!(s.retention_days, MAX_RETENTION_DAYS);
        std::fs::write(
            &f,
            r#"{"uploadUrl":"https://crash.example.invalid/in","retentionDays":0}"#,
        )
        .unwrap();
        let s = Settings::load(&f);
        assert_eq!(s.upload_host(), "crash.example.invalid");
        assert_eq!(s.retention_days, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn upload_addresses() {
        assert!(validate_upload_url("https://crash.example.invalid/v1/reports").is_ok());
        assert!(validate_upload_url(" https://crash.example.invalid:8443/ ").is_ok());
        assert!(
            validate_upload_url("https://10.0.0.5/in").is_ok(),
            "an internal server is allowed"
        );
        for (bad, why) in [
            ("", UrlError::Invalid),
            ("http://crash.example.invalid/", UrlError::NotHttps),
            ("ftp://crash.example.invalid/", UrlError::NotHttps),
            ("javascript:alert(1)", UrlError::NotHttps),
            ("file:///etc/passwd", UrlError::NotHttps),
            ("https://u:p@crash.example.invalid/", UrlError::Credentials),
            ("https://u@crash.example.invalid/", UrlError::Credentials),
            (
                "https://crash.example.invalid/?token=1",
                UrlError::QueryOrFragment,
            ),
            (
                "https://crash.example.invalid/#x",
                UrlError::QueryOrFragment,
            ),
            ("https://", UrlError::Invalid),
            ("https://a b.example.invalid/", UrlError::Invalid),
            ("https://crash.example.invalid/\nx", UrlError::Invalid),
            ("crash.example.invalid", UrlError::Invalid),
        ] {
            assert_eq!(validate_upload_url(bad).err(), Some(why), "{bad:?}");
        }
        let long = format!("https://example.invalid/{}", "a".repeat(600));
        assert_eq!(validate_upload_url(&long).err(), Some(UrlError::TooLong));
    }
}
