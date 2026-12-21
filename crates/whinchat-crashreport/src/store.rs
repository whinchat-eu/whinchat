//! The reports on disk: one small JSON file each in a private folder (mode 0700, files 0600),
//! named `crash-<unix ms>-<component>.json`. Ids are those names without the ending and are
//! checked before they are used as a path, so a caller cannot reach another file with one.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::model::{MAX_REPORT_BYTES, Report};

/// At most this many reports are kept; the oldest go first.
pub const MAX_REPORTS: usize = 20;
const PREFIX: &str = "crash-";
const SUFFIX: &str = ".json";

/// What the list shows of a report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Meta {
    pub id: String,
    pub time_ms: i64,
    pub component: String,
    pub size: u64,
}

pub struct Store {
    dir: PathBuf,
}

/// `crash-<digits>-<component>` with the component's characters limited (so no `/` or `..`).
pub fn valid_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix(PREFIX) else {
        return false;
    };
    let Some((ms, comp)) = rest.split_once('-') else {
        return false;
    };
    id.len() <= 64
        && !ms.is_empty()
        && ms.len() <= 16
        && ms.bytes().all(|b| b.is_ascii_digit())
        && !comp.is_empty()
        && comp
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn id_of(name: &str) -> Option<&str> {
    let id = name.strip_suffix(SUFFIX)?;
    valid_id(id).then_some(id)
}

fn time_of(id: &str) -> i64 {
    id.strip_prefix(PREFIX)
        .and_then(|r| r.split('-').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, id: &str) -> Option<PathBuf> {
        valid_id(id).then(|| self.dir.join(format!("{id}{SUFFIX}")))
    }

    /// Writes `report` (private file, created new: an existing report is never overwritten) and
    /// removes the surplus. Returns the id.
    pub fn save(&self, report: &Report, now_ms: i64) -> std::io::Result<String> {
        create_private_dir(&self.dir)?;
        let comp: String = report
            .component
            .chars()
            .map(|c| if c == ':' { '_' } else { c })
            .collect();
        let mut text = serde_json::to_string_pretty(report)?;
        text.push('\n');
        if text.len() > MAX_REPORT_BYTES {
            return Err(std::io::Error::other("report too large"));
        }
        let mut ms = now_ms.max(0);
        let (id, mut file) = loop {
            let id = format!("{PREFIX}{ms}-{comp}");
            match open_new_private(&self.dir.join(format!("{id}{SUFFIX}"))) {
                Ok(f) => break (id, f),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => ms += 1,
                Err(e) => return Err(e),
            }
        };
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        self.trim(MAX_REPORTS);
        Ok(id)
    }

    /// The reports, newest first. Files that are not reports are ignored.
    pub fn list(&self) -> Vec<Meta> {
        let mut metas: Vec<Meta> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let id = id_of(&name)?.to_string();
                let meta = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
                let component = id
                    .splitn(3, '-')
                    .nth(2)
                    .map_or_default(|c| c.replacen('_', ":", 1));
                Some(Meta {
                    time_ms: time_of(&id),
                    id,
                    component,
                    size: meta.len(),
                })
            })
            .collect();
        metas.sort_by(|a, b| b.time_ms.cmp(&a.time_ms).then_with(|| b.id.cmp(&a.id)));
        metas
    }

    /// A report, cleaned again on the way in.
    pub fn load(&self, id: &str) -> Option<Report> {
        let path = self.path(id)?;
        let mut text = String::new();
        // Not a link, not a device: only a plain file of a sane size.
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_REPORT_BYTES as u64 {
            return None;
        }
        std::fs::File::open(&path)
            .ok()?
            .take(MAX_REPORT_BYTES as u64 + 1)
            .read_to_string(&mut text)
            .ok()?;
        serde_json::from_str::<Report>(&text)
            .ok()
            .map(Report::sanitized)
    }

    pub fn delete(&self, id: &str) -> bool {
        self.path(id)
            .is_some_and(|p| std::fs::remove_file(p).is_ok())
    }

    /// Deletes every report (and only reports); how many went.
    pub fn delete_all(&self) -> usize {
        self.list().iter().filter(|m| self.delete(&m.id)).count()
    }

    /// Deletes reports older than `days` days; how many went.
    pub fn prune(&self, now_ms: i64, days: u32) -> usize {
        let limit = now_ms.saturating_sub(i64::from(days) * 86_400_000);
        self.list()
            .iter()
            .filter(|m| m.time_ms < limit && self.delete(&m.id))
            .count()
    }

    /// Keeps the newest `keep` reports.
    fn trim(&self, keep: usize) {
        for m in self.list().iter().skip(keep) {
            self.delete(&m.id);
        }
    }
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    // A folder that exists keeps its owner's choice, but a report folder is never readable by others.
    let mode = std::fs::metadata(dir)?.permissions().mode();
    if mode & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// `create_new` is `O_CREAT | O_EXCL`: it fails on any existing name, a link included, so a
