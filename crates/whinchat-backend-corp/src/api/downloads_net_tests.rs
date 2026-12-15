// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The download history kept on disk: record, list, delete and clear (in a
//! file of the test's own, see `test_history`).

use super::*;

/// A folder of the test's own under the temp folder, and its history file
/// set for this thread.
fn own_history(tag: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "ost-test-dl-{tag}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("state").join("downloads.json");
    test_history::set(Some(file.clone()));
    (dir, file)
}

#[test]
fn recorded_downloads_list_newest_first_with_whether_they_exist() {
    let (dir, file) = own_history("list");
    assert!(list().is_empty(), "no history yet");
    let a = dir.join("a.txt");
    let b = dir.join("b report.pdf");
    std::fs::write(&a, b"a").unwrap();
    record(&a);
    record(&b);
    // The history file is owner-only.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let all = list();
    assert_eq!(
        all.iter()
            .map(|l| (l.download.name.as_str(), l.exists))
            .collect::<Vec<_>>(),
        [("b report.pdf", false), ("a.txt", true)]
    );
    assert!(all[0].download.at >= all[1].download.at);
    assert_eq!(all[1].download.path, a.display().to_string());
    // The listed shape flattens the download.
    let v = serde_json::to_value(&all[1]).unwrap();
    assert_eq!(v["name"], "a.txt");
    assert_eq!(v["exists"], true);
    test_history::set(None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn delete_file_removes_only_a_listed_download_and_keeps_its_entry() {
    let (dir, _) = own_history("delete");
    let kept = dir.join("listed.txt");
    let other = dir.join("not-listed.txt");
    std::fs::write(&kept, b"x").unwrap();
    std::fs::write(&other, b"y").unwrap();
    record(&kept);
    let e = delete_file(&other.display().to_string()).unwrap_err();
    assert!(format!("{e:#}").contains("Not a download"), "{e:#}");
    assert!(other.exists(), "a file OST didn't download stays");
    delete_file(&kept.display().to_string()).unwrap();
    assert!(!kept.exists());
    let all = list();
    assert_eq!(all.len(), 1, "the entry stays, shown as removed");
    assert!(!all[0].exists);
    // Deleting it again: listed, but the file is gone.
    let e = delete_file(&kept.display().to_string()).unwrap_err();
    assert!(format!("{e:#}").contains("Deleting"), "{e:#}");
    test_history::set(None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn clear_empties_the_history_but_leaves_the_files() {
    let (dir, file) = own_history("clear");
    let f = dir.join("kept.bin");
    std::fs::write(&f, b"z").unwrap();
    record(&f);
    assert_eq!(list().len(), 1);
    clear().unwrap();
    assert!(list().is_empty());
    assert!(f.exists());
    assert_eq!(std::fs::read(&file).unwrap(), b"[]");
    test_history::set(None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_history_keeps_the_newest_two_hundred() {
    let (dir, file) = own_history("cap");
    for i in 0..(KEEP as i64 + 5) {
        record_in(&file, &dir.join(format!("f{i}.txt")), i).unwrap();
    }
    let all = load_from(&file);
    assert_eq!(all.len(), KEEP);
    assert_eq!(all[0].name, format!("f{}.txt", KEEP + 4));
    assert_eq!(all[KEEP - 1].name, "f5.txt");
    test_history::set(None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_unreadable_history_reads_as_empty_and_is_replaced() {
    let (dir, file) = own_history("bad");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"not json").unwrap();
    assert!(list().is_empty());
    record(&dir.join("new.txt"));
    assert_eq!(load_from(&file).len(), 1);
    // A history whose folder can't be made: recording only logs.
    let blocked = dir.join("plain-file");
    std::fs::write(&blocked, b"").unwrap();
    test_history::set(Some(blocked.join("downloads.json")));
    record(&dir.join("lost.txt"));
    assert!(clear().is_err());
    assert!(list().is_empty());
    test_history::set(None);
    std::fs::remove_dir_all(&dir).unwrap();
}
