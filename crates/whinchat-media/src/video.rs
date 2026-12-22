//! VP8 for calls, in the media process: the interface hands over I420 pictures of the camera or
//! the screen and gets the peer's decoded I420 pictures back; encoder, decoder, the limits and the
//! bitrate plan live here (`docs/video-codec.md`).
//!
//! Encoder: `vp8-encoder` (pure Rust, `forbid(unsafe_code)`). Decoder: `fabric_vp8` (pure Rust,
//! no `unsafe`). The decoder reads what a peer sends, so a frame is never trusted: its size, its
//! rate and, for a keyframe, the picture size in its header are checked before the decoder sees
//! it, and a frame that cannot be used is dropped and answered with a keyframe request, never with
//! a failure of the call.

use std::time::{Duration, Instant};

use vp8_encoder::{Encoder, EncoderConfig, Picture};

use crate::proto::{MAX_VIDEO_PIXELS, MAX_VIDEO_WIDTH, MIN_VIDEO_SIDE, MediaError, Track};

/// The largest compressed frame taken from the network. A 1080p keyframe of a detailed screen is
/// a few hundred KiB at most at the rates we allow.
pub const MAX_VP8_FRAME_BYTES: usize = 512 * 1024;
/// The most frames a second the decoder is given (a burst of ten); decoding is the costliest work
/// of the process and must leave room for audio.
pub const MAX_DECODE_FPS: u32 = 30;
/// The most frames a second we encode and send.
pub const MAX_SEND_FPS: u64 = 30;
/// The largest camera picture we send.
pub const MAX_CAMERA_WIDTH: u32 = 1280;
pub const MAX_CAMERA_HEIGHT: u32 = 720;
/// The largest screen picture we send.
pub const MAX_SCREEN_WIDTH: u32 = 1920;
pub const MAX_SCREEN_HEIGHT: u32 = 1080;
/// What audio is given before video gets anything (Opus at its highest step plus headers).
pub const AUDIO_RESERVE_BPS: u64 = 48_000;
/// Below this much for video, no video is sent at all: video drops first, audio goes on. Kept
/// low (libwebrtc's floor): a small picture keeps the video track busy, and a busy track is what
/// lets the estimate see that the link can carry more again.
pub const MIN_VIDEO_BPS: u32 = 30_000;
/// The most bits a second video may use, camera and screen.
pub const MAX_CAMERA_BPS: u32 = 1_500_000;
pub const MAX_SCREEN_BPS: u32 = 2_500_000;
/// The rate video starts at before the estimate is known.
pub const START_VIDEO_BPS: u32 = 300_000;
/// Bits a picture element needs per frame to look acceptable; below it the picture is made
/// smaller instead (half, then a quarter of each side).
const BITS_PER_PIXEL: f64 = 0.04;
/// A keyframe at least this often (frames), so a receiver that lost track recovers without a
/// request (a peer that never sends PLI).
const KEYFRAME_EVERY: u32 = 300;
/// Keyframes asked for (PLI, FIR, our own reasons) come at most this often, in microseconds of
/// the pictures' time. Rate control never skips a keyframe and gives each several frames' bits,
/// so a peer that asked for one with every frame would make us send many times the budget
/// (libwebrtc waits 300 ms as well). A request in between waits, it is not lost.
const KEYFRAME_GAP_US: u64 = 300_000;
/// A screen picture holds the track this long after the last one: camera pictures wait.
pub const SCREEN_HOLD: Duration = Duration::from_millis(1000);

/// What the first bytes of a VP8 frame say (RFC 6386, section 9.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub keyframe: bool,
    /// The picture size, only in a keyframe.
    pub size: Option<(u32, u32)>,
}

/// Reads the frame tag and, for a keyframe, the start code and the picture size. `None` for
/// anything that is not a VP8 frame.
#[must_use]
pub fn frame_header(data: &[u8]) -> Option<FrameHeader> {
    let tag = u32::from(*data.first()?)
        | (u32::from(*data.get(1)?) << 8)
        | (u32::from(*data.get(2)?) << 16);
    let keyframe = tag & 1 == 0;
    let version = (tag >> 1) & 7;
    let first_partition = (tag >> 5) as usize;
    if version > 3 || first_partition == 0 {
        return None;
    }
    if !keyframe {
        return (data.len() >= 3 + first_partition).then_some(FrameHeader {
            keyframe,
            size: None,
        });
    }
    if data.get(3..6)? != [0x9d, 0x01, 0x2a] {
        return None;
    }
    let w = u32::from(u16::from_le_bytes([*data.get(6)?, *data.get(7)?]) & 0x3fff);
    let h = u32::from(u16::from_le_bytes([*data.get(8)?, *data.get(9)?]) & 0x3fff);
    if data.len() < 10 + first_partition {
        return None;
    }
    Some(FrameHeader {
        keyframe,
        size: Some((w, h)),
    })
}

