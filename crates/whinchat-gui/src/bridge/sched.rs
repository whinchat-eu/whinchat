//! The QObjects `Scheduler` and `Rules`, QML singletons beside `App`: the scheduled messages
//! (the list, the questions about missed times, the time a person picks) and the rules that
//! filter incoming messages. Like `App` they own no state; they mirror `Core::sched_view` and
//! `Core::rules_view` and send the person's actions as commands.

// Times arrive as doubles (QML numbers).
#![allow(clippy::float_cmp)]
// An invokable takes what the person typed, one value each.
#![allow(clippy::too_many_arguments)]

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
        #[qproperty(QString, items_json, cxx_name = "itemsJson")]
        #[qproperty(QString, missed_json, cxx_name = "missedJson")]
        #[qproperty(QString, by_conv_json, cxx_name = "byConvJson")]
        #[qproperty(QString, status)]
        #[qproperty(QString, result_json, cxx_name = "resultJson")]
        type Scheduler = super::SchedulerRust;

        #[qinvokable]
        fn init(self: Pin<&mut Scheduler>);
        /// Keeps a message for later; `files_json` is a JSON array of paths, `due_ms` the
        /// moment (milliseconds since the epoch). The outcome comes back as `resultJson`
        /// with the same `token`.
        #[qinvokable]
        fn add(
            self: &Scheduler,
            token: &QString,
            account_id: &QString,
            conv_id: &QString,
            text: &QString,
            picked_json: &QString,
            reply_to: &QString,
            files_json: &QString,
            due_ms: f64,
        );
        #[qinvokable]
        #[cxx_name = "setTime"]
        fn set_time(self: &Scheduler, id: &QString, due_ms: f64);
        #[qinvokable]
        #[cxx_name = "setText"]
        fn set_text(self: &Scheduler, id: &QString, text: &QString);
        #[qinvokable]
        #[cxx_name = "sendNow"]
        fn send_now(self: &Scheduler, id: &QString);
        #[qinvokable]
        fn cancel(self: &Scheduler, id: &QString);
        /// The answer about a missed time: `choice` is `send`, `reschedule` (with `due_ms`)
        /// or `discard`.
        #[qinvokable]
        fn resolve(self: &Scheduler, id: &QString, choice: &QString, due_ms: f64);
        #[qinvokable]
        #[cxx_name = "clearResult"]
        fn clear_result(self: &Scheduler);
        /// The presets of the dialog as JSON `[{"id","ms"}]`.
        #[qinvokable]
        fn presets(self: &Scheduler) -> QString;
        /// The moment of a local date and time as JSON `{"ok","ms","shifted","ambiguous"}`.
        #[qinvokable]
        #[cxx_name = "resolveLocal"]
        fn resolve_local(
            self: &Scheduler,
            year: i32,
            month: i32,
            day: i32,
            hour: i32,
            minute: i32,
        ) -> QString;
    }

    impl cxx_qt::Threading for Scheduler {}

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, rules_json, cxx_name = "rulesJson")]
        #[qproperty(QString, status_json, cxx_name = "statusJson")]
        #[qproperty(QString, test_json, cxx_name = "testJson")]
        #[qproperty(i32, route_count, cxx_name = "routeCount")]
        #[qproperty(bool, rejected)]
        type Rules = super::RulesRust;

        #[qinvokable]
        fn init(self: Pin<&mut Rules>);
        /// Adds a rule or replaces the one with the same id (one rule as JSON).
        #[qinvokable]
        fn save(self: &Rules, rule_json: &QString);
        #[qinvokable]
        #[cxx_name = "remove"]
        fn delete(self: &Rules, id: &QString);
        #[qinvokable]
        #[cxx_name = "moveRule"]
        fn move_rule(self: &Rules, id: &QString, up: bool);
        #[qinvokable]
        #[cxx_name = "setEnabled"]
        fn set_enabled(self: &Rules, id: &QString, on: bool);
        /// Which of the recent messages the rule would catch (`testJson`).
        #[qinvokable]
        fn test(self: &Rules, rule_json: &QString);
        #[qinvokable]
        #[cxx_name = "exportTo"]
        fn export_to(self: &Rules, path: &QString);
        #[qinvokable]
        #[cxx_name = "importFrom"]
        fn import_from(self: &Rules, path: &QString, replace: bool);
        #[qinvokable]
        #[cxx_name = "clearRoutes"]
        fn clear_routes(self: &Rules);
        #[qinvokable]
        #[cxx_name = "clearStatus"]
        fn clear_status(self: &Rules);
    }

    impl cxx_qt::Threading for Rules {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{Command, MissedChoice, RulesCommand, SchedCommand, SchedView};

#[derive(Default)]
pub struct SchedulerRust {
    items_json: QString,
    missed_json: QString,
    by_conv_json: QString,
    status: QString,
    result_json: QString,
}

#[derive(Default)]
pub struct RulesRust {
    rules_json: QString,
    status_json: QString,
    test_json: QString,
    route_count: i32,
    rejected: bool,
}

fn q(v: &str) -> QString {
    QString::from(v)
}

fn s(v: &QString) -> String {
    v.to_string()
}

/// A time from QML as whole milliseconds; anything that is not a finite number is 0 (which
/// the core refuses as a time in the past).
#[allow(clippy::cast_possible_truncation)]
fn millis(v: f64) -> i64 {
    if v.is_finite() { v as i64 } else { 0 }
}

fn sched(c: SchedCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Sched(c));
    }
}

