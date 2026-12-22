//! Processing of the microphone signal: echo cancellation, noise suppression, automatic gain.
//! It runs in the interface process on the capture path (the media process gets processed
//! frames only), on frames of 20 ms (two blocks of 10 ms) of mono 48 kHz.
//!
//! * **Noise suppression**: `RNNoise` through the pure Rust port `nnnoiseless` (BSD-3-Clause).
//! * **Echo cancellation**: a partitioned frequency-domain adaptive filter (overlap-save, 16
//!   blocks of 10 ms: it learns an echo path of up to 160 ms including the device's delay) with a
//!   double-talk guard and a safety net that falls back to the unprocessed signal when the filter
//!   would make things worse. It is *linear*: what the speaker bends (distortion) is not removed,
//!   and there is no residual-echo suppressor. The test shows the reduction on a synthetic echo;
//!   how it sounds with real speakers and microphones is a matter for a human test.
//! * **Automatic gain**: a slow gain follower towards a level of -20 dBFS (at most +20 dB, at
//!   least -12 dB) that moves only while someone speaks, plus a soft limiter.
//!
//! Nothing here opens a device or keeps audio longer than the filter needs.

use std::collections::VecDeque;
use std::sync::Arc;

use nnnoiseless::DenoiseState;
use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

/// Samples in a block of 10 ms.
pub const BLOCK: usize = 480;
/// Samples in a processed frame (20 ms).
pub const FRAME: usize = 2 * BLOCK;

const FFT_LEN: usize = 2 * BLOCK;
const BINS: usize = BLOCK + 1;
const PARTS: usize = 16;
/// The far end that waits for the near end: more than this is dropped (oldest first).
const FAR_QUEUE_MAX: usize = 3 * BLOCK;

type Spectrum = Vec<Complex<f32>>;

/// Which stages are on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcConfig {
    pub echo_cancel: bool,
    pub noise_suppress: bool,
    pub auto_gain: bool,
}

/// A partitioned frequency-domain adaptive filter that takes the speaker signal out of the
/// microphone signal.
pub struct EchoCanceller {
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
    far_queue: VecDeque<f32>,
    prev_far: Vec<f32>,
    /// Spectra of the last blocks of the far end, newest first.
    far_spec: VecDeque<Spectrum>,
    filter: Vec<Spectrum>,
    far_peaks: VecDeque<f32>,
    hold: u32,
    bad: u32,
    /// How many blocks the filter was frozen or bypassed (for tests and the debug view).
    pub frozen_blocks: u64,
}

impl Default for EchoCanceller {
    fn default() -> Self {
        Self::new()
    }
}

