//! The model manager: installs a model from a registry entry, verifies it, lists, measures and
//! deletes installed models. Folder `<root>/<id>/` (mode 0700, files 0600).
//!
//! Install: every file goes to a staging folder `<root>/.tmp-*` and is hashed while it
//! arrives; size and SHA-256 must be exactly those of the registry entry **before** anything
//! becomes visible. Then the engine configuration is generated from the entry, and the staging
//! folder is renamed to `<root>/<id>` in one step (atomic on one file system). A failed or
//! cancelled install leaves nothing but a staging folder that is removed (also when the future
//! is dropped). Not resumable on purpose: simple wins.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::fetch::{Fetch, FetchError};
use crate::registry::{Model, Registry, engine_config, plain_name};

/// The file with the generated engine configuration inside a model's folder.
pub const CONFIG_FILE: &str = "config.yml";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallError {
    /// Already installed (delete it first).
    Exists,
    /// Not a plain id.
    BadId,
    /// A file did not have the checksum of the registry entry; nothing was installed.
    Checksum,
    /// A file had not the size of the registry entry (shorter or longer).
    Size,
    Fetch(FetchError),
    /// The disk refused (full, no permission).
    Io,
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exists => f.write_str("already installed"),
            Self::BadId => f.write_str("bad model id"),
            Self::Checksum => {
                f.write_str("a file does not match its checksum; nothing was installed")
            }
            Self::Size => {
                f.write_str("a file does not have the expected size; nothing was installed")
            }
            Self::Fetch(e) => write!(f, "download failed ({e:?})"),
            Self::Io => f.write_str("the disk refused"),
        }
    }
}

impl std::error::Error for InstallError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub id: String,
    pub bytes: u64,
}

/// Progress of an install: the file that is under way and the bytes of the model so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}

pub struct ModelStore {
    root: PathBuf,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Removes a staging folder unless it was committed (also when the install future is dropped).
struct Staging {
    path: PathBuf,
    committed: bool,
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

fn private_file(path: &Path) -> io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc_nofollow());
    }
    o.open(path)
}

#[cfg(unix)]
const fn libc_nofollow() -> i32 {
    libc::O_NOFOLLOW
}

