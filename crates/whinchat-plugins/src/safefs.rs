//! Race-free reading of files from the plugin folder and the plugin state folder.
//!
//! A check of a path followed by an open of the same path is a race: whoever can write the
//! folder swaps the file for a symbolic link, a FIFO (the open then blocks for ever) or a
//! device in between. Here a directory is opened once (`O_DIRECTORY | O_NOFOLLOW`), every
//! entry is opened relative to that descriptor (`openat`) with `O_NOFOLLOW | O_NONBLOCK`
//! (a FIFO or a device never blocks the open), and the **opened descriptor** is checked
//! with `fstat`: regular file, one link, owned by the current user, not writable for group
//! or others, not larger than the limit. The bytes are read from that descriptor only.

use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// The user the process runs as.
fn euid() -> u32 {
    // SAFETY: `geteuid` has no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

fn refuse(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, what.to_owned())
}

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::FileTooLarge, "is too large")
}

/// A name is one plain path component: no `/`, no NUL, not `.` or `..`.
fn component(name: &OsStr) -> io::Result<CString> {
    let b = name.as_bytes();
    if b.is_empty() || b == b"." || b == b".." || b.contains(&b'/') {
        return Err(refuse("not a plain file name"));
    }
    CString::new(b).map_err(|_| refuse("not a plain file name"))
}

/// Owner is the current user and neither group nor others may write.
fn check_owner_and_mode(md: &std::fs::Metadata, what: &str) -> io::Result<()> {
    if md.uid() != euid() {
        return Err(refuse(&format!("{what} is not owned by you")));
    }
    if md.mode() & 0o022 != 0 {
        return Err(refuse(&format!(
            "{what} is writable by group or others (chmod go-w)"
        )));
    }
    Ok(())
}

/// An open directory. Everything below it is reached through the descriptor.
#[derive(Debug)]
pub struct Dir {
    fd: OwnedFd,
}

impl Dir {
    /// Opens `path` as a directory. The last component must not be a link. With `strict`
    /// the directory must be owned by the user and not writable for group or others (the
    /// plugin folder); without it only the kind is checked (a state folder one level up).
    pub fn open(path: &Path, strict: bool) -> io::Result<Self> {
        let c = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| refuse("path contains a NUL byte"))?;
        Self::open_raw(libc::AT_FDCWD, &c, strict, true)
    }

    fn open_raw(base: i32, name: &CString, strict: bool, nofollow: bool) -> io::Result<Self> {
        let mut flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOCTTY;
        if nofollow {
            flags |= libc::O_NOFOLLOW;
        }
        // SAFETY: `name` is a valid NUL-terminated string; the result is checked.
        let fd = unsafe { libc::openat(base, name.as_ptr(), flags) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            return Err(match e.raw_os_error() {
                Some(libc::ELOOP | libc::ENOTDIR) => refuse("not a folder (or a link)"),
                _ => e,
            });
        }
        // SAFETY: `fd` is a new descriptor that nobody else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let md = File::from(fd.try_clone()?).metadata()?;
        if !md.is_dir() {
            return Err(refuse("not a folder"));
        }
        if strict {
            check_owner_and_mode(&md, "folder")?;
        }
        Ok(Self { fd })
    }

    /// A sub-folder, opened relative to this one (never through a link).
    pub fn open_dir(&self, name: &OsStr) -> io::Result<Self> {
        Self::open_raw(self.fd.as_raw_fd(), &component(name)?, true, true)
    }

    /// The names in this folder (no `.` and `..`), in no particular order.
    pub fn list(&self) -> io::Result<Vec<OsString>> {
        // SAFETY: `dup` of a valid descriptor; `fdopendir` takes over the duplicate.
        let dup = unsafe { libc::dup(self.fd.as_raw_fd()) };
        if dup < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `dup` is valid; on failure we close it ourselves.
        let dir = unsafe { libc::fdopendir(dup) };
        if dir.is_null() {
            let e = io::Error::last_os_error();
            // SAFETY: `fdopendir` failed, so the descriptor is still ours.
            unsafe { libc::close(dup) };
            return Err(e);
        }
        // SAFETY: `dir` is a valid stream until `closedir`.
        unsafe { libc::rewinddir(dir) };
        let mut names = Vec::new();
        loop {
            // SAFETY: `dir` is valid; the entry is copied before the next call.
            let ent = unsafe { libc::readdir(dir) };
            if ent.is_null() {
                break;
            }
            // SAFETY: `d_name` is a NUL-terminated array inside the entry.
            let name = unsafe { std::ffi::CStr::from_ptr((*ent).d_name.as_ptr()) }.to_bytes();
            if name != b"." && name != b".." {
                names.push(OsString::from_vec(name.to_vec()));
            }
        }
        // SAFETY: `dir` came from `fdopendir` and is closed once.
        unsafe { libc::closedir(dir) };
        Ok(names)
    }

    /// Reads the regular file `name` of this folder, at most `max` bytes. A link, FIFO,
    /// device, socket, folder, file of another owner, file with more than one link, file
    /// writable by group or others, or file over `max` is refused (and never blocks).
    pub fn read_file(&self, name: &OsStr, max: u64) -> io::Result<Vec<u8>> {
        let c = component(name)?;
        let flags =
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY;
        // SAFETY: `c` is a valid NUL-terminated string; the result is checked.
        let fd = unsafe { libc::openat(self.fd.as_raw_fd(), c.as_ptr(), flags) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            return Err(match e.raw_os_error() {
                Some(libc::ELOOP) => refuse("is a link"),
                _ => e,
            });
        }
        // SAFETY: `fd` is a new descriptor that nobody else owns.
        let file = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        let md = file.metadata()?;
        if !md.file_type().is_file() {
            return Err(refuse("is not a regular file"));
        }
        if md.nlink() != 1 {
            return Err(refuse("has more than one hard link"));
        }
        check_owner_and_mode(&md, "file")?;
        if md.len() > max {
            return Err(too_large());
        }
        let mut buf = Vec::new();
        file.take(max + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > max {
            return Err(too_large());
        }
        Ok(buf)
    }
}

