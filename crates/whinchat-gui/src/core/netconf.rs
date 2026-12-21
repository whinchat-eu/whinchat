//! The network settings of the person: own certificate authorities and a
//! proxy (`docs/enterprise.md`). The checks and the encoding for the hosts
//! live in `whinchat_tls::netconf`; this is the file, the secret and the
//! page.
//!
//! * `netconf.json` (config folder, private): the proxy mode, address, user
//!   name and exception list, and the list of authorities with fingerprint and
//!   label. The password is in the keyring under [`PROXY_SECRET_KEY`].
//! * `trust/<fingerprint>.pem` (private): one certificate per file, written
//!   from the file the person chose, so a later change of that file changes
//!   nothing.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde_json::{Value, json};
use whinchat_protocol::secrets::{SecretStore, SecretValue};
use whinchat_tls::netconf::{
    CaError, MAX_CA_CERTS, MAX_CA_DER_TOTAL, MAX_PEM_BYTES, NetConf, PROXY_SECRET_KEY, ProxyError,
    ProxyMode, check_no_proxy, check_proxy_url, fingerprint, parse_ca_pem, pem_of,
};

use super::fsutil;

const FILE: &str = "netconf.json";
const MAX_FILE: u64 = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaEntry {
    /// SHA-256 as `AA:BB:..`.
    pub fp: String,
    /// The file name the person chose it from (shown, never used as a path).
    pub label: String,
}

/// What `netconf.json` holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    /// `system`, `direct` or `manual`.
    pub mode: String,
    pub url: String,
    pub user: String,
    pub no_proxy: String,
    pub ca: Vec<CaEntry>,
}

/// Why a change was refused (a Fluent key of `gui.ftl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused(pub &'static str);

impl From<CaError> for Refused {
    fn from(e: CaError) -> Self {
        Self(e.text_key())
    }
}

impl From<ProxyError> for Refused {
    fn from(e: ProxyError) -> Self {
        Self(e.text_key())
    }
}

fn dir_of(settings: &Path) -> PathBuf {
    settings
        .parent()
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

fn trust_dir(config: &Path) -> PathBuf {
    config.join("trust")
}

/// The file of a certificate. A fingerprint from the settings file is only a name when it is
/// hex (with colons): anything else (`../x`) must not reach a path.
fn file_name_of(fp: &str) -> String {
    let hex: String = fp.chars().filter(|c| *c != ':').collect();
    if hex.is_empty() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return "invalid.pem".to_string();
    }
    format!("{}.pem", hex.to_ascii_lowercase())
}

/// A label that is safe to show: the last path component, printable, short.
fn label_of(path: &Path) -> String {
    path.file_name().map_or_default(|n| {
        n.to_string_lossy()
            .chars()
            .filter(|c| !c.is_control())
            .take(60)
            .collect()
    })
}

pub struct Store {
    config: PathBuf,
}

impl Store {
    /// The store next to the settings file.
    pub fn beside(settings: &Path) -> Self {
        Self {
            config: dir_of(settings),
        }
    }

    pub fn load(&self) -> Saved {
        let Some(v) = fsutil::read_bounded(&self.config.join(FILE), MAX_FILE)
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        else {
            return Saved::default();
        };
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let mode = match text("mode").as_str() {
            m @ ("direct" | "manual") => m.to_string(),
            _ => "system".to_string(),
        };
        let ca = v
            .get("ca")
            .and_then(Value::as_array)
            .map_or_default(|list| {
                list.iter()
                    .take(MAX_CA_CERTS)
                    .filter_map(|e| {
                        Some(CaEntry {
                            fp: e.get("fp")?.as_str()?.to_string(),
                            label: e.get("label")?.as_str()?.chars().take(60).collect(),
                        })
                    })
                    .collect()
            });
        Saved {
            mode,
            url: text("url"),
            user: text("user").chars().take(100).collect(),
            no_proxy: text("noProxy"),
            ca,
        }
    }

    pub fn save(&self, s: &Saved) -> std::io::Result<()> {
        let v = json!({
            "mode": s.mode, "url": s.url, "user": s.user, "noProxy": s.no_proxy,
            "ca": s.ca.iter().map(|c| json!({"fp": c.fp, "label": c.label})).collect::<Vec<_>>(),
        });
        let mut text = serde_json::to_string_pretty(&v)?;
        text.push('\n');
        fsutil::write_private_atomic(&self.config.join(FILE), text.as_bytes())
    }

