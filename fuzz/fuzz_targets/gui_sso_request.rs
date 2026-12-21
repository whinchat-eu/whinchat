#![no_main]
//! The request head the loopback listener of a single sign-on judges: only a `GET` of
//! the exact path with the exact `Host` header is a callback, and a callback address
//! always names the loopback port and the nonce.
use libfuzzer_sys::fuzz_target;
use whinchat_fuzz::sso_request::{Verdict, judge};

const NONCE: &str = "0123456789abcdef0123456789abcdef";

fuzz_target!(|data: &[u8]| {
    for port in [1u16, 40000, 65535] {
        if let Verdict::Callback(address) = judge(data, port, NONCE) {
            assert!(address.starts_with(&format!("http://127.0.0.1:{port}/sso/{NONCE}")));
            assert!(address.contains("loginToken="));
            assert!(address.is_ascii() && !address.contains(['#', ' ', '\r', '\n']));
        }
    }
});
