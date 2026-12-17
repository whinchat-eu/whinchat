//! The state an application keeps about plugins: the master switch (default OFF), which plugins
//! the user enabled, the plugin folder, and the user's permission decisions. It runs no
//! plugin: calls go to the plugin's own sandboxed process (`whinchat-plugin-host`, started
//! through `whinchat_ipc::plugin`). While the feature is off nothing is read from the plugin
//! folder and every query is refused.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::manifest::{Manifest, Permission, hex};
use crate::permissions::{self, PermissionStore};
use crate::registry::{self, LoadedPlugin};

#[derive(Debug)]
pub enum Error {
    /// The experimental feature is switched off (the default).
    Disabled,
    UnknownPlugin,
    Permission(permissions::Error),
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Disabled => write!(f, "plugins (experimental) are switched off"),
            Error::UnknownPlugin => write!(f, "no such plugin"),
            Error::Permission(e) => write!(f, "{e}"),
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
    /// The plugins the user switched on, with the SHA-256 (hex) of the module they saw: a
    /// changed module is off again.
    #[serde(default)]
    plugins: BTreeMap<String, String>,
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
    /// The user switched this plugin on (for the module as it is now).
    pub enabled: bool,
}

pub struct PluginManager {
    plugin_dir: PathBuf,
    settings_path: PathBuf,
    settings: Settings,
    permissions: PermissionStore,
    /// Present only while enabled.
    active: Option<Active>,
}

struct Active {
    plugins: Vec<LoadedPlugin>,
    problems: Vec<String>,
}