/// Reads one file by path: the parent folder is opened first, then the file inside it
/// (checked as in [`Dir::read_file`]). For the state files (`settings.json`,
/// `permissions.json`). A missing file is `ErrorKind::NotFound`.
pub fn read_file(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let name = path.file_name().ok_or_else(|| refuse("not a file name"))?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let c = CString::new(parent.as_os_str().as_bytes())
        .map_err(|_| refuse("path contains a NUL byte"))?;
    // The parent may be reached through a link (a moved data folder); only the file is strict.
    Dir::open_raw(libc::AT_FDCWD, &c, false, false)?.read_file(name, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn tmp() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        d
    }

    fn put(dir: &Path, name: &str, data: &[u8]) {
        let p = dir.join(name);
        std::fs::write(&p, data).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    fn mkfifo(p: &Path) {
        assert!(Command::new("mkfifo").arg(p).status().unwrap().success());
    }

    fn read(dir: &Path, name: &str, max: u64) -> io::Result<Vec<u8>> {
        Dir::open(dir, true)?.read_file(OsStr::new(name), max)
    }

    #[test]
    fn a_regular_file_reads() {
        let d = tmp();
        put(d.path(), "a", b"hello");
        assert_eq!(read(d.path(), "a", 10).unwrap(), b"hello");
        assert_eq!(read_file(&d.path().join("a"), 10).unwrap(), b"hello");
        assert_eq!(
            read(d.path(), "nope", 10).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn a_fifo_is_refused_and_never_blocks() {
        let d = tmp();
        mkfifo(&d.path().join("f"));
        let t = Instant::now();
        let e = read(d.path(), "f", 10).unwrap_err();
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(e.to_string().contains("not a regular file"), "{e}");
        let e = read_file(&d.path().join("f"), 10).unwrap_err();
        assert!(e.to_string().contains("not a regular file"), "{e}");
    }

    #[test]
    fn a_fifo_swapped_in_after_the_listing_is_refused() {
        // The name was a regular file when the folder was listed; now it is a FIFO.
        let d = tmp();
        put(d.path(), "m.wasm", b"x");
        let dir = Dir::open(d.path(), true).unwrap();
        let names = dir.list().unwrap();
        assert_eq!(names, [OsString::from("m.wasm")]);
        std::fs::remove_file(d.path().join("m.wasm")).unwrap();
        mkfifo(&d.path().join("m.wasm"));
        let e = dir.read_file(&names[0], 10).unwrap_err();
        assert!(e.to_string().contains("not a regular file"), "{e}");
    }

    #[test]
    fn a_symlink_is_refused() {
        let d = tmp();
        put(d.path(), "real", b"x");
        symlink("real", d.path().join("l")).unwrap();
        symlink("/nonexistent", d.path().join("dangling")).unwrap();
        for n in ["l", "dangling"] {
            let e = read(d.path(), n, 10).unwrap_err();
            assert!(e.to_string().contains("link"), "{e}");
        }
        // Also as the last component of the folder itself.
        symlink(d.path(), d.path().join("dirlink")).unwrap();
        assert!(Dir::open(&d.path().join("dirlink"), true).is_err());
        assert!(
            Dir::open(d.path(), true)
                .unwrap()
                .open_dir(OsStr::new("dirlink"))
                .is_err()
        );
    }

    #[test]
    fn a_folder_or_a_device_is_not_a_file() {
        let d = tmp();
        std::fs::create_dir(d.path().join("sub")).unwrap();
        assert!(read(d.path(), "sub", 10).is_err());
        // /dev/null cannot be linked in; open it through a folder of its own.
        let dev = Dir::open(Path::new("/dev"), false).unwrap();
        let e = dev.read_file(OsStr::new("null"), 10).unwrap_err();
        assert!(e.to_string().contains("not a regular file"), "{e}");
        // A file is not a folder.
        put(d.path(), "plain", b"x");
        assert!(Dir::open(&d.path().join("plain"), true).is_err());
    }

    #[test]
    fn oversize_hard_linked_and_writable_files_are_refused() {
        let d = tmp();
        put(d.path(), "big", &[0; 11]);
        let e = read(d.path(), "big", 10).unwrap_err();
        assert!(e.to_string().contains("too large"), "{e}");
        assert_eq!(read(d.path(), "big", 11).unwrap().len(), 11);

        put(d.path(), "one", b"x");
        std::fs::hard_link(d.path().join("one"), d.path().join("two")).unwrap();
        let e = read(d.path(), "two", 10).unwrap_err();
        assert!(e.to_string().contains("hard link"), "{e}");

        put(d.path(), "gw", b"x");
        std::fs::set_permissions(d.path().join("gw"), std::fs::Permissions::from_mode(0o664))
            .unwrap();
        let e = read(d.path(), "gw", 10).unwrap_err();
        assert!(e.to_string().contains("writable"), "{e}");
        std::fs::set_permissions(d.path().join("gw"), std::fs::Permissions::from_mode(0o646))
            .unwrap();
        assert!(read(d.path(), "gw", 10).is_err());
    }

    #[test]
    fn a_writable_folder_is_refused() {
        let d = tmp();
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = Dir::open(d.path(), true).unwrap_err();
        assert!(e.to_string().contains("writable"), "{e}");
        assert!(Dir::open(d.path(), false).is_ok());
    }

    #[test]
    fn names_with_a_path_part_are_refused() {
        let d = tmp();
        std::fs::create_dir(d.path().join("sub")).unwrap();
        put(&d.path().join("sub"), "x", b"x");
        let dir = Dir::open(d.path(), true).unwrap();
        for n in ["sub/x", "../x", "..", ".", "", "a\0b"] {
            assert!(dir.read_file(OsStr::new(n), 10).is_err(), "{n:?}");
            assert!(dir.open_dir(OsStr::new(n)).is_err(), "{n:?}");
        }
    }

    #[test]
    fn listing_names_everything_but_dots() {
        let d = tmp();
        put(d.path(), "b", b"");
        put(d.path(), "a", b"");
        std::fs::create_dir(d.path().join("c")).unwrap();
        let dir = Dir::open(d.path(), true).unwrap();
        for _ in 0..2 {
            let mut n = dir.list().unwrap();
            n.sort();
            assert_eq!(n, ["a", "b", "c"].map(OsString::from));
        }
    }
}
