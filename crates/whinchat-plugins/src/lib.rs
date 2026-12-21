//! EXPERIMENTAL plugin interface (switched off by default).
//!
//! A plugin is a WebAssembly core module that the user put into the plugin folder
//! together with a manifest. It runs inside wasmtime with no WASI, in a sandboxed process of
//! its own (`whinchat-plugin-host`): it has no file, no socket, no clock and no environment.
//! Its only way out is the small host API of `host` (`log`, `http_get`), and every call of it
//! is checked against the permissions the user granted to that plugin (default: none).
//!
//! This crate is the part without a WebAssembly engine, so the interface can link it: the
//! manifest, the plugin folder, the permission store, the URL rules of `http_get` and the
//! checks of a plugin's answer. See `docs/plugins.md` for the interface and the threat model.

pub mod gif;
pub mod host;
pub mod manager;
pub mod manifest;
pub mod permissions;
pub mod registry;
pub mod safefs;

pub use host::{HttpError, HttpProvider, MockHttp, NoNetwork};
pub use manager::{PluginInfo, PluginManager};
pub use manifest::{Manifest, ManifestError, Permission};
pub use permissions::PermissionStore;
pub use registry::{LoadedPlugin, ScanError, scan};

/// The version of the plugin ABI (exports of the module, imports of the host API).
pub const API_VERSION: u32 = 1;

/// Entry point for the fuzz targets (`fuzz/fuzz_targets/plugin_*.rs`); exists only in a fuzz build.
#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing {
    /// Parses the permission file; the result is only "did it read".
    pub use crate::permissions::fuzz_parse as parse_permissions;
}
