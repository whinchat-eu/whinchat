//! Deleting files so that their content does not stay in the free blocks of a plain disk: the
//! bytes are overwritten with zeros, flushed, and then the file is unlinked.
//!
//! This is best effort and says nothing more. A solid-state disk, a copy-on-write or journaling
//! file system, a snapshot or a backup may keep older blocks that no program can reach. What
//! really protects the message cache is that its content is encrypted and that the key is deleted
//! with it (`docs/privacy-features.md`); the overwrite only narrows the window for the rest.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;

/// Overwrites at most this much of one file (the cache's segments are at most 8 MiB).
const MAX_OVERWRITE: u64 = 64 * 1024 * 1024;

/// Overwrites a regular file with zeros and unlinks it. A link, a directory or any other kind of
/// file is only unlinked, never written through. A file that does not exist is fine.
pub fn remove_file(path: &Path) -> io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.is_file() {
        // A failed overwrite (read-only file, full disk) does not stop the deletion.
        let _ = overwrite(path, meta.len().min(MAX_OVERWRITE));
    }
    std::fs::remove_file(path)
}

fn overwrite(path: &Path, len: u64) -> io::Result<()> {
    let mut f = OpenOptions::new().write(true).open(path)?;
    let zeros = vec![0u8; 64 * 1024];
    let mut left = len;
    while left > 0 {
        let n = usize::try_from(left.min(zeros.len() as u64)).unwrap_or(zeros.len());
        f.write_all(&zeros[..n])?;
        left -= n as u64;
    }
    f.sync_all()
}

/// Overwrites and unlinks every file of the directory (and of the directories in it), then removes
/// the directories. A missing directory is fine; the first error is returned after the rest was
/// tried.
pub fn remove_dir_all(dir: &Path) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut first = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let r = match entry.file_type() {
            Ok(t) if t.is_dir() => remove_dir_all(&path),
            _ => remove_file(&path),
        };
        if let Err(e) = r {
            first.get_or_insert(e);
        }
    }
    match std::fs::remove_dir(dir) {
        Ok(()) => first.map_or(Ok(()), Err),
        Err(e) => Err(first.unwrap_or(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::temp_dir;

    #[test]
    fn a_file_is_zeroed_and_gone_and_a_missing_one_is_fine() {
        let dir = temp_dir("shred-file");
        let f = dir.join("seg");
        std::fs::write(&f, b"secret words").unwrap();
        // A second name for the same file sees the zeros the moment the first is overwritten.
        let twin = dir.join("twin");
        std::fs::hard_link(&f, &twin).unwrap();
        remove_file(&f).unwrap();
        assert!(!f.exists());
        assert_eq!(std::fs::read(&twin).unwrap(), vec![0u8; 12]);
        remove_file(&dir.join("missing")).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_removed_and_its_target_is_not_written() {
        let dir = temp_dir("shred-link");
        let target = dir.join("target");
        std::fs::write(&target, "keep").unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        remove_file(&link).unwrap();
        assert!(!link.exists());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    }

    #[test]
    fn a_directory_tree_goes_with_everything_in_it() {
        let dir = temp_dir("shred-dir");
        let tree = dir.join("a");
        std::fs::create_dir_all(tree.join("b")).unwrap();
        std::fs::write(tree.join("one"), "1").unwrap();
        std::fs::write(tree.join("b").join("two"), "2").unwrap();
        remove_dir_all(&tree).unwrap();
        assert!(!tree.exists() && dir.exists());
        remove_dir_all(&tree).unwrap();
    }
}
