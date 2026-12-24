//! What the person does with pinned messages and threads, and what the service tells about
//! them. Every call looks at the capability of the account again.

use std::sync::Arc;

use serde_json::json;
use whinchat_protocol::{ConversationId, Event, Message, MessageId};

use super::super::{Inner, lock};
use crate::core::convo::mentions::snippet_of;
use crate::core::state::{conv_key, now_ms};
use crate::core::{mention, state::State};

/// How many conversations keep their pinned messages in memory (the ones shown now).
const MAX_WATCHED: usize = 8;

/// One pinned message as the bar shows it.
#[derive(Debug, Clone)]
pub(in crate::core::hub) struct PinRow {
    id: String,
    sender: String,
    preview: String,
    sent_ms: i64,
}

impl PinRow {
    fn of(m: &Message) -> Self {
        Self {
            id: m.id.0.clone(),
            sender: m.sender.name.clone(),
            preview: if m.text.is_empty() && !m.attachments.is_empty() {
                m.attachments.join(", ")
            } else {
                snippet_of(&m.text)
            },
            sent_ms: m.sent_at_ms.filter(|t| *t > 0).unwrap_or_else(now_ms),
        }
    }
}

/// The pinned messages of the conversations that are shown, oldest watched first.
#[derive(Debug, Default)]
pub(in crate::core::hub) struct Pins {
    watched: Vec<(String, Vec<PinRow>)>,
}

impl Pins {
    fn watch(&mut self, key: &str) {
        if self.watched.iter().any(|(k, _)| k == key) {
            return;
        }
        if self.watched.len() >= MAX_WATCHED {
            self.watched.remove(0);
        }
        self.watched.push((key.to_string(), Vec::new()));
    }

    fn set(&mut self, key: &str, rows: Vec<PinRow>) -> bool {
        match self.watched.iter_mut().find(|(k, _)| k == key) {
            Some((_, old)) => {
                *old = rows;
                true
            }
            None => false,
        }
    }

    pub(in crate::core::hub) fn forget_account(&mut self, account: &str) {
        let prefix = conv_key(account, "");
        self.watched.retain(|(k, _)| !k.starts_with(&prefix));
    }

    pub(in crate::core::hub) fn clear(&mut self) {
        self.watched.clear();
    }

    /// `{"<account>|<conversation>": [{id, sender, preview, sentAtMs}]}`.
    pub(in crate::core::hub) fn json(&self) -> String {
        let mut map = serde_json::Map::new();
        for (k, rows) in &self.watched {
            map.insert(
                k.clone(),
                json!(
                    rows.iter()
                        .map(|r| json!({
                            "id": r.id, "sender": r.sender, "preview": r.preview,
                            "sentAtMs": r.sent_ms,
                        }))
                        .collect::<Vec<_>>()
                ),
            );
        }
        serde_json::Value::Object(map).to_string()
    }
}

impl Inner {
    /// The backend of an account that may be talked to and whether it offers `feature`.
    pub(in crate::core::hub) fn convo_backend(
        &self,
        account: &str,
        feature: impl Fn(&whinchat_protocol::Capabilities) -> bool,
    ) -> Option<(
        Arc<dyn whinchat_protocol::Backend>,
        whinchat_protocol::AccountId,
    )> {
        let usable = self.read(|s| s.account_usable(account));
        let caps = self.read(|s| s.caps_of(account))?;
        if !usable || !feature(&caps) {
            return None;
        }
        Some((
            self.instance(account)?,
            self.read(|s| s.account_of(account))?,
        ))
    }

    /// Fetches the pinned messages of a conversation and keeps them for the bar. A backend that
    /// cannot list them leaves the bar empty.
    pub(in crate::core::hub) fn convo_pins_load(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
    ) {
        let key = conv_key(account, conversation);
        let Some((instance, acct)) = self.convo_backend(account, |c| c.pins) else {
            if lock(&self.convo.pins).set(&key, Vec::new()) {
                self.convo_changed();
            }
            return;
        };
        lock(&self.convo.pins).watch(&key);
        let (inner, conv) = (self.clone(), ConversationId(conversation.to_string()));
        self.spawn(async move {
            let rows = match instance.list_pinned(&acct, &conv).await {
                Ok(list) => list.iter().map(PinRow::of).collect(),
                Err(_) => Vec::new(),
            };
            if lock(&inner.convo.pins).set(&key, rows) {
                inner.convo_changed();
            }
        });
    }

