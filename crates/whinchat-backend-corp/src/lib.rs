// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Backend for a corporate messaging service.
//!
//! Parts of this crate are derived from OST (see THIRD-PARTY-LICENSES.md at
//! the repository root); files keep their original notices.

pub mod api;
pub mod attachments;
pub mod auth;
pub mod call_hint;
pub mod clock;
pub mod config;
pub mod corp_backend;
pub mod datasheet;
pub mod event_hub;
#[cfg(test)]
mod fault_tests;
#[cfg(test)]
mod guard_instance_tests;
pub mod html_safe;
pub mod i18n;
pub mod identity;
pub mod instance;
#[cfg(test)]
mod instance_tests;
pub mod log_file;
pub mod net;
pub mod policy;
pub mod private_files;
pub mod private_fs;
pub mod rich_out;
// The log redaction lives in its own crate, so the front end uses it without linking this backend.
pub use whinchat_redact as redact;
pub mod security;
#[cfg(test)]
mod state_isolation_tests;
#[cfg(test)]
mod static_state_tests;
pub mod svg;
pub mod task_guard;
pub mod tcp_stats;
pub mod teams_mentions;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod text;
pub mod tls;
pub mod traffic;
pub mod trait_actions;
#[cfg(test)]
mod trait_actions_tests;
pub mod trouter;
pub mod unread;

/// A developer-only environment variable: the protocol research aids that
/// write traffic to disk or redirect requests. Read only in builds with the
/// `dev-hooks` feature; release builds ignore them.
pub fn dev_env(name: &str) -> Option<std::ffi::OsString> {
    if cfg!(feature = "dev-hooks") {
        std::env::var_os(name)
    } else {
        None
    }
}

/// [`dev_env`] as text (None when it isn't UTF-8).
pub fn dev_env_string(name: &str) -> Option<String> {
    dev_env(name).and_then(|v| v.into_string().ok())
}
pub use corp_backend::{CorpBackend, CorpFactory};
