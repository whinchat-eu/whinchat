//! Local translation and summary, opt-in, offline. See `docs/ai.md`.
//!
//! * [`registry`]: which translation models exist (file names, SHA-256, sizes, one host each).
//! * [`fetch`] and [`models`]: the download behind the "Download model" button and the
//!   installed models. Nothing is downloaded without a click; every file is verified before it
//!   becomes visible.
//! * [`detect`]: the language of a text, on the device.
//! * [`local`] and [`summary`]: the summary through a model server on this machine (or, when
//!   confirmed, a private address of the local network).
//!
//! The engine that translates lives in its own sandboxed process (`whinchat-translate`).

pub mod detect;
pub mod fetch;
pub mod local;
pub mod models;
pub mod registry;
pub mod settings;
pub mod summary;

pub use fetch::{Contact, Fetch, FetchError, HttpsFetcher, LogFn};
pub use local::{Class, Endpoint, EndpointError, classify};
pub use models::{CONFIG_FILE, InstallError, Installed, ModelStore, Progress};
pub use registry::{Model, ModelFile, Registry, RegistryError};
pub use summary::{Client as SummaryClient, Item, Prepared, SummaryError};

#[cfg(test)]
mod tests;
