// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Emoji verification (SAS) of the keys of a person or of another device of
//! the own account, on top of the SDK's verification flow. The SDK does the
//! cryptography; this module maps its states to
//! [`VerificationState`] events and the trait's five methods to the SDK's
//! request and SAS objects. One watcher task follows each verification and
//! ends when it is done or cancelled.

use std::collections::HashMap;
use std::sync::Arc;

use futures::StreamExt;
use matrix_sdk::encryption::verification::{
    SasState, SasVerification, Verification, VerificationRequest, VerificationRequestState,
};
use matrix_sdk::ruma::OwnedUserId;
use serde_json::Value;
use whinchat_protocol::{
    AccountId, Error, ErrorKind, Event, Result, VerificationEmoji, VerificationId,
    VerificationInfo, VerificationState,
};

use crate::client::{Inner, lock, map_err};

/// At most this many verifications are followed at once: a room member can
/// send any number of requests; the ones over this are left to the SDK, which
/// drops them when they time out.
const MAX_OPEN: usize = 16;

/// The verifications this instance follows, by flow id; a flow is removed
/// when it is done or cancelled.
pub struct Verifications<E = Entry> {
    map: HashMap<String, E>,
}

impl<E> Default for Verifications<E> {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
        }
    }
}

impl<E> Verifications<E> {
    pub fn knows(&self, flow: &str) -> bool {
        self.map.contains_key(flow)
    }

    /// Whether an incoming request with `flow` is followed: one not known
    /// yet, while fewer than [`MAX_OPEN`] are open; one of the own account
    /// (another device) while fewer than twice that are open.
    pub fn admits(&self, flow: &str, own_account: bool) -> bool {
        // The server names the sender: the own account's requests have a bound of their own.
        let max = if own_account { 2 * MAX_OPEN } else { MAX_OPEN };
        !self.knows(flow) && self.map.len() < max
    }

    fn finish(&mut self, flow: &str) {
        self.map.remove(flow);
    }
}

pub struct Entry {
    request: VerificationRequest,
    sas: Option<SasVerification>,
    emojis: Option<Vec<VerificationEmoji>>,
}

fn not_found() -> Error {
    Error::new(ErrorKind::NotFound, "There is no such verification")
}

/// The (sender, flow id) of each verification request in the events of a
/// sync response: `m.key.verification.request` to-device events (flow id =
/// `transaction_id`) and room messages of that type (flow id = event id).
#[must_use]
pub fn incoming_requests(to_device: &[Value], room_events: &[Value]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for ev in to_device {
        if ev.get("type").and_then(Value::as_str) == Some("m.key.verification.request")
            && let (Some(from), Some(flow)) = (
                ev.get("sender").and_then(Value::as_str),
                ev.pointer("/content/transaction_id")
                    .and_then(Value::as_str),
            )
        {
            out.push((from.to_string(), flow.to_string()));
        }
    }
    for ev in room_events {
        if ev.get("type").and_then(Value::as_str) == Some("m.room.message")
            && ev.pointer("/content/msgtype").and_then(Value::as_str)
                == Some("m.key.verification.request")
            && let (Some(from), Some(flow)) = (
                ev.get("sender").and_then(Value::as_str),
                ev.get("event_id").and_then(Value::as_str),
            )
        {
            out.push((from.to_string(), flow.to_string()));
        }
    }
    out
}

fn emojis_of(sas: &SasVerification) -> Option<Vec<VerificationEmoji>> {
    sas.emoji().map(|e| {
        e.iter()
            .map(|e| VerificationEmoji {
                symbol: e.symbol.to_string(),
                description: e.description.to_string(),
            })
            .collect()
    })
}

impl Inner {
    fn emit_verification(&self, flow: &str, with: &str, state: VerificationState) {
        self.emit(Event::Verification(VerificationInfo {
            id: VerificationId(flow.to_string()),
            with: AccountId(with.to_string()),
            state,
        }));
    }