impl PluginManager {
    /// `plugin_dir`: the user's plugin folder. `state_dir`: where `settings.json` (the
    /// switch) and `permissions.json` live (created when first written). A damaged settings
    /// file means OFF; a damaged permission file means nothing granted.
    pub fn open(plugin_dir: &Path, state_dir: &Path) -> Self {
        let settings_path = state_dir.join("settings.json");
        let settings = std::fs::read(&settings_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
            .unwrap_or_default();
        let perm_path = state_dir.join("permissions.json");
        // A damaged file means nothing granted; the next decision of the user replaces it.
        let permissions = PermissionStore::open(&perm_path)
            .unwrap_or_else(|_| PermissionStore::empty_at(&perm_path));
        let mut m = Self {
            plugin_dir: plugin_dir.to_path_buf(),
            settings_path,
            settings,
            permissions,
            active: None,
        };
        if m.settings.enabled {
            m.rescan();
        }
        m
    }

    pub fn enabled(&self) -> bool {
        self.settings.enabled
    }

    pub fn set_enabled(&mut self, on: bool) -> Result<(), Error> {
        self.settings.enabled = on;
        self.save()?;
        if on {
            self.rescan();
        } else {
            self.active = None;
        }
        Ok(())
    }

    /// Reads the plugin folder again (while on).
    pub fn rescan(&mut self) {
        if !self.settings.enabled {
            return;
        }
        let (found, bad) = registry::scan(&self.plugin_dir);
        self.active = Some(Active {
            plugins: found,
            problems: bad.iter().map(ToString::to_string).collect(),
        });
    }

    fn save(&self) -> Result<(), Error> {
        if let Some(dir) = self.settings_path.parent() {
            std::fs::create_dir_all(dir).map_err(Error::Io)?;
        }
        let json = serde_json::to_vec(&self.settings).map_err(|e| Error::Io(e.into()))?;
        permissions::write_private(&self.settings_path, &json).map_err(Error::Io)
    }

    /// Plugins found (empty while off).
    pub fn plugins(&self) -> Vec<PluginInfo> {
        let Some(a) = &self.active else {
            return Vec::new();
        };
        a.plugins
            .iter()
            .map(|p| PluginInfo {
                name: p.manifest.name.clone(),
                version: p.manifest.version.clone(),
                description: p.manifest.description.clone(),
                declared: p.manifest.permissions.iter().copied().collect(),
                granted: self.permissions.granted(&p.manifest).into_iter().collect(),
                hosts: p.manifest.hosts.clone(),
                enabled: self.plugin_enabled(&p.manifest),
            })
            .collect()
    }

    fn plugin_enabled(&self, m: &Manifest) -> bool {
        self.settings.plugins.get(&m.name).map(String::as_str) == Some(&*hex(&m.sha256))
    }

    /// Folders that did not check out (bad manifest, hash mismatch, ...).
    pub fn problems(&self) -> &[String] {
        self.active.as_ref().map_or(&[], |a| &a.problems)
    }

    /// Switches one plugin on or off. Off also forgets nothing else: the grants stay.
    pub fn set_plugin_enabled(&mut self, name: &str, on: bool) -> Result<(), Error> {
        let m = self.plugin(name)?.manifest.clone();
        if on {
            self.settings.plugins.insert(m.name, hex(&m.sha256));
        } else {
            self.settings.plugins.remove(name);
        }
        self.save()
    }

    pub fn grant(&mut self, name: &str, permission: Permission) -> Result<(), Error> {
        let m = self.plugin(name)?.manifest.clone();
        self.permissions
            .grant(&m, permission)
            .map_err(Error::Permission)
    }

    pub fn revoke(&mut self, name: &str, permission: Permission) -> Result<(), Error> {
        self.plugin(name)?;
        self.permissions
            .revoke(name, permission)
            .map_err(Error::Permission)
    }

    /// A found plugin by name (manifest and the module bytes whose hash was checked).
    pub fn plugin(&self, name: &str) -> Result<&LoadedPlugin, Error> {
        let a = self.active.as_ref().ok_or(Error::Disabled)?;
        a.plugins
            .iter()
            .find(|p| p.manifest.name == name)
            .ok_or(Error::UnknownPlugin)
    }

    /// What a call of `name` may use right now: the permissions the user granted (never
    /// more than the manifest declares), and only for an enabled plugin.
    pub fn granted_for_call(&self, name: &str) -> Result<BTreeSet<Permission>, Error> {
        let p = self.plugin(name)?;
        if !self.plugin_enabled(&p.manifest) {
            return Ok(BTreeSet::new());
        }
        Ok(self.permissions.granted(&p.manifest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin folder; the module is never run here, so any bytes do.
    fn install(dir: &Path, name: &str, perms: &str) {
        let wasm = format!("\0asm demo module of {name}").into_bytes();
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
        let mut m = PluginManager::open(&plugins, &state);
        assert!(!m.enabled());
        assert!(m.plugins().is_empty() && m.problems().is_empty());
        assert!(matches!(m.plugin("demo"), Err(Error::Disabled)));
        assert!(matches!(
            m.grant("demo", Permission::Log),
            Err(Error::Disabled)
        ));
        // Switch on: found, and the switch is remembered.
        m.set_enabled(true).unwrap();
        assert_eq!(m.plugins().len(), 1);
        assert!(m.plugin("demo").is_ok());
        assert!(matches!(m.plugin("nope"), Err(Error::UnknownPlugin)));
        assert!(PluginManager::open(&plugins, &state).enabled());
        // Off again: forgotten at once, and stays off after a restart.
        m.set_enabled(false).unwrap();
        assert!(m.plugins().is_empty());
        assert!(!PluginManager::open(&plugins, &state).enabled());
    }

    #[test]
    fn a_plugin_is_off_until_the_user_switches_it_on_and_a_new_module_is_off_again() {
        let d = tempfile::tempdir().unwrap();
        let (plugins, state) = (d.path().join("plugins"), d.path().join("state"));
        install(&plugins, "demo", r#","permissions":["log"]"#);
        let mut m = PluginManager::open(&plugins, &state);
        m.set_enabled(true).unwrap();
        m.grant("demo", Permission::Log).unwrap();
        assert!(!m.plugins()[0].enabled);
        // Granted but not switched on: a call may use nothing.
        assert!(m.granted_for_call("demo").unwrap().is_empty());
        m.set_plugin_enabled("demo", true).unwrap();
        assert!(m.plugins()[0].enabled);
        assert_eq!(
            m.granted_for_call("demo").unwrap(),
            BTreeSet::from([Permission::Log])
        );
        assert!(PluginManager::open(&plugins, &state).plugins()[0].enabled);
        assert!(matches!(
            m.set_plugin_enabled("nope", true),
            Err(Error::UnknownPlugin)
        ));
        // The module changes (and the manifest is re-hashed): off again, nothing granted.
        install(
            &plugins,
            "demo",
            r#","permissions":["log"],"description":"v2""#,
        );
        std::fs::write(plugins.join("demo/m.wasm"), b"\0asm other").unwrap();
        let bytes = std::fs::read(plugins.join("demo/m.wasm")).unwrap();
        let manifest = std::fs::read_to_string(plugins.join("demo/manifest.json")).unwrap();
        let old = registry::sha256_hex(b"\0asm demo module of demo");
        std::fs::write(
            plugins.join("demo/manifest.json"),
            manifest.replace(&old, &registry::sha256_hex(&bytes)),
        )
        .unwrap();
        m.rescan();
        let p = &m.plugins()[0];
        assert!(!p.enabled && p.granted.is_empty());
        m.set_plugin_enabled("demo", false).unwrap();
    }

    #[test]
    fn grants_are_per_plugin_declared_only_and_remembered() {
        let d = tempfile::tempdir().unwrap();
        let (plugins, state) = (d.path().join("plugins"), d.path().join("state"));
        install(&plugins, "demo", r#","permissions":["log"]"#);
        install(&plugins, "other", "");
        let mut m = PluginManager::open(&plugins, &state);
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
        let m2 = PluginManager::open(&plugins, &state);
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
        let mut m = PluginManager::open(&plugins, &state);
        m.set_enabled(true).unwrap();
        assert!(m.plugins()[0].granted.is_empty());
        m.grant("demo", Permission::Log).unwrap();
        let m2 = PluginManager::open(&plugins, &state);
        assert_eq!(m2.plugins().len(), 0, "off: nothing is read");
        let mut m2 = m2;
        m2.set_enabled(true).unwrap();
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
        let mut m = PluginManager::open(&plugins, &state);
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
        let mut m2 = PluginManager::open(&plugins, &state);
        m2.rescan();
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
        assert!(!PluginManager::open(&d.path().join("p"), d.path()).enabled());
        std::fs::write(d.path().join("settings.json"), b"garbage").unwrap();
        assert!(!PluginManager::open(&d.path().join("p"), d.path()).enabled());
        // The older file with the switch only still reads.
        std::fs::write(d.path().join("settings.json"), b"{\"enabled\":true}").unwrap();
        assert!(PluginManager::open(&d.path().join("p"), d.path()).enabled());
    }
}
