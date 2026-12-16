#![no_main]
//! One frame payload of the host protocol (no length prefix) as untrusted
//! bytes: never a panic, and the decoded form is bounded by the input.
use libfuzzer_sys::fuzz_target;
use whinchat_ipc::wire::decode_message;

fuzz_target!(|data: &[u8]| {
    let _ = decode_message(data);
});
