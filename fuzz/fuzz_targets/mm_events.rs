#![no_main]
//! What the Mattermost backend parses itself: the frames of the WebSocket (posts, edits,
//! deletions, reactions, typing, status, read state), the answers of the REST API (post lists,
//! channels, members, users, files, error objects), the texts that go into its writers and
//! finders (mentions, emoji names, the second factor), the server address and the stored
//! sign-in.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_teamserver::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::events(data);
    if let Some(text) = whinchat_fuzz::text(data) {
        fuzzing::text(text);
        fuzzing::server(text);
        fuzzing::stored(text);
    }
});
