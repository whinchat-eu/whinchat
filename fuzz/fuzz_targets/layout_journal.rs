#![no_main]
//! The journal of the move to one folder per profile: text that a damaged or planted
//! file could hold. Never a panic; what parses names only relative paths without `..`
//! and writes back to the same journal.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        for backend in ["talk", "matrix", "telegram"] {
            whinchat_protocol::layout::check_journal_text(backend, text);
        }
    }
});
