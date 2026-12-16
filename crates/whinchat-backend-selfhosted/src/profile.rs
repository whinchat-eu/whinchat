// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The profile file: the server address of a signed-in profile, so the
//! interface finds it again after a restart. No secret is in it; the app
//! password and the login name are in the keyring.

use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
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

/// `<config dir>/whinchat/talk`.
pub fn default_dir() -> Option<PathBuf> {
    ProjectDirs::from("", "", "whinchat").map(|d| d.config_dir().join("talk"))
}

fn path(dir: &Path, profile: &str) -> PathBuf {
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

impl Inner {
    pub fn write_profile(&self) {
        let (Some(dir), Ok(server)) = (&self.env.state_dir, self.server()) else {
            return;
        };
        let Ok(json) = serde_json::to_string(&File {
            server: server.as_str().to_string(),
        }) else {
            return;
        };
        if fs::create_dir_all(dir).is_ok() {
            let _ = fs::write(path(dir, &self.profile), json);
        }
    }

    pub fn remove_profile(&self) {
        if let Some(dir) = &self.env.state_dir {
            let _ = fs::remove_file(path(dir, &self.profile));
        }
    }
}
