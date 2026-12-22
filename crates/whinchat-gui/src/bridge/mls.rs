//! The QObject `Mls`, a QML singleton beside `App`: the Whinchat-to-Whinchat encryption with
//! MLS (EXPERIMENTAL, off by default, `docs/mls.md`). It owns no state; it mirrors
//! `Core::mls_view_json` and hands the person's decisions to the core.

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
        #[qproperty(bool, enabled)]
        #[qproperty(QString, view_json, cxx_name = "viewJson")]
        type Mls = super::MlsRust;

        #[qinvokable]
        fn init(self: Pin<&mut Mls>);
        #[qinvokable]
        #[cxx_name = "switchOn"]
        fn switch_on(self: &Mls, on: bool);
        /// `action`: `start`, `rebuild`, `accept`, `decline` or `end`.
        #[qinvokable]
        fn act(self: &Mls, account: &QString, conversation: &QString, action: &QString);
        /// `unknown`, `seen`, `verified` or `blocked` (the levels of the key manager).
        #[qinvokable]
        #[cxx_name = "setLevel"]
        fn set_level(self: &Mls, key: &QString, level: &QString);
        /// `match`, `mismatch` or `invalid`.
        #[qinvokable]
        #[cxx_name = "checkCode"]
        fn check_code(self: &Mls, key: &QString, text: &QString) -> QString;
        /// `{rows}` of the QR code of the safety number.
        #[qinvokable]
        #[cxx_name = "qrJson"]
        fn qr_json(self: &Mls, key: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "forgetUnreadable"]
        fn forget_unreadable(self: &Mls);
    }

    impl cxx_qt::Threading for Mls {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

#[derive(Default)]
pub struct MlsRust {
    enabled: bool,
    view_json: QString,
}

impl qobject::Mls {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh_view);
        self.refresh_view();
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let enabled = core.mls().enabled();
        let json = QString::from(&core.mls_view_json());
        if *self.view_json() != json {
            self.as_mut().set_view_json(json);
        }
        self.as_mut().set_enabled(enabled);
    }

    pub fn switch_on(&self, on: bool) {
        if let Some(c) = super::core() {
            c.mls().set_enabled(on);
        }
    }

    pub fn act(&self, account: &QString, conversation: &QString, action: &QString) {
        if let Some(c) = super::core() {
            c.mls_action(
                &account.to_string(),
                &conversation.to_string(),
                &action.to_string(),
            );
        }
    }

    pub fn set_level(&self, key: &QString, level: &QString) {
        if let Some(c) = super::core() {
            c.mls_set_level(&key.to_string(), &level.to_string());
        }
    }

    pub fn check_code(&self, key: &QString, text: &QString) -> QString {
        let answer =
            super::core().and_then(|c| c.mls().check_code(&key.to_string(), &text.to_string()));
        QString::from(match answer {
            Some(true) => "match",
            Some(false) => "mismatch",
            None => "invalid",
        })
    }

    pub fn qr_json(&self, key: &QString) -> QString {
        let rows = super::core()
            .and_then(|c| c.mls().code_text(&key.to_string()))
            .and_then(|t| crate::core::pgp::qr_rows(&t))
            .unwrap_or_default();
        QString::from(&serde_json::json!({ "rows": rows }).to_string())
    }

    pub fn forget_unreadable(&self) {
        if let Some(c) = super::core() {
            c.mls().forget_unreadable();
        }
    }
}
