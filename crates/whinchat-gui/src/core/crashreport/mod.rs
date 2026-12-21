//! Crash reports as the interface shows them (the engine is `whinchat-crashreport`; the rules are
//! in `docs/crash-reports.md`).
//!
//! * A report is kept locally only while "keep local crash reports" is on (default off: nothing is
//!   written) and no policy forbids it ([`CrashService::allowed`]).
//! * Nothing is sent by itself. "Review" opens one report as a checklist of fields with their
//!   real values and the exact bytes; "Send" posts exactly those bytes once, to the address the
//!   person configured (empty by default; there is no built-in server).
//! * The upload is a line of the connection log (host and sizes) and a row of the data sheet.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use tokio::runtime::Handle;
use whinchat_crashreport::config::validate_upload_url;
use whinchat_crashreport::upload::{Sent, UploadError, Uploader};
use whinchat_crashreport::{Context, Event, EventKind, Payload, Recorder, Selection};
use whinchat_protocol::{DataCategory, TrafficRecord};

use super::fsutil;

/// The key of the flow in the data sheet.
pub const FEATURE: &str = "crash-reports";
/// The folder of the reports, below the data folder.
pub const REPORTS_DIR: &str = "crash-reports";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

type TrafficSink = Arc<dyn Fn(TrafficRecord) + Send + Sync>;

/// Where a review stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Idle,
    Sending,
    Sent,
    Failed(&'static str),
}

impl Phase {
    fn name(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Sending => "sending",
            Self::Sent => "sent",
            Self::Failed(_) => "failed",
        }
    }
}

/// The report that is open for review: the selection, and the payload as it was last rendered.
/// "Send" posts `payload.bytes` and nothing else.
struct Review {
    id: String,
    selection: Selection,
    payload: Payload,
    phase: Phase,
}

pub struct CrashService {
    recorder: Arc<Recorder>,
    uploader: Arc<dyn Uploader>,
    rt: Handle,
    on_change: Arc<dyn Fn() + Send + Sync>,
    review: Mutex<Option<Review>>,
    traffic: Mutex<Option<TrafficSink>>,
    /// Grows whenever something the page shows changed.
    revision: std::sync::atomic::AtomicU64,
    /// The phase the process of each component was last seen in (to see a crash once).
    phases: Mutex<std::collections::HashMap<String, String>>,
}

static GLOBAL: std::sync::OnceLock<Arc<CrashService>> = std::sync::OnceLock::new();

/// Makes the service reachable for the places that only see a failure (the decoder and plugin
/// wrappers): see [`note_failure`].
pub fn install_global(service: &Arc<CrashService>) {
    let _ = GLOBAL.set(service.clone());
}

/// A helper process of the interface (the decoder, the plugin host) timed out or died. Does
/// nothing unless crash reports are on.
pub fn note_failure(component: &str, kind: EventKind) {
    if let Some(s) = GLOBAL.get() {
        s.recorder.record(&Event::new(component, kind));
        s.changed();
    }
}

/// The decoder gave no answer: a timeout or a death is a failure worth a report.
#[cfg(unix)]
pub fn note_decoder(e: &whinchat_ipc::decoder::DecodeError) {
    use whinchat_ipc::decoder::DecodeError;
    match e {
        DecodeError::Timeout => note_failure("decoder", EventKind::Timeout),
        DecodeError::Crashed => note_failure("decoder", EventKind::Exit),
        _ => {}
    }
}

/// The plugin host gave no answer, see [`note_decoder`].
#[cfg(unix)]
pub fn note_plugin(e: &whinchat_ipc::plugin::PluginError) {
    use whinchat_ipc::plugin::PluginError;
    match e {
        PluginError::Timeout => note_failure("plugin-host", EventKind::Timeout),
        PluginError::Crashed => note_failure("plugin-host", EventKind::Exit),
        _ => {}
    }
}

impl CrashService {
    pub fn new(
        recorder: Arc<Recorder>,
        uploader: Arc<dyn Uploader>,
        rt: &Handle,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new(Self {
            recorder,
            uploader,
            rt: rt.clone(),
            on_change,
            review: Mutex::new(None),
            traffic: Mutex::new(None),
            revision: std::sync::atomic::AtomicU64::new(0),
            phases: Mutex::new(std::collections::HashMap::new()),
        })
    }

    pub fn recorder(&self) -> &Arc<Recorder> {
        &self.recorder
    }

