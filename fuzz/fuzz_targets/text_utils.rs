#![no_main]
//! Small text parsers of the corp backend: log redaction, percent escapes,
//! picture rewriting and time stamps.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_corp::redact::{self, Level};
use whinchat_backend_corp::{clock, svg, text};

fuzz_target!(|data: &[u8]| {
    let _ = svg::for_qt(data);
    let Some(s) = whinchat_fuzz::text(data) else {
        return;
    };
    for level in [Level::Secrets, Level::Personal] {
        let _ = redact::redact(s, level);
    }
    let _ = redact::scrub_secrets(s);
    let _ = redact::mask_personal(s);
    let _ = text::percent_decode(s);
    let _ = text::percent_decode_strict(s);
    let _ = text::truncate_utf8(s, 7);
    let _ = clock::parse_rfc3339(s);
    let _ = clock::parse_instant(s);
    let (a, b) = whinchat_fuzz::split2(s);
    let _ = clock::parse_naive(a, b);
    let _ = clock::parse_date(a, b);
    let _ = clock::format(jiff::Timestamp::UNIX_EPOCH, s);
});
