#![no_main]
//! The call signaling of the Nextcloud Talk backend: signaling settings (STUN and TURN servers,
//! signaling server), the list of a call, the pull answer of the internal signaling and the
//! frames of the signaling server's WebSocket.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_selfhosted::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::talk_signaling(data);
});
