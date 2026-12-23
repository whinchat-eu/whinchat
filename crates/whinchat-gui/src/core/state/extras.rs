//! Additions to the state of the settings sync work: the status sync switches,
//! the placeholders of imported accounts, the import preview and the update
//! notice.

use serde_json::json;

use super::{AccState, State};
use crate::core::settings::Settings;
use crate::core::statussync::Peer;
use crate::core::store::{AccountMeta, StoreData};
use crate::core::update::{self, Available};

/// What the state keeps for the settings sync work.
#[derive(Default)]
pub struct Extras {
    /// `App.backupJson`, see `backup::view_json`.
    pub backup_json: String,
    /// The opt-in of the update check.
    pub check_updates: bool,
    /// The newer version that was found.
    pub update: Option<Available>,
    /// The version the person dismissed.
    pub dismissed: String,
    /// The master switch of the plugins and what the settings page shows of them.
    pub plugins_enabled: bool,
    pub plugins_json: String,
    /// `App.policyJson`, see `policy::view_json`.
    pub policy_json: String,
    /// `App.supportJson`, see `support::view_json`.
    pub support_json: String,
    /// `App.netJson`, see `netconf::view_json`.
    pub net_json: String,
    /// What the security display says of the network settings: the number of own
    /// certificate authorities and the proxy (`off`, `environment`, `manual`, `blocked`).
    pub net_authorities: usize,
    pub net_proxy: &'static str,
    /// Hosts of the plugins that hold `net.http_get` (the data sheet of the application).
    pub plugin_hosts: Vec<String>,
    /// Link previews on click: the service exists, and its master switch.
    pub link_previews_shown: bool,
    pub link_previews_enabled: bool,
    pub crash_reports_enabled: bool,
    /// The host of the configured upload address; empty when there is none.
    pub crash_reports_host: String,
    /// The rows of the local AI flows in the data sheet of the application.
    pub ai_sheet: Vec<crate::core::rows::SheetRow>,
}

impl State {
    pub fn set_sync_out(&mut self, key: &str, on: bool) -> bool {
        self.slot_mut(key).map(|s| s.meta.sync_out = on).is_some()
    }

    pub fn set_sync_in(&mut self, key: &str, on: bool) -> bool {
        self.slot_mut(key).map(|s| s.meta.sync_in = on).is_some()
    }

    /// What the status sync needs to know about every running account.
    pub fn sync_peers(&self) -> Vec<Peer> {
        self.slots
            .iter()
            .map(|s| Peer {
                key: s.meta.id.clone(),
                sync_out: s.meta.sync_out,
                sync_in: s.meta.sync_in,
                can_set: s.caps.presence && s.state != AccState::Blocked,
            })
            .collect()
    }

    // ---- the settings export and import ----

    pub fn set_backup_json(&mut self, json: String) {
        self.extra.backup_json = json;
    }

    /// Makes the state what an import (or its undo) works out: settings,
    /// areas, the metadata of the accounts. Accounts that run keep running;
    /// a placeholder that is not in `store` any more goes.
    pub fn apply_import(&mut self, settings: &Settings, store: &StoreData) {
        self.set_language(&settings.language);
        self.set_theme(&settings.theme);
        self.set_accent(&settings.accent);
        self.require_quantum_safe = settings.require_quantum_safe;
        self.load_external_on_click = settings.load_external_on_click;
        self.notification_hide_content = settings.notification_hide_content;
        self.calls_hide_ip = settings.calls_hide_ip;
        // What the desktop asks for is not saved and not imported.
        let desktop_motion = self.ui.system_reduced_motion;
        self.ui = settings.ui.clone();
        self.ui.system_reduced_motion = desktop_motion;
        self.areas = store.areas.clone();
        self.orphans
            .retain(|m| !m.placeholder || store.accounts.iter().any(|n| n.id == m.id));
        for meta in &store.accounts {
            if let Some(slot) = self.slot_mut(&meta.id) {
                slot.meta = meta.clone();
            } else if let Some(o) = self.orphans.iter_mut().find(|o| o.id == meta.id) {
                *o = meta.clone();
            } else {
                self.orphans.push(meta.clone());
            }
        }
        // The order of the file's result first, whatever else exists after it.
        let mut order: Vec<String> = store.accounts.iter().map(|m| m.id.clone()).collect();
        for id in &self.order {
            let alive = self.slots.iter().any(|s| s.meta.id == *id)
                || self.orphans.iter().any(|m| m.id == *id);
            if alive && !order.contains(id) {
                order.push(id.clone());
            }
        }
        self.order = order;
        // The slots follow the order.
        let rank = |id: &str, order: &[String]| order.iter().position(|o| o == id);
        let order = self.order.clone();
        self.slots
            .sort_by_key(|s| rank(&s.meta.id, &order).unwrap_or(usize::MAX));
        let area = self.current_area.clone();
        self.select_area(&area);
    }

