#![no_main]
//! What the Matrix backend parses itself: events as a homeserver sends them
//! (messages, edits, redactions, reactions, media, mentions), the text helpers,
//! the homeserver address, the profile file and the stored sign-in.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_matrix::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::events(data);
    fuzzing::profile(data);
    if let Some(text) = whinchat_fuzz::text(data) {
        fuzzing::text(text);
        fuzzing::server(text);
        fuzzing::stored(text);
    }
});
