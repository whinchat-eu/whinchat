//! The hub's side of the support bundle: collects the facts (no content, no
//! names) and writes the file on the blocking pool.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::{Inner, lock};
use crate::core::process::{Phase, SandboxStatus};
use crate::core::support::{self, Facts, ProcessFacts};

impl Inner {
    fn support_facts(&self, include_hosts: bool) -> Facts {
        let mut f = Facts::of_system(env!("CARGO_PKG_VERSION"));
        f.include_hosts = include_hosts;
        f.settings = lock(&self.saved).to_value();
        f.policy_summary = crate::core::policy::summary_text(&self.policy, include_hosts);
        let (quantum, updates, plugins) = self.read(|s| {
            (
                s.require_quantum_safe,
                s.snapshot_check_updates(),
                s.snapshot_plugins_enabled(),
            )
        });
        f.features = vec![
            ("require quantum-safe".into(), quantum),
            ("update check".into(), updates),
            ("plugins".into(), plugins),
            ("message cache".into(), self.cache.is_some()),
            ("organisation policy".into(), self.policy.active()),
        ];
        for key in self.read(crate::core::state::State::keys) {
            let Some((backend, server)) = self.read(|s| {
                s.slot(&key).map(|s| {
                    (
                        s.meta.backend.clone(),
                        s.meta.server.clone().unwrap_or_default(),
                    )
                })
            }) else {
                continue;
            };
            let mut p = ProcessFacts {
                backend,
                state: "none".into(),
                sandbox: "none".into(),
                server_host: whinchat_policy::host_of(&server).unwrap_or_default(),
                log: Vec::new(),
            };
            if let Some((control, profile)) = self.control_of(&key) {
                if let Some(rx) = control.process_state(&profile) {
                    p.state = Phase::of(&rx.borrow()).name().to_string();
                }
                p.sandbox = control
                    .sandbox_report(&profile)
                    .and_then(|r| SandboxStatus::of(&r))
                    .map_or_else(
                        || "unknown".into(),
                        |s| s.key().replace("process-sandbox-", ""),
                    );
                p.log = control.recent_log(&profile);
            }
            f.processes.push(p);
        }
        let mut counts: BTreeMap<(String, String), (u64, Vec<String>)> = BTreeMap::new();
        for r in self.read(crate::core::state::State::traffic_rows) {
            let e = counts.entry((r.feature, r.category)).or_default();
            e.0 += 1;
            if !e.1.contains(&r.host) {
                e.1.push(r.host);
            }
        }
        f.traffic = counts
            .into_iter()
            .map(|((feature, category), (n, hosts))| (feature, category, n, hosts.join(", ")))
            .collect();
        f
    }

    /// Writes the bundle into `folder` and shows the result on the page.
    pub(super) fn write_support_bundle(self: &Arc<Self>, folder: &str, include_hosts: bool) {
        let Some(dir) = support::folder_of(folder) else {
            self.update(|s| s.set_support_json(support::view_json("failed", "")));
            return;
        };
        let facts = self.support_facts(include_hosts);
        let inner = self.clone();
        self.rt.spawn_blocking(move || {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let json = match support::write_to(&dir, &facts, now) {
                Ok(path) => support::view_json(
                    "done",
                    &path
                        .file_name()
                        .map_or_default(|n| n.to_string_lossy().into_owned()),
                ),
                Err(_) => support::view_json("failed", ""),
            };
            inner.update(|s| s.set_support_json(json));
        });
    }
}
