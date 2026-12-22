//! The merged policy and the questions the core asks it.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::parse::Layer;

/// What happened to one file of the policy folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileState {
    /// The file name (no folder).
    pub name: String,
    /// The line the file gives for itself.
    pub description: String,
    /// `None`: applied. `Some(why)`: ignored as a whole.
    pub ignored: Option<String>,
}

/// Which file fixed a setting.
pub type Source = String;

/// The policy in force: the files, merged. A default value restricts nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    pub files: Vec<FileState>,
    /// Problems worth showing (unknown keys, ignored files), each with its file.
    pub warnings: Vec<String>,
    pub strict_on_error: bool,
    pub require_quantum_safe: bool,
    pub require_proxy: bool,
    /// The deny lists of all files together.
    pub deny_hosts: Vec<String>,
    pub plugins_forbidden: bool,
    pub crash_reports_forbidden: bool,
    pub ai_forbidden: bool,
    pub pgp_network_forbidden: bool,
    pub mls_forbidden: bool,
    pub mls_required: bool,
    pub calls_forbidden: bool,
    pub call_video_forbidden: bool,
    pub screen_share_forbidden: bool,
    pub calls_hide_ip: bool,
    pub backends_allow: Option<Vec<String>>,
    /// Per backend one list per file that names one; a server must be on every list.
    pub servers: BTreeMap<String, Vec<Vec<String>>>,
    pub max_cache_days: Option<u32>,
    pub forced_self_delete_days: Option<u32>,
    pub max_history_days: Option<u32>,
    /// Fixed settings and their values.
    pub locked: BTreeMap<String, bool>,
    /// The file that decided each restriction (setting key or rule name).
    pub sources: BTreeMap<String, Source>,
}

fn min_days(
    a: &mut Option<u32>,
    b: Option<u32>,
    key: &str,
    file: &str,
    src: &mut BTreeMap<String, Source>,
) {
    if let Some(n) = b
        && a.is_none_or(|m| n < m)
    {
        *a = Some(n);
        src.insert(key.into(), file.into());
    }
}

