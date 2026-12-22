//! One policy file, parsed strictly: wrong types and unknown versions make
//! the file invalid, unknown keys only warn. Never panics.

use std::collections::BTreeMap;

use toml::{Table, Value};

/// A policy file is a few lines; a bigger one is not ours.
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_LIST: usize = 256;
const MAX_ENTRY: usize = 253;
const MAX_TEXT: usize = 200;
/// The longest retention a policy may name (ten years); more is no limit.
const MAX_DAYS: i64 = 3650;

/// What one valid file says. Every field is a restriction; the default
/// restricts nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layer {
    /// A line for the policy page ("Managed by the IT department").
    pub description: String,
    pub strict_on_error: bool,
    pub require_quantum_safe: bool,
    /// No direct connections from the paths that make their own (plugins, previews, models,
    /// Telegram): they go through a proxy or not at all.
    pub require_proxy: bool,
    /// Host names those paths never contact: exact names, or `*.suffix`.
    pub deny_hosts: Vec<String>,
    pub plugins_forbidden: bool,
    pub crash_reports_forbidden: bool,
    pub ai_forbidden: bool,
    pub pgp_network_forbidden: bool,
    /// The Whinchat-to-Whinchat encryption (MLS) is off and cannot be switched on.
    pub mls_forbidden: bool,
    /// The MLS encryption is on and cannot be switched off; a session cannot be ended.
    pub mls_required: bool,
    /// No voice or video calls at all.
    pub calls_forbidden: bool,
    /// No video in calls (voice stays).
    pub call_video_forbidden: bool,
    /// No screen sharing in calls.
    pub screen_share_forbidden: bool,
    /// Calls always hide this device's address: only relayed routes.
    pub calls_hide_ip: bool,
    /// The backends that may be used; `None` allows all.
    pub backends_allow: Option<Vec<String>>,
    /// Per backend, the host names a server may have: exact names, or
    /// `*.suffix` (subdomains only, not the apex).
    pub servers: BTreeMap<String, Vec<String>>,
    pub max_cache_days: Option<u32>,
    pub forced_self_delete_days: Option<u32>,
    pub max_history_days: Option<u32>,
    /// Settings fixed to a value (keys of [`crate::LOCKABLE`]).
    pub locked: BTreeMap<String, bool>,
}

fn flag(t: &Table, key: &str, out: &mut bool) -> Result<(), String> {
    match t.get(key) {
        None => Ok(()),
        Some(Value::Boolean(b)) => {
            *out = *b;
            Ok(())
        }
        Some(_) => Err(format!("`{key}` must be true or false")),
    }
}

/// `"allowed"` or `"forbidden"`.
fn gate(t: &Table, key: &str, out: &mut bool) -> Result<(), String> {
    match t.get(key) {
        None => Ok(()),
        Some(Value::String(s)) if s == "forbidden" => {
            *out = true;
            Ok(())
        }
        Some(Value::String(s)) if s == "allowed" => Ok(()),
        Some(_) => Err(format!("`{key}` must be \"allowed\" or \"forbidden\"")),
    }
}

fn days(t: &Table, key: &str) -> Result<Option<u32>, String> {
    match t.get(key) {
        None => Ok(None),
        Some(Value::Integer(n)) if (0..=MAX_DAYS).contains(n) => Ok(u32::try_from(*n).ok()),
        Some(_) => Err(format!(
            "`{key}` must be a number of days from 0 to {MAX_DAYS}"
        )),
    }
}

fn strings(v: &Value, what: &str) -> Result<Vec<String>, String> {
    let Value::Array(items) = v else {
        return Err(format!("{what} must be a list of strings"));
    };
    if items.len() > MAX_LIST {
        return Err(format!("{what} has more than {MAX_LIST} entries"));
    }
    items
        .iter()
        .map(|i| match i {
            Value::String(s) if s.len() <= MAX_ENTRY => Ok(s.clone()),
            _ => Err(format!("{what} must hold short strings only")),
        })
        .collect()
}

/// A host name pattern in its stored form: lower case; `*.example.com` kept
/// as is. `None` when it is not a plain DNS name or IPv4 address.
fn pattern(raw: &str) -> Option<String> {
    let p = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    let name = p.strip_prefix("*.").unwrap_or(&p);
    let labels_ok = !name.is_empty()
        && name.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    labels_ok.then_some(p)
}

fn known_keys(t: &Table, known: &[&str], scope: &str, warnings: &mut Vec<String>) {
    for k in t.keys().filter(|k| !known.contains(&k.as_str())) {
        let shown: String = k.chars().take(40).collect();
        warnings.push(format!("unknown key `{scope}{shown}` ignored"));
    }
}

