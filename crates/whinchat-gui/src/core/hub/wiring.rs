//! Where the features meet: what the panic lock does to the stores of the other features, the key
//! rotation that follows an unlock, and what the organisation's policy switches off in them.
//! Each store keeps its own rules; this file only calls them.

use std::sync::{Arc, Weak};

use super::Inner;
use crate::core::{AiCommand, LockEvent};

impl Inner {
    /// The lock hook and the rotator of the panic lock, and the switches of the policy. Called
    /// once, when the core starts.
    pub(super) fn wire_features(self: &Arc<Self>) {
        let weak: Weak<Self> = Arc::downgrade(self);
        self.privlock.add_hook(Arc::new({
            let weak = weak.clone();
            move |event| {
                let Some(inner) = weak.upgrade() else { return };
                match event {
                    LockEvent::Locked => inner.features_lock(),
                    LockEvent::Unlocked => inner.features_unlock(),
                }
            }
        }));
        self.privlock.set_rotator(Arc::new(move || {
            weak.upgrade()
                .is_some_and(|inner| inner.rotate_all_blocking())
        }));
        // What the organisation forbids.
        self.pgp
            .set_network_forbidden(!self.policy.pgp_network_allowed());
        self.mls.set_rule(if !self.policy.mls_allowed() {
            crate::core::mls::Rule::Forbidden
        } else if self.policy.mls_required() {
            crate::core::mls::Rule::Required
        } else {
            crate::core::mls::Rule::Free
        });
        if let Some(service) = &self.crash_reports {
            service.set_policy_locked(!self.policy.crash_reports_allowed());
        }
        self.ai_set_forbidden(!self.policy.ai_allowed());
    }

    /// The policy's `require_proxy` and `deny_hosts` for every path that connects
    /// (`Egress::current`). Called before anything can connect (the link previews, the plugins).
    pub(super) fn wire_network_rules(&self) {
        whinchat_plugin_net::egress::set_rules(whinchat_plugin_net::Rules {
            require_proxy: self.policy.proxy_required(),
            deny_hosts: self.policy.deny_hosts(),
        });
    }

    /// The lock is on: keys and decrypted data of the other stores leave the memory.
    fn features_lock(self: &Arc<Self>) {
        self.contacts.lock_keys();
        self.quick.store.lock_keys();
        self.sched.store.forget_memory();
        self.rules_forget_samples();
        self.pgp.lock_keys();
        self.convo_clear();
        self.ai_command(AiCommand::Forget);
    }

    /// The lock was lifted: the stores read their files again.
    fn features_unlock(self: &Arc<Self>) {
        self.contacts.unlock();
        self.quick.store.unlock();
        self.sched.store.reload();
        self.pgp.unlock_keys();
        self.convo_load_cached();
    }
}
