//! The recorder: decides whether a failure becomes a local report, and makes the report.
//!
//! Nothing is written unless the person switched "keep local crash reports" on and no policy
//! forbids it ([`Settings::recording`]). The panic hook runs in a thread that may hold any lock, so
//! its path ([`Recorder::record_nonblocking`]) never waits for one.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::config::{FILE as SETTINGS_FILE, Settings};
use crate::marker::{Marker, MarkerFile};
use crate::model::{Context, Environment, Event, EventKind, HostInfo, Payload, Report, Selection};
use crate::ring::LogRing;
use crate::store::Store;
use crate::time::now_secs;

/// A component that fails again and again fills the folder with the same report: this many per
/// component and run are kept.
pub const MAX_PER_COMPONENT: u32 = 3;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Recorder {
    store: Store,
    /// `crash-reports.json`; `None` keeps the settings in memory only (tests, demo).
    settings_path: Option<PathBuf>,
    settings: Mutex<Settings>,
    env: Environment,
    /// The Qt version is known only once the interface runs (see `set_qt_version`).
    qt: Mutex<String>,
    host: HostInfo,
    ring: LogRing,
    context: Mutex<Context>,
    marker: MarkerFile,
    seen: Mutex<HashMap<String, u32>>,
    clock: fn() -> i64,
}

impl Recorder {
    /// `reports_dir` holds the reports and the marker, `settings_path` the settings.
    pub fn open(
        reports_dir: impl Into<PathBuf>,
        settings_path: Option<PathBuf>,
        env: Environment,
        ring: LogRing,
    ) -> Arc<Self> {
        let reports_dir = reports_dir.into();
        let settings = settings_path
            .as_deref()
            .map_or_else(Settings::default, Settings::load);
        Arc::new(Self {
            marker: MarkerFile::new(&reports_dir),
            store: Store::new(reports_dir),
            settings_path,
            settings: Mutex::new(settings),
            env,
            qt: Mutex::new(String::new()),
            host: HostInfo::detect(),
            ring,
            context: Mutex::new(Context::default()),
            seen: Mutex::new(HashMap::new()),
            clock: now_secs,
        })
    }

    #[cfg(test)]
    fn with_host(mut self: Arc<Self>, host: HostInfo, clock: fn() -> i64) -> Arc<Self> {
        let me = Arc::get_mut(&mut self).expect("not shared yet");
        me.host = host;
        me.clock = clock;
        self
    }