    /// Imported accounts that wait for a sign-in.
    pub fn placeholders_json(&self) -> String {
        let list: Vec<_> = self
            .orphans
            .iter()
            .filter(|m| m.placeholder)
            .map(|m| {
                json!({
                    "id": m.id, "backend": m.backend, "label": m.label, "color": m.color,
                    "abbr": m.abbr, "server": m.server, "area": m.area,
                })
            })
            .collect();
        json!(list).to_string()
    }

    /// Removes a placeholder (never a running account).
    pub fn remove_placeholder(&mut self, id: &str) -> bool {
        let before = self.orphans.len();
        self.orphans.retain(|m| !(m.placeholder && m.id == id));
        let removed = self.orphans.len() != before;
        if removed {
            self.order.retain(|o| o != id);
        }
        removed
    }

    /// Fills `meta` (the account a sign-in just made) with what the
    /// placeholder `id` holds, when it is of the same backend and server.
    pub fn adopt_placeholder(&self, id: &str, meta: &mut AccountMeta) -> bool {
        let Some(p) = self.orphans.iter().find(|m| m.placeholder && m.id == id) else {
            return false;
        };
        let same_server = match (&p.server, &meta.server) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => true,
        };
        if p.backend != meta.backend || !same_server {
            return false;
        }
        meta.label.clone_from(&p.label);
        meta.color.clone_from(&p.color);
        meta.abbr.clone_from(&p.abbr);
        meta.area.clone_from(&p.area);
        meta.read_receipts = p.read_receipts;
        meta.typing_indicator = p.typing_indicator;
        meta.disabled_features.clone_from(&p.disabled_features);
        meta.sync_out = p.sync_out;
        meta.sync_in = p.sync_in;
        // The unprotected-connection choice is never carried over.
        true
    }

    // ---- the plugins (EXPERIMENTAL) ----

    pub fn set_plugins_view(&mut self, enabled: bool, json: String, hosts: Vec<String>) {
        self.extra.plugins_enabled = enabled;
        self.extra.plugins_json = json;
        self.extra.plugin_hosts = hosts;
    }

    pub fn set_net_json(&mut self, json: String, authorities: usize, proxy: &'static str) {
        self.extra.net_json = json;
        self.extra.net_authorities = authorities;
        self.extra.net_proxy = proxy;
    }

    pub fn set_support_json(&mut self, json: String) {
        self.extra.support_json = json;
    }

    pub fn snapshot_check_updates(&self) -> bool {
        self.extra.check_updates
    }

    pub fn snapshot_plugins_enabled(&self) -> bool {
        self.extra.plugins_enabled
    }

    pub fn set_policy_json(&mut self, json: String) {
        self.extra.policy_json = json;
    }

    /// A refusal by the organisation's policy; `key` is a Fluent key of the core's texts.
    pub fn set_policy_error(&mut self, key: &'static str) {
        self.error = key;
        self.error_ctx = "";
    }

    // ---- the link previews ----

    pub fn set_link_previews_view(&mut self, enabled: bool) {
        self.extra.link_previews_enabled = enabled;
        self.extra.link_previews_shown = true;
    }

    // ---- the crash reports ----

    pub fn set_crash_reports_view(&mut self, enabled: bool, upload_host: &str) {
        self.extra.crash_reports_enabled = enabled;
        self.extra.crash_reports_host = upload_host.to_string();
    }

    // ---- the update check ----

    pub fn set_update_enabled(&mut self, on: bool) {
        self.extra.check_updates = on;
        if !on {
            self.extra.update = None;
        }
    }

    pub fn set_update_available(&mut self, available: Option<Available>, dismissed: &str) {
        self.extra.update = available;
        self.extra.dismissed = dismissed.to_string();
    }

    /// The version to show: found, and not dismissed.
    pub fn update_notice(&self) -> Option<&Available> {
        self.extra
            .update
            .as_ref()
            .filter(|a| a.version != self.extra.dismissed)
    }

    /// A request of the application itself (not of an account) in the
    /// connection log; the entry to append to the file.
    pub fn push_app_traffic(
        &mut self,
        rec: &whinchat_protocol::TrafficRecord,
    ) -> crate::core::traffic::TrafficEntry {
        self.traffic.push("", rec)
    }

    /// The data sheet of the application itself (key `app`).
    pub fn app_sheet_rows(&self) -> Vec<crate::core::rows::SheetRow> {
        let mut rows: Vec<crate::core::rows::SheetRow> = update::data_sheet()
            .flows
            .iter()
            .map(|f| crate::core::rows::SheetRow {
                feature: f.feature.clone(),
                hosts: f.hosts.join(", "),
                categories: f
                    .categories
                    .iter()
                    .map(|c| crate::core::traffic::category_name(*c))
                    .collect::<Vec<_>>()
                    .join(","),
                third_party: f.third_party,
                optional: f.optional,
                enabled: self.extra.check_updates,
                note: "",
            })
            .collect();
        // What a plugin with the network permission may reach (it is handed what the person types).
        if !self.extra.plugin_hosts.is_empty() {
            rows.push(crate::core::rows::SheetRow {
                feature: crate::core::plugins::FEATURE.into(),
                hosts: self.extra.plugin_hosts.join(", "),
                categories: crate::core::traffic::category_name(
                    whinchat_protocol::DataCategory::Messages,
                )
                .to_string(),
                third_party: true,
                optional: true,
                enabled: self.extra.plugins_enabled,
                note: "",
            });
        }
        if let Some(p) = &self.pgp {
            rows.extend(p.sheet_rows());
        }
        // Link previews: a click on "Preview" contacts the page's host (and the picture's), so
        // no fixed host can be listed; the row says so and the connection log has the hosts.
        if self.extra.link_previews_shown {
            rows.push(crate::core::rows::SheetRow {
                feature: crate::core::linkpreview::FEATURE.into(),
                hosts: "*".into(),
                categories: crate::core::traffic::category_name(
                    whinchat_protocol::DataCategory::Messages,
                )
                .to_string(),
                third_party: true,
                optional: true,
                enabled: self.extra.link_previews_enabled,
                note: "",
            });
        }
        // Crash reports: the only flow is the upload of one report, after the person reviewed it
        // and pressed "Send", and only to the address they configured (none by default).
        if !self.extra.crash_reports_host.is_empty() {
            rows.push(crate::core::rows::SheetRow {
                feature: crate::core::crashreport::FEATURE.into(),
                hosts: self.extra.crash_reports_host.clone(),
                categories: crate::core::traffic::category_name(
                    whinchat_protocol::DataCategory::Metadata,
                )
                .to_string(),
                third_party: true,
                optional: true,
                enabled: self.extra.crash_reports_enabled,
                note: "",
            });
        }
        rows.extend(self.extra.ai_sheet.iter().cloned());
        rows
    }
}
