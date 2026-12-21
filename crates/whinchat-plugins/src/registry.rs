//! Finds plugins in the user's plugin folder. Plugins are only read from there, never from
//! the network. Layout: `<dir>/<name>/manifest.json` and the module named in it, next to it.

use std::ffi::OsStr;
use std::fmt;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::manifest::{self, MAX_MANIFEST_BYTES, Manifest};
use crate::safefs::Dir;

/// Largest module file that is read.
pub const MAX_MODULE_BYTES: u64 = 4 * 1024 * 1024;
/// At most this many plugin folders are looked at.
const MAX_PLUGINS: usize = 64;

/// A plugin whose manifest is valid and whose module matches the manifest's SHA-256.
#[derive(Debug)]
pub struct LoadedPlugin {
    pub manifest: Manifest,
    pub module: Vec<u8>,
}

#[derive(Debug)]
pub struct ScanError {
    /// The folder name (not a path).
    pub folder: String,
    pub reason: String,
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "plugin folder {}: {}", self.folder, self.reason)
    }
}

/// Reads every plugin folder below `dir`. A folder that does not check out is reported and
/// skipped; the others load. A missing `dir` is an empty result. The folder is opened once
/// and everything below it is reached through that descriptor (see `safefs`), so a file
/// swapped for a link, FIFO or device after the listing is refused and never blocks.
pub fn scan(dir: &Path) -> (Vec<LoadedPlugin>, Vec<ScanError>) {
    let (mut ok, mut bad) = (Vec::new(), Vec::new());
    let root = match Dir::open(dir, true) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (ok, bad),
        Err(e) => {
            bad.push(ScanError {
                folder: "(the plugin folder itself)".into(),
                reason: e.to_string(),
            });
            return (ok, bad);
        }
    };
    let Ok(mut names) = root.list() else {
        return (ok, bad);
    };
    names.sort();
    for (i, name) in names.into_iter().enumerate() {
        let folder = name.to_string_lossy().into_owned();
        if i >= MAX_PLUGINS {
            bad.push(ScanError {
                folder,
                reason: "too many plugin folders".into(),
            });
            continue;
        }
        match load(&root, &name, &folder) {
            Ok(p) => ok.push(p),
            Err(reason) => bad.push(ScanError { folder, reason }),
        }
    }
    (ok, bad)
}

fn load(root: &Dir, name: &OsStr, folder_name: &str) -> Result<LoadedPlugin, String> {
    let folder = root
        .open_dir(name)
        .map_err(|e| format!("not a usable folder: {e}"))?;
    let manifest_bytes = read(&folder, "manifest.json", MAX_MANIFEST_BYTES as u64)?;
    let manifest = manifest::parse(&manifest_bytes).map_err(|e| e.to_string())?;
    if manifest.name != folder_name {
        return Err("folder name differs from the manifest name".into());
    }
    let module = read(&folder, &manifest.module, MAX_MODULE_BYTES)?;
    if Sha256::digest(&module).as_slice() != manifest.sha256 {
        return Err("module does not match the SHA-256 of the manifest".into());
    }
    Ok(LoadedPlugin { manifest, module })
}

/// Reads a regular file of the folder (checked on the open descriptor) of at most `max`.
fn read(folder: &Dir, name: &str, max: u64) -> Result<Vec<u8>, String> {
    folder
        .read_file(OsStr::new(name), max)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("{name} is missing"),
            _ => format!("{name} {e}"),
        })
}

/// SHA-256 of a module.
pub fn sha256_bytes(module: &[u8]) -> [u8; 32] {
    Sha256::digest(module).into()
}

