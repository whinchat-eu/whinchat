//! The state's part of process supervision and of loading older messages:
//! what the account list shows of the host processes, and the bookkeeping of
//! the upward scroll (`loadOlder`).

use std::collections::{HashMap, HashSet};

use serde_json::json;
use whinchat_protocol::{AccountId, ConversationId, Message};

use super::{AccState, Msg, SelectJob, Slot, State, conv_key, merge_history};
use crate::core::process::{Phase, ProcView, SandboxStatus};

/// How many messages one step of the upward scroll asks for beyond those held.
pub const OLDER_STEP: usize = 100;

/// A history never grows beyond this many messages in memory.
pub const HISTORY_MAX: usize = 10_000;

/// Whether more history may exist for a conversation, and whether it is being loaded.
#[derive(Debug, Default, Clone, Copy)]
struct Older {
    /// The first history of the conversation has arrived.
    loaded: bool,
    /// The backend has nothing older (it returned fewer messages than asked for).
    exhausted: bool,
    loading: bool,
}

/// What the state keeps for the processes and the history windows.
#[derive(Default)]
pub struct Procs {
    older: HashMap<String, Older>,
}

/// One step of the upward scroll: what to ask the backend for.
pub struct OlderJob {
    pub account_key: String,
    pub account: AccountId,
    pub conversation: ConversationId,
    /// Messages of the service the pane holds now.
    pub have: usize,
    /// The id of the oldest message held; the older ones go before it.
    pub anchor: String,
}

impl OlderJob {
    /// The window to ask for: the messages held and one step more.
    pub fn limit(&self) -> usize {
        (self.have + OLDER_STEP).min(HISTORY_MAX)
    }
}

impl State {
    // ---- the process of an account ----

    /// Records the phase of the account's process (`None`: it has none, the
    /// backend runs in this process).
    pub fn set_process(&mut self, key: &str, phase: Option<Phase>) {
        let Some(slot) = self.slot_mut(key) else {
            return;
        };
        let Some(phase) = phase else {
            slot.process = None;
            return;
        };
        let mut view = slot
            .process
            .take()
            .unwrap_or_else(|| ProcView::new(Phase::Starting));
        // Each new run of restarts counts once, however often the countdown is published.
        let same_run = matches!(
            (&view.phase, &phase),
            (Phase::Restarting { attempt: a, .. }, Phase::Restarting { attempt: b, .. }) if a == b
        );
        if matches!(phase, Phase::Restarting { .. }) && !same_run {
            view.restarts += 1;
        }
        view.phase = phase;
        slot.process = Some(view);
    }

    /// What the host reported about its sandbox (`None` for nothing). Only the
    /// class is kept; the text is translated when the row is built.
    pub fn set_sandbox(&mut self, key: &str, status: Option<SandboxStatus>) {
        if let Some(view) = self.slot_mut(key).and_then(|s| s.process.as_mut()) {
            view.sandbox = status;
        }
    }

