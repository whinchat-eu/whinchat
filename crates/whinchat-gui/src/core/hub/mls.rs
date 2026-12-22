//! The hub's side of the MLS sessions (`docs/mls.md`): encrypting what goes out, sending the
//! session's own messages (invitation, acceptance, key renewal, end), and the view for QML.

use std::sync::Arc;

use serde_json::{Value, json};
use whinchat_protocol::ConversationId;

use super::Inner;
use crate::core::mls::{Mls, Plan};
use crate::core::state::{State, conv_key};

/// What the person does with a conversation's session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Accept,
    Decline,
    End,
}

impl Action {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "start" | "rebuild" => Self::Start,
            "accept" => Self::Accept,
            "decline" => Self::Decline,
            "end" => Self::End,
            _ => return None,
        })
    }
}

impl Inner {
    /// The MLS form of an outgoing text: `None` when the conversation has no session (the
    /// `OpenPGP` rules apply then), else the wire text or why nothing may be sent.
    pub(super) async fn mls_wire_text(
        &self,
        key: &str,
        text: &str,
    ) -> Option<Result<String, &'static str>> {
        match self.mls.plan(key) {
            Plan::Plain => None,
            Plan::Refuse(reason) => Some(Err(reason)),
            Plan::Encrypt => {
                // The key renewal goes first, when it is this side's turn (`docs/mls.md`).
                if let Some(commit) = self.mls.renewal(key) {
                    let sent = self.mls_send_raw(key, &commit).await;
                    self.mls.renewal_done(key, sent);
                }
                Some(self.mls.encrypt(key, text))
            }
        }
    }

    /// Sends a text exactly as given (the session's own messages are already wire text).
    async fn mls_send_raw(&self, key: &str, text: &str) -> bool {
        let Some((account, conversation)) = key.split_once('|') else {
            return false;
        };
        let (Some(instance), Some(acct)) =
            (self.instance(account), self.read(|s| s.account_of(account)))
        else {
            return false;
        };
        if self.wait_for_process(account).await.is_err() {
            return false;
        }
        instance
            .send_message(&acct, &ConversationId(conversation.to_string()), text)
            .await
            .is_ok()
    }

    pub(super) fn mls_action(self: &Arc<Self>, account: &str, conversation: &str, action: Action) {
        let key = conv_key(account, conversation);
        if action != Action::End && !self.read(|s| s.mls_eligible(account, conversation)) {
            return self.update(|s| s.set_error_key("error-mls-not-here"));
        }
        let made = match action {
            Action::Start => self.mls.start(&key),
            Action::Accept => self.mls.accept(&key),
            Action::Decline => self.mls.decline(&key),
            Action::End => self.mls.end(&key),
        };
        let text = match made {
            Ok(t) => t,
            Err(reason) => return self.update(|s| s.set_error_key(reason)),
        };
        let inner = self.clone();
        self.spawn(async move {
            if !inner.mls_send_raw(&key, &text).await {
                // An acceptance that did not go out leaves no half session behind.
                if action == Action::Accept {
                    inner.mls.action_failed(&key);
                }
                inner.update(|s| s.set_error_key("error-mls-send"));
            }
        });
    }
}

impl super::Core {
    pub fn mls(&self) -> Arc<Mls> {
        self.inner.mls.clone()
    }

    pub fn mls_action(&self, account: &str, conversation: &str, action: &str) {
        if let Some(a) = Action::parse(action) {
            self.inner.mls_action(account, conversation, a);
        }
    }

    /// Demo only: whether the open conversation's history has come (`State::mls_demo_ready`).
    pub fn mls_demo_ready(&self) -> bool {
        self.inner.read(State::mls_demo_ready)
    }

    /// Demo only (`WHINCHAT_DEMO_MLS=1 whinchat --demo`): the first one-to-one demo chat gets an
    /// active session with an in-process second client, two messages from it and a plain text.
    pub fn mls_seed_demo(&self) {
        let found = self.inner.read(|s| {
            s.keys().into_iter().find_map(|k| {
                let slot = s.slot(&k)?;
                let c = slot
                    .conversations
                    .iter()
                    .find(|c| c.kind == whinchat_protocol::ConversationKind::Direct)?;
                (slot.meta.backend == "demo").then(|| (k.clone(), c.id.clone(), c.title.clone()))
            })
        });
        let Some((account, conv, title)) = found else {
            return;
        };
        let mut texts = self.inner.mls.seed_demo(&conv_key(&account, &conv.0));
        // And one the service put in itself: it shows "not end-to-end encrypted".
        if !texts.is_empty() {
            texts.push("This text came from the service, not through the encrypted chat.".into());
        }
        let now = crate::core::state::now_ms();
        for (i, text) in texts.into_iter().enumerate() {
            let m = whinchat_protocol::Message {
                id: whinchat_protocol::MessageId(format!("mls-demo-{i}")),
                conversation: conv.clone(),
                sender: whinchat_protocol::Sender {
                    id: None,
                    name: title.clone(),
                },
                text,
                sent_at_ms: Some(now + i as i64),
                ..Default::default()
            };
            self.inner.update(|s| {
                s.apply_event(&account, whinchat_protocol::Event::Message(m));
            });
        }
    }

    /// Sets the level of a conversation's MLS key; blocking ends the session and tells the
    /// other side.
    pub fn mls_set_level(&self, key: &str, level: &str) {
        match self.inner.mls.set_level(key, level) {
            Ok(None) => {}
            Ok(Some(text)) => {
                let (inner, key) = (self.inner.clone(), key.to_string());
                self.inner.spawn(async move {
                    if !inner.mls_send_raw(&key, &text).await {
                        inner.update(|s| s.set_error_key("error-mls-send"));
                    }
                });
            }
            Err(reason) => self.inner.update(|s| s.set_error_key(reason)),
        }
    }

    /// What the bar of each shown conversation shows.
    pub fn mls_view_json(&self) -> String {
        let convs = self.inner.read(State::mls_conversations);
        let mls = &self.inner.mls;
        let (own, ids) = mls.identities();
        let identities: Vec<Value> = ids
            .into_iter()
            .map(|(k, mut v)| {
                let title = self
                    .inner
                    .read(|s| s.mls_title(&k))
                    .unwrap_or_else(|| k.clone());
                v["title"] = json!(title);
                v
            })
            .collect();
        let list: serde_json::Map<String, Value> = convs
            .iter()
            .map(|(k, eligible)| (k.clone(), mls.conv_json(k, *eligible)))
            .collect();
        json!({
            "enabled": mls.enabled(),
            "rule": match mls.rule() {
                crate::core::mls::Rule::Free => "free",
                crate::core::mls::Rule::Forbidden => "forbidden",
                crate::core::mls::Rule::Required => "required",
            },
            "status": mls.status().name(),
            "convs": list,
            "own": own,
            "identities": identities,
        })
        .to_string()
    }
}
