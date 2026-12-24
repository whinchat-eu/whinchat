//! Tests of the scheduled-message store: sealing, rollback, files, rotation, hostile files.

use std::sync::atomic::Ordering;

use super::super::cache::MemoryKeyStore;
use super::*;

thread_local! {
    /// Makes the rename of a rotated blob fail (on this test's thread only).
    pub(super) static FAIL_RENAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn dir(name: &str) -> crate::core::settings::TempDir {
    crate::core::settings::temp_dir(&format!("sched-{name}"))
}

fn item(text: &str, due: i64) -> Item {
    Item {
        id: sched::new_id().unwrap(),
        account: "corp:p1".into(),
        conversation: "c1".into(),
        title: "Demo room".into(),
        text: text.into(),
        due_ms: due,
        created_ms: 1,
        ..Item::default()
    }
}

fn open_in(d: &Path, keys: &Arc<MemoryKeyStore>) -> Scheduled {
    Scheduled::open(Some(d.to_path_buf()), Some(keys.clone()))
}

fn write_source(d: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = d.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

/// Bytes that are not repetitive, so a swapped chunk shows.
fn pattern(n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| u8::try_from((i * 7 + i / 251) % 256).unwrap())
        .collect()
}

fn restored(s: &Scheduled, f: &FileRef) -> Result<Vec<u8>, StoreError> {
    let mut out = Vec::new();
    s.restore_file(f, &mut out).map(|()| out)
}

#[test]
fn an_item_survives_a_restart_and_the_files_hold_no_plain_text() {
    let d = dir("roundtrip");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    assert_eq!(a.status(), Status::Stored);
    a.insert(item("secret plan about the demo", 5_000)).unwrap();
    assert!(a.flush());
    let bytes = std::fs::read(d.join(INDEX_NAME)).unwrap();
    assert!(bytes.starts_with(MAGIC));
    let shown = String::from_utf8_lossy(&bytes);
    assert!(
        !shown.contains("secret") && !shown.contains("corp:p1") && !shown.contains("Demo room")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(d.join(INDEX_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let b = open_in(&d, &keys);
    assert_eq!(b.items().len(), 1);
    assert_eq!(b.items()[0].text, "secret plan about the demo");
    assert_eq!(b.items()[0].due_ms, 5_000);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn items_come_back_in_due_order() {
    let d = dir("order");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    for (t, due) in [("c", 30), ("a", 10), ("b", 20)] {
        a.insert(item(t, due)).unwrap();
    }
    let texts: Vec<_> = a.items().into_iter().map(|i| i.text).collect();
    assert_eq!(texts, ["a", "b", "c"]);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn files_of_any_size_round_trip_sealed() {
    let d = dir("blobs");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    for (n, size) in [
        0usize,
        1,
        CHUNK - 1,
        CHUNK,
        CHUNK + 1,
        2 * CHUNK,
        2 * CHUNK + 500,
    ]
    .into_iter()
    .enumerate()
    {
        let plain = pattern(size);
        let src = write_source(&d, &format!("src{n}.bin"), &plain);
        let f = a.store_file(&src, 100 * 1024 * 1024).unwrap();
        assert_eq!(f.size, size as u64);
        assert_eq!(f.name, format!("src{n}.bin"));
        assert_eq!(restored(&a, &f).unwrap(), plain, "size {size}");
        let blob = std::fs::read(blob_path(&d.join(BLOB_DIR), &f.blob)).unwrap();
        assert!(blob.starts_with(BLOB_MAGIC));
        if size >= 64 {
            assert!(
                !blob.windows(64).any(|w| w == &plain[..64]),
                "the blob holds no plain bytes"
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(blob_path(&d.join(BLOB_DIR), &f.blob))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_long_file_name_keeps_its_extension_over_a_restart() {
    // Storing keeps up to 255 bytes and the extension; loading cut the name to 200
    // characters, so the file went out without its ".pdf".
    let d = dir("long-name");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let long = format!("{}.pdf", "a".repeat(220));
    let f = a
        .store_file(&write_source(&d, &long, &pattern(10)), 100)
        .unwrap();
    assert_eq!(f.name, long);
    let mut it = item("", 1);
    it.files.push(f);
    let id = it.id.clone();
    a.insert(it).unwrap();
    assert!(a.flush());
    let b = open_in(&d, &keys);
    assert_eq!(b.get(&id).unwrap().files[0].name, long);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_file_over_the_limit_is_refused_and_leaves_nothing() {
    let d = dir("limit");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let src = write_source(&d, "big.bin", &pattern(5000));
    assert_eq!(a.store_file(&src, 4999), Err(StoreError::TooBig));
    assert!(a.store_file(&src, 5000).is_ok());
    let left: Vec<_> = std::fs::read_dir(d.join(BLOB_DIR))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(left.len(), 1, "only the one that was accepted");
    assert_eq!(
        a.store_file(&d, 5000),
        Err(StoreError::NotAFile),
        "a folder is no file"
    );
    assert_eq!(a.store_file(&d.join("missing"), 5000), Err(StoreError::Io));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_tampered_cut_extended_or_swapped_blob_does_not_open() {
    let d = dir("tamper-blob");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let plain = pattern(2 * CHUNK + 10);
    let f = a
        .store_file(&write_source(&d, "a.bin", &plain), 100 << 20)
        .unwrap();
    let g = a
        .store_file(
            &write_source(&d, "b.bin", &pattern(2 * CHUNK + 10)),
            100 << 20,
        )
        .unwrap();
    let path = blob_path(&d.join(BLOB_DIR), &f.blob);
    let good = std::fs::read(&path).unwrap();
    assert_eq!(restored(&a, &f).unwrap(), plain);
    // One flipped bit anywhere in the ciphertext of the first chunk.
    let mut bad = good.clone();
    bad[8 + NONCE_BYTES + 4 + 100] ^= 1;
    std::fs::write(&path, &bad).unwrap();
    assert!(restored(&a, &f).is_err());
    // Cut off at a chunk boundary: the last chunk is gone.
    let first = 8 + NONCE_BYTES + 4 + CHUNK + TAG_BYTES;
    std::fs::write(&path, &good[..first]).unwrap();
    assert!(restored(&a, &f).is_err());
    let second = first + NONCE_BYTES + 4 + CHUNK + TAG_BYTES;
    std::fs::write(&path, &good[..second]).unwrap();
    assert!(restored(&a, &f).is_err());
    // The first chunk repeated at the end, or garbage after the end.
    let mut longer = good.clone();
    longer.extend_from_slice(&good[8..first]);
    std::fs::write(&path, &longer).unwrap();
    assert!(restored(&a, &f).is_err());
    let mut tail = good.clone();
    tail.push(0);
    std::fs::write(&path, &tail).unwrap();
    assert!(restored(&a, &f).is_err());
    // The blob of another file under this name.
    let other = std::fs::read(blob_path(&d.join(BLOB_DIR), &g.blob)).unwrap();
    std::fs::write(&path, &other).unwrap();
    assert!(restored(&a, &f).is_err());
    // Chunks 1 and 2 swapped inside one blob.
    let mut swapped = good[..8].to_vec();
    let chunk = NONCE_BYTES + 4 + CHUNK + TAG_BYTES;
    swapped.extend_from_slice(&good[8 + chunk..8 + 2 * chunk]);
    swapped.extend_from_slice(&good[8..8 + chunk]);
    swapped.extend_from_slice(&good[8 + 2 * chunk..]);
    std::fs::write(&path, &swapped).unwrap();
    assert!(restored(&a, &f).is_err());
    // A wrong size in the record.
    std::fs::write(&path, &good).unwrap();
    let lie = FileRef {
        size: f.size - 1,
        ..f.clone()
    };
    assert!(restored(&a, &lie).is_err());
    assert_eq!(
        restored(&a, &f).unwrap(),
        plain,
        "the good file still opens"
    );
    // A name that is a path never opens anything.
    let evil = FileRef {
        blob: "../../etc/passwd".into(),
        ..f
    };
    assert_eq!(restored(&a, &evil), Err(StoreError::Io));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn an_altered_index_a_foreign_file_and_a_lost_key_do_not_open() {
    let d = dir("tamper-index");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    a.insert(item("text", 9)).unwrap();
    a.flush();
    let path = d.join(INDEX_NAME);
    let good = std::fs::read(&path).unwrap();
    let mut bad = good.clone();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    std::fs::write(&path, &bad).unwrap();
    let b = open_in(&d, &keys);
    assert_eq!(b.status(), Status::Unreadable);
    assert!(b.items().is_empty());
    // Plain JSON is never read.
    std::fs::write(&path, br#"{"v":1,"items":[]}"#).unwrap();
    assert_eq!(open_in(&d, &keys).status(), Status::Unreadable);
    // The counter is part of what the tag covers.
    let mut counter = good.clone();
    counter[8 + 7] ^= 1;
    std::fs::write(&path, &counter).unwrap();
    assert_eq!(open_in(&d, &keys).status(), Status::Unreadable);
    // A lost key.
    std::fs::write(&path, &good).unwrap();
    let fresh = Arc::new(MemoryKeyStore::default());
    assert_eq!(open_in(&d, &fresh).status(), Status::Unreadable);
    // The next save replaces the unreadable file.
    let c = open_in(&d, &fresh);
    c.insert(item("new", 1)).unwrap();
    assert!(c.flush());
    assert_eq!(c.status(), Status::Stored);
    assert_eq!(open_in(&d, &fresh).items().len(), 1);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn an_older_copy_of_the_index_is_not_applied() {
    let d = dir("rollback");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    a.insert(item("first", 1)).unwrap();
    a.flush();
    let old = std::fs::read(d.join(INDEX_NAME)).unwrap();
    let second = item("second", 2);
    let second_id = second.id.clone();
    a.insert(second).unwrap();
    a.flush();
    // The attacker puts the older file back.
    std::fs::write(d.join(INDEX_NAME), &old).unwrap();
    let b = open_in(&d, &keys);
    assert_eq!(b.status(), Status::RolledBack);
    assert!(b.items().is_empty(), "not applied, not trusted");
    // The next save replaces the file, and the counter never goes down.
    b.insert(item("third", 3)).unwrap();
    assert!(b.flush());
    let c = open_in(&d, &keys);
    assert_eq!(c.status(), Status::Stored);
    assert_eq!(c.items().len(), 1);
    assert_ne!(c.items()[0].id, second_id);
    // Deleting the last item leaves no file, and the old file does not come back as newer.
    let before_delete = std::fs::read(d.join(INDEX_NAME)).unwrap();
    c.remove(&c.items()[0].id);
    assert!(!d.join(INDEX_NAME).exists());
    std::fs::write(d.join(INDEX_NAME), &before_delete).unwrap();
    assert_eq!(open_in(&d, &keys).status(), Status::RolledBack);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn without_a_keyring_items_stay_in_memory_and_no_file_is_taken() {
    let d = dir("nokeyring");
    let keys = Arc::new(MemoryKeyStore::default());
    keys.down.store(true, Ordering::SeqCst);
    let a = open_in(&d, &keys);
    assert_eq!(a.status(), Status::Memory);
    a.insert(item("in memory", 1)).unwrap();
    a.flush();
    assert!(!d.join(INDEX_NAME).exists());
    let src = write_source(&d, "f.bin", b"x");
    assert_eq!(a.store_file(&src, 100), Err(StoreError::NoStore));
    assert_eq!(a.items().len(), 1);
    // The keyring comes back: the next flush writes.
    keys.down.store(false, Ordering::SeqCst);
    a.update(&a.items()[0].id, |i| i.text = "again".into());
    assert!(a.flush());
    assert!(d.join(INDEX_NAME).exists());
    // No place at all: memory, flush is a no-op that does not complain.
    let m = Scheduled::open(None, None);
    m.insert(item("x", 1)).unwrap();
    assert!(m.flush());
    assert_eq!(m.status(), Status::Memory);
    assert_eq!(m.store_file(&src, 100), Err(StoreError::NoStore));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn the_limits_hold_for_the_list_the_files_and_the_total() {
    let d = dir("caps");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let with_bytes = |n: u64, files: usize| {
        let mut i = item("x", 1);
        i.files = (0..files)
            .map(|_| FileRef {
                blob: sched::new_id().unwrap(),
                name: "f".into(),
                mime: String::new(),
                size: n / u64::try_from(files.max(1)).unwrap(),
            })
            .collect();
        i
    };
    assert_eq!(
        a.insert(with_bytes(sched::MAX_ITEM_BYTES + 1, 1)),
        Err(StoreError::TooBig)
    );
    assert_eq!(
        a.insert(with_bytes(10, sched::MAX_FILES + 1)),
        Err(StoreError::TooManyFiles)
    );
    for _ in 0..4 {
        a.insert(with_bytes(sched::MAX_ITEM_BYTES, 1)).unwrap();
    }
    assert_eq!(a.file_bytes(), sched::MAX_TOTAL_BYTES);
    assert_eq!(a.insert(with_bytes(1, 1)), Err(StoreError::TotalTooBig));
    let b = open_in(&dir("caps2"), &keys);
    for _ in 0..sched::MAX_ITEMS {
        b.insert(item("x", 1)).unwrap();
    }
    assert_eq!(b.insert(item("x", 1)), Err(StoreError::TooMany));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn removing_an_item_deletes_its_files_after_the_index_is_written() {
    let d = dir("remove");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let f = a
        .store_file(&write_source(&d, "a.bin", &pattern(100)), 1000)
        .unwrap();
    let mut it = item("with file", 1);
    it.files.push(f.clone());
    let id = it.id.clone();
    a.insert(it).unwrap();
    a.flush();
    let path = blob_path(&d.join(BLOB_DIR), &f.blob);
    assert!(path.exists());
    assert!(a.remove(&id).is_some());
    assert!(!path.exists());
    assert!(a.remove(&id).is_none());
    assert!(!d.join(INDEX_NAME).exists(), "no items, no file");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn files_no_item_points_to_are_swept_at_the_start() {
    let d = dir("sweep");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let kept = a
        .store_file(&write_source(&d, "k.bin", &pattern(10)), 100)
        .unwrap();
    let orphan = a
        .store_file(&write_source(&d, "o.bin", &pattern(10)), 100)
        .unwrap();
    let mut it = item("x", 1);
    it.files.push(kept.clone());
    a.insert(it).unwrap();
    a.flush();
    std::fs::write(d.join(BLOB_DIR).join("stray.tmp"), b"junk").unwrap();
    let b = open_in(&d, &keys);
    let dirp = d.join(BLOB_DIR);
    assert!(blob_path(&dirp, &kept.blob).exists());
    assert!(!blob_path(&dirp, &orphan.blob).exists());
    assert!(!dirp.join("stray.tmp").exists());
    assert_eq!(b.items().len(), 1);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_send_that_was_cut_off_is_uncertain_after_the_restart() {
    let d = dir("uncertain");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let it = item("x", 1);
    let id = it.id.clone();
    a.insert(it).unwrap();
    a.update(&id, |i| i.phase = Phase::Sending);
    assert!(a.flush());
    let b = open_in(&d, &keys);
    assert_eq!(b.get(&id).unwrap().phase, Phase::Uncertain);
    assert!(b.flush(), "the change is written at the next flush");
    assert_eq!(open_in(&d, &keys).get(&id).unwrap().phase, Phase::Uncertain);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_hostile_index_loses_what_is_not_safe() {
    let d = dir("hostile");
    let keys = Arc::new(MemoryKeyStore::default());
    let _a = open_in(&d, &keys);
    // An item whose file name is a path, one with too many files, a duplicate id, a huge text.
    let mut evil_path = item("evil", 1);
    evil_path.files.push(FileRef {
        blob: "../../x".into(),
        name: "n".into(),
        mime: String::new(),
        size: 1,
    });
    let mut many = item("many", 2);
    many.files = (0..=sched::MAX_FILES)
        .map(|_| FileRef {
            blob: sched::new_id().unwrap(),
            name: "n".into(),
            mime: String::new(),
            size: 1,
        })
        .collect();
    let dup = item("dup", 3);
    let mut huge = item(&"x".repeat(sched::MAX_TEXT_BYTES + 100), 4);
    huge.title = "t".repeat(5000);
    huge.files.push(FileRef {
        blob: sched::new_id().unwrap(),
        name: format!("../{}\u{202e}\n.pdf", "n".repeat(5000)),
        mime: String::new(),
        size: 1,
    });
    let ok = item("fine", 5);
    let file = File {
        v: 1,
        items: vec![evil_path, many, dup.clone(), dup, huge, ok],
    };
    let key = DataKey::generate().unwrap();
    let bytes = seal(&key, 1, &serde_json::to_vec(&file).unwrap()).unwrap();
    std::fs::write(d.join(INDEX_NAME), bytes).unwrap();
    keys.store(KEY_NAME, &KeyRecord { key, counter: 1 })
        .unwrap();
    let b = open_in(&d, &keys);
    let texts: Vec<usize> = b.items().iter().map(|i| i.text.len()).collect();
    assert_eq!(b.items().len(), 3, "{texts:?}");
    let huge = b.items().into_iter().find(|i| i.due_ms == 4).unwrap();
    assert!(huge.text.len() <= sched::MAX_TEXT_BYTES);
    assert!(huge.title.chars().count() <= sched::MAX_NAME_CHARS);
    let name = &huge.files[0].name;
    assert!(name.len() <= whinchat_protocol::MAX_FILENAME_BYTES && name.ends_with("n.pdf"));
    assert!(
        whinchat_protocol::filename::is_safe_filename(name),
        "{name}"
    );
    // A future version of the file is not read.
    let key = DataKey::generate().unwrap();
    let future = File {
        v: 2,
        items: vec![item("future", 1)],
    };
    std::fs::write(
        d.join(INDEX_NAME),
        seal(&key, 9, &serde_json::to_vec(&future).unwrap()).unwrap(),
    )
    .unwrap();
    keys.store(KEY_NAME, &KeyRecord { key, counter: 9 })
        .unwrap();
    assert_eq!(open_in(&d, &keys).status(), Status::Unreadable);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn account_removal_marks_its_items() {
    let d = dir("gone");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    a.insert(item("mine", 1)).unwrap();
    let mut other = item("other", 2);
    other.account = "corp:p2".into();
    a.insert(other).unwrap();
    assert_eq!(a.mark_account_gone("corp:p1"), 1);
    assert_eq!(a.mark_account_gone("corp:p1"), 0);
    let items = a.items();
    assert_eq!(items[0].phase, Phase::Cannot);
    assert_eq!(items[0].reason, "account");
    assert_eq!(items[1].phase, Phase::Waiting);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn destroy_removes_files_blobs_and_keys() {
    let d = dir("destroy");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let f = a
        .store_file(&write_source(&d, "a.bin", &pattern(10)), 100)
        .unwrap();
    let mut it = item("x", 1);
    it.files.push(f);
    a.insert(it).unwrap();
    a.flush();
    assert!(keys.accounts().contains(&KEY_NAME.to_string()));
    a.destroy();
    assert!(!d.join(INDEX_NAME).exists());
    assert!(!d.join(BLOB_DIR).exists());
    assert!(keys.accounts().is_empty());
    assert!(a.items().is_empty());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn forget_memory_and_reload_keep_the_data_on_disk() {
    let d = dir("lock");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    a.insert(item("kept", 1)).unwrap();
    a.forget_memory();
    assert!(a.items().is_empty());
    a.reload();
    assert_eq!(a.items()[0].text, "kept");
    let _ = std::fs::remove_dir_all(d);
}

// ---- key rotation ----

fn with_file(a: &Scheduled, d: &Path, name: &str, size: usize) -> (String, FileRef, Vec<u8>) {
    let plain = pattern(size);
    let f = a
        .store_file(&write_source(d, name, &plain), 100 << 20)
        .unwrap();
    let mut it = item(name, 1);
    it.files.push(f.clone());
    let id = it.id.clone();
    a.insert(it).unwrap();
    (id, f, plain)
}

#[test]
fn the_key_rotation_reseals_the_index_and_every_blob() {
    let d = dir("rotate");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let (_, f1, p1) = with_file(&a, &d, "a.bin", CHUNK + 5);
    let (_, f2, p2) = with_file(&a, &d, "b.bin", 10);
    a.flush();
    let old = keys.load(KEY_NAME).unwrap().unwrap();
    let old_blob = std::fs::read(blob_path(&d.join(BLOB_DIR), &f1.blob)).unwrap();
    assert_eq!(a.rotate_key(), Ok(()));
    let new = keys.load(KEY_NAME).unwrap().unwrap();
    assert_ne!(old.key.to_hex().as_str(), new.key.to_hex().as_str());
    assert!(new.counter > old.counter);
    assert!(keys.load(NEXT_KEY_NAME).unwrap().is_none());
    // The files changed, and the old key does not open them.
    let new_blob = std::fs::read(blob_path(&d.join(BLOB_DIR), &f1.blob)).unwrap();
    assert_ne!(old_blob, new_blob);
    let mut sink = |_: &[u8], _: bool| Ok(());
    assert!(
        open_blob(
            &old.key,
            &f1.blob,
            &mut &new_blob[..],
            new_blob.len() as u64,
            f1.size,
            &mut sink
        )
        .is_err()
    );
    let index = std::fs::read(d.join(INDEX_NAME)).unwrap();
    assert!(open(&old.key, &index).is_none());
    assert!(open(&new.key, &index).is_some());
    // The running store and a restarted one read everything.
    assert_eq!(restored(&a, &f1).unwrap(), p1);
    let b = open_in(&d, &keys);
    assert_eq!(b.items().len(), 2);
    assert_eq!(restored(&b, &f1).unwrap(), p1);
    assert_eq!(restored(&b, &f2).unwrap(), p2);
    // Nothing is left beside the files.
    let names: Vec<String> = std::fs::read_dir(d.join(BLOB_DIR))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    // New items still work after the rotation.
    let (_, f3, p3) = with_file(&b, &d, "c.bin", 70);
    b.flush();
    assert_eq!(restored(&open_in(&d, &keys), &f3).unwrap(), p3);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_rotation_of_an_empty_store_and_a_memory_store() {
    let d = dir("rotate-empty");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    assert_eq!(a.rotate_key(), Ok(()));
    assert!(!d.join(INDEX_NAME).exists());
    assert_eq!(
        Scheduled::open(None, None).rotate_key(),
        Err(RotateError::NotStored)
    );
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_rotation_that_cannot_store_its_key_changes_nothing() {
    let d = dir("rotate-down");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let (_, f, plain) = with_file(&a, &d, "a.bin", 100);
    a.flush();
    let index = std::fs::read(d.join(INDEX_NAME)).unwrap();
    keys.down.store(true, Ordering::SeqCst);
    assert_eq!(a.rotate_key(), Err(RotateError::Failed));
    keys.down.store(false, Ordering::SeqCst);
    assert_eq!(std::fs::read(d.join(INDEX_NAME)).unwrap(), index);
    assert_eq!(restored(&open_in(&d, &keys), &f).unwrap(), plain);
    let _ = std::fs::remove_dir_all(d);
}

/// The state a crash leaves, built from a finished rotation: the files as they were before
/// (`old_*`) or as they are after.
struct Crash {
    d: crate::core::settings::TempDir,
    keys: Arc<MemoryKeyStore>,
    f: FileRef,
    plain: Vec<u8>,
    old_key: KeyRecord,
    new_key: KeyRecord,
    old_index: Vec<u8>,
    old_blob: Vec<u8>,
    new_index: Vec<u8>,
    new_blob: Vec<u8>,
}

fn crash_fixture(name: &str) -> Crash {
    let d = dir(name);
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let (_, f, plain) = with_file(&a, &d, "a.bin", CHUNK + 9);
    a.flush();
    let old_key = keys.load(KEY_NAME).unwrap().unwrap();
    let path = blob_path(&d.join(BLOB_DIR), &f.blob);
    let old_index = std::fs::read(d.join(INDEX_NAME)).unwrap();
    let old_blob = std::fs::read(&path).unwrap();
    a.rotate_key().unwrap();
    Crash {
        new_key: keys.load(KEY_NAME).unwrap().unwrap(),
        new_index: std::fs::read(d.join(INDEX_NAME)).unwrap(),
        new_blob: std::fs::read(&path).unwrap(),
        d,
        keys,
        f,
        plain,
        old_key,
        old_index,
        old_blob,
    }
}

#[test]
fn a_rotation_cut_off_before_the_index_changed_is_taken_back() {
    let c = crash_fixture("crash-before");
    let blobs = c.d.join(BLOB_DIR);
    // The old index and blob, the new blob beside it, the next key stored.
    std::fs::write(c.d.join(INDEX_NAME), &c.old_index).unwrap();
    std::fs::write(blob_path(&blobs, &c.f.blob), &c.old_blob).unwrap();
    std::fs::write(next_path(&blobs, &c.f.blob), &c.new_blob).unwrap();
    c.keys.store(KEY_NAME, &c.old_key).unwrap();
    c.keys.store(NEXT_KEY_NAME, &c.new_key).unwrap();
    let b = open_in(&c.d, &c.keys);
    assert_eq!(b.status(), Status::Stored);
    assert_eq!(restored(&b, &c.f).unwrap(), c.plain);
    assert!(!next_path(&blobs, &c.f.blob).exists());
    assert!(c.keys.load(NEXT_KEY_NAME).unwrap().is_none());
    assert_eq!(
        c.keys
            .load(KEY_NAME)
            .unwrap()
            .unwrap()
            .key
            .to_hex()
            .as_str(),
        c.old_key.key.to_hex().as_str()
    );
    let _ = std::fs::remove_dir_all(&c.d);
}

#[test]
fn a_rotation_cut_off_after_the_index_changed_is_finished() {
    let c = crash_fixture("crash-after");
    let blobs = c.d.join(BLOB_DIR);
    // The new index, the old blob under its name, the new blob still beside it.
    std::fs::write(c.d.join(INDEX_NAME), &c.new_index).unwrap();
    std::fs::write(blob_path(&blobs, &c.f.blob), &c.old_blob).unwrap();
    std::fs::write(next_path(&blobs, &c.f.blob), &c.new_blob).unwrap();
    c.keys.store(KEY_NAME, &c.old_key).unwrap();
    c.keys.store(NEXT_KEY_NAME, &c.new_key).unwrap();
    let b = open_in(&c.d, &c.keys);
    assert_eq!(b.status(), Status::Stored);
    assert_eq!(b.items().len(), 1);
    assert_eq!(restored(&b, &c.f).unwrap(), c.plain);
    assert!(!next_path(&blobs, &c.f.blob).exists());
    assert!(c.keys.load(NEXT_KEY_NAME).unwrap().is_none());
    assert_eq!(
        c.keys
            .load(KEY_NAME)
            .unwrap()
            .unwrap()
            .key
            .to_hex()
            .as_str(),
        c.new_key.key.to_hex().as_str()
    );
    // And once more after a restart.
    assert_eq!(restored(&open_in(&c.d, &c.keys), &c.f).unwrap(), c.plain);
    let _ = std::fs::remove_dir_all(&c.d);
}

#[test]
fn a_rotation_cut_off_after_the_blobs_moved_but_before_the_key_is_finished() {
    let c = crash_fixture("crash-late");
    // New index and blob in place, the key entry still the old one, the next key stored.
    c.keys.store(KEY_NAME, &c.old_key).unwrap();
    c.keys.store(NEXT_KEY_NAME, &c.new_key).unwrap();
    let b = open_in(&c.d, &c.keys);
    assert_eq!(restored(&b, &c.f).unwrap(), c.plain);
    assert!(c.keys.load(NEXT_KEY_NAME).unwrap().is_none());
    let _ = std::fs::remove_dir_all(&c.d);
}

#[test]
fn an_index_whose_key_is_out_of_sight_is_set_aside_with_its_blobs() {
    let d = dir("key-out-of-sight");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let (_, f, plain) = with_file(&a, &d, "a.bin", 100);
    assert!(a.flush());
    drop(a);
    let old = keys.load(KEY_NAME).unwrap().unwrap();
    keys.delete(KEY_NAME).unwrap();
    // The keyring answers but does not show the entry: set aside, not written over.
    let b = open_in(&d, &keys);
    assert_eq!(b.status(), Status::Unreadable);
    b.insert(item("new", 1)).unwrap();
    // Not written anywhere (set aside): flush reports it, the item stays in memory.
    assert!(!b.flush());
    drop(b);
    drop(open_in(&d, &keys));
    // The key comes back: the old index and its blob are still there.
    let aside = crate::core::profilecheck::asides_of(&d.join(INDEX_NAME));
    assert_eq!(aside.len(), 1);
    std::fs::rename(&aside[0], d.join(INDEX_NAME)).unwrap();
    keys.store(KEY_NAME, &old).unwrap();
    let c = open_in(&d, &keys);
    assert_eq!(c.status(), Status::Stored);
    assert_eq!(restored(&c, &f).unwrap(), plain);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_rotated_blob_that_cannot_take_its_place_is_placed_at_the_next_start() {
    let d = dir("rotate-rename-fails");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    let (_, f, plain) = with_file(&a, &d, "a.bin", 100);
    assert!(a.flush());
    FAIL_RENAME.with(|c| c.set(true));
    let rotated = a.rotate_key();
    FAIL_RENAME.with(|c| c.set(false));
    assert!(rotated.is_err());
    drop(a);
    let b = open_in(&d, &keys);
    assert_eq!(b.status(), Status::Stored);
    assert_eq!(restored(&b, &f).unwrap(), plain);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn while_the_index_is_set_aside_no_new_key_replaces_its_own() {
    let d = dir("aside-key");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    a.insert(item("old", 9)).unwrap();
    assert!(a.flush());
    keys.delete(KEY_NAME).unwrap();
    let path = d.join(INDEX_NAME);
    let b = open_in(&d, &keys);
    assert_eq!(b.status(), Status::Unreadable);
    assert_eq!(crate::core::profilecheck::asides_of(&path).len(), 1);
    b.insert(item("new", 1)).unwrap();
    // Not written anywhere: the panic lock keeps the item instead of forgetting it.
    assert!(!b.flush());
    b.forget_memory();
    assert_eq!(b.items().len(), 1);
    assert!(b.rotate_key().is_err());
    // No key under the name (it would replace the old one) and no index: kept in memory.
    assert!(keys.load(KEY_NAME).unwrap().is_none() && !path.exists());
    assert_eq!(b.status(), Status::Memory);
    assert_eq!(b.items()[0].text, "new");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_cut_off_rotation_does_not_replace_the_key_of_a_set_aside_index() {
    let d = dir("aside-next");
    let keys = Arc::new(MemoryKeyStore::default());
    let a = open_in(&d, &keys);
    a.insert(item("old", 9)).unwrap();
    assert!(a.flush());
    let old = keys.load(KEY_NAME).unwrap().unwrap();
    // The key is out of sight at the start: the index is set aside.
    keys.delete(KEY_NAME).unwrap();
    let path = d.join(INDEX_NAME);
    let b = open_in(&d, &keys);
    assert_eq!(crate::core::profilecheck::asides_of(&path).len(), 1);
    // The old key comes back together with the next key of a rotation cut off earlier.
    keys.store(KEY_NAME, &old).unwrap();
    let next = KeyRecord {
        key: DataKey::generate().unwrap(),
        counter: 1,
    };
    keys.store(NEXT_KEY_NAME, &next).unwrap();
    b.reload();
    // The set-aside copy still opens under the key the keyring holds.
    let copy = std::fs::read(&crate::core::profilecheck::asides_of(&path)[0]).unwrap();
    assert!(open(&keys.load(KEY_NAME).unwrap().unwrap().key, &copy).is_some());
    assert!(keys.load(NEXT_KEY_NAME).unwrap().is_none());
    let _ = std::fs::remove_dir_all(d);
}
