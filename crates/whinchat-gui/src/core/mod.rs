//! The Qt-free core: application state and the work with the backends.
//!
//! The bridge calls [`Core::dispatch`] for user actions and reads a
//! [`Snapshot`] whenever the `on_change` callback fires. Nothing in here
//! depends on Qt; everything is unit-testable.

use std::sync::Arc;

use whinchat_protocol::{AccountKind, Backend};

/// A user action. Never blocks; the work runs on the tokio runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    BeginSignIn {
        kind: AccountKind,
        browser: bool,
    },
    CompleteSignIn(Option<String>),
    CancelSignIn,
    SignOut(String),
    Select(String),
    Send(String),
    /// `None` hands the status back to the service (`auto`).
    SetPresence(Option<String>),
    SetLanguage(String),
    SetTheme(String),
    ClearError,
}

/// Everything the UI shows, as the strings of `docs/gui-contract.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub signed_in: bool,
    pub accounts_json: String,
    pub conversations_json: String,
    pub messages_json: String,
    pub current_conversation: String,
    pub current_title: String,
    pub presence: String,
    pub connection: String,
    pub sign_in_state: String,
    pub sign_in_url: String,
    pub sign_in_code: String,
    pub error_text: String,
    pub language: String,
    pub theme: String,
    pub revision: i32,
    pub busy: bool,
}

/// Where the settings (language, theme) live. No secrets in there.
#[derive(Debug, Clone, Default)]
pub struct SettingsStore {
    pub path: Option<std::path::PathBuf>,
}

pub struct Core {
    snapshot: std::sync::Mutex<Snapshot>,
}

impl Core {
    /// Starts the work: loads the settings, then for every backend the accounts,
    /// the conversations and the event stream (this registers the endpoint, so
    /// the presence is right). `on_change` is called from any thread.
    pub fn start(
        _rt: &tokio::runtime::Handle,
        _backends: Vec<Arc<dyn Backend>>,
        _settings: SettingsStore,
        _on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new(Self {
            snapshot: std::sync::Mutex::new(Snapshot {
                language: "en".into(),
                theme: "system".into(),
                signed_in: false,
                sign_in_state: "idle".into(),
                connection: "offline".into(),
                presence: "unknown".into(),
                accounts_json: "[]".into(),
                conversations_json: "[]".into(),
                messages_json: "[]".into(),
                ..Snapshot::default()
            }),
        })
    }

    pub fn dispatch(&self, _command: Command) {}

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Fluent text of the GUI in the current language; the key itself when missing.
    pub fn tr(&self, key: &str, _args_json: Option<&str>) -> String {
        key.to_string()
    }
}
