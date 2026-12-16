#![no_main]
//! The frames between the interface and the decoder process, in both
//! directions: requests (the decoder reads them from its input) and answers
//! (the interface reads them from a process that may be compromised). Never a
//! panic; what decodes encodes again to the same value.
use libfuzzer_sys::fuzz_target;
use whinchat_ipc::decoder::{
    MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, decode_request_frame, decode_response_frame, encode,
};

fuzz_target!(|data: &[u8]| {
    if let Ok((req, used)) = decode_request_frame(data) {
        assert!(used <= data.len());
        let bytes = encode(&req, MAX_REQUEST_BYTES).expect("a decoded request encodes");
        assert_eq!(decode_request_frame(&bytes).expect("reads back").0, req);
    }
    if let Ok((resp, used)) = decode_response_frame(data) {
        assert!(used <= data.len());
        let bytes = encode(&resp, MAX_RESPONSE_BYTES).expect("a decoded answer encodes");
        assert_eq!(decode_response_frame(&bytes).expect("reads back").0, resp);
    }
});
