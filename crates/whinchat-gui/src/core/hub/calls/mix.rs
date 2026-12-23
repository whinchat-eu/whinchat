//! The voices of a group call for the one speaker. Through a media server every participant
//! arrives in a session of its own; each session's 20 ms frames are added into one timeline
//! (each session writes at its own cursor) instead of being played one after the other, which
//! played two voices as one stream of twice the length, cut into pieces.
//!
//! What is ready is handed out at once: up to where every session has written, or, when a session
//! lags (it went quiet or left), up to `LAG` behind the newest sample. A call with one session
//! passes its frames through unchanged.
//!
//! A session that lagged only because its frames came late (a burst after a stall of the network
//! or of the interface) gives up the part the speaker already played silence for: played after
//! its time it would cut a gap into the voice, shift it, and hand the speaker more sound than time.
//! Its media time tells late from paused: a sender that paused moves its media time on (see
//! `whinchat_media::audio`), and a voice back from a pause loses nothing.

use std::collections::{HashMap, VecDeque};

use whinchat_media::proto::SessionId;

/// How far one session may run ahead of a quiet one before the quiet one counts as silent
/// (three frames of 48 kHz mono).
const LAG: usize = 3 * 960;
/// A jump of a session's media time beyond this is a pause (or a loss), not lateness.
const PAUSE_US: u64 = 200_000;

#[derive(Default)]
pub(super) struct Mixer {
    buf: VecDeque<i32>,
    /// Where each session writes its next sample (an index into `buf`).
    cursor: HashMap<SessionId, usize>,
    /// Per session: samples already handed out without it (it lagged), which its late frames
    /// give up, and the media time of its last frame.
    owed: HashMap<SessionId, (usize, u64)>,
}

