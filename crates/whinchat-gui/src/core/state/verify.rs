//! What the interface shows of a device verification (emoji comparison of
//! keys): one verification at a time, for one account.

use serde_json::json;
use whinchat_protocol::{
    ErrorKind, VerificationEmoji, VerificationId, VerificationInfo, VerificationState,
};

use super::{State, error_key};

/// The state of the dialog `App.verifyJson` describes.
#[derive(Default)]
pub struct VerifyView {
    /// The account key; `""` while nothing runs.
    pub account: String,
    /// The person the flow is with; `""` for another device of the own account.
    pub with: String,
    pub id: Option<VerificationId>,
    /// `""` (idle), `starting`, `waiting`, `requested`, `ready`, `emojis`,
    /// `confirmed`, `done`, `cancelled` or `failed`.
    pub state: &'static str,
    pub emojis: Vec<VerificationEmoji>,
    /// Why the other side or the backend ended it (a short text of the
    /// backend, never a key or a secret).
    pub reason: String,
    /// The Fluent key of the error of the last call; `""` for none.
    pub error: &'static str,
}

impl VerifyView {
    /// A verification that is not over yet.
    pub fn active(&self) -> bool {
        matches!(
            self.state,
            "starting" | "waiting" | "requested" | "ready" | "emojis" | "confirmed"
        )
    }
}

impl State {
    /// The person asked to verify the account's other devices (`with` is
    /// `""`) or another person (`with` is the person's id).
    pub fn verify_begin(&mut self, key: &str, with: &str) -> bool {
        if self.verify.active() {
            return false;
        }
        self.verify = VerifyView {
            account: key.to_string(),
            with: with.to_string(),
            state: "starting",
            ..VerifyView::default()
        };
        true
    }

    /// `start_verification` answered. An event may have named the flow first.
    pub fn verify_started(&mut self, id: VerificationId) {
        if self.verify.state == "starting" {
            self.verify.state = "waiting";
        }
        self.verify.id.get_or_insert(id);
    }

    /// A call failed: shown in the dialog, the verification (if any) goes on.
    pub fn verify_failed(&mut self, kind: ErrorKind) {
        self.verify.error = error_key(kind);
        if matches!(self.verify.state, "starting" | "") {
            self.verify.state = "failed";
        }
    }

    pub fn verify_clear_error(&mut self) {
        self.verify.error = "";
    }

    /// The state of the dialog's verification, from the service's side.
    /// Another account's or another flow's events are not shown while one
    /// runs; an incoming request is taken when nothing runs, and then the
    /// person it came from is returned (`""` for another device of the own
    /// account).
    pub fn verify_event(&mut self, key: &str, info: &VerificationInfo) -> Option<String> {
        let own = self.account_of(key).is_some_and(|a| a == info.with);
        let v = &mut self.verify;
        let ours = v.account == key
            && match &v.id {
                Some(id) => *id == info.id,
                // Our own start, before its answer named the flow.
                None => v.state == "starting",
            };
        let free = !v.active();
        let incoming = free && matches!(info.state, VerificationState::Requested);
        if !(ours || incoming) {
            return None;
        }
        if !ours {
            *v = VerifyView {
                account: key.to_string(),
                with: if own {
                    String::new()
                } else {
                    info.with.0.clone()
                },
                ..VerifyView::default()
            };
        }
        v.id = Some(info.id.clone());
        v.error = "";
        match &info.state {
            VerificationState::Requested => v.state = "requested",
            VerificationState::Ready => v.state = "ready",
            VerificationState::EmojisReady(list) => {
                v.state = "emojis";
                v.emojis.clone_from(list);
            }
            VerificationState::Confirmed => v.state = "confirmed",
            VerificationState::Done => {
                v.state = "done";
                v.emojis.clear();
            }
            VerificationState::Cancelled { reason } => {
                v.state = "cancelled";
                v.reason.clone_from(reason);
                v.emojis.clear();
            }
            _ => {}
        }
        (incoming && !ours).then(|| v.with.clone())
    }

    /// The flow the dialog shows, when it belongs to `key`.
    pub fn verify_id(&self, key: &str) -> Option<VerificationId> {
        self.verify
            .id
            .clone()
            .filter(|_| self.verify.account == key)
    }

    /// The account and flow of a verification that still runs.
    pub fn verify_running(&self) -> Option<(String, VerificationId)> {
        let v = &self.verify;
        v.active()
            .then(|| v.id.clone())
            .flatten()
            .map(|id| (v.account.clone(), id))
    }

    /// The person ended it and the service has not said so (yet).
    pub fn verify_cancelled_here(&mut self) {
        if self.verify.active() {
            self.verify.state = "cancelled";
            self.verify.emojis.clear();
        }
    }

    /// Closes the dialog's verification; the caller ends a running one.
    pub fn verify_close(&mut self) {
        self.verify = VerifyView::default();
    }

    /// An account that goes takes its verification with it.
    pub fn verify_forget_account(&mut self, key: &str) {
        if self.verify.account == key {
            self.verify_close();
        }
    }

    /// `App.verifyJson`. The emoji are comparison data the person has to see.
    pub fn verify_json(&self) -> String {
        let v = &self.verify;
        json!({
            "state": if v.state.is_empty() { "idle" } else { v.state },
            "account": v.account,
            "with": v.with,
            "emojis": v.emojis.iter()
                .map(|e| json!({"symbol": e.symbol, "description": e.description}))
                .collect::<Vec<_>>(),
            "reason": v.reason,
            "error": if v.error.is_empty() { String::new() } else { self.tr(v.error, None) },
        })
        .to_string()
    }
}