impl EchoCanceller {
    #[must_use]
    pub fn new() -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        Self {
            fwd: planner.plan_fft_forward(FFT_LEN),
            inv: planner.plan_fft_inverse(FFT_LEN),
            far_queue: VecDeque::new(),
            prev_far: vec![0.0; BLOCK],
            far_spec: VecDeque::new(),
            filter: vec![vec![Complex::new(0.0, 0.0); BINS]; PARTS],
            far_peaks: VecDeque::new(),
            hold: 0,
            bad: 0,
            frozen_blocks: 0,
        }
    }

    /// What goes to the speaker (any length); the filter uses it as its reference.
    pub fn push_far(&mut self, pcm: &[i16]) {
        self.far_queue
            .extend(pcm.iter().map(|&s| f32::from(s) / 32768.0));
        while self.far_queue.len() > FAR_QUEUE_MAX {
            self.far_queue.pop_front();
        }
    }

    fn reset_filter(&mut self) {
        for w in &mut self.filter {
            for c in w.iter_mut() {
                *c = Complex::new(0.0, 0.0);
            }
        }
        self.bad = 0;
    }

    fn fft(&self, input: &mut [f32]) -> Spectrum {
        let mut out = self.fwd.make_output_vec();
        // The lengths are fixed here: the transform cannot fail.
        let _ = self.fwd.process(input, &mut out);
        out
    }

    fn ifft(&self, spec: &mut Spectrum) -> Vec<f32> {
        let mut out = self.inv.make_output_vec();
        // DC and Nyquist bins of a real signal have no imaginary part.
        spec[0].im = 0.0;
        spec[BINS - 1].im = 0.0;
        let _ = self.inv.process(spec, &mut out);
        let scale = 1.0 / FFT_LEN as f32;
        for v in &mut out {
            *v *= scale;
        }
        out
    }

    /// Cleans one block of the microphone (`near`, `BLOCK` samples in -1..1) in place.
    pub fn process_block(&mut self, near: &mut [f32]) {
        debug_assert_eq!(near.len(), BLOCK);
        // The reference block: what was sent to the speaker since the last block.
        let mut far = vec![0.0_f32; BLOCK];
        let have_far = self.far_queue.len() >= BLOCK;
        if have_far {
            for (slot, v) in far.iter_mut().zip(self.far_queue.drain(..BLOCK)) {
                *slot = v;
            }
        }
        let far_peak = far.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        let mut frame = Vec::with_capacity(FFT_LEN);
        frame.extend_from_slice(&self.prev_far);
        frame.extend_from_slice(&far);
        self.prev_far = far;
        let spec = self.fft(&mut frame);
        self.far_spec.push_front(spec);
        self.far_spec.truncate(PARTS);
        self.far_peaks.push_front(far_peak);
        self.far_peaks.truncate(PARTS);
        let recent_far = self.far_peaks.iter().fold(0.0_f32, |m, v| m.max(*v));
        if !have_far && recent_far < 1e-4 {
            return; // no far end: nothing to cancel
        }

        // The echo estimate: sum over the partitions of filter times far spectrum.
        let mut est = vec![Complex::new(0.0_f32, 0.0); BINS];
        for (w, x) in self.filter.iter().zip(&self.far_spec) {
            for ((e, wk), xk) in est.iter_mut().zip(w).zip(x) {
                *e += wk * xk;
            }
        }
        let est_time = self.ifft(&mut est);
        let echo = &est_time[BLOCK..];
        let err: Vec<f32> = near.iter().zip(echo).map(|(d, y)| d - y).collect();

        let near_energy: f32 = near.iter().map(|v| v * v).sum();
        let err_energy: f32 = err.iter().map(|v| v * v).sum();
        // The safety net: a result that is clearly worse than the input is not used, and a filter
        // that keeps doing that starts again from zero.
        if err_energy > 2.0 * near_energy + 1e-6 {
            self.bad += 1;
            self.frozen_blocks += 1;
            if self.bad >= 8 {
                self.reset_filter();
            }
            return;
        }
        self.bad = 0;

        // The double-talk guard (Geigel): the microphone is louder than the echo can be.
        let near_peak = near.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        if near_peak > 0.9 * recent_far && recent_far > 0.0 {
            self.hold = 3;
        }
        let adapt = self.hold == 0 && recent_far > 1e-3;
        if self.hold > 0 {
            self.hold -= 1;
        }
        if adapt {
            self.adapt(&err);
        } else {
            self.frozen_blocks += 1;
        }
        near.copy_from_slice(&err);
    }

    /// One normalised step of the filter with the error of this block.
    fn adapt(&mut self, err: &[f32]) {
        let mut padded = vec![0.0_f32; BLOCK];
        padded.extend_from_slice(err);
        let spec_e = self.fft(&mut padded);
        // The power of the far end per bin, summed over all partitions.
        let mut power = vec![0.0_f32; BINS];
        for x in &self.far_spec {
            for (p, xk) in power.iter_mut().zip(x) {
                *p += xk.norm_sqr();
            }
        }
        let mean = power.iter().sum::<f32>() / BINS as f32;
        let floor = 1e-3 * mean + 1e-9;
        const MU: f32 = 0.4;
        for p in 0..self.far_spec.len() {
            let mut grad: Spectrum = self.far_spec[p]
                .iter()
                .zip(&spec_e)
                .zip(&power)
                .map(|((x, e), pw)| x.conj() * e * (MU / (pw + floor)))
                .collect();
            let mut g = self.ifft(&mut grad);
            // The gradient constraint: the filter is BLOCK taps long per partition.
            g[BLOCK..].iter_mut().for_each(|v| *v = 0.0);
            let upd = self.fft(&mut g);
            for (w, u) in self.filter[p].iter_mut().zip(&upd) {
                *w += u;
            }
        }
    }
}

/// Automatic gain: a slow follower towards a level, active only while someone speaks.
pub struct AutoGain {
    gain: f32,
}

impl Default for AutoGain {
    fn default() -> Self {
        Self { gain: 1.0 }
    }
}

const AGC_TARGET: f32 = 0.1; // -20 dBFS (rms)
const AGC_MIN: f32 = 0.25;
const AGC_MAX: f32 = 10.0;
const AGC_FLOOR: f32 = 0.003; // below -50 dBFS it is noise or silence

