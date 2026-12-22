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
#[path = "../../crates/whinchat-gui/src/core/callprefs.rs"]
pub mod callprefs;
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
    pub use crate::markdown;
    pub use crate::shred;
}
#[path = "../../crates/whinchat-gui/src/core/cache/crypto.rs"]
pub mod crypto;
#[path = "../../crates/whinchat-gui/src/core/cache/record.rs"]
pub mod record;
#[path = "../../crates/whinchat-gui/src/core/cache/segment.rs"]
pub mod segment;
/// The search of the cache: the word index, the filters and the reader of the filters JSON
/// (`core/cache/{text,filters,index}.rs`), pure data in memory.
#[path = "../../crates/whinchat-gui/src/core/cache/text.rs"]
pub mod text;
#[path = "../../crates/whinchat-gui/src/core/cache/filters.rs"]
pub mod filters;
#[path = "../../crates/whinchat-gui/src/core/cache/index.rs"]
pub mod index;

/// One run of the search fuzz target: the first line of the input is the query, the rest the
/// filters JSON of the interface. Over a small fixed index nothing may panic, the result stays
/// within its limit, no filter ever widens the result, and a snippet holds no markup but its
/// own `<b>` tags.
pub fn fuzz_search(data: &[u8]) {
    let Some(input) = text(data) else { return };
    let (query, json) = split2(input);
    let mut idx = index::Index::new(100);
    let who = [
        ("Ada Lovelace", Some("u-ada")),
        ("Grace Hopper", Some("u-grace")),
        ("Linus Idless", None),
    ];
    for n in 0..9_i64 {
        let (name, id) = who[(n % 3) as usize];
        idx.upsert(
            if n % 2 == 0 { "a" } else { "b" },
            &record::CachedMsg {
                id: format!("m{n}"),
                conv: format!("c{}", n % 2),
                sender: name.into(),
                sender_id: id.map(Into::into),
                text: format!("budget <b>plan</b> & note {n} \"quoted\" Müller"),
                sent_ms: 1_000_000 * (n + 1),
                seen_ms: 1_000_000 * (n + 1),
                attachments: if n % 3 == 0 {
                    vec![format!("file{n}.pdf"), "pic.PNG".into()]
                } else {
                    vec![]
                },
                from_me: false,
                edited: false,
                mentions_me: false,
            },
        );
    }
    let now = 100_000_000;
    let all = idx.search(query, &index::Filters::default(), 20, now);
    let Some(f) = filters::parse_filters(json, &|a| vec![a.to_string(), "a".to_string()]) else {
        return;
    };
    let found = idx.search(query, &f, 20, now);
    assert!(found.hits.len() <= 20 && found.hits.len() <= found.total);
    assert!(found.total <= all.total, "a filter widened the result");
    for h in &found.hits {
        let plain = h.snippet.replace("<b>", "").replace("</b>", "");
        assert!(!plain.contains('<') && !plain.contains('>'), "{}", h.snippet);
    }
    let _ = idx.people(&f.accounts, query, 10);
}

/// The encrypted settings file (`core/agefile.rs`) and the reader of settings files
/// (`core/backup.rs`); the latter reaches `settings`, `store` and `agefile` as `super::`.
pub mod age_import;

/// One run of the settings-import fuzz target. Plain input goes to the settings reader; an age
/// header goes to the header parser and to `decrypt` with a small work limit (a header with a
/// big work factor must be refused before any key work, and the run itself must stay cheap); and
/// the input as plain text is sealed with a cheap factor and must come back unchanged and
/// then be read by the settings reader like any file.
pub fn fuzz_age_import(data: &[u8]) {
    use age_import::{agefile, backup};
    const PASS: &str = "fuzz passphrase, long enough";
    let _ = agefile::parse_header(data);
    let _ = agefile::is_age(data);
    // Limit 6: a header asking for more is refused without work; a smaller one costs little.
    let limited = agefile::decrypt(data, PASS, 6, 1 << 20);
    if let Ok(plain) = &limited {
        assert!(plain.len() <= 1 << 20);
    }
    if !agefile::is_age(data) {
        let _ = backup::parse_bytes(data, None, None);
    }
    if data.len() <= 200 * 1024 {
        let sealed = agefile::encrypt_with(data, PASS, 4, &[7; 16], &[9; 16], &[3; 16])
            .expect("a small work factor seals");
        let opened = agefile::decrypt(&sealed, PASS, 6, 1 << 20).expect("what was sealed opens");
        assert_eq!(&opened[..], data);
        let pass = agefile::Passphrase::new(PASS.to_string());
        let _ = backup::parse_bytes(&sealed, Some(&pass), None);
        // One flipped bit anywhere is never accepted.
        let mut bad = sealed;
        let at = data.len() % bad.len();
        bad[at] ^= 1;
        assert!(agefile::decrypt(&bad, PASS, 6, 1 << 20).is_err());
    }
}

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
