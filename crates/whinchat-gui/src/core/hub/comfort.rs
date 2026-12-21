//! The hub's side of the comfort features (`core::comfort`, `docs/comfort.md`): muting a
//! conversation for a time, marking it as unread, and the emoji used last. The data lives in
//! the settings (`Settings::comfort`); the state gets the keys that are in force. Where the
//! service can do it too (`Capabilities::mute_chats`, `mark_unread`) it is told; the local
//! side works without it and stays the one that counts for this computer's notifications.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::json;
use whinchat_protocol::MuteSetting;

use super::{Inner, lock};
use crate::core::comfort::{Mute, MuteFor};
use crate::core::state::{State, conv_key};
use crate::core::{ComfortCommand, ComfortView};

/// What the service is told for a mute.
fn setting(mute: Option<Mute>) -> MuteSetting {
    match mute {
        None => MuteSetting::Off,
        Some(Mute {
            until_ms: Some(t), ..
        }) => MuteSetting::Until(u64::try_from(t).unwrap_or(0)),
        Some(_) => MuteSetting::Forever,
    }
}

impl Inner {
    /// Hands the keys that are muted now and the ones marked as unread to the state.
    pub(super) fn comfort_apply(&self) {
        let now = self.notify_now_ms();
        let (muted, unread): (HashSet<String>, HashSet<String>) = {
            let saved = lock(&self.saved);
            (
                saved.comfort.muted_keys(now).into_iter().collect(),
                saved.comfort.marked_unread.iter().cloned().collect(),
            )
        };
        self.update(|s| s.set_comfort_marks(muted, unread));
    }

    pub(super) fn comfort_command(self: &Arc<Self>, command: ComfortCommand) {
        match command {
            ComfortCommand::Mute {
                account,
                conversation,
                how,
            } => {
                if let Some(how) = MuteFor::parse(&how) {
                    self.comfort_mute(&account, &conversation, how);
                }
            }
            ComfortCommand::ClearMutes => self.comfort_clear_mutes(),
            ComfortCommand::MarkUnread {
                account,
                conversation,
                unread,
            } => self.comfort_mark(&account, &conversation, unread),
            ComfortCommand::EmojiUsed(emoji) => {
                if lock(&self.saved).comfort.recent_emoji.first() != Some(&emoji) {
                    let mut changed = false;
                    self.save_settings(|s| changed = s.comfort.use_emoji(&emoji));
                    if changed {
                        (self.on_change)();
                    }
                }
            }
        }
    }

    fn comfort_mute(self: &Arc<Self>, account: &str, conversation: &str, how: MuteFor) {
        if !self.read(|s| s.conversation_known(account, conversation)) {
            return;
        }
        let key = conv_key(account, conversation);
        let now = self.notify_now_ms();
        let mut mute = None;
        self.save_settings(|s| mute = s.comfort.mute(&key, how, now));
        self.comfort_apply();
        (self.on_change)();
        // The service is told too where it can hold a mute, and when the mute is taken off.
        self.comfort_tell_service(account, conversation, mute, how != MuteFor::Off);
    }

    /// Tells the service about a mute (or the end of it) in the background; when it took
    /// it, the mute is noted as being there, so that its end is told as well.
    fn comfort_tell_service(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        mute: Option<Mute>,
        was_set: bool,
    ) {
        let Some(caps) = self.read(|s| s.caps_of(account)) else {
            return;
        };
        if !caps.mute_chats || (was_set && mute.is_none()) {
            return;
        }
        let (Some(instance), Some(acct)) =
            (self.instance(account), self.read(|s| s.account_of(account)))
        else {
            return;
        };
        let (inner, key, conv) = (
            self.clone(),
            conv_key(account, conversation),
            conversation.to_string(),
        );
        self.spawn(async move {
            let id = whinchat_protocol::ConversationId(conv);
            if instance.set_muted(&acct, &id, setting(mute)).await.is_ok()
                && let Some(m) = mute
            {
                inner.save_settings(|s| s.comfort.mute_on_service(&key, m.until_ms));
                (inner.on_change)();
            }
        });
    }

    fn comfort_clear_mutes(self: &Arc<Self>) {
        let all: Vec<(String, Mute)> = lock(&self.saved)
            .comfort
            .mutes
            .iter()
            .map(|(k, m)| (k.clone(), *m))
            .collect();
        if all.is_empty() {
            return;
        }
        self.save_settings(|s| s.comfort.mutes.clear());
        self.comfort_apply();
        (self.on_change)();
        for (key, m) in all {
            if m.on_service {
                self.comfort_unmute_service(&key);
            }
        }
    }

