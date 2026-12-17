//! The hub's side of changing appointments from the calendar view.
//!
//! The flow has two steps and the second one needs the first: `ProposeEdit`
//! checks everything (the account's "allow editing" setting, the permission,
//! the appointment) and only stores a [`Proposal`] with a random token;
//! `ConfirmEdit` with that token writes. There is no other way to a write from
//! the view, and no sync or refresh creates, changes or deletes an appointment
//! of the person. The checks are made again at the confirmation, because the
//! setting or the connection may have changed meanwhile.
//!
//! A conflict (the service says the appointment changed since it was read) is
//! reported and never retried or overwritten: the view reads the calendar again
//! and the person decides.
//!
//! Nothing here logs titles, places or ids of appointments.

use std::sync::Arc;

use serde_json::{Value, json};
use whinchat_protocol::{CalendarEvent, ErrorKind};

use super::{CORP_WRITE_SCOPE, CalAccount, Inner, backend_scope, lock, view};
use crate::core::calendar::access::{BackendAccess, CalendarAccess};
use crate::core::calendar::agenda::scope_in;
use crate::core::calendar::edit::{
    Draft, EditOp, Proposal, Refusal, editable, event_from, new_token, take_confirmed, validate,
};
use crate::core::state::now_ms;

/// What the hub keeps of the editing: the waiting proposal and the last result.
#[derive(Default)]
pub(super) struct Edit {
    pub(super) pending: Option<Proposal>,
    result: Option<EditResult>,
}

/// What happened to the last confirmed (or refused) write.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EditResult {
    /// `done`, `conflict`, `denied`, `failed` or `refused`.
    state: &'static str,
    op: &'static str,
    account_label: String,
    title: String,
    /// The name of the refusal or of the error kind (`calendar-edit-refused-<name>`,
    /// `calendar-error-<name>`).
    reason: &'static str,
    /// The permission that is missing, when known.
    scope: String,
    at_ms: i64,
}

/// Whether the account may be written to from the view right now.
fn writable(a: &CalAccount) -> Result<(), Refusal> {
    if !a.edit_allowed {
        Err(Refusal::Off)
    } else if a.blocked || !a.connected || a.cal_off {
        Err(Refusal::Unavailable)
    } else if !a.can_write {
        Err(Refusal::NoWrite)
    } else {
        Ok(())
    }
}

fn event_json(e: &CalendarEvent) -> Value {
    json!({
        "title": e.title.as_deref().unwrap_or(""), "location": e.location.as_deref().unwrap_or(""),
        "startMs": e.start_ms, "endMs": e.end_ms, "allDay": e.all_day,
    })
}

impl Inner {
    /// The `edit_json` of the view: per account whether editing is allowed and
    /// possible, the waiting proposal and the last result.
    pub(super) fn calendar_edit_json(&self, accounts: &[CalAccount]) -> String {
        let per_account: serde_json::Map<String, Value> = accounts
            .iter()
            .filter(|a| a.listed())
            .map(|a| {
                let scope = if a.can_write || a.backend != "corp" {
                    ""
                } else {
                    CORP_WRITE_SCOPE
                };
                (
                    a.key.clone(),
                    json!({
                        "allowed": a.edit_allowed, "canWrite": a.can_write, "scope": scope,
                        // The view offers editing only when both are true.
                        "editable": writable(a).is_ok(),
                    }),
                )
            })
            .collect();
        let edit = lock(&self.cal.edit);
        let pending = edit.pending.as_ref().map(|p| {
            json!({
                "token": p.token, "op": p.op.name(), "account": p.account,
                "accountLabel": p.account_label, "abbr": p.abbr, "color": p.color,
                "calendar": p.calendar_name, "event": event_json(&p.event),
                "before": p.before.as_ref().map(event_json),
            })
        });
        let result = edit.result.as_ref().map(|r| {
            json!({
                "state": r.state, "op": r.op, "accountLabel": r.account_label, "title": r.title,
                "reason": r.reason, "scope": r.scope, "atMs": r.at_ms,
            })
        });
        json!({ "accounts": per_account, "pending": pending, "result": result }).to_string()
    }

    fn set_edit_result(&self, r: EditResult) {
        lock(&self.cal.edit).result = Some(r);
        (self.on_change)();
    }

    fn refused(&self, op: EditOp, account: &str, title: &str, why: Refusal) {
        let label = self.read(|s| {
            s.slots
                .iter()
                .find(|x| x.meta.id == account)
                .map(|x| x.meta.label.clone())
        });
        self.set_edit_result(EditResult {
            state: "refused",
            op: op.name(),
            account_label: label.unwrap_or_default(),
            title: title.to_string(),
            reason: why.name(),
            scope: String::new(),
            at_ms: now_ms(),
        });
    }

    /// Switches the editing of one account on or off. Off also drops a waiting
    /// proposal for it.
    pub(super) fn calendar_set_edit_allowed(self: &Arc<Self>, account: &str, on: bool) {
        let known = self.update(|s| {
            s.slots
                .iter_mut()
                .find(|x| x.meta.id == account && !x.meta.placeholder)
                .map(|slot| slot.meta.calendar_edit = on)
                .is_some()
        });
        if !known {
            return;
        }
        if !on {
            let mut edit = lock(&self.cal.edit);
            if edit.pending.as_ref().is_some_and(|p| p.account == account) {
                edit.pending = None;
            }
        }
        self.persist_store();
        (self.on_change)();
    }

