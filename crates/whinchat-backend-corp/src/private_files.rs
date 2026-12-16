// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The app's own short-lived files (the `KWin` script, developer dumps): in its
//! runtime folder ([`crate::private_fs::runtime_dir`], `$XDG_RUNTIME_DIR/whinchat`),
//! a folder only the user can enter (0700), each file created new (0600),
//! never in the shared `/tmp` where another user could plant a file or a
//! link first.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

/// The app's runtime folder, created owner-only; an error when there is none
/// or the folder there isn't the user's own.
pub fn runtime_dir() -> io::Result<PathBuf> {
    let dir = crate::private_fs::runtime_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no runtime folder"))?;
    // (Its parent is $XDG_RUNTIME_DIR, or the app's state folder without one.)
    if let Some(parent) = dir.parent().filter(|p| !p.exists()) {
        crate::private_fs::create_private_dir(parent)?;
    }
    private_dir(&dir)
}

/// `dir`: created with mode 0700, or, when it is there already, used only
/// if it is a real folder (not a link) of this user's with no access for
/// anyone else.
pub fn private_dir(dir: &Path) -> io::Result<PathBuf> {
    let dir = dir.to_path_buf();
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    b.mode(0o700);
    match b.create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let m = fs::symlink_metadata(&dir)?;
    if !m.is_dir() {
        return Err(io::Error::other(format!(
            "{} is not a folder",
            dir.display()
        )));
    }
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions and can't fail.
        let me = unsafe { libc::geteuid() };
        if m.uid() != me || m.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other(format!(
                "{} isn't this user's private folder",
                dir.display()
            )));
        }
    }
    Ok(dir)
}

/// Whether `dir` is a real folder (not a link) of this user's that no one
/// else can enter (no group or other bits, the 0700 the XDG base directory
/// spec requires of `$XDG_RUNTIME_DIR`): a place where nobody else can
/// put, replace or reach a socket or file.
#[cfg(unix)]
pub fn users_own_dir(dir: &Path) -> bool {
    let Ok(m) = fs::symlink_metadata(dir) else {
        return false;
    };
    // SAFETY: geteuid has no preconditions and can't fail.
    let me = unsafe { libc::geteuid() };
    m.is_dir() && m.uid() == me && m.permissions().mode().trailing_zeros() >= 6
}

/// A new file `name` in `dir` (one of ours from an earlier run is replaced),
/// created with `create_new` and mode 0600, so it is never one that was
/// there before.
pub fn create_new_in(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a file name",
        ));
    }
    let path = dir.join(name);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    o.mode(0o600);
    let f = o.open(&path)?;
    Ok((path, f))
}

/// [`create_new_in`] the runtime folder, holding `bytes`.
pub fn write_new(name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let (path, mut f) = create_new_in(&runtime_dir()?, name)?;
    f.write_all(bytes)?;
    Ok(path)
}

/// Developer dumps (protocol research: the recorder bot's answers, a call
/// test's received audio), only in builds with the `dev-hooks` feature and
/// only with `WHINCHAT_CALL_DUMPS` set ([`crate::dev_env`]); off otherwise.
pub fn dumps_on() -> bool {
    crate::dev_env("WHINCHAT_CALL_DUMPS").is_some()
}

/// A developer dump `name` in the runtime folder (see [`dumps_on`]): where
/// it went, or None when dumps are off or it couldn't be written.
pub fn dev_dump(name: &str, bytes: &[u8]) -> Option<PathBuf> {
    if !dumps_on() {
        return None;
    }
    write_new(name, bytes).ok()
}

/// Append to the developer dump `name` (see [`dumps_on`]), started by an
/// earlier [`dev_dump`] or created here; never through a link.
pub fn dev_dump_append(name: &str, bytes: &[u8]) {
    if !dumps_on() {
        return;
    }
    let Ok(dir) = runtime_dir() else { return };
    let mut o = OpenOptions::new();
    o.append(true).create(true);
    #[cfg(unix)]
    o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    if let Ok(mut f) = o.open(dir.join(name)) {
        let _ = f.write_all(bytes);
    }
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("ost-private-files-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn creates_an_owner_only_folder() {
        let base = scratch("create");
        let dir = private_dir(&base.join("ost")).unwrap();
        assert_eq!(dir, base.join("ost"));
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // Again: the same folder.
        assert_eq!(private_dir(&base.join("ost")).unwrap(), dir);
        fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_shared_folder_or_a_link() {
        let base = scratch("refuse");
        fs::create_dir(base.join("ost")).unwrap();
        fs::set_permissions(base.join("ost"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_dir(&base.join("ost")).is_err());
        fs::remove_dir(base.join("ost")).unwrap();
        fs::create_dir(base.join("elsewhere")).unwrap();
        fs::set_permissions(base.join("elsewhere"), fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(base.join("elsewhere"), base.join("ost")).unwrap();
        assert!(private_dir(&base.join("ost")).is_err());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn files_are_new_and_owner_only() {
        let base = scratch("files");
        let dir = private_dir(&base.join("ost")).unwrap();
        let (p, mut f) = create_new_in(&dir, "x.js").unwrap();
        f.write_all(b"one").unwrap();
        drop(f);
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A link left where the file goes is replaced, not followed.
        #[cfg(unix)]
        {
            fs::remove_file(&p).unwrap();
            fs::write(base.join("target"), b"keep").unwrap();
            std::os::unix::fs::symlink(base.join("target"), &p).unwrap();
            let (_, mut f) = create_new_in(&dir, "x.js").unwrap();
            f.write_all(b"two").unwrap();
            assert_eq!(fs::read(base.join("target")).unwrap(), b"keep");
            assert_eq!(fs::read(&p).unwrap(), b"two");
            assert!(!fs::symlink_metadata(&p).unwrap().file_type().is_symlink());
        }
        assert!(create_new_in(&dir, "../escape").is_err());
        assert!(create_new_in(&dir, "").is_err());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn dumps_are_off_without_the_developer_switch() {
        // Release builds (no dev-hooks) never dump; dev builds only with
        // WHINCHAT_CALL_DUMPS, which tests don't set.
        if std::env::var_os("WHINCHAT_CALL_DUMPS").is_none() {
            assert!(!dumps_on());
            assert!(dev_dump("never.json", b"{}").is_none());
        }
    }
}

#[cfg(test)]
#[path = "private_files_runtime_tests.rs"]
mod runtime_tests;
