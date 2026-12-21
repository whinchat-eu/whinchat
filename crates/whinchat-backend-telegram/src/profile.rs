// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is stored on disk for a profile.
//!
//! A profile has one folder of its own, `<data>/whinchat/telegram/<profile>/`
//! (mode 0700), which is all the host's sandbox gives it:
//!
//! * `db/`: TDLib's database and files, encrypted with the key in the keyring.
//! * `profile.json`: a marker (no secret, no content) that says the profile was
//!   signed in. The one-shot listing of profiles finds them by these files.
//! * `staging/`: where the interface copies a file before it goes out by path.
//!
//! Earlier versions kept the marker in a shared folder and the database below
//! `profiles/<profile>/telegram-db` (see `whinchat_protocol::layout` for the move).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use whinchat_protocol::{Error, ErrorKind, Result};

/// A profile's name: letters, digits, `-` and `_` (it names files). Telegram
/// has no unnamed first profile.
pub fn valid_name(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 64
        && p.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `<data dir>/whinchat`.
pub fn default_root() -> Option<PathBuf> {
    whinchat_protocol::paths::telegram_root()
}

fn shared(root: &Path) -> PathBuf {
    whinchat_protocol::paths::telegram_dir_in(root)
}

/// `<root>/telegram/<profile>`: everything of one profile.
pub fn folder(root: &Path, profile: &str) -> PathBuf {
    shared(root).join(profile)
}

pub fn marker(root: &Path, profile: &str) -> PathBuf {
    folder(root, profile).join(whinchat_protocol::paths::PROFILE_FILE)
}

/// Makes `dir` (and its parents) with mode 0700.
pub fn private_dir(dir: &Path) -> Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
        .map_err(|_| Error::new(ErrorKind::Service, "Cannot create the Telegram data folder"))
}

pub fn write_marker(root: &Path, profile: &str) -> Result<()> {
    private_dir(&folder(root, profile))?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(marker(root, profile))
        .and_then(|mut f| f.write_all(br#"{"signed_in":true}"#))
        .map_err(|_| Error::new(ErrorKind::Service, "Cannot write the Telegram profile file"))
}

/// Removes the database, the marker and the staging folder; what is not there is not
/// an error. The folder itself goes when the process may (a sandboxed host has rights
/// in it, not on it; the interface removes the empty folder).
pub fn remove_profile(root: &Path, profile: &str) {
    if valid_name(profile) {
        whinchat_protocol::paths::clear_profile_folder(&folder(root, profile));
    }
}

/// The profiles that have a marker, sorted. A folder without the marker is not one
/// (the sandbox makes it before the profile is signed in); a link is never followed.
pub fn list(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(shared(root))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n) && marker(root, n).is_file())
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain() {
        assert!(valid_name("acct-1a2b") && valid_name("A_b"));
        assert!(!valid_name("") && !valid_name("../x") && !valid_name("a/b") && !valid_name("a.b"));
        assert!(!valid_name(&"a".repeat(65)));
    }
}
