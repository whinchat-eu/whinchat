#![no_main]
//! The Talk backend's decoders: OCS answers (rooms, chat history, login flow,
//! user data), the server address and the profile file.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_selfhosted::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::rooms(data);
    fuzzing::messages(data);
    fuzzing::login(data);
    fuzzing::profile(data);
    if let Some(text) = whinchat_fuzz::text(data) {
        fuzzing::server(text);
    }
});