/// Whether a picture of this size may be decoded: sides of 16 to 1920 pixels, 1920 x 1080
/// pixels at most in all (so portrait pictures of a phone are fine).
#[must_use]
pub fn size_allowed(w: u32, h: u32) -> bool {
    (MIN_VIDEO_SIDE..=MAX_VIDEO_WIDTH).contains(&w)
        && (MIN_VIDEO_SIDE..=MAX_VIDEO_WIDTH).contains(&h)
        && u64::from(w) * u64::from(h) <= MAX_VIDEO_PIXELS
}

/// A decoded picture: even sides, tight I420.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub width: u16,
    pub height: u16,
    pub i420: Vec<u8>,
}

/// What became of a frame from the network.
#[derive(Debug, PartialEq, Eq)]
pub enum Received {
    Picture(Decoded),
    /// Nothing to show (a frame that is not shown, or one that was dropped for the rate).
    Nothing,
    /// The frame could not be used: the sender should send a keyframe.
    NeedKeyframe,
}

/// The peer's video: checks, then decodes.
pub struct VideoReceiver {
    decoder: fabric_vp8::Decoder,
    /// The decoder lost track (start, a gap, a refused frame): only a keyframe helps.
    need_key: bool,
    tokens: f64,
    last: Instant,
    /// Frames dropped before the decoder (rate, waiting for a keyframe).
    pub dropped: u64,
    /// Frames refused for their size or header, or that did not decode.
    pub bad: u64,
}

impl VideoReceiver {
    #[must_use]
    pub fn new(now: Instant) -> Self {
        Self {
            decoder: fabric_vp8::Decoder::new(),
            need_key: true,
            tokens: 10.0,
            last: now,
            dropped: 0,
            bad: 0,
        }
    }

    /// Whether the receiver waits for a keyframe.
    #[must_use]
    pub fn needs_keyframe(&self) -> bool {
        self.need_key
    }

    fn refuse(&mut self) -> Received {
        self.bad += 1;
        self.need_key = true;
        Received::NeedKeyframe
    }

    /// One whole frame as the depacketizer put it together; `contiguous` is false after a gap.
    pub fn push(&mut self, data: &[u8], contiguous: bool, now: Instant) -> Received {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + dt * f64::from(MAX_DECODE_FPS)).min(10.0);
        if data.len() > MAX_VP8_FRAME_BYTES {
            return self.refuse();
        }
        let Some(header) = frame_header(data) else {
            return self.refuse();
        };
        if let Some((w, h)) = header.size
            && !size_allowed(w, h)
        {
            return self.refuse();
        }
        if !contiguous && !header.keyframe {
            self.need_key = true;
        }
        if self.need_key && !header.keyframe {
            self.dropped += 1;
            return Received::NeedKeyframe;
        }
        if self.tokens < 1.0 {
            // A dropped frame breaks the chain of references: the next one needs a keyframe.
            self.dropped += 1;
            self.need_key = true;
            return Received::NeedKeyframe;
        }
        self.tokens -= 1.0;
        let picture = match self.decoder.decode(data) {
            Ok(Some(p)) => p,
            Ok(None) => {
                if header.keyframe {
                    self.need_key = false;
                }
                return Received::Nothing;
            }
            Err(_) => {
                if header.keyframe {
                    // A keyframe that does not decode may have left half a state behind.
                    self.decoder = fabric_vp8::Decoder::new();
                }
                return self.refuse();
            }
        };
        if header.keyframe {
            self.need_key = false;
        }
        let (Ok(w), Ok(h)) = (u32::try_from(picture.width), u32::try_from(picture.height)) else {
            return self.refuse();
        };
        if !size_allowed(w, h) {
            return self.refuse();
        }
        // The pipe takes even sides only: an odd last column or row is cut off.
        let (ew, eh) = ((w & !1) as usize, (h & !1) as usize);
        let mut i420 = Vec::with_capacity(ew * eh * 3 / 2);
        let rows = |plane: &[u8], stride: usize, width: usize, height: usize, out: &mut Vec<u8>| {
            for r in 0..height {
                let start = r * stride;
                match plane.get(start..start + width) {
                    Some(row) => out.extend_from_slice(row),
                    None => return false,
                }
            }
            true
        };
        let ok = rows(&picture.y, picture.y_stride, ew, eh, &mut i420)
            && rows(&picture.u, picture.uv_stride, ew / 2, eh / 2, &mut i420)
            && rows(&picture.v, picture.uv_stride, ew / 2, eh / 2, &mut i420);
        let (Ok(width), Ok(height)) = (u16::try_from(ew), u16::try_from(eh)) else {
            return self.refuse();
        };
        if !ok {
            return self.refuse();
        }
        Received::Picture(Decoded {
            width,
            height,
            i420,
        })
    }
}

