//! Files that hold personal data: private (mode 0600), written atomically.

use std::io::Write;
use std::path::{Path, PathBuf};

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

/// Writes `bytes` to a temporary file next to `path`, then renames it over
/// `path`. The file is private from the first byte on.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut f = private_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// Appends `bytes` to a private file (created when missing).
pub fn append_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    private_options()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(bytes)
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
}
