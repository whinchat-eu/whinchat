#![no_main]
//! The chunk filter that runs in the decoder process before the PNG library: any bytes. Never a
//! panic, never an output larger than the input, and what comes out filters to itself.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(out) = whinchat_fuzz::png_filter::filter(data) {
        assert!(out.len() <= data.len());
        assert_eq!(
            whinchat_fuzz::png_filter::filter(&out).as_deref(),
            Ok(out.as_slice())
        );
    }
});
