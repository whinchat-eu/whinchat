// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is stored on disk for a profile.
//!
//! * `<data>/whinchat/profiles/<profile>/telegram-db/`: TDLib's database and
//!   files, encrypted with the key in the keyring. Below the folder that the
//!   host's sandbox allows for the profile; mode 0700.
//! * `<data>/whinchat/telegram/<profile>.json`: a marker (no secret, no
//!   content) that says the profile was signed in. The host lists the profiles
//!   by these files; a shared folder is the only thing it can list.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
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
    ProjectDirs::from("", "", "whinchat").map(|d| d.data_dir().to_path_buf())
}

fn shared(root: &Path) -> PathBuf {
    root.join("telegram")
}

pub fn marker(root: &Path, profile: &str) -> PathBuf {
    shared(root).join(format!("{profile}.json"))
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
    private_dir(&shared(root))?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(marker(root, profile))
        .and_then(|mut f| f.write_all(br#"{"signed_in":true}"#))
        .map_err(|_| Error::new(ErrorKind::Service, "Cannot write the Telegram profile file"))
}

/// Removes the database and the marker; what is not there is not an error.
pub fn remove_profile(root: &Path, profile: &str) {
    if !valid_name(profile) {
        return;
    }
    let _ = fs::remove_dir_all(crate::core::profile_data(root, profile));
    let _ = fs::remove_file(marker(root, profile));
}

/// The profiles that have a marker, sorted.
pub fn list(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(shared(root))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension()? == "json").then(|| p.file_stem()?.to_str().map(str::to_string))?
        })
        .filter(|n| valid_name(n))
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