    /// The roots of the listed authorities: each file is read again and must
    /// still be the certificate its name says.
    pub fn roots(&self, s: &Saved) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut total = 0;
        for c in &s.ca {
            let path = trust_dir(&self.config).join(file_name_of(&c.fp));
            let Some(bytes) = fsutil::read_bytes_bounded(&path, MAX_PEM_BYTES as u64) else {
                continue;
            };
            let Ok(ders) = parse_ca_pem(&bytes) else {
                continue;
            };
            for der in ders {
                total += der.len();
                if fingerprint(&der) == c.fp && total <= MAX_CA_DER_TOTAL {
                    out.push(der);
                }
            }
        }
        out
    }

    /// Takes the certificates of the PEM file at `path` into the list.
    pub fn add_ca(&self, s: &mut Saved, path: &Path) -> Result<usize, Refused> {
        let bytes = fsutil::read_bytes_bounded(path, MAX_PEM_BYTES as u64)
            .ok_or(Refused(CaError::TooBig.text_key()))?;
        let ders = parse_ca_pem(&bytes)?;
        let mut added = 0;
        let known_total: usize = self.roots(s).iter().map(Vec::len).sum();
        let mut total = known_total;
        for der in ders {
            let fp = fingerprint(&der);
            if s.ca.iter().any(|c| c.fp == fp) {
                continue;
            }
            total += der.len();
            if s.ca.len() >= MAX_CA_CERTS {
                return Err(Refused(CaError::TooMany.text_key()));
            }
            if total > MAX_CA_DER_TOTAL {
                return Err(Refused(CaError::TooBig.text_key()));
            }
            fsutil::write_private_atomic(
                &trust_dir(&self.config).join(file_name_of(&fp)),
                pem_of(&der).as_bytes(),
            )
            .map_err(|_| Refused("net-error-write"))?;
            s.ca.push(CaEntry {
                fp,
                label: label_of(path),
            });
            added += 1;
        }
        Ok(added)
    }

    pub fn remove_ca(&self, s: &mut Saved, fp: &str) {
        if s.ca.iter().any(|c| c.fp == fp) {
            let _ = std::fs::remove_file(trust_dir(&self.config).join(file_name_of(fp)));
            s.ca.retain(|c| c.fp != fp);
        }
    }
}

/// The settings as the processes use them. `has_password`: credentials are in the keyring.
pub fn conf_of(saved: &Saved, roots: Vec<Vec<u8>>, has_password: bool) -> NetConf {
    let proxy = match saved.mode.as_str() {
        "direct" => ProxyMode::Direct,
        "manual" => match (
            check_proxy_url(&saved.url, has_password),
            check_no_proxy(&saved.no_proxy),
        ) {
            (Ok(url), Ok(no_proxy)) => ProxyMode::Manual {
                url,
                no_proxy,
                auth: has_password,
            },
            // A stored address that does not check out stops the traffic, it never goes direct.
            _ => ProxyMode::Blocked,
        },
        _ => ProxyMode::System,
    };
    NetConf {
        extra_roots: roots,
        proxy,
        require_proxy: false,
    }
}

/// Checks and stores a proxy setting. The password (`user:password` in the keyring) is
/// replaced when `password` is given, kept when it is empty and the user name is the same,
/// and removed when the user name is empty.
pub fn set_proxy(
    store: &Store,
    secrets: Option<&Arc<dyn SecretStore>>,
    saved: &mut Saved,
    input: &ProxyInput,
) -> Result<(), Refused> {
    let mode = match input.mode.as_str() {
        "direct" => "direct",
        "manual" => "manual",
        _ => "system",
    };
    let user = input.user.trim();
    if user.contains(':') || user.len() > 100 || user.chars().any(char::is_control) {
        return Err(Refused("net-error-proxy-user"));
    }
    let mut next = saved.clone();
    next.mode = mode.to_string();
    let mut credentials: Option<Option<String>> = None; // Some(None): remove
    if mode == "manual" {
        let with_auth = !user.is_empty();
        next.url = check_proxy_url(&input.url, with_auth)?;
        next.no_proxy = check_no_proxy(&input.no_proxy)?;
        next.user = user.to_string();
        if with_auth {
            if input.password.is_empty() && (user != saved.user) {
                return Err(Refused("net-error-proxy-password"));
            }
            if !input.password.is_empty() {
                if secrets.is_none() {
                    return Err(Refused("net-error-no-keyring"));
                }
                credentials = Some(Some(format!("{user}:{}", input.password)));
            }
        } else {
            credentials = Some(None);
        }
    } else {
        next.user.clear();
        credentials = Some(None);
    }
    match (credentials, secrets) {
        (Some(Some(value)), Some(s)) => s
            .set(PROXY_SECRET_KEY, &SecretValue::new(value))
            .map_err(|_| Refused("net-error-no-keyring"))?,
        (Some(None), Some(s)) => {
            let _ = s.delete(PROXY_SECRET_KEY);
        }
        _ => {}
    }
    store.save(&next).map_err(|_| Refused("net-error-write"))?;
    *saved = next;
    Ok(())
}