fn rules(c: RulesCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Rules(c));
    }
}

impl qobject::Scheduler {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh_view);
        self.refresh_view();
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v: SchedView = core.sched_view();
        self.as_mut().set_items_json(q(&v.items_json));
        self.as_mut().set_missed_json(q(&v.missed_json));
        self.as_mut().set_by_conv_json(q(&v.by_conv_json));
        self.as_mut().set_status(q(&v.status));
        self.as_mut().set_result_json(q(&v.result_json));
    }

    pub fn add(
        &self,
        token: &QString,
        account_id: &QString,
        conv_id: &QString,
        text: &QString,
        picked_json: &QString,
        reply_to: &QString,
        files_json: &QString,
        due_ms: f64,
    ) {
        let files: Vec<String> = serde_json::from_str::<Vec<String>>(&s(files_json))
            .unwrap_or_default()
            .into_iter()
            .take(64)
            .collect();
        sched(SchedCommand::Add {
            token: s(token),
            account: s(account_id),
            conversation: s(conv_id),
            text: s(text),
            picked_json: s(picked_json),
            reply_to: s(reply_to),
            files,
            due_ms: millis(due_ms),
        });
    }

    pub fn set_time(&self, id: &QString, due_ms: f64) {
        sched(SchedCommand::SetTime {
            id: s(id),
            due_ms: millis(due_ms),
        });
    }

    pub fn set_text(&self, id: &QString, text: &QString) {
        sched(SchedCommand::SetText {
            id: s(id),
            text: s(text),
        });
    }

    pub fn send_now(&self, id: &QString) {
        sched(SchedCommand::SendNow { id: s(id) });
    }

    pub fn cancel(&self, id: &QString) {
        sched(SchedCommand::Cancel { id: s(id) });
    }

    pub fn resolve(&self, id: &QString, choice: &QString, due_ms: f64) {
        let choice = match s(choice).as_str() {
            "send" => MissedChoice::SendNow,
            "reschedule" => MissedChoice::Reschedule(millis(due_ms)),
            "discard" => MissedChoice::Discard,
            _ => return,
        };
        sched(SchedCommand::Resolve { id: s(id), choice });
    }

    pub fn clear_result(&self) {
        sched(SchedCommand::ClearResult);
    }

    pub fn presets(&self) -> QString {
        super::core().map_or_else(QString::default, |c| q(&c.sched_presets_json()))
    }

    pub fn resolve_local(
        &self,
        year: i32,
        month: i32,
        day: i32,
        hour: i32,
        minute: i32,
    ) -> QString {
        let u = |v: i32| u32::try_from(v).unwrap_or(u32::MAX);
        super::core().map_or_else(QString::default, |c| {
            q(&c.sched_resolve_json(year, u(month), u(day), u(hour), u(minute)))
        })
    }
}

impl qobject::Rules {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh_view);
        self.refresh_view();
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v = core.rules_view();
        self.as_mut().set_rules_json(q(&v.rules_json));
        self.as_mut().set_status_json(q(&v.status_json));
        self.as_mut().set_test_json(q(&v.test_json));
        self.as_mut()
            .set_route_count(i32::try_from(v.route_count).unwrap_or(i32::MAX));
        self.as_mut().set_rejected(v.rejected);
    }

    pub fn save(&self, rule_json: &QString) {
        rules(RulesCommand::Save {
            rule_json: s(rule_json),
        });
    }

    pub fn delete(&self, id: &QString) {
        rules(RulesCommand::Delete { id: s(id) });
    }

    pub fn move_rule(&self, id: &QString, up: bool) {
        rules(RulesCommand::Move { id: s(id), up });
    }

    pub fn set_enabled(&self, id: &QString, on: bool) {
        rules(RulesCommand::SetEnabled { id: s(id), on });
    }

    pub fn test(&self, rule_json: &QString) {
        rules(RulesCommand::Test {
            rule_json: s(rule_json),
        });
    }

    pub fn export_to(&self, path: &QString) {
        rules(RulesCommand::Export { path: s(path) });
    }

    pub fn import_from(&self, path: &QString, replace: bool) {
        rules(RulesCommand::Import {
            path: s(path),
            replace,
        });
    }

    pub fn clear_routes(&self) {
        rules(RulesCommand::ClearRoutes);
    }

    pub fn clear_status(&self) {
        rules(RulesCommand::ClearStatus);
    }
}