/// Hex SHA-256 of a module, for building manifests.
pub fn sha256_hex(module: &[u8]) -> String {
    let d: [u8; 32] = Sha256::digest(module).into();
    manifest::hex(&d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_plugin(dir: &Path, name: &str, module: &[u8], sha_of: &[u8]) {
        let f = dir.join(name);
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("m.wasm"), module).unwrap();
        std::fs::write(
            f.join("manifest.json"),
            format!(r#"{{"name":"{name}","version":"1","api_version":1,"module":"m.wasm","sha256":"{}"}}"#, sha256_hex(sha_of)),
        )
        .unwrap();
    }

    #[test]
    fn scan_checks_hash_name_symlinks_and_size() {
        let d = tempfile::tempdir().unwrap();
        write_plugin(d.path(), "good", b"\0asm", b"\0asm");
        write_plugin(d.path(), "tampered", b"\0asm1", b"\0asm");
        // Folder name differs from the manifest.
        write_plugin(d.path(), "one", b"x", b"x");
        std::fs::rename(d.path().join("one"), d.path().join("two")).unwrap();
        // Module is a symlink.
        write_plugin(d.path(), "link", b"x", b"x");
        std::fs::remove_file(d.path().join("link/m.wasm")).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", d.path().join("link/m.wasm")).unwrap();
        // Oversized module.
        write_plugin(
            d.path(),
            "big",
            &vec![0; MAX_MODULE_BYTES as usize + 1],
            &vec![0; MAX_MODULE_BYTES as usize + 1],
        );
        // A stray file, not a folder.
        std::fs::write(d.path().join("stray"), b"x").unwrap();
        let (ok, bad) = scan(d.path());
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].manifest.name, "good");
        let mut names: Vec<_> = bad.iter().map(|b| b.folder.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["big", "link", "stray", "tampered", "two"]);
    }

    fn mkfifo(p: &Path) {
        assert!(
            std::process::Command::new("mkfifo")
                .arg(p)
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn special_files_in_a_plugin_folder_are_refused_without_blocking() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            d.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        write_plugin(d.path(), "good", b"\0asm", b"\0asm");
        // The module swapped for a FIFO after the manifest was written.
        write_plugin(d.path(), "fmod", b"x", b"x");
        std::fs::remove_file(d.path().join("fmod/m.wasm")).unwrap();
        mkfifo(&d.path().join("fmod/m.wasm"));
        // The manifest is a FIFO.
        write_plugin(d.path(), "fman", b"x", b"x");
        std::fs::remove_file(d.path().join("fman/manifest.json")).unwrap();
        mkfifo(&d.path().join("fman/manifest.json"));
        // The plugin folder itself is a link, a FIFO, a plain file.
        write_plugin(d.path(), "real", b"x", b"x");
        symlink("real", d.path().join("linked")).unwrap();
        mkfifo(&d.path().join("pipe"));
        std::fs::write(d.path().join("stray"), b"x").unwrap();
        let t = std::time::Instant::now();
        let (ok, bad) = scan(d.path());
        assert!(t.elapsed() < std::time::Duration::from_secs(10));
        let names: Vec<_> = ok.iter().map(|p| p.manifest.name.as_str()).collect();
        assert_eq!(names, ["good", "real"]);
        let mut bad: Vec<_> = bad.iter().map(|b| b.folder.as_str()).collect();
        bad.sort_unstable();
        assert_eq!(bad, ["fman", "fmod", "linked", "pipe", "stray"]);
    }

    #[test]
    fn a_plugin_folder_that_others_can_write_is_refused() {
        let d = tempfile::tempdir().unwrap();
        write_plugin(d.path(), "good", b"x", b"x");
        for (mode, usable) in [(0o700, true), (0o777, false)] {
            std::fs::set_permissions(d.path(), std::os::unix::fs::PermissionsExt::from_mode(mode))
                .unwrap();
            let (ok, bad) = scan(d.path());
            assert_eq!(ok.len(), usize::from(usable), "{mode:o}");
            assert_eq!(bad.len(), usize::from(!usable), "{mode:o}");
        }
    }

    #[test]
    fn a_missing_folder_is_empty() {
        let (ok, bad) = scan(Path::new("/nonexistent/whinchat-plugins"));
        assert!(ok.is_empty() && bad.is_empty());
    }
}
