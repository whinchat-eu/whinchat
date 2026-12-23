//! The frames between the interface and the translation worker, on the worker's standard input
//! and output. A frame is a `u32` big-endian length (1 ..= the limit of its direction) and a
//! JSON value. Both directions are untrusted: the worker reads text that came over the
//! network, the interface reads what a sandboxed process that runs third-party code answers.
//! Every reader here is total (a `Result`, never a panic) and allocates with what arrives, not
//! with what the length field claims.

use std::io::{self, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use whinchat_sandbox::SandboxReport;

/// The largest request frame. JSON writes a byte of text as up to 6 (`\u0001`), so the frame
/// holds the longest text of the worst kind and the fields around it.
pub const MAX_REQUEST_BYTES: usize = MAX_TEXT_BYTES * 6 + 1024;
/// The most bytes of text in one request.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
/// The largest answer frame. A translation may be 4 times as long as the text, and the only
/// control characters the interface takes in it (line breaks, tabs) are 2 bytes in JSON, as
/// `"` and `\` are.
pub const MAX_RESPONSE_BYTES: usize = MAX_TEXT_BYTES * 4 * 2 + 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Translate `text` with the installed model `model` (its id).
    Translate {
        id: u64,
        model: String,
        text: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The request is malformed (bad model name, empty text).
    BadRequest,
    TooLarge,
    /// The model folder is not there.
    NoModel,
    /// The engine failed (it ended with an error, or wrote something unusable).
    Engine,
    Timeout,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Response {
    /// First frame: the sandbox is on (this is what it enforces) and which engine is behind.
    Ready {
        sandbox: SandboxReport,
        engine: String,
    },
    Translated {
        id: u64,
        text: String,
    },
    Refused {
        id: u64,
        why: Refusal,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    /// Length 0 or above the limit.
    BadLength(usize),
    /// Ends inside a frame.
    Incomplete,
    Malformed,
    Io(io::ErrorKind),
}

impl From<io::Error> for FrameError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.kind())
    }
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadLength(n) => write!(f, "bad frame length {n}"),
            Self::Incomplete => f.write_str("incomplete frame"),
            Self::Malformed => f.write_str("malformed frame"),
            Self::Io(k) => write!(f, "i/o error ({k})"),
        }
    }
}

impl std::error::Error for FrameError {}

/// `value` with its length prefix.
///
/// # Errors
/// [`FrameError::BadLength`] when it is above `max`.
pub fn encode<T: Serialize>(value: &T, max: usize) -> Result<Vec<u8>, FrameError> {
    let body = serde_json::to_vec(value).map_err(|_| FrameError::Malformed)?;
    if body.is_empty() || body.len() > max {
        return Err(FrameError::BadLength(body.len()));
    }
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(
        &u32::try_from(body.len())
            .map_err(|_| FrameError::BadLength(body.len()))?
            .to_be_bytes(),
    );
    out.extend_from_slice(&body);
    Ok(out)
}

fn frame_len(head: [u8; 4], max: usize) -> Result<usize, FrameError> {
    let n = u32::from_be_bytes(head) as usize;
    if n == 0 || n > max {
        return Err(FrameError::BadLength(n));
    }
    Ok(n)
}

/// The first frame of `bytes` and the bytes it took.
///
/// FUZZ: entry point (`translate_frame`).
///
/// # Errors
/// [`FrameError`].
pub fn decode<T: DeserializeOwned>(bytes: &[u8], max: usize) -> Result<(T, usize), FrameError> {
    let head = bytes.first_chunk::<4>().ok_or(FrameError::Incomplete)?;
    let end = 4 + frame_len(*head, max)?;
    let body = bytes.get(4..end).ok_or(FrameError::Incomplete)?;
    Ok((
        serde_json::from_slice(body).map_err(|_| FrameError::Malformed)?,
        end,
    ))
}

/// Reads one frame from a blocking stream; `None` at a clean end between frames.
///
/// # Errors
/// [`FrameError`].
pub fn read_frame<T: DeserializeOwned, R: Read>(
    r: &mut R,
    max: usize,
) -> Result<Option<T>, FrameError> {
    let mut head = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut head[got..])? {
            0 if got == 0 => return Ok(None),
            0 => return Err(FrameError::Incomplete),
            n => got += n,
        }
    }
    let len = frame_len(head, max)?;
    let mut buf = Vec::new();
    let n = r.take(len as u64).read_to_end(&mut buf)?;
    if n < len {
        return Err(FrameError::Incomplete);
    }
    serde_json::from_slice(&buf)
        .map(Some)
        .map_err(|_| FrameError::Malformed)
}

