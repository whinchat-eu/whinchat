#![no_main]
//! A segment file of the encrypted message cache: any bytes, read under a fixed key. Nothing
//! may panic, the reader never takes more than the input holds, and a well-formed segment
//! made from the input reads back without a bad or replayed frame.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    whinchat_fuzz::segment::fuzz_parse(data);
});