impl Mixer {
    /// Adds one frame of `from` (little-endian 16-bit samples) and returns what is ready for the
    /// speaker, in the same encoding (empty: nothing yet).
    pub(super) fn push(&mut self, from: SessionId, pcm: &[u8], pts_us: u64) -> Vec<u8> {
        let at = *self.cursor.entry(from).or_insert(0);
        let mut pcm = pcm.as_chunks::<2>().0;
        let (owed, last) = self.owed.entry(from).or_insert((0, pts_us));
        if pts_us.abs_diff(*last) > PAUSE_US {
            *owed = 0;
        }
        *last = pts_us;
        let skip = (*owed).min(pcm.len());
        *owed -= skip;
        pcm = &pcm[skip..];
        for (i, s) in pcm.iter().enumerate() {
            let v = i32::from(i16::from_le_bytes(*s));
            match self.buf.get_mut(at + i) {
                Some(slot) => *slot += v,
                None => self.buf.push_back(v),
            }
        }
        self.cursor.insert(from, at + pcm.len());
        let newest = self.buf.len();
        let slowest = self.cursor.values().copied().min().unwrap_or(newest);
        // (So the buffer never holds more than `LAG` plus a frame.)
        let ready = slowest.max(newest.saturating_sub(LAG));
        for (session, c) in &mut self.cursor {
            if let Some((owed, _)) = self.owed.get_mut(session) {
                *owed += ready.saturating_sub(*c);
            }
            *c = c.saturating_sub(ready);
        }
        self.buf
            .drain(..ready)
            .flat_map(|v| {
                i16::try_from(v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)))
                    .unwrap_or_default()
                    .to_le_bytes()
            })
            .collect()
    }

    /// A session that is gone no longer holds the others back.
    pub(super) fn forget(&mut self, session: SessionId) {
        self.cursor.remove(&session);
        self.owed.remove(&session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: i16) -> Vec<u8> {
        std::iter::repeat_n(v.to_le_bytes(), 960)
            .flatten()
            .collect()
    }

    fn samples(b: &[u8]) -> Vec<i16> {
        b.as_chunks::<2>()
            .0
            .iter()
            .map(|s| i16::from_le_bytes(*s))
            .collect()
    }

    #[test]
    fn one_voice_passes_through_unchanged() {
        let mut m = Mixer::default();
        for v in [1, -2, 3] {
            assert_eq!(m.push(SessionId(1), &frame(v), 0), frame(v));
        }
    }

    #[test]
    fn two_voices_are_added_not_played_one_after_the_other() {
        let mut m = Mixer::default();
        let mut out = Vec::new();
        for _ in 0..50 {
            out.extend(m.push(SessionId(1), &frame(1000), 0));
            out.extend(m.push(SessionId(2), &frame(-300), 0));
        }
        let s = samples(&out);
        // One second of the two together, not two seconds of each in turn (the first frame went
        // out alone: a voice that has not spoken yet holds nobody back).
        assert_eq!(s.len(), 50 * 960);
        assert!(s[..960].iter().all(|v| *v == 1000));
        assert!(s[960..].iter().all(|v| *v == 700), "{:?}", &s[960..964]);
        // Loud voices are clipped, not wrapped.
        let mut m = Mixer::default();
        let _ = m.push(SessionId(1), &frame(30_000), 0);
        let both = samples(&m.push(SessionId(2), &frame(30_000), 0));
        assert!(both.iter().all(|v| *v == i16::MAX));
    }

    #[test]
    fn a_quiet_or_gone_voice_holds_the_others_back_only_a_little() {
        let mut m = Mixer::default();
        let _ = m.push(SessionId(1), &frame(5), 0);
        let _ = m.push(SessionId(2), &frame(5), 0);
        // Session 2 goes quiet: session 1 is played with at most `LAG` of delay.
        let mut out = Vec::new();
        for _ in 0..20 {
            out.extend(m.push(SessionId(1), &frame(7), 0));
        }
        assert_eq!(samples(&out).len(), 20 * 960 - LAG);
        assert!(m.buf.len() <= LAG);
        // When it leaves, nothing waits for it.
        m.forget(SessionId(2));
        let next = m.push(SessionId(1), &frame(7), 0);
        assert!(m.buf.is_empty());
        assert_eq!(samples(&next).len(), 960 + LAG);
    }

    /// Frame `i` of a voice: its media time and a level that tells the frames apart.
    fn voice(i: u64) -> (Vec<u8>, u64) {
        (frame(1000 + i16::try_from(i).unwrap() * 10), i * 20_000)
    }

    /// Through a media server one voice may arrive late, in a burst (the network, or a busy
    /// interface). Its late frames must not be played after the time they belong to: that
    /// inserted silence and shifted the voice (a click each time, and more sound than time for
    /// the speaker, R-05).
    #[test]
    fn a_late_voice_is_not_played_later_than_its_time() {
        let mut m = Mixer::default();
        let mut out = Vec::new();
        let silence = |i: u64| (frame(0), i * 20_000);
        let both = |m: &mut Mixer, out: &mut Vec<u8>, i: u64| {
            let (v, t) = voice(i);
            out.extend(m.push(SessionId(1), &v, t));
            let (q, t) = silence(i);
            out.extend(m.push(SessionId(2), &q, t));
        };
        for i in 0..10 {
            both(&mut m, &mut out, i);
        }
        // The voice stalls for six frames while the quiet one goes on, then comes in a burst.
        for i in 10..16 {
            let (q, t) = silence(i);
            out.extend(m.push(SessionId(2), &q, t));
        }
        for i in 10..16 {
            let (v, t) = voice(i);
            out.extend(m.push(SessionId(1), &v, t));
        }
        for i in 16..30 {
            both(&mut m, &mut out, i);
        }
        let s = samples(&out);
        assert!(s.len() <= 30 * 960, "more sound than time: {}", s.len());
        // Each frame of the output is the voice's frame of that time, or silence where the late
        // part was given up; never a frame of another time.
        for (k, f) in s.chunks(960).enumerate() {
            let own = 1000 + i16::try_from(k).unwrap() * 10;
            assert!(
                f.iter().all(|v| *v == own) || f.iter().all(|v| *v == 0),
                "frame {k}: {:?} instead of {own}",
                &f[..2]
            );
        }
        assert!(
            s.chunks(960).filter(|f| f[0] == 0).count() <= 6,
            "the gap stays short"
        );
    }

    /// A voice that paused (muted: its media time jumps, see `whinchat_media::audio`) is played
    /// at once when it comes back; nothing of it is given up.
    #[test]
    fn a_voice_back_from_a_pause_is_not_cut() {
        let mut m = Mixer::default();
        for i in 0..5 {
            let (v, t) = voice(i);
            let _ = m.push(SessionId(1), &v, t);
            let _ = m.push(SessionId(2), &frame(0), t);
        }
        for i in 5..55 {
            let _ = m.push(SessionId(2), &frame(0), i * 20_000);
        }
        let mut out = Vec::new();
        for i in 55..60 {
            let (v, t) = voice(i);
            out.extend(m.push(SessionId(1), &v, t));
            out.extend(m.push(SessionId(2), &frame(0), t));
        }
        let s = samples(&out);
        assert!(
            s.contains(&(1000 + 550)),
            "the first frame after the pause is heard"
        );
    }
}
