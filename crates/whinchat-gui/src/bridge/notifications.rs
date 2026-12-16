//! The QObject `Notifications`, a QML singleton beside `App`: notification settings, the
//! pause, the unread number for the tray and the window title, and the request to show the
//! window. Like `App` it owns no state; it mirrors `Core::notify_view`.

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
        #[qproperty(QString, prefs_json, cxx_name = "prefsJson")]
        #[qproperty(f64, paused_until_ms, cxx_name = "pausedUntilMs")]
        #[qproperty(bool, close_to_tray, cxx_name = "closeToTray")]
        #[qproperty(i32, unread)]
        #[qproperty(QString, tray_icon, cxx_name = "trayIcon")]
        #[qproperty(i32, show_request, cxx_name = "showRequest")]
        #[qproperty(QString, recorded_json, cxx_name = "recordedJson")]
        #[qproperty(bool, tray_available, cxx_name = "trayAvailable")]
        type Notifications = super::NotificationsRust;

        #[qinvokable]
        fn init(self: Pin<&mut Notifications>);
        #[qinvokable]
        #[cxx_name = "setEnabled"]
        fn set_enabled(self: &Notifications, area: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "setHideContent"]
        fn set_hide_content(self: &Notifications, area: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "setSchedule"]
        fn set_schedule(self: &Notifications, area: &QString, rules_json: &QString);
        #[qinvokable]
        #[cxx_name = "resetArea"]
        fn reset_area(self: &Notifications, area: &QString);
        #[qinvokable]
        #[cxx_name = "setCloseToTray"]
        fn set_close_to_tray_to(self: &Notifications, on: bool);
        #[qinvokable]
        fn pause(self: &Notifications, how: &QString);
        #[qinvokable]
        #[cxx_name = "windowActive"]
        fn window_active(self: &Notifications, on: bool);
        #[qinvokable]
        #[cxx_name = "openConversation"]
        fn open_conversation(self: &Notifications, account_id: &QString, conv_id: &QString);
        #[qinvokable]
        #[cxx_name = "showWindow"]
        fn show_window(self: &Notifications);
        /// The tray icon is there (or not); logs once when it is not.
        #[qinvokable]
        #[cxx_name = "reportTray"]
        fn report_tray(self: Pin<&mut Notifications>, available: bool);
    }

    impl cxx_qt::Threading for Notifications {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{Command, NotifyCommand, NotifyView};

#[derive(Default)]
pub struct NotificationsRust {
    prefs_json: QString,
    paused_until_ms: f64,
    close_to_tray: bool,
    unread: i32,
    tray_icon: QString,
    show_request: i32,
    recorded_json: QString,
    tray_available: bool,
}

fn send(c: NotifyCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Notify(c));
    }
}

fn q(v: &str) -> QString {
    QString::from(v)
}

impl qobject::Notifications {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh);
        self.refresh();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v: NotifyView = core.notify_view();
        self.as_mut().set_prefs_json(q(&v.prefs_json));
        #[allow(clippy::cast_precision_loss)] // milliseconds since 1970 fit a double exactly
        self.as_mut().set_paused_until_ms(v.paused_until_ms as f64);
        self.as_mut().set_close_to_tray(v.close_to_tray);
        self.as_mut()
            .set_unread(i32::try_from(v.unread).unwrap_or(i32::MAX));
        self.as_mut().set_tray_icon(q(&v.tray_icon));
        self.as_mut().set_show_request(v.show_request);
        self.as_mut().set_recorded_json(q(&v.recorded_json));
    }

    pub fn set_enabled(&self, area: &QString, on: bool) {
        send(NotifyCommand::SetEnabled {
            area: area.to_string(),
            on,
        });
    }

    pub fn set_hide_content(&self, area: &QString, on: bool) {
        send(NotifyCommand::SetHideContent {
            area: area.to_string(),
            on,
        });
    }

    pub fn set_schedule(&self, area: &QString, rules_json: &QString) {
        send(NotifyCommand::SetSchedule {
            area: area.to_string(),
            rules_json: rules_json.to_string(),
        });
    }

    pub fn reset_area(&self, area: &QString) {
        send(NotifyCommand::ForgetArea(area.to_string()));
    }

    pub fn set_close_to_tray_to(&self, on: bool) {
        send(NotifyCommand::SetCloseToTray(on));
    }

    pub fn pause(&self, how: &QString) {
        send(NotifyCommand::Pause(how.to_string()));
    }

    pub fn window_active(&self, on: bool) {
        send(NotifyCommand::WindowActive(on));
    }

    pub fn open_conversation(&self, account_id: &QString, conv_id: &QString) {
        send(NotifyCommand::Open {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
        });
    }

    pub fn show_window(&self) {
        send(NotifyCommand::Show);
    }

    pub fn report_tray(mut self: Pin<&mut Self>, available: bool) {
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        self.as_mut().set_tray_available(available);
        if !available && !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::info!(
                "no tray on this desktop (no StatusNotifier host): the window closes normally"
            );
        }
    }
}
