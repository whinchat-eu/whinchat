//! The organisation's policy inside the hub: the gate every command passes,
//! and what the policy fixes at start and after an import.

use std::sync::Arc;

use whinchat_policy::Denied;
use whinchat_tls::route::TELEGRAM_APPLIES_PROXY;

use super::{Command, Inner, Settings, update};
use crate::core::SsoCommand;

/// `settings` as shown: what the policy fixes replaces the person's choice.
pub(super) fn shown(p: &whinchat_policy::PolicyView, settings: &Settings) -> Settings {
    let mut s = settings.clone();
    s.require_quantum_safe = p.effective("require_quantum_safe", s.require_quantum_safe);
    s.load_external_on_click = p.effective("load_external_on_click", s.load_external_on_click);
    s.notification_hide_content =
        p.effective("notification_hide_content", s.notification_hide_content);
    s.calls_hide_ip = p.effective("calls_hide_ip", s.calls_hide_ip);
    s
}

impl Inner {
    /// Whether the policy lets `command` through. The interface also shows
    /// fixed settings as disabled; this is what holds when it does not.
    pub(super) fn policy_gate(&self, command: &Command) -> Result<(), Denied> {
        let p = &self.policy;
        let app_sheet = |account: &str| account == super::super::state::APP_SHEET;
        match command {
            Command::SetRequireQuantumSafe(on) => p.check_setting("require_quantum_safe", *on),
            Command::SetLoadExternalOnClick(on) => p.check_setting("load_external_on_click", *on),
            Command::SetNotificationHideContent(on) => {
                p.check_setting("notification_hide_content", *on)
            }
            Command::SetCallsHideIp(on) => p.check_setting("calls_hide_ip", *on),
            Command::SetCheckUpdates(on) => p.check_setting("check_updates", *on),
            Command::SetFeatureEnabled {
                account,
                feature,
                enabled,
            } if app_sheet(account) && feature == update::FEATURE => {
                p.check_setting("check_updates", *enabled)
            }
            Command::SetFeatureEnabled {
                account,
                feature,
                enabled,
            } if app_sheet(account) && feature == super::super::plugins::FEATURE => {
                p.check_setting("plugins_enabled", *enabled)
            }
            Command::SetPluginsEnabled(on) => p.check_setting("plugins_enabled", *on),
            Command::GrantPlugin { .. }
            | Command::TestPlugin(_)
            | Command::SetPluginEnabled { on: true, .. } => p.check_plugins(),
            Command::BeginSignIn {
                backend, server, ..
            }
            | Command::BeginPasswordSignIn {
                backend, server, ..
            } => p
                .check_account(backend, Some(server), true)
                .and_then(|()| p.check_transport_proxy(backend, TELEGRAM_APPLIES_PROXY)),
            Command::Sso(
                SsoCommand::Discover { backend, server }
                | SsoCommand::Begin {
                    backend, server, ..
                },
            ) => p.check_account(backend, Some(server), true),
            Command::BeginStepwiseSignIn { backend } => p
                .check_account(backend, None, true)
                .and_then(|()| p.check_transport_proxy(backend, TELEGRAM_APPLIES_PROXY)),
            _ => Ok(()),
        }
    }

    /// Shows why a command was refused.
    pub(super) fn policy_denied(&self, why: &Denied) {
        tracing::info!(target: "whinchat::policy", "refused by the organisation's policy: {why:?}");
        self.update(|s| s.set_policy_error(why.text_key()));
    }

    /// What a start has to apply once the state exists: the page's JSON, no
    /// plugins while forbidden, the forced update check.
    pub(super) fn apply_policy_at_start(self: &Arc<Self>) {
        self.update(|s| s.set_policy_json(super::super::policy::view_json(&self.policy)));
        if let Some(p) = &self.plugins {
            p.set_forbidden(!self.policy.plugins_allowed());
            if let Some(on) = self.policy.forced("plugins_enabled")
                && p.enabled() != on
            {
                let _ = p.set_enabled(on);
            }
        }
        if let Some(on) = self.policy.forced("check_updates")
            && super::lock(&self.update_stored).enabled != on
        {
            self.set_check_updates(on);
        }
    }
}
