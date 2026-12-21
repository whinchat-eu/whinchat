// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The profile file: the server address of a signed-in profile, so the
//! interface finds it again after a restart. No secret is in it; the app
//! password and the login name are in the keyring.
//!
//! A profile has a folder of its own, `<config dir>/whinchat/talk/<profile>/`, with
//! `profile.json` and the staging folder in it, so the sandbox of its host gets
//! that folder and not the files of the other profiles (see `whinchat_protocol::layout`
//! for the move from the shared folder of earlier versions).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use whinchat_protocol::{Error, ErrorKind, Result};

use crate::client::Inner;
use crate::server::Server;

#[derive(Serialize, Deserialize)]
struct File {
    server: String,
}

/// A profile's name: letters, digits, `-` and `_` (it names a file).
pub fn valid_name(p: &str) -> bool {
    whinchat_protocol::paths::valid_file_profile_name(p)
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

/// `<config dir>/whinchat/talk`.
pub fn default_dir() -> Option<PathBuf> {
    whinchat_protocol::paths::talk_dir()
}

/// The profile file of `profile` below the Talk folder `dir`.
pub fn path(dir: &Path, profile: &str) -> PathBuf {
    dir.join(profile)
        .join(whinchat_protocol::paths::PROFILE_FILE)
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

/// The profiles that have a file, sorted. A folder without the file is not one
/// (the sandbox makes the folder before the profile is signed in); a link is
/// never followed.
pub fn list(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n) && path(dir, n).is_file())
        .collect();
    v.sort();
    v
}

impl Inner {
    /// Writes the profile file: private (0600 in a 0700 folder) and
    /// atomically (a temporary file, then a rename).
    pub fn write_profile(&self) {
        let (Some(dir), Ok(server)) = (&self.env.state_dir, self.server()) else {
            return;
        };
        let Ok(json) = serde_json::to_string(&File {
            server: server.as_str().to_string(),
        }) else {
            return;
        };
        let _ = write_private(dir, &self.profile, &json);
    }

    /// Signing out: the file goes, the folder stays (the host runs in it).
    pub fn remove_profile(&self) {
        if let Some(dir) = &self.env.state_dir {
            remove_file(dir, &self.profile);
        }
    }
}

/// Deletes a profile's file; none is not an error.
pub fn remove_file(dir: &Path, profile: &str) {
    if valid_name(profile) {
        let _ = fs::remove_file(path(dir, profile));
    }
}

/// Deletes everything of a profile in the Talk folder `dir`: its file and its
/// staging folder, and the folder when the process may (a sandboxed host has rights
/// in the folder, not on it; the interface removes the empty folder).
pub fn remove_folder(dir: &Path, profile: &str) {
    if valid_name(profile) {
        whinchat_protocol::paths::clear_profile_folder(&dir.join(profile));
    }
}

fn write_private(dir: &Path, profile: &str, text: &str) -> std::io::Result<()> {
    let mut dirs = fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
    let folder = dir.join(profile);
    dirs.create(&folder)?;
    let tmp = folder.join("profile.json.tmp");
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
