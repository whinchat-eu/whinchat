#![no_main]
//! The quick-access lists as read from the sealed file (a file of another version or one
//! that was damaged but still authenticates): any JSON, then cut to the limits. Nothing
//! may panic, the limits hold, every abbreviation passes its check and is unique, and a
//! second cut changes nothing.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::quick::data::{
    MAX_BOOKMARKS, MAX_COPY_CHARS, MAX_LATER, MAX_NOTE_CHARS, MAX_SNIPPETS, QuickData,
};
use whinchat_fuzz::quick::snippet;

fuzz_target!(|data: &[u8]| {
    let Ok(mut d) = serde_json::from_slice::<QuickData>(data) else {
        return;
    };
    d.sanitize();
    assert!(d.later.len() <= MAX_LATER);
    assert!(d.bookmarks.len() <= MAX_BOOKMARKS);
    assert!(d.snippets.len() <= MAX_SNIPPETS);
    for b in &d.bookmarks {
        assert!(b.note.chars().count() <= MAX_NOTE_CHARS);
        assert!(b.copy.as_ref().is_none_or(|c| c.chars().count() <= MAX_COPY_CHARS));
    }
    let mut abbrs = std::collections::HashSet::new();
    for s in d.snippets.iter().filter(|s| !s.abbr.is_empty()) {
        assert!(snippet::check_abbr(&s.abbr).is_ok_and(|a| a == s.abbr));
        assert!(abbrs.insert(s.abbr.to_lowercase()));
    }
    let mut again = d.clone();
    again.sanitize();
    assert_eq!(again, d);
    let _ = d.later_pending(i64::MAX / 4);
    let _ = d.later_sorted(1_000);
    let _ = d.bookmarks_matching("a", "", "");
    let _ = d.tags();
    let _ = d.snippets_matching("a");
});
