//! The hub's side of the comfort features (`core::comfort`, `docs/comfort.md`): muting a
//! conversation for a time, marking it as unread, and the emoji used last. The data lives in
//! the settings (`Settings::comfort`); the state gets the keys that are in force. Where the
//! service can do it too (`Capabilities::mute_chats`, `mark_unread`) it is told; the local
//! side works without it and stays the one that counts for this computer's notifications.

use std::collections::{BTreeMap, HashSet};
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
                saved
                    .comfort
                    .muted_keys(now)
                    .into_iter()
                    .collect::<HashSet<String>>(),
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
            ComfortCommand::MarkAllRead {
                account,
                area,
                space,
            } => {
                let targets = self.read(|s| s.read_targets(&account, &area, &space));
                self.comfort_mark_all_read(&targets);
            }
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
        // Lifting a mute works for a conversation that is gone or not loaded yet.
        if how != MuteFor::Off && !self.read(|s| s.conversation_known(account, conversation)) {
            return;
        }
        let key = conv_key(account, conversation);
        let now = self.notify_now_ms();
        let mut mute = None;
        self.save_settings(|s| mute = s.comfort.mute(&key, how, now));
        self.comfort_apply();
        (self.on_change)();
        // The service is told too where it can hold a mute, and when the mute is taken off.
        // A mute that did not fit into the list is not told.
        if how == MuteFor::Off || mute.is_some() {
            self.comfort_tell_service(account, conversation, false);
        }
    }

    /// Tells the service about the mute of a conversation (or the end of it) in the background;
    /// when it took it, the mute is noted as being there, so that its end is told as well, and
    /// a released one is dropped for good. The calls of a conversation run one after the other
    /// and each sends what is wanted when its turn comes, so the last choice wins. A call that
    /// cannot be made now (no connection, the account is not up) leaves the note: the tick tries
    /// again. `from_tick` skips the call while another one of the conversation is under way.
    fn comfort_tell_service(self: &Arc<Self>, account: &str, conversation: &str, from_tick: bool) {
        let Some(caps) = self.read(|s| s.caps_of(account)) else {
            return;
        };
        if !caps.mute_chats {
            return;
        }
        let (Some(instance), Some(acct)) =
            (self.instance(account), self.read(|s| s.account_of(account)))
        else {
            return;
        };
        let key = conv_key(account, conversation);
        let gate = self.gate(&format!("mute|{key}"));
        if from_tick && gate.try_lock().is_err() {
            return;
        }
        let (inner, conv) = (self.clone(), conversation.to_string());
        self.spawn(async move {
            let _turn = gate.lock().await;
            let now = inner.notify_now_ms();
            let mute = lock(&inner.saved)
                .comfort
                .mutes
                .get(&key)
                .copied()
                .filter(|m| m.until_ms.is_none_or(|t| t > now));
            let id = whinchat_protocol::ConversationId(conv);
            if instance.set_muted(&acct, &id, setting(mute)).await.is_ok() {
                inner.save_settings(|s| match mute {
                    Some(m) => s.comfort.mute_on_service(&key, m.until_ms),
                    None => s.comfort.service_released(&key, now),
                });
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
        self.save_settings(|s| s.comfort.release_all());
        self.comfort_apply();
        (self.on_change)();
        for (key, m) in all {
            if m.on_service {
                self.comfort_unmute_service(&key, false);
            }
        }
    }

    /// Takes a mute back on the service (the mute is over here already).
    fn comfort_unmute_service(self: &Arc<Self>, key: &str, from_tick: bool) {
        let Some((account, conversation)) = key.split_once('|') else {
            return;
        };
        self.comfort_tell_service(account, conversation, from_tick);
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

    /// "Mark all as read" (confirmed in the window): the counts and marks of these conversations
    /// go with one write of the settings, and each service hears of its conversations one
    /// after the other with the same call as "Mark as read". Whether a read receipt goes out
    /// is the backend's decision (`Backend::mark_read`).
    fn comfort_mark_all_read(self: &Arc<Self>, targets: &[(String, String)]) {
        if targets.is_empty() {
            return;
        }
        let marked: HashSet<String> = {
            let saved = lock(&self.saved);
            targets
                .iter()
                .map(|(a, c)| conv_key(a, c))
                .filter(|k| saved.comfort.marked_unread.contains(k))
                .collect()
        };
        if !marked.is_empty() {
            self.save_settings(|s| {
                for key in &marked {
                    s.comfort.set_marked_unread(key, false);
                }
            });
        }
        self.update(|s| {
            for (a, c) in targets {
                s.clear_unread(a, c);
            }
        });
        for (a, c) in targets {
            self.notify_read(a, c);
        }
        self.comfort_apply();
        (self.on_change)();
        let mut by_account: BTreeMap<&str, Vec<(String, bool)>> = BTreeMap::new();
        for (a, c) in targets {
            let was_marked = marked.contains(&conv_key(a, c));
            by_account
                .entry(a.as_str())
                .or_default()
                .push((c.clone(), was_marked));
        }
        for (account, list) in by_account {
            let server = self
                .read(|s| s.caps_of(account))
                .is_some_and(|c| c.mark_unread);
            let (Some(instance), Some(acct)) =
                (self.instance(account), self.read(|s| s.account_of(account)))
            else {
                continue;
            };
            self.spawn(async move {
                for (conv, was_marked) in list {
                    let conv = whinchat_protocol::ConversationId(conv);
                    let _ = instance.mark_read(&acct, &conv).await;
                    if server && was_marked {
                        let _ = instance.mark_unread(&acct, &conv, false).await;
                    }
                }
            });
        }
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

    /// Time passed: a mute that ran out goes. One the service holds stays noted until the
    /// service has taken it back; every tick tries again for those (the account may not be up
    /// yet, or offline).
    pub(super) fn comfort_tick(self: &Arc<Self>) {
        let now = self.notify_now_ms();
        let (expired, muted, pending) = {
            let saved = lock(&self.saved);
            (
                saved.comfort.has_expired(now),
                saved.comfort.muted_keys(now).into_iter().collect(),
                saved.comfort.pending_release(now),
            )
        };
        if expired {
            self.save_settings(|s| s.comfort.expire(now));
        }
        // Also when the end of a mute the service holds came: it stays noted, but is not muted.
        if expired || !self.read(|s| s.comfort_muted_is(&muted)) {
            self.comfort_apply();
            (self.on_change)();
        }
        for key in pending {
            self.comfort_unmute_service(&key, true);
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
        // The titles of the muted conversations are not shown while the panic lock is on.
        if self.is_locked() {
            return ComfortView {
                recent_emoji_json: "[]".to_string(),
                mutes_json: "[]".to_string(),
            };
        }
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
