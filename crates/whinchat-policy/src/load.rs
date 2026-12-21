//! Finds the policy files, checks that they can be trusted and reads them.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::parse::{MAX_FILE_BYTES, parse};
use crate::view::{FileState, Policy, PolicyView};

/// The most files read from one folder; the rest is ignored.
const MAX_FILES: usize = 64;

/// Who may own a policy file and its folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trust {
    /// User ids that count as the administrator.
    pub owners: Vec<u32>,
}

impl Trust {
    /// Root only.
    #[must_use]
    pub fn root() -> Self {
        Self { owners: vec![0] }
    }

    /// Root, and the id files of root show up with inside a Flatpak sandbox
    /// (the user namespace has no root, so the host's root is "nobody").
    #[must_use]
    pub fn sandboxed() -> Self {
        let overflow = std::fs::read_to_string("/proc/sys/kernel/overflowuid")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(65534);
        Self {
            owners: vec![0, overflow],
        }
    }
}

/// The folders searched, in this order, and who may own what is in them.
///
/// Native: `/etc/whinchat/policy.d`. Flatpak (the host's `/etc` is only
/// there when the administrator granted `--filesystem=host-etc:ro`):
/// `/run/host/etc/whinchat/policy.d`. Debug builds (tests, development) also
/// read the folder named by `WHINCHAT_POLICY_DIR`, owned by the running user;
/// release builds ignore that variable.
#[must_use]
pub fn search_dirs() -> Vec<(PathBuf, Trust)> {
    #[cfg(any(test, debug_assertions))]
    if let Some(dir) = std::env::var_os("WHINCHAT_POLICY_DIR") {
        // SAFETY: `geteuid` has no preconditions.
        let me = unsafe { libc::geteuid() };
        return vec![(PathBuf::from(dir), Trust { owners: vec![me] })];
    }
    vec![
        (PathBuf::from("/etc/whinchat/policy.d"), Trust::root()),
        (
            PathBuf::from("/run/host/etc/whinchat/policy.d"),
            Trust::sandboxed(),
        ),
    ]
}

/// The policy in force on this machine.
#[must_use]
pub fn load_default() -> PolicyView {
    load_dirs(&search_dirs())
}

/// The policy of several folders; they merge like several files.
#[must_use]
pub fn load_dirs(dirs: &[(PathBuf, Trust)]) -> PolicyView {
    let mut layers = Vec::new();
    let (mut files, mut warnings) = (Vec::new(), Vec::new());
    for (dir, trust) in dirs {
        let p = load(dir, trust);
        files.extend(p.files);
        warnings.extend(p.warnings);
        layers.extend(p.layers);
    }
    Policy::merge(&layers, files, warnings).into()
}

/// What a folder gave: the valid layers and the notes.
pub struct Loaded {
    pub files: Vec<FileState>,
    pub warnings: Vec<String>,
    pub layers: Vec<(String, crate::parse::Layer)>,
}

/// Reads the policy folder `dir`. A folder that does not exist gives nothing;
/// one that cannot be trusted is ignored with a note.
#[must_use]
pub fn load(dir: &Path, trust: &Trust) -> Loaded {
    let mut out = Loaded {
        files: Vec::new(),
        warnings: Vec::new(),
        layers: Vec::new(),
    };
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return out;
    };
    let shown = dir.display().to_string();
    if let Err(why) = check_dir(&meta, trust) {
        out.warnings.push(format!("{shown}: ignored ({why})"));
        tracing_note(&format!("policy folder {shown} ignored: {why}"));
        return out;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        out.warnings.push(format!("{shown}: cannot be read"));
        return out;
    };
    let mut names: Vec<String> = read
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.len() > 5 && n.as_bytes().ends_with(b".toml") && !n.starts_with('.'))
        .collect();
    names.sort();
    if names.len() > MAX_FILES {
        out.warnings.push(format!(
            "{shown}: more than {MAX_FILES} files, the rest is ignored"
        ));
        names.truncate(MAX_FILES);
    }
    for name in names {
        let mut state = FileState {
            name: name.clone(),
            description: String::new(),
            ignored: None,
        };
        match read_file(&dir.join(&name), trust).and_then(|t| parse(&t)) {
            Ok((layer, notes)) => {
                state.description.clone_from(&layer.description);
                out.warnings
                    .extend(notes.into_iter().map(|n| format!("{name}: {n}")));
                out.layers.push((name, layer));
            }
            Err(why) => {
                out.warnings.push(format!("{name}: ignored ({why})"));
                tracing_note(&format!("policy file {name} ignored: {why}"));
                state.ignored = Some(why);
            }
        }
        out.files.push(state);
    }
    out
}

fn tracing_note(text: &str) {
    tracing::warn!(target: "whinchat::policy", "{text}");
}

fn check_dir(meta: &std::fs::Metadata, trust: &Trust) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    if !meta.is_dir() {
        return Err("not a folder".into());
    }
    if !trust.owners.contains(&meta.uid()) {
        return Err("the folder is not owned by the administrator".into());
    }
    if meta.mode() & 0o022 != 0 {
        return Err("the folder is writable by group or others".into());
    }
    Ok(())
}

/// Opens without following a link and without blocking on a FIFO, then
/// checks the opened file itself (type, owner, mode, size).
fn read_file(path: &Path, trust: &Trust) -> Result<String, String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| {
            if e.raw_os_error() == Some(libc::ELOOP) {
                "a link".to_string()
            } else {
                "cannot be opened".to_string()
            }
        })?;
    let meta = file.metadata().map_err(|_| "cannot be read".to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if !trust.owners.contains(&meta.uid()) {
        return Err("not owned by the administrator".into());
    }
    if meta.mode() & 0o022 != 0 {
        return Err("writable by group or others".into());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err("file too big".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot be read".to_string())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("file too big".into());
    }
    String::from_utf8(bytes).map_err(|_| "not UTF-8 text".into())
}