    /// Registers a request (ours or incoming) and follows it.
    pub fn track_verification(self: &Arc<Self>, request: VerificationRequest) -> VerificationId {
        let flow = request.flow_id().to_string();
        lock(&self.verifications).map.insert(
            flow.clone(),
            Entry {
                request: request.clone(),
                sas: None,
                emojis: None,
            },
        );
        let inner = Arc::downgrade(self);
        let id = flow.clone();
        tokio::spawn(async move {
            let with = request.other_user_id().to_string();
            let mut changes = Box::pin(request.changes());
            // The state the request is in already (an incoming request).
            let mut next = Some(request.state());
            loop {
                let state = match next.take() {
                    Some(s) => s,
                    None => match changes.next().await {
                        Some(s) => s,
                        None => break,
                    },
                };
                let Some(inner) = inner.upgrade() else { break };
                let finished = inner.on_request_state(&id, &with, &request, state).await;
                if finished {
                    lock(&inner.verifications).finish(&id);
                    break;
                }
            }
        });
        VerificationId(flow)
    }

    /// Reacts to a request's state; `true` when the flow is over.
    async fn on_request_state(
        self: &Arc<Self>,
        flow: &str,
        with: &str,
        request: &VerificationRequest,
        state: VerificationRequestState,
    ) -> bool {
        match state {
            VerificationRequestState::Requested { .. } => {
                self.emit_verification(flow, with, VerificationState::Requested);
            }
            VerificationRequestState::Ready { .. } => {
                self.emit_verification(flow, with, VerificationState::Ready);
                // The side that asked starts the emoji comparison.
                if request.we_started()
                    && let Ok(Some(sas)) = request.start_sas().await
                {
                    self.track_sas(flow, with, sas);
                }
            }
            VerificationRequestState::Transitioned {
                verification: Verification::SasV1(sas),
                ..
            } => self.track_sas(flow, with, sas),
            VerificationRequestState::Done => {
                self.emit_verification(flow, with, VerificationState::Done);
                return true;
            }
            VerificationRequestState::Cancelled(info) => {
                self.emit_verification(
                    flow,
                    with,
                    VerificationState::Cancelled {
                        reason: info.reason().to_string(),
                    },
                );
                return true;
            }
            _ => {}
        }
        false
    }

    fn track_sas(self: &Arc<Self>, flow: &str, with: &str, sas: SasVerification) {
        if let Some(e) = lock(&self.verifications).map.get_mut(flow) {
            if e.sas.is_some() {
                return; // followed already
            }
            e.sas = Some(sas.clone());
        }
        let inner = Arc::downgrade(self);
        let (flow, with) = (flow.to_string(), with.to_string());
        tokio::spawn(async move {
            let mut changes = Box::pin(sas.changes());
            let mut next = Some(sas.state());
            loop {
                let state = match next.take() {
                    Some(s) => s,
                    None => match changes.next().await {
                        Some(s) => s,
                        None => break,
                    },
                };
                let Some(inner) = inner.upgrade() else { break };
                match state {
                    // The side that did not start accepts the offer.
                    SasState::Started { .. } if !sas.we_started() => {
                        let _ = sas.accept().await;
                    }
                    SasState::KeysExchanged { .. } => {
                        if let Some(emojis) = emojis_of(&sas) {
                            if let Some(e) = lock(&inner.verifications).map.get_mut(&flow) {
                                e.emojis = Some(emojis.clone());
                            }
                            inner.emit_verification(
                                &flow,
                                &with,
                                VerificationState::EmojisReady(emojis),
                            );
                        }
                    }
                    SasState::Confirmed => {
                        inner.emit_verification(&flow, &with, VerificationState::Confirmed);
                    }
                    SasState::Done { .. } => {
                        inner.emit_verification(&flow, &with, VerificationState::Done);
                        lock(&inner.verifications).finish(&flow);
                        break;
                    }
                    SasState::Cancelled(info) => {
                        inner.emit_verification(
                            &flow,
                            &with,
                            VerificationState::Cancelled {
                                reason: info.reason().to_string(),
                            },
                        );
                        lock(&inner.verifications).finish(&flow);
                        break;
                    }
                    _ => {}
                }
            }
        });
    }