/// Parses one policy file.
///
/// # Errors
/// The file is not valid: too big, not TOML, `policy_version` missing or not
/// 1, or a value of the wrong type. The text names no value of the file.
pub fn parse(text: &str) -> Result<(Layer, Vec<String>), String> {
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err("file too big".into());
    }
    let root: Table = text
        .parse()
        .map_err(|e: toml::de::Error| format!("not valid TOML: {}", e.message()))?;
    match root.get("policy_version") {
        Some(Value::Integer(1)) => {}
        Some(Value::Integer(n)) => return Err(format!("unsupported policy_version {n}")),
        _ => return Err("`policy_version = 1` is missing".into()),
    }
    let mut w = Vec::new();
    known_keys(
        &root,
        &[
            "policy_version",
            "description",
            "strict_on_error",
            "require_quantum_safe",
            "require_proxy",
            "network",
            "plugins",
            "crash_reports",
            "ai",
            "pgp_network",
            "mls",
            "calls",
            "call_video",
            "screen_share",
            "calls_hide_ip",
            "backends",
            "servers",
            "retention",
            "locked",
        ],
        "",
        &mut w,
    );
    let mut l = Layer::default();
    match root.get("description") {
        None => {}
        Some(Value::String(s)) => {
            l.description = s
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_TEXT)
                .collect();
        }
        Some(_) => return Err("`description` must be a string".into()),
    }
    flag(&root, "strict_on_error", &mut l.strict_on_error)?;
    flag(&root, "require_quantum_safe", &mut l.require_quantum_safe)?;
    flag(&root, "require_proxy", &mut l.require_proxy)?;
    gate(&root, "plugins", &mut l.plugins_forbidden)?;
    gate(&root, "crash_reports", &mut l.crash_reports_forbidden)?;
    gate(&root, "ai", &mut l.ai_forbidden)?;
    gate(&root, "pgp_network", &mut l.pgp_network_forbidden)?;
    match root.get("mls") {
        None => {}
        Some(Value::String(v)) if v == "allowed" => {}
        Some(Value::String(v)) if v == "forbidden" => l.mls_forbidden = true,
        Some(Value::String(v)) if v == "required" => l.mls_required = true,
        Some(_) => return Err("`mls` must be \"allowed\", \"forbidden\" or \"required\"".into()),
    }
    gate(&root, "calls", &mut l.calls_forbidden)?;
    gate(&root, "call_video", &mut l.call_video_forbidden)?;
    gate(&root, "screen_share", &mut l.screen_share_forbidden)?;
    flag(&root, "calls_hide_ip", &mut l.calls_hide_ip)?;

    if let Some(v) = root.get("backends") {
        let Value::Table(t) = v else {
            return Err("`backends` must be a table".into());
        };
        known_keys(t, &["allow"], "backends.", &mut w);
        if let Some(a) = t.get("allow") {
            let list = strings(a, "`backends.allow`")?;
            for b in &list {
                if !crate::BACKENDS.contains(&b.as_str()) {
                    w.push("`backends.allow` names a backend this version does not know".into());
                }
            }
            l.backends_allow = Some(list);
        }
    }
    if let Some(v) = root.get("servers") {
        let Value::Table(t) = v else {
            return Err("`servers` must be a table".into());
        };
        for (backend, list) in t {
            if !matches!(backend.as_str(), "talk" | "matrix" | "teamserver") {
                w.push("`servers` only restricts `talk`, `matrix` and `teamserver` (others have no server to type); entry ignored".into());
                continue;
            }
            let mut out = Vec::new();
            for raw in strings(list, "a `servers` list")? {
                match pattern(&raw) {
                    Some(p) => out.push(p),
                    None => return Err("a `servers` entry is not a host name".into()),
                }
            }
            l.servers.insert(backend.clone(), out);
        }
    }
    if let Some(v) = root.get("network") {
        let Value::Table(t) = v else {
            return Err("`network` must be a table".into());
        };
        known_keys(t, &["deny_hosts"], "network.", &mut w);
        if let Some(list) = t.get("deny_hosts") {
            for raw in strings(list, "`network.deny_hosts`")? {
                match pattern(&raw) {
                    Some(p) => l.deny_hosts.push(p),
                    None => return Err("a `network.deny_hosts` entry is not a host name".into()),
                }
            }
        }
    }
    if let Some(v) = root.get("retention") {
        let Value::Table(t) = v else {
            return Err("`retention` must be a table".into());
        };
        known_keys(
            t,
            &[
                "max_cache_days",
                "forced_self_delete_days",
                "max_history_days",
            ],
            "retention.",
            &mut w,
        );
        l.max_cache_days = days(t, "max_cache_days")?;
        l.forced_self_delete_days = days(t, "forced_self_delete_days")?;
        l.max_history_days = days(t, "max_history_days")?;
    }
    if let Some(v) = root.get("locked") {
        let Value::Table(t) = v else {
            return Err("`locked` must be a table".into());
        };
        for (k, v) in t {
            if !crate::LOCKABLE.contains(&k.as_str()) {
                let shown: String = k.chars().take(40).collect();
                w.push(format!("unknown setting `locked.{shown}` ignored"));
                continue;
            }
            let Value::Boolean(b) = v else {
                return Err(format!("`locked.{k}` must be true or false"));
            };
            // A policy can only restrict: the value that is the safer one is accepted, the
            // other would switch a protection off or an optional feature on.
            if *b != crate::restrictive_value(k) {
                let shown: String = k.chars().take(40).collect();
                w.push(format!(
                    "`locked.{shown} = {b}` ignored: a policy can only restrict"
                ));
                continue;
            }
            l.locked.insert(k.clone(), *b);
        }
    }
    Ok((l, w))
}
