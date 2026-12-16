#![no_main]
//! The wire types as untrusted JSON: what deserialises must serialise and
//! read back as the same value, and nothing may panic.
use libfuzzer_sys::fuzz_target;
use serde::{Serialize, de::DeserializeOwned};
use whinchat_protocol::*;

fn check<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(data: &[u8]) {
    if let Ok(v) = serde_json::from_slice::<T>(data) {
        let text = serde_json::to_string(&v).expect("a value serialises");
        let back: T = serde_json::from_str(&text).expect("what was written reads back");
        assert_eq!(v, back, "{text}");
    }
}

fuzz_target!(|data: &[u8]| {
    check::<Event>(data);
    check::<Message>(data);
    check::<Capabilities>(data);
    check::<DataSheet>(data);
    check::<Account>(data);
    check::<Conversation>(data);
    check::<Presence>(data);
    check::<SignInPrompt>(data);
    check::<SecurityInfo>(data);
    check::<SecurityPolicy>(data);
    check::<PrivacySettings>(data);
    check::<TrafficRecord>(data);
    check::<Error>(data);
    if let Ok(sheet) = serde_json::from_slice::<DataSheet>(data) {
        let _ = sheet.lists("example.invalid");
    }
});