    /// Asks `with` to verify; `with` is the own account for another device.
    pub async fn start_verification(
        self: &Arc<Self>,
        client: &matrix_sdk::Client,
        with: &AccountId,
    ) -> Result<VerificationId> {
        let user: OwnedUserId = with
            .0
            .parse()
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "Not a Matrix user id"))?;
        let enc = client.encryption();
        let identity = match enc.get_user_identity(&user).await {
            Ok(Some(i)) => Some(i),
            _ => enc
                .request_user_identity(&user)
                .await
                .map_err(|e| map_err(&e))?,
        };
        let identity = identity.ok_or_else(|| {
            Error::new(
                ErrorKind::NotFound,
                "This person has no keys to verify (no cross-signing set up)",
            )
        })?;
        let request = identity
            .request_verification()
            .await
            .map_err(|_| Error::new(ErrorKind::Service, "The verification could not be started"))?;
        Ok(self.track_verification(request))
    }

    fn entry<T>(&self, id: &VerificationId, f: impl FnOnce(&mut Entry) -> T) -> Result<T> {
        lock(&self.verifications)
            .map
            .get_mut(&id.0)
            .map(f)
            .ok_or_else(not_found)
    }

    pub async fn accept_verification(&self, id: &VerificationId) -> Result<()> {
        let request = self.entry(id, |e| e.request.clone())?;
        request
            .accept()
            .await
            .map_err(|_| Error::new(ErrorKind::Service, "The request could not be accepted"))
    }

    pub fn verification_emojis(&self, id: &VerificationId) -> Result<Vec<VerificationEmoji>> {
        self.entry(id, |e| e.emojis.clone())?
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "The emoji are not ready yet"))
    }

    pub async fn confirm_verification(&self, id: &VerificationId, matches: bool) -> Result<()> {
        let sas = self
            .entry(id, |e| e.sas.clone())?
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "The emoji are not ready yet"))?;
        let done = if matches {
            sas.confirm().await
        } else {
            sas.mismatch().await
        };
        done.map_err(|_| Error::new(ErrorKind::Service, "The answer could not be sent"))
    }

    pub async fn cancel_verification(&self, id: &VerificationId) -> Result<()> {
        let (request, sas) = self.entry(id, |e| (e.request.clone(), e.sas.clone()))?;
        let r = match sas {
            Some(s) => s.cancel().await,
            None => request.cancel().await,
        };
        r.map_err(|_| {
            Error::new(
                ErrorKind::Service,
                "The verification could not be cancelled",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn requests_are_found_in_to_device_and_room_events() {
        let to_device = [
            json!({"type": "m.key.verification.request", "sender": "@bob:x.invalid",
                "content": {"transaction_id": "t1", "from_device": "D", "methods": []}}),
            json!({"type": "m.key.verification.start", "sender": "@bob:x.invalid",
                "content": {"transaction_id": "t2"}}),
        ];
        let room = [
            json!({"type": "m.room.message", "event_id": "$e", "sender": "@carol:x.invalid",
                "content": {"msgtype": "m.key.verification.request", "body": "x"}}),
            json!({"type": "m.room.message", "event_id": "$f", "sender": "@carol:x.invalid",
                "content": {"msgtype": "m.text", "body": "hi"}}),
        ];
        assert_eq!(
            incoming_requests(&to_device, &room),
            [
                ("@bob:x.invalid".to_string(), "t1".to_string()),
                ("@carol:x.invalid".to_string(), "$e".to_string()),
            ]
        );
        assert!(incoming_requests(&[], &[]).is_empty());
    }

    #[test]
    fn incoming_requests_are_capped_and_a_finished_flow_is_forgotten() {
        let mut v = Verifications::<()>::default();
        for i in 0..MAX_OPEN {
            let flow = format!("t{i}");
            assert!(v.admits(&flow, false));
            v.map.insert(flow, ());
        }
        assert!(!v.admits("t0", false), "a known flow is followed once");
        assert!(!v.admits("new", false), "no more than MAX_OPEN at once");
        assert!(v.admits("mine", true), "another own device is always heard");
        assert!(!v.admits("t0", true));
        v.finish("t0");
        assert!(!v.knows("t0"));
        assert!(v.admits("new", false));
    }

    #[test]
    fn requests_in_the_own_name_have_a_bound_too() {
        // The server names the sender: a flood "from another own device" stays bounded.
        let mut v = Verifications::<()>::default();
        for i in 0..1000 {
            let flow = format!("own{i}");
            if v.admits(&flow, true) {
                v.map.insert(flow, ());
            }
        }
        assert!(v.map.len() <= 2 * MAX_OPEN);
        assert!(!v.admits("other", false));
    }
}