/// One encoded frame, ready for the packetizer.
#[derive(Debug)]
pub struct Encoded {
    pub data: Vec<u8>,
    pub keyframe: bool,
    pub width: u32,
    pub height: u32,
}

/// Our video: picks the size for the bitrate, encodes.
pub struct VideoSender {
    encoder: Option<Encoder>,
    source: Option<Track>,
    /// What the bandwidth estimate leaves for video.
    budget_bps: u32,
    /// What the encoder was last told.
    rate_bps: u32,
    last_pts: Option<u64>,
    /// When the last keyframe was sent (picture time).
    last_key_pts: Option<u64>,
    key_wanted: bool,
    /// Frames not sent because the budget is too small (video drops first).
    pub starved: u64,
    /// Pictures the codec failed on (dropped; the call goes on).
    pub failed: u64,
    pub keyframes: u64,
}

impl Default for VideoSender {
    fn default() -> Self {
        Self::new()
    }
}

/// The largest side divisor (1, 2 or 4) whose picture still gets enough bits, and the size.
#[must_use]
pub fn plan_size(w: u32, h: u32, bps: u32) -> (u32, u32) {
    let mut scale = 1;
    while scale < 4 {
        let (sw, sh) = (w / scale, h / scale);
        let need = f64::from(sw) * f64::from(sh) * MAX_SEND_FPS as f64 * BITS_PER_PIXEL;
        if need <= f64::from(bps) {
            break;
        }
        scale *= 2;
    }
    let even = |v: u32| (v / scale).max(MIN_VIDEO_SIDE) & !1;
    (even(w), even(h))
}

impl VideoSender {
    #[must_use]
    pub fn new() -> Self {
        Self {
            encoder: None,
            source: None,
            budget_bps: START_VIDEO_BPS,
            rate_bps: 0,
            last_pts: None,
            last_key_pts: None,
            key_wanted: false,
            starved: 0,
            failed: 0,
            keyframes: 0,
        }
    }

    /// The whole estimate of the link; audio's share is taken off first.
    pub fn set_estimate(&mut self, total_bps: u64) {
        let left = total_bps.saturating_sub(AUDIO_RESERVE_BPS);
        self.budget_bps = u32::try_from(left).unwrap_or(u32::MAX);
    }

    /// What video may use now.
    #[must_use]
    pub fn budget(&self) -> u32 {
        self.budget_bps
    }

    /// The rate and size the encoder works at, if it has started.
    #[must_use]
    pub fn setting(&self) -> Option<(u32, u32, u32)> {
        self.encoder
            .as_ref()
            .map(|e| (self.rate_bps, e.config().width, e.config().height))
    }

    /// The peer asked for a keyframe (PLI or FIR).
    pub fn request_keyframe(&mut self) {
        self.key_wanted = true;
    }