    /// The Qt version of the run, reported by the interface when it starts.
    pub fn set_qt_version(&self, version: &str) {
        *lock(&self.qt) = version.to_string();
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn ring(&self) -> &LogRing {
        &self.ring
    }

    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    /// Changes the settings and saves them (private file). Returns the new settings.
    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> Settings {
        let mut s = lock(&self.settings);
        let locked = s.crash_reports_policy_locked;
        change(&mut s);
        // The policy lock is the policy layer's; a change of the person cannot set or clear it.
        s.crash_reports_policy_locked = locked;
        if let Some(path) = &self.settings_path {
            let _ = write_private(path, s.to_json().as_bytes());
        }
        s.clone()
    }

    /// The hook of the policy layer (`crash_reports = forbidden`): true forbids reports.
    pub fn set_policy_locked(&self, locked: bool) {
        lock(&self.settings).crash_reports_policy_locked = locked;
    }

    /// Whether crash reports are allowed at all (no policy forbids them).
    pub fn crash_reports_allowed(&self) -> bool {
        lock(&self.settings).crash_reports_allowed()
    }

    /// What the application knows now; used by the next report.
    pub fn set_context(&self, ctx: Context) {
        *lock(&self.context) = ctx;
    }

    pub fn context(&self) -> Context {
        lock(&self.context).clone()
    }

    /// Makes a report of `event` if reports are on. Returns its id.
    pub fn record(&self, event: &Event) -> Option<String> {
        let recording = lock(&self.settings).recording();
        let ctx = lock(&self.context).clone();
        self.write(recording, event, ctx, &self.ring.lines())
    }

    /// As [`Self::record`] for a panic hook: no lock is waited for (a lock that is held means that
    /// the setting or the context is not known, and the report is made from the defaults, or not at all).
    pub fn record_nonblocking(&self, event: &Event) -> Option<String> {
        let recording = self.settings.try_lock().ok()?.recording();
        let ctx = self.context.try_lock().map_or_default(|c| c.clone());
        self.write(recording, event, ctx, &self.ring.try_lines())
    }

    fn write(
        &self,
        recording: bool,
        event: &Event,
        ctx: Context,
        log: &[String],
    ) -> Option<String> {
        if !recording {
            return None;
        }
        {
            let mut seen = self.seen.try_lock().ok()?;
            let n = seen.entry(event.component.clone()).or_insert(0);
            *n += 1;
            if *n > MAX_PER_COMPONENT {
                return None;
            }
        }
        let now = (self.clock)();
        let qt = self.qt.try_lock().map_or_default(|g| g.clone());
        let env = Environment {
            qt_version: if qt.is_empty() {
                self.env.qt_version.clone()
            } else {
                qt
            },
            ..self.env.clone()
        };
        let report = Report::build(event, &env, &ctx, &self.host, log, now);
        self.store.save(&report, now.saturating_mul(1000)).ok()
    }

    // ---- the marker of a clean shutdown ----

    /// At the start of the program: a marker of the previous run means it ended unclean (and a
    /// report says so, if reports are on); then the marker of this run is written (only while
    /// reports are on). Returns the id of the report of the previous run, if one was made.
    pub fn start_run(&self) -> Option<String> {
        let previous = self.marker.take_previous();
        let recording = lock(&self.settings).recording();
        let id = previous.and_then(|m| {
            let mut event = Event::new("gui", EventKind::Unclean);
            event.status = None;
            let env = Environment {
                version: m.version,
                build_id: m.build_id,
                ..self.env.clone()
            };
            let report = Report::build(
                &event,
                &env,
                &Context {
                    sandbox: "unknown".into(),
                    ..Context::default()
                },
                &self.host,
                &[],
                (self.clock)(),
            );
            recording
                .then(|| {
                    self.store
                        .save(&report, (self.clock)().saturating_mul(1000))
                        .ok()
                })
                .flatten()
        });
        if recording {
            let _ = self.marker.arm(&Marker {
                version: self.env.version.clone(),
                build_id: self.env.build_id.clone(),
            });
        }
        id
    }

    /// The clean shutdown: the marker goes.
    pub fn clean_shutdown(&self) {
        self.marker.disarm();
    }

    /// Switching reports on or off while the program runs: the marker follows.
    pub fn sync_marker(&self) {
        if lock(&self.settings).recording() {
            let _ = self.marker.arm(&Marker {
                version: self.env.version.clone(),
                build_id: self.env.build_id.clone(),
            });
        } else {
            self.marker.disarm();
        }
    }

    // ---- review, and delete ----

    /// The review of a stored report: the checklist and the exact bytes. The host names of the
    /// person's servers come from the current context and are included only when `selection.hosts`.
    pub fn review(&self, id: &str, selection: &Selection) -> Option<Payload> {
        if !self.crash_reports_allowed() {
            return None;
        }
        let report = self.store.load(id)?;
        let hosts = self.context().hosts;
        Some(Payload::build(&report, selection, &hosts))
    }

    /// Reports older than the retention are deleted.
    pub fn prune(&self) -> usize {
        let days = lock(&self.settings).retention_days;
        self.store.prune((self.clock)().saturating_mul(1000), days)
    }

    /// "Delete all local data": the reports, the marker, the settings file and the log ring.
    pub fn delete_everything(&self) {
        self.store.delete_all();
        self.marker.disarm();
        self.ring.clear();
        if let Some(path) = &self.settings_path {
            let _ = std::fs::remove_file(path);
        }
        let locked = lock(&self.settings).crash_reports_policy_locked;
        *lock(&self.settings) = Settings {
            crash_reports_policy_locked: locked,
            ..Settings::default()
        };
    }

    pub fn settings_file_name() -> &'static str {
        SETTINGS_FILE
    }
}

fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// Installs the panic hook of a process: the place of the panic (file and line, as before: the
/// message of a panic may hold anything and is never printed) goes to the standard error, and
/// a local report is made if reports are on. Chains nothing: the default hook would print the
/// message.
pub fn install_panic_hook(recorder: Arc<Recorder>, component: &'static str) {
    std::panic::set_hook(Box::new(move |info| {
        let at = info
            .location()
            .map_or_else(String::new, |l| format!("{}:{}", l.file(), l.line()));
        eprintln!(
            "whinchat: internal error at {}",
            crate::scrub::location(&at)
        );
        let mut event = Event::new(component, EventKind::Panic);
        event.location = Some(at);
        // Symbols only: the text is reduced to function names by `scrub::stack`.
        event.backtrace = Some(std::backtrace::Backtrace::force_capture().to_string());
        recorder.record_nonblocking(&event);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorder(name: &str) -> (Arc<Recorder>, PathBuf) {
        let d = std::env::temp_dir().join(format!("wc-crash-rec-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let r = Recorder::open(
            d.join("reports"),
            Some(d.join("crash-reports.json")),
            Environment {
                version: "0.1.0".into(),
                build_id: "abc1234".into(),
                build_profile: "debug".into(),
                qt_version: "6.9".into(),
            },
            LogRing::new(),
        )
        .with_host(HostInfo::from_texts("ID=arch\n", "6.1\n"), || 1_700_000_000);
        (r, d)
    }

    fn panic_event() -> Event {
        let mut e = Event::new("gui", EventKind::Panic);
        e.location = Some("/home/someone/p/crates/whinchat-gui/src/core/hub.rs:10:5".into());
        e
    }

    #[test]
    fn off_by_default_nothing_is_written() {
        let (r, d) = recorder("off");
        assert!(!r.settings().keep_local);
        assert!(r.record(&panic_event()).is_none());
        assert!(r.record_nonblocking(&panic_event()).is_none());
        assert!(r.start_run().is_none());
        r.clean_shutdown();
        assert!(!d.join("reports").exists(), "not even the folder");
        assert!(!d.join("crash-reports.json").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn on_it_writes_a_clean_private_report() {
        let (r, d) = recorder("on");
        r.update_settings(|s| s.keep_local = true);
        r.ring().push_text(
            "2026-01-01T00:00:00Z  WARN whinchat::x: mail alice@example.invalid failed\n",
        );
        r.set_context(Context {
            accounts: 2,
            accounts_connected: 1,
            processes: vec![("talk".into(), "running".into())],
            sandbox: "active".into(),
            hosts: vec!["chat.example.invalid".into()],
        });
        let id = r.record(&panic_event()).expect("a report");
        let bytes = std::fs::read_to_string(d.join("reports").join(format!("{id}.json"))).unwrap();
        assert!(
            !bytes.contains("someone")
                && !bytes.contains("alice")
                && !bytes.contains("chat.example.invalid"),
            "{bytes}"
        );
        assert!(bytes.contains("crates/whinchat-gui/src/core/hub.rs:10"));
        // Review: host names only when asked.
        let p = r.review(&id, &Selection::new(false)).unwrap();
        assert!(!p.text().contains("chat.example.invalid"));
        let p = r.review(&id, &Selection::new(true)).unwrap();
        assert!(p.text().contains("chat.example.invalid"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_policy_forbids_everything_and_the_person_cannot_undo_it() {
        let (r, d) = recorder("policy");
        r.update_settings(|s| s.keep_local = true);
        let id = r.record(&panic_event()).unwrap();
        r.set_policy_locked(true);
        assert!(!r.crash_reports_allowed());
        assert!(r.record(&panic_event()).is_none());
        assert!(
            r.review(&id, &Selection::new(false)).is_none(),
            "no review while forbidden"
        );
        r.update_settings(|s| s.crash_reports_policy_locked = false);
        assert!(
            !r.crash_reports_allowed(),
            "a change of the settings does not lift the lock"
        );
        r.set_policy_locked(false);
        assert!(r.crash_reports_allowed());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_marker_finds_an_unclean_exit_and_a_clean_one_leaves_nothing() {
        let (r, d) = recorder("marker");
        r.update_settings(|s| s.keep_local = true);
        assert!(r.start_run().is_none(), "the first run has no previous one");
        r.clean_shutdown();
        assert!(r.start_run().is_none(), "the previous run ended cleanly");
        // Now the run is killed: no clean shutdown.
        let id = r.start_run().expect("the unclean run is reported");
        let report = r.store().load(&id).unwrap();
        assert_eq!(report.kind, Some(EventKind::Unclean));
        r.clean_shutdown();
        // With reports off there is no marker at all.
        r.update_settings(|s| s.keep_local = false);
        r.sync_marker();
        assert!(!d.join("reports").join(crate::marker::FILE).exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn one_component_cannot_flood_the_folder() {
        let (r, d) = recorder("flood");
        r.update_settings(|s| s.keep_local = true);
        let made = (0..10)
            .filter(|_| r.record(&panic_event()).is_some())
            .count();
        assert_eq!(made as u32, MAX_PER_COMPONENT);
        assert!(
            r.record(&Event::new("decoder", EventKind::Timeout))
                .is_some()
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn delete_everything_removes_reports_marker_settings_and_log() {
        let (r, d) = recorder("wipe");
        r.update_settings(|s| {
            s.keep_local = true;
            s.upload_url = "https://crash.example.invalid/in".into();
        });
        r.start_run();
        r.ring().push_text("WARN x\n");
        r.record(&panic_event()).unwrap();
        r.delete_everything();
        assert!(r.store().list().is_empty());
        assert!(r.ring().lines().is_empty());
        assert!(!d.join("crash-reports.json").exists());
        assert!(!d.join("reports").join(crate::marker::FILE).exists());
        assert_eq!(r.settings(), Settings::default());
        let _ = std::fs::remove_dir_all(d);
    }
}
