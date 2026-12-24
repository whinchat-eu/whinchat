//! What the interface shows of the people of a conversation (with the
//! verification state of their keys) and of the key backup of an account.
//!
//! The recovery key of a new backup lives in the state only until the
//! interface took it (`backup_take_key`) or the dialog was closed; it is
//! never part of a JSON text, a log line or a snapshot.

use serde_json::json;
use whinchat_protocol::{ErrorKind, KeyBackupState, Member, RecoveryKey, Verification};

use super::{State, error_key};

/// The people of one conversation, as `App.membersJson` shows them.
#[derive(Default)]
pub struct MembersView {
    pub account: String,
    pub conversation: String,
    /// `""` (nothing asked), `loading`, `ready` or `failed`.
    pub state: &'static str,
    pub members: Vec<Member>,
    /// The host cut the list to what one answer holds: some people are missing.
    pub truncated: bool,
    pub error: &'static str,
    /// Names the request an answer belongs to; a later request wins.
    seq: u64,
}

/// The key backup of one account, as `App.backupJson` shows it.
#[derive(Default)]
pub struct KeyBackupView {
    pub account: String,
    /// `""` (nothing asked), `checking`, `unknown`, `disabled`, `incomplete`
    /// or `enabled`.
    pub state: &'static str,
    /// `""`, `enabling` or `restoring`: a call is under way.
    pub working: &'static str,
    /// The new recovery key, until the person has seen it.
    key: Option<RecoveryKey>,
    /// The last restore worked.
    pub restored: bool,
    pub error: &'static str,
}

fn verification_name(v: Verification) -> &'static str {
    match v {
        Verification::Verified => "verified",
        Verification::NotApplicable => "notApplicable",
        _ => "unverified",
    }
}

impl State {
    // ---- members ----

    /// Starts a request for the people of a conversation; the number names it.
    pub fn members_begin(&mut self, account: &str, conversation: &str) -> u64 {
        let seq = self.members.seq + 1;
        self.members = MembersView {
            account: account.to_string(),
            conversation: conversation.to_string(),
            state: "loading",
            seq,
            ..MembersView::default()
        };
        seq
    }

    pub fn members_loaded(&mut self, seq: u64, result: Result<(Vec<Member>, bool), ErrorKind>) {
        if self.members.seq != seq {
            return;
        }
        match result {
            Ok((list, truncated)) => {
                self.members.members = list;
                self.members.truncated = truncated;
                self.members.state = "ready";
            }
            Err(kind) => {
                self.members.error = error_key(kind);
                self.members.state = "failed";
            }
        }
    }

    pub fn members_close(&mut self) {
        let seq = self.members.seq;
        self.members = MembersView {
            seq,
            ..MembersView::default()
        };
    }

    /// An event about a verification of `key`'s account says its people
    /// changed (a person got verified): the list is out of date.
    pub fn members_reload_wanted(&self, key: &str) -> Option<(String, String)> {
        let m = &self.members;
        (m.account == key && !m.conversation.is_empty() && m.state == "ready")
            .then(|| (m.account.clone(), m.conversation.clone()))
    }

    pub fn members_json(&self) -> String {
        let m = &self.members;
        json!({
            "state": if m.state.is_empty() { "idle" } else { m.state },
            "account": m.account,
            "conversation": m.conversation,
            "members": m.members.iter().map(|x| json!({
                "id": x.person.id.0,
                "name": x.person.display_name,
                "detail": x.person.detail,
                "verification": verification_name(x.verification),
            })).collect::<Vec<_>>(),
            "truncated": m.truncated,
            "error": if m.error.is_empty() { String::new() } else { self.tr(m.error, None) },
        })
        .to_string()
    }

    // ---- key backup ----

    /// A call about the backup of `account` starts. `false` while another runs.
    pub fn kb_begin(&mut self, account: &str, working: &'static str) -> bool {
        if !self.kb.working.is_empty() {
            return false;
        }
        if self.kb.account != account {
            self.kb = KeyBackupView {
                account: account.to_string(),
                ..KeyBackupView::default()
            };
        }
        self.kb.working = working;
        self.kb.error = "";
        self.kb.restored = false;
        if self.kb.state.is_empty() {
            self.kb.state = "checking";
        }
        true
    }

    pub fn kb_state_known(&mut self, account: &str, state: KeyBackupState) {
        if self.kb.account != account {
            return;
        }
        self.kb.state = match state {
            KeyBackupState::Disabled => "disabled",
            KeyBackupState::Incomplete => "incomplete",
            KeyBackupState::Enabled => "enabled",
            _ => "unknown",
        };
    }

    /// A call failed: its error is shown, the state stays as it was.
    pub fn kb_failed(&mut self, account: &str, kind: ErrorKind) {
        if self.kb.account == account {
            self.kb.error = error_key(kind);
        }
    }

    pub fn kb_done(&mut self, account: &str) {
        if self.kb.account == account {
            self.kb.working = "";
        }
    }

    /// The backup was set up: the key waits for the person to take it.
    pub fn kb_key_ready(&mut self, account: &str, key: RecoveryKey) {
        if self.kb.account == account {
            self.kb.state = "enabled";
            self.kb.key = Some(key);
        }
    }

    pub fn kb_restored(&mut self, account: &str) {
        if self.kb.account == account {
            self.kb.restored = true;
        }
    }

    /// The recovery key, once: the state does not keep it afterwards.
    pub fn kb_take_key(&mut self, account: &str) -> Option<RecoveryKey> {
        if self.kb.account == account {
            self.kb.key.take()
        } else {
            None
        }
    }

    /// The dialog is closed: a key nobody took is dropped (and erased).
    pub fn kb_close(&mut self) {
        self.kb = KeyBackupView::default();
    }

    pub fn kb_forget_account(&mut self, key: &str) {
        if self.kb.account == key {
            self.kb_close();
        }
        if self.members.account == key {
            self.members_close();
        }
    }

    pub fn kb_json(&self) -> String {
        let b = &self.kb;
        json!({
            "state": if b.state.is_empty() { "idle" } else { b.state },
            "account": b.account,
            "working": b.working,
            "keyWaiting": b.key.is_some(),
            "restored": b.restored,
            "error": if b.error.is_empty() { String::new() } else { self.tr(b.error, None) },
        })
        .to_string()
    }
}