/// Writes one frame and flushes.
///
/// # Errors
/// [`FrameError`].
pub fn write_frame<T: Serialize, W: Write>(
    w: &mut W,
    value: &T,
    max: usize,
) -> Result<(), FrameError> {
    w.write_all(&encode(value, max)?)?;
    w.flush()?;
    Ok(())
}

/// A model id is a plain name: the folder below the models folder.
pub fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_and_hostile_input_is_an_error() {
        let req = Request::Translate {
            id: 7,
            model: "en-de-1.0".into(),
            text: "Hello".into(),
        };
        let bytes = encode(&req, MAX_REQUEST_BYTES).unwrap();
        let (back, used): (Request, _) = decode(&bytes, MAX_REQUEST_BYTES).unwrap();
        assert_eq!((back, used), (req.clone(), bytes.len()));
        let mut r = &bytes[..];
        assert_eq!(
            read_frame::<Request, _>(&mut r, MAX_REQUEST_BYTES).unwrap(),
            Some(req.clone())
        );
        assert_eq!(
            read_frame::<Request, _>(&mut r, MAX_REQUEST_BYTES).unwrap(),
            None
        );
        // Every truncation, a zero length, a huge length, garbage and trailing JSON.
        for n in 0..bytes.len() {
            assert!(decode::<Request>(&bytes[..n], MAX_REQUEST_BYTES).is_err());
            assert!(
                read_frame::<Request, _>(&mut &bytes[..n], MAX_REQUEST_BYTES).is_err() || n == 0
            );
        }
        assert_eq!(
            decode::<Request>(&[0, 0, 0, 0], 100),
            Err(FrameError::BadLength(0))
        );
        assert_eq!(
            decode::<Request>(&u32::MAX.to_be_bytes(), 100),
            Err(FrameError::BadLength(u32::MAX as usize))
        );
        let mut junk = 5u32.to_be_bytes().to_vec();
        junk.extend_from_slice(b"{not}");
        assert_eq!(decode::<Request>(&junk, 100), Err(FrameError::Malformed));
        // A claimed length of 90 KiB with 3 bytes behind it does not allocate 90 KiB.
        let mut lie = (90_000u32).to_be_bytes().to_vec();
        lie.extend_from_slice(b"abc");
        assert_eq!(
            read_frame::<Request, _>(&mut &lie[..], MAX_REQUEST_BYTES),
            Err(FrameError::Incomplete)
        );
        assert!(encode(&req, 10).is_err());
    }

    #[test]
    fn the_longest_text_of_the_worst_kind_fits_a_frame() {
        // JSON writes `"` as 2 bytes and U+0001 as 6.
        for text in ["\"".repeat(MAX_TEXT_BYTES), "\u{1}".repeat(MAX_TEXT_BYTES)] {
            let req = Request::Translate {
                id: u64::MAX,
                model: "m".repeat(64),
                text,
            };
            let bytes = encode(&req, MAX_REQUEST_BYTES).unwrap();
            assert_eq!(decode::<Request>(&bytes, MAX_REQUEST_BYTES).unwrap().0, req);
            assert_eq!(
                read_frame::<Request, _>(&mut &bytes[..], MAX_REQUEST_BYTES).unwrap(),
                Some(req)
            );
        }
        // The longest translation the interface takes, of the worst kind it takes.
        for text in [
            "\"".repeat(MAX_TEXT_BYTES * 4),
            "\r".repeat(MAX_TEXT_BYTES * 4),
        ] {
            let resp = Response::Translated { id: u64::MAX, text };
            let bytes = encode(&resp, MAX_RESPONSE_BYTES).unwrap();
            assert_eq!(
                decode::<Response>(&bytes, MAX_RESPONSE_BYTES).unwrap().0,
                resp
            );
        }
    }

    #[test]
    fn model_names_are_plain() {
        assert!(plain_name("en-de-1.0"));
        for bad in [
            "",
            ".hidden",
            "../x",
            "a/b",
            "a b",
            "a\u{0}",
            &"x".repeat(65),
        ] {
            assert!(!plain_name(bad), "{bad:?}");
        }
    }
}
