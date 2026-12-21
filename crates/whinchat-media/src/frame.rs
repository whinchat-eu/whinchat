//! Framing on the pipes: a big-endian `u32` length (1 ..= [`MAX_FRAME_BYTES`]) and a `postcard`
//! value. The length is checked before anything is buffered, a value that does not use its whole
//! frame is refused, and nothing here panics for any input.

use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::proto::{Command, Event, MAX_FRAME_BYTES};

/// Why a frame cannot be read or written.
#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The bytes end inside a frame.
    Incomplete,
    /// A length of 0 or above [`MAX_FRAME_BYTES`].
    BadLength(usize),
    /// The payload is not a message, or has bytes left over.
    Malformed,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Incomplete => f.write_str("incomplete frame"),
            Self::BadLength(n) => write!(f, "bad frame length {n}"),
            Self::Malformed => f.write_str("malformed frame"),
        }
    }
}

impl std::error::Error for FrameError {}

/// `value` with its length prefix.
///
/// # Errors
/// [`FrameError::BadLength`] when it is above [`MAX_FRAME_BYTES`], [`FrameError::Malformed`] when
/// it cannot be encoded.
pub fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, FrameError> {
    let mut out = postcard::to_extend(value, vec![0u8; 4]).map_err(|_| FrameError::Malformed)?;
    let len = out.len() - 4;
    if len > MAX_FRAME_BYTES {
        return Err(FrameError::BadLength(len));
    }
    let n = u32::try_from(len).map_err(|_| FrameError::BadLength(len))?;
    out[..4].copy_from_slice(&n.to_be_bytes());
    Ok(out)
}

fn length(head: [u8; 4]) -> Result<usize, FrameError> {
    let len = u32::from_be_bytes(head) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(FrameError::BadLength(len));
    }
    Ok(len)
}

fn payload<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, FrameError> {
    let (v, rest) = postcard::take_from_bytes(bytes).map_err(|_| FrameError::Malformed)?;
    if rest.is_empty() {
        Ok(v)
    } else {
        Err(FrameError::Malformed)
    }
}

/// Decodes the first frame of `bytes` and says how many bytes it took.
///
/// # Errors
/// [`FrameError::Incomplete`] when `bytes` ends inside the frame, else the reason it is bad.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<(T, usize), FrameError> {
    let head = bytes.first_chunk::<4>().ok_or(FrameError::Incomplete)?;
    let end = 4 + length(*head)?;
    let body = bytes.get(4..end).ok_or(FrameError::Incomplete)?;
    Ok((payload(body)?, end))
}

/// FUZZ: entry point (`media_ipc`): what the process reads from the interface.
///
/// # Errors
/// See [`decode`].
pub fn decode_command(bytes: &[u8]) -> Result<(Command, usize), FrameError> {
    decode(bytes)
}

/// FUZZ: entry point (`media_ipc`): what the interface reads from a process that may be
/// compromised.
///
/// # Errors
/// See [`decode`].
pub fn decode_event(bytes: &[u8]) -> Result<(Event, usize), FrameError> {
    decode(bytes)
}

/// Collects the bytes of a pipe into frames, a piece at a time, with a bounded buffer (a frame
/// and one read). After an error the reader is dead: the stream cannot be trusted any more.
#[derive(Debug, Default)]
pub struct FrameReader {
    buf: Vec<u8>,
    dead: bool,
}

impl FrameReader {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds what the pipe gave. Call [`Self::next_frame`] until it answers `Ok(None)` before the
    /// next `feed`, so the buffer stays at most one frame plus one read.
    pub fn feed(&mut self, bytes: &[u8]) {
        if !self.dead {
            self.buf.extend_from_slice(bytes);
        }
    }

