//! The QObject `Privacy`, a QML singleton beside `App`: the panic lock and its lock screen, the
//! passphrase, the link cleaner of the tracker remover. Like `App` it owns no state; it mirrors
//! `Core::privacy_view` and sends the person's actions as commands.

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
        #[qproperty(bool, locked)]
        #[qproperty(i32, revision)]
        #[qproperty(QString, panic_shortcut, cxx_name = "panicShortcut")]
        #[qproperty(QString, view_json, cxx_name = "viewJson")]
        type Privacy = super::PrivacyRust;

        #[qinvokable]
        fn init(self: Pin<&mut Privacy>);
        /// Locks at once (the shortcut, the tray menu, the command palette).
        #[qinvokable]
        #[cxx_name = "panicLock"]
        fn panic_lock(self: &Privacy);
        /// Tries to lift the lock; `passphrase` is empty when none is set.
        #[qinvokable]
        fn unlock(self: &Privacy, passphrase: &QString);
        /// Sets the passphrase (an empty `next` removes it); `current` is asked when one is set.
        #[qinvokable]
        #[cxx_name = "setPassphrase"]
        fn set_passphrase(self: &Privacy, current: &QString, next: &QString);
        /// `wipeCacheOnLock`, `wipeDraftsOnLock`, `rotateOnUnlock`, `disconnectOnLock`,
        /// `stripTracking`, `stripDisplay`.
        #[qinvokable]
        #[cxx_name = "setFlag"]
        fn set_flag(self: &Privacy, name: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "setShortcut"]
        fn set_shortcut(self: &Privacy, sequence: &QString);
        /// The names of the tracker remover, a JSON array of strings.
        #[qinvokable]
        #[cxx_name = "setTrackerParams"]
        fn set_tracker_params(self: &Privacy, names_json: &QString);
        #[qinvokable]
        #[cxx_name = "resetTrackerParams"]
        fn reset_tracker_params(self: &Privacy);
        #[qinvokable]
        fn refresh(self: &Privacy);
        /// `{"url","removed","unwrapped","changed"}` for a link about to be opened or copied.
        #[qinvokable]
        #[cxx_name = "cleanLink"]
        fn clean_link(self: &Privacy, url: &QString) -> QString;
        /// The rich text of a message with its links cleaned (when that display is chosen).
        #[qinvokable]
        #[cxx_name = "displayHtml"]
        fn display_html(self: &Privacy, html: &QString, revision: i32) -> QString;
    }

    impl cxx_qt::Threading for Privacy {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{Command, Password, PrivacyCommand, PrivacyView};

#[derive(Default)]
pub struct PrivacyRust {
    locked: bool,
    revision: i32,
    panic_shortcut: QString,
    view_json: QString,
}

fn send(c: PrivacyCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Privacy(c));
    }
}

impl qobject::Privacy {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh_view);
        self.refresh_view();
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v: PrivacyView = core.privacy_view();
        self.as_mut().set_locked(v.locked);
        self.as_mut().set_revision(v.revision);
        self.as_mut()
            .set_panic_shortcut(QString::from(&v.panic_shortcut));
        self.as_mut().set_view_json(QString::from(&v.json));
    }

    pub fn panic_lock(&self) {
        if let Some(core) = super::core() {
            core.panic_lock();
        }
    }

    pub fn unlock(&self, passphrase: &QString) {
        send(PrivacyCommand::Unlock(Password(passphrase.to_string())));
    }

    pub fn set_passphrase(&self, current: &QString, next: &QString) {
        send(PrivacyCommand::SetPassphrase {
            current: Password(current.to_string()),
            next: Password(next.to_string()),
        });
    }

    pub fn set_flag(&self, name: &QString, on: bool) {
        send(PrivacyCommand::SetFlag {
            name: name.to_string(),
            on,
        });
    }

    pub fn set_shortcut(&self, sequence: &QString) {
        send(PrivacyCommand::SetShortcut(sequence.to_string()));
    }

    pub fn set_tracker_params(&self, names_json: &QString) {
        let names: Vec<String> = serde_json::from_str(&names_json.to_string()).unwrap_or_default();
        send(PrivacyCommand::SetTrackerParams(names));
    }

    pub fn reset_tracker_params(&self) {
        send(PrivacyCommand::ResetTrackerParams);
    }

    pub fn refresh(&self) {
        send(PrivacyCommand::Refresh);
    }

    pub fn clean_link(&self, url: &QString) -> QString {
        let url = url.to_string();
        let out = super::core().map_or_else(
            || {
                serde_json::json!({"url": url, "removed": 0, "unwrapped": false, "changed": false})
                    .to_string()
            },
            |c| c.clean_link(&url),
        );
        QString::from(&out)
    }

    pub fn display_html(&self, html: &QString, _revision: i32) -> QString {
        let html = html.to_string();
        QString::from(&super::core().map_or_else(|| html.clone(), |c| c.display_html(&html)))
    }
}
