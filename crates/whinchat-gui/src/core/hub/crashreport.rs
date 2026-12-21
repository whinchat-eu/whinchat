//! The hub's side of the crash reports (see `core::crashreport`): the connection log, the data
//! sheet switch, the picture of the application that a report may carry, and the daily clean-up.
//! Small on purpose.

use std::sync::Arc;
use std::time::Duration;

use whinchat_crashreport::Context;

use super::Inner;
use crate::core::state::AccState;

/// How often the picture of the application (counts, states) is refreshed.
const CONTEXT_EVERY: Duration = Duration::from_secs(20);
/// How often reports older than the retention are removed.
const PRUNE_EVERY: Duration = Duration::from_hours(6);

impl Inner {
    pub(super) fn wire_crash_reports(self: &Arc<Self>) {
        let Some(service) = &self.crash_reports else {
            return;
        };
        let weak = Arc::downgrade(self);
        service.on_traffic(Arc::new({
            let weak = weak.clone();
            move |rec| {
                if let Some(inner) = weak.upgrade() {
                    let entry = inner.update(|s| s.push_app_traffic(&rec));
                    inner.append_traffic(entry);
                }
            }
        }));
        self.sync_crash_reports_view();
        service.prune();
        let handle = self.rt.spawn(async move {
            let mut context = tokio::time::interval(CONTEXT_EVERY);
            let mut prune = tokio::time::interval(PRUNE_EVERY);
            prune.reset();
            loop {
                tokio::select! {
                    _ = context.tick() => {
                        let Some(inner) = weak.upgrade() else { break };
                        inner.refresh_crash_context();
                    }
                    _ = prune.tick() => {
                        let Some(inner) = weak.upgrade() else { break };
                        if let Some(c) = &inner.crash_reports {
                            c.prune();
                        }
                    }
                }
            }
        });
        // The task ends with the runtime; it is only kept so that it is not detached silently.
        drop(handle);
    }

    /// Counts and states for a report (never names or content).
    fn refresh_crash_context(&self) {
        let Some(service) = &self.crash_reports else {
            return;
        };
        if !service.allowed() {
            return;
        }
        let ctx = self.read(|s| {
            let mut ctx = Context {
                accounts: u32::try_from(s.slots.len()).unwrap_or(u32::MAX),
                sandbox: "none".into(),
                ..Context::default()
            };
            for slot in &s.slots {
                if slot.state == AccState::Connected {
                    ctx.accounts_connected += 1;
                }
                if let Some(p) = &slot.process {
                    ctx.processes
                        .push((slot.meta.backend.clone(), p.phase.name().to_string()));
                    if let Some(sb) = p.sandbox {
                        ctx.sandbox = sb.key().trim_start_matches("process-sandbox-").to_string();
                    }
                }
                for flow in &slot.sheet.flows {
                    for h in &flow.hosts {
                        if !ctx.hosts.contains(h) {
                            ctx.hosts.push(h.clone());
                        }
                    }
                }
            }
            ctx.hosts.truncate(32);
            ctx
        });
        service.set_context(ctx);
    }

    pub(super) fn sync_crash_reports_view(&self) {
        if let Some(service) = &self.crash_reports {
            let settings = service.settings();
            let on = settings.keep_local && settings.crash_reports_allowed();
            self.update(|s| s.set_crash_reports_view(on, &settings.upload_host()));
        }
    }

    /// The switch of the data sheet (the same as Settings > Crash reports).
    pub(super) fn set_crash_reports(&self, on: bool) {
        if let Some(service) = &self.crash_reports {
            service.set_keep_local(on);
            self.sync_crash_reports_view();
        }
    }

    /// Reports and their settings are removed with the rest of the local data.
    pub(super) fn reset_crash_reports(&self) {
        if let Some(service) = &self.crash_reports {
            service.reset();
            self.sync_crash_reports_view();
        }
    }

    /// A backend's process changed its phase: a crash makes a report when reports are on.
    pub(super) fn note_process_phase(&self, key: &str, backend: &str, phase: &str, log: &[String]) {
        if let Some(service) = &self.crash_reports {
            service.process_phase(key, &format!("host:{backend}"), phase, log);
        }
    }
}

impl super::Core {
    /// The crash reports of this run, for the bridge; `None` without them (tests).
    pub fn crash_reports(&self) -> Option<Arc<crate::core::crashreport::CrashService>> {
        self.inner.crash_reports.clone()
    }
}
