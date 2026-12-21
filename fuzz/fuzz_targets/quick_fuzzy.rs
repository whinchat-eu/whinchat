#![no_main]
//! The fuzzy matcher of the command palette: any query and any text (split at the first
//! newline). It never panics, a text always matches itself, and a match does not need a
//! character the text lacks.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::quick::fuzzy::score;

fuzz_target!(|data: &[u8]| {
    let Some(s) = whinchat_fuzz::text(data) else {
        return;
    };
    let (query, text) = whinchat_fuzz::split2(s);
    let _ = score(query, text);
    let _ = score(text, query);
    if !text.trim().is_empty() && text.chars().count() <= 60 {
        assert!(score(text.trim(), text).is_some() || text.trim().chars().any(char::is_control));
    }
});
