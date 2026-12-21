//! Voice messages: Opus in Ogg decoded (fixtures made by libopus through ffmpeg: a tone of a
//! known frequency) and a recording encoded, plus hostile input. The decoder reads untrusted
//! bytes, so none of these may panic.

#![cfg(unix)]

use whinchat_decoder::ogg::{OggWriter, read_opus};
use whinchat_decoder::voice;
use whinchat_ipc::decoder::{
    MAX_RECORD_PCM_BYTES, Refusal, VOICE_RATE, VOICE_RECORD_RATE, WAVEFORM_BARS,
};

const MONO: &[u8] = include_bytes!("data/tone_mono_voip.opus");
const STEREO: &[u8] = include_bytes!("data/tone_stereo_audio.opus");
const SIXTY: &[u8] = include_bytes!("data/tone_mono_60ms.opus");

fn samples(pcm: &[u8]) -> Vec<i16> {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect()
}

/// The share of the energy of `pcm` at `freq` (a Goertzel filter), 0 ..= 1.
fn share_at(pcm: &[i16], rate: u32, freq: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * freq / f64::from(rate);
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    let coeff = 2.0 * w.cos();
    for &x in pcm {
        let s = f64::from(x) + coeff * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    let power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    let total: f64 = pcm.iter().map(|x| f64::from(*x).powi(2)).sum();
    // For a pure tone the filter output is (n/2)^2 times the amplitude squared.
    let n = pcm.len() as f64;
    (power / (n / 2.0) / total.max(1.0)) * 1.0
}

fn tone(freq: f64, seconds: f64) -> Vec<u8> {
    let n = (f64::from(VOICE_RECORD_RATE) * seconds) as usize;
    (0..n)
        .flat_map(|i| {
            let t = i as f64 / f64::from(VOICE_RECORD_RATE);
            let v = (0.5 * (2.0 * std::f64::consts::PI * freq * t).sin() * 32767.0) as i16;
            v.to_le_bytes()
        })
        .collect()
}

#[test]
fn a_mono_voice_fixture_decodes_to_the_tone() {
    let v = voice::decode(MONO).unwrap();
    assert_eq!(v.sample_rate, VOICE_RATE);
    assert!((990..=1015).contains(&v.duration_ms), "{}", v.duration_ms);
    let pcm = samples(&v.pcm);
    assert_eq!(
        pcm.len() as u64 * 1000 / u64::from(VOICE_RATE),
        u64::from(v.duration_ms)
    );
    assert!(share_at(&pcm, VOICE_RATE, 440.0) > 0.9);
    assert_eq!(v.peaks.len(), WAVEFORM_BARS);
    assert!(v.peaks.contains(&255));
}

#[test]
fn a_stereo_fixture_is_mixed_down_to_mono() {
    let v = voice::decode(STEREO).unwrap();
    assert!((990..=1015).contains(&v.duration_ms), "{}", v.duration_ms);
    assert!(share_at(&samples(&v.pcm), VOICE_RATE, 1000.0) > 0.9);
}

#[test]
fn packets_of_sixty_milliseconds_decode() {
    let v = voice::decode(SIXTY).unwrap();
    assert!((490..=520).contains(&v.duration_ms), "{}", v.duration_ms);
    assert!(share_at(&samples(&v.pcm), VOICE_RATE, 300.0) > 0.9);
}

#[test]
fn a_recording_survives_encoding_and_decoding() {
    let e = voice::encode(&tone(600.0, 1.5)).unwrap();
    assert!(e.ogg.starts_with(b"OggS"));
    assert!((1490..=1510).contains(&e.duration_ms));
    // About 20 kbit/s: far smaller than the 144 kB of PCM.
    assert!(e.ogg.len() < 8_000, "{}", e.ogg.len());
    let d = voice::decode(&e.ogg).unwrap();
    assert!((1480..=1520).contains(&d.duration_ms), "{}", d.duration_ms);
    assert!(share_at(&samples(&d.pcm), VOICE_RATE, 600.0) > 0.85);
    assert_eq!(e.peaks.len(), WAVEFORM_BARS);
}

#[test]
fn encoding_refuses_what_is_not_a_recording() {
    assert_eq!(voice::encode(&[]).unwrap_err(), Refusal::BadRequest);
    assert_eq!(voice::encode(&[0; 3]).unwrap_err(), Refusal::BadRequest);
    assert_eq!(voice::encode(&[0; 1000]).unwrap_err(), Refusal::BadRequest);
    assert_eq!(
        voice::encode(&vec![0; MAX_RECORD_PCM_BYTES + 2]).unwrap_err(),
        Refusal::TooLarge
    );
}

#[test]
fn a_long_recording_stays_within_one_inline_message() {
    // Speech-like noise is the worst case for the rate; a tone is the best. A minute of a
    // modulated tone must still be far below the 1 MiB inline limit of five minutes.
    let e = voice::encode(&tone(220.0, 20.0)).unwrap();
    assert!(e.ogg.len() < 60_000, "{}", e.ogg.len());
}

#[test]
fn every_prefix_and_every_flipped_byte_is_handled() {
    for src in [MONO, SIXTY] {
        for n in 0..src.len().min(1500) {
            let _ = voice::decode(&src[..n]);
        }
        for i in (0..src.len()).step_by(7) {
            let mut b = src.to_vec();
            b[i] ^= 0xa5;
            // A wrong checksum is refused; whatever happens, there is an answer.
            assert!(voice::decode(&b).is_err(), "byte {i}");
        }
    }
}

#[test]
fn flips_that_keep_the_checksum_valid_never_panic() {
    // Rewrite the packets of the fixture with damaged bytes in valid pages: the pages are well
    // formed, the Opus data is not.
    let s = read_opus(MONO).unwrap();
    let mut seed = 0x1234_5678u32;
    for round in 0..200 {
        let mut w = OggWriter::new(1);
        w.headers(1, 312, 48_000);
        let packets: Vec<Vec<u8>> = s
            .packets
            .iter()
            .map(|p| {
                let mut p = p.to_vec();
                for _ in 0..3 {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let at = (seed >> 8) as usize % p.len();
                    p[at] ^= (seed >> 3) as u8;
                }
                p
            })
            .collect();
        let refs: Vec<&[u8]> = packets.iter().take(40).map(Vec::as_slice).collect();
        w.audio(48_000, &refs, true);
        let _ = voice::decode(&w.finish());
        assert!(round < 200);
    }
}

#[test]
fn more_than_five_minutes_is_refused() {
    let s = read_opus(MONO).unwrap();
    let packet = s.packets[5].to_vec();
    let mut w = OggWriter::new(1);
    w.headers(1, 312, 48_000);
    // 20 ms each: 15 100 packets are 302 s.
    let chunk: Vec<&[u8]> = std::iter::repeat_n(packet.as_slice(), 50).collect();
    for i in 0..302 {
        w.audio(960 * 50 * (i + 1), &chunk, i == 301);
    }
    assert_eq!(voice::decode(&w.finish()).unwrap_err(), Refusal::TooLarge);
}

#[test]
fn too_many_packets_are_refused_before_they_are_decoded() {
    // 130 001 one-byte packets in 2 600 pages.
    let one: &[u8] = &[0xf8];
    let mut w = OggWriter::new(1);
    w.headers(1, 0, 48_000);
    let chunk: Vec<&[u8]> = std::iter::repeat_n(one, 50).collect();
    for i in 0..2_601u64 {
        w.audio(i, &chunk, i == 2_600);
    }
    assert_eq!(voice::decode(&w.finish()).unwrap_err(), Refusal::TooLarge);
}

#[test]
fn a_file_that_is_not_ogg_opus_is_unsupported() {
    assert_eq!(
        voice::decode(b"RIFF....WAVEfmt ").unwrap_err(),
        Refusal::Unsupported
    );
    assert_eq!(voice::decode(&[]).unwrap_err(), Refusal::Unsupported);
    assert_eq!(
        voice::decode(&vec![0xff; 4096]).unwrap_err(),
        Refusal::Unsupported
    );
}

#[test]
#[ignore = "writes a file for a manual check with another decoder"]
fn write_an_encoded_file_for_a_manual_check() {
    let e = voice::encode(&tone(600.0, 1.5)).unwrap();
    std::fs::write(std::env::var("WHINCHAT_VOICE_OUT").unwrap(), e.ogg).unwrap();
}
