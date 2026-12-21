//! Voice messages: Opus in Ogg to PCM for playback, and a recording to Opus in Ogg.
//!
//! Decoding reads untrusted bytes. The container is read by `ogg` (strict and bounded), the
//! codec is `rusty-opus` (pure Rust; its packet parser and entropy decoder are safe code, only
//! SIMD kernels are not). The answer is plain data: mono PCM at 24 kHz, its length and a
//! waveform. Encoding only ever sees the interface's own recording.

use rusty_opus::{Application, OpusDecoder, OpusEncoder};
use whinchat_ipc::decoder::{
    DecodedVoice, EncodedVoice, MAX_RECORD_PCM_BYTES, MAX_VOICE_BYTES, MAX_VOICE_PCM_BYTES,
    MAX_VOICE_SECONDS, Refusal, VOICE_RATE, VOICE_RECORD_RATE, WAVEFORM_BARS,
};

use crate::ogg::{OggWriter, read_opus};

/// The longest frame of Opus: 120 ms at the playback rate.
const MAX_FRAME: usize = (VOICE_RATE as usize * 120) / 1000;
/// The pre-skip of the encoder (samples at 48 kHz).
const ENCODER_PRE_SKIP: u16 = 312;
/// Bits per second of a recording: wide band speech, small enough for one inline message.
const ENCODER_BITRATE: i32 = 20_000;
/// 20 ms at 48 kHz.
const FRAME_48K: usize = 960;
/// Packets per Ogg page (one second).
const PACKETS_PER_PAGE: usize = 50;

/// The number of samples a packet decodes to at 48 kHz, from its first byte (the table of
/// contents) and, for several frames, its second.
fn packet_samples_48k(packet: &[u8]) -> Option<usize> {
    let toc = *packet.first()?;
    let per_frame = match toc >> 3 {
        // SILK only: 10, 20, 40, 60 ms.
        0..=11 => [480, 960, 1920, 2880][usize::from(toc >> 3) & 3],
        // Hybrid: 10, 20 ms.
        12..=15 => [480, 960][usize::from(toc >> 3) & 1],
        // CELT only: 2.5, 5, 10, 20 ms.
        _ => [120, 240, 480, 960][usize::from(toc >> 3) & 3],
    };
    let frames = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => usize::from(*packet.get(1)? & 0x3f),
    };
    if frames == 0 || frames > 48 {
        return None;
    }
    let total = per_frame * frames;
    // At most 120 ms in a packet.
    (total <= 5760).then_some(total)
}

fn peaks_of(pcm: &[i16]) -> Vec<u8> {
    if pcm.is_empty() {
        return Vec::new();
    }
    let bars = WAVEFORM_BARS.min(pcm.len());
    let mut raw = Vec::with_capacity(bars);
    for i in 0..bars {
        let (from, to) = (i * pcm.len() / bars, (i + 1) * pcm.len() / bars);
        let peak = pcm[from..to]
            .iter()
            .map(|s| s.unsigned_abs())
            .max()
            .unwrap_or(0);
        raw.push(f32::from(peak));
    }
    let top = raw.iter().copied().fold(0.0f32, f32::max);
    if top <= 0.0 {
        return vec![0; bars];
    }
    // A square root curve, so quiet parts stay visible; the loudest bar is 255.
    raw.iter()
        .map(|p| ((p / top).sqrt() * 255.0).round().clamp(0.0, 255.0) as u8)
        .collect()
}

fn duration_ms(samples: usize, rate: u32) -> u32 {
    u32::try_from(samples as u64 * 1000 / u64::from(rate)).unwrap_or(u32::MAX)
}

