//! Finds plugins in the user's plugin folder. Plugins are only read from there, never from
//! the network. Layout: `<dir>/<name>/manifest.json` and the module named in it, next to it.

use std::fmt;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::manifest::{self, MAX_MANIFEST_BYTES, Manifest};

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
/// skipped; the others load. A missing `dir` is an empty result.
pub fn scan(dir: &Path) -> (Vec<LoadedPlugin>, Vec<ScanError>) {
    let (mut ok, mut bad) = (Vec::new(), Vec::new());
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (ok, bad);
    };
    let mut names: Vec<_> = rd.filter_map(Result::ok).map(|e| e.file_name()).collect();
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
        match load(&dir.join(&name), &folder) {
            Ok(p) => ok.push(p),
            Err(reason) => bad.push(ScanError { folder, reason }),
        }
    }
    (ok, bad)
}

fn load(folder: &Path, folder_name: &str) -> Result<LoadedPlugin, String> {
    let md = std::fs::symlink_metadata(folder).map_err(|e| e.to_string())?;
    if !md.is_dir() {
        return Err("not a folder".into());
    }
    let manifest_bytes = read_regular(&folder.join("manifest.json"), MAX_MANIFEST_BYTES as u64)?;
    let manifest = manifest::parse(&manifest_bytes).map_err(|e| e.to_string())?;
    if manifest.name != folder_name {
        return Err("folder name differs from the manifest name".into());
    }
    let module = read_regular(&folder.join(&manifest.module), MAX_MODULE_BYTES)?;
    if Sha256::digest(&module).as_slice() != manifest.sha256 {
        return Err("module does not match the SHA-256 of the manifest".into());
    }
    Ok(LoadedPlugin { manifest, module })
}

/// Reads a regular file (no symlink, no device, no pipe) of at most `max` bytes.
fn read_regular(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let md =
        std::fs::symlink_metadata(path).map_err(|_| format!("{} is missing", file_name(path)))?;
    if !md.file_type().is_file() {
        return Err(format!("{} is not a regular file", file_name(path)));
    }
    if md.len() > max {
        return Err(format!("{} is too large", file_name(path)));
    }
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(max + 1).read_to_end(&mut buf))
        .map_err(|e| e.to_string())?;
    if buf.len() as u64 > max {
        return Err(format!("{} is too large", file_name(path)));
    }
    Ok(buf)
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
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

    #[test]
    fn a_missing_folder_is_empty() {
        let (ok, bad) = scan(Path::new("/nonexistent/whinchat-plugins"));
        assert!(ok.is_empty() && bad.is_empty());
    }
}
