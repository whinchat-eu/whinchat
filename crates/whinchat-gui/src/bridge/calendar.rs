//! The QObject `Calendar`, a QML singleton beside `App`: the read-only calendar view over
//! all accounts and the settings of the busy-block mirroring. Like `App` it owns no state;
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
    }

    impl cxx_qt::Threading for Calendar {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{CalendarCommand, CalendarView, Command};

#[derive(Default)]
pub struct CalendarRust {
    available: bool,
    loading: bool,
    agenda_json: QString,
    pairs_json: QString,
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
}