impl AutoGain {
    /// The gain now (1.0 is no change).
    #[cfg(test)]
    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Works on a frame in -1..1. `speech`: the probability that it is speech, when known.
    pub fn process(&mut self, frame: &mut [f32], speech: Option<f32>) {
        if frame.is_empty() {
            return;
        }
        let rms = (frame.iter().map(|v| v * v).sum::<f32>() / frame.len() as f32).sqrt();
        let before = self.gain;
        if rms > AGC_FLOOR && speech.is_none_or(|p| p > 0.5) {
            let want = (AGC_TARGET / rms).clamp(AGC_MIN, AGC_MAX);
            let rate = if want < self.gain { 0.5 } else { 0.05 };
            self.gain += (want - self.gain) * rate;
        }
        let n = frame.len() as f32;
        for (i, v) in frame.iter_mut().enumerate() {
            let g = before + (self.gain - before) * (i as f32 / n);
            *v = soft_limit(*v * g);
        }
    }
}

/// Passes what is below 0.8 and bends the rest smoothly towards 1.
fn soft_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.8 {
        x
    } else {
        x.signum() * (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh())
    }
}

/// The stages on the capture path.
pub struct AudioProcessor {
    cfg: ProcConfig,
    aec: Option<Box<EchoCanceller>>,
    ns: Option<Box<DenoiseState<'static>>>,
    agc: AutoGain,
    speech: f32,
}

impl AudioProcessor {
    #[must_use]
    pub fn new(cfg: ProcConfig) -> Self {
        let mut p = Self {
            cfg: ProcConfig {
                echo_cancel: false,
                noise_suppress: false,
                auto_gain: false,
            },
            aec: None,
            ns: None,
            agc: AutoGain::default(),
            speech: 0.0,
        };
        p.set_config(cfg);
        p
    }

    /// Switches stages; a stage that is switched on starts fresh.
    pub fn set_config(&mut self, cfg: ProcConfig) {
        if cfg.echo_cancel && self.aec.is_none() {
            self.aec = Some(Box::default());
        }
        if !cfg.echo_cancel {
            self.aec = None;
        }
        if cfg.noise_suppress && self.ns.is_none() {
            self.ns = Some(DenoiseState::new());
        }
        if !cfg.noise_suppress {
            self.ns = None;
        }
        if cfg.auto_gain && !self.cfg.auto_gain {
            self.agc = AutoGain::default();
        }
        self.cfg = cfg;
    }

    #[cfg(test)]
    #[must_use]
    pub fn config(&self) -> ProcConfig {
        self.cfg
    }

    /// What goes to the speaker, for the echo canceller.
    pub fn far_end(&mut self, pcm: &[i16]) {
        if let Some(a) = &mut self.aec {
            a.push_far(pcm);
        }
    }

    /// The probability of speech in the last frame (0 when noise suppression is off).
    #[cfg(test)]
    pub fn speech(&self) -> f32 {
        self.speech
    }

