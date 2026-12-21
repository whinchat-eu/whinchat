// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The profile file: the homeserver address of a signed-in profile, so the
//! interface finds it again after a restart. No secret is in it; the
//! session and the store passphrase are in the keyring. The SDK's sqlite
//! store (encrypted) of a profile lives in `<data dir>/whinchat/matrix/<profile>`,
//! and the profile file in `<config dir>/whinchat/matrix/<profile>/profile.json`:
//! each profile has a folder of its own (the staging folder is below the store's),
//! so the sandbox of its host gets that folder and nothing of the other profiles
//! (see `whinchat_protocol::layout` for the move from the shared files of earlier versions).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use whinchat_protocol::{Error, ErrorKind, Result};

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

/// `<config dir>/whinchat/matrix`.
pub fn default_dir() -> Option<PathBuf> {
    whinchat_protocol::paths::matrix_dir()
}

/// `<data dir>/whinchat/matrix`, the parent of the stores of all profiles.
pub fn default_data_dir() -> Option<PathBuf> {
    whinchat_protocol::paths::matrix_data_dir()
}

/// The store directory of `profile` below `data`.
pub fn store_dir(data: &Path, profile: &str) -> PathBuf {
    data.join(profile)
}

/// The profile file of `profile` below the Matrix folder `dir`.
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

/// Writes the profile file: private (0600 in a 0700 folder) and atomically
/// (a temporary file, then a rename).
pub fn write(dir: &Path, profile: &str, server: &Server) -> std::io::Result<()> {
    let json = serde_json::to_string(&File {
        server: server.as_str().to_string(),
    })?;
    write_private(dir, profile, &json)
}

/// Deletes a profile's store directory (the SDK's database) and its staging folder
/// below it; none is not an error. Only ever a direct child of `data`; the folder
/// itself goes when the process may (a sandboxed host has rights in it, not on it;
/// the interface removes the empty folder).
pub fn remove_store(data: &Path, profile: &str) {
    if valid_name(profile) {
        whinchat_protocol::paths::clear_profile_folder(&store_dir(data, profile));
    }
}

/// Deletes a profile's file; none is not an error. The folder stays (the host runs in it).
pub fn remove_file(dir: &Path, profile: &str) {
    if valid_name(profile) {
        let _ = fs::remove_file(path(dir, profile));
    }
}

/// Deletes everything of a profile in the Matrix folder `dir`: file and folder
/// (the folder when the process may, see [`remove_store`]).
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
            assert_eq!(mode(&dir.join("p")), 0o700);
        }
        assert!(path(&dir, "p").ends_with("p/profile.json"));
        assert!(!dir.join("p/profile.json.tmp").exists());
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
        // A folder without the file (the sandbox makes it before a sign-in), a file of
        // the old layout and a link to a folder are no profiles.
        fs::create_dir_all(dir.join("no-file")).unwrap();
        fs::write(dir.join("old.json"), "{}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("b"), dir.join("linked")).unwrap();
        assert_eq!(list(&dir), ["a", "b"]);
        remove_file(&dir, "a");
        remove_file(&dir, "a");
        assert_eq!(list(&dir), ["b"]);
        // Removing a profile's folder takes its staging folder too.
        fs::create_dir_all(dir.join("b/staging")).unwrap();
        fs::write(dir.join("b/staging/x"), "x").unwrap();
        remove_folder(&dir, "b");
        remove_folder(&dir, "../x");
        assert!(list(&dir).is_empty() && !dir.join("b").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_file_is_no_profile_server() {
        let dir = scratch("broken");
        fs::create_dir_all(dir.join("p")).unwrap();
        fs::create_dir_all(dir.join("q")).unwrap();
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
