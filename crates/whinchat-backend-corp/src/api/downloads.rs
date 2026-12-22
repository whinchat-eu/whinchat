// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The app's download history: what Settings and more ▸ Downloads lists (Teams
//! shows `WebView2`'s downloads hub there: each file with Open file, Open
//! containing folder and Delete file, a removed one struck through). Every
//! file the app saves into the Downloads folder is recorded here, newest first,
//! in `$XDG_STATE_HOME/whinchat/downloads.json` (else ~/.local/state).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// One download.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Download {
    pub path: String,
    pub name: String,
    /// When it finished (Unix milliseconds).
    pub at: i64,
}

/// A download as the list shows it: whether the file is still there.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Listed {
    #[serde(flatten)]
    pub download: Download,
    pub exists: bool,
}

/// How many downloads are kept.
const KEEP: usize = 200;

#[cfg(not(test))]
fn history_path() -> Option<PathBuf> {
    crate::private_fs::state_dir().map(|d| d.join("downloads.json"))
}

/// (Tests keep their history in a file of their own, never the user's.)
#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
fn history_path() -> Option<PathBuf> {
    Some(test_history::path())
}

fn load_from(file: &Path) -> Vec<Download> {
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Owner-only: the list names the files you downloaded.
fn save_to(file: &Path, all: &[Download]) -> Result<()> {
    file.parent().context("History folder")?;
    crate::private_fs::write_private(file, &serde_json::to_vec(all)?)?;
    Ok(())
}

/// Add a download (newest first; one entry per path).
pub fn record_in(file: &Path, path: &Path, at: i64) -> Result<()> {
    let mut all = load_from(file);
    let p = path.display().to_string();
    all.retain(|d| d.path != p);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    all.insert(0, Download { path: p, name, at });
    all.truncate(KEEP);
    save_to(file, &all)
}

/// Record a file the app saved as a download. Failures are only logged.
pub fn record(path: &Path) {
    let Some(file) = history_path() else { return };
    if let Err(e) = record_in(&file, path, crate::clock::now_ms()) {
        tracing::warn!("download history: {e:#}");
    }
}

/// The downloads, newest first, with whether each file still exists.
pub fn list() -> Vec<Listed> {
    history_path()
        .map_or_default(|f| load_from(&f))
        .into_iter()
        .map(|d| {
            let exists = Path::new(&d.path).is_file();
            Listed {
                download: d,
                exists,
            }
        })
        .collect()
}

/// Delete file: remove the file itself (the entry stays, shown as removed).
pub fn delete_file(path: &str) -> Result<()> {
    anyhow::ensure!(
        list().iter().any(|d| d.download.path == path),
        "Not a download"
    );
    std::fs::remove_file(path).with_context(|| format!("Deleting {path}"))
}

/// Clear all download history (the files stay).
pub fn clear() -> Result<()> {
    let Some(file) = history_path() else {
        return Ok(());
    };
    save_to(&file, &[])
}

/// Tests' download history: a file of the thread's own when a test sets
/// one, else one in the temp folder for the whole run.
#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
pub(crate) mod test_history {
    use std::cell::RefCell;
    use std::path::PathBuf;

    thread_local! {
        static FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    /// Keep this thread's download history in `file` (None: the shared one).
    pub fn set(file: Option<PathBuf>) {
        FILE.with(|f| *f.borrow_mut() = file);
    }

    pub fn path() -> PathBuf {
        FILE.with(|f| f.borrow().clone()).unwrap_or_else(|| {
            whinchat_protocol::paths::remove_at_exit(
                std::env::temp_dir()
                    .join(format!("ost-test-downloads-{}.json", std::process::id())),
            )
        })
    }
}

#[cfg(test)]
#[path = "downloads_net_tests.rs"]
mod net_tests;

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    #[test]
    fn history_keeps_newest_first_and_one_entry_per_path() {
        let dir = std::env::temp_dir().join(format!("ost-dl-{}", std::process::id()));
        let file = dir.join("downloads.json");
        record_in(&file, Path::new("/tmp/a.txt"), 1).unwrap();
        record_in(&file, Path::new("/tmp/b.txt"), 2).unwrap();
        record_in(&file, Path::new("/tmp/a.txt"), 3).unwrap();
        let all = load_from(&file);
        assert_eq!(
            all.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["a.txt", "b.txt"]
        );
        assert_eq!(all[0].at, 3);
        let _ = std::fs::remove_dir_all(dir);
    }
}