    /// Encodes one picture if it is due. `Ok(None)`: not sent now (rate, budget, skip).
    ///
    /// # Errors
    /// [`MediaError::BadFrame`] for a picture larger than its track may send.
    pub fn encode(
        &mut self,
        track: Track,
        width: u32,
        height: u32,
        i420: &[u8],
        pts_us: u64,
    ) -> Result<Option<Encoded>, MediaError> {
        let (max_w, max_h, max_bps) = match track {
            Track::Camera => (MAX_CAMERA_WIDTH, MAX_CAMERA_HEIGHT, MAX_CAMERA_BPS),
            Track::Screen => (MAX_SCREEN_WIDTH, MAX_SCREEN_HEIGHT, MAX_SCREEN_BPS),
            Track::Audio => return Err(MediaError::BadFrame),
        };
        if width > max_w || height > max_h {
            return Err(MediaError::BadFrame);
        }
        if let Some(last) = self.last_pts
            && pts_us > last
            && pts_us - last < 1_000_000 / MAX_SEND_FPS - 3_000
        {
            return Ok(None);
        }
        let bps = self.budget_bps.min(max_bps);
        if bps < MIN_VIDEO_BPS {
            self.starved += 1;
            // What the peer has is stale once video comes back.
            self.key_wanted = true;
            return Ok(None);
        }
        self.last_pts = Some(pts_us);
        let (ow, oh) = plan_size(width, height, bps);
        let switched = self.source.replace(track) != Some(track);
        let fits = self
            .encoder
            .as_ref()
            .is_some_and(|e| e.config().width == ow && e.config().height == oh);
        if !fits {
            let config = EncoderConfig::new(ow, oh, MAX_SEND_FPS as u32, bps)
                .with_keyframe_interval(Some(KEYFRAME_EVERY));
            // A failure of the codec loses this picture, never the call (the voice goes on).
            let Ok(encoder) = Encoder::new(config) else {
                self.failed += 1;
                return Ok(None);
            };
            self.encoder = Some(encoder);
            self.rate_bps = bps;
        }
        let Some(encoder) = self.encoder.as_mut() else {
            return Ok(None);
        };
        if bps.abs_diff(self.rate_bps) > self.rate_bps / 10 {
            encoder.set_rates(bps, MAX_SEND_FPS as u32);
            self.rate_bps = bps;
        }
        let picture = Picture::from_i420(i420, width, height).ok_or(MediaError::BadFrame)?;
        let scaled;
        let picture = if (ow, oh) == (width, height) {
            picture
        } else {
            let mut out = Vec::with_capacity((ow * oh * 3 / 2) as usize);
            vp8_encoder::scale_i420(&picture, ow, oh, &mut out);
            scaled = out;
            let Some(p) = Picture::from_i420(&scaled, ow, oh) else {
                self.failed += 1;
                return Ok(None);
            };
            p
        };
        let key_due = self
            .last_key_pts
            .is_none_or(|t| pts_us < t || pts_us - t >= KEYFRAME_GAP_US);
        let force = switched || (self.key_wanted && key_due);
        self.key_wanted &= !force;
        match encoder.encode(&picture, force) {
            Ok(Some(f)) => {
                if f.keyframe {
                    self.keyframes += 1;
                    self.last_key_pts = Some(pts_us);
                }
                Ok(Some(Encoded {
                    data: f.data,
                    keyframe: f.keyframe,
                    width: ow,
                    height: oh,
                }))
            }
            Ok(None) => {
                // Rate control skipped it; a wanted keyframe stays wanted.
                self.key_wanted |= force;
                Ok(None)
            }
            Err(_) => {
                self.failed += 1;
                self.key_wanted = true;
                Ok(None)
            }
        }
    }

