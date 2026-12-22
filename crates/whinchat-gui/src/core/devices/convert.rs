//! Pure conversions between what a device gives and what the media pipe takes: resampling to
//! 48 kHz, cutting 20 ms frames, RGBA to I420, scaling a picture down into the pipe's limits,
//! and a small picture for the settings preview. No device, no Qt, no I/O: tested with synthetic
//! buffers.

use whinchat_media::proto::{MAX_VIDEO_HEIGHT, MAX_VIDEO_WIDTH, MIN_VIDEO_SIDE};

use super::{FRAME_SAMPLES, SAMPLE_RATE, VideoFrame};

/// Why a picture could not be converted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConvertError {
    /// The buffer is shorter than the sides say, or a side is 0 or absurd.
    BadBuffer,
    /// A side is below the smallest the pipe takes.
    TooSmall,
}

// ---- audio ----

const HALF_TAPS: usize = 16;
const PHASES: usize = 128;

/// A streaming resampler of mono 16 bit audio to 48 kHz: a windowed-sinc low-pass sampled at the
/// output instants. It keeps its state between calls, so any chunking gives the same result.
///
/// shortcut: 32 taps with 128 interpolated phases: good for the 8 to 96 kHz rates devices offer
/// (about 40 dB down at the new Nyquist for a factor of two); upgrade to a longer kernel if a
/// real device shows aliasing.
pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    table: Vec<f32>,
    buf: Vec<f32>,
    /// The position of the next output in `buf`, in input samples.
    pos: f64,
    passthrough: bool,
}

impl Resampler {
    /// `None` for a rate that is 0 or above 384 kHz.
    #[must_use]
    pub fn new(from_rate: u32) -> Option<Self> {
        Self::with_rates(from_rate, SAMPLE_RATE)
    }

    /// Any rate to any rate (the speaker needs 48 kHz to what the device wants).
    #[must_use]
    pub fn with_rates(from_rate: u32, to_rate: u32) -> Option<Self> {
        let ok = |r: u32| (1..=384_000).contains(&r);
        if !ok(from_rate) || !ok(to_rate) {
            return None;
        }
        let step = f64::from(from_rate) / f64::from(to_rate);
        let cutoff = (1.0 / step).min(1.0);
        let mut table = vec![0.0_f32; (PHASES + 1) * 2 * HALF_TAPS];
        for p in 0..=PHASES {
            let frac = p as f64 / PHASES as f64;
            let mut sum = 0.0;
            let row = &mut table[p * 2 * HALF_TAPS..(p + 1) * 2 * HALF_TAPS];
            for (i, slot) in row.iter_mut().enumerate() {
                // The tap `i` is input sample `floor(pos) - HALF_TAPS + 1 + i`.
                let t = (i as f64 - (HALF_TAPS as f64 - 1.0)) - frac;
                let x = std::f64::consts::PI * cutoff * t;
                let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                let w = 0.5 + 0.5 * (std::f64::consts::PI * t / HALF_TAPS as f64).cos();
                let v = cutoff * sinc * if t.abs() < HALF_TAPS as f64 { w } else { 0.0 };
                *slot = v as f32;
                sum += v;
            }
            for slot in row.iter_mut() {
                *slot = (f64::from(*slot) / sum) as f32;
            }
        }
        Some(Self {
            step,
            table,
            buf: vec![0.0; HALF_TAPS],
            pos: HALF_TAPS as f64,
            passthrough: from_rate == to_rate,
        })
    }

