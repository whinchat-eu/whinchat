// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The disk cache's remaining paths: private files, a body that can't be
//! put in place, use marks, tags, the cache folder, and fetches as of now.

use super::*;

/// A body of fixed chunks.
struct Chunks(Vec<&'static [u8]>);

impl ChunkSource for Chunks {
    async fn next_chunk(&mut self) -> Result<Option<bytes::Bytes>> {
        if self.0.is_empty() {
            return Ok(None);
        }
        Ok(Some(bytes::Bytes::from_static(self.0.remove(0))))
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ost-test-cache-{name}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[tokio::test]
async fn a_private_copy_is_owner_only_and_whole() {
    let dir = tmp("private");
    let path = dir.join("sub/copy.bin");
    let n = stream_to_private(&mut Chunks(vec![b"ab", b"cde"]), &path)
        .await
        .unwrap();
    assert_eq!(n, 5);
    assert_eq!(std::fs::read(&path).unwrap(), b"abcde");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // The folder it made for it is owner-only too.
        let mode = std::fs::metadata(dir.join("sub"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_body_that_cannot_take_its_place_leaves_no_part_file() {
    let dir = tmp("rename");
    // A folder where the file should go: the finished body can't replace it.
    let path = dir.join("taken");
    std::fs::create_dir_all(path.join("inside")).unwrap();
    assert!(
        stream_to_path(&mut Chunks(vec![b"body"]), &path)
            .await
            .is_err()
    );
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["taken"], "no part file left");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_short_body_is_its_whole_prefix() {
    let got = read_prefix(&mut Chunks(vec![b"abc", b"def"]), 100)
        .await
        .unwrap();
    assert_eq!(got, b"abcdef");
    let got = read_prefix(&mut Chunks(vec![b"abc", b"def"]), 4)
        .await
        .unwrap();
    assert_eq!(got, b"abcd");
    let got = read_prefix(&mut Chunks(Vec::new()), 4).await.unwrap();
    assert!(got.is_empty());
}

#[test]
fn touching_a_file_marks_it_used_now() {
    let dir = tmp("touch");
    let p = dir.join("t.jpg");
    std::fs::write(&p, b"x").unwrap();
    let old = SystemTime::now() - Duration::from_secs(10 * 24 * 3600);
    let f = std::fs::File::options().write(true).open(&p).unwrap();
    f.set_times(
        std::fs::FileTimes::new()
            .set_accessed(old)
            .set_modified(old),
    )
    .unwrap();
    drop(f);
    touch(&p);
    let meta = std::fs::metadata(&p).unwrap();
    let accessed = meta.accessed().unwrap();
    assert!(
        SystemTime::now()
            .duration_since(accessed)
            .unwrap_or_default()
            < Duration::from_secs(3600)
    );
    // The write time stays: freshness goes by it.
    assert!(!fresh(&p, Duration::from_secs(3600)));
    // A missing file: nothing happens.
    touch(&dir.join("missing.jpg"));
    assert!(!dir.join("missing.jpg").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn tags_are_short_stable_and_differ() {
    let a = tag("2026-12-01T10:00:00Z");
    assert_eq!(a.len(), 12);
    assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(a, tag("2026-12-01T10:00:00Z"));
    assert_ne!(a, tag("2026-12-01T10:00:01Z"));
}

#[test]
fn the_cache_folder_is_whinchat_under_the_users_cache() {
    let expect = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .map(|b| b.join("whinchat"));
    assert_eq!(base(), expect);
    if let Some(b) = base() {
        assert!(b.ends_with("whinchat"));
    }
}

#[test]
fn sweeping_missing_folders_does_nothing() {
    let dir = tmp("sweep-none");
    let s = sweep(&dir, &["thumbs", "videos"], 0, MIN_AGE, SystemTime::now());
    assert_eq!(s, Swept::default());
    // Files under the cap stay however old.
    std::fs::create_dir_all(dir.join("thumbs")).unwrap();
    std::fs::write(dir.join("thumbs/a.jpg"), b"1234").unwrap();
    let later = SystemTime::now() + Duration::from_secs(365 * 24 * 3600);
    let s = sweep(&dir, &["thumbs"], 4, MIN_AGE, later);
    assert_eq!((s.files, s.left), (0, 4));
    // Over it, and old enough: gone, its folder kept.
    let s = sweep(&dir, &["thumbs"], 0, MIN_AGE, later);
    assert_eq!((s.files, s.bytes, s.left), (1, 4, 0));
    assert!(dir.join("thumbs").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn fetches_as_of_now() {
    let m = FetchMap::new();
    assert_eq!(m.begin("k"), Fetch::Start);
    assert_eq!(m.begin("k"), Fetch::Wait);
    m.failed("k");
    // Failed a moment ago: wait.
    assert_eq!(m.begin("k"), Fetch::Wait);
    // A failure with nothing in flight counts from none.
    m.failed("never-started");
    assert_eq!(m.begin("never-started"), Fetch::Wait);
    m.done("k", "file:///no/such/ost/file.png".into());
    // Its file is gone: fetched again.
    assert_eq!(m.begin("k"), Fetch::Start);
    m.done("k", "qrc:/kept.png".into());
    assert_eq!(m.begin("k"), Fetch::Ready("qrc:/kept.png".into()));
    assert_eq!(FetchMap::backoff(0), FetchMap::RETRY);
    assert_eq!(FetchMap::backoff(1), FetchMap::RETRY);
    assert_eq!(FetchMap::backoff(3), FetchMap::RETRY * 4);
}
