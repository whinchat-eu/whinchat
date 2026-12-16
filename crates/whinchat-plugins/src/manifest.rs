//! The plugin manifest: what the plugin is, which module it runs (with its SHA-256) and
//! which permissions it asks for. The manifest is untrusted input.

use std::collections::BTreeSet;
use std::fmt;

use serde::Deserialize;

use crate::API_VERSION;

/// Largest manifest file that is read.
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024;
const MAX_HOSTS: usize = 16;
const MAX_PERMISSIONS: usize = 8;

/// A capability of the host API. Declared in the manifest, granted by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Permission {
    /// `log`: the plugin may hand short texts to the host's log (bounded, never content-bearing by contract).
    Log,
    /// `http_get`: HTTPS GET requests to the hosts listed in the manifest, via the host's provider.
    HttpGet,
}

impl Permission {
    pub const ALL: [Permission; 2] = [Permission::Log, Permission::HttpGet];

    pub fn as_str(self) -> &'static str {
        match self {
            Permission::Log => "log",
            Permission::HttpGet => "net.http_get",
        }
    }

    pub fn parse(s: &str) -> Option<Permission> {
        Permission::ALL.into_iter().find(|p| p.as_str() == s)
    }
}

/// A validated manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub description: String,
    /// File name of the module, in the plugin's own folder.
    pub module: String,
    /// SHA-256 of the module file.
    pub sha256: [u8; 32],
    pub permissions: BTreeSet<Permission>,
    /// Hosts `http_get` may reach (lower-case names, no IP literals, port 443 only).
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    TooLarge,
    Json(String),
    Invalid(&'static str),
    ApiVersion(u32),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManifestError::TooLarge => {
                write!(f, "manifest is larger than {MAX_MANIFEST_BYTES} bytes")
            }
            ManifestError::Json(e) => write!(f, "manifest is not valid: {e}"),
            ManifestError::Invalid(what) => write!(f, "manifest field invalid: {what}"),
            ManifestError::ApiVersion(v) => write!(
                f,
                "plugin API version {v} is not supported (this is {API_VERSION})"
            ),
        }
    }
}

impl std::error::Error for ManifestError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    name: String,
    version: String,
    api_version: u32,
    module: String,
    sha256: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    hosts: Vec<String>,
}

/// Parses and validates a manifest.
pub fn parse(bytes: &[u8]) -> Result<Manifest, ManifestError> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooLarge);
    }
    let raw: Raw = serde_json::from_slice(bytes).map_err(|e| ManifestError::Json(e.to_string()))?;
    if raw.api_version != API_VERSION {
        return Err(ManifestError::ApiVersion(raw.api_version));
    }
    if !valid_name(&raw.name) {
        return Err(ManifestError::Invalid("name"));
    }
    if !valid_version(&raw.version) {
        return Err(ManifestError::Invalid("version"));
    }
    if !valid_module_file(&raw.module) {
        return Err(ManifestError::Invalid("module"));
    }
    let sha256 = parse_sha256(&raw.sha256).ok_or(ManifestError::Invalid("sha256"))?;
    if raw.description.chars().count() > 200 || raw.description.chars().any(char::is_control) {
        return Err(ManifestError::Invalid("description"));
    }
    if raw.permissions.len() > MAX_PERMISSIONS {
        return Err(ManifestError::Invalid("permissions"));
    }
    let mut permissions = BTreeSet::new();
    for p in &raw.permissions {
        let p = Permission::parse(p).ok_or(ManifestError::Invalid("permissions"))?;
        if !permissions.insert(p) {
            return Err(ManifestError::Invalid("permissions"));
        }
    }
    if raw.hosts.len() > MAX_HOSTS || !raw.hosts.iter().all(|h| valid_host(h)) {
        return Err(ManifestError::Invalid("hosts"));
    }
    // Hosts only make sense with `net.http_get`, and `net.http_get` needs at least one.
    if permissions.contains(&Permission::HttpGet) == raw.hosts.is_empty() {
        return Err(ManifestError::Invalid("hosts"));
    }
    let mut hosts = raw.hosts;
    hosts.sort();
    hosts.dedup();
    Ok(Manifest {
        name: raw.name,
        version: raw.version,
        description: raw.description,
        module: raw.module,
        sha256,
        permissions,
        hosts,
    })
}

fn valid_name(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=40).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-' || *c == b'_')
}

fn valid_version(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'+' | b'-'))
}

/// A plain file name ending in `.wasm`: no directory part, no hidden file.
fn valid_module_file(s: &str) -> bool {
    s.len() <= 64
        && s.strip_suffix(".wasm").is_some_and(|stem| !stem.is_empty())
        && !s.starts_with('.')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        && !s.contains("..")
}

fn parse_sha256(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// Lower-case DNS name with at least two labels whose last label is not all digits (so no IPv4 literal).
fn valid_host(s: &str) -> bool {
    if s.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = s.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
        && labels
            .last()
            .is_some_and(|l| !l.bytes().all(|c| c.is_ascii_digit()))
}

/// Hex form of a digest (for the permission file and messages).
pub fn hex(d: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(64);
    for b in d {
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn m(extra: &str) -> String {
        format!(
            r#"{{"name":"gif-search","version":"1.0.0","api_version":1,"module":"gif.wasm","sha256":"{SHA}"{extra}}}"#
        )
    }

    #[test]
    fn minimal_and_full() {
        let ok = parse(m("").as_bytes()).unwrap();
        assert!(ok.permissions.is_empty() && ok.hosts.is_empty());
        let full = parse(
            m(r#","description":"d","permissions":["log","net.http_get"],"hosts":["b.example.invalid","a.example.invalid","a.example.invalid"]"#).as_bytes(),
        )
        .unwrap();
        assert_eq!(full.hosts, ["a.example.invalid", "b.example.invalid"]);
        assert_eq!(hex(&full.sha256), SHA);
    }

    #[test]
    fn rejects() {
        for bad in [
            m(r#","permissions":["files"]"#),
            m(r#","permissions":["log","log"]"#),
            m(r#","permissions":["net.http_get"]"#),
            m(r#","hosts":["a.example.invalid"]"#),
            m(r#","permissions":["net.http_get"],"hosts":["127.0.0.1"]"#),
            m(r#","permissions":["net.http_get"],"hosts":["localhost"]"#),
            m(r#","permissions":["net.http_get"],"hosts":["A.example.invalid"]"#),
            m(r#","permissions":["net.http_get"],"hosts":["a.example.invalid:443"]"#),
            m(r#","permissions":["net.http_get"],"hosts":["a_b.example.invalid"]"#),
            m(r#","unknown":1"#),
            m(r#","description":"a\u0007b""#),
            m("").replace("1.0.0", "1 0"),
            m("").replace("gif-search", "Gif"),
            m("").replace("gif.wasm", "../gif.wasm"),
            m("").replace("gif.wasm", "dir/gif.wasm"),
            m("").replace("gif.wasm", ".gif.wasm"),
            m("").replace("gif.wasm", "gif.txt"),
            m("").replace(SHA, "00"),
            m("").replace(SHA, &"zz".repeat(32)),
            m("").replace("\"api_version\":1", "\"api_version\":2"),
            "[]".to_string(),
            String::new(),
        ] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad}");
        }
        assert_eq!(
            parse(&vec![b' '; MAX_MANIFEST_BYTES + 1]),
            Err(ManifestError::TooLarge)
        );
    }
}