    /// Resamples a chunk; the output so far is returned, the rest waits for more input.
    pub fn process(&mut self, input: &[i16]) -> Vec<i16> {
        if self.passthrough {
            return input.to_vec();
        }
        self.buf.extend(input.iter().map(|&s| f32::from(s)));
        let mut out = Vec::with_capacity((input.len() as f64 / self.step) as usize + 2);
        loop {
            let base = self.pos.floor() as usize;
            if base + HALF_TAPS >= self.buf.len() {
                break;
            }
            let frac = self.pos - base as f64;
            let ph = frac * PHASES as f64;
            let p0 = ph.floor() as usize;
            let mix = (ph - p0 as f64) as f32;
            let r0 = &self.table[p0 * 2 * HALF_TAPS..(p0 + 1) * 2 * HALF_TAPS];
            let r1 = &self.table[(p0 + 1) * 2 * HALF_TAPS..(p0 + 2) * 2 * HALF_TAPS];
            let src = &self.buf[base + 1 - HALF_TAPS..base + 1 + HALF_TAPS];
            let mut acc = 0.0_f32;
            for i in 0..2 * HALF_TAPS {
                acc += src[i] * (r0[i] + (r1[i] - r0[i]) * mix);
            }
            out.push(acc.round().clamp(-32768.0, 32767.0) as i16);
            self.pos += self.step;
        }
        // Keep the history the next output needs, drop the rest.
        let keep_from = (self.pos.floor() as usize).saturating_sub(HALF_TAPS);
        if keep_from > 0 {
            self.buf.drain(..keep_from);
            self.pos -= keep_from as f64;
        }
        out
    }
}

/// Cuts a stream into frames of 20 ms. It never holds more than a second: a consumer that stalls
/// loses the oldest samples, not memory.
#[derive(Default)]
pub struct Framer {
    buf: Vec<i16>,
}

/// The most samples a [`Framer`] keeps.
const FRAMER_MAX: usize = SAMPLE_RATE as usize;

impl Framer {
    pub fn push(&mut self, samples: &[i16]) {
        self.buf.extend_from_slice(samples);
        if self.buf.len() > FRAMER_MAX {
            let drop = self.buf.len() - FRAMER_MAX;
            self.buf.drain(..drop);
        }
    }

    /// The next whole frame, if there is one.
    pub fn pop(&mut self) -> Option<Vec<i16>> {
        if self.buf.len() < FRAME_SAMPLES {
            return None;
        }
        Some(self.buf.drain(..FRAME_SAMPLES).collect())
    }

