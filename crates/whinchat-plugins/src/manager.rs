//! The one object an application needs: the on/off switch (default OFF), the plugin folder,
//! the user's permission decisions, and the calls. While the feature is off nothing is read
//! from the plugin folder, no runtime exists and every call is refused.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::gif::{self, GifHit};
use crate::host::HttpProvider;
use crate::manifest::{Manifest, Permission};
use crate::permissions::{self, PermissionStore};
use crate::registry::{self, LoadedPlugin};
use crate::runtime::{CallContext, Limits, Plugin, Runtime};

#[derive(Debug)]
pub enum Error {
    /// The experimental feature is switched off (the default).
    Disabled,
    UnknownPlugin,
    Permission(permissions::Error),
    Gif(gif::Error),
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Disabled => write!(f, "plugins (experimental) are switched off"),
            Error::UnknownPlugin => write!(f, "no such plugin"),
            Error::Permission(e) => write!(f, "{e}"),
            Error::Gif(e) => write!(f, "{e}"),
            Error::Io(e) => write!(f, "settings file: {e}"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default)]
    enabled: bool,
}

/// What the UI shows about one plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInfo {
    pub name: String,
    pub version: String,
    pub description: String,
    pub declared: Vec<Permission>,
    pub granted: Vec<Permission>,
    pub hosts: Vec<String>,
}

pub struct PluginManager {
    plugin_dir: PathBuf,
    settings_path: PathBuf,
    enabled: bool,
    permissions: PermissionStore,
    http: Arc<dyn HttpProvider>,
    limits: Limits,
    /// Present only while enabled.
    active: Option<Active>,
}

struct Active {
    runtime: Runtime,
    plugins: Vec<(LoadedPlugin, Option<Plugin>)>,
    problems: Vec<String>,
}

