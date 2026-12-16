#![no_main]
//! Mentions in Teams message HTML, both ways: the readers of received
//! mentions (spans and `<at>` tags with `properties.mentions`) and the
//! writer of sent ones (escaped text with ranges). The input is split at
//! U+0001 into a message, its properties and a text to send.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    whinchat_backend_corp::teams_mentions::fuzzing::entry(data);
});
