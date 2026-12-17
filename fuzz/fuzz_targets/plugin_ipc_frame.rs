#![no_main]
//! The frames between the interface and a plugin process, in both directions: requests (the
//! plugin process reads them from its input) and answers (the interface reads them from a
//! process that may be compromised). Never a panic; what decodes encodes again to the same
//! value.
use libfuzzer_sys::fuzz_target;
use whinchat_ipc::decoder::encode;
use whinchat_ipc::plugin::{
    MAX_FROM_HOST_BYTES, MAX_TO_HOST_BYTES, decode_from_host_frame, decode_to_host_frame,
};

fuzz_target!(|data: &[u8]| {
    if let Ok((m, used)) = decode_to_host_frame(data) {
        assert!(used <= data.len());
        let bytes = encode(&m, MAX_TO_HOST_BYTES).expect("a decoded request encodes");
        assert_eq!(decode_to_host_frame(&bytes).expect("reads back").0, m);
    }
    if let Ok((m, used)) = decode_from_host_frame(data) {
        assert!(used <= data.len());
        let bytes = encode(&m, MAX_FROM_HOST_BYTES).expect("a decoded answer encodes");
        assert_eq!(decode_from_host_frame(&bytes).expect("reads back").0, m);
    }
});
