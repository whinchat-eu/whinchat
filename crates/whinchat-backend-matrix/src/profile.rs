// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The profile file: the homeserver address of a signed-in profile, so the
//! interface finds it again after a restart. No secret is in it; the
//! session and the store passphrase are in the keyring. The SDK's sqlite
//! store (encrypted) of a profile lives in `<data dir>/whinchat/matrix/<profile>`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use whinchat_protocol::{Error, ErrorKind, Result};

use crate::server::Server;

#[derive(Serialize, Deserialize)]
struct File {
    server: String,
}

/// A profile's name: letters, digits, `-` and `_` (it names a file).
pub fn valid_name(p: &str) -> bool {
    !p.is_empty()
        && p.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn check_name(p: &str) -> Result<()> {
    if valid_name(p) {
        Ok(())
    } else {
        Err(Error::new(
            ErrorKind::InvalidInput,
            "A profile name has letters, digits, - and _ only",
        ))
    }
}

/// `<config dir>/whinchat/matrix`.
pub fn default_dir() -> Option<PathBuf> {
    ProjectDirs::from("", "", "whinchat").map(|d| d.config_dir().join("matrix"))
}

/// `<data dir>/whinchat/matrix`, the parent of the stores of all profiles.
pub fn default_data_dir() -> Option<PathBuf> {
    ProjectDirs::from("", "", "whinchat").map(|d| d.data_dir().join("matrix"))
}

/// The store directory of `profile` below `data`.
pub fn store_dir(data: &Path, profile: &str) -> PathBuf {
    data.join(profile)
}

pub fn path(dir: &Path, profile: &str) -> PathBuf {
    dir.join(format!("{profile}.json"))
}

/// The server a profile was signed in on, when it has a (valid) file.
pub fn read_server(dir: &Path, profile: &str) -> Option<Server> {
    let text = fs::read_to_string(path(dir, profile)).ok()?;
    let f: File = serde_json::from_str(&text).ok()?;
    // A file written by an earlier run may name http://; the policy decides
    // at the first request, so parse with the permissive policy.
    Server::parse(
        &f.server,
        whinchat_protocol::SecurityPolicy {
            allow_unprotected: true,
            ..Default::default()
        },
    )
    .ok()
}

/// The profiles that have a file, sorted.
pub fn list(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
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

/// Writes the profile file: private (0600 in a 0700 folder) and atomically
/// (a temporary file, then a rename).
pub fn write(dir: &Path, profile: &str, server: &Server) -> std::io::Result<()> {
    let json = serde_json::to_string(&File {
        server: server.as_str().to_string(),
    })?;
    write_private(dir, profile, &json)
}

/// Deletes a profile's store directory (the SDK's database); none is not an
/// error. Only ever a direct child of `data`.
pub fn remove_store(data: &Path, profile: &str) {
    if valid_name(profile) {
        let _ = fs::remove_dir_all(store_dir(data, profile));
    }
}

/// Deletes a profile's file; none is not an error.
pub fn remove_file(dir: &Path, profile: &str) {
    let _ = fs::remove_file(path(dir, profile));
}

fn write_private(dir: &Path, profile: &str, text: &str) -> std::io::Result<()> {
    let mut dirs = fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
    dirs.create(dir)?;
    let tmp = dir.join(format!("{profile}.json.tmp"));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let result = opts
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path(dir, profile)));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
