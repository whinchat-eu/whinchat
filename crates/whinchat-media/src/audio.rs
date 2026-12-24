//! Opus for calls, in the media process: the interface hands over 48 kHz mono PCM and gets 48 kHz
//! mono PCM back; the codec, the packet-loss concealment and the bitrate steps live here.
//!
//! The codec is `rusty-opus` (pure Rust, the one the voice messages use). It decodes what a peer
//! sends, so a packet is never trusted: its length is read from the table-of-contents byte and
//! refused above 120 ms before anything is decoded, a decoder error is a lost packet and not a
//! failure of the call, and the backlog of decoded audio has a hard bound.
//!
//! Jitter: the engine (str0m) already puts the packets in order and holds them back a short
//! while; what comes out is in sequence, with holes where a packet never came. A hole of up to
//! five frames is concealed here (the frame after it carries redundancy when the sender enabled
//! it); a longer one is a pause and is not filled. Playing the result smoothly (a playout buffer of
//! about 60 ms) is the interface's work.

use std::collections::VecDeque;
use std::time::Instant;

use rusty_opus::{Application, OpusDecoder, OpusEncoder};

use crate::proto::{AUDIO_FRAME_SAMPLES, MAX_AUDIO_FRAME_BYTES, MediaError};

/// Samples in one packet we make and one frame we hand back: 20 ms at 48 kHz.
pub const FRAME: usize = 960;
/// The longest Opus packet in samples at 48 kHz: 120 ms.
const MAX_PACKET_SAMPLES: usize = 5760;
/// The most missing frames that are concealed one by one.
const MAX_CONCEALED: u64 = 5;
/// The most decoded samples held for the interface: half a second.
const MAX_BACKLOG: usize = 24_000;
/// The samples a second the receiver decodes at most: twice real time, so a burst after a stall
/// catches up while a peer that sends far more audio than time passes cannot hold the process.
const MAX_DECODE_RATE: f64 = 2.0 * 48_000.0;
/// A packet whose time lies further back than this (one second) is a new start, not a late one.
const RESYNC_SAMPLES: u64 = 48_000;
/// The most bytes of one Opus packet we make.
const MAX_PACKET_BYTES: usize = 1275;
/// The bitrate we start with: wide band speech with margin.
pub const START_BITRATE: i32 = 32_000;