impl Policy {
    /// Merges the valid files (in order) and records `files` and `warnings`.
    #[must_use]
    pub fn merge(layers: &[(String, Layer)], files: Vec<FileState>, warnings: Vec<String>) -> Self {
        let mut p = Self {
            files,
            warnings,
            ..Self::default()
        };
        let mut explicit: BTreeMap<String, bool> = BTreeMap::new();
        for (file, l) in layers {
            let or =
                |on: bool, slot: &mut bool, key: &str, p_src: &mut BTreeMap<String, Source>| {
                    if on && !*slot {
                        *slot = true;
                        p_src.insert(key.into(), file.clone());
                    }
                };
            or(
                l.strict_on_error,
                &mut p.strict_on_error,
                "strict_on_error",
                &mut p.sources,
            );
            or(
                l.require_quantum_safe,
                &mut p.require_quantum_safe,
                "require_quantum_safe",
                &mut p.sources,
            );
            or(
                l.require_proxy,
                &mut p.require_proxy,
                "require_proxy",
                &mut p.sources,
            );
            for h in &l.deny_hosts {
                if !p.deny_hosts.contains(h) {
                    p.deny_hosts.push(h.clone());
                    p.sources.insert("deny_hosts".into(), file.clone());
                }
            }
            or(
                l.plugins_forbidden,
                &mut p.plugins_forbidden,
                "plugins_enabled",
                &mut p.sources,
            );
            or(
                l.crash_reports_forbidden,
                &mut p.crash_reports_forbidden,
                "crash_reports",
                &mut p.sources,
            );
            or(l.ai_forbidden, &mut p.ai_forbidden, "ai", &mut p.sources);
            or(
                l.pgp_network_forbidden,
                &mut p.pgp_network_forbidden,
                "pgp_network",
                &mut p.sources,
            );
            or(l.mls_forbidden, &mut p.mls_forbidden, "mls", &mut p.sources);
            or(l.mls_required, &mut p.mls_required, "mls", &mut p.sources);
            or(
                l.calls_forbidden,
                &mut p.calls_forbidden,
                "calls",
                &mut p.sources,
            );
            or(
                l.call_video_forbidden,
                &mut p.call_video_forbidden,
                "call_video",
                &mut p.sources,
            );
            or(
                l.screen_share_forbidden,
                &mut p.screen_share_forbidden,
                "screen_share",
                &mut p.sources,
            );
            or(
                l.calls_hide_ip,
                &mut p.calls_hide_ip,
                "calls_hide_ip",
                &mut p.sources,
            );
            if let Some(allow) = &l.backends_allow {
                p.backends_allow = Some(match p.backends_allow.take() {
                    None => allow.clone(),
                    Some(old) => old.into_iter().filter(|b| allow.contains(b)).collect(),
                });
                p.sources.insert("backends".into(), file.clone());
            }
            for (backend, list) in &l.servers {
                p.servers
                    .entry(backend.clone())
                    .or_default()
                    .push(list.clone());
                p.sources.insert(format!("servers.{backend}"), file.clone());
            }
            min_days(
                &mut p.max_cache_days,
                l.max_cache_days,
                "max_cache_days",
                file,
                &mut p.sources,
            );
            min_days(
                &mut p.forced_self_delete_days,
                l.forced_self_delete_days,
                "forced_self_delete_days",
                file,
                &mut p.sources,
            );
            min_days(
                &mut p.max_history_days,
                l.max_history_days,
                "max_history_days",
                file,
                &mut p.sources,
            );
            for (k, v) in &l.locked {
                // Two files that fix the same setting differently: the later one counts.
                explicit.insert(k.clone(), *v);
                p.sources.insert(k.clone(), file.clone());
            }
        }
        p.locked = explicit;
        // What a dedicated key forbids cannot be undone by `[locked]`.
        if p.require_quantum_safe {
            p.locked.insert("require_quantum_safe".into(), true);
        }
        if p.plugins_forbidden {
            p.locked.insert("plugins_enabled".into(), false);
        }
        if p.calls_hide_ip {
            p.locked.insert("calls_hide_ip".into(), true);
        }
        p
    }

    /// Whether a file is present at all (applied or ignored).
    #[must_use]
    pub fn present(&self) -> bool {
        !self.files.is_empty()
    }

    fn any_ignored(&self) -> bool {
        self.files.iter().any(|f| f.ignored.is_some())
    }
}

/// Why the policy refuses something. The core turns it into a text with
/// [`Denied::text_key`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Denied {
    Backend,
    Server,
    /// A setting the policy fixes.
    Locked(String),
    Plugins,
    /// A policy file is broken and `strict_on_error` asks to stop adding accounts.
    Strict,
    /// Only quantum-safe connections, and the backend cannot make one.
    Quantum,
    /// A proxy is required, and the backend's library cannot be given one.
    Proxy,
}

impl Denied {
    /// The Fluent key of the text for the person.
    #[must_use]
    pub fn text_key(&self) -> &'static str {
        match self {
            Self::Backend => "error-policy-backend",
            Self::Server => "error-policy-server",
            Self::Locked(_) => "error-policy-locked",
            Self::Plugins => "error-policy-plugins",
            Self::Strict => "error-policy-strict",
            Self::Quantum => "error-policy-quantum",
            Self::Proxy => "error-policy-proxy",
        }
    }
}

/// The host of a server address as typed (`chat.example.com`,
/// `https://chat.example.com:8448/x`), lower case; `None` when there is none.
#[must_use]
pub fn host_of(server: &str) -> Option<String> {
    let s = server.trim();
    let with_scheme = if s.contains("://") {
        s.to_string()
    } else {
        format!("https://{s}")
    };
    let url = url::Url::parse(&with_scheme).ok()?;
    let h = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    (!h.is_empty()).then_some(h)
}

fn matches_pattern(host: &str, pattern: &str) -> bool {
    match pattern.strip_prefix("*.") {
        Some(suffix) => host.len() > suffix.len() + 1 && host.ends_with(&format!(".{suffix}")),
        None => host == pattern,
    }
}

