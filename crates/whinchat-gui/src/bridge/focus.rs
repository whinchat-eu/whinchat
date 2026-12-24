//! The QObject `Focus`, a QML singleton beside `App`: the focus profiles, the one that is on,
//! and the alarm mode. Like `App` it owns no state; it mirrors `Core::focus_view`.

// The generated property code compares the doubles it holds.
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
        #[qproperty(QString, profiles_json, cxx_name = "profilesJson")]
        #[qproperty(QString, active_json, cxx_name = "activeJson")]
        #[qproperty(QString, alarm_json, cxx_name = "alarmJson")]
        #[qproperty(QString, peers_json, cxx_name = "peersJson")]
        #[qproperty(QString, active_id, cxx_name = "activeId")]
        #[qproperty(QString, active_name, cxx_name = "activeName")]
        #[qproperty(f64, end_ms, cxx_name = "endMs")]
        type Focus = super::FocusRust;

        #[qinvokable]
        fn init(self: Pin<&mut Focus>);
        /// Starts a profile; `minutes` 0 uses the end the profile has.
        #[qinvokable]
        fn start(self: &Focus, id: &QString, minutes: i32);
        /// Ends the profile that is on and puts the presences back.
        #[qinvokable]
        fn end(self: &Focus);
        /// Sets one presence on the accounts of `accounts_json` (a JSON array of ids) until
        /// `until` (`30m`, `1h`, `2h`, `4h`, `tomorrow`).
        #[qinvokable]
        fn share(self: &Focus, presence: &QString, accounts_json: &QString, until: &QString);
        /// Saves a profile (JSON); an unknown or empty `id` makes a new one.
        #[qinvokable]
        #[cxx_name = "saveProfile"]
        fn save_profile(self: &Focus, json: &QString);
        #[qinvokable]
        #[cxx_name = "deleteProfile"]
        fn delete_profile(self: &Focus, id: &QString);
        #[qinvokable]
        #[cxx_name = "setAlarmEnabled"]
        fn set_alarm_enabled(self: &Focus, on: bool);
        #[qinvokable]
        #[cxx_name = "setAlarmSound"]
        fn set_alarm_sound(self: &Focus, on: bool);
        #[qinvokable]
        #[cxx_name = "setAlarmContact"]
        fn set_alarm_contact(self: &Focus, id: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "setAlarmSender"]
        fn set_alarm_sender(
            self: &Focus,
            account_id: &QString,
            person: &QString,
            name: &QString,
            on: bool,
        );
        #[qinvokable]
        #[cxx_name = "addKeyword"]
        fn add_keyword(self: &Focus, text: &QString, whole_word: bool);
        #[qinvokable]
        #[cxx_name = "removeKeyword"]
        fn remove_keyword(self: &Focus, index: i32);
        #[qinvokable]
        #[cxx_name = "testAlarm"]
        fn test_alarm(self: &Focus);
    }

    impl cxx_qt::Threading for Focus {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{Command, FocusCommand, FocusView};

#[derive(Default)]
pub struct FocusRust {
    profiles_json: QString,
    active_json: QString,
    alarm_json: QString,
    peers_json: QString,
    active_id: QString,
    active_name: QString,
    end_ms: f64,
}

fn send(c: FocusCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Focus(c));
    }
}

fn q(v: &str) -> QString {
    QString::from(v)
}

impl qobject::Focus {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh_view);
        self.refresh_view();
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v: FocusView = core.focus_view();
        self.as_mut().set_profiles_json(q(&v.profiles_json));
        self.as_mut().set_active_json(q(&v.active_json));
        self.as_mut().set_alarm_json(q(&v.alarm_json));
        self.as_mut().set_peers_json(q(&v.peers_json));
        self.as_mut().set_active_id(q(&v.active_id));
        self.as_mut().set_active_name(q(&v.active_name));
        #[allow(clippy::cast_precision_loss)] // milliseconds since 1970 fit a double exactly
        self.as_mut().set_end_ms(v.end_ms as f64);
    }

    pub fn start(&self, id: &QString, minutes: i32) {
        send(FocusCommand::Start {
            id: id.to_string(),
            minutes: u32::try_from(minutes).unwrap_or(0),
        });
    }

    pub fn end(&self) {
        send(FocusCommand::End);
    }

    pub fn share(&self, presence: &QString, accounts_json: &QString, until: &QString) {
        let accounts: Vec<String> =
            serde_json::from_str(&accounts_json.to_string()).unwrap_or_default();
        send(FocusCommand::Share {
            presence: presence.to_string(),
            accounts,
            until: until.to_string(),
        });
    }

    pub fn save_profile(&self, json: &QString) {
        send(FocusCommand::Save(json.to_string()));
    }

    pub fn delete_profile(&self, id: &QString) {
        send(FocusCommand::Delete(id.to_string()));
    }

    pub fn set_alarm_enabled(&self, on: bool) {
        send(FocusCommand::SetAlarmEnabled(on));
    }

    pub fn set_alarm_sound(&self, on: bool) {
        send(FocusCommand::SetAlarmSound(on));
    }

    pub fn set_alarm_contact(&self, id: &QString, on: bool) {
        send(FocusCommand::SetAlarmContact {
            id: id.to_string(),
            on,
        });
    }

    pub fn set_alarm_sender(
        &self,
        account_id: &QString,
        person: &QString,
        name: &QString,
        on: bool,
    ) {
        send(FocusCommand::SetAlarmSender {
            account: account_id.to_string(),
            person: person.to_string(),
            name: name.to_string(),
            on,
        });
    }

    pub fn add_keyword(&self, text: &QString, whole_word: bool) {
        send(FocusCommand::AddKeyword {
            text: text.to_string(),
            whole_word,
        });
    }

    pub fn remove_keyword(&self, index: i32) {
        if let Ok(i) = usize::try_from(index) {
            send(FocusCommand::RemoveKeyword(i));
        }
    }

    pub fn test_alarm(&self) {
        send(FocusCommand::TestAlarm);
    }
}
