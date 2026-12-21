#![no_main]
//! The frames between the interface and the media process, in both directions: commands (the
//! process reads them from its input) and events (the interface reads them from a process that
//! may be compromised). Never a panic; what decodes encodes again to the same value; the checks
//! of a decoded message never fail by panicking; and a reader fed the bytes in any split gives
//! what the whole buffer gives.
use libfuzzer_sys::fuzz_target;
use whinchat_media::frame::{FrameReader, decode_command, decode_event, encode};
use whinchat_media::proto::Command;

fuzz_target!(|data: &[u8]| {
    if let Ok((cmd, used)) = decode_command(data) {
        assert!(used <= data.len());
        let _ = cmd.validate();
        let _ = cmd.session();
        let bytes = encode(&cmd).expect("a decoded command encodes");
        assert_eq!(decode_command(&bytes).expect("reads back").0, cmd);
    }
    if let Ok((ev, used)) = decode_event(data) {
        assert!(used <= data.len());
        let _ = ev.validate();
        let bytes = encode(&ev).expect("a decoded event encodes");
        assert_eq!(decode_event(&bytes).expect("reads back").0, ev);
    }
    // The incremental reader the program uses: the first byte says where the rest is cut.
    if let Some((&cut, rest)) = data.split_first() {
        let drain = |r: &mut FrameReader| {
            let mut v = Vec::new();
            while let Ok(Some(c)) = r.next_frame::<Command>() {
                v.push(c);
            }
            v
        };
        let mut whole = FrameReader::new();
        whole.feed(rest);
        let from_whole = drain(&mut whole);
        let (a, b) = rest.split_at((cut as usize).min(rest.len()));
        let mut parts = FrameReader::new();
        parts.feed(a);
        let mut from_parts = drain(&mut parts);
        parts.feed(b);
        from_parts.extend(drain(&mut parts));
        assert_eq!(from_parts, from_whole);
    }
});
