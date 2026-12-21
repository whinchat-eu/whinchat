//! The local AI features as the core's interface: the commands, the view and the plug-in points of
//! tests. The work itself is in `hub/ai.rs`; the engines are in the crates `whinchat-ai` (models,
//! summary) and `whinchat-translate` (the sandboxed worker). See `docs/ai.md`.

use std::sync::Arc;

use whinchat_ai::{Fetch, Registry, SummaryClient};
use whinchat_translate::Translate;

use super::Password;

/// A user action of the local AI features. Off until the person switches a feature on;
/// refused while the policy forbids AI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiCommand {
    /// Reads the engine, the models and the disk use again (the settings page was opened).
    Refresh,
    SetTranslationEnabled(bool),
    /// The language to translate into; `""` is the language of the interface.
    SetTarget(String),
    /// "Translate incoming messages" of one conversation.
    SetAuto {
        account: String,
        conversation: String,
        on: bool,
    },
    /// Translates one message of an open conversation (the core reads its text itself). `source` is a language code or `""` (detect). `auto` is true
    /// for the conversation toggle; the core checks the toggle itself.
    Translate {
        account: String,
        conversation: String,
        message: String,
        source: String,
        auto: bool,
    },
    /// Forgets one shown translation (the key of the translations view).
    ClearTranslation(String),
    /// The person confirmed the download dialog (host, size and checksums shown).
    DownloadModel(String),
    CancelDownload(String),
    DeleteModel(String),
    SetSummaryEnabled(bool),
    /// The address of the model server, the LAN confirmation and the model name.
    SetSummaryServer {
        url: String,
        allow_lan: bool,
        model: String,
    },
    /// Stores the bearer token in the secret store.
    SetSummaryToken(Password),
    ClearSummaryToken,
    /// Chooses the messages (`mode` `last` with `count`, or `since` with `since_ms`) of the
    /// selected conversation and shows what would be sent; nothing is sent yet.
    PrepareSummary {
        account: String,
        conversation: String,
        mode: String,
        count: u32,
        since_ms: i64,
    },
    /// Sends what [`AiCommand::PrepareSummary`] showed.
    RunSummary,
    CancelSummary,
    /// Closes the dialog and forgets the summary.
    CloseSummary,
    /// Forgets every translation and summary in memory (lock, panic lock, wipe).
    #[allow(dead_code)] // sent by the lock and panic lock of the privacy work once merged
    Forget,
}

/// What the `Ai` singleton shows. All JSON, see `docs/gui-contract.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiView {
    pub state_json: String,
    pub translations_json: String,
    pub summary_json: String,
}

/// Where the secret of the summary server (a bearer token) is kept.
pub trait SecretStore: Send + Sync {
    fn get(&self) -> Option<String>;
    fn set(&self, secret: &str) -> bool;
    fn delete(&self) -> bool;
}

/// Plug-in points for tests; a real run leaves all of them empty.
#[derive(Clone, Default)]
pub struct AiConfig {
    /// Translates in this process instead of in the sandboxed worker.
    pub translator: Option<Arc<dyn Translate>>,
    /// Gets model files from here instead of the network.
    pub fetcher: Option<Arc<dyn Fetch>>,
    pub summary: Option<Arc<SummaryClient>>,
    pub secrets: Option<Arc<dyn SecretStore>>,
    /// Says whether an engine is installed (the real run looks for the program).
    pub engine_present: Option<bool>,
    /// The registry (the real run reads the bundled file and the person's own file).
    pub registry: Option<Registry>,
}
