//! A bounded ring of the application's log lines, for the tail of a report.
//!
//! The ring sits **behind** the scrubbing writer (`Scrubbed(RingWriter)`): it only ever sees
//! lines the credentials were already taken out of, and it lives in memory only, never on disk.
//! It holds the last [`MAX_LINES`] lines of at most [`MAX_LINE_BYTES`] bytes. The report layer
//! (`scrub::log_tail`) cleans them once more and keeps warnings and errors only.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};

pub const MAX_LINES: usize = 200;
pub const MAX_LINE_BYTES: usize = 600;

#[derive(Clone, Default)]
pub struct LogRing {
    lines: Arc<Mutex<VecDeque<String>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LogRing {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the lines of `text` (an event ends in a line break).
    pub fn push_text(&self, text: &str) {
        let mut lines = lock(&self.lines);
        Self::add(&mut lines, text);
    }

    fn add(lines: &mut VecDeque<String>, text: &str) {
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let mut end = line.len().min(MAX_LINE_BYTES);
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            lines.push_back(line[..end].to_string());
            while lines.len() > MAX_LINES {
                lines.pop_front();
            }
        }
    }

    /// The lines, oldest first.
    pub fn lines(&self) -> Vec<String> {
        lock(&self.lines).iter().cloned().collect()
    }

    /// As [`Self::lines`] for a panic hook: it never waits for a lock the panicking thread may
    /// hold (nothing then).
    pub fn try_lines(&self) -> Vec<String> {
        match self.lines.try_lock() {
            Ok(l) => l.iter().cloned().collect(),
            Err(TryLockError::Poisoned(p)) => p.into_inner().iter().cloned().collect(),
            Err(TryLockError::WouldBlock) => Vec::new(),
        }
    }

    pub fn clear(&self) {
        lock(&self.lines).clear();
    }

    /// The writer factory for `tracing-subscriber`: `Scrubbed(ring.make_writer_factory(inner))`.
    pub fn tee<M>(&self, inner: M) -> Tee<M> {
        Tee {
            ring: self.clone(),
            inner,
        }
    }
}

/// Writes every event to `inner` and to the ring.
pub struct Tee<M> {
    ring: LogRing,
    inner: M,
}

pub struct TeeWriter<W> {
    ring: LogRing,
    inner: W,
}

impl<'a, M: tracing_subscriber::fmt::MakeWriter<'a> + 'a> tracing_subscriber::fmt::MakeWriter<'a>
    for Tee<M>
{
    type Writer = TeeWriter<M::Writer>;
    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter {
            ring: self.ring.clone(),
            inner: self.inner.make_writer(),
        }
    }
}

impl<W: io::Write> io::Write for TeeWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.ring.push_text(&String::from_utf8_lossy(buf));
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use tracing_subscriber::fmt::MakeWriter as _;

    #[test]
    fn the_ring_is_bounded_in_lines_and_bytes() {
        let ring = LogRing::new();
        for i in 0..(MAX_LINES + 50) {
            ring.push_text(&format!("line {i}\n"));
        }
        let lines = ring.lines();
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines[0], "line 50");
        ring.push_text(&format!("{}\n", "é".repeat(5000)));
        let last = ring.lines().pop().unwrap();
        assert!(last.len() <= MAX_LINE_BYTES && last.chars().all(|c| c == 'é'));
        ring.push_text("\n   \n");
        assert_eq!(ring.lines().len(), MAX_LINES);
        ring.clear();
        assert!(ring.lines().is_empty());
    }

    #[test]
    fn a_tee_feeds_the_ring_behind_the_scrubber() {
        let ring = LogRing::new();
        let sink = std::io::sink;
        let make = whinchat_redact::Scrubbed(ring.tee(sink));
        let mut w = make.make_writer();
        w.write_all(b"WARN x: Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123456789ABCDEF\n")
            .unwrap();
        drop(w);
        let lines = ring.lines();
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].contains("abcdefghijkl"), "{}", lines[0]);
    }

    #[test]
    fn a_held_lock_does_not_stop_a_panic_hook() {
        let ring = LogRing::new();
        ring.push_text("a\n");
        let guard = lock(&ring.lines);
        assert!(ring.try_lines().is_empty());
        drop(guard);
        assert_eq!(ring.try_lines(), vec!["a".to_string()]);
    }
}