impl PluginManager {
    /// `plugin_dir`: the user's plugin folder. `state_dir`: where `settings.json` (the
    /// switch) and `permissions.json` live (created when first written). A damaged settings
    /// file means OFF; a damaged permission file means nothing granted.
    pub fn open(plugin_dir: &Path, state_dir: &Path, http: Arc<dyn HttpProvider>) -> Self {
        let settings_path = state_dir.join("settings.json");
        let enabled = std::fs::read(&settings_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
            .is_some_and(|s| s.enabled);
        let perm_path = state_dir.join("permissions.json");
        // A damaged file means nothing granted; the next decision of the user replaces it.
        let permissions = PermissionStore::open(&perm_path)
            .unwrap_or_else(|_| PermissionStore::empty_at(&perm_path));
        let mut m = Self {
            plugin_dir: plugin_dir.to_path_buf(),
            settings_path,
            enabled: false,
            permissions,
            http,
            limits: Limits::default(),
            active: None,
        };
        if enabled {
            m.activate();
        }
        m
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, on: bool) -> Result<(), Error> {
        if let Some(dir) = self.settings_path.parent() {
            std::fs::create_dir_all(dir).map_err(Error::Io)?;
        }
        let json =
            serde_json::to_vec(&Settings { enabled: on }).map_err(|e| Error::Io(e.into()))?;
        permissions::write_private(&self.settings_path, &json).map_err(Error::Io)?;
        if on {
            self.activate();
        } else {
            self.enabled = false;
            self.active = None;
        }
        Ok(())
    }

    fn activate(&mut self) {
        self.enabled = true;
        let (found, bad) = registry::scan(&self.plugin_dir);
        let mut problems: Vec<String> = bad.iter().map(ToString::to_string).collect();
        match Runtime::new(self.limits.clone()) {
            Ok(runtime) => {
                self.active = Some(Active {
                    runtime,
                    plugins: found.into_iter().map(|p| (p, None)).collect(),
                    problems,
                });
            }
            Err(e) => {
                problems.push(e.to_string());
                self.enabled = false;
            }
        }
    }

    /// Plugins found (empty while off).
    pub fn plugins(&self) -> Vec<PluginInfo> {
        let Some(a) = &self.active else {
            return Vec::new();
        };
        a.plugins
            .iter()
            .map(|(p, _)| PluginInfo {
                name: p.manifest.name.clone(),
                version: p.manifest.version.clone(),
                description: p.manifest.description.clone(),
                declared: p.manifest.permissions.iter().copied().collect(),
                granted: self.permissions.granted(&p.manifest).into_iter().collect(),
                hosts: p.manifest.hosts.clone(),
            })
            .collect()
    }

    /// Folders that did not check out (bad manifest, hash mismatch, ...).
    pub fn problems(&self) -> &[String] {
        self.active.as_ref().map_or(&[], |a| &a.problems)
    }

    pub fn grant(&mut self, name: &str, permission: Permission) -> Result<(), Error> {
        let m = self.manifest(name)?;
        self.permissions
            .grant(&m, permission)
            .map_err(Error::Permission)
    }

    pub fn revoke(&mut self, name: &str, permission: Permission) -> Result<(), Error> {
        self.manifest(name)?;
        self.permissions
            .revoke(name, permission)
            .map_err(Error::Permission)
    }

    fn manifest(&self, name: &str) -> Result<Manifest, Error> {
        let a = self.active.as_ref().ok_or(Error::Disabled)?;
        a.plugins
            .iter()
            .find(|(p, _)| p.manifest.name == name)
            .map(|(p, _)| p.manifest.clone())
            .ok_or(Error::UnknownPlugin)
    }

    /// GIF search through the named plugin.
    pub fn search_gifs(&mut self, name: &str, query: &str) -> Result<Vec<GifHit>, Error> {
        let a = self.active.as_mut().ok_or(Error::Disabled)?;
        let slot = a
            .plugins
            .iter_mut()
            .find(|(p, _)| p.manifest.name == name)
            .ok_or(Error::UnknownPlugin)?;
        if slot.1.is_none() {
            slot.1 = Some(
                a.runtime
                    .load(&slot.0)
                    .map_err(|e| Error::Gif(gif::Error::Run(e)))?,
            );
        }
        let plugin = slot.1.as_ref().ok_or(Error::UnknownPlugin)?;
        let ctx = CallContext {
            granted: self.permissions.granted(&slot.0.manifest),
            http: self.http.clone(),
        };
        gif::search(&a.runtime, plugin, &ctx, query).map_err(Error::Gif)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::NoNetwork;

    /// A plugin that answers every request with an empty result list.
    fn install(dir: &Path, name: &str, perms: &str) {
        let wasm = wat::parse_str(
            r#"(module (memory (export "memory") 1)
  (data (i32.const 2048) "{\"results\":[]}")
  (func (export "alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "handle") (param i32 i32) (result i64) (i64.const 0x000008000000000e)))"#,
        )
        .unwrap();
        let f = dir.join(name);
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("m.wasm"), &wasm).unwrap();
        std::fs::write(
            f.join("manifest.json"),
            format!(
                r#"{{"name":"{name}","version":"1","api_version":1,"module":"m.wasm","sha256":"{}"{perms}}}"#,
                registry::sha256_hex(&wasm)
            ),
        )
        .unwrap();
    }

    #[test]
    fn off_by_default_and_nothing_is_read_while_off() {
        let d = tempfile::tempdir().unwrap();
        let (plugins, state) = (d.path().join("plugins"), d.path().join("state"));
        install(&plugins, "demo", "");
        let mut m = PluginManager::open(&plugins, &state, Arc::new(NoNetwork));
        assert!(!m.enabled());
        assert!(m.plugins().is_empty() && m.problems().is_empty());
        assert!(matches!(m.search_gifs("demo", "cat"), Err(Error::Disabled)));
        assert!(matches!(
            m.grant("demo", Permission::Log),
            Err(Error::Disabled)
        ));
        // Switch on: found, runs, and the switch is remembered.
        m.set_enabled(true).unwrap();
        assert_eq!(m.plugins().len(), 1);
        assert!(m.search_gifs("demo", "cat").unwrap().is_empty());
        assert!(matches!(
            m.search_gifs("nope", "cat"),
            Err(Error::UnknownPlugin)
        ));
        assert!(PluginManager::open(&plugins, &state, Arc::new(NoNetwork)).enabled());
        // Off again: forgotten at once, and stays off after a restart.
        m.set_enabled(false).unwrap();
        assert!(m.plugins().is_empty());
        assert!(!PluginManager::open(&plugins, &state, Arc::new(NoNetwork)).enabled());
    }

    #[test]
    fn grants_are_per_plugin_declared_only_and_remembered() {
        let d = tempfile::tempdir().unwrap();
        let (plugins, state) = (d.path().join("plugins"), d.path().join("state"));
        install(&plugins, "demo", r#","permissions":["log"]"#);
        install(&plugins, "other", "");
        let mut m = PluginManager::open(&plugins, &state, Arc::new(NoNetwork));
        m.set_enabled(true).unwrap();
        assert!(matches!(
            m.grant("other", Permission::Log),
            Err(Error::Permission(permissions::Error::NotDeclared))
        ));
        m.grant("demo", Permission::Log).unwrap();
        let granted = |m: &PluginManager| {
            m.plugins()
                .into_iter()
                .find(|p| p.name == "demo")
                .unwrap()
                .granted
        };
        assert_eq!(granted(&m), [Permission::Log]);
        let m2 = PluginManager::open(&plugins, &state, Arc::new(NoNetwork));
        assert_eq!(granted(&m2), [Permission::Log]);
        m.revoke("demo", Permission::Log).unwrap();
        assert!(granted(&m).is_empty());
    }

    #[test]
    fn a_damaged_permission_file_grants_nothing_and_is_replaced_by_the_next_decision() {
        let d = tempfile::tempdir().unwrap();
        let (plugins, state) = (d.path().join("plugins"), d.path().join("state"));
        install(&plugins, "demo", r#","permissions":["log"]"#);
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("permissions.json"), b"garbage").unwrap();
        let mut m = PluginManager::open(&plugins, &state, Arc::new(NoNetwork));
        m.set_enabled(true).unwrap();
        assert!(m.plugins()[0].granted.is_empty());
        m.grant("demo", Permission::Log).unwrap();
        let m2 = PluginManager::open(&plugins, &state, Arc::new(NoNetwork));
        assert_eq!(m2.plugins()[0].granted, [Permission::Log]);
    }

    #[test]
    fn editing_the_hosts_of_a_manifest_drops_the_grant_and_the_switch_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let (plugins, state) = (d.path().join("plugins"), d.path().join("state"));
        install(
            &plugins,
            "demo",
            r#","permissions":["net.http_get"],"hosts":["a.example.invalid"]"#,
        );
        let mut m = PluginManager::open(&plugins, &state, Arc::new(NoNetwork));
        m.set_enabled(true).unwrap();
        m.grant("demo", Permission::HttpGet).unwrap();
        assert_eq!(m.plugins()[0].granted, [Permission::HttpGet]);
        let mode = std::fs::metadata(state.join("settings.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        // Same module, one more host in the manifest: the old decision does not carry over.
        let mf = plugins.join("demo/manifest.json");
        let text = std::fs::read_to_string(&mf).unwrap().replace(
            r#""hosts":["a.example.invalid"]"#,
            r#""hosts":["a.example.invalid","b.example.invalid"]"#,
        );
        std::fs::write(&mf, text).unwrap();
        let m2 = PluginManager::open(&plugins, &state, Arc::new(NoNetwork));
        assert_eq!(m2.plugins()[0].hosts.len(), 2);
        assert!(m2.plugins()[0].granted.is_empty());
    }

    #[test]
    fn a_damaged_settings_file_means_off() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("settings.json"),
            b"{\"enabled\":true,\"x\":1}",
        )
        .unwrap();
        assert!(!PluginManager::open(&d.path().join("p"), d.path(), Arc::new(NoNetwork)).enabled());
        std::fs::write(d.path().join("settings.json"), b"garbage").unwrap();
        assert!(!PluginManager::open(&d.path().join("p"), d.path(), Arc::new(NoNetwork)).enabled());
    }
}
