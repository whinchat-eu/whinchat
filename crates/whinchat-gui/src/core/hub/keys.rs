//! The hub's side of the keys of end-to-end encryption: verifying other
//! people, the people of a conversation with the state of their keys, and the
//! opt-in key backup.
//!
//! Nothing here starts on its own: a verification begins when the person asks
//! (or when someone else asks and the person answers), the key backup only
//! when the person sets it up. The recovery key is kept in the state until the
//! interface takes it, once; it is never logged, never put into a JSON text.

use std::sync::Arc;

use whinchat_protocol::{AccountId, ConversationId, ErrorKind, RecoveryKey, VerificationInfo};

use super::{Busy, Core, Inner};
use crate::core::state::State;
use crate::core::{KeyCommand, Password};

impl Core {
    /// The recovery key of a backup that was just set up, once: the state
    /// does not keep it after this call. `""` when none waits.
    pub fn take_recovery_key(&self, account: &str) -> String {
        self.inner
            .update(|s| s.kb_take_key(account))
            .map_or_else(String::new, |k| k.expose().to_string())
    }
}

impl Inner {
    pub(super) fn keys_command(self: &Arc<Self>, c: KeyCommand) {
        match c {
            KeyCommand::StartPersonVerification { account, person } => {
                self.start_person_verification(&account, &person);
            }
            KeyCommand::LoadMembers {
                account,
                conversation,
            } => self.load_members(&account, &conversation),
            KeyCommand::CloseMembers => self.update(State::members_close),
            KeyCommand::RefreshBackup(account) => self.refresh_key_backup(&account),
            KeyCommand::EnableBackup(account) => self.enable_key_backup(&account),
            KeyCommand::RestoreBackup { account, key } => self.restore_key_backup(&account, key),
            KeyCommand::CloseBackup => self.update(State::kb_close),
        }
    }

    /// An event of a verification: the dialog follows it; a request someone
    /// else made is announced; a person who got verified refreshes the list.
    pub(super) fn verification_event(self: &Arc<Self>, key: &str, info: &VerificationInfo) {
        if let Some(person) = self.update(|s| s.verify_event(key, info)) {
            self.notify_verification(key, &person);
        }
        if matches!(info.state, whinchat_protocol::VerificationState::Done)
            && let Some((account, conversation)) = self.read(|s| s.members_reload_wanted(key))
        {
            self.load_members(&account, &conversation);
        }
    }

    /// The instance and the account of `key`, when the backend has the
    /// capability `ok` asks for.
    fn keyed(
        &self,
        key: &str,
        ok: impl Fn(&whinchat_protocol::Capabilities) -> bool,
    ) -> Option<(Arc<dyn whinchat_protocol::Backend>, AccountId)> {
        let usable = self.read(|s| s.account_usable(key) && s.caps_of(key).is_some_and(|c| ok(&c)));
        let account = self.read(|s| s.account_of(key))?;
        usable.then_some((self.instance(key)?, account))
    }

    fn start_person_verification(self: &Arc<Self>, key: &str, person: &str) {
        let Some((instance, account)) = self.keyed(key, |c| c.device_verification) else {
            return;
        };
        let own = person == account.0;
        if person.is_empty() || !self.update(|s| s.verify_begin(key, if own { "" } else { person }))
        {
            return;
        }
        let (inner, with) = (self.clone(), AccountId(person.to_string()));
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            match instance.start_verification(&account, &with).await {
                Ok(id) => inner.update(|s| s.verify_started(id)),
                Err(e) => inner.update(|s| s.verify_failed(e.kind())),
            }
        });
    }

    fn load_members(self: &Arc<Self>, key: &str, conversation: &str) {
        let Some((instance, account)) = self.keyed(key, |c| c.device_verification) else {
            self.update(|s| {
                let seq = s.members_begin(key, conversation);
                s.members_loaded(seq, Err(ErrorKind::Unsupported));
            });
            return;
        };
        let seq = self.update(|s| s.members_begin(key, conversation));
        let (inner, conversation) = (self.clone(), ConversationId(conversation.to_string()));
        self.spawn(async move {
            let result = instance
                .list_members_cut(&account, &conversation)
                .await
                .map_err(|e| e.kind());
            inner.update(|s| s.members_loaded(seq, result));
        });
    }

    fn refresh_key_backup(self: &Arc<Self>, key: &str) {
        let Some((instance, account)) = self.keyed(key, |c| c.key_backup) else {
            return;
        };
        if !self.update(|s| s.kb_begin(key, "checking")) {
            return;
        }
        let (inner, key) = (self.clone(), key.to_string());
        self.spawn(async move {
            match instance.key_backup_state(&account).await {
                Ok(state) => inner.update(|s| s.kb_state_known(&key, state)),
                Err(e) => inner.update(|s| s.kb_failed(&key, e.kind())),
            }
            inner.update(|s| s.kb_done(&key));
        });
    }

    fn enable_key_backup(self: &Arc<Self>, key: &str) {
        let Some((instance, account)) = self.keyed(key, |c| c.key_backup) else {
            return;
        };
        if !self.update(|s| s.kb_begin(key, "enabling")) {
            return;
        }
        let (inner, key) = (self.clone(), key.to_string());
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            match instance.enable_key_backup(&account).await {
                Ok(recovery) => inner.update(|s| s.kb_key_ready(&key, recovery)),
                Err(e) => inner.update(|s| s.kb_failed(&key, e.kind())),
            }
            inner.update(|s| s.kb_done(&key));
        });
    }

    fn restore_key_backup(self: &Arc<Self>, key: &str, typed: Password) {
        let mut typed = typed;
        // The typed text moves into a value that erases itself.
        let recovery = RecoveryKey::new(std::mem::take(&mut typed.0));
        let Some((instance, account)) = self.keyed(key, |c| c.key_backup) else {
            return;
        };
        if !self.update(|s| s.kb_begin(key, "restoring")) {
            return;
        }
        let (inner, key) = (self.clone(), key.to_string());
        self.spawn(async move {
            let _busy = Busy::new(&inner);
            match instance.restore_key_backup(&account, &recovery).await {
                Ok(()) => {
                    inner.update(|s| s.kb_restored(&key));
                    if let Ok(state) = instance.key_backup_state(&account).await {
                        inner.update(|s| s.kb_state_known(&key, state));
                    }
                }
                Err(e) => inner.update(|s| s.kb_failed(&key, e.kind())),
            }
            drop(recovery);
            inner.update(|s| s.kb_done(&key));
        });
    }
}
