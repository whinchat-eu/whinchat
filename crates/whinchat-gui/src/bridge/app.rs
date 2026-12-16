//! The QObject `App`, registered as a QML singleton in `eu.whinchat.app`.
//!
//! It owns no state of its own. Properties mirror the core's [`Snapshot`];
//! invokables forward to [`Core::dispatch`]. The core calls `notify_change`
//! from any thread; the refresh then runs on the Qt thread.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    unsafe extern "C++" {
        include!("webview_init.h");
        /// Prepares Qt WebEngine; call before the application object exists.
        fn init_webview();
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(bool, signed_in, cxx_name = "signedIn")]
        #[qproperty(QString, accounts_json, cxx_name = "accountsJson")]
        #[qproperty(QString, conversations_json, cxx_name = "conversationsJson")]
        #[qproperty(QString, messages_json, cxx_name = "messagesJson")]
        #[qproperty(QString, current_conversation, cxx_name = "currentConversation")]
        #[qproperty(QString, current_title, cxx_name = "currentTitle")]
        #[qproperty(QString, presence)]
        #[qproperty(QString, connection)]
        #[qproperty(QString, sign_in_state, cxx_name = "signInState")]
        #[qproperty(QString, sign_in_url, cxx_name = "signInUrl")]
        #[qproperty(QString, sign_in_code, cxx_name = "signInCode")]
        #[qproperty(QString, error_text, cxx_name = "errorText")]
        #[qproperty(QString, language)]
        #[qproperty(QString, theme)]
        #[qproperty(i32, revision)]
        #[qproperty(bool, busy)]
        #[qproperty(QString, screenshot_spec, cxx_name = "screenshotSpec")]
        type App = super::AppRust;

        /// Connects the object to the core; call once when the UI is up.
        #[qinvokable]
        fn init(self: Pin<&mut App>);
        #[qinvokable]
        fn tr(self: &App, key: &QString, revision: i32) -> QString;
        #[qinvokable]
        #[cxx_name = "trArgs"]
        fn tr_args(self: &App, key: &QString, args_json: &QString, revision: i32) -> QString;
        #[qinvokable]
        #[cxx_name = "beginSignIn"]
        fn begin_sign_in(self: &App, kind: &QString, browser: bool);
        #[qinvokable]
        #[cxx_name = "completeSignIn"]
        fn complete_sign_in(self: &App, address: &QString);
        #[qinvokable]
        #[cxx_name = "cancelSignIn"]
        fn cancel_sign_in(self: &App);
        #[qinvokable]
        #[cxx_name = "signOut"]
        fn sign_out(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "selectConversation"]
        fn select_conversation(self: &App, id: &QString);
        #[qinvokable]
        #[cxx_name = "sendMessage"]
        fn send_message(self: &App, text: &QString);
        #[qinvokable]
        #[cxx_name = "setPresence"]
        fn set_presence_to(self: &App, name: &QString);
        #[qinvokable]
        #[cxx_name = "setLanguage"]
        fn set_language_to(self: &App, code: &QString);
        #[qinvokable]
        #[cxx_name = "setTheme"]
        fn set_theme_to(self: &App, name: &QString);
        #[qinvokable]
        #[cxx_name = "clearError"]
        fn clear_error(self: &App);
    }

    impl cxx_qt::Threading for App {}
}

use core::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};

use cxx_qt::{CxxQtThread, Threading};
use cxx_qt_lib::QString;
use whinchat_protocol::AccountKind;

use crate::core::{Command, Core};

static CORE: OnceLock<Arc<Core>> = OnceLock::new();
/// JSON of the `--screenshot` test hook (empty in normal runs).
static SCREENSHOT: OnceLock<String> = OnceLock::new();
static UI: Mutex<Option<CxxQtThread<qobject::App>>> = Mutex::new(None);

/// Prepares the embedded web view used by the sign-in window.
pub fn init_web_view() {
    qobject::init_webview();
}

/// Hands the core to the bridge; call before the QML engine loads.
pub fn install_core(core: Arc<Core>) {
    let _ = CORE.set(core);
}

/// Hands the test hook's settings to QML; call before the engine loads.
pub fn install_screenshot(spec_json: String) {
    let _ = SCREENSHOT.set(spec_json);
}

