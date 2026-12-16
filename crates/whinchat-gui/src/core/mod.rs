//! The Qt-free core: application state and the work with the backends.
//!
//! The bridge calls [`Core::dispatch`] for user actions and reads a
//! [`Snapshot`] whenever the `on_change` callback fires. Nothing in here
//! depends on Qt; everything is unit-testable.

pub mod demo;
mod hub;
mod i18n;
mod ids;
pub mod options;
mod settings;
mod state;
#[cfg(test)]
mod tests;

pub use hub::Core;
use whinchat_protocol::AccountKind;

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
    /// The settings file; `None` is `$XDG_CONFIG_HOME/whinchat/gui.json`.
    pub path: Option<std::path::PathBuf>,
    /// Language (`en`, `de`) for this run only; never saved.
    pub language_override: Option<String>,
    /// Theme (`system`, `light`, `dark`) for this run only; never saved.
    pub theme_override: Option<String>,
}
