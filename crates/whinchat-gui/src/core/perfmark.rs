//! Start-up marks for the load test (`tools/perf-gui.sh`). With `WHINCHAT_PERF_MARKS=1` the program
//! writes lines `PERFMARK <name> <microseconds since the epoch> <detail>` to its standard error at a
//! few points (the start of `main`, the QML loaded, the first rows of a list model); without the
//! variable nothing is written and the cost is one cached boolean. No content is ever named.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("WHINCHAT_PERF_MARKS").is_some_and(|v| v == "1"))
}

/// One mark.
pub fn mark(name: &str, detail: usize) {
    if !enabled() {
        return;
    }
    let us = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros());
    eprintln!("PERFMARK {name} {us} {detail}");
}

/// A list model now holds `rows` rows: marked when the count changed, for the first 400 changes.
pub fn rows(model: &str, rows: usize) {
    static LAST: AtomicUsize = AtomicUsize::new(usize::MAX);
    static SHOWN: AtomicUsize = AtomicUsize::new(0);
    if !enabled() || model != "ConversationsModel" {
        return;
    }
    if LAST.swap(rows, Ordering::Relaxed) != rows && SHOWN.fetch_add(1, Ordering::Relaxed) < 400 {
        mark("conversation-rows", rows);
    }
}