/// The bitrate and the expected loss for a measured loss fraction (0.0 to 1.0).
///
/// The more is lost, the more the encoder is told to expect (it spends bits on redundancy) and the
/// lower the base rate, so that the redundancy does not push a bad link further down.
#[must_use]
pub fn plan(loss: f32) -> (i32, i32) {
    let loss = if loss.is_finite() {
        loss.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let percent = (loss * 100.0).ceil() as i32;
    let expected = percent.min(30);
    let bitrate = match percent {
        0..=2 => START_BITRATE,
        3..=9 => 28_000,
        10..=19 => 24_000,
        _ => 16_000,
    };
    (bitrate, expected)
}

/// The samples in a packet from its first bytes, `None` for one that is not valid or is over 120 ms.
#[must_use]
pub fn packet_samples(packet: &[u8]) -> Option<usize> {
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
    (total <= MAX_PACKET_SAMPLES).then_some(total)
}

/// Turns captured PCM into Opus packets of 20 ms.
pub struct Sender {
    encoder: OpusEncoder,
    pcm: Vec<f32>,
    /// The RTP time (48 kHz samples) of the first sample in `pcm`.
    next_ts: u64,
    /// The capture time at which the last accepted frame ended.
    last_end_us: Option<u64>,
    bitrate: i32,
    expected_loss: i32,
}

impl Sender {
    /// A sender at [`START_BITRATE`] with in-band redundancy on.
    ///
    /// # Errors
    /// [`MediaError::Engine`] when the codec cannot be created.
    pub fn new() -> Result<Self, MediaError> {
        let mut encoder =
            OpusEncoder::new(48_000, 1, Application::Voip).map_err(|_| MediaError::Engine)?;
        encoder.bitrate_bps = START_BITRATE;
        encoder.use_inband_fec = true;
        encoder.packet_loss_perc = 0;
        Ok(Self {
            encoder,
            pcm: Vec::with_capacity(AUDIO_FRAME_SAMPLES[3] + FRAME),
            next_ts: 0,
            last_end_us: None,
            bitrate: START_BITRATE,
            expected_loss: 0,
        })
    }

    /// The bitrate and expected loss now in use.
    #[must_use]
    pub fn setting(&self) -> (i32, i32) {
        (self.bitrate, self.expected_loss)
    }

    /// Follows the loss the other side reports.
    pub fn adapt(&mut self, loss: f32) {
        let (bitrate, expected) = plan(loss);
        self.bitrate = bitrate;
        self.expected_loss = expected;
        self.encoder.bitrate_bps = bitrate;
        self.encoder.packet_loss_perc = expected;
    }

    /// Takes one captured frame (little endian 16 bit mono, a length the pipe already checked).
    /// A gap in the capture clock of more than 200 ms moves the RTP time on by the gap, so that a
    /// pause (a mute) is a pause for the listener and not a burst.
    pub fn push(&mut self, pcm: &[u8], pts_us: u64) {
        let samples = pcm.len() / 2;
        if let Some(end) = self.last_end_us {
            let gap = pts_us.saturating_sub(end);
            if gap > 200_000 {
                // The partial frame left over from before the pause is stale.
                self.pcm.clear();
                self.next_ts += gap.min(10_000_000) * 48 / 1000;
            }
        }
        self.last_end_us = Some(pts_us + samples as u64 * 1_000_000 / 48_000);
        self.pcm.extend(
            pcm.as_chunks::<2>()
                .0
                .iter()
                .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0),
        );
        // If nothing drains the buffer (no send path yet), the oldest audio goes: the buffer
        // must not grow with the capture time.
        if self.pcm.len() > MAX_BACKLOG {
            let drop = (self.pcm.len() - MAX_BACKLOG).next_multiple_of(FRAME);
            self.pcm.drain(..drop.min(self.pcm.len()));
            self.next_ts += drop as u64;
        }
    }

    /// The next packet and the RTP time of its first sample, while a full frame is waiting.
    pub fn next_packet(&mut self) -> Option<(u64, Vec<u8>)> {
        if self.pcm.len() < FRAME {
            return None;
        }
        let mut out = vec![0u8; MAX_PACKET_BYTES];
        let n = self.encoder.encode(&self.pcm[..FRAME], FRAME, &mut out);
        self.pcm.drain(..FRAME);
        let ts = self.next_ts;
        self.next_ts += FRAME as u64;
        let n = n.ok()?;
        out.truncate(n);
        Some((ts, out))
    }
}

/// Turns Opus packets into PCM frames of 20 ms.
pub struct Receiver {
    decoder: OpusDecoder,
    /// The RTP time the next packet should have if nothing is missing.
    expected: Option<u64>,
    out: VecDeque<i16>,
    scratch: Vec<f32>,
    /// The samples that may still be decoded now ([`MAX_DECODE_RATE`], at most [`MAX_BACKLOG`]).
    tokens: f64,
    last: Option<Instant>,
    /// Frames thrown away because the interface did not collect them in time, and packets
    /// thrown away because they came faster than [`MAX_DECODE_RATE`].
    pub dropped: u64,
    /// Packets that did not decode.
    pub bad: u64,
    /// Frames made up for missing packets.
    pub concealed: u64,
}

impl Receiver {
    /// A receiver for mono output.
    ///
    /// # Errors
    /// [`MediaError::Engine`] when the codec cannot be created.
    pub fn new() -> Result<Self, MediaError> {
        Ok(Self {
            decoder: OpusDecoder::new(48_000, 1).map_err(|_| MediaError::Engine)?,
            expected: None,
            out: VecDeque::with_capacity(MAX_BACKLOG),
            scratch: vec![0.0; MAX_PACKET_SAMPLES],
            tokens: MAX_BACKLOG as f64,
            last: None,
            dropped: 0,
            bad: 0,
            concealed: 0,
        })
    }

    fn put(&mut self, n: usize) {
        let n = n.min(self.scratch.len());
        for s in &self.scratch[..n] {
            self.out
                .push_back((s * 32768.0).round().clamp(-32768.0, 32767.0) as i16);
        }
        // The interface is behind: the oldest audio goes, in whole frames.
        while self.out.len() > MAX_BACKLOG {
            self.out.drain(..FRAME);
            self.dropped += 1;
        }
    }