    /// Cleans a frame of 20 ms in place; any other length is left untouched.
    pub fn process(&mut self, pcm: &mut [i16]) {
        if pcm.len() != FRAME || (self.aec.is_none() && self.ns.is_none() && !self.cfg.auto_gain) {
            return;
        }
        let mut x: Vec<f32> = pcm.iter().map(|&s| f32::from(s) / 32768.0).collect();
        if let Some(aec) = &mut self.aec {
            for b in x.as_chunks_mut::<BLOCK>().0 {
                aec.process_block(b);
            }
        }
        let mut vad = None;
        if let Some(ns) = &mut self.ns {
            let mut sum = 0.0;
            for b in x.as_chunks_mut::<BLOCK>().0 {
                // RNNoise works on the scale of 16 bit samples.
                let input: Vec<f32> = b.iter().map(|v| v * 32768.0).collect();
                let mut out = vec![0.0_f32; BLOCK];
                sum += ns.process_frame(&mut out, &input);
                for (slot, v) in b.iter_mut().zip(&out) {
                    *slot = v / 32768.0;
                }
            }
            self.speech = sum / 2.0;
            vad = Some(self.speech);
        } else {
            self.speech = 0.0;
        }
        if self.cfg.auto_gain {
            self.agc.process(&mut x, vad);
        }
        for (s, v) in pcm.iter_mut().zip(&x) {
            *s = (v * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small deterministic generator (no `rand`): numbers in -1..1.
    struct Noise(u64);

    impl Noise {
        fn next(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0
        }
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn to_i16(x: &[f32]) -> Vec<i16> {
        x.iter()
            .map(|v| (v * 32768.0).clamp(-32768.0, 32767.0) as i16)
            .collect()
    }

    /// A signal with the colour and the pauses of speech: noise through a one-pole filter,
    /// with a slow envelope.
    fn speechlike(n: usize, seed: u64, amp: f32) -> Vec<f32> {
        let mut rng = Noise(seed);
        let (mut lp, mut env, mut target) = (0.0_f32, 0.0_f32, 1.0_f32);
        (0..n)
            .map(|i| {
                lp = 0.6 * lp + 0.4 * rng.next();
                if i % 4800 == 0 {
                    target = if rng.next() > -0.6 { 1.0 } else { 0.05 };
                }
                env += (target - env) * 0.001;
                amp * env * lp * 1.6
            })
            .collect()
    }

    /// The echo of `far` in the microphone: 60 ms late, half as loud, plus a weaker second path.
    fn echo_of(far: &[f32]) -> Vec<f32> {
        let d1 = 2880;
        let d2 = 3600;
        (0..far.len())
            .map(|i| {
                let a = if i >= d1 { far[i - d1] * 0.5 } else { 0.0 };
                let b = if i >= d2 { far[i - d2] * 0.2 } else { 0.0 };
                a + b
            })
            .collect()
    }

    /// Runs the canceller over `far` and `near` in blocks, returns the output.
    fn run(aec: &mut EchoCanceller, far: &[f32], near: &[f32]) -> Vec<f32> {
        let mut out = near.to_vec();
        for (f, n) in far
            .as_chunks::<BLOCK>()
            .0
            .iter()
            .zip(out.as_chunks_mut::<BLOCK>().0)
        {
            aec.push_far(&to_i16(f));
            aec.process_block(n);
        }
        out
    }

    #[test]
    fn the_echo_is_reduced_by_a_measurable_amount() {
        let n = 48_000 * 5;
        let far = speechlike(n, 7, 0.5);
        let near = echo_of(&far);
        let mut aec = EchoCanceller::new();
        let out = run(&mut aec, &far, &near);
        // The last second, when the filter has settled.
        let tail = n - 48_000..n;
        let before = rms(&near[tail.clone()]);
        let after = rms(&out[tail]);
        assert!(before > 0.01, "the test signal is too quiet: {before}");
        let erle = 20.0 * (before / after.max(1e-9)).log10();
        assert!(
            erle > 15.0,
            "echo return loss enhancement only {erle:.1} dB"
        );
    }

    #[test]
    fn near_end_speech_survives_double_talk() {
        let n = 48_000 * 6;
        let far = speechlike(n, 11, 0.5);
        let echo = echo_of(&far);
        // Learn the echo first (silence at the near end), then talk over it.
        let learn = 48_000 * 3;
        let talk = speechlike(n, 99, 0.6);
        let near: Vec<f32> = (0..n)
            .map(|i| echo[i] + if i >= learn { talk[i] } else { 0.0 })
            .collect();
        let mut aec = EchoCanceller::new();
        let out = run(&mut aec, &far, &near);
        // What is left over is the near-end speech and not much else: the error against the
        // clean near end is well below the near end itself, and nothing blew up.
        let span = learn + 48_000..n;
        let want = &talk[span.clone()];
        let diff: Vec<f32> = out[span.clone()]
            .iter()
            .zip(want)
            .map(|(a, b)| a - b)
            .collect();
        assert!(
            rms(&diff) < 0.5 * rms(want),
            "diff {} want {}",
            rms(&diff),
            rms(want)
        );
        assert!(out.iter().all(|v| v.is_finite() && v.abs() < 2.0));
    }

    #[test]
    fn without_a_far_end_nothing_changes() {
        let mut rng = Noise(3);
        let near: Vec<f32> = (0..BLOCK * 20).map(|_| rng.next() * 0.2).collect();
        let mut out = near.clone();
        let mut aec = EchoCanceller::new();
        for b in out.as_chunks_mut::<BLOCK>().0 {
            aec.process_block(b);
        }
        assert_eq!(out, near);
    }

    #[test]
    fn a_far_end_that_is_not_in_the_echo_does_no_harm() {
        // The speaker is loud, the microphone hears only its own noise: the safety net and the
        // small step keep the output about as loud as the input.
        let n = 48_000 * 3;
        let far = speechlike(n, 5, 0.5);
        let mut rng = Noise(8);
        let near: Vec<f32> = (0..n).map(|_| rng.next() * 0.05).collect();
        let mut aec = EchoCanceller::new();
        let out = run(&mut aec, &far, &near);
        assert!(rms(&out[n / 2..]) < 1.5 * rms(&near[n / 2..]));
    }

    /// One-pole low-passed noise, like a fan or a room, and a voice-like buzz.
    fn run_ns(mut sample: impl FnMut(usize) -> f32, frames: usize) -> (f32, f32) {
        let mut p = AudioProcessor::new(ProcConfig {
            echo_cancel: false,
            noise_suppress: true,
            auto_gain: false,
        });
        let (mut sum_in, mut sum_out, mut n) = (0.0, 0.0, 0.0);
        for i in 0..frames {
            let mut f: Vec<i16> = (0..FRAME).map(|k| sample(i * FRAME + k) as i16).collect();
            let before = rms(&f.iter().map(|&s| f32::from(s)).collect::<Vec<_>>());
            p.process(&mut f);
            if i >= frames - 50 {
                sum_in += before;
                sum_out += rms(&f.iter().map(|&s| f32::from(s)).collect::<Vec<_>>());
                n += 1.0;
            }
        }
        (sum_in / n, sum_out / n)
    }

    #[test]
    fn steady_coloured_noise_is_suppressed_and_a_voice_like_signal_is_not() {
        let mut rng = Noise(1);
        let mut lp = 0.0_f32;
        let (before, after) = run_ns(
            |_| {
                lp = 0.9 * lp + 0.1 * rng.next();
                lp * 6000.0
            },
            200,
        );
        assert!(
            after < before / 10.0,
            "noise {before} became {after}: less than 20 dB"
        );
        // A buzz with harmonics (a voiced sound) keeps its level.
        let mut rng = Noise(5);
        let mut lp = 0.0_f32;
        let (before, after) = run_ns(
            |i| {
                lp = 0.9 * lp + 0.1 * rng.next();
                let ph = 2.0 * std::f32::consts::PI * 140.0 * i as f32 / 48_000.0;
                let v: f32 = (1..=25)
                    .map(|h| (ph * h as f32).sin() / (h as f32).sqrt())
                    .sum();
                v * 600.0 + lp * 300.0
            },
            300,
        );
        assert!(after > before * 0.7, "voice {before} became {after}");
    }

    #[test]
    fn auto_gain_lifts_quiet_speech_lowers_loud_and_leaves_silence() {
        let mut quiet = AutoGain::default();
        let mut loud = AutoGain::default();
        let mut silence = AutoGain::default();
        let tone = |amp: f32, i: usize| -> Vec<f32> {
            (0..FRAME)
                .map(|k| {
                    amp * (2.0 * std::f32::consts::PI * 300.0 * (i * FRAME + k) as f32 / 48_000.0)
                        .sin()
                })
                .collect()
        };
        let (mut q, mut l, mut s) = (vec![], vec![], vec![]);
        for i in 0..300 {
            q = tone(0.02, i);
            quiet.process(&mut q, None);
            l = tone(0.9, i);
            loud.process(&mut l, None);
            s = vec![0.0; FRAME];
            silence.process(&mut s, None);
        }
        assert!(rms(&q) > 0.07, "quiet became {}", rms(&q));
        assert!(rms(&l) < 0.3, "loud became {}", rms(&l));
        assert!(l.iter().all(|v| v.abs() <= 1.0));
        assert!((silence.gain() - 1.0).abs() < 1e-6 && rms(&s) == 0.0);
        // Not speech (as the noise suppressor says): the gain does not move.
        let mut g = AutoGain::default();
        for i in 0..50 {
            g.process(&mut tone(0.02, i), Some(0.1));
        }
        assert!((g.gain() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_processor_with_everything_off_is_the_identity_and_other_lengths_pass() {
        let mut p = AudioProcessor::new(ProcConfig {
            echo_cancel: false,
            noise_suppress: false,
            auto_gain: false,
        });
        let mut f: Vec<i16> = (0..FRAME as i16).collect();
        let copy = f.clone();
        p.process(&mut f);
        assert_eq!(f, copy);
        p.set_config(ProcConfig {
            echo_cancel: true,
            noise_suppress: true,
            auto_gain: true,
        });
        let mut short = vec![5_i16; 100];
        p.process(&mut short);
        assert_eq!(short, vec![5; 100]);
        // And everything on does not break a frame: finite, same length.
        let mut full: Vec<i16> = (0..FRAME)
            .map(|i| ((i * 37) % 2000) as i16 - 1000)
            .collect();
        p.far_end(&[100; FRAME]);
        p.process(&mut full);
        assert_eq!(full.len(), FRAME);
    }
}
