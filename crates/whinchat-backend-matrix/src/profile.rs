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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "whinchat-matrix-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn server() -> Server {
        Server::parse("https://matrix.example.invalid", Default::default()).unwrap()
    }

    #[test]
    fn names_are_file_safe() {
        for ok in ["a", "acct-1", "A_b"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", "../x", "a/b", "a.b", "a b", ".."] {
            assert!(!valid_name(bad), "{bad}");
            assert_eq!(check_name(bad).unwrap_err().kind(), ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn the_file_is_private_and_written_whole() {
        let dir = scratch("file");
        write(&dir, "p", &server()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path(&dir, "p")), 0o600);
            assert_eq!(mode(&dir), 0o700);
        }
        assert!(!dir.join("p.json.tmp").exists());
        assert_eq!(
            read_server(&dir, "p").unwrap().as_str(),
            "https://matrix.example.invalid"
        );
        // The file holds the address and nothing else.
        let text = fs::read_to_string(path(&dir, "p")).unwrap();
        assert_eq!(text, r#"{"server":"https://matrix.example.invalid"}"#);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn profiles_are_listed_sorted_and_removed() {
        let dir = scratch("list");
        assert!(list(&dir).is_empty());
        for p in ["b", "a"] {
            write(&dir, p, &server()).unwrap();
        }
        fs::write(dir.join("not a profile.json"), "{}").unwrap();
        fs::write(dir.join("c.txt"), "x").unwrap();
        assert_eq!(list(&dir), ["a", "b"]);
        remove_file(&dir, "a");
        remove_file(&dir, "a");
        assert_eq!(list(&dir), ["b"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_file_is_no_profile_server() {
        let dir = scratch("broken");
        fs::create_dir_all(&dir).unwrap();
        fs::write(path(&dir, "p"), "not json").unwrap();
        assert!(read_server(&dir, "p").is_none());
        fs::write(path(&dir, "q"), r#"{"server":"ftp://x.invalid"}"#).unwrap();
        assert!(read_server(&dir, "q").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_profiles_own_store_is_removed() {
        let data = scratch("store");
        let own = store_dir(&data, "p");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(data.join("other")).unwrap();
        remove_store(&data, "../x");
        remove_store(&data, "p");
        assert!(!own.exists() && data.join("other").exists());
        let _ = fs::remove_dir_all(&data);
    }
}
