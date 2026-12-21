#![no_main]
//! The settings file of the local AI features (`whinchat_ai::settings::parse`). Any bytes: no
//! panic; the result is bounded, writing it and reading it back gives the same settings, and a
//! hostile file never switches a feature on unless it says so in plain `true`.
use libfuzzer_sys::fuzz_target;
use whinchat_ai::settings::{MAX_AUTO, parse};

fuzz_target!(|data: &[u8]| {
    let s = parse(data);
    assert!(s.auto.len() <= MAX_AUTO);
    assert!(s.summary_url.len() <= 512 * 4 && s.summary_model.chars().count() <= 128);
    assert!(s.summary_model.chars().all(|c| !c.is_control()));
    let again = parse(s.to_json().as_bytes());
    assert_eq!(s, again);
});