    /// Takes one packet (`ts`: its RTP time at 48 kHz) that arrived at `now`.
    pub fn push(&mut self, ts: u64, packet: &[u8], now: Instant) {
        let dt = self
            .last
            .map_or(0.0, |l| now.saturating_duration_since(l).as_secs_f64());
        self.last = Some(now);
        self.tokens = (self.tokens + dt * MAX_DECODE_RATE).min(MAX_BACKLOG as f64);
        let Some(samples) = packet_samples(packet) else {
            self.bad += 1;
            return;
        };
        let samples64 = samples as u64;
        let mut missing = 0;
        let end = ts.saturating_add(samples64);
        if let Some(expected) = self.expected
            && end <= expected
            && expected - end > RESYNC_SAMPLES
        {
            // The peer's clock went back far (a new stream, a restarted sender): its packets are
            // not late, the time starts again here.
            self.expected = None;
        }
        if let Some(expected) = self.expected {
            if end <= expected {
                // Late or twice: its time has passed.
                return;
            }
            let gap = ts.saturating_sub(expected);
            missing = gap / FRAME as u64;
            if !(1..=MAX_CONCEALED).contains(&missing) {
                missing = 0;
            }
        }
        // Every decoded sample costs, the made-up ones too.
        let cost = (samples64 + missing * FRAME as u64) as f64;
        if self.tokens < cost {
            self.dropped += 1;
            return;
        }
        self.tokens -= cost;
        if missing > 0 {
            // All but the last missing frame are made up; the last one is rebuilt from the
            // redundancy in this packet when the sender wrote it, else made up as well.
            for i in 0..missing {
                let n = if i + 1 == missing {
                    self.decoder
                        .decode_fec(packet, FRAME, &mut self.scratch)
                        .unwrap_or(0)
                } else {
                    self.decoder
                        .decode(&[], FRAME, &mut self.scratch)
                        .unwrap_or(0)
                };
                self.concealed += 1;
                self.put(n);
            }
        }
        match self
            .decoder
            .decode(packet, MAX_PACKET_SAMPLES, &mut self.scratch)
        {
            Ok(n) => self.put(n),
            Err(_) => self.bad += 1,
        }
        self.expected = Some(end);
    }

