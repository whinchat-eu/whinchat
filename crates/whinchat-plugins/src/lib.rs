//! EXPERIMENTAL plugin interface (switched off by default).
//!
//! A plugin is a WebAssembly core module that the user put into the plugin folder
//! together with a manifest. It runs inside wasmtime with no WASI: it has no file, no
//! socket, no clock and no environment. Its only way out is the small host API of
//! `host` (`log`, `http_get`), and every call of it is checked against the permissions
//! the user granted to that plugin (default: none) and against the limits in
//! [`Limits`]. See `docs/plugins.md` for the interface and the threat model.

pub mod gif;
pub mod host;
pub mod manager;
pub mod manifest;
pub mod permissions;
pub mod registry;
pub mod runtime;

pub use host::{HttpError, HttpProvider, MockHttp, NoNetwork};
pub use manager::{PluginInfo, PluginManager};
pub use manifest::{Manifest, ManifestError, Permission};
pub use permissions::PermissionStore;
pub use registry::{LoadedPlugin, ScanError, scan};
pub use runtime::{CallContext, Error, Limits, Plugin, Runtime};

/// The version of the plugin ABI (exports of the module, imports of the host API).
pub const API_VERSION: u32 = 1;

/// Entry points for the fuzz targets (`fuzz/fuzz_targets/plugin_*.rs`); not part of any build
/// but a fuzz build.
#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzzing {
    pub use crate::gif::parse_response;
    pub use crate::host::check_url;
    pub use crate::manifest::parse as parse_manifest;
    pub use crate::permissions::fuzz_parse as parse_permissions;
}
