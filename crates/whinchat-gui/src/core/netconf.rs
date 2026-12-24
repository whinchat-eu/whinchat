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

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use url::{Host, Url};
use whinchat_plugin_net::{Egress, Refusal, Resolve, Via};
use whinchat_protocol::secrets::{SecretStore, SecretValue};
use whinchat_tls::netconf::{
    CaError, MAX_CA_CERTS, MAX_CA_DER_TOTAL, MAX_PEM_BYTES, NetConf, PROXY_SECRET_KEY, ProxyError,
    ProxyMode, check_no_proxy, check_proxy_url, fingerprint, parse_ca_pem, pem_of,
};

use super::fsutil;

pub(crate) const FILE: &str = "netconf.json";
pub(crate) const MAX_FILE: u64 = 64 * 1024;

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
        let Some(bytes) = fsutil::read_bytes_bounded(path, MAX_PEM_BYTES as u64) else {
            // Only a file that is there and too long is "too big"; anything else could not be read.
            let too_big = std::fs::metadata(path)
                .is_ok_and(|m| m.is_file() && m.len() > MAX_PEM_BYTES as u64);
            return Err(Refused(if too_big {
                CaError::TooBig.text_key()
            } else {
                "settings-io-error-unreadable"
            }));
        };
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

/// Sets what this process's own HTTP clients (update check, key lookup, crash report) use:
/// the own authorities and the proxy settings.
pub fn set_current(conf: &NetConf, credentials: Option<String>) {
    whinchat_tls::netconf::set_extra_roots(conf.extra_roots.clone());
    whinchat_tls::route::set_process(conf, credentials);
}

/// Prepares `builder` for one request of this process to `url` under the network settings
/// and the policy (`Egress::connect`, the function of plugin HTTP, previews and models):
/// the proxy of the settings when one applies, otherwise the name is resolved here, every
/// address must be public and the connection is pinned to them; `require_proxy`,
/// `deny_hosts`, a broken setting and a URL that is not `https` on port 443 refuse the
/// request. Fails closed: `Err` means no connection may be made.
///
/// `local`: a server on this machine (a key server on loopback, a test server) is asked
/// directly over any scheme and never through a proxy. Any other URL is refused when `local`
/// is set.
pub async fn guard(
    builder: reqwest::ClientBuilder,
    url: &str,
    local: bool,
    egress: &Egress,
    resolver: &dyn Resolve,
    dial: &(dyn Fn(IpAddr) -> IpAddr + Sync),
) -> Result<reqwest::ClientBuilder, Refusal> {
    let url = Url::parse(url).map_err(|_| Refusal::Name)?;
    if local {
        let loopback = match url.host() {
            Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
            Some(Host::Ipv4(a)) => a.is_loopback(),
            Some(Host::Ipv6(a)) => a.is_loopback(),
            None => false,
        };
        return if loopback && matches!(url.scheme(), "http" | "https") {
            Ok(builder.no_proxy())
        } else {
            Err(Refusal::Name)
        };
    }
    let (builder, via) = egress.connect(builder, &url, resolver, dial).await?;
    // A company authority also holds for a direct connection (through a proxy `connect`
    // added them already).
    Ok(if via == Via::Direct {
        whinchat_tls::netconf::extra_roots()
            .iter()
            .filter_map(|der| reqwest::Certificate::from_der(der).ok())
            .fold(builder, reqwest::ClientBuilder::add_root_certificate)
    } else {
        builder
    })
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

    #[test]
    fn a_missing_or_unreadable_ca_file_is_not_called_too_big() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::beside(&dir.path().join("settings.json"));
        let mut saved = Saved::default();
        let missing = store.add_ca(&mut saved, &dir.path().join("missing.pem"));
        assert_eq!(missing.unwrap_err().0, "settings-io-error-unreadable");
        let big = dir.path().join("big.pem");
        std::fs::write(&big, vec![b'a'; MAX_PEM_BYTES + 1]).unwrap();
        let too_big = store.add_ca(&mut saved, &big);
        assert_eq!(too_big.unwrap_err().0, CaError::TooBig.text_key());
    }
}

/// Doubles for the tests of the paths that go through [`guard`].
#[cfg(test)]
pub(crate) mod test_net {
    use std::io::Read;
    use std::net::{IpAddr, TcpListener};
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};

    use whinchat_plugin_net::{Egress, Resolve};
    use whinchat_tls::netconf::{NetConf, ProxyMode};

    /// Answers a fixed address per name and counts the lookups.
    #[derive(Default)]
    pub struct FakeResolver {
        pub known: Vec<(&'static str, &'static str)>,
        pub asked: Mutex<Vec<String>>,
    }

    impl Resolve for FakeResolver {
        fn resolve<'a>(
            &'a self,
            host: &'a str,
        ) -> Pin<Box<dyn std::future::Future<Output = std::io::Result<Vec<IpAddr>>> + Send + 'a>>
        {
            self.asked.lock().unwrap().push(host.to_string());
            let found: Vec<IpAddr> = self
                .known
                .iter()
                .filter(|(n, _)| *n == host)
                .filter_map(|(_, a)| a.parse().ok())
                .collect();
            Box::pin(async move {
                if found.is_empty() {
                    Err(std::io::Error::from(std::io::ErrorKind::NotFound))
                } else {
                    Ok(found)
                }
            })
        }
    }

    /// A proxy on loopback that records the first line of each request and hangs up.
    pub fn proxy() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { return };
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).is_ok_and(|n| n == 1) {
                    head.push(b[0]);
                }
                let line = String::from_utf8_lossy(&head)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string();
                log.lock().unwrap().push(line);
            }
        });
        (url, seen)
    }

    pub fn manual(url: &str, require_proxy: bool) -> Egress {
        Egress::new(
            NetConf {
                proxy: ProxyMode::Manual {
                    url: url.into(),
                    no_proxy: String::new(),
                    auth: false,
                },
                require_proxy,
                ..NetConf::default()
            },
            None,
            Vec::new(),
        )
    }

    pub fn direct(require_proxy: bool, deny: &[&str]) -> Egress {
        Egress::new(
            NetConf {
                proxy: ProxyMode::Direct,
                require_proxy,
                ..NetConf::default()
            },
            None,
            deny.iter().map(|s| (*s).to_string()).collect(),
        )
    }
}