    /// The next frame of 20 ms as little endian 16 bit PCM, when a whole one is ready.
    pub fn pop(&mut self) -> Option<Vec<u8>> {
        if self.out.len() < FRAME {
            return None;
        }
        let mut bytes = Vec::with_capacity(FRAME * 2);
        for s in self.out.drain(..FRAME) {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        debug_assert!(bytes.len() <= MAX_AUDIO_FRAME_BYTES);
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Power of `freq` in a mono i16 signal (Goertzel), relative to the signal's power.
    fn tone_ratio(pcm: &[i16], freq: f64) -> f64 {
        let n = pcm.len() as f64;
        let w = 2.0 * std::f64::consts::PI * freq / 48_000.0;
        let (mut s1, mut s2) = (0.0f64, 0.0f64);
        let c = 2.0 * w.cos();
        let mut energy = 0.0f64;
        for &x in pcm {
            let x = f64::from(x);
            energy += x * x;
            let s0 = x + c * s1 - s2;
            s2 = s1;
            s1 = s0;
        }
        let power = s1 * s1 + s2 * s2 - c * s1 * s2;
        if energy == 0.0 {
            0.0
        } else {
            2.0 * power / (n * energy)
        }
    }

    fn tone(from: usize, n: usize) -> Vec<u8> {
        (from..from + n)
            .flat_map(|i| {
                let v = (f64::sin(2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0)
                    * 8000.0) as i16;
                v.to_le_bytes()
            })
            .collect()
    }

    /// The arrival time of frame `f` of a stream in real time (20 ms a frame).
    fn at(f: usize) -> Instant {
        static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *T0.get_or_init(Instant::now) + std::time::Duration::from_millis(20 * f as u64)
    }

    fn samples(bytes: &[u8]) -> Vec<i16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect()
    }

    #[test]
    fn capture_nobody_drains_does_not_grow_the_buffer() {
        let mut tx = Sender::new().unwrap();
        for f in 0..2000usize {
            tx.push(&tone(f * FRAME, FRAME), f as u64 * 20_000);
        }
        assert!(tx.pcm.len() <= MAX_BACKLOG, "{}", tx.pcm.len());
        // The time of the first kept sample still matches what was dropped.
        assert_eq!(tx.next_ts + tx.pcm.len() as u64, 2000 * FRAME as u64);
    }

    #[test]
    fn a_tone_survives_the_codec() {
        let mut tx = Sender::new().unwrap();
        let mut rx = Receiver::new().unwrap();
        let mut got = Vec::new();
        for f in 0..100usize {
            tx.push(&tone(f * FRAME, FRAME), f as u64 * 20_000);
            while let Some((ts, p)) = tx.next_packet() {
                rx.push(ts, &p, at(f));
            }
            while let Some(frame) = rx.pop() {
                got.extend(samples(&frame));
            }
        }
        assert!(got.len() >= 90 * FRAME, "{}", got.len());
        // Skip the start-up, measure the rest.
        let ratio = tone_ratio(&got[10 * FRAME..], 440.0);
        assert!(ratio > 0.9, "440 Hz carries {ratio} of the power");
        assert_eq!(rx.bad, 0);
        assert_eq!(rx.concealed, 0);
    }

    #[test]
    fn frames_of_other_lengths_are_cut_into_twenty_milliseconds() {
        let mut tx = Sender::new().unwrap();
        let mut packets = 0;
        // 10 ms frames come two to a packet, a 60 ms frame makes three.
        for f in 0..4usize {
            tx.push(&tone(f * 480, 480), f as u64 * 10_000);
            while tx.next_packet().is_some() {
                packets += 1;
            }
        }
        assert_eq!(packets, 2);
        tx.push(&tone(0, 2880), 40_000);
        let mut ts = Vec::new();
        while let Some((t, _)) = tx.next_packet() {
            ts.push(t);
        }
        assert_eq!(ts, [1920, 2880, 3840]);
    }

    #[test]
    fn a_pause_in_the_capture_clock_moves_the_rtp_time() {
        let mut tx = Sender::new().unwrap();
        tx.push(&tone(0, FRAME), 0);
        assert_eq!(tx.next_packet().unwrap().0, 0);
        // One second of silence later (a mute): 48000 samples further.
        tx.push(&tone(0, FRAME), 1_020_000);
        assert_eq!(tx.next_packet().unwrap().0, 960 + 48_000);
        // A pts that jumps back changes nothing.
        tx.push(&tone(0, FRAME), 5);
        assert_eq!(tx.next_packet().unwrap().0, 960 + 48_000 + 960);
    }

    #[test]
    fn lost_packets_are_concealed_and_the_count_is_kept() {
        let mut tx = Sender::new().unwrap();
        let mut rx = Receiver::new().unwrap();
        let mut got = 0usize;
        for f in 0..60usize {
            tx.push(&tone(f * FRAME, FRAME), f as u64 * 20_000);
            while let Some((ts, p)) = tx.next_packet() {
                // Every 7th packet and two in a row at 30 are lost.
                if f % 7 == 3 || f == 30 || f == 31 {
                    continue;
                }
                rx.push(ts, &p, at(f));
            }
            while let Some(frame) = rx.pop() {
                got += frame.len() / 2;
            }
        }
        // 10 isolated losses (3, 10, ..., 52, 59 is the last) plus the pair.
        assert!(rx.concealed >= 8, "{}", rx.concealed);
        assert!(got >= 50 * FRAME, "{got}");
        assert_eq!(rx.bad, 0);
    }

    #[test]
    fn a_long_gap_is_a_pause_not_filled() {
        let mut tx = Sender::new().unwrap();
        let mut rx = Receiver::new().unwrap();
        for f in [0usize, 1, 100] {
            tx.push(&tone(f * FRAME, FRAME), (f as u64) * 20_000 + 1);
            let (ts, p) = tx.next_packet().unwrap();
            // The sender's own clock moved on for the pause only through its pts.
            rx.push(ts, &p, at(f));
        }
        assert_eq!(rx.concealed, 0);
    }

    #[test]
    fn a_clock_that_goes_far_back_starts_again_and_does_not_mute_the_voice() {
        let mut tx = Sender::new().unwrap();
        let mut rx = Receiver::new().unwrap();
        let mut got = 0usize;
        for f in 0..100usize {
            tx.push(&tone(f * FRAME, FRAME), f as u64 * 20_000);
            let (ts, p) = tx.next_packet().unwrap();
            // The first half at a late time, the second from zero (the sender started again).
            let ts = if f < 50 {
                ts + 10_000_000
            } else {
                ts - 50 * FRAME as u64
            };
            rx.push(ts, &p, at(f));
            if f >= 50 {
                while let Some(frame) = rx.pop() {
                    got += frame.len() / 2;
                }
            } else {
                while rx.pop().is_some() {}
            }
        }
        assert!(got >= 45 * FRAME, "{got}");
        // A time at the very end of the range overflows nothing.
        tx.push(&tone(0, FRAME), 2_000_000);
        let (_, p) = tx.next_packet().unwrap();
        rx.push(u64::MAX - 10, &p, at(100));
        rx.push(u64::MAX, &p, at(101));
    }

    #[test]
    fn hostile_packets_are_counted_not_decoded() {
        let mut rx = Receiver::new().unwrap();
        for p in [
            &[][..],
            &[0xff],
            &[0x03],
            &[0x03, 0x00],
            &[0x03, 0x3f, 1, 2, 3],
            &[0xff; 2000],
            &[0x78, 1, 2],
        ] {
            rx.push(0, p, at(0));
        }
        // Whatever happened, nothing is queued past the bound and nothing panicked.
        let mut n = 0;
        while rx.pop().is_some() {
            n += 1;
        }
        assert!(n <= MAX_BACKLOG / FRAME + 1);
        assert!(rx.bad >= 2);
    }

    #[test]
    fn a_flood_of_long_packets_is_decoded_at_twice_real_time_at_most() {
        // The longest packet a peer can send: code 3, 48 frames of 2.5 ms, 120 ms in 2 bytes,
        // and each one later than the last, so none is a duplicate.
        let flood = [0x03 | (16 << 3), 48];
        assert_eq!(packet_samples(&flood), Some(MAX_PACKET_SAMPLES));
        let mut rx = Receiver::new().unwrap();
        let mut decoded = 0usize;
        let mut ts = 0u64;
        for i in 0..1000u64 {
            // Five hundred at once, then five hundred spread over one second.
            let now = at(0) + std::time::Duration::from_millis(i.saturating_sub(500) * 2);
            rx.push(ts, &flood, now);
            ts += MAX_PACKET_SAMPLES as u64;
            while let Some(frame) = rx.pop() {
                decoded += frame.len() / 2;
            }
        }
        let budget = MAX_BACKLOG + MAX_DECODE_RATE as usize;
        assert!(decoded <= budget, "{decoded} > {budget}");
        assert!(rx.dropped > 900, "{}", rx.dropped);
    }

    #[test]
    fn a_slow_consumer_is_bounded() {
        let mut tx = Sender::new().unwrap();
        let mut rx = Receiver::new().unwrap();
        for f in 0..200usize {
            tx.push(&tone(f * FRAME, FRAME), f as u64 * 20_000);
            let (ts, p) = tx.next_packet().unwrap();
            rx.push(ts, &p, at(f));
        }
        assert!(rx.out.len() <= MAX_BACKLOG);
        assert!(rx.dropped > 0);
    }

    #[test]
    fn the_bitrate_follows_the_loss_in_steps() {
        let rates: Vec<i32> = [0.0, 0.01, 0.05, 0.12, 0.3, 1.0]
            .iter()
            .map(|l| plan(*l).0)
            .collect();
        assert_eq!(rates, [32_000, 32_000, 28_000, 24_000, 16_000, 16_000]);
        assert!(rates.windows(2).all(|w| w[0] >= w[1]));
        assert_eq!(plan(0.0).1, 0);
        assert_eq!(plan(0.12).1, 12);
        assert_eq!(plan(0.9).1, 30);
        // Nonsense from the network is no loss.
        assert_eq!(plan(f32::NAN), plan(0.0));
        assert_eq!(plan(-3.0), plan(0.0));
        let mut s = Sender::new().unwrap();
        s.adapt(0.12);
        assert_eq!(s.setting(), (24_000, 12));
    }

    #[test]
    fn packet_lengths_come_from_the_first_bytes() {
        assert_eq!(packet_samples(&[0x78]), Some(960)); // CELT 20 ms
        assert_eq!(packet_samples(&[0x08]), Some(960)); // SILK narrow band 20 ms
        assert_eq!(packet_samples(&[0x0b | 0x03, 0x00]), None); // zero frames
        assert_eq!(packet_samples(&[]), None);
        assert_eq!(packet_samples(&[0x0b | 0x03, 49]), None);
        // 48 frames of 60 ms is over the 120 ms limit.
        assert_eq!(packet_samples(&[0x18 | 0x03, 48]), None);
    }
}