/// What the person typed for the proxy.
#[derive(Clone, Debug, Default)]
pub struct ProxyInput {
    pub mode: String,
    pub url: String,
    pub user: String,
    pub password: String,
    pub no_proxy: String,
}

/// Whether credentials are stored (never their value).
pub fn has_password(secrets: Option<&Arc<dyn SecretStore>>) -> bool {
    secrets.is_some_and(|s| matches!(s.get(PROXY_SECRET_KEY), Ok(Some(_))))
}

/// `{"mode", "url", "user", "hasPassword", "noProxy", "ca": [{fp, label}], "error", "env",
/// "systemProxy", "paths": [{id, via}]}` for `App.netJson`. `system`: what the environment
/// says (shown, since it is the default). `paths`: how each path that makes its own
/// connections is routed now (`proxy`, `direct`, `refused`, `local`).
pub fn view_json(
    saved: &Saved,
    has_password: bool,
    error: &str,
    env_proxy: &str,
    paths: &[(&str, &str)],
) -> String {
    json!({
        "mode": saved.mode, "url": saved.url, "user": saved.user, "noProxy": saved.no_proxy,
        "hasPassword": has_password,
        "ca": saved.ca.iter().map(|c| json!({"fp": c.fp, "label": c.label})).collect::<Vec<_>>(),
        "error": error,
        "systemProxy": env_proxy,
        "paths": paths.iter().map(|(id, via)| json!({"id": id, "via": via})).collect::<Vec<_>>(),
    })
    .to_string()
}

/// The proxy of the environment without anything that may be a credential, for display.
pub fn env_proxy_shown(var: &dyn Fn(&str) -> Option<String>) -> String {
    for name in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
        if let Some(v) = var(name).filter(|v| !v.is_empty()) {
            // Scheme, host and port; whatever is before an `@` (a credential) is cut.
            return v.split_once("://").map_or_else(
                || "(set)".into(),
                |(scheme, rest)| {
                    let authority = rest.split('/').next().unwrap_or("");
                    let host = authority.rsplit('@').next().unwrap_or("");
                    format!("{}://{host}", scheme.chars().take(10).collect::<String>())
                },
            );
        }
    }
    String::new()
}

// ---- the GUI process's own clients ----

static CURRENT: RwLock<Option<(NetConf, Option<String>)>> = RwLock::new(None);

/// Sets what this process's own HTTP clients (the update check) use.
pub fn set_current(conf: &NetConf, credentials: Option<String>) {
    whinchat_tls::netconf::set_extra_roots(conf.extra_roots.clone());
    whinchat_tls::route::set_process(conf, credentials.clone());
    *CURRENT
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((conf.clone(), credentials));
}

/// The proxy and the extra roots on a client builder of this process.
pub fn configure(mut b: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    for der in whinchat_tls::netconf::extra_roots() {
        if let Ok(cert) = reqwest::Certificate::from_der(&der) {
            b = b.add_root_certificate(cert);
        }
    }
    let current = CURRENT
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let Some((conf, credentials)) = current else {
        return b;
    };
    match conf.proxy {
        ProxyMode::System => b,
        ProxyMode::Direct => b.no_proxy(),
        ProxyMode::Blocked => match reqwest::Proxy::all("http://proxy-setting-invalid.invalid:9") {
            Ok(p) => b.proxy(p),
            Err(_) => b.no_proxy(),
        },
        ProxyMode::Manual {
            url,
            no_proxy,
            auth,
        } => {
            let Ok(mut p) = reqwest::Proxy::all(url) else {
                return b.no_proxy();
            };
            if auth
                && let Some((user, pass)) = credentials.as_deref().and_then(|c| c.split_once(':'))
            {
                p = p.basic_auth(user, pass);
            }
            if !no_proxy.is_empty() {
                p = p.no_proxy(reqwest::NoProxy::from_string(&no_proxy));
            }
            b.proxy(p)
        }
    }
}

#[cfg(test)]
mod proxy_view_tests {
    use super::*;

    #[test]
    fn the_view_says_how_each_path_is_routed() {
        let paths = [("plugins", "proxy"), ("summary", "local")];
        let v: Value =
            serde_json::from_str(&view_json(&Saved::default(), false, "", "", &paths)).unwrap();
        assert_eq!(v["paths"][0]["id"], "plugins");
        assert_eq!(v["paths"][0]["via"], "proxy");
        assert_eq!(v["paths"][1]["via"], "local");
    }
}