    /// The connection log gets one line per upload (host and sizes only).
    pub fn on_traffic(&self, sink: TrafficSink) {
        *lock(&self.traffic) = Some(sink);
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::Acquire)
    }

    fn changed(&self) {
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        (self.on_change)();
    }

    pub fn settings(&self) -> whinchat_crashreport::config::Settings {
        self.recorder.settings()
    }

    /// The hook of the policy layer: false when a policy forbids crash reports.
    pub fn allowed(&self) -> bool {
        self.recorder.crash_reports_allowed()
    }

    /// For the policy layer: `crash_reports = forbidden`.
    #[allow(dead_code)] // called by the policy layer, which is merged separately
    pub fn set_policy_locked(&self, locked: bool) {
        self.recorder.set_policy_locked(locked);
        if locked {
            *lock(&self.review) = None;
        }
        self.recorder.sync_marker();
        self.changed();
    }

    // ---- what the page shows ----

    /// `{"allowed","keepLocal","includeHosts","uploadUrl","uploadHost","retentionDays","count"}`.
    pub fn settings_json(&self) -> String {
        let s = self.recorder.settings();
        json!({
            "allowed": s.crash_reports_allowed(),
            "keepLocal": s.keep_local,
            "includeHosts": s.include_hosts,
            "uploadUrl": s.upload_url,
            "uploadHost": s.upload_host(),
            "retentionDays": s.retention_days,
            "count": self.recorder.store().list().len(),
        })
        .to_string()
    }

    /// `[{"id","timeMs","component","size"}]`, newest first.
    pub fn reports_json(&self) -> String {
        let list: Vec<Value> = self
            .recorder
            .store()
            .list()
            .iter()
            .map(|m| json!({"id": m.id, "timeMs": m.time_ms, "component": m.component, "size": m.size}))
            .collect();
        Value::Array(list).to_string()
    }

    /// The open review: `{"open","id","fields":[{"key","value","optional","included"}],"text",
    /// "phase","error","uploadHost","canSend"}`; `{"open":false}` when there is none.
    pub fn review_json(&self) -> String {
        let guard = lock(&self.review);
        let Some(r) = guard.as_ref() else {
            return json!({"open": false}).to_string();
        };
        let s = self.recorder.settings();
        let fields: Vec<Value> = r
            .payload
            .fields
            .iter()
            .map(|f| json!({"key": f.key, "value": f.value, "optional": f.optional, "included": f.included}))
            .collect();
        json!({
            "open": true,
            "id": r.id,
            "fields": fields,
            "text": r.payload.text(),
            "phase": r.phase.name(),
            "error": match &r.phase { Phase::Failed(e) => *e, _ => "" },
            "uploadHost": s.upload_host(),
            "canSend": validate_upload_url(&s.upload_url).is_ok()
                && s.crash_reports_allowed()
                && r.phase != Phase::Sending,
        })
        .to_string()
    }

    // ---- the settings ----

    pub fn set_keep_local(&self, on: bool) {
        self.recorder.update_settings(|s| s.keep_local = on);
        self.recorder.sync_marker();
        self.changed();
    }

    pub fn set_include_hosts(&self, on: bool) {
        self.recorder.update_settings(|s| s.include_hosts = on);
        self.changed();
    }

    pub fn set_retention_days(&self, days: u32) {
        let days = days.clamp(1, whinchat_crashreport::config::MAX_RETENTION_DAYS);
        self.recorder.update_settings(|s| s.retention_days = days);
        self.recorder.prune();
        self.changed();
    }

    /// Sets the upload address; an empty text clears it. Returns the key of the reason when the
    /// address is refused (`""` when it is taken).
    pub fn set_upload_url(&self, text: &str) -> &'static str {
        let text = text.trim();
        if !text.is_empty()
            && let Err(e) = validate_upload_url(text)
        {
            return e.key();
        }
        self.recorder
            .update_settings(|s| s.upload_url = text.to_string());
        self.changed();
        ""
    }

    // ---- review and send ----

    /// Opens the review of report `id`. `false` when there is no such report or reports are forbidden.
    pub fn open_review(&self, id: &str) -> bool {
        let selection = Selection::new(self.recorder.settings().include_hosts);
        let Some(payload) = self.recorder.review(id, &selection) else {
            return false;
        };
        *lock(&self.review) = Some(Review {
            id: id.to_string(),
            selection,
            payload,
            phase: Phase::Idle,
        });
        self.changed();
        true
    }

    pub fn close_review(&self) {
        *lock(&self.review) = None;
        self.changed();
    }

    /// Ticks or unticks an optional part of the open review (the bytes are made again).
    pub fn set_field(&self, key: &str, on: bool) {
        let mut guard = lock(&self.review);
        let Some(r) = guard.as_mut() else { return };
        if r.phase == Phase::Sending {
            return;
        }
        if !r.selection.set(key, on) {
            return;
        }
        if let Some(p) = self.recorder.review(&r.id, &r.selection) {
            r.payload = p;
            r.phase = Phase::Idle;
        }
        drop(guard);
        self.changed();
    }

    /// The bytes of the open review as text (for "Copy").
    pub fn review_text(&self) -> String {
        lock(&self.review)
            .as_ref()
            .map_or_default(|r| r.payload.text())
    }

    /// Writes the bytes of the open review to `path` (the person chose the file). Private file.
    pub fn save_review(&self, path: &str) -> bool {
        let bytes = lock(&self.review).as_ref().map(|r| r.payload.bytes.clone());
        let Some(bytes) = bytes else { return false };
        let path = path.strip_prefix("file://").unwrap_or(path);
        let p = std::path::Path::new(path);
        p.is_absolute() && fsutil::write_private_atomic(p, &bytes).is_ok()
    }

    /// "Send": one `POST` of the bytes the review shows, after this call and never otherwise.
    pub fn send(self: &Arc<Self>) {
        let (bytes, url) = {
            let mut guard = lock(&self.review);
            let Some(r) = guard.as_mut() else { return };
            let s = self.recorder.settings();
            if r.phase == Phase::Sending || !s.crash_reports_allowed() {
                return;
            }
            if validate_upload_url(&s.upload_url).is_err() {
                r.phase = Phase::Failed("url");
                drop(guard);
                self.changed();
                return;
            }
            r.phase = Phase::Sending;
            (r.payload.bytes.clone(), s.upload_url)
        };
        self.changed();
        let me = self.clone();
        self.rt.spawn(async move {
            let result = me.uploader.post(&url, &bytes).await;
            me.finish_send(&url, &bytes, result);
        });
    }

    fn finish_send(&self, url: &str, bytes: &[u8], result: Result<Sent, UploadError>) {
        let host = validate_upload_url(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let (bytes_out, bytes_in) = result
            .as_ref()
            .map_or((0, 0), |s| (s.bytes_out, s.bytes_in));
        if let Some(sink) = lock(&self.traffic).clone()
            && !host.is_empty()
            && !matches!(result, Err(UploadError::Url(_) | UploadError::Body))
        {
            let time_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
            sink(TrafficRecord {
                time_ms,
                host,
                feature: FEATURE.to_string(),
                category: DataCategory::Metadata,
                bytes_out: if result.is_ok() {
                    bytes_out
                } else {
                    bytes.len() as u64
                },
                bytes_in,
            });
        }
        if let Some(r) = lock(&self.review).as_mut() {
            r.phase = match result {
                Ok(_) => Phase::Sent,
                Err(e) => Phase::Failed(e.key()),
            };
        }
        self.changed();
    }

    // ---- delete ----

    pub fn delete_report(&self, id: &str) {
        self.recorder.store().delete(id);
        let mut guard = lock(&self.review);
        if guard.as_ref().is_some_and(|r| r.id == id) {
            *guard = None;
        }
        drop(guard);
        self.changed();
    }

    pub fn delete_all_reports(&self) {
        self.recorder.store().delete_all();
        *lock(&self.review) = None;
        self.changed();
    }

    /// "Delete all local data": reports, marker, settings, log.
    pub fn reset(&self) {
        self.recorder.delete_everything();
        *lock(&self.review) = None;
        self.changed();
    }

    // ---- what the program tells it ----

    /// What the application knows now (counts and states, the host names for review).
    pub fn set_context(&self, ctx: Context) {
        self.recorder.set_context(ctx);
    }

    /// The process of the account `key` (of the component `host:<backend>`) moved to `phase` (`running`, `restarting`, `failed`, ...). A move
    /// from running or starting to restarting or failed is a crash: `log` is the process's own
    /// recent log (the last line says how it ended).
    pub fn process_phase(&self, key: &str, component: &str, phase: &str, log: &[String]) {
        let previous = lock(&self.phases).insert(key.to_string(), phase.to_string());
        let crashed = matches!(phase, "restarting" | "failed")
            && matches!(previous.as_deref(), Some("running" | "starting"));
        if !crashed {
            return;
        }
        let status = log.iter().rev().find_map(|l| {
            l.split_once("the host ended:")
                .map(|(_, s)| s.trim().to_string())
        });
        let kind = match status
            .as_deref()
            .map(whinchat_crashreport::scrub::parse_status)
        {
            Some(s) if !s.signal.is_empty() => EventKind::Signal,
            _ => EventKind::Exit,
        };
        let mut event = Event::new(component, kind);
        event.status = status;
        // The log of the process is the process's own error output, already scrubbed by the supervisor's
        // ring; only the status line is used here, never its text.
        self.recorder.record(&event);
        self.changed();
    }

    /// Reports older than the retention go.
    pub fn prune(&self) {
        if self.recorder.prune() > 0 {
            self.changed();
        }
    }
}

#[cfg(test)]
mod tests;
