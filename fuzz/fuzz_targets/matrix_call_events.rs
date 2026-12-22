#![no_main]
//! The one-to-one calls of the Matrix backend: `m.call.*` events as a room delivers them (and
//! the MatrixRTC member events that only give a hint), mixed with the person's own moves, and
//! the answer of `/voip/turnServer`.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_matrix::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::call_events(data);
});
