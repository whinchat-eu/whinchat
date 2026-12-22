//! The ring tone of an incoming call and the ringback of an outgoing one, made in code while it
//! plays: no sound file, nothing of anyone else (GPL-3.0-or-later like the rest of the program).
//!
//! * **Ring** (incoming): two soft chimes (a fifth apart, 784 Hz and 523 Hz with an octave
//!   above each), 0.4 s apart, then quiet; the pattern repeats every 3 s.
//! * **Ringback** (outgoing): one tone of 440 Hz with a little of 480 Hz, 1 s on, 3 s off.
//!
//! Mono, 48 kHz, like the speaker of a call. Every tone fades in and out over 5 ms, so nothing
//! clicks. The volume is the person's choice (0 to 100), applied as a square, closer to how loud
//! it sounds.

use std::f32::consts::TAU;

use super::SAMPLE_RATE;

/// Which tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// An incoming call rings here.
    Ring,
    /// An outgoing call rings at the other end.
    Ringback,
}

/// A tone that plays: what, how loud (0 to 100) and how far it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ring {
    pub tone: Tone,
    pub volume: u8,
}

/// The loudest a tone gets at volume 100: about -6 dBFS.
const PEAK: f32 = 16_000.0;
/// Samples of the fade at both ends of a tone.
const FADE: f32 = SAMPLE_RATE as f32 * 0.005;

fn secs(n: u64) -> f32 {
    n as f32 / SAMPLE_RATE as f32
}

/// One chime: a sine with its octave, struck at `t = 0`, dying away over `len` seconds.
fn chime(freq: f32, t: f32, len: f32) -> f32 {
    if !(0.0..len).contains(&t) {
        return 0.0;
    }
    let edge = (t * SAMPLE_RATE as f32 / FADE)
        .min((len - t) * SAMPLE_RATE as f32 / FADE)
        .min(1.0);
    let decay = (-4.0 * t / len).exp();
    edge * decay * (0.75 * (TAU * freq * t).sin() + 0.25 * (TAU * 2.0 * freq * t).sin())
}

/// The sample `n` (counted from the start of the tone) at full scale, from -1 to 1.
#[must_use]
pub fn sample(tone: Tone, n: u64) -> f32 {
    match tone {
        Tone::Ring => {
            let t = secs(n % (3 * u64::from(SAMPLE_RATE)));
            chime(784.0, t, 0.6) + 0.9 * chime(523.25, t - 0.4, 0.9)
        }
        Tone::Ringback => {
            let t = secs(n % (4 * u64::from(SAMPLE_RATE)));
            if t >= 1.0 {
                return 0.0;
            }
            let edge = (t * SAMPLE_RATE as f32 / FADE)
                .min((1.0 - t) * SAMPLE_RATE as f32 / FADE)
                .min(1.0);
            edge * (0.7 * (TAU * 440.0 * t).sin() + 0.2 * (TAU * 480.0 * t).sin())
        }
    }
}

impl Ring {
    /// The next `out.len()` samples from sample `start` on, at the chosen volume.
    pub fn fill(&self, start: u64, out: &mut [i16]) {
        let v = f32::from(self.volume.min(100)) / 100.0;
        let gain = PEAK * v * v;
        for (i, s) in out.iter_mut().enumerate() {
            *s = (sample(self.tone, start + i as u64) * gain).clamp(-32_767.0, 32_767.0) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(tone: Tone, volume: u8, secs: u32) -> Vec<i16> {
        let mut v = vec![0; (SAMPLE_RATE * secs) as usize];
        Ring { tone, volume }.fill(0, &mut v);
        v
    }

    fn rms(s: &[i16]) -> f32 {
        (s.iter().map(|x| f32::from(*x).powi(2)).sum::<f32>() / s.len() as f32).sqrt()
    }

    #[test]
    fn both_tones_are_audible_and_repeat() {
        let ring = render(Tone::Ring, 100, 6);
        let back = render(Tone::Ringback, 100, 8);
        assert!(rms(&ring[..24_000]) > 1_000.0);
        assert!(rms(&back[..24_000]) > 1_000.0);
        // Quiet between the chimes and between the tones.
        assert!(ring[96_000..144_000].iter().all(|s| s.abs() < 50));
        assert!(back[96_000..192_000].iter().all(|s| *s == 0));
        // The same pattern again after one period.
        assert_eq!(ring[..1_000], ring[144_000..145_000]);
        assert_eq!(back[..1_000], back[192_000..193_000]);
    }

    #[test]
    fn the_volume_scales_and_nothing_clips_or_clicks() {
        for tone in [Tone::Ring, Tone::Ringback] {
            let loud = render(tone, 100, 4);
            let soft = render(tone, 30, 4);
            assert!(render(tone, 0, 4).iter().all(|s| *s == 0));
            assert!(rms(&soft) < rms(&loud) / 5.0, "{tone:?}");
            assert!(loud.iter().all(|s| s.unsigned_abs() <= 20_000), "{tone:?}");
            // The first sample starts at silence (a fade, no click).
            assert!(loud[0].abs() < 100 && loud[1].abs() < 200, "{tone:?}");
            let jump = loud.windows(2).map(|w| (w[1] - w[0]).unsigned_abs()).max();
            assert!(jump.unwrap_or(0) < 4_000, "{tone:?}: {jump:?}");
        }
    }

    #[test]
    fn a_volume_above_100_is_100() {
        assert_eq!(render(Tone::Ring, 255, 1), render(Tone::Ring, 100, 1));
    }
}
