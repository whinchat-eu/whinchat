#![no_main]
//! The global search: the query text and the filters JSON of the interface (first line the
//! query, the rest the filters) over a small fixed index. Nothing may panic, the result stays
//! within its limit, no filter widens the result, and a snippet holds no markup of its own.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    whinchat_fuzz::fuzz_search(data);
});
