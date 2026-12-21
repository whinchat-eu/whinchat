#![no_main]
//! Trouter socket text: the frame decoders (data frames, gzip + base64
//! bodies, wrapped chat events), the negotiate reply and the socket address.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_corp::trouter::{fuzzing, websocket};

fuzz_target!(|data: &[u8]| {
    let Some(text) = whinchat_fuzz::text(data) else {
        return;
    };
    fuzzing::frame(text);
    fuzzing::chat_event(text);
    fuzzing::gunzip(text);
    fuzzing::session(data);
    websocket::fuzzing::socket_text(text);
});
