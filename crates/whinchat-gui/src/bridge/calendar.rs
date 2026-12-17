//! The QObject `Calendar`, a QML singleton beside `App`: the calendar view over all
//! accounts, the settings of the busy-block mirroring and the confirmed writing of
//! appointments (a proposal first, a write only with its token). Like `App` it owns no state;
//! it mirrors `Core::calendar_view` and sends the person's actions as commands.

// The invokables take `&self` and times arrive as doubles (QML numbers).
#![allow(clippy::float_cmp)]

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(bool, available)]
        #[qproperty(bool, loading)]
        #[qproperty(QString, agenda_json, cxx_name = "agendaJson")]
        #[qproperty(QString, pairs_json, cxx_name = "pairsJson")]
        #[qproperty(QString, edit_json, cxx_name = "editJson")]
        type Calendar = super::CalendarRust;

        #[qinvokable]
        fn init(self: Pin<&mut Calendar>);
        /// The view shows this period; times are milliseconds since the epoch.
        #[qinvokable]
        #[cxx_name = "setRange"]
        fn set_range(self: &Calendar, start_ms: f64, end_ms: f64);
        #[qinvokable]
        fn refresh(self: &Calendar, force: bool);
        #[qinvokable]
        #[cxx_name = "setBusyBlock"]
        fn set_busy_block(self: &Calendar, source: &QString, target: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "setRealtime"]
        fn set_realtime(
            self: &Calendar,
            source: &QString,
            target: &QString,
            on: bool,
            confirmed: bool,
        );
        #[qinvokable]
        #[cxx_name = "dryRun"]
        fn dry_run(self: &Calendar, source: &QString, target: &QString);
        #[qinvokable]
        #[cxx_name = "mirrorNow"]
        fn mirror_now(self: &Calendar, source: &QString, target: &QString);
        /// Allows or forbids changing appointments of an account (default forbidden).
        #[qinvokable]
        #[cxx_name = "setEditAllowed"]
        fn set_edit_allowed(self: &Calendar, account: &QString, on: bool);
        /// Asks for a create, update or delete (`op`); `event` is the id of the agenda JSON
        /// (empty to create), `draft_json` is `{title, location, startMs, endMs, allDay}`.
        /// Only makes a proposal; nothing is written.
        #[qinvokable]
        #[cxx_name = "proposeEdit"]
        fn propose_edit(
            self: &Calendar,
            op: &QString,
            account: &QString,
            event: &QString,
            draft_json: &QString,
        );
        /// Writes the waiting proposal; `token` is the one it carries.
        #[qinvokable]
        #[cxx_name = "confirmEdit"]
        fn confirm_edit(self: &Calendar, token: &QString);
        #[qinvokable]
        #[cxx_name = "cancelEdit"]
        fn cancel_edit(self: &Calendar);
        #[qinvokable]
        #[cxx_name = "dismissEditResult"]
        fn dismiss_edit_result(self: &Calendar);
    }

    impl cxx_qt::Threading for Calendar {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{
    CalendarCommand, CalendarDraft as Draft, CalendarEditOp as EditOp, CalendarView, Command,
};

#[derive(Default)]
pub struct CalendarRust {
    available: bool,
    loading: bool,
    agenda_json: QString,
    pairs_json: QString,
    edit_json: QString,
}

fn send(c: CalendarCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Calendar(c));
    }
}

/// A time from QML as whole milliseconds; anything that is not a finite number is 0.
#[allow(clippy::cast_possible_truncation)]
fn millis(v: f64) -> i64 {
    if v.is_finite() { v as i64 } else { 0 }
}

impl qobject::Calendar {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh_view);
        self.refresh_view();
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v: CalendarView = core.calendar_view();
        self.as_mut().set_available(v.available);
        self.as_mut().set_loading(v.loading);
        self.as_mut().set_agenda_json(QString::from(&v.agenda_json));
        self.as_mut().set_pairs_json(QString::from(&v.pairs_json));
        self.as_mut().set_edit_json(QString::from(&v.edit_json));
    }

    pub fn set_range(&self, start_ms: f64, end_ms: f64) {
        send(CalendarCommand::SetRange {
            start_ms: millis(start_ms),
            end_ms: millis(end_ms),
        });
    }

    pub fn refresh(&self, force: bool) {
        send(CalendarCommand::Refresh { force });
    }

    pub fn set_busy_block(&self, source: &QString, target: &QString, on: bool) {
        send(CalendarCommand::SetBusyBlock {
            source: source.to_string(),
            target: target.to_string(),
            on,
        });
    }

    pub fn set_realtime(&self, source: &QString, target: &QString, on: bool, confirmed: bool) {
        send(CalendarCommand::SetRealtime {
            source: source.to_string(),
            target: target.to_string(),
            on,
            confirmed,
        });
    }

    pub fn dry_run(&self, source: &QString, target: &QString) {
        send(CalendarCommand::DryRun {
            source: source.to_string(),
            target: target.to_string(),
        });
    }

    pub fn mirror_now(&self, source: &QString, target: &QString) {
        send(CalendarCommand::MirrorNow {
            source: source.to_string(),
            target: target.to_string(),
        });
    }

    pub fn set_edit_allowed(&self, account: &QString, on: bool) {
        send(CalendarCommand::SetEditAllowed {
            account: account.to_string(),
            on,
        });
    }

    pub fn propose_edit(
        &self,
        op: &QString,
        account: &QString,
        event: &QString,
        draft_json: &QString,
    ) {
        let op = match op.to_string().as_str() {
            "create" => EditOp::Create,
            "update" => EditOp::Update,
            "delete" => EditOp::Delete,
            _ => return,
        };
        send(CalendarCommand::ProposeEdit {
            op,
            account: account.to_string(),
            event: event.to_string(),
            draft: draft_from_json(&draft_json.to_string()),
        });
    }

    pub fn confirm_edit(&self, token: &QString) {
        send(CalendarCommand::ConfirmEdit {
            token: token.to_string(),
        });
    }

    pub fn cancel_edit(&self) {
        send(CalendarCommand::CancelEdit);
    }

    pub fn dismiss_edit_result(&self) {
        send(CalendarCommand::DismissEditResult);
    }
}

/// The draft of the editor; anything that does not read is an empty draft, which the core
/// refuses (no title).
fn draft_from_json(text: &str) -> Draft {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return Draft::default();
    };
    let s = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let n = |k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_f64)
            .map_or(0, millis)
    };
    Draft {
        title: s("title"),
        location: s("location"),
        start_ms: n("startMs"),
        end_ms: n("endMs"),
        all_day: v.get("allDay").and_then(serde_json::Value::as_bool) == Some(true),
    }
}