/// planted link is never followed.
fn open_new_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wc-crash-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn report(component: &str) -> Report {
        Report {
            component: component.into(),
            version: "0.1.0".into(),
            ..Report::default()
        }
    }

    #[test]
    fn reports_are_private_files_in_a_private_folder() {
        let d = dir("private");
        let store = Store::new(d.join("crash-reports"));
        let id = store.save(&report("host:talk"), 1_700_000_000_000).unwrap();
        assert_eq!(id, "crash-1700000000000-host_talk");
        let path = store.dir().join(format!("{id}.json"));
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(store.dir()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].component, "host:talk");
        assert_eq!(store.load(&id).unwrap().component, "host:talk");
        // The same millisecond again gets a new name; nothing is overwritten.
        let id2 = store.save(&report("host:talk"), 1_700_000_000_000).unwrap();
        assert_ne!(id, id2);
        assert_eq!(store.list().len(), 2);
        assert!(store.delete(&id) && !store.delete(&id));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn ids_cannot_reach_other_files() {
        let d = dir("ids");
        let store = Store::new(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("other.json"), "{}").unwrap();
        std::fs::write(d.join("crash-1-x.json.bak"), "{}").unwrap();
        for bad in [
            "",
            "../other",
            "crash-1-../x",
            "crash-1-x/../../etc",
            "other",
            "crash-x-y",
            "crash-1-",
            "crash--x",
            "crash-1-X",
            "/etc/passwd",
            "crash-1-x.json",
            &format!("crash-1-{}", "a".repeat(80)),
        ] {
            assert!(!valid_id(bad), "{bad:?}");
            assert!(store.load(bad).is_none() && !store.delete(bad));
        }
        assert!(store.list().is_empty());
        assert!(d.join("other.json").exists());
        assert_eq!(store.delete_all(), 0, "only reports are deleted");
        assert!(d.join("other.json").exists() && d.join("crash-1-x.json.bak").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_link_or_an_oversized_file_is_not_a_report() {
        let d = dir("links");
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::new(&d);
        std::fs::write(d.join("target.txt"), "{}").unwrap();
        std::os::unix::fs::symlink(d.join("target.txt"), d.join("crash-5-gui.json")).unwrap();
        assert!(store.load("crash-5-gui").is_none());
        std::fs::write(
            d.join("crash-6-gui.json"),
            vec![b' '; MAX_REPORT_BYTES + 10],
        )
        .unwrap();
        assert!(store.load("crash-6-gui").is_none());
        std::fs::write(d.join("crash-7-gui.json"), "garbage").unwrap();
        assert!(store.load("crash-7-gui").is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn old_reports_and_surplus_reports_go() {
        let d = dir("prune");
        let store = Store::new(&d);
        let day = 86_400_000_i64;
        let now = 100 * day;
        store.save(&report("gui"), now - 20 * day).unwrap();
        store.save(&report("gui"), now - 3 * day).unwrap();
        store.save(&report("decoder"), now - day).unwrap();
        assert_eq!(store.prune(now, 14), 1);
        assert_eq!(store.list().len(), 2);
        assert_eq!(store.list()[0].component, "decoder", "newest first");
        for i in 0..(MAX_REPORTS + 5) {
            store.save(&report("gui"), now + i as i64).unwrap();
        }
        assert_eq!(store.list().len(), MAX_REPORTS);
        assert_eq!(store.delete_all(), MAX_REPORTS);
        assert!(store.list().is_empty());
        let _ = std::fs::remove_dir_all(d);
    }
}
