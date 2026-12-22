//! The hub's side of the network settings (own authorities, proxy).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use whinchat_protocol::secrets::SecretStore;
use whinchat_tls::netconf::{PROXY_SECRET_KEY, ProxyMode};

use super::{Command, Inner, lock};
use crate::core::netconf::{self, ProxyInput, Saved, Store};

/// What the hub keeps of the network settings.
pub(super) struct Net {
    pub store: Option<Store>,
    pub saved: std::sync::Mutex<Saved>,
    pub error: std::sync::Mutex<String>,
    pub secrets: Option<Arc<dyn SecretStore>>,
}

impl Net {
    pub fn open(settings: Option<&std::path::Path>, secrets: Option<Arc<dyn SecretStore>>) -> Self {
        let store = settings.map(Store::beside);
        let saved = store.as_ref().map_or_default(Store::load);
        Self {
            store,
            saved: std::sync::Mutex::new(saved),
            error: std::sync::Mutex::new(String::new()),
            secrets,
        }
    }
}

impl Inner {
    /// The network page of a run that has no settings file: the defaults and how the paths
    /// are routed under them. Nothing is stored, applied or restarted.
    fn net_publish_defaults(&self) {
        let saved = Saved::default();
        let mut conf = netconf::conf_of(&saved, Default::default(), false);
        conf.require_proxy = self.policy.proxy_required();
        let env = netconf::env_proxy_shown(&|n| std::env::var(n).ok());
        let proxy = if env.is_empty() { "off" } else { "environment" };
        let paths = whinchat_plugin_net::Egress::new(conf, None, Vec::new()).statuses();
        let paths: Vec<(&str, &str)> = paths.iter().map(|(id, s)| (*id, s.key())).collect();
        self.update(|s| {
            s.set_net_json(
                netconf::view_json(&saved, false, "", &env, &paths),
                0,
                proxy,
            );
        });
    }

    /// Hands the settings to this process's clients and to the hosts; `restart` makes
    /// running hosts start again with them.
    pub(super) fn net_apply(self: &Arc<Self>, restart: bool) {
        let Some(store) = &self.net.store else {
            // A run without files (the demo): nothing is applied or restarted, but the page
            // still says how each path is routed with the defaults.
            self.net_publish_defaults();
            return;
        };
        let saved = lock(&self.net.saved).clone();
        let roots = store.roots(&saved);
        let has = !saved.user.is_empty() && netconf::has_password(self.net.secrets.as_ref());
        let mut conf = netconf::conf_of(&saved, roots, has);
        // The policy: no direct connection from the paths with their own connections.
        conf.require_proxy = self.policy.proxy_required();
        let credentials = matches!(conf.proxy, ProxyMode::Manual { auth: true, .. })
            .then(|| {
                self.net
                    .secrets
                    .as_ref()
                    .and_then(|s| s.get(PROXY_SECRET_KEY).ok().flatten())
                    .map(whinchat_protocol::secrets::SecretValue::into_string)
            })
            .flatten();
        netconf::set_current(&conf, credentials);
        let mut options = BTreeMap::new();
        conf.to_options(&mut options);
        // The policy's deny list, for what a host connects to by itself (calls' signaling).
        let deny = self.policy.deny_hosts();
        if !deny.is_empty() {
            options.insert(
                whinchat_tls::netconf::OPT_DENY_HOSTS.into(),
                deny.join(","),
            );
        }
        for control in self.controls.values() {
            control.set_extra_options(&options);
        }
        if restart {
            for key in self.read(crate::core::state::State::keys) {
                self.restart_process(&key);
            }
        }
        let env = netconf::env_proxy_shown(&|n| std::env::var(n).ok());
        let error = lock(&self.net.error).clone();
        let proxy = match &conf.proxy {
            ProxyMode::System if env.is_empty() => "off",
            ProxyMode::System => "environment",
            ProxyMode::Direct => "off",
            ProxyMode::Blocked => "blocked",
            ProxyMode::Manual { .. } => "manual",
        };
        let paths = whinchat_plugin_net::Egress::new(conf.clone(), None, Vec::new()).statuses();
        let paths: Vec<(&str, &str)> = paths.iter().map(|(id, s)| (*id, s.key())).collect();
        let authorities = conf.extra_roots.len();
        self.update(|s| {
            s.set_net_json(
                netconf::view_json(&saved, has, &error, &env, &paths),
                authorities,
                proxy,
            );
        });
    }

    /// After the wipe of the local data: the settings are the defaults again, the
    /// proxy credentials are gone from the keyring.
    pub(super) fn net_forget(self: &Arc<Self>) {
        *lock(&self.net.saved) = Saved::default();
        *lock(&self.net.error) = String::new();
        if let Some(s) = &self.net.secrets {
            let _ = s.delete(PROXY_SECRET_KEY);
        }
        self.net_apply(false);
    }

    fn net_fail(self: &Arc<Self>, key: &str) {
        *lock(&self.net.error) = key.to_string();
        self.net_apply(false);
    }

    pub(super) fn net_command(self: &Arc<Self>, c: Command) {
        let Some(store) = &self.net.store else { return };
        *lock(&self.net.error) = String::new();
        let mut saved = lock(&self.net.saved).clone();
        let result = match c {
            Command::SetProxy {
                mode,
                url,
                user,
                password,
                no_proxy,
            } => netconf::set_proxy(
                store,
                self.net.secrets.as_ref(),
                &mut saved,
                &ProxyInput {
                    mode,
                    url,
                    user,
                    password: password.0.clone(),
                    no_proxy,
                },
            ),
            Command::AddCaFile(path) => {
                let path = PathBuf::from(path.strip_prefix("file://").unwrap_or(&path));
                store.add_ca(&mut saved, &path).and_then(|_| {
                    store
                        .save(&saved)
                        .map_err(|_| netconf::Refused("net-error-write"))
                })
            }
            Command::RemoveCa(fp) => {
                store.remove_ca(&mut saved, &fp);
                store
                    .save(&saved)
                    .map_err(|_| netconf::Refused("net-error-write"))
            }
            _ => return,
        };
        match result {
            Ok(()) => {
                *lock(&self.net.saved) = saved;
                self.net_apply(true);
            }
            Err(netconf::Refused(key)) => self.net_fail(key),
        }
    }
}
