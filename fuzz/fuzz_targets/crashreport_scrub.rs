#![no_main]
//! The cleaners of the crash reports (`whinchat_crashreport::scrub`) and the check of the upload
//! address. Everything that goes into a report passes through these functions, and their input
//! (a panic place, a process's exit status, a backtrace, a log line) is not trusted.
//! Invariants: no panic; every output is plain text (no control, invisible or direction
//! characters) within its cap; a log line has no `@`; a
//! location holds only path characters; a stack frame holds only symbol characters; a status
//! is a name and digits; an upload address that passes is `https`, with a host and without
//! credentials, query or fragment.
//!
//! Input: first byte selects the cleaner, the rest is the text (first bit of the selector byte
//! also keeps host names for the log line).
use libfuzzer_sys::fuzz_target;
use whinchat_crashreport::model::{MAX_LINE_CHARS, MAX_STACK_FRAMES};
use whinchat_crashreport::{scrub, validate_upload_url};

fn plain(s: &str, max: usize) {
    assert!(s.chars().count() <= max, "too long: {s:?}");
    assert!(
        !s.chars().any(|c| c.is_control()
            || ('\u{202a}'..='\u{202e}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c)
            || ('\u{200b}'..='\u{200f}').contains(&c)),
        "not plain: {s:?}"
    );
}

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    let text = String::from_utf8_lossy(rest);
    let keep_hosts = sel & 0x80 != 0;
    match sel & 0x07 {
        0 => {
            if let Some(line) = scrub::log_line(&text, keep_hosts) {
                plain(&line, MAX_LINE_CHARS);
                assert!(!line.contains('@'), "{line:?}");
            }
        }
        1 => {
            let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
            for l in scrub::log_tail(&lines, 40, keep_hosts) {
                plain(&l, MAX_LINE_CHARS);
            }
        }
        2 => {
            let loc = scrub::location(&text);
            assert!(
                loc.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/_.:-".contains(c)),
                "{loc:?}"
            );
            assert!(loc.len() <= 200);
        }
        3 => {
            let frames = scrub::stack(&text, MAX_STACK_FRAMES);
            assert!(frames.len() <= MAX_STACK_FRAMES);
            for f in frames {
                plain(&f, 160);
            }
        }
        4 => {
            let st = scrub::parse_status(&text);
            assert!(st.signal.len() <= 32, "{:?}", st.signal);
            assert!(
                st.signal
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " ()_".contains(c))
            );
        }
        5 => {
            plain(&scrub::short(&text, 80), 80);
            let c = scrub::component(&text);
            assert!(c.len() <= 32);
        }
        _ => {
            if let Ok(u) = validate_upload_url(&text) {
                assert_eq!(u.scheme(), "https");
                assert!(u.host_str().is_some());
                assert!(u.username().is_empty() && u.password().is_none());
                assert!(u.query().is_none() && u.fragment().is_none());
                assert!(text.trim().len() <= whinchat_crashreport::config::MAX_URL_BYTES);
            }
        }
    }
});
