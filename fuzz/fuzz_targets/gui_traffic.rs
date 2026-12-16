#![no_main]
//! The front end's traffic log file: junk lines are dropped, the rest is bounded.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::traffic::{MAX_ENTRIES, TrafficLog};

fuzz_target!(|data: &[u8]| {
    let path = whinchat_fuzz::file_with("traffic.jsonl", data);
    let mut log = TrafficLog::load(&path, 1_700_000_000_000);
    assert!(log.newest_first().count() <= MAX_ENTRIES);
    let _ = log.prune(1_800_000_000_000);
    let _ = log.to_file_text();
});
