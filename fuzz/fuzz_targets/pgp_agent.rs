#![no_main]
//! What the GnuPG agent sends: Assuan lines and canonical S-expressions. Nothing may
//! panic; an expression that parses writes out and reads back the same.
use libfuzzer_sys::fuzz_target;
use whinchat_pgp::agent::{Sexp, parse_line};

fuzz_target!(|data: &[u8]| {
    let _ = parse_line(data);
    for line in data.split(|b| *b == b'\n') {
        let _ = parse_line(line);
    }
    if let Some(s) = Sexp::parse(data) {
        let bytes = s.to_bytes();
        assert_eq!(Sexp::parse(&bytes), Some(s));
    }
});
