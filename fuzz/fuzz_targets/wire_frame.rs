#![no_main]
//! The framing layer of the host protocol: a length prefix and a payload from
//! an untrusted peer. Never a panic; what decodes encodes again to a frame
//! that decodes to the same value.
use libfuzzer_sys::fuzz_target;
use whinchat_ipc::wire::{decode_frame, encode_frame};

fuzz_target!(|data: &[u8]| {
    if let Ok((frame, used)) = decode_frame(data) {
        assert!(used <= data.len());
        if let Ok(bytes) = encode_frame(&frame) {
            let (again, n) = decode_frame(&bytes).expect("what was written reads back");
            assert_eq!(n, bytes.len());
            assert_eq!(frame, again);
        }
    }
});