/// The policy as the core holds it: cheap to clone, immutable.
#[derive(Clone, Debug, Default)]
pub struct PolicyView(Arc<Policy>);

impl From<Policy> for PolicyView {
    fn from(p: Policy) -> Self {
        Self(Arc::new(p))
    }
}

impl PolicyView {
    /// No policy: everything is up to the person.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn policy(&self) -> &Policy {
        &self.0
    }

    /// Any policy file in force.
    #[must_use]
    pub fn active(&self) -> bool {
        self.0.files.iter().any(|f| f.ignored.is_none())
    }

    /// `Some(value)` when the policy fixes the setting `key`.
    #[must_use]
    pub fn forced(&self, key: &str) -> Option<bool> {
        self.0.locked.get(key).copied()
    }

    /// The file that fixed `key`.
    #[must_use]
    pub fn source(&self, key: &str) -> Option<&str> {
        self.0.sources.get(key).map(String::as_str)
    }

    /// Refuses a change of a fixed setting to another value.
    ///
    /// # Errors
    /// [`Denied::Locked`] when the policy fixes `key` to something else.
    pub fn check_setting(&self, key: &str, value: bool) -> Result<(), Denied> {
        match self.forced(key) {
            Some(f) if f != value => Err(Denied::Locked(key.to_string())),
            _ => Ok(()),
        }
    }

    /// The value a setting has under the policy: the fixed one, else `chosen`.
    #[must_use]
    pub fn effective(&self, key: &str, chosen: bool) -> bool {
        self.forced(key).unwrap_or(chosen)
    }

    #[must_use]
    pub fn quantum_required(&self) -> bool {
        self.0.require_quantum_safe
    }

    #[must_use]
    pub fn plugins_allowed(&self) -> bool {
        !self.0.plugins_forbidden
    }

    /// For the crash-report feature: may a report be sent at all?
    #[must_use]
    pub fn crash_reports_allowed(&self) -> bool {
        !self.0.crash_reports_forbidden
    }

    /// For the local AI and translation features.
    #[must_use]
    pub fn ai_allowed(&self) -> bool {
        !self.0.ai_forbidden
    }

    /// For the paths that make their own connections (plugin HTTP, link previews, model
    /// downloads, Telegram): no direct connection, a proxy or nothing.
    #[must_use]
    pub fn proxy_required(&self) -> bool {
        self.0.require_proxy
    }

    /// Host names those paths never contact (`name` or `*.suffix`).
    #[must_use]
    pub fn deny_hosts(&self) -> Vec<String> {
        self.0.deny_hosts.clone()
    }

    /// Voice and video calls at all. A policy can only forbid; nothing here widens.
    #[must_use]
    pub fn calls_allowed(&self) -> bool {
        !self.0.calls_forbidden
    }

    /// Video in calls: off when calls are off, or video alone is.
    #[must_use]
    pub fn call_video_allowed(&self) -> bool {
        self.calls_allowed() && !self.0.call_video_forbidden
    }

    /// Whether calls must hide this device's address (only relayed routes). The person may
    /// switch it on without a policy; a policy can only force it on.
    #[must_use]
    pub fn hide_ip_required(&self) -> bool {
        self.0.calls_hide_ip
    }

    /// Screen sharing in calls: it is a video track, so it follows video as well.
    #[must_use]
    pub fn screen_share_allowed(&self) -> bool {
        self.call_video_allowed() && !self.0.screen_share_forbidden
    }

    /// For the `OpenPGP` key lookups on the network (WKD, key servers).
    #[must_use]
    pub fn pgp_network_allowed(&self) -> bool {
        !self.0.pgp_network_forbidden
    }

    /// The Whinchat-to-Whinchat encryption (MLS); "forbidden" wins over "required".
    #[must_use]
    pub fn mls_allowed(&self) -> bool {
        !self.0.mls_forbidden
    }

    /// MLS is on and stays on (only when it is allowed at all).
    #[must_use]
    pub fn mls_required(&self) -> bool {
        self.mls_allowed() && self.0.mls_required
    }

    #[must_use]
    pub fn max_cache_days(&self) -> Option<u32> {
        self.0.max_cache_days
    }

    /// For the self-deleting cache: the period that is forced, in days.
    #[must_use]
    pub fn forced_self_delete_days(&self) -> Option<u32> {
        self.0.forced_self_delete_days
    }

    #[must_use]
    pub fn max_history_days(&self) -> Option<u32> {
        self.0.max_history_days
    }

    /// The cap the cache applies to what it keeps: the smaller of the two limits.
    #[must_use]
    pub fn history_cap_days(&self) -> Option<u32> {
        match (self.0.max_cache_days, self.0.max_history_days) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The longest time the cache may keep messages: the smallest of the cache limit, the
    /// history limit and the forced self-delete period (the person may choose shorter).
    #[must_use]
    pub fn retention_cap_days(&self) -> Option<u32> {
        [self.history_cap_days(), self.0.forced_self_delete_days]
            .into_iter()
            .flatten()
            .min()
    }

    /// Refuses adding accounts while a file is broken and `strict_on_error` is set.
    ///
    /// # Errors
    /// [`Denied::Strict`].
    pub fn check_adding_allowed(&self) -> Result<(), Denied> {
        if self.0.strict_on_error && self.0.any_ignored() {
            Err(Denied::Strict)
        } else {
            Ok(())
        }
    }

    /// May the backend be used at all?
    ///
    /// # Errors
    /// [`Denied::Backend`].
    pub fn check_backend(&self, backend: &str) -> Result<(), Denied> {
        match &self.0.backends_allow {
            Some(list) if !list.iter().any(|b| b == backend) => Err(Denied::Backend),
            _ => Ok(()),
        }
    }

    /// May a server be used with the backend? Backends without a typed server
    /// (corp, telegram) are not restricted here.
    ///
    /// # Errors
    /// [`Denied::Server`].
    pub fn check_server(&self, backend: &str, server: &str) -> Result<(), Denied> {
        // A server the person typed is no exception to `network.deny_hosts`.
        if let Some(host) = host_of(server)
            && self.0.deny_hosts.iter().any(|p| matches_pattern(&host, p))
        {
            return Err(Denied::Server);
        }
        let Some(lists) = self.0.servers.get(backend) else {
            return Ok(());
        };
        let host = host_of(server).ok_or(Denied::Server)?;
        if lists
            .iter()
            .all(|list| list.iter().any(|p| matches_pattern(&host, p)))
        {
            Ok(())
        } else {
            Err(Denied::Server)
        }
    }

    /// With `require_proxy`, a backend whose library makes its own connections must be able
    /// to use the proxy (`applies`); otherwise it cannot connect at all.
    ///
    /// # Errors
    /// [`Denied::Proxy`].
    pub fn check_transport_proxy(&self, backend: &str, applies: bool) -> Result<(), Denied> {
        if self.proxy_required() && backend == "telegram" && !applies {
            return Err(Denied::Proxy);
        }
        Ok(())
    }

    /// Everything that creating an account (or starting a stored one) needs.
    ///
    /// # Errors
    /// The first [`Denied`] that applies.
    pub fn check_account(
        &self,
        backend: &str,
        server: Option<&str>,
        adding: bool,
    ) -> Result<(), Denied> {
        if adding {
            self.check_adding_allowed()?;
        }
        self.check_backend(backend)?;
        if self.quantum_required() && backend == "telegram" {
            return Err(Denied::Quantum);
        }
        match server {
            Some(s) if !s.is_empty() => self.check_server(backend, s),
            _ if self.0.servers.contains_key(backend)
                && adding
                && matches!(backend, "talk" | "matrix" | "teamserver") =>
            {
                Err(Denied::Server)
            }
            _ => Ok(()),
        }
    }

    /// The plugin master switch: refused while plugins are forbidden.
    ///
    /// # Errors
    /// [`Denied::Plugins`].
    pub fn check_plugins(&self) -> Result<(), Denied> {
        if self.0.plugins_forbidden {
            Err(Denied::Plugins)
        } else {
            Ok(())
        }
    }
}
