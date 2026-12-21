#![no_main]
//! What the Matrix backend reads for single sign-on and spaces: the answer of
//! `/login` (providers are bounded and usable as path segments), the answer of
//! `/hierarchy` and the `m.space.child` / `m.space.parent` events, and the address
//! the browser comes back to (a token only from exactly the loopback address given).
use libfuzzer_sys::fuzz_target;
use whinchat_backend_matrix::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::login_flows(data);
    fuzzing::hierarchy(data);
    if let Some(text) = whinchat_fuzz::text(data) {
        fuzzing::sso_address(text);
    }
});