#[cfg(test)]
mod guard_tests {
    use super::test_net::{FakeResolver, direct, manual, proxy};
    use super::*;

    fn builder() -> reqwest::ClientBuilder {
        reqwest::Client::builder()
    }

    async fn run(egress: &Egress, r: &FakeResolver, url: &str, local: bool) -> bool {
        guard(builder(), url, local, egress, r, &|ip| ip)
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn a_proxy_in_force_is_used_and_the_name_is_not_resolved_here() {
        let (url, seen) = proxy();
        let r = FakeResolver::default();
        let b = guard(
            builder(),
            "https://keys.example.com/x",
            false,
            &manual(&url, true),
            &r,
            &|ip| ip,
        )
        .await
        .unwrap();
        whinchat_tls::install_default();
        let sent = b
            .build()
            .unwrap()
            .get("https://keys.example.com/x")
            .send()
            .await;
        assert!(sent.is_err(), "the proxy hangs up");
        assert_eq!(
            seen.lock().unwrap().clone(),
            ["CONNECT keys.example.com:443 HTTP/1.1"]
        );
        assert!(r.asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn without_a_route_nothing_is_connected() {
        let r = FakeResolver {
            known: vec![("keys.example.com", "93.184.216.34")],
            ..FakeResolver::default()
        };
        // The policy wants a proxy and none applies.
        assert!(!run(&direct(true, &[]), &r, "https://keys.example.com/", false).await);
        // The host is on the deny list.
        assert!(
            !run(
                &direct(false, &["*.example.com"]),
                &r,
                "https://keys.example.com/",
                false
            )
            .await
        );
        // A setting that does not check out is never a direct connection.
        let blocked = Egress::new(
            NetConf {
                proxy: ProxyMode::Blocked,
                ..NetConf::default()
            },
            None,
            Vec::new(),
        );
        assert!(!run(&blocked, &r, "https://keys.example.com/", false).await);
        assert!(r.asked.lock().unwrap().is_empty(), "no lookup either");
        // The same name, nothing in the way.
        assert!(run(&direct(false, &[]), &r, "https://keys.example.com/", false).await);
    }

    #[tokio::test]
    async fn addresses_and_internal_names_are_refused_direct_and_through_a_proxy() {
        let r = FakeResolver {
            known: vec![("wiki.corp", "10.0.0.5"), ("mixed.example.com", "10.0.0.5")],
            ..FakeResolver::default()
        };
        let (url, seen) = proxy();
        for egress in [direct(false, &[]), manual(&url, false)] {
            for u in [
                "https://127.0.0.1/.well-known/openpgpkey/hu/x",
                "https://[::1]/",
                "https://wiki.corp/.well-known/openpgpkey/hu/x",
                "https://openpgpkey.wiki.corp/",
                "https://2130706433/",
            ] {
                assert!(!run(&egress, &r, u, false).await, "{u}");
            }
        }
        // A public-looking name that resolves to a private address: only a direct connection
        // can see it (a proxy resolves the name itself).
        assert!(!run(&direct(false, &[]), &r, "https://mixed.example.com/", false).await);
        assert!(seen.lock().unwrap().is_empty(), "the proxy was never asked");
    }

    #[tokio::test]
    async fn plain_http_and_other_ports_are_refused_unless_the_server_is_local() {
        let r = FakeResolver {
            known: vec![("keys.example.com", "93.184.216.34")],
            ..FakeResolver::default()
        };
        let e = direct(false, &[]);
        assert!(!run(&e, &r, "http://keys.example.com/", false).await);
        assert!(!run(&e, &r, "https://keys.example.com:8443/", false).await);
        assert!(!run(&e, &r, "not a url", false).await);
        // A server on this machine: any scheme, never through a proxy.
        let (url, seen) = proxy();
        for u in [
            "http://127.0.0.1:8080/x",
            "http://localhost/x",
            "http://[::1]:1/x",
        ] {
            assert!(run(&manual(&url, true), &r, u, true).await, "{u}");
        }
        assert!(seen.lock().unwrap().is_empty());
        // `local` is no way to reach anything else.
        for u in [
            "http://keys.example.com/",
            "https://10.0.0.5/",
            "ftp://127.0.0.1/",
        ] {
            assert!(!run(&e, &r, u, true).await, "{u}");
        }
    }
}
