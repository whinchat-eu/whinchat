//! The user's decisions: which permission of which plugin is granted. Default: none.
//!
//! A grant is tied to the module's SHA-256 and to the manifest's host list. A plugin whose
//! module or hosts changed (an update, or a swapped or edited file) starts again with
//! nothing granted. A grant can only name a permission
//! the manifest declares. The decision is stored in a file (0600, replaced atomically).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::manifest::{Manifest, Permission, hex};

const MAX_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Corrupt,
    /// The manifest does not declare this permission.
    NotDeclared,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "permission file: {e}"),
            Error::Corrupt => write!(f, "permission file is damaged; nothing is granted"),
            Error::NotDeclared => write!(f, "the plugin does not declare this permission"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    plugins: BTreeMap<String, Entry>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    /// Hex SHA-256 of the module the grants were given for.
    sha256: String,
    /// The hosts the user saw when granting; a manifest with other hosts starts again.
    /// A file from before this field existed reads as "no hosts" (fail closed).
    #[serde(default)]
    hosts: Vec<String>,
    granted: BTreeSet<String>,
}

#[derive(Default)]
pub struct PermissionStore {
    path: Option<PathBuf>,
    file: File,
}

impl PermissionStore {
    /// A store that is never written (tests, previews).
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Nothing granted, saved to `path` on the next change (used after a damaged file).
    pub fn empty_at(path: &Path) -> Self {
        Self {
            path: Some(path.to_path_buf()),
            file: File::default(),
        }
    }

    /// Opens the store. A missing file is an empty store. A damaged file is an error: the
    /// caller then runs with nothing granted (and must not save over it without asking).
    pub fn open(path: &Path) -> Result<Self, Error> {
        let file = match std::fs::File::open(path) {
            Ok(f) => {
                use std::io::Read;
                let mut buf = Vec::new();
                f.take(MAX_FILE_BYTES + 1)
                    .read_to_end(&mut buf)
                    .map_err(Error::Io)?;
                if buf.len() as u64 > MAX_FILE_BYTES {
                    return Err(Error::Corrupt);
                }
                parse(&buf)?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => File::default(),
            Err(e) => return Err(Error::Io(e)),
        };
        Ok(Self {
            path: Some(path.to_path_buf()),
            file,
        })
    }

    /// The permissions of `manifest` that are granted now.
    pub fn granted(&self, manifest: &Manifest) -> BTreeSet<Permission> {
        let Some(e) = self.file.plugins.get(&manifest.name) else {
            return BTreeSet::new();
        };
        if e.sha256 != hex(&manifest.sha256) || e.hosts != manifest.hosts {
            return BTreeSet::new();
        }
        e.granted
            .iter()
            .filter_map(|s| Permission::parse(s))
            .filter(|p| manifest.permissions.contains(p))
            .collect()
    }

    pub fn grant(&mut self, manifest: &Manifest, permission: Permission) -> Result<(), Error> {
        if !manifest.permissions.contains(&permission) {
            return Err(Error::NotDeclared);
        }
        let digest = hex(&manifest.sha256);
        let e = self.file.plugins.entry(manifest.name.clone()).or_default();
        if e.sha256 != digest || e.hosts != manifest.hosts {
            e.sha256 = digest;
            e.hosts.clone_from(&manifest.hosts);
            e.granted.clear();
        }
        e.granted.insert(permission.as_str().to_string());
        self.save()
    }

    pub fn revoke(&mut self, name: &str, permission: Permission) -> Result<(), Error> {
        if let Some(e) = self.file.plugins.get_mut(name) {
            e.granted.remove(permission.as_str());
        }
        self.save()
    }

    pub fn revoke_all(&mut self, name: &str) -> Result<(), Error> {
        self.file.plugins.remove(name);
        self.save()
    }

    fn save(&self) -> Result<(), Error> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let json = serde_json::to_vec_pretty(&self.file).map_err(|_| Error::Corrupt)?;
        write_private(path, &json).map_err(Error::Io)
    }
}

fn parse(bytes: &[u8]) -> Result<File, Error> {
    serde_json::from_slice(bytes).map_err(|_| Error::Corrupt)
}

