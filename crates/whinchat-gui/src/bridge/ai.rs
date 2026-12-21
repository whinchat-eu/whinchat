//! The QObject `Ai`, a QML singleton beside `App`: the EXPERIMENTAL local translation and the
//! local summary (off by default). Like `App` it owns no state; it mirrors `Core::ai_view` and
//! sends the person's actions as commands. See `docs/ai.md` and `docs/gui-contract.md`.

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
        #[qproperty(bool, allowed)]
        #[qproperty(QString, state_json, cxx_name = "stateJson")]
        #[qproperty(QString, translations_json, cxx_name = "translationsJson")]
        #[qproperty(QString, summary_json, cxx_name = "summaryJson")]
        type Ai = super::AiRust;

        #[qinvokable]
        fn init(self: Pin<&mut Ai>);
        /// Reads the engine, the models and the disk use again (the settings page was opened).
        #[qinvokable]
        fn refresh(self: &Ai);
        #[qinvokable]
        #[cxx_name = "setTranslationEnabled"]
        fn set_translation_enabled(self: &Ai, on: bool);
        #[qinvokable]
        #[cxx_name = "setTarget"]
        fn set_target(self: &Ai, code: &QString);
        #[qinvokable]
        #[cxx_name = "setAuto"]
        fn set_auto(self: &Ai, account: &QString, conversation: &QString, on: bool);
        #[qinvokable]
        fn translate(
            self: &Ai,
            account: &QString,
            conversation: &QString,
            message: &QString,
            source: &QString,
            automatic: bool,
        );
        #[qinvokable]
        #[cxx_name = "clearTranslation"]
        fn clear_translation(self: &Ai, key: &QString);
        #[qinvokable]
        #[cxx_name = "downloadModel"]
        fn download_model(self: &Ai, id: &QString);
        #[qinvokable]
        #[cxx_name = "cancelDownload"]
        fn cancel_download(self: &Ai, id: &QString);
        #[qinvokable]
        #[cxx_name = "deleteModel"]
        fn delete_model(self: &Ai, id: &QString);
        #[qinvokable]
        #[cxx_name = "setSummaryEnabled"]
        fn set_summary_enabled(self: &Ai, on: bool);
        #[qinvokable]
        #[cxx_name = "setSummaryServer"]
        fn set_summary_server(self: &Ai, url: &QString, allow_lan: bool, model: &QString);
        #[qinvokable]
        #[cxx_name = "setSummaryToken"]
        fn set_summary_token(self: &Ai, token: &QString);
        #[qinvokable]
        #[cxx_name = "clearSummaryToken"]
        fn clear_summary_token(self: &Ai);
        /// `mode` is `last` (with `count`) or `since` (with `since_ms`).
        #[qinvokable]
        #[cxx_name = "prepareSummary"]
        fn prepare_summary(
            self: &Ai,
            account: &QString,
            conversation: &QString,
            mode: &QString,
            count: i32,
            since_ms: f64,
        );
        #[qinvokable]
        #[cxx_name = "runSummary"]
        fn run_summary(self: &Ai);
        #[qinvokable]
        #[cxx_name = "cancelSummary"]
        fn cancel_summary(self: &Ai);
        #[qinvokable]
        #[cxx_name = "closeSummary"]
        fn close_summary(self: &Ai);
    }

    impl cxx_qt::Threading for Ai {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{AiCommand, Command, Password};

#[derive(Default)]
pub struct AiRust {
    allowed: bool,
    state_json: QString,
    translations_json: QString,
    summary_json: QString,
}

fn send(c: AiCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Ai(c));
    }
}

/// A time from QML as whole milliseconds; anything that is not a finite number is 0.
#[allow(clippy::cast_possible_truncation)]
fn millis(v: f64) -> i64 {
    if v.is_finite() { v as i64 } else { 0 }
}

impl qobject::Ai {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh_view);
        self.refresh_view();
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v = core.ai_view();
        let allowed = core.ai_allowed();
        self.as_mut().set_allowed(allowed);
        self.as_mut().set_state_json(QString::from(&v.state_json));
        self.as_mut()
            .set_translations_json(QString::from(&v.translations_json));
        self.as_mut()
            .set_summary_json(QString::from(&v.summary_json));
    }

    pub fn refresh(&self) {
        send(AiCommand::Refresh);
    }

    pub fn set_translation_enabled(&self, on: bool) {
        send(AiCommand::SetTranslationEnabled(on));
    }

    pub fn set_target(&self, code: &QString) {
        send(AiCommand::SetTarget(code.to_string()));
    }

    pub fn set_auto(&self, account: &QString, conversation: &QString, on: bool) {
        send(AiCommand::SetAuto {
            account: account.to_string(),
            conversation: conversation.to_string(),
            on,
        });
    }

    pub fn translate(
        &self,
        account: &QString,
        conversation: &QString,
        message: &QString,
        source: &QString,
        automatic: bool,
    ) {
        send(AiCommand::Translate {
            account: account.to_string(),
            conversation: conversation.to_string(),
            message: message.to_string(),
            source: source.to_string(),
            auto: automatic,
        });
    }

    pub fn clear_translation(&self, key: &QString) {
        send(AiCommand::ClearTranslation(key.to_string()));
    }

    pub fn download_model(&self, id: &QString) {
        send(AiCommand::DownloadModel(id.to_string()));
    }

    pub fn cancel_download(&self, id: &QString) {
        send(AiCommand::CancelDownload(id.to_string()));
    }

    pub fn delete_model(&self, id: &QString) {
        send(AiCommand::DeleteModel(id.to_string()));
    }

    pub fn set_summary_enabled(&self, on: bool) {
        send(AiCommand::SetSummaryEnabled(on));
    }

    pub fn set_summary_server(&self, url: &QString, allow_lan: bool, model: &QString) {
        send(AiCommand::SetSummaryServer {
            url: url.to_string(),
            allow_lan,
            model: model.to_string(),
        });
    }

    pub fn set_summary_token(&self, token: &QString) {
        send(AiCommand::SetSummaryToken(Password(token.to_string())));
    }

    pub fn clear_summary_token(&self) {
        send(AiCommand::ClearSummaryToken);
    }

    pub fn prepare_summary(
        &self,
        account: &QString,
        conversation: &QString,
        mode: &QString,
        count: i32,
        since_ms: f64,
    ) {
        send(AiCommand::PrepareSummary {
            account: account.to_string(),
            conversation: conversation.to_string(),
            mode: mode.to_string(),
            count: u32::try_from(count).unwrap_or(0),
            since_ms: millis(since_ms),
        });
    }

    pub fn run_summary(&self) {
        send(AiCommand::RunSummary);
    }

    pub fn cancel_summary(&self) {
        send(AiCommand::CancelSummary);
    }

    pub fn close_summary(&self) {
        send(AiCommand::CloseSummary);
    }
}
