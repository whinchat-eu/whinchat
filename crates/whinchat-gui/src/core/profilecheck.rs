//! Checks before a profile is opened (`docs/data-layout.md`, "When the profile does not open").
//!
//! - **One program per profile.** A second start on the same folders would write the same files
//!   and run the backends twice; it ends with a message instead ([`lock_instance`]).
//! - **Files of a newer version.** This version reads such a file only as far as it understands
//!   it and would write it back without the rest; it ends with a message instead and changes
//!   nothing ([`newer_file`]).
//! - **Files that do not read.** The account store or the settings file that is there but cannot
//!   be read (broken, cut, not ours, no permission) is moved aside, so the defaults that are used
//!   instead never overwrite it ([`set_aside_unreadable`]).

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::LocalPaths;

/// Held for the life of the program: the lock of the profile's folder.
#[derive(Debug)]
pub struct InstanceLock {
    _file: std::fs::File,
}

/// The lock file beside the settings file.
pub const LOCK_FILE: &str = ".instance.lock";

/// Takes the lock of the folder of the settings file. `Err` with the text for the person when
/// another program holds it; `Ok(None)` when there is no settings file (the demo) or the lock
/// cannot be taken for another reason (a folder that cannot be written: the program runs as
/// before and says so where a write fails).
pub fn lock_instance(paths: &LocalPaths) -> Result<Option<InstanceLock>, String> {
    let Some(dir) = paths.settings.as_deref().and_then(Path::parent) else {
        return Ok(None);
    };
    if super::fsutil::create_private_dir(dir).is_err() {
        return Ok(None);
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))
    else {
        return Ok(None);
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(InstanceLock { _file: file })),
        Err(std::fs::TryLockError::WouldBlock) => Err(
            "Whinchat already runs with this profile; this second start ends without changing \
             anything. Switch to the window that is open (or end that program first)."
                .into(),
        ),
        Err(std::fs::TryLockError::Error(_)) => Ok(None),
    }
}

/// The versioned parts of the settings file: key and the newest version this program writes.
const SETTINGS_PARTS: [(&str, u64); 5] = [
    ("notifications", super::notify::VERSION),
    ("alarm", super::alarm::VERSION),
    ("focus", super::focus::VERSION),
    ("comfort", super::comfort::VERSION),
    ("calls", super::callprefs::VERSION),
];

fn version_of(v: &Value) -> u64 {
    v.get("version").and_then(Value::as_u64).unwrap_or(0)
}

fn json_of(path: &Path) -> Option<Value> {
    super::fsutil::read_bounded(path, super::settings::MAX_FILE.max(super::store::MAX_FILE))
        .and_then(|t| serde_json::from_str(&t).ok())
}

/// The file name of the first file of the profile that a newer version wrote, if any.
pub fn newer_file(paths: &LocalPaths) -> Option<String> {
    let name = |p: &Path| {
        p.file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    };
    if let Some(p) = paths.store.as_deref()
        && json_of(p).is_some_and(|v| version_of(&v) > super::store::VERSION)
    {
        return Some(name(p));
    }
    if let Some(p) = paths.settings.as_deref()
        && let Some(v) = json_of(p)
        && SETTINGS_PARTS
            .iter()
            .any(|(key, newest)| v.get(key).is_some_and(|part| version_of(part) > *newest))
    {
        return Some(name(p));
    }
    if let Some(p) = paths.rules_file()
        && json_of(&p).is_some_and(|v| version_of(&v) > super::rules::VERSION)
    {
        return Some(name(&p));
    }
    let data = paths.drafts.as_deref().and_then(Path::parent)?;
    sealed_files()
        .into_iter()
        .find(|(file, magic)| newer_magic(&data.join(file), magic))
        .map(|(file, _)| file.to_string())
}

/// The sealed files beside the drafts and the magic number this version writes. A later
/// format raises the digits at the end (`WCDRAFT1`, `WCDRAFT2`, ...).
fn sealed_files() -> [(&'static str, &'static [u8; 8]); 6] {
    [
        ("drafts.bin", super::vault::MAGIC),
        ("pgp-keys.bin", super::pgp::store::MAGIC),
        ("mls-state.bin", super::mls::store::MAGIC),
        ("quick.bin", super::quick::store::MAGIC),
        ("contacts.bin", super::contacts::sealed::MAGIC),
        (super::schedvault::INDEX_NAME, super::schedvault::MAGIC),
    ]
}

