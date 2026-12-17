//! Files that hold personal data: private (mode 0600), written atomically.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A file that is only readable by the owner (Unix: mode 0600).
fn private_options() -> std::fs::OpenOptions {
    let mut o = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o
}

/// Creates `dir` and its missing parents; the new ones are private (0700).
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}

/// Writes `bytes` to a new temporary file next to `path`, then renames it
/// over `path`. The file is private from the first byte on. The temporary
/// name is unique per call, so concurrent writers (also of another process)
/// never share a file, and a leftover or a planted link is never opened.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    create_private_dir(dir)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = PathBuf::from(tmp);
    let written = (|| {
        // `create_new` fails on anything that exists, a link included.
        let mut f = private_options().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Appends `bytes` to a private file (created when missing; an existing one
/// is made private). Refuses a symbolic link.
// shortcut: the link check and the open are two steps; fine for a directory
// only the owner writes to, upgrade to O_NOFOLLOW when `libc` is a dependency.
pub fn append_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        create_private_dir(dir)?;
    }
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(std::io::Error::other("refusing to append to a link"));
    }
    let mut f = private_options().append(true).create(true).open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(bytes)
}

/// Reads a file of at most `max` bytes; `None` when missing or too big.
pub fn read_bytes_bounded(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    f.take(max + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= max).then_some(bytes)
}

/// Reads a text file of at most `max` bytes; `None` when missing, too big or
/// not UTF-8.
pub fn read_bounded(path: &Path, max: u64) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// The last lines of a text file, at most `max` bytes of them (a cut first
/// line is dropped); the whole file when it is small. `None` when missing,
/// not a file or not UTF-8.
pub fn read_tail(path: &Path, max: u64) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    if meta.len() <= max {
        f.read_to_end(&mut buf).ok()?;
    } else {
        f.seek(SeekFrom::End(-i64::try_from(max).ok()?)).ok()?;
        f.take(max).read_to_end(&mut buf).ok()?;
        let cut = buf
            .iter()
            .position(|b| *b == b'\n')
            .map_or(buf.len(), |i| i + 1);
        buf.drain(..cut);
    }
    String::from_utf8(buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::temp_dir;

    #[test]
    fn atomic_write_is_private_and_leaves_no_temporary_file() {
        let dir = temp_dir("fs-atomic");
        let path = dir.join("sub").join("f.json");
        write_private_atomic(&path, b"one").unwrap();
        write_private_atomic(&path, b"two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        assert!(!dir.join("sub").join("f.json.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn append_creates_a_private_file_and_adds_lines() {
        let dir = temp_dir("fs-append");
        let path = dir.join("log");
        append_private(&path, b"a\n").unwrap();
        append_private(&path, b"b\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\nb\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn bounded_read_refuses_big_and_missing_files() {
        let dir = temp_dir("fs-bounded");
        let path = dir.join("f");
        assert_eq!(read_bounded(&path, 10), None);
        std::fs::write(&path, "0123456789ab").unwrap();
        assert_eq!(read_bounded(&path, 10), None);
        assert_eq!(read_bounded(&path, 20).as_deref(), Some("0123456789ab"));
    }

    #[cfg(unix)]
    #[test]
    fn new_directories_are_private_and_an_existing_file_is_made_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("fs-modes");
        let path = dir.join("a").join("b").join("log");
        append_private(&path, b"x\n").unwrap();
        for d in [dir.join("a"), dir.join("a").join("b")] {
            assert_eq!(
                std::fs::metadata(&d).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        append_private(&path, b"y\n").unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed_when_writing() {
        let dir = temp_dir("fs-links");
        let target = dir.join("target");
        std::fs::write(&target, "keep").unwrap();
        let link = dir.join("log");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(append_private(&link, b"x").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        // The atomic write replaces a link by a file; the target stays.
        write_private_atomic(&link, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "new");
    }

    #[test]
    fn writers_of_one_file_never_share_a_temporary_file() {
        let dir = temp_dir("fs-concurrent");
        let path = dir.join("f.json");
        let writers: Vec<_> = (0..8)
            .map(|i| {
                let p = path.clone();
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        write_private_atomic(&p, format!("{{\"w\":{i}}}").as_bytes()).unwrap();
                        let text = std::fs::read_to_string(&p).unwrap();
                        assert!(text.starts_with("{\"w\":") && text.ends_with('}'), "{text}");
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no leftovers");
    }

    #[test]
    fn the_tail_keeps_whole_lines_that_fit() {
        let dir = temp_dir("fs-tail");
        let path = dir.join("f");
        assert_eq!(read_tail(&path, 10), None);
        std::fs::write(&path, "aaa\nbbb\nccc\n").unwrap();
        assert_eq!(read_tail(&path, 100).as_deref(), Some("aaa\nbbb\nccc\n"));
        assert_eq!(read_tail(&path, 6).as_deref(), Some("ccc\n"));
        assert_eq!(read_tail(&path, 9).as_deref(), Some("bbb\nccc\n"));
    }
}
