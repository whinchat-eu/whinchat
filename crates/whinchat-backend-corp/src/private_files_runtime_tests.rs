// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The runtime folder itself and the files written into it.

use super::*;

#[test]
fn files_written_to_the_runtime_folder_are_owner_only() {
    let dir = runtime_dir().unwrap();
    assert_eq!(dir, crate::private_fs::runtime_dir().unwrap());
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o077,
        0,
        "nobody else may enter it"
    );
    let name = format!("ost-coverage-test-{}.txt", std::process::id());
    let path = write_new(&name, b"first").unwrap();
    assert_eq!(path, dir.join(&name));
    assert_eq!(fs::read(&path).unwrap(), b"first");
    // Written again: a new file in its place.
    let again = write_new(&name, b"second").unwrap();
    assert_eq!(fs::read(&again).unwrap(), b"second");
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&again).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(write_new("../escape", b"x").is_err());
    fs::remove_file(&again).unwrap();
}

#[test]
fn appending_to_a_dump_does_nothing_while_dumps_are_off() {
    if dumps_on() {
        return;
    }
    let name = format!("ost-coverage-append-{}.txt", std::process::id());
    dev_dump_append(&name, b"never");
    assert!(!runtime_dir().unwrap().join(&name).exists());
}

#[test]
fn a_file_where_the_folder_goes_is_refused() {
    let base = std::env::temp_dir().join(format!("ost-private-files-file-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    fs::write(base.join("ost"), b"not a folder").unwrap();
    let err = private_dir(&base.join("ost")).unwrap_err();
    assert!(err.to_string().ends_with("is not a folder"), "{err}");
    // A folder that can't be made (its parent is a file).
    assert!(private_dir(&base.join("ost").join("inner")).is_err());
    fs::remove_dir_all(&base).unwrap();
}
