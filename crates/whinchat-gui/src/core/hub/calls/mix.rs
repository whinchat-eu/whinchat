//! The voices of a group call for the one speaker. Through a media server every participant
//! arrives in a session of its own; each session's 20 ms frames are added into one timeline
//! (each session writes at its own cursor) instead of being played one after the other, which
//! played two voices as one stream of twice the length, cut into pieces.
//!
//! What is ready is handed out at once: up to where every session has written, or, when a session
//! lags (it went quiet or left), up to `LAG` behind the newest sample. A call with one session
//! passes its frames through unchanged.

use std::collections::{HashMap, VecDeque};

use whinchat_media::proto::SessionId;

/// How far one session may run ahead of a quiet one before the quiet one counts as silent
/// (three frames of 48 kHz mono).
const LAG: usize = 3 * 960;
/// The most samples held (a session that runs away does not grow the buffer without end).
const MAX_HELD: usize = 48_000;

#[derive(Default)]
pub(super) struct Mixer {
    buf: VecDeque<i32>,
    /// Where each session writes its next sample (an index into `buf`).
    cursor: HashMap<SessionId, usize>,
}

impl Mixer {
    /// Adds one frame of `from` (little-endian 16-bit samples) and returns what is ready for the
    /// speaker, in the same encoding (empty: nothing yet).
    pub(super) fn push(&mut self, from: SessionId, pcm: &[u8]) -> Vec<u8> {
        let at = *self.cursor.entry(from).or_insert(0);
        for (i, s) in pcm.chunks_exact(2).enumerate() {
            let v = i32::from(i16::from_le_bytes([s[0], s[1]]));
            match self.buf.get_mut(at + i) {
                Some(slot) => *slot += v,
                None => self.buf.push_back(v),
            }
        }
        self.cursor.insert(from, at + pcm.len() / 2);
        let newest = self.buf.len();
        let slowest = self.cursor.values().copied().min().unwrap_or(newest);
        let ready = slowest
            .max(newest.saturating_sub(LAG))
            .max(newest.saturating_sub(MAX_HELD));
        for c in self.cursor.values_mut() {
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
        b.chunks_exact(2)
            .map(|s| i16::from_le_bytes([s[0], s[1]]))
            .collect()
    }

    #[test]
    fn one_voice_passes_through_unchanged() {
        let mut m = Mixer::default();
        for v in [1, -2, 3] {
            assert_eq!(m.push(SessionId(1), &frame(v)), frame(v));
        }
    }

    #[test]
    fn two_voices_are_added_not_played_one_after_the_other() {
        let mut m = Mixer::default();
        let mut out = Vec::new();
        for _ in 0..50 {
            out.extend(m.push(SessionId(1), &frame(1000)));
            out.extend(m.push(SessionId(2), &frame(-300)));
        }
        let s = samples(&out);
        // One second of the two together, not two seconds of each in turn (the first frame went
        // out alone: a voice that has not spoken yet holds nobody back).
        assert_eq!(s.len(), 50 * 960);
        assert!(s[..960].iter().all(|v| *v == 1000));
        assert!(s[960..].iter().all(|v| *v == 700), "{:?}", &s[960..964]);
        // Loud voices are clipped, not wrapped.
        let mut m = Mixer::default();
        let _ = m.push(SessionId(1), &frame(30_000));
        let both = samples(&m.push(SessionId(2), &frame(30_000)));
        assert!(both.iter().all(|v| *v == i16::MAX));
    }

    #[test]
    fn a_quiet_or_gone_voice_holds_the_others_back_only_a_little() {
        let mut m = Mixer::default();
        let _ = m.push(SessionId(1), &frame(5));
        let _ = m.push(SessionId(2), &frame(5));
        // Session 2 goes quiet: session 1 is played with at most `LAG` of delay.
        let mut out = Vec::new();
        for _ in 0..20 {
            out.extend(m.push(SessionId(1), &frame(7)));
        }
        assert_eq!(samples(&out).len(), 20 * 960 - LAG);
        assert!(m.buf.len() <= LAG);
        // When it leaves, nothing waits for it.
        m.forget(SessionId(2));
        let next = m.push(SessionId(1), &frame(7));
        assert!(m.buf.is_empty());
        assert_eq!(samples(&next).len(), 960 + LAG);
    }
}
