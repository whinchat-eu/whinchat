//! The encrypted settings file (`core/agefile.rs`) and the reader of settings files
//! (`core/backup.rs`); the latter reaches `fsutil`, `settings`, `store` and `agefile` as
//! `super::`, so they sit in one module.
pub use crate::{fsutil, settings, store};
#[path = "../../crates/whinchat-gui/src/core/agefile.rs"]
pub mod agefile;
#[path = "../../crates/whinchat-gui/src/core/backup.rs"]
pub mod backup;