/// The file starts like `ours` but with a higher number at the end.
fn newer_magic(path: &Path, ours: &[u8; 8]) -> bool {
    use std::io::Read as _;
    let mut head = [0u8; 8];
    let read = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head));
    let digits = |m: &[u8]| m.iter().rev().take_while(|b| b.is_ascii_digit()).count();
    let n = digits(ours);
    read.is_ok()
        && head[..8 - n] == ours[..8 - n]
        && digits(&head) >= n
        && head[8 - n..] > ours[8 - n..]
}

/// The text for the person when [`newer_file`] found one.
pub fn newer_text(file: &str) -> String {
    format!(
        "This profile was saved by a newer version of Whinchat ({file}). This version does not \
         open it, so nothing in it is changed. Start the newer version again; see \
         docs/data-layout.md for the way back."
    )
}

/// Moves `path` aside as `<name>.unreadable` (`.unreadable-2`, ... when that exists) when it is
/// there but does not read as a JSON object of at most `max` bytes (the bound its reader has).
/// Returns whether it did.
pub fn set_aside_unreadable(path: &Path, max: u64) -> bool {
    // Only a file: anything else in its place (a folder) is not data, and a write there fails.
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let ok = super::fsutil::read_bounded(path, max)
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v.is_object());
    !ok && move_aside(path)
}

/// Renames `path` to the first free name of `<name>.unreadable`, `<name>.unreadable-2`, ...:
/// an earlier copy is never replaced. Returns whether it did.
pub fn move_aside(path: &Path) -> bool {
    move_aside_as(path, "unreadable")
}

/// [`move_aside`] with another tag: `<name>.<tag>`, `<name>.<tag>-2`, ...
pub fn move_aside_as(path: &Path, tag: &str) -> bool {
    let aside = (1..)
        .map(|n| {
            let mut s = path.as_os_str().to_owned();
            s.push(if n == 1 {
                format!(".{tag}")
            } else {
                format!(".{tag}-{n}")
            });
            PathBuf::from(s)
        })
        .find(|p| std::fs::symlink_metadata(p).is_err());
    aside.is_some_and(|a| std::fs::rename(path, a).is_ok())
}

/// The copies [`set_aside_unreadable`] made of `path` (for "Delete all local data").
pub fn asides_of(path: &Path) -> Vec<PathBuf> {
    asides_tagged(path, "unreadable")
}