    fn process_name(slot: &Slot) -> &'static str {
        slot.process.as_ref().map_or("", |p| p.phase.name())
    }

    /// The plain-language message about the process, `""` for none or a running one.
    fn process_text_of(&self, slot: &Slot) -> String {
        let Some(view) = &slot.process else {
            return String::new();
        };
        match &view.phase {
            Phase::Running => String::new(),
            Phase::Starting => self.tr("process-text-starting", None),
            Phase::Restarting {
                attempt,
                next_in_secs,
            } => self.tr(
                "process-text-restarting",
                Some(&json!({"attempt": attempt, "seconds": next_in_secs}).to_string()),
            ),
            Phase::Failed { .. } => self.tr("process-text-failed", None),
            Phase::Stopped => self.tr("process-text-stopped", None),
        }
    }

    /// The tooltip: the restart count, and for a failed process the supervisor's reason.
    fn process_tip_of(&self, slot: &Slot) -> String {
        let Some(view) = &slot.process else {
            return String::new();
        };
        let count = json!({"count": view.restarts}).to_string();
        match &view.phase {
            Phase::Failed { reason } => {
                let args = json!({"count": view.restarts, "reason": reason}).to_string();
                self.tr("process-tip-failed", Some(&args))
            }
            _ => self.tr("process-tip", Some(&count)),
        }
    }

    /// `(state, text, tip, restarts, sandbox)` of the account row.
    pub(super) fn process_columns(&self, slot: &Slot) -> (String, String, String, u32, String) {
        (
            Self::process_name(slot).into(),
            self.process_text_of(slot),
            self.process_tip_of(slot),
            slot.process.as_ref().map_or(0, |p| p.restarts),
            slot.process
                .as_ref()
                .and_then(|p| p.sandbox)
                .map_or_else(String::new, |c| self.tr(c.key(), None)),
        )
    }

    /// Whether what the list shows of this account may be out of date: its
    /// process does not run.
    pub(super) fn is_stale(slot: &Slot) -> bool {
        slot.process.as_ref().is_some_and(|p| !p.is_running())
    }

    /// `(state, text)` for the pane of conversation `key`'s account.
    pub(super) fn process_pair(&self, slot: Option<&Slot>) -> (String, String) {
        slot.map_or_else(
            || (String::new(), String::new()),
            |s| (Self::process_name(s).into(), self.process_text_of(s)),
        )
    }

    // ---- older messages ----

    pub(super) fn reset_older(&mut self, ck: &str) {
        self.procs.older.remove(ck);
    }

    /// The first history of a conversation has arrived: `got` messages for a window of `asked`.
    pub fn older_loaded(
        &mut self,
        account: &str,
        conversation: &ConversationId,
        asked: usize,
        got: usize,
    ) {
        let ck = conv_key(account, &conversation.0);
        if self.pane_list(account, conversation).is_none() {
            return;
        }
        let o = self.procs.older.entry(ck).or_default();
        o.loaded = true;
        o.exhausted = got < asked;
    }

    /// Whether the upward scroll of this conversation can load more, and whether it is loading.
    pub(super) fn older_flags(&self, ck: &str) -> (bool, bool) {
        self.procs
            .older
            .get(ck)
            .map_or((false, false), |o| (o.loaded && !o.exhausted, o.loading))
    }

    /// The messages of the pane that shows the conversation.
    pub(super) fn pane_list(
        &self,
        account: &str,
        conversation: &ConversationId,
    ) -> Option<&Vec<Msg>> {
        let is = |s: &super::Selected| s.account == account && s.id == *conversation;
        if self.selected.as_ref().is_some_and(is) {
            Some(&self.messages)
        } else if let Some(w) = self.wins.list.iter().find(|w| is(&w.pane.sel)) {
            Some(&w.pane.messages)
        } else {
            self.second
                .as_ref()
                .filter(|p| is(&p.sel))
                .map(|p| &p.messages)
        }
    }

    fn pane_list_mut(
        &mut self,
        account: &str,
        conversation: &ConversationId,
    ) -> Option<&mut Vec<Msg>> {
        let is = |s: &super::Selected| s.account == account && s.id == *conversation;
        if self.selected.as_ref().is_some_and(is) {
            Some(&mut self.messages)
        } else if let Some(w) = self.wins.list.iter_mut().find(|w| is(&w.pane.sel)) {
            Some(&mut w.pane.messages)
        } else {
            self.second
                .as_mut()
                .filter(|p| is(&p.sel))
                .map(|p| &mut p.messages)
        }
    }

    /// Starts a step of the upward scroll. `None` when the conversation is not
    /// shown, has no history yet, has nothing older, is loading already, or
    /// holds as much as it may.
    pub fn begin_older(&mut self, account: &str, conversation: &str) -> Option<OlderJob> {
        let slot = self
            .slot(account)
            .filter(|s| s.state != AccState::Blocked)?;
        let id = ConversationId(conversation.to_string());
        let account_id = slot.account.id.clone();
        let list = self.pane_list(account, &id)?;
        let mut held = list.iter().filter(|m| !m.is_local());
        let anchor = held.next()?.id.clone();
        let have = 1 + held.count();
        let ck = conv_key(account, conversation);
        let (more, loading) = self.older_flags(&ck);
        if !more || loading || have >= HISTORY_MAX {
            return None;
        }
        self.procs.older.entry(ck).or_default().loading = true;
        Some(OlderJob {
            account_key: account.to_string(),
            account: account_id,
            conversation: id,
            have,
            anchor,
        })
    }

    /// Puts the unknown messages of an arrived chunk before the oldest one held.
    pub fn prepend_older(&mut self, job: &OlderJob, chunk: &[Message]) {
        let Some(list) = self.pane_list_mut(&job.account_key, &job.conversation) else {
            return;
        };
        let known: HashSet<String> = list.iter().map(|m| m.id.clone()).collect();
        let new: Vec<Msg> = chunk
            .iter()
            .filter(|m| !known.contains(&m.id.0))
            .map(Msg::from_message)
            .collect();
        if new.is_empty() {
            return;
        }
        let at = list.iter().position(|m| m.id == job.anchor).unwrap_or(0);
        list.splice(at..at, new);
    }

    /// The window has arrived whole: it becomes the history (nothing is
    /// shown twice), and the step knows whether there is more.
    pub fn finish_older(&mut self, job: &OlderJob, window: &[Message]) {
        let ck = conv_key(&job.account_key, &job.conversation.0);
        if let Some(list) = self.pane_list_mut(&job.account_key, &job.conversation) {
            *list = merge_history(std::mem::take(list), window);
            self.resolve_first_new(&job.account_key, &job.conversation);
        }
        if let Some(o) = self.procs.older.get_mut(&ck) {
            o.loading = false;
            o.exhausted = window.len() < job.limit();
        }
    }

    /// The step failed: it may be tried again.
    pub fn older_failed(&mut self, job: &OlderJob) {
        let ck = conv_key(&job.account_key, &job.conversation.0);
        if let Some(o) = self.procs.older.get_mut(&ck) {
            o.loading = false;
        }
    }

    /// The histories the panes show of this account, to fetch again after a resync.
    pub fn history_jobs(&self, key: &str) -> Vec<SelectJob> {
        let Some(slot) = self.slot(key) else {
            return Vec::new();
        };
        let panes = [self.selected.as_ref(), self.second.as_ref().map(|p| &p.sel)];
        panes
            .into_iter()
            .flatten()
            .filter(|sel| sel.account == key)
            .map(|sel| SelectJob {
                account_key: key.to_string(),
                account: slot.account.id.clone(),
                conversation: sel.id.clone(),
            })
            .chain(self.win_history_jobs(key))
            .collect()
    }

    // ---- the conversation list in chunks ----

    /// How many conversations the account shows.
    pub fn conversation_count(&self, key: &str) -> usize {
        self.slot(key).map_or(0, |s| s.conversations.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_asks_for_the_held_messages_and_one_step_more() {
        let job = OlderJob {
            account_key: "a".into(),
            account: AccountId("a".into()),
            conversation: ConversationId("c".into()),
            have: 50,
            anchor: "m".into(),
        };
        assert_eq!(job.limit(), 150);
        let big = OlderJob {
            have: HISTORY_MAX,
            ..job
        };
        assert_eq!(big.limit(), HISTORY_MAX);
    }
}