    pub(in crate::core::hub) fn convo_pin(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        message: &str,
        pin: bool,
    ) {
        let Some((instance, acct)) = self.convo_backend(account, |c| c.pins) else {
            return;
        };
        let (inner, account, conv, id) = (
            self.clone(),
            account.to_string(),
            ConversationId(conversation.to_string()),
            MessageId(message.to_string()),
        );
        self.spawn(async move {
            let result = if pin {
                instance.pin_message(&acct, &conv, &id).await
            } else {
                instance.unpin_message(&acct, &conv, &id).await
            };
            match result {
                Ok(()) => inner.convo_pins_load(&account, &conv.0),
                Err(e) => inner.update(|s| s.set_error(e.kind())),
            }
        });
    }

    /// The service told that the pins of a conversation changed.
    pub(in crate::core::hub) fn convo_pins_event(self: &Arc<Self>, key: &str, event: &Event) {
        if let Event::PinsChanged { conversation, .. } = event
            && lock(&self.convo.pins)
                .watched
                .iter()
                .any(|(k, _)| *k == conv_key(key, &conversation.0))
        {
            self.convo_pins_load(key, &conversation.0);
        }
    }

    pub(in crate::core::hub) fn convo_thread_open(
        &self,
        account: &str,
        conversation: &str,
        root: &str,
    ) {
        if root.is_empty() || self.convo_backend(account, |c| c.threads).is_none() {
            return;
        }
        *lock(&self.convo.thread) = Some((
            account.to_string(),
            conversation.to_string(),
            root.to_string(),
        ));
        self.convo_changed();
    }

    pub(in crate::core::hub) fn convo_thread_close(&self) {
        if lock(&self.convo.thread).take().is_some() {
            self.convo_changed();
        }
    }

    /// The thread panel's JSON (`""` while it is closed, or while its conversation is not
    /// shown: an answer typed there could not be sent and would be lost).
    pub(in crate::core::hub) fn convo_thread_view(&self) -> String {
        let open = lock(&self.convo.thread).clone();
        open.map_or_else(String::new, |(a, c, r)| {
            self.read(|s: &State| {
                if s.convo_shown(&a, &c).is_some() {
                    s.convo_thread_json(&a, &c, &r)
                } else {
                    String::new()
                }
            })
        })
    }

    /// Sends a message as an answer in the thread of `root`. A backend without threads gets a
    /// plain quote of the root instead, so the answer is not lost.
    pub(in crate::core::hub) fn convo_send_in_thread(
        self: &Arc<Self>,
        account: &str,
        conversation: &str,
        root: &str,
        text: &str,
        picked_json: &str,
    ) {
        if root.is_empty() {
            return;
        }
        let Some((instance, acct)) = self.convo_backend(account, |c| c.threads) else {
            return self.send_rich(account, conversation, text, root, picked_json);
        };
        let mentions = if self
            .read(|s| s.caps_of(account))
            .is_some_and(|c| c.mentions)
        {
            mention::resolve(text, &mention::parse_picked(picked_json))
        } else {
            Vec::new()
        };
        let Some(job) =
            self.update(|s| s.begin_send_with(account, conversation, text, None, &mentions))
        else {
            return;
        };
        self.update(|s| s.convo_mark_thread(&job.local_id, root));
        let (inner, root) = (self.clone(), MessageId(root.to_string()));
        self.spawn(async move {
            let key = conv_key(&job.account_key, &job.conversation.0);
            let outgoing = match inner.pgp_outgoing(&key, job.outgoing()).await {
                Ok(o) => o,
                Err(reason) => return inner.pgp_send_failed(&job.local_id, reason),
            };
            let result = match inner.wait_for_process(&job.account_key).await {
                Ok(()) => instance
                    .send_in_thread(&acct, &job.conversation, &root, &outgoing)
                    .await
                    .map_err(|e| e.kind()),
                Err(kind) => Err(kind),
            };
            inner.update(|s| s.finish_send(&job.local_id, result));
        });
    }
}
