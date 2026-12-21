//! Shared helpers of the fuzz targets, and the front end's file readers.
//!
//! The Qt front end cannot be built without Qt, so the three readers of its
//! files (store, traffic log, settings) are compiled here from their own
//! source files; they depend on `fsutil` and `ui` (a settings field) and nothing
//! else of the front end.

#![allow(dead_code, unexpected_cfgs, clippy::all, clippy::pedantic)]

#[path = "../../crates/whinchat-gui/src/core/fsutil.rs"]
pub mod fsutil;
/// The two helpers of the core's `state` module that `notify` uses (the module
/// itself needs the whole core).
pub mod state {
    pub fn now_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
    }

    pub fn conv_key(account: &str, conversation: &str) -> String {
        format!("{account}|{conversation}")
    }
}
/// The Markdown reader and the mention resolver of the composer (`core/markdown.rs`,
/// `core/mention.rs`): pure functions of text, compiled from their own files.
#[path = "../../crates/whinchat-gui/src/core/markdown.rs"]
pub mod markdown;
#[path = "../../crates/whinchat-gui/src/core/mention.rs"]
pub mod mention;
#[path = "../../crates/whinchat-gui/src/core/alarm.rs"]
pub mod alarm;
#[path = "../../crates/whinchat-gui/src/core/focus.rs"]
pub mod focus;
/// The detached chat windows of the settings file (`core/winprefs.rs`): pure data.
#[path = "../../crates/whinchat-gui/src/core/winprefs.rs"]
pub mod winprefs;
/// The contact book and its suggestions (`core/contacts/{book,suggest}.rs`): pure data.
#[path = "../../crates/whinchat-gui/src/core/contacts/book.rs"]
pub mod book;
#[path = "../../crates/whinchat-gui/src/core/contacts/suggest.rs"]
pub mod suggest;
#[path = "../../crates/whinchat-gui/src/core/notify.rs"]
pub mod notify;
/// The tracker remover for links and the choices file of the panic lock
/// (`core/tracker.rs`, `core/privprefs.rs`): pure functions of text and JSON.
#[path = "../../crates/whinchat-gui/src/core/privprefs.rs"]
pub mod privprefs;
#[path = "../../crates/whinchat-gui/src/core/shred.rs"]
pub mod shred;
#[path = "../../crates/whinchat-gui/src/core/tracker.rs"]
pub mod tracker;
#[path = "../../crates/whinchat-gui/src/core/comfort.rs"]
pub mod comfort;
#[path = "../../crates/whinchat-gui/src/core/settings.rs"]
pub mod settings;
#[path = "../../crates/whinchat-gui/src/core/update_parse.rs"]
pub mod update_parse;
#[path = "../../crates/whinchat-gui/src/core/ui.rs"]
pub mod ui;
#[path = "../../crates/whinchat-gui/src/core/store.rs"]
pub mod store;
#[path = "../../crates/whinchat-gui/src/core/traffic.rs"]
pub mod traffic;

/// The pure parts of quick access (`core/quick/`): the snippet expander and import reader, the
/// fuzzy matcher and the lists with their limits. `data.rs` reaches the expander as
/// `super::snippet`, so the three sit at the top and `quick` gathers them.
#[path = "../../crates/whinchat-gui/src/core/quick/snippet.rs"]
pub mod snippet;
#[path = "../../crates/whinchat-gui/src/core/quick/fuzzy.rs"]
pub mod fuzzy;
#[path = "../../crates/whinchat-gui/src/core/quick/data.rs"]
pub mod data;
pub mod quick {
    pub use crate::{data, fuzzy, snippet};
}

/// The message cache's segment reader, compiled from its own source files; they depend on
/// `crate::core::fsutil` (re-exported here) and the protocol crate.
pub mod core {
    pub use crate::fsutil;
    pub use crate::shred;
}
#[path = "../../crates/whinchat-gui/src/core/cache/crypto.rs"]
pub mod crypto;
#[path = "../../crates/whinchat-gui/src/core/cache/record.rs"]
pub mod record;
#[path = "../../crates/whinchat-gui/src/core/cache/segment.rs"]
pub mod segment;

use std::path::PathBuf;

/// The input as text; `None` for bytes that are not UTF-8 (the parsers take `&str`).
pub fn text(data: &[u8]) -> Option<&str> {
    std::str::from_utf8(data).ok()
}

/// Splits at the first newline: the arguments of a two-argument parser.
pub fn split2(s: &str) -> (&str, &str) {
    s.split_once('\n').unwrap_or((s, ""))
}

/// A file of this process under the temporary folder (tmpfs where there is
/// one), which a reader of a file is pointed to.
pub fn scratch_file(name: &str) -> PathBuf {
    let dir = if std::path::Path::new("/dev/shm").is_dir() {
        PathBuf::from("/dev/shm")
    } else {
        std::env::temp_dir()
    };
    dir.join(format!("whinchat-fuzz-{}-{name}", std::process::id()))
}

/// Writes `data` to the scratch file `name` and returns its path.
pub fn file_with(name: &str, data: &[u8]) -> PathBuf {
    let path = scratch_file(name);
    std::fs::write(&path, data).expect("scratch file is writable");
    path
}
/// The PNG chunk filter of the decoder process (`whinchat-decoder/src/png_filter.rs`).
#[path = "../../crates/whinchat-decoder/src/png_filter.rs"]
pub mod png_filter;
/// The rules of the message filter (`core/rules.rs`): the strict reader of a rules file, which
/// depends on `serde_json` and `getrandom` only.
#[path = "../../crates/whinchat-gui/src/core/rules.rs"]
pub mod rules;

/// The judge of the loopback request of a single sign-on (`core/sso/request.rs`): std only.
#[path = "../../crates/whinchat-gui/src/core/sso/request.rs"]
pub mod sso_request;
