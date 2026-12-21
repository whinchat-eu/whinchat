#![no_main]
//! The voice message reader of the decoder process: any bytes as an Ogg file, and the same bytes
//! as Opus packets in well-formed pages (so the codec itself is reached, not only the
//! checksum). Never a panic; what decodes stays within the limits and the length it reports.
use libfuzzer_sys::fuzz_target;
use whinchat_decoder::ogg::OggWriter;
use whinchat_decoder::voice;
use whinchat_ipc::decoder::{MAX_VOICE_PCM_BYTES, VOICE_RATE, WAVEFORM_BARS};

fn check(v: &whinchat_ipc::decoder::DecodedVoice) {
    assert!(v.pcm.len() <= MAX_VOICE_PCM_BYTES && v.pcm.len() % 2 == 0);
    assert!(v.peaks.len() <= WAVEFORM_BARS);
    assert_eq!(
        u64::from(v.duration_ms),
        (v.pcm.len() as u64 / 2) * 1000 / u64::from(VOICE_RATE)
    );
}

fuzz_target!(|data: &[u8]| {
    if let Ok(v) = voice::decode(data) {
        check(&v);
    }
    // The input as packets: split at every byte whose value is below 16, at most 60 packets.
    let mut w = OggWriter::new(1);
    w.headers(1 + (data.first().copied().unwrap_or(0) & 1), 312, 48_000);
    let packets: Vec<&[u8]> = data
        .split(|b| *b < 16)
        .filter(|p| !p.is_empty() && p.len() <= 1275)
        .take(60)
        .collect();
    w.audio(48_000, &packets, true);
    if let Ok(v) = voice::decode(&w.finish()) {
        check(&v);
    }
});
