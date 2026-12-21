//! The marker of a running program: a small file that exists while the program runs and is
//! removed at a clean shutdown. A marker that is still there at the next start means the
//! previous run did not end cleanly. This is how a crash of the interface process itself is
//! noticed without a signal handler (a handler for `SIGSEGV` in Rust needs `unsafe` and the C
//! library's rules for what is safe inside it; this needs neither).
//!
//! The marker holds the version and the build id of the run that wrote it, nothing else.
//! It is written only while crash reports are on.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const FILE: &str = "running.marker";
const MAX_FILE: u64 = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub version: String,
    pub build_id: String,
}

pub struct MarkerFile {
    path: PathBuf,
}

impl MarkerFile {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(FILE),
        }
    }

    /// Reads and removes the marker of the previous run, if there is one.
    pub fn take_previous(&self) -> Option<Marker> {
        use std::io::Read as _;
        let meta = std::fs::symlink_metadata(&self.path).ok()?;
        let marker = if meta.is_file() && meta.len() <= MAX_FILE {
            let mut text = String::new();
            std::fs::File::open(&self.path)
                .ok()
                .and_then(|f| f.take(MAX_FILE).read_to_string(&mut text).ok())
                .and_then(|_| serde_json::from_str::<Marker>(&text).ok())
        } else {
            None
        };
        let _ = std::fs::remove_file(&self.path);
        // An unreadable marker still says "the run did not end cleanly".
        Some(marker.unwrap_or(Marker {
            version: "unknown".into(),
            build_id: "unknown".into(),
        }))
    }

    /// Writes the marker (private file, replacing an old one).
    pub fn arm(&self, marker: &Marker) -> std::io::Result<()> {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let _ = std::fs::remove_file(&self.path);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.path)?;
        f.write_all(serde_json::to_string(marker)?.as_bytes())
    }

    /// The clean shutdown.
    pub fn disarm(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_left_behind_is_found_once() {
        let d = std::env::temp_dir().join(format!("wc-crash-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let m = MarkerFile::new(&d);
        assert!(m.take_previous().is_none());
        let mark = Marker {
            version: "0.1.0".into(),
            build_id: "abc".into(),
        };
        m.arm(&mark).unwrap();
        // The run ends cleanly: no marker next time.
        m.disarm();
        assert!(m.take_previous().is_none());
        // The run is killed: the marker is still there, once.
        m.arm(&mark).unwrap();
        assert_eq!(m.take_previous(), Some(mark));
        assert!(m.take_previous().is_none());
        // A broken marker is a crash of an unknown version.
        std::fs::write(d.join(FILE), "garbage").unwrap();
        assert_eq!(m.take_previous().unwrap().version, "unknown");
        let _ = std::fs::remove_dir_all(d);
    }
}
