// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Older files made private, failed writes cleaned up, locks that can't be
//! taken, and the environment's folders.

use super::*;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ost-private-fs-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn an_older_shared_file_is_made_owner_only() {
    let d = scratch("make");
    let f = d.join("settings.json");
    std::fs::write(&f, b"{}").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
    make_private(&f);
    assert_eq!(mode(&f), 0o600);
    // Already private, a folder, or nothing there: left as it is.
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o400)).unwrap();
    make_private(&f);
    assert_eq!(mode(&f), 0o400);
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
    make_private(&d);
    assert_eq!(mode(&d), 0o755);
    make_private(&d.join("absent"));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_failed_write_leaves_no_temporary_file() {
    let d = scratch("fail");
    // The target is a folder with something in it: the rename fails.
    let target = d.join("taken");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("inside"), b"x").unwrap();
    assert!(write_private(&target, b"new").is_err());
    let left: Vec<_> = std::fs::read_dir(&d)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(left, ["taken"], "the temporary file is removed");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn writing_makes_missing_folders_owner_only() {
    let d = scratch("deep");
    let f = d.join("a").join("b").join("f.txt");
    write_private(&f, b"hi").unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"hi");
    assert_eq!(mode(&d.join("a")), 0o700);
    assert_eq!(mode(&d.join("a").join("b")), 0o700);
    assert_eq!(mode(&f), 0o600);
    // An existing shared folder is made owner-only.
    std::fs::set_permissions(d.join("a"), std::fs::Permissions::from_mode(0o755)).unwrap();
    create_private_dir(&d.join("a")).unwrap();
    assert_eq!(mode(&d.join("a")), 0o700);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_lock_where_no_folder_can_be_made_is_none() {
    let d = scratch("lock");
    std::fs::write(d.join("file"), b"").unwrap();
    // Its folder would be under a file.
    assert!(FileLock::exclusive(&d.join("file").join("x.json")).is_none());
    // A lock in a new folder makes the folder.
    let lock = FileLock::exclusive(&d.join("new").join("x.json"));
    assert!(lock.is_some());
    assert!(d.join("new").join(".x.json.lock").exists());
    drop(lock);
    // The lock file can't be opened (a folder is in its place).
    std::fs::create_dir(d.join(".y.json.lock")).unwrap();
    assert!(FileLock::exclusive(&d.join("y.json")).is_none());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_folders_follow_the_environment() {
    let env = |n: &str| match n {
        "XDG_STATE_HOME" => Some(std::ffi::OsString::from("/state")),
        "XDG_RUNTIME_DIR" => Some(std::ffi::OsString::from("/run/user/7")),
        _ => None,
    };
    assert_eq!(state_dir_from(&env), Some(PathBuf::from("/state/whinchat")));
    assert_eq!(
        runtime_dir_from(&env),
        Some(PathBuf::from("/run/user/7/whinchat"))
    );
    // This process's own: wherever its environment points, never /tmp.
    if let Some(s) = state_dir() {
        assert!(s.ends_with("whinchat"), "{}", s.display());
    }
    // (Below a state folder that a test run put in a scratch folder under /tmp is fine: that
    // is this run's own folder, not the shared temp folder.)
    if let Some(r) = runtime_dir() {
        let own_state = state_dir().is_some_and(|s| r.starts_with(s));
        assert!(!r.starts_with("/tmp") || own_state, "{}", r.display());
    }
}