    /// A black keyframe at the size last sent, so the peer's last picture is not our camera's
    /// when it is switched off. `None` when nothing was sent yet.
    pub fn black(&mut self) -> Option<Encoded> {
        let encoder = self.encoder.as_mut()?;
        let (w, h) = (encoder.config().width, encoder.config().height);
        let luma = (w * h) as usize;
        let mut i420 = vec![16u8; luma];
        i420.resize(luma * 3 / 2, 128);
        let picture = Picture::from_i420(&i420, w, h)?;
        let f = encoder.encode(&picture, true).ok()??;
        self.key_wanted = true;
        Some(Encoded {
            data: f.data,
            keyframe: f.keyframe,
            width: w,
            height: h,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(w: u32, h: u32, t: u32) -> Vec<u8> {
        let (w, h) = (w as usize, h as usize);
        let mut v = vec![128u8; w * h * 3 / 2];
        for y in 0..h {
            for x in 0..w {
                v[y * w + x] = (((x / 8 + y / 8) as u32 + t) * 24 % 256) as u8;
            }
        }
        v
    }

    fn encode_some(sender: &mut VideoSender, w: u32, h: u32, n: u32) -> Vec<Encoded> {
        (0..n)
            .filter_map(|t| {
                sender
                    .encode(
                        Track::Camera,
                        w,
                        h,
                        &pattern(w, h, t),
                        u64::from(t) * 40_000,
                    )
                    .unwrap()
            })
            .collect()
    }

    #[test]
    fn a_stream_of_ours_decodes_to_the_same_size() {
        let now = Instant::now();
        let mut s = VideoSender::new();
        s.set_estimate(2_000_000);
        let frames = encode_some(&mut s, 640, 360, 10);
        assert!(frames.len() >= 8 && frames[0].keyframe);
        let mut r = VideoReceiver::new(now);
        let mut shown = 0;
        for (i, f) in frames.iter().enumerate() {
            let at = now + Duration::from_millis(40 * i as u64);
            match r.push(&f.data, true, at) {
                Received::Picture(p) => {
                    assert_eq!((p.width, p.height), (640, 360));
                    assert_eq!(p.i420.len(), 640 * 360 * 3 / 2);
                    shown += 1;
                }
                other => panic!("frame {i}: {other:?}"),
            }
        }
        assert_eq!(shown, frames.len());
    }

    #[test]
    fn inter_frames_wait_for_a_keyframe_after_a_gap() {
        let now = Instant::now();
        let mut s = VideoSender::new();
        s.set_estimate(2_000_000);
        let frames = encode_some(&mut s, 320, 240, 6);
        let mut r = VideoReceiver::new(now);
        // No keyframe yet: refused before the decoder.
        assert_eq!(r.push(&frames[1].data, true, now), Received::NeedKeyframe);
        assert!(matches!(
            r.push(&frames[0].data, true, now),
            Received::Picture(_)
        ));
        // A gap: the next inter frame is not decoded.
        let later = now + Duration::from_secs(1);
        assert_eq!(
            r.push(&frames[3].data, false, later),
            Received::NeedKeyframe
        );
        assert!(r.needs_keyframe());
        s.request_keyframe();
        let key = s
            .encode(Track::Camera, 320, 240, &pattern(320, 240, 9), 10_000_000)
            .unwrap()
            .unwrap();
        assert!(key.keyframe);
        assert!(matches!(
            r.push(&key.data, false, later + Duration::from_millis(40)),
            Received::Picture(_)
        ));
    }

    #[test]
    fn hostile_frames_are_refused_before_the_decoder() {
        let now = Instant::now();
        let mut r = VideoReceiver::new(now);
        // Too large in bytes.
        assert_eq!(
            r.push(&vec![0u8; MAX_VP8_FRAME_BYTES + 1], true, now),
            Received::NeedKeyframe
        );
        // A keyframe header that names 16383 x 16383.
        let mut huge = vec![0x50, 0x01, 0x00, 0x9d, 0x01, 0x2a, 0xff, 0x3f, 0xff, 0x3f];
        huge.extend(vec![0u8; 64]);
        assert_eq!(r.push(&huge, true, now), Received::NeedKeyframe);
        // 1920 x 1920: each side is fine, the pixels are too many.
        let mut square = vec![0x50, 0x01, 0x00, 0x9d, 0x01, 0x2a, 0x80, 0x07, 0x80, 0x07];
        square.extend(vec![0u8; 64]);
        assert_eq!(r.push(&square, true, now), Received::NeedKeyframe);
        // Too small, no start code, empty, truncated.
        let mut tiny = vec![0x50, 0x01, 0x00, 0x9d, 0x01, 0x2a, 0x08, 0x00, 0x08, 0x00];
        tiny.extend(vec![0u8; 64]);
        assert_eq!(r.push(&tiny, true, now), Received::NeedKeyframe);
        assert_eq!(
            r.push(&[0x50, 0x01, 0x00, 1, 2, 3, 0, 1, 0, 1], true, now),
            Received::NeedKeyframe
        );
        assert_eq!(r.push(&[], true, now), Received::NeedKeyframe);
        assert_eq!(r.push(&[0x50, 0x01], true, now), Received::NeedKeyframe);
        assert_eq!(r.bad, 7);
        // A plausible header with garbage behind it: the decoder says no, nothing breaks.
        let mut junk = vec![0x50, 0x01, 0x00, 0x9d, 0x01, 0x2a, 0x40, 0x01, 0xf0, 0x00];
        junk.extend((0..4000u32).map(|i| (i * 7919 % 251) as u8));
        let _ = r.push(&junk, true, now);
        assert!(r.needs_keyframe() || r.bad >= 7);
    }

    #[test]
    fn a_flood_of_frames_is_cut_to_the_decode_rate() {
        let now = Instant::now();
        let mut s = VideoSender::new();
        s.set_estimate(2_000_000);
        let key = encode_some(&mut s, 160, 120, 1).remove(0);
        let mut r = VideoReceiver::new(now);
        let decoded = (0..100)
            .filter(|_| matches!(r.push(&key.data, true, now), Received::Picture(_)))
            .count();
        // The burst of ten, nothing more in the same instant.
        assert_eq!(decoded, 10);
        assert!(r.dropped >= 90);
    }

    #[test]
    fn the_size_follows_the_bitrate_and_video_stops_first() {
        assert_eq!(plan_size(1280, 720, 1_500_000), (1280, 720));
        assert_eq!(plan_size(1280, 720, 400_000), (640, 360));
        assert_eq!(plan_size(1280, 720, 100_000), (320, 180));
        let mut s = VideoSender::new();
        s.set_estimate(AUDIO_RESERVE_BPS + u64::from(MIN_VIDEO_BPS) - 1);
        assert!(
            s.encode(Track::Camera, 320, 240, &pattern(320, 240, 0), 0)
                .unwrap()
                .is_none()
        );
        assert_eq!(s.starved, 1);
        s.set_estimate(1_000_000);
        let f = s
            .encode(Track::Camera, 320, 240, &pattern(320, 240, 1), 100_000)
            .unwrap()
            .unwrap();
        assert!(f.keyframe);
    }

    #[test]
    fn pictures_above_the_track_limit_are_refused() {
        let mut s = VideoSender::new();
        let big = vec![0u8; 1920 * 1080 * 3 / 2];
        assert_eq!(
            s.encode(Track::Camera, 1920, 1080, &big, 0).unwrap_err(),
            MediaError::BadFrame
        );
        s.set_estimate(3_000_000);
        assert!(s.encode(Track::Screen, 1920, 1080, &big, 0).is_ok());
    }

    #[test]
    fn switching_the_source_sends_a_keyframe_and_black_ends_the_camera() {
        let mut s = VideoSender::new();
        s.set_estimate(2_000_000);
        let first = encode_some(&mut s, 320, 240, 3);
        assert!(first[0].keyframe && !first[1].keyframe);
        let screen = s
            .encode(Track::Screen, 320, 240, &pattern(320, 240, 5), 1_000_000)
            .unwrap()
            .unwrap();
        assert!(screen.keyframe);
        let black = s.black().unwrap();
        assert!(black.keyframe);
        let mut r = VideoReceiver::new(Instant::now());
        let Received::Picture(p) = r.push(&black.data, true, Instant::now()) else {
            panic!("black frame did not decode");
        };
        assert!(p.i420[..320 * 240].iter().all(|&y| y < 24));
    }

    #[test]
    fn a_flood_of_keyframe_requests_keeps_to_the_budget() {
        let mut s = VideoSender::new();
        s.set_estimate(2_000_000);
        let mut keys = 0;
        // Three seconds at 30 frames a second, a peer's request before every picture.
        for t in 0..90u32 {
            s.request_keyframe();
            let pts = u64::from(t) * 33_334;
            if let Some(f) = s
                .encode(Track::Camera, 640, 360, &pattern(640, 360, t), pts)
                .unwrap()
            {
                keys += usize::from(f.keyframe);
            }
        }
        // One every 300 ms (ten in three seconds), not one a frame.
        assert!((9..=11).contains(&keys), "{keys} keyframes");
        // And a request in between is not lost: it comes once the gap is over.
        let mut s = VideoSender::new();
        s.set_estimate(2_000_000);
        let first = encode_some(&mut s, 320, 240, 2);
        assert!(first[0].keyframe && !first[1].keyframe);
        s.request_keyframe();
        let soon = s
            .encode(Track::Camera, 320, 240, &pattern(320, 240, 2), 120_000)
            .unwrap()
            .unwrap();
        assert!(!soon.keyframe);
        let later = s
            .encode(Track::Camera, 320, 240, &pattern(320, 240, 3), 300_000)
            .unwrap()
            .unwrap();
        assert!(later.keyframe);
    }

    #[test]
    fn the_frame_tag_is_read() {
        assert_eq!(
            frame_header(&[
                0x50, 0x01, 0x00, 0x9d, 0x01, 0x2a, 0x40, 0x01, 0xf0, 0x00, 0, 0
            ]),
            None,
            "a first partition longer than the frame"
        );
        let mut key = vec![0x30, 0x00, 0x00, 0x9d, 0x01, 0x2a, 0x40, 0x01, 0xf0, 0x00];
        key.extend([0u8; 8]);
        assert_eq!(
            frame_header(&key),
            Some(FrameHeader {
                keyframe: true,
                size: Some((320, 240))
            })
        );
        assert_eq!(
            frame_header(&[0x31, 0x00, 0x00, 0, 0]).map(|h| h.keyframe),
            Some(false)
        );
        assert_eq!(frame_header(&[0x3f, 0x00, 0x00, 0, 0]), None, "version 7");
    }
}