fn sync_dir(path: &Path) {
    if let Ok(d) = fs::File::open(path) {
        let _ = d.sync_all();
    }
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

impl ModelStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder of a model (it may not exist).
    pub fn dir_of(&self, id: &str) -> Option<PathBuf> {
        plain_name(id, 64).then(|| self.root.join(id))
    }

    fn ensure_root(&self) -> io::Result<()> {
        if let Some(parent) = self.root.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match private_dir(&self.root) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Removes the staging folders of installs that were interrupted (call at start, when no
    /// install runs).
    pub fn sweep(&self) {
        let Ok(rd) = fs::read_dir(&self.root) else {
            return;
        };
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(".tmp-") {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }

    /// The installed models of `registry` (a folder that is not in the registry is not listed,
    /// and is not touched either) with the bytes they use.
    pub fn installed(&self, registry: &Registry) -> Vec<Installed> {
        registry
            .models
            .iter()
            .filter_map(|m| {
                let dir = self.dir_of(&m.id)?;
                let meta = fs::symlink_metadata(&dir).ok()?;
                meta.is_dir().then(|| Installed {
                    id: m.id.clone(),
                    bytes: dir_bytes(&dir),
                })
            })
            .collect()
    }

    /// Disk used by all models (every folder below the root, also ones the registry does not
    /// list any more).
    pub fn usage(&self) -> u64 {
        dir_bytes(&self.root)
    }

    /// Downloads, verifies and installs `model`. `progress` is called after each chunk.
    ///
    /// # Errors
    /// [`InstallError`]; on any error nothing of the model is visible.
    pub async fn install(
        &self,
        model: &Model,
        fetcher: &dyn Fetch,
        progress: &(dyn Fn(Progress) + Send + Sync),
    ) -> Result<(), InstallError> {
        let final_dir = self.dir_of(&model.id).ok_or(InstallError::BadId)?;
        self.ensure_root().map_err(|_| InstallError::Io)?;
        if fs::symlink_metadata(&final_dir).is_ok() {
            return Err(InstallError::Exists);
        }
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let stage = self
            .root
            .join(format!(".tmp-{}-{}-{n}", model.id, std::process::id()));
        private_dir(&stage).map_err(|_| InstallError::Io)?;
        let mut guard = Staging {
            path: stage.clone(),
            committed: false,
        };
        let total = model.total_size();
        let mut done = 0u64;
        for file in &model.files {
            let mut out = private_file(&stage.join(&file.name)).map_err(|_| InstallError::Io)?;
            let mut hasher = Sha256::new();
            let mut got = 0u64;
            let base = done;
            let mut sink = |chunk: &[u8]| -> io::Result<()> {
                hasher.update(chunk);
                got += chunk.len() as u64;
                progress(Progress {
                    done: base + got,
                    total,
                });
                out.write_all(chunk)
            };
            // The declared size is the cap: a longer body ends the transfer.
            fetcher
                .fetch(&model.file_url(file), file.size, &mut sink)
                .await
                .map_err(InstallError::Fetch)?;
            if got != file.size {
                return Err(InstallError::Size);
            }
            if hex(&hasher.finalize()) != file.sha256 {
                return Err(InstallError::Checksum);
            }
            out.sync_all().map_err(|_| InstallError::Io)?;
            done += file.size;
        }
        let mut config = private_file(&stage.join(CONFIG_FILE)).map_err(|_| InstallError::Io)?;
        config
            .write_all(engine_config(model).as_bytes())
            .and_then(|()| config.sync_all())
            .map_err(|_| InstallError::Io)?;
        sync_dir(&stage);
        fs::rename(&stage, &final_dir).map_err(|_| InstallError::Io)?;
        guard.committed = true;
        sync_dir(&self.root);
        Ok(())
    }

    /// Checks an installed model against its registry entry: the files are exactly the
    /// entry's (plus the generated configuration, which must be what the entry produces), regular
    /// files (no link), and have the size and SHA-256 of the entry. Do this before the engine
    /// is given the folder.
    ///
    /// # Errors
    /// `false` for anything else.
    pub fn verify(&self, model: &Model) -> bool {
        let Some(dir) = self.dir_of(&model.id) else {
            return false;
        };
        let Ok(rd) = fs::read_dir(&dir) else {
            return false;
        };
        if rd.count() != model.files.len() + 1 {
            return false;
        }
        let config_ok = read_regular(&dir.join(CONFIG_FILE), 64 * 1024)
            .is_some_and(|b| b == engine_config(model).as_bytes());
        config_ok
            && model.files.iter().all(|f| {
                hash_regular(&dir.join(&f.name)).is_some_and(|(h, n)| n == f.size && h == f.sha256)
            })
    }

    /// Deletes the model's folder. Not installed is fine.
    pub fn delete(&self, id: &str) -> io::Result<()> {
        let Some(dir) = self.dir_of(id) else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        match fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() => fs::remove_dir_all(&dir),
            // A link or a file where a folder belongs: remove the name, never what it points to.
            Ok(_) => fs::remove_file(&dir),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// Bytes of the regular files below `dir` (links are not followed or counted).
fn dir_bytes(dir: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_bytes(&e.path()),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

fn open_nofollow(path: &Path) -> Option<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc_nofollow());
    }
    let f = o.open(path).ok()?;
    f.metadata().ok()?.is_file().then_some(f)
}

fn read_regular(path: &Path, max: u64) -> Option<Vec<u8>> {
    let f = open_nofollow(path)?;
    let mut v = Vec::new();
    f.take(max + 1).read_to_end(&mut v).ok()?;
    (v.len() as u64 <= max).then_some(v)
}

fn hash_regular(path: &Path) -> Option<(String, u64)> {
    let mut f = open_nofollow(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf).ok()?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
    Some((hex(&h.finalize()), n))
}
