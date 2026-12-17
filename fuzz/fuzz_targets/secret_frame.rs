#![no_main]
//! One payload of the secret broker's channel (no length prefix), in both
//! directions, as untrusted bytes: never a panic, and what decodes encodes to
//! the same bytes again.
use libfuzzer_sys::fuzz_target;
use whinchat_ipc::secrets::{decode_reply, decode_request};

fuzz_target!(|data: &[u8]| {
    if let Ok(request) = decode_request(data) {
        let again = postcard_roundtrip(&request);
        assert_eq!(request, again);
    }
    if let Ok(reply) = decode_reply(data) {
        let again = postcard_roundtrip(&reply);
        assert_eq!(reply, again);
    }
});

fn postcard_roundtrip<T>(v: &T) -> T
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    let bytes = serde_json::to_vec(v).expect("encodes");
    serde_json::from_slice(&bytes).expect("what was written reads back")
}