/// Decodes an Ogg Opus voice message.
///
/// FUZZ: entry point (`decoder_voice`).
///
/// # Errors
/// [`Refusal::Unsupported`] (not Opus in Ogg of a supported kind), [`Refusal::Malformed`],
/// [`Refusal::TooLarge`] (over the limits: bytes, packets, seconds).
pub fn decode(bytes: &[u8]) -> Result<DecodedVoice, Refusal> {
    if bytes.len() > MAX_VOICE_BYTES {
        return Err(Refusal::TooLarge);
    }
    let stream = read_opus(bytes)?;
    let mut decoder = OpusDecoder::new(VOICE_RATE as i32, 1).map_err(|_| Refusal::Malformed)?;
    let limit = (MAX_VOICE_SECONDS * VOICE_RATE) as usize;
    let mut pcm: Vec<i16> = Vec::new();
    let mut frame = vec![0f32; MAX_FRAME];
    let mut total_48k = 0usize;
    for packet in &stream.packets {
        // The length of the packet is known from its first bytes; refuse what is too long before
        // it is decoded.
        let samples = packet_samples_48k(packet).ok_or(Refusal::Malformed)?;
        total_48k += samples;
        if total_48k / 2 > limit + usize::from(stream.head.pre_skip) / 2 {
            return Err(Refusal::TooLarge);
        }
        let n = decoder
            .decode(packet, MAX_FRAME, &mut frame)
            .map_err(|_| Refusal::Malformed)?;
        if n > frame.len() {
            return Err(Refusal::Malformed);
        }
        pcm.extend(
            frame[..n]
                .iter()
                .map(|s| (s * 32768.0).round().clamp(-32768.0, 32767.0) as i16),
        );
        if pcm.len() > limit + MAX_FRAME {
            return Err(Refusal::TooLarge);
        }
    }
    // The start (pre-skip) and, when the last page says so, the end are cut off.
    let skip = usize::from(stream.head.pre_skip) / 2;
    let mut end = pcm.len();
    if let Some(granule) = stream.end_granule {
        let wanted = usize::try_from(granule).map_err(|_| Refusal::Malformed)? / 2;
        if wanted < skip {
            return Err(Refusal::Malformed);
        }
        end = end.min(wanted);
    }
    if end <= skip {
        return Err(Refusal::Malformed);
    }
    let mut pcm = pcm[skip..end].to_vec();
    if pcm.len() > limit {
        return Err(Refusal::TooLarge);
    }
    if stream.head.gain_q8 != 0 {
        let gain = 10f32.powf(f32::from(stream.head.gain_q8) / (20.0 * 256.0));
        for s in &mut pcm {
            *s = (f32::from(*s) * gain).round().clamp(-32768.0, 32767.0) as i16;
        }
    }
    let peaks = peaks_of(&pcm);
    let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
    debug_assert!(bytes.len() <= MAX_VOICE_PCM_BYTES);
    Ok(DecodedVoice {
        duration_ms: duration_ms(pcm.len(), VOICE_RATE),
        sample_rate: VOICE_RATE,
        pcm: bytes,
        peaks,
    })
}

/// Encodes a recording (mono, 48 kHz, signed 16 bit little endian) to Opus in Ogg.
///
/// # Errors
/// [`Refusal::BadRequest`] for an odd length or less than a tenth of a second,
/// [`Refusal::TooLarge`] for more than [`MAX_VOICE_SECONDS`] or a result over the voice limit.
pub fn encode(pcm_bytes: &[u8]) -> Result<EncodedVoice, Refusal> {
    if !pcm_bytes.len().is_multiple_of(2) || pcm_bytes.len() < (VOICE_RECORD_RATE as usize / 10) * 2
    {
        return Err(Refusal::BadRequest);
    }
    if pcm_bytes.len() > MAX_RECORD_PCM_BYTES {
        return Err(Refusal::TooLarge);
    }
    let pcm: Vec<i16> = pcm_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect();
    let mut encoder = OpusEncoder::new(VOICE_RECORD_RATE as i32, 1, Application::Voip)
        .map_err(|_| Refusal::BadRequest)?;
    encoder.bitrate_bps = ENCODER_BITRATE;
    let mut writer = OggWriter::new(0x5748_4348);
    writer.headers(1, ENCODER_PRE_SKIP, VOICE_RECORD_RATE);
    // The encoder holds back `ENCODER_PRE_SKIP` samples; frames of silence at the end push them out.
    let frames = (pcm.len() + usize::from(ENCODER_PRE_SKIP)).div_ceil(FRAME_48K);
    let mut packets: Vec<Vec<u8>> = Vec::with_capacity(PACKETS_PER_PAGE);
    let mut buf = vec![0u8; 1500];
    let mut padded = [0f32; FRAME_48K];
    for i in 0..frames {
        let chunk = pcm.get(i * FRAME_48K..).unwrap_or_default();
        padded.fill(0.0);
        for (dst, src) in padded.iter_mut().zip(chunk) {
            *dst = f32::from(*src) / 32768.0;
        }
        let n = encoder
            .encode(&padded, FRAME_48K, &mut buf)
            .map_err(|_| Refusal::Malformed)?;
        packets.push(buf[..n].to_vec());
        let last = i + 1 == frames;
        if last || packets.len() == PACKETS_PER_PAGE {
            // The last page ends where the recording ends; the stream carries the pre-skip too.
            let granule = if last {
                u64::from(ENCODER_PRE_SKIP) + pcm.len() as u64
            } else {
                ((i + 1) * FRAME_48K) as u64
            };
            let refs: Vec<&[u8]> = packets.iter().map(Vec::as_slice).collect();
            writer.audio(granule, &refs, last);
            packets.clear();
        }
    }
    let ogg = writer.finish();
    if ogg.len() > MAX_VOICE_BYTES {
        return Err(Refusal::TooLarge);
    }
    Ok(EncodedVoice {
        ogg,
        duration_ms: duration_ms(pcm.len(), VOICE_RECORD_RATE),
        peaks: peaks_of(&pcm),
    })
}