/// Called by the core, from any thread, when its state changed.
pub fn notify_change() {
    let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(thread) = ui.as_ref() {
        let _ = thread.queue(|app| app.refresh());
    }
}

#[derive(Default)]
pub struct AppRust {
    signed_in: bool,
    accounts_json: QString,
    conversations_json: QString,
    messages_json: QString,
    current_conversation: QString,
    current_title: QString,
    presence: QString,
    connection: QString,
    sign_in_state: QString,
    sign_in_url: QString,
    sign_in_code: QString,
    error_text: QString,
    language: QString,
    theme: QString,
    revision: i32,
    busy: bool,
    screenshot_spec: QString,
}

fn core() -> Option<&'static Arc<Core>> {
    CORE.get()
}

fn send(command: Command) {
    if let Some(c) = core() {
        c.dispatch(command);
    }
}

impl qobject::App {
    pub fn init(mut self: Pin<&mut Self>) {
        *UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(self.qt_thread());
        let spec = SCREENSHOT.get().map_or("", String::as_str);
        self.as_mut().set_screenshot_spec(QString::from(spec));
        self.refresh();
    }

    /// Copies the core's snapshot into the properties.
    fn refresh(mut self: Pin<&mut Self>) {
        let Some(core) = core() else { return };
        let s = core.snapshot();
        let q = |v: &str| QString::from(v);
        self.as_mut().set_signed_in(s.signed_in);
        self.as_mut().set_accounts_json(q(&s.accounts_json));
        self.as_mut()
            .set_conversations_json(q(&s.conversations_json));
        self.as_mut().set_messages_json(q(&s.messages_json));
        self.as_mut()
            .set_current_conversation(q(&s.current_conversation));
        self.as_mut().set_current_title(q(&s.current_title));
        self.as_mut().set_presence(q(&s.presence));
        self.as_mut().set_connection(q(&s.connection));
        self.as_mut().set_sign_in_state(q(&s.sign_in_state));
        self.as_mut().set_sign_in_url(q(&s.sign_in_url));
        self.as_mut().set_sign_in_code(q(&s.sign_in_code));
        self.as_mut().set_error_text(q(&s.error_text));
        self.as_mut().set_language(q(&s.language));
        self.as_mut().set_theme(q(&s.theme));
        self.as_mut().set_revision(s.revision);
        self.as_mut().set_busy(s.busy);
    }

    pub fn tr(&self, key: &QString, _revision: i32) -> QString {
        let text = core().map_or_else(|| key.to_string(), |c| c.tr(&key.to_string(), None));
        QString::from(text.as_str())
    }

    pub fn tr_args(&self, key: &QString, args_json: &QString, _revision: i32) -> QString {
        let args = args_json.to_string();
        let text = core().map_or_else(
            || key.to_string(),
            |c| c.tr(&key.to_string(), Some(args.as_str())),
        );
        QString::from(text.as_str())
    }

    pub fn begin_sign_in(&self, kind: &QString, browser: bool) {
        let kind = if kind.to_string() == "work" {
            AccountKind::Work
        } else {
            AccountKind::Personal
        };
        send(Command::BeginSignIn { kind, browser });
    }

    pub fn complete_sign_in(&self, address: &QString) {
        let a = address.to_string();
        send(Command::CompleteSignIn((!a.is_empty()).then_some(a)));
    }

    pub fn cancel_sign_in(&self) {
        send(Command::CancelSignIn);
    }

    pub fn sign_out(&self, account_id: &QString) {
        send(Command::SignOut(account_id.to_string()));
    }

    pub fn select_conversation(&self, id: &QString) {
        send(Command::Select(id.to_string()));
    }

    pub fn send_message(&self, text: &QString) {
        send(Command::Send(text.to_string()));
    }

    pub fn set_presence_to(&self, name: &QString) {
        let n = name.to_string();
        send(Command::SetPresence((n != "auto").then_some(n)));
    }

    pub fn set_language_to(&self, code: &QString) {
        send(Command::SetLanguage(code.to_string()));
    }

    pub fn set_theme_to(&self, name: &QString) {
        send(Command::SetTheme(name.to_string()));
    }

    pub fn clear_error(&self) {
        send(Command::ClearError);
    }
}
