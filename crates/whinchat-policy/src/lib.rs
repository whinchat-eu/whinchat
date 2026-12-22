// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Organisation policy: what an administrator allows, forbids or fixes.
//!
//! The policy lives in `/etc/whinchat/policy.d/*.toml` (and, inside a Flatpak
//! sandbox, in the host's `/etc` as `/run/host/etc/whinchat/policy.d`). See
//! `docs/enterprise.md` for the schema. In short:
//!
//! * A policy can only **restrict**. There is no key that widens what the
//!   person may do; a missing key restricts nothing.
//! * Files are read in lexicographic order. Files that are not root-owned, are
//!   writable by group or others, are links or special files, are too big or
//!   do not parse are **ignored as a whole**, and the policy page and the log
//!   say why (an untrusted file must not be able to lock a person out, and a
//!   half-read file must not apply half of an intent). An administrator who
//!   would rather have the app refuse to add accounts while a file is broken
//!   sets `strict_on_error = true` in another (valid) file.
//! * [`PolicyView`] is the one place the core asks.

mod load;
mod parse;
mod view;

pub use load::{Loaded, Trust, load, load_default, load_dirs, search_dirs};
pub use parse::{Layer, MAX_FILE_BYTES, parse};
pub use view::{Denied, FileState, Policy, PolicyView, Source, host_of};

/// The setting keys a policy can fix (`[locked]` and the dedicated keys).
pub const LOCKABLE: &[&str] = &[
    "require_quantum_safe",
    "plugins_enabled",
    "check_updates",
    "load_external_on_click",
    "notification_hide_content",
    "calls_hide_ip",
];

/// The only value a policy may fix a setting to: the one that protects more or keeps an
/// optional feature off. (`plugins_enabled` and `check_updates` are off by default.)
#[must_use]
pub fn restrictive_value(key: &str) -> bool {
    !matches!(key, "plugins_enabled" | "check_updates")
}

/// The backends a policy can name.
pub const BACKENDS: &[&str] = &["corp", "talk", "matrix", "telegram", "teamserver"];

#[cfg(test)]
mod tests;
