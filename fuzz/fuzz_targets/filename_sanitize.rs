#![no_main]
//! The shared file name sanitiser, the content sniffer and the download
//! guard: the promises of `sanitize_filename` hold for any text, and the
//! guard stays bounded and total for any bytes.
use libfuzzer_sys::fuzz_target;
use whinchat_protocol::filename::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::bytes(data);
    if let Some(text) = whinchat_fuzz::text(data) {
        fuzzing::filename(text);
    }
    // Not valid UTF-8: the lossy reading is what a backend would pass on.
    fuzzing::filename(&String::from_utf8_lossy(data));
});