    pub fn clear(&mut self) {
        self.buf.clear();
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

/// Samples as the bytes of the media pipe (little endian).
#[must_use]
pub fn pcm_to_bytes(pcm: &[i16]) -> Vec<u8> {
    pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// The samples of bytes from the media pipe; a trailing odd byte is dropped.
#[must_use]
pub fn pcm_from_bytes(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect()
}

/// The level of a frame: root mean square and peak, both from 0 to 1.
#[must_use]
pub fn level(pcm: &[i16]) -> (f32, f32) {
    if pcm.is_empty() {
        return (0.0, 0.0);
    }
    let mut sum = 0.0_f64;
    let mut peak = 0_i32;
    for &s in pcm {
        let v = i32::from(s);
        sum += f64::from(v) * f64::from(v);
        peak = peak.max(v.abs());
    }
    let rms = (sum / pcm.len() as f64).sqrt() / 32768.0;
    (rms as f32, (peak as f32 / 32768.0).min(1.0))
}

// ---- pictures ----

/// The pixel layout of a buffer from a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// Bytes R, G, B, A.
    Rgba,
    /// Bytes B, G, R, A.
    Bgra,
}

/// The sides of a picture of `w` x `h` that fits `max_w` x `max_h`, keeps its shape and has even
/// sides (never above the pipe's limits). `None` when a side would fall below the pipe's minimum.
#[must_use]
pub fn fit_within(w: u32, h: u32, max_w: u32, max_h: u32) -> Option<(u32, u32)> {
    let (max_w, max_h) = (max_w.min(MAX_VIDEO_WIDTH), max_h.min(MAX_VIDEO_HEIGHT));
    if w == 0 || h == 0 {
        return None;
    }
    let (mut nw, mut nh) = (w, h);
    if w > max_w || h > max_h {
        let scale = (f64::from(max_w) / f64::from(w)).min(f64::from(max_h) / f64::from(h));
        nw = (f64::from(w) * scale).floor() as u32;
        nh = (f64::from(h) * scale).floor() as u32;
    }
    nw &= !1;
    nh &= !1;
    (nw >= MIN_VIDEO_SIDE && nh >= MIN_VIDEO_SIDE).then_some((nw, nh))
}

/// A picture of 8 bit colour with four bytes per pixel to I420 (BT.601, limited range); an odd
/// side loses its last row or column. `stride` is the bytes per row of the buffer.
///
/// # Errors
/// [`ConvertError`] for a buffer that is too short or sides outside what the pipe takes.
pub fn rgba_to_i420(
    width: u32,
    height: u32,
    stride: usize,
    format: PixelFormat,
    data: &[u8],
) -> Result<VideoFrame, ConvertError> {
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return Err(ConvertError::BadBuffer);
    }
    let (w, h) = ((width & !1) as usize, (height & !1) as usize);
    if w < MIN_VIDEO_SIDE as usize || h < MIN_VIDEO_SIDE as usize {
        return Err(ConvertError::TooSmall);
    }
    let needed = stride.checked_mul(h - 1).and_then(|n| n.checked_add(w * 4));
    if stride < width as usize * 4 || needed.is_none_or(|n| data.len() < n) {
        return Err(ConvertError::BadBuffer);
    }
    let (ri, bi) = match format {
        PixelFormat::Rgba => (0, 2),
        PixelFormat::Bgra => (2, 0),
    };
    let px = |x: usize, y: usize| {
        let o = y * stride + x * 4;
        (
            i32::from(data[o + ri]),
            i32::from(data[o + 1]),
            i32::from(data[o + bi]),
        )
    };
    let mut out = vec![0_u8; w * h * 3 / 2];
    let (yp, rest) = out.split_at_mut(w * h);
    let (up, vp) = rest.split_at_mut(w * h / 4);
    for y in 0..h {
        for x in 0..w {
            let (r, g, b) = px(x, y);
            yp[y * w + x] = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16).clamp(0, 255) as u8;
        }
    }
    for cy in 0..h / 2 {
        for cx in 0..w / 2 {
            let (mut r, mut g, mut b) = (0, 0, 0);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (pr, pg, pb) = px(cx * 2 + dx, cy * 2 + dy);
                r += pr;
                g += pg;
                b += pb;
            }
            let (r, g, b) = ((r + 2) / 4, (g + 2) / 4, (b + 2) / 4);
            up[cy * (w / 2) + cx] =
                (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
            vp[cy * (w / 2) + cx] =
                (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
        }
    }
    Ok(VideoFrame {
        width: w as u16,
        height: h as u16,
        i420: out,
    })
}

/// Averages the area of `src` that each pixel of the smaller `dst` covers.
fn shrink_plane(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let mut out = vec![0_u8; dw * dh];
    for dy in 0..dh {
        let y0 = dy * sh / dh;
        let y1 = ((dy + 1) * sh).div_ceil(dh).clamp(y0 + 1, sh);
        for dx in 0..dw {
            let x0 = dx * sw / dw;
            let x1 = ((dx + 1) * sw).div_ceil(dw).clamp(x0 + 1, sw);
            let mut sum = 0_u32;
            for y in y0..y1 {
                for &v in &src[y * sw + x0..y * sw + x1] {
                    sum += u32::from(v);
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            out[dy * dw + dx] = ((sum + n / 2) / n) as u8;
        }
    }
    out
}

/// Makes a picture smaller to `w` x `h` (even sides, not larger than the picture). A picture that
/// already has these sides is returned as it is.
///
/// # Errors
/// [`ConvertError::BadBuffer`] for a frame that does not fit its sides or a size that is larger.
pub fn shrink_i420(frame: VideoFrame, w: u32, h: u32) -> Result<VideoFrame, ConvertError> {
    let (sw, sh) = (usize::from(frame.width), usize::from(frame.height));
    if frame.i420.len() != sw * sh * 3 / 2 {
        return Err(ConvertError::BadBuffer);
    }
    let (dw, dh) = (w as usize, h as usize);
    if dw == sw && dh == sh {
        return Ok(frame);
    }
    if dw == 0 || dh == 0 || dw > sw || dh > sh || dw % 2 != 0 || dh % 2 != 0 {
        return Err(ConvertError::BadBuffer);
    }
    let (ys, rest) = frame.i420.split_at(sw * sh);
    let (us, vs) = rest.split_at(sw * sh / 4);
    let mut out = shrink_plane(ys, sw, sh, dw, dh);
    out.extend(shrink_plane(us, sw / 2, sh / 2, dw / 2, dh / 2));
    out.extend(shrink_plane(vs, sw / 2, sh / 2, dw / 2, dh / 2));
    Ok(VideoFrame {
        width: w as u16,
        height: h as u16,
        i420: out,
    })
}

/// A picture of any size to one that fits the limits (device buffer in, pipe frame out).
///
/// # Errors
/// [`ConvertError`].
pub fn device_picture(
    width: u32,
    height: u32,
    stride: usize,
    format: PixelFormat,
    data: &[u8],
    max_w: u32,
    max_h: u32,
) -> Result<VideoFrame, ConvertError> {
    let frame = rgba_to_i420(width, height, stride, format, data)?;
    let (w, h) = fit_within(
        u32::from(frame.width),
        u32::from(frame.height),
        max_w,
        max_h,
    )
    .ok_or(ConvertError::TooSmall)?;
    shrink_i420(frame, w, h)
}

/// The picture as 24 bit BGR rows, top row first (for the preview and the tests).
#[must_use]
pub fn i420_to_bgr(frame: &VideoFrame) -> Vec<u8> {
    let (w, h) = (usize::from(frame.width), usize::from(frame.height));
    let mut out = Vec::with_capacity(w * h * 3);
    if frame.i420.len() < w * h * 3 / 2 {
        return out;
    }
    let up = &frame.i420[w * h..];
    let vp = &frame.i420[w * h + w * h / 4..];
    for y in 0..h {
        for x in 0..w {
            let c = i32::from(frame.i420[y * w + x]) - 16;
            let d = i32::from(up[(y / 2) * (w / 2) + x / 2]) - 128;
            let e = i32::from(vp[(y / 2) * (w / 2) + x / 2]) - 128;
            let r = (298 * c + 409 * e + 128) >> 8;
            let g = (298 * c - 100 * d - 208 * e + 128) >> 8;
            let b = (298 * c + 516 * d + 128) >> 8;
            out.push(b.clamp(0, 255) as u8);
            out.push(g.clamp(0, 255) as u8);
            out.push(r.clamp(0, 255) as u8);
        }
    }
    out
}

/// A 24 bit BMP file of the picture, for an image element in the interface.
#[must_use]
pub fn bmp(frame: &VideoFrame) -> Vec<u8> {
    let (w, h) = (usize::from(frame.width), usize::from(frame.height));
    let bgr = i420_to_bgr(frame);
    if bgr.len() != w * h * 3 {
        return Vec::new();
    }
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54_u32.to_le_bytes());
    out.extend_from_slice(&40_u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&24_u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for y in (0..h).rev() {
        out.extend_from_slice(&bgr[y * w * 3..(y + 1) * w * 3]);
        out.resize(out.len() + (row - w * 3), 0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f64, n: usize, amp: f64) -> Vec<i16> {
        (0..n)
            .map(|i| {
                (amp * (2.0 * std::f64::consts::PI * hz * i as f64 / f64::from(rate)).sin()) as i16
            })
            .collect()
    }

    fn rms(x: &[i16]) -> f64 {
        (x.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn upsampling_keeps_the_tone_and_the_length() {
        let mut r = Resampler::new(44_100).unwrap();
        let input = tone(44_100, 1000.0, 44_100, 10_000.0);
        let out = r.process(&input);
        // One second in, one second out, give or take the filter's delay.
        assert!((47_900..=48_100).contains(&out.len()), "{}", out.len());
        let body = &out[2000..out.len() - 2000];
        let r = rms(body);
        assert!((r - 7071.0).abs() < 150.0, "rms {r}");
        // The pitch is right: count the rising zero crossings.
        let crossings = body.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        let secs = body.len() as f64 / 48_000.0;
        assert!((crossings as f64 / secs - 1000.0).abs() < 15.0);
    }

    #[test]
    fn downsampling_removes_what_aliases() {
        let mut r = Resampler::new(96_000).unwrap();
        let keep = r.process(&tone(96_000, 1000.0, 96_000, 10_000.0));
        let mut r = Resampler::new(96_000).unwrap();
        // 30 kHz is above the new Nyquist (24 kHz): without the filter it folds to 18 kHz.
        let alias = r.process(&tone(96_000, 30_000.0, 96_000, 10_000.0));
        let (k, a) = (rms(&keep[2000..]), rms(&alias[2000..]));
        assert!(k > 6500.0, "{k}");
        assert!(a < k / 30.0, "kept {k}, alias {a}");
    }

    #[test]
    fn chunking_does_not_change_the_result() {
        let input = tone(16_000, 300.0, 16_000, 8000.0);
        let whole = Resampler::new(16_000).unwrap().process(&input);
        let mut r = Resampler::new(16_000).unwrap();
        let mut parts = Vec::new();
        for c in input.chunks(37) {
            parts.extend(r.process(c));
        }
        assert_eq!(whole, parts);
        assert!((47_900..=48_100).contains(&whole.len()));
    }

    #[test]
    fn the_speaker_direction_works_too() {
        let mut r = Resampler::with_rates(48_000, 44_100).unwrap();
        let out = r.process(&tone(48_000, 1000.0, 48_000, 10_000.0));
        assert!((44_000..=44_200).contains(&out.len()), "{}", out.len());
        assert!((rms(&out[2000..out.len() - 2000]) - 7071.0).abs() < 150.0);
        assert!(Resampler::with_rates(48_000, 0).is_none());
    }

    #[test]
    fn the_native_rate_passes_through_and_silly_rates_do_not_exist() {
        let mut r = Resampler::new(48_000).unwrap();
        assert_eq!(r.process(&[1, 2, 3]), vec![1, 2, 3]);
        assert!(Resampler::new(0).is_none());
        assert!(Resampler::new(10_000_000).is_none());
    }

    #[test]
    fn the_framer_cuts_frames_and_is_bounded() {
        let mut f = Framer::default();
        f.push(&vec![1; 1000]);
        assert_eq!(f.pop().map(|x| x.len()), Some(FRAME_SAMPLES));
        assert!(f.pop().is_none());
        assert_eq!(f.len(), 40);
        f.push(&vec![2; 920]);
        assert_eq!(f.pop().unwrap()[39..41], [1, 2]);
        // A consumer that stalls loses the oldest, not memory.
        f.push(&vec![3; 5 * SAMPLE_RATE as usize]);
        assert!(f.len() <= SAMPLE_RATE as usize);
    }

    #[test]
    fn pcm_bytes_round_trip_and_an_odd_byte_is_dropped() {
        let pcm = vec![0, 1, -1, i16::MAX, i16::MIN];
        let mut bytes = pcm_to_bytes(&pcm);
        assert_eq!(pcm_from_bytes(&bytes), pcm);
        bytes.push(9);
        assert_eq!(pcm_from_bytes(&bytes), pcm);
    }

    #[test]
    fn level_is_rms_and_peak() {
        assert_eq!(level(&[]), (0.0, 0.0));
        let (r, p) = level(&vec![16384; 100]);
        assert!((r - 0.5).abs() < 1e-6 && (p - 0.5).abs() < 1e-6);
        let (r, p) = level(&[i16::MIN, 0, 0, 0]);
        assert!((p - 1.0).abs() < 1e-6 && (r - 0.5).abs() < 1e-6);
    }

    fn solid(w: usize, h: usize, px: [u8; 4]) -> Vec<u8> {
        px.iter().copied().cycle().take(w * h * 4).collect()
    }

    #[test]
    fn solid_colours_convert_to_the_known_yuv() {
        // Black, white, mid grey and red in limited range BT.601.
        for (px, y, u, v) in [
            ([0, 0, 0, 255], 16, 128, 128),
            ([255, 255, 255, 255], 235, 128, 128),
            ([128, 128, 128, 255], 126, 128, 128),
            ([255, 0, 0, 255], 82, 90, 240),
        ] {
            let f = rgba_to_i420(32, 16, 128, PixelFormat::Rgba, &solid(32, 16, px)).unwrap();
            assert!(f.is_valid());
            let (yy, uu, vv) = (f.i420[0], f.i420[32 * 16], f.i420[32 * 16 + 32 * 16 / 4]);
            assert!((i32::from(yy) - y).abs() <= 1, "{px:?} y {yy}");
            assert!((i32::from(uu) - u).abs() <= 1, "{px:?} u {uu}");
            assert!((i32::from(vv) - v).abs() <= 1, "{px:?} v {vv}");
        }
        // BGRA swaps red and blue.
        let red_bgra = rgba_to_i420(
            32,
            16,
            128,
            PixelFormat::Bgra,
            &solid(32, 16, [0, 0, 255, 255]),
        )
        .unwrap();
        assert!((i32::from(red_bgra.i420[0]) - 82).abs() <= 1);
    }

    #[test]
    fn odd_sides_lose_a_row_and_bad_buffers_are_refused() {
        let f = rgba_to_i420(33, 17, 132, PixelFormat::Rgba, &solid(33, 17, [9, 9, 9, 9])).unwrap();
        assert_eq!((f.width, f.height), (32, 16));
        assert!(f.is_valid());
        // A stride larger than the row is honoured.
        let f = rgba_to_i420(32, 16, 160, PixelFormat::Rgba, &solid(40, 16, [9, 9, 9, 9])).unwrap();
        assert_eq!(f.width, 32);
        assert_eq!(
            rgba_to_i420(32, 16, 128, PixelFormat::Rgba, &[0; 10]),
            Err(ConvertError::BadBuffer)
        );
        assert_eq!(
            rgba_to_i420(0, 16, 128, PixelFormat::Rgba, &[0; 10]),
            Err(ConvertError::BadBuffer)
        );
        assert_eq!(
            rgba_to_i420(8, 8, 32, PixelFormat::Rgba, &[0; 256]),
            Err(ConvertError::TooSmall)
        );
        assert_eq!(
            rgba_to_i420(32, 16, 100, PixelFormat::Rgba, &[0; 4096]),
            Err(ConvertError::BadBuffer)
        );
    }

    #[test]
    fn pictures_fit_the_limits() {
        assert_eq!(fit_within(1280, 720, 1920, 1080), Some((1280, 720)));
        assert_eq!(fit_within(3840, 2160, 1920, 1080), Some((1920, 1080)));
        assert_eq!(fit_within(4000, 1000, 1920, 1080), Some((1920, 480)));
        assert_eq!(fit_within(1001, 501, 2000, 2000), Some((1000, 500)));
        assert_eq!(fit_within(1920, 1080, 640, 360), Some((640, 360)));
        // Never above the pipe's limit, whatever is asked.
        assert_eq!(fit_within(5000, 5000, 9999, 9999), Some((1080, 1080)));
        assert_eq!(fit_within(10, 10, 1920, 1080), None);
        assert_eq!(fit_within(4000, 20, 1920, 1080), None);
        assert_eq!(fit_within(0, 5, 1920, 1080), None);
    }

    #[test]
    fn shrinking_keeps_colour_and_validity() {
        let big = rgba_to_i420(
            1920,
            1080,
            7680,
            PixelFormat::Rgba,
            &solid(1920, 1080, [255, 0, 0, 255]),
        )
        .unwrap();
        let small = shrink_i420(big.clone(), 320, 180).unwrap();
        assert!(small.is_valid());
        assert_eq!((small.width, small.height), (320, 180));
        assert_eq!(small.i420[0], big.i420[0]);
        assert_eq!(shrink_i420(big.clone(), 1920, 1080).unwrap(), big);
        assert!(shrink_i420(big.clone(), 3840, 2160).is_err());
        assert!(shrink_i420(big.clone(), 321, 180).is_err());
        // A gradient keeps its mean.
        let mut px = Vec::new();
        for _y in 0..64 {
            for x in 0..64_u32 {
                let v = (x * 4) as u8;
                px.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let g = rgba_to_i420(64, 64, 256, PixelFormat::Rgba, &px).unwrap();
        let s = shrink_i420(g.clone(), 16, 16).unwrap();
        let mean = |f: &VideoFrame, n: usize| {
            f.i420[..n].iter().map(|&b| f64::from(b)).sum::<f64>() / n as f64
        };
        assert!((mean(&g, 64 * 64) - mean(&s, 16 * 16)).abs() < 2.0);
    }

    #[test]
    fn a_device_picture_ends_within_the_limits() {
        let f = device_picture(
            2560,
            1440,
            2560 * 4,
            PixelFormat::Rgba,
            &solid(2560, 1440, [1, 2, 3, 4]),
            1280,
            720,
        )
        .unwrap();
        assert_eq!((f.width, f.height), (1280, 720));
        assert!(f.is_valid());
    }

    #[test]
    fn hostile_sizes_and_buffers_never_panic_and_a_result_is_always_valid() {
        let sizes = [
            0_u32,
            1,
            2,
            15,
            16,
            17,
            33,
            640,
            1281,
            4096,
            16_384,
            16_385,
            u32::MAX,
        ];
        let lens = [0_usize, 1, 63, 64, 4096, 40_000];
        let strides = [0_usize, 1, 3, 64, 4096, usize::MAX];
        let mut ok = 0;
        for &w in &sizes {
            for &h in &sizes {
                for &l in &lens {
                    for &st in &strides {
                        let data = vec![7_u8; l];
                        for fmt in [PixelFormat::Rgba, PixelFormat::Bgra] {
                            if let Ok(f) = device_picture(w, h, st, fmt, &data, 1280, 720) {
                                assert!(f.is_valid(), "{w}x{h} stride {st} len {l}");
                                ok += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(ok > 0, "some combination must work");
    }

    #[test]
    fn the_preview_bmp_is_a_well_formed_file() {
        let f = rgba_to_i420(
            32,
            16,
            128,
            PixelFormat::Rgba,
            &solid(32, 16, [255, 0, 0, 255]),
        )
        .unwrap();
        let b = bmp(&f);
        assert_eq!(&b[..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(b[2..6].try_into().unwrap()) as usize,
            b.len()
        );
        assert_eq!(b.len(), 54 + 32 * 3 * 16);
        // The first pixel is mostly red (BGR order).
        let (bl, gr, re) = (b[54], b[55], b[56]);
        assert!(re > 230 && bl < 25 && gr < 25, "{bl} {gr} {re}");
        let odd = VideoFrame {
            width: 17,
            height: 16,
            i420: vec![0; 5],
        };
        assert!(bmp(&odd).is_empty());
    }
}
