#![no_main]
//! The QR reader of the decoder process (`whinchat-decoder`, `qr.rs`): any bytes as a grey
//! picture (the first two bytes pick the width) and as a picture file. Never a panic; a text
//! that comes out is a bounded string without control characters.
use libfuzzer_sys::fuzz_target;
use whinchat_decoder::qr;
use whinchat_ipc::decoder::qr_text_ok;

fn check(r: Result<Option<String>, whinchat_ipc::decoder::Refusal>) {
    if let Ok(Some(text)) = r {
        assert!(qr_text_ok(&text), "{text:?}");
    }
}

fuzz_target!(|data: &[u8]| {
    if data.len() > 2 {
        let width = u32::from(u16::from_le_bytes([data[0], data[1]]) % 512).max(1);
        let grey = &data[2..];
        let height = (grey.len() as u32 / width).max(1);
        let n = (width * height) as usize;
        if n <= grey.len() {
            check(qr::scan_grey(width, height, &grey[..n]));
        }
        // A wrong length is refused, never read past.
        check(qr::scan_grey(width, height + 1, &grey[..n.min(grey.len())]));
    }
    check(qr::scan_file(data));
});
