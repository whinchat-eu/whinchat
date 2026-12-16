#![no_main]
//! The Telegram backend's decoders: the JSON objects TDLib hands over (updates,
//! messages, chats, reactions, errors, authorization states), mention ranges
//! in UTF-16, and the text a person types (phone number, code).
use libfuzzer_sys::fuzz_target;
use whinchat_backend_telegram::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::update(data);
    fuzzing::typed(data);
});