/// The copies [`move_aside_as`] made of `path` with `tag`.
pub fn asides_tagged(path: &Path, tag: &str) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Vec::new();
    };
    let mut prefix = name.to_os_string();
    prefix.push(format!(".{tag}"));
    let prefix = prefix.to_string_lossy().into_owned();
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| e.path())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::temp_dir;

    fn paths(dir: &Path) -> LocalPaths {
        LocalPaths::beside(dir.join("gui.json"), Vec::new())
    }

    #[test]
    fn a_second_program_on_the_same_profile_is_refused_and_the_lock_goes_with_the_first() {
        let dir = temp_dir("instance-lock");
        let first = lock_instance(&paths(&dir)).unwrap();
        assert!(first.is_some());
        let e = lock_instance(&paths(&dir)).unwrap_err();
        assert!(e.contains("already runs"), "{e}");
        // Another profile is free.
        let other = temp_dir("instance-lock-other");
        assert!(lock_instance(&paths(&other)).unwrap().is_some());
        drop(first);
        // The lock goes with the last copy of its descriptor: a child that another test of this
        // binary forks just then holds one until it execs, so the second lock may need a moment.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let again = loop {
            match lock_instance(&paths(&dir)) {
                Err(_) if std::time::Instant::now() < end => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                other => break other,
            }
        };
        assert!(again.unwrap().is_some());
        // No settings file (the demo): nothing to lock.
        assert!(lock_instance(&LocalPaths::default()).unwrap().is_none());
    }

    #[test]
    fn files_of_a_newer_version_are_found_and_older_or_broken_ones_are_not() {
        let dir = temp_dir("newer-files");
        let p = paths(&dir);
        assert_eq!(newer_file(&p), None);
        std::fs::write(
            dir.join("gui-accounts.json"),
            r#"{"version":3,"accounts":[]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("gui.json"), r#"{"comfort":{"version":1}}"#).unwrap();
        assert_eq!(newer_file(&p), None);
        std::fs::write(dir.join("gui.json"), "not json").unwrap();
        assert_eq!(newer_file(&p), None);
        std::fs::write(dir.join("gui.json"), r#"{"focus":{"version":2}}"#).unwrap();
        assert_eq!(newer_file(&p).as_deref(), Some("gui.json"));
        std::fs::write(dir.join("gui.json"), "{}").unwrap();
        std::fs::write(
            dir.join("gui-accounts.json"),
            r#"{"version":4,"accounts":[]}"#,
        )
        .unwrap();
        assert_eq!(newer_file(&p).as_deref(), Some("gui-accounts.json"));
        assert!(newer_text("gui-accounts.json").contains("newer version"));
        std::fs::write(dir.join("gui-accounts.json"), "{}").unwrap();
        // The rules file: a newer version is not moved aside as "rejected" by this one.
        std::fs::write(dir.join("rules.json"), r#"{"version":1,"rules":[]}"#).unwrap();
        assert_eq!(newer_file(&p), None);
        std::fs::write(dir.join("rules.json"), r#"{"version":2,"rules":[]}"#).unwrap();
        assert_eq!(newer_file(&p).as_deref(), Some("rules.json"));
        std::fs::remove_file(dir.join("rules.json")).unwrap();
        // The sealed files beside the drafts: only a higher number of the same kind counts.
        let p = LocalPaths {
            drafts: Some(dir.join("drafts.bin")),
            ..p
        };
        for (file, head, newer) in [
            ("drafts.bin", &b"WCDRAFT2rest"[..], false),
            ("drafts.bin", b"WCDRAFT1rest", false),
            ("drafts.bin", b"garbage-bytes", false),
            ("drafts.bin", b"WCDR", false),
            ("pgp-keys.bin", b"WCPGP001rest", false),
            ("pgp-keys.bin", b"WCPGP002rest", true),
            ("drafts.bin", b"WCDRAFT3rest", true),
            ("scheduled.bin", b"WCSCHED2", true),
            ("mls-state.bin", b"WCMLS010", true),
        ] {
            for f in sealed_files().map(|(f, _)| f) {
                let _ = std::fs::remove_file(dir.join(f));
            }
            std::fs::write(dir.join(file), head).unwrap();
            assert_eq!(
                newer_file(&p).is_some(),
                newer,
                "{file} {}",
                String::from_utf8_lossy(head)
            );
        }
    }

    #[test]
    fn a_file_that_does_not_read_is_moved_aside_and_never_twice_onto_the_same_name() {
        let dir = temp_dir("aside");
        let f = dir.join("gui-accounts.json");
        assert!(
            !set_aside_unreadable(&f, 1024),
            "a missing file stays missing"
        );
        std::fs::create_dir(&f).unwrap();
        assert!(
            !set_aside_unreadable(&f, 1024),
            "a folder in its place stays"
        );
        std::fs::remove_dir(&f).unwrap();
        std::fs::write(&f, r#"{"version":3}"#).unwrap();
        assert!(!set_aside_unreadable(&f, 1024), "a good file stays");
        for (n, bad) in [&b"{\"version\":3,\"acc"[..], b"\xff\xfe", b"[1,2]"]
            .into_iter()
            .enumerate()
        {
            std::fs::write(&f, bad).unwrap();
            assert!(set_aside_unreadable(&f, 1024));
            assert!(!f.exists());
            let aside = if n == 0 {
                dir.join("gui-accounts.json.unreadable")
            } else {
                dir.join(format!("gui-accounts.json.unreadable-{}", n + 1))
            };
            assert_eq!(std::fs::read(&aside).unwrap(), bad);
        }
        assert_eq!(asides_of(&f).len(), 3);
        // Too big for its reader.
        std::fs::write(&f, format!(r#"{{"pad":"{}"}}"#, "x".repeat(2000))).unwrap();
        assert!(set_aside_unreadable(&f, 1024));
        // No permission to read it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::write(&f, "{}").unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::File::open(&f).is_err() {
                assert!(set_aside_unreadable(&f, 1024));
                assert!(!f.exists());
            }
        }
    }
}
