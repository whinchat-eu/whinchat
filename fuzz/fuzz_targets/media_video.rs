#![no_main]
//! What a hostile peer can put into the video path of the media process after SRTP let its
//! packets in: the RTP depacketizers of str0m (VP8 among them; str0m's own fuzz entry, which
//! builds frames out of packets with any header and payload) and then, as whole frames, our own
//! checks and the VP8 decoder (`whinchat_media::video::VideoReceiver`), with gaps and clock steps
//! in between. Never a panic; a picture that comes out has even sides within the limits and
//! exactly the bytes of an I420 picture of that size.
//!
//! Input: the first byte chooses. A multiple of four: the rest goes to the depacketizer. Else
//! the rest is a sequence of frames, each `[flags][length: u16 little endian][bytes]`; flag bit 0
//! is "contiguous", bits 1 to 7 the milliseconds that pass before it.
use std::time::{Duration, Instant};

use libfuzzer_sys::fuzz_target;
use whinchat_media::video::{Received, VideoReceiver, size_allowed};

fuzz_target!(|data: &[u8]| {
    let Some((&mode, mut rest)) = data.split_first() else {
        return;
    };
    if mode % 4 == 0 {
        let _ = str0m::_internal_test_exports::fuzz::depack(rest);
        return;
    }
    let mut now = Instant::now();
    let mut receiver = VideoReceiver::new(now);
    for _ in 0..64 {
        let [flags, a, b, tail @ ..] = rest else {
            break;
        };
        let len = usize::from(u16::from_le_bytes([*a, *b])).min(tail.len());
        let (frame, next) = tail.split_at(len);
        rest = next;
        now += Duration::from_millis(u64::from(flags >> 1));
        if let Received::Picture(p) = receiver.push(frame, flags & 1 == 1, now) {
            let (w, h) = (u32::from(p.width), u32::from(p.height));
            assert!(w % 2 == 0 && h % 2 == 0 && size_allowed(w, h), "{w}x{h}");
            assert_eq!(p.i420.len(), (w * h * 3 / 2) as usize);
        }
    }
});
