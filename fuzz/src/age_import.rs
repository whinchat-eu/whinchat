//! The encrypted settings file (`core/agefile.rs`) and the reader of settings files
//! (`core/backup.rs`); the latter reaches `settings`, `store` and `agefile` as `super::`, so the
//! three sit in one module.
pub use crate::{settings, store};
#[path = "../../crates/whinchat-gui/src/core/agefile.rs"]
pub mod agefile;
#[path = "../../crates/whinchat-gui/src/core/backup.rs"]
pub mod backup;