#[cfg(fuzzing)]
pub fn fuzz_parse(bytes: &[u8]) -> bool {
    parse(bytes).is_ok()
}

/// Temp file with mode 0600 in the same folder, then rename.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(sha: u8, perms: &[Permission]) -> Manifest {
        Manifest {
            name: "p".into(),
            version: "1".into(),
            description: String::new(),
            module: "p.wasm".into(),
            sha256: [sha; 32],
            permissions: perms.iter().copied().collect(),
            hosts: vec!["a.example.invalid".into()],
        }
    }

    #[test]
    fn default_deny_grant_revoke_and_hash_binding() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("perm.json");
        let m = manifest(1, &[Permission::Log, Permission::HttpGet]);
        let mut s = PermissionStore::open(&path).unwrap();
        assert!(s.granted(&m).is_empty());
        s.grant(&m, Permission::HttpGet).unwrap();
        assert_eq!(s.granted(&m), BTreeSet::from([Permission::HttpGet]));
        // Persisted, 0600.
        let s2 = PermissionStore::open(&path).unwrap();
        assert_eq!(s2.granted(&m), BTreeSet::from([Permission::HttpGet]));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A changed module loses its grants.
        assert!(s2.granted(&manifest(2, &[Permission::HttpGet])).is_empty());
        // A permission the manifest does not declare cannot be granted.
        let mut s3 = PermissionStore::open(&path).unwrap();
        assert!(matches!(
            s3.grant(&manifest(1, &[Permission::Log]), Permission::HttpGet),
            Err(Error::NotDeclared)
        ));
        s3.revoke("p", Permission::HttpGet).unwrap();
        assert!(PermissionStore::open(&path).unwrap().granted(&m).is_empty());
        s3.grant(&m, Permission::Log).unwrap();
        s3.revoke_all("p").unwrap();
        assert!(PermissionStore::open(&path).unwrap().granted(&m).is_empty());
    }

    #[test]
    fn a_grant_is_lost_when_the_manifest_hosts_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("perm.json");
        let m = manifest(1, &[Permission::HttpGet]);
        let mut s = PermissionStore::open(&path).unwrap();
        s.grant(&m, Permission::HttpGet).unwrap();
        let mut other = m.clone();
        other.hosts.push("evil.example.invalid".into());
        assert!(s.granted(&other).is_empty());
        assert!(
            PermissionStore::open(&path)
                .unwrap()
                .granted(&other)
                .is_empty()
        );
        // A file written before hosts were recorded grants nothing to a plugin with hosts.
        let sha = hex(&m.sha256);
        std::fs::write(
            &path,
            format!(r#"{{"plugins":{{"p":{{"sha256":"{sha}","granted":["net.http_get"]}}}}}}"#),
        )
        .unwrap();
        assert!(PermissionStore::open(&path).unwrap().granted(&m).is_empty());
        // Granting again for the new hosts replaces the old decision.
        let mut s = PermissionStore::open(&path).unwrap();
        s.grant(&other, Permission::HttpGet).unwrap();
        assert_eq!(s.granted(&other), BTreeSet::from([Permission::HttpGet]));
        assert!(s.granted(&m).is_empty());
    }

    #[test]
    fn a_grant_in_the_file_for_an_undeclared_permission_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("perm.json");
        let m = manifest(1, &[Permission::Log]);
        let sha = hex(&m.sha256);
        std::fs::write(&path, format!(r#"{{"plugins":{{"p":{{"sha256":"{sha}","hosts":["a.example.invalid"],"granted":["net.http_get","log","bogus"]}}}}}}"#)).unwrap();
        assert_eq!(
            PermissionStore::open(&path).unwrap().granted(&m),
            BTreeSet::from([Permission::Log])
        );
    }

    #[test]
    fn a_damaged_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("perm.json");
        std::fs::write(&path, b"{not json").unwrap();
        assert!(matches!(PermissionStore::open(&path), Err(Error::Corrupt)));
        std::fs::write(&path, vec![b' '; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert!(matches!(PermissionStore::open(&path), Err(Error::Corrupt)));
    }
}