    /// Makes a proposal; writes nothing.
    pub(super) fn calendar_propose(
        self: &Arc<Self>,
        op: EditOp,
        account: String,
        event: String,
        draft: Draft,
    ) {
        let inner = self.clone();
        self.spawn(async move {
            if let Err(why) = inner
                .calendar_make_proposal(op, &account, &event, &draft)
                .await
            {
                inner.refused(op, &account, &draft.title, why);
            } else {
                (inner.on_change)();
            }
        });
    }

    async fn calendar_make_proposal(
        self: &Arc<Self>,
        op: EditOp,
        account: &str,
        event: &str,
        draft: &Draft,
    ) -> Result<(), Refusal> {
        let accounts = self.calendar_accounts();
        let a = accounts
            .iter()
            .find(|a| a.key == account)
            .ok_or(Refusal::Unavailable)?;
        writable(a)?;
        if op != EditOp::Delete {
            validate(draft)?;
        }
        let instance = self.instance(&a.key).ok_or(Refusal::Unavailable)?;
        let access = BackendAccess::new(instance, a.account.clone());
        let calendars = access.list_calendars().await.unwrap_or_default();
        let (event, before, calendar_name) = if op == EditOp::Create {
            let cal = calendars
                .iter()
                .find(|c| c.writable && c.primary)
                .or_else(|| calendars.iter().find(|c| c.writable))
                .ok_or(Refusal::NoCalendar)?;
            (event_from(draft, &cal.id, None), None, cal.name.clone())
        } else {
            // The id of the agenda JSON is `<account>\u{1f}<event id>`.
            let id = event
                .strip_prefix(account)
                .and_then(|r| r.strip_prefix('\u{1f}'))
                .unwrap_or(event);
            let current = self
                .cal
                .agenda
                .lock()
                .await
                .find(&a.key, id)
                .ok_or(Refusal::Unknown)?;
            editable(&current)?;
            let name = calendars
                .iter()
                .find(|c| c.id == current.calendar_id)
                .map_or_else(String::new, |c| c.name.clone());
            if op == EditOp::Update {
                (
                    event_from(draft, &current.calendar_id, Some(&current)),
                    Some(current),
                    name,
                )
            } else {
                (current, None, name)
            }
        };
        let token = new_token().ok_or(Refusal::Unavailable)?;
        let mut edit = lock(&self.cal.edit);
        edit.result = None;
        edit.pending = Some(Proposal {
            token,
            op,
            account: a.key.clone(),
            account_label: a.agenda.label.clone(),
            abbr: a.agenda.abbr.clone(),
            color: a.agenda.color.clone(),
            calendar_name,
            event,
            before,
            made_ms: now_ms(),
        });
        Ok(())
    }

    /// The person confirmed: writes if `token` is the waiting proposal's.
    pub(super) fn calendar_confirm(self: &Arc<Self>, token: &str) {
        let taken = take_confirmed(&mut lock(&self.cal.edit).pending, token, now_ms());
        match taken {
            Err(why) => self.refused(EditOp::Update, "", "", why),
            Ok(p) => {
                let inner = self.clone();
                self.spawn(async move { inner.calendar_write(p).await });
            }
        }
    }

    pub(super) fn calendar_cancel_edit(&self) {
        lock(&self.cal.edit).pending = None;
        (self.on_change)();
    }

    pub(super) fn calendar_dismiss_edit_result(&self) {
        lock(&self.cal.edit).result = None;
        (self.on_change)();
    }

    /// Writes a confirmed proposal.
    async fn calendar_write(self: &Arc<Self>, p: Proposal) {
        let title = p.event.title.clone().unwrap_or_default();
        let result = |state: &'static str, reason: &'static str, scope: String| EditResult {
            state,
            op: p.op.name(),
            account_label: p.account_label.clone(),
            title: title.clone(),
            reason,
            scope,
            at_ms: now_ms(),
        };
        // The setting, the connection and the permission may have changed since the proposal.
        let accounts = self.calendar_accounts();
        let Some(a) = accounts.iter().find(|a| a.key == p.account) else {
            self.set_edit_result(result(
                "refused",
                Refusal::Unavailable.name(),
                String::new(),
            ));
            return;
        };
        if let Err(why) = writable(a) {
            self.set_edit_result(result("refused", why.name(), String::new()));
            return;
        }
        let Some(instance) = self.instance(&a.key) else {
            self.set_edit_result(result(
                "refused",
                Refusal::Unavailable.name(),
                String::new(),
            ));
            return;
        };
        let access = BackendAccess::new(instance, a.account.clone());
        if !access.can_write() {
            self.set_edit_result(result("refused", Refusal::NoWrite.name(), String::new()));
            return;
        }
        let outcome = match p.op {
            EditOp::Create => access.create_event(&p.event).await.map(|_| ()),
            EditOp::Update => access.update_event(&p.event).await.map(|_| ()),
            EditOp::Delete => {
                access
                    .delete_event(&p.event.calendar_id, &p.event.id, p.event.etag.as_deref())
                    .await
            }
        };
        let (state, reason, scope) = match &outcome {
            Ok(()) => ("done", "", String::new()),
            Err(e) if e.kind() == ErrorKind::Conflict => ("conflict", "", String::new()),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => (
                "denied",
                "denied",
                scope_in(e.message()).unwrap_or_else(|| backend_scope(&a.backend)),
            ),
            Err(e) => ("failed", view::kind_name(e.kind()), String::new()),
        };
        self.set_edit_result(result(state, reason, scope));
        if matches!(state, "done" | "conflict") {
            // Read the calendar again at once: what was written, or what the service holds now.
            self.cal.agenda.lock().await.invalidate_now(&a.key);
            self.calendar_refresh(true).await;
        }
    }
}