    /// Takes a mute back on the service (the mute is gone here already).
    fn comfort_unmute_service(self: &Arc<Self>, key: &str) {
        let Some((account, conversation)) = key.split_once('|') else {
            return;
        };
        self.comfort_tell_service(account, conversation, None, false);
    }

    fn comfort_mark(self: &Arc<Self>, account: &str, conversation: &str, unread: bool) {
        if !self.read(|s| s.conversation_known(account, conversation)) {
            return;
        }
        let key = conv_key(account, conversation);
        self.save_settings(|s| {
            s.comfort.set_marked_unread(&key, unread);
        });
        if !unread {
            // "Mark as read": the count goes, and the service hears that it was read.
            self.update(|s| s.clear_unread(account, conversation));
            self.notify_read(account, conversation);
        }
        self.comfort_apply();
        (self.on_change)();
        let caps = self.read(|s| s.caps_of(account));
        let (Some(instance), Some(acct)) =
            (self.instance(account), self.read(|s| s.account_of(account)))
        else {
            return;
        };
        let conv = whinchat_protocol::ConversationId(conversation.to_string());
        let server = caps.is_some_and(|c| c.mark_unread);
        self.spawn(async move {
            if unread {
                if server {
                    let _ = instance.mark_unread(&acct, &conv, true).await;
                }
            } else {
                let _ = instance.mark_read(&acct, &conv).await;
                if server {
                    let _ = instance.mark_unread(&acct, &conv, false).await;
                }
            }
        });
    }

    /// The conversation was opened (or read elsewhere): its mark as unread goes.
    pub(super) fn comfort_read(self: &Arc<Self>, account: &str, conversation: &str) {
        let key = conv_key(account, conversation);
        if !lock(&self.saved).comfort.marked_unread.contains(&key) {
            return;
        }
        self.save_settings(|s| {
            s.comfort.set_marked_unread(&key, false);
        });
        self.comfort_apply();
        (self.on_change)();
        let server = self
            .read(|s| s.caps_of(account))
            .is_some_and(|c| c.mark_unread);
        if let (true, Some(instance), Some(acct)) = (
            server,
            self.instance(account),
            self.read(|s| s.account_of(account)),
        ) {
            let conv = whinchat_protocol::ConversationId(conversation.to_string());
            self.spawn(async move {
                let _ = instance.mark_unread(&acct, &conv, false).await;
            });
        }
    }

    /// Time passed: a mute that ran out goes (and is taken back on the service when it was
    /// told about it).
    pub(super) fn comfort_tick(self: &Arc<Self>) {
        let now = self.notify_now_ms();
        if !lock(&self.saved).comfort.has_expired(now) {
            return;
        }
        let mut gone = Vec::new();
        self.save_settings(|s| gone = s.comfort.expire(now));
        self.comfort_apply();
        (self.on_change)();
        for (key, m) in gone {
            if m.on_service {
                self.comfort_unmute_service(&key);
            }
        }
    }

    /// An account was removed: its mutes and marks go.
    pub(super) fn comfort_forget_account(self: &Arc<Self>, key: &str) {
        let mut changed = false;
        if lock(&self.saved)
            .comfort
            .mutes
            .keys()
            .any(|k| k.starts_with(&format!("{key}|")))
            || lock(&self.saved)
                .comfort
                .marked_unread
                .iter()
                .any(|k| k.starts_with(&format!("{key}|")))
        {
            self.save_settings(|s| changed = s.comfort.forget_account(key));
        }
        if changed {
            self.comfort_apply();
            (self.on_change)();
        }
    }

    pub(super) fn comfort_view(&self) -> ComfortView {
        let now = self.notify_now_ms();
        let comfort = lock(&self.saved).comfort.clone();
        let mutes: Vec<_> = comfort
            .mutes
            .iter()
            .filter(|(_, m)| m.until_ms.is_none_or(|t| t > now))
            .filter_map(|(key, m)| {
                let (account, conversation) = key.split_once('|')?;
                let (title, account_name, synced) = self.read(|s: &State| {
                    (
                        s.conversation_title(account, conversation)
                            .unwrap_or_else(|| conversation.to_string()),
                        s.account_label(account),
                        s.caps_of(account).is_some_and(|c| c.mute_chats),
                    )
                });
                Some(
                    json!({"key": key, "account": account, "conversation": conversation,
                    "title": title, "accountName": account_name, "untilMs": m.until_ms.unwrap_or(0),
                    "service": synced}),
                )
            })
            .collect();
        ComfortView {
            recent_emoji_json: json!(comfort.recent_emoji).to_string(),
            mutes_json: json!(mutes).to_string(),
        }
    }
}
