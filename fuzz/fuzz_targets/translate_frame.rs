#![no_main]
//! The frames between the interface and the translation worker, both directions (the worker
//! reads text that came over the network, the interface reads what a process that runs
//! third-party code answers). Never a panic, no allocation beyond the input; what decodes
//! encodes again to a frame that decodes to the same value.
use libfuzzer_sys::fuzz_target;
use whinchat_translate::proto::{
    MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, Request, Response, decode, encode, read_frame,
};

fuzz_target!(|data: &[u8]| {
    if let Ok((req, used)) = decode::<Request>(data, MAX_REQUEST_BYTES) {
        assert!(used <= data.len());
        let again = encode(&req, MAX_REQUEST_BYTES).expect("encodes again");
        assert_eq!(decode::<Request>(&again, MAX_REQUEST_BYTES).unwrap().0, req);
    }
    if let Ok((resp, used)) = decode::<Response>(data, MAX_RESPONSE_BYTES) {
        assert!(used <= data.len());
        let again = encode(&resp, MAX_RESPONSE_BYTES).expect("encodes again");
        assert_eq!(decode::<Response>(&again, MAX_RESPONSE_BYTES).unwrap().0, resp);
    }
    // The stream reader agrees with the slice decoder on whether a frame is complete.
    let slice = decode::<Request>(data, MAX_REQUEST_BYTES).ok().map(|r| r.0);
    let stream = read_frame::<Request, _>(&mut &data[..], MAX_REQUEST_BYTES).ok().flatten();
    assert_eq!(slice, stream);
});
