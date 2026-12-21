#![no_main]
//! The encrypted settings file: the age header parser, `decrypt` under a small work limit, the
//! seal-and-open round trip, and the reader of settings files (plain and sealed). Nothing may
//! panic, a hostile work factor is refused before key work, and a flipped bit never opens.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    whinchat_fuzz::fuzz_age_import(data);
});