    /// The next complete value, or `None` when more bytes are needed.
    ///
    /// # Errors
    /// A bad length or payload; the reader accepts nothing after it.
    pub fn next_frame<T: DeserializeOwned>(&mut self) -> Result<Option<T>, FrameError> {
        if self.dead {
            return Err(FrameError::Malformed);
        }
        let Some(head) = self.buf.first_chunk::<4>() else {
            return Ok(None);
        };
        let len = match length(*head) {
            Ok(n) => n,
            Err(e) => {
                self.dead = true;
                self.buf = Vec::new();
                return Err(e);
            }
        };
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let result = payload(&self.buf[4..4 + len]);
        match result {
            Ok(v) => {
                self.buf.drain(..4 + len);
                Ok(Some(v))
            }
            Err(e) => {
                self.dead = true;
                self.buf = Vec::new();
                Err(e)
            }
        }
    }

    /// Bytes held that do not make a frame yet.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.buf.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{MAX_FRAME_BYTES, SessionId};

    fn cmd() -> Command {
        Command::SetMute {
            session: SessionId(7),
            muted: true,
        }
    }

    #[test]
    fn a_command_round_trips_and_says_how_much_it_took() {
        let bytes = encode(&cmd()).unwrap();
        let (back, used) = decode_command(&bytes).unwrap();
        assert_eq!((back, used), (cmd(), bytes.len()));
        // Extra bytes after the frame are the next frame's business.
        let mut two = bytes.clone();
        two.extend_from_slice(&bytes);
        assert_eq!(decode_command(&two).unwrap().1, bytes.len());
    }

    #[test]
    fn bad_lengths_and_payloads_are_errors() {
        assert_eq!(decode_command(&[]), Err(FrameError::Incomplete));
        assert_eq!(decode_command(&[0, 0, 0, 0]), Err(FrameError::BadLength(0)));
        let huge = u32::try_from(MAX_FRAME_BYTES + 1).unwrap().to_be_bytes();
        assert_eq!(
            decode_command(&huge),
            Err(FrameError::BadLength(MAX_FRAME_BYTES + 1))
        );
        assert_eq!(
            decode_command(&[0xff; 4]),
            Err(FrameError::BadLength(u32::MAX as usize))
        );
        assert_eq!(
            decode_command(&[0, 0, 0, 5, 1]),
            Err(FrameError::Incomplete)
        );
        assert_eq!(
            decode_command(&[0, 0, 0, 1, 0xee]),
            Err(FrameError::Malformed)
        );
        // Trailing bytes inside the frame.
        let mut bytes = encode(&cmd()).unwrap();
        bytes.push(0);
        let n = u32::try_from(bytes.len() - 4).unwrap();
        bytes[..4].copy_from_slice(&n.to_be_bytes());
        assert_eq!(decode_command(&bytes), Err(FrameError::Malformed));
    }

    #[test]
    fn a_reader_assembles_frames_from_single_bytes() {
        let mut stream = encode(&cmd()).unwrap();
        stream.extend(encode(&Command::Shutdown).unwrap());
        let mut r = FrameReader::new();
        let mut got = Vec::new();
        for b in stream {
            r.feed(&[b]);
            while let Some(c) = r.next_frame::<Command>().unwrap() {
                got.push(c);
            }
        }
        assert_eq!(got, [cmd(), Command::Shutdown]);
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn a_reader_refuses_a_huge_length_before_it_buffers_the_frame() {
        let mut r = FrameReader::new();
        r.feed(&u32::MAX.to_be_bytes());
        assert!(r.next_frame::<Command>().is_err());
        assert_eq!(r.pending(), 0);
        // Dead: nothing more is taken and everything errors.
        r.feed(&encode(&cmd()).unwrap());
        assert_eq!(r.pending(), 0);
        assert!(r.next_frame::<Command>().is_err());
    }

    #[test]
    fn random_bytes_never_panic() {
        // A small xorshift: no dependency, the same bytes on every run.
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for round in 0..3000 {
            let len = (next() % 64) as usize;
            let mut bytes: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            if round % 2 == 0 && len >= 4 {
                // A plausible length so the payload decoder runs.
                let n = (len - 4) as u32;
                bytes[..4].copy_from_slice(&n.to_be_bytes());
            }
            let _ = decode_command(&bytes);
            let _ = decode_event(&bytes);
        }
    }
}
