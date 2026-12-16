//! The checks every download makes while its bytes go by.
//!
//! A backend reads a body from a service, in pieces of any size, and hands
//! out [`AttachmentChunk`]s. [`DownloadGuard`] sits between the two. It
//! cuts the pieces to [`CHUNK_BYTES`], numbers them, and refuses what must
//! not reach the interface:
//!
//! - more bytes than the limit (the smaller of the caller's `max_bytes` and
//!   the backend's own), however the size was announced or not announced,
//! - more or fewer bytes than the service announced, which is a lie or a
//!   cut connection,
//! - content that is not what was claimed (see [`crate::content`]), or, for
//!   a thumbnail, anything but a bitmap.
//!
//! Nothing is held back but the first [`SNIFF_BYTES`] bytes, until the
//! content check ran.

use crate::attachment::{AttachmentChunk, CHUNK_BYTES, MAX_ATTACHMENT_BYTES};
use crate::content::{ContentCheck, SNIFF_BYTES, check_content, essence, is_raster_image};
use crate::error::{Error, ErrorKind, Result};

/// What the bytes of a download are expected to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expect {
    /// Anything; only sizes are checked.
    Anything,
    /// A file that was claimed to be of this media type (a header's, a
    /// message's, a name's). An empty or generic claim checks nothing.
    Claimed(String),
    /// A thumbnail: a bitmap and nothing else.
    Bitmap,
}

/// The limit to apply: the smaller of the caller's and the backend's own,
/// never above [`MAX_ATTACHMENT_BYTES`].
#[must_use]
pub fn effective_limit(max_bytes: u64, backend_max: u64) -> u64 {
    max_bytes.min(backend_max).min(MAX_ATTACHMENT_BYTES)
}

/// Checks and cuts the body of one download. See the module text.
#[derive(Debug)]
pub struct DownloadGuard {
    limit: u64,
    declared: Option<u64>,
    expect: Expect,
    /// Bytes taken in so far.
    seen: u64,
    /// Bytes handed out so far (the next chunk's offset).
    offset: u64,
    /// Waiting for the content check: the first bytes.
    held: Vec<u8>,
    checked: bool,
    failed: bool,
}

fn too_large(limit: u64) -> Error {
    Error::new(
        ErrorKind::InvalidInput,
        format!("The file is larger than the limit of {limit} bytes"),
    )
}

impl DownloadGuard {
    /// A guard for a body of at most `limit` bytes. `declared` is the size
    /// the service announced (a `Content-Length`, a listing's size), if any.
    ///
    /// Fails with `InvalidInput` at once when the announced size is already
    /// above the limit, before a byte has moved.
    pub fn new(limit: u64, declared: Option<u64>, expect: Expect) -> Result<Self> {
        if declared.is_some_and(|d| d > limit) {
            return Err(too_large(limit));
        }
        Ok(Self {
            limit,
            declared,
            expect,
            seen: 0,
            offset: 0,
            held: Vec::new(),
            checked: false,
            failed: false,
        })
    }

    /// Bytes taken in so far.
    #[must_use]
    pub fn seen(&self) -> u64 {
        self.seen
    }

    fn fail<T>(&mut self, e: Error) -> Result<T> {
        self.failed = true;
        self.held.clear();
        Err(e)
    }

    /// Takes the next piece of the body and returns the chunks that may go
    /// out now (none while the first bytes are held for the check). After
    /// an error every call fails.
    pub fn push(&mut self, data: &[u8]) -> Result<Vec<AttachmentChunk>> {
        if self.failed {
            return Err(Error::new(ErrorKind::Service, "The download was stopped"));
        }
        self.seen = self.seen.saturating_add(data.len() as u64);
        if self.seen > self.limit {
            return self.fail(too_large(self.limit));
        }
        if self.declared.is_some_and(|d| self.seen > d) {
            return self.fail(Error::new(
                ErrorKind::Service,
                "The server sent more than it announced",
            ));
        }
        if self.checked {
            return Ok(self.cut(data));
        }
        self.held.extend_from_slice(data);
        if self.held.len() < SNIFF_BYTES {
            return Ok(Vec::new());
        }
        self.release()
    }

    /// The body is over: the chunks still held, after the checks that need
    /// the whole count.
    pub fn finish(&mut self) -> Result<Vec<AttachmentChunk>> {
        if self.failed {
            return Err(Error::new(ErrorKind::Service, "The download was stopped"));
        }
        if self.declared.is_some_and(|d| self.seen < d) {
            return self.fail(Error::new(
                ErrorKind::Network,
                "The transfer ended before the whole file arrived",
            ));
        }
        if self.checked {
            return Ok(Vec::new());
        }
        self.release()
    }

    /// Runs the content check on what is held and hands it out.
    fn release(&mut self) -> Result<Vec<AttachmentChunk>> {
        self.checked = true;
        let mismatch = match &self.expect {
            Expect::Anything => false,
            Expect::Claimed(claim) => check_content(claim, &self.held) == ContentCheck::Mismatch,
            Expect::Bitmap => !is_raster_image(&self.held),
        };
        if mismatch {
            let text = match &self.expect {
                Expect::Bitmap => "The preview is not a picture".to_string(),
                Expect::Claimed(c) => format!(
                    "The file's content does not match its type ({})",
                    essence(c)
                ),
                Expect::Anything => String::new(),
            };
            return self.fail(Error::new(ErrorKind::InvalidInput, text));
        }
        let held = std::mem::take(&mut self.held);
        Ok(self.cut(&held))
    }

    fn cut(&mut self, data: &[u8]) -> Vec<AttachmentChunk> {
        data.chunks(CHUNK_BYTES)
            .map(|c| {
                let chunk = AttachmentChunk {
                    offset: self.offset,
                    data: c.to_vec(),
                };
                self.offset += c.len() as u64;
                chunk
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";

    fn all(g: &mut DownloadGuard, pieces: &[&[u8]]) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        for p in pieces {
            for c in g.push(p)? {
                assert_eq!(c.offset, out.len() as u64);
                assert!(c.data.len() <= CHUNK_BYTES);
                out.extend(c.data);
            }
        }
        for c in g.finish()? {
            assert_eq!(c.offset, out.len() as u64);
            out.extend(c.data);
        }
        Ok(out)
    }

    #[test]
    fn pieces_come_out_numbered_and_bounded() {
        let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let mut g = DownloadGuard::new(1 << 20, Some(300_000), Expect::Anything).unwrap();
        let out = all(
            &mut g,
            &[&body[..100], &body[100..250_000], &body[250_000..]],
        )
        .unwrap();
        assert_eq!(out, body);
    }

    #[test]
    fn the_limit_is_checked_on_the_announcement_and_on_the_bytes() {
        let e = DownloadGuard::new(10, Some(11), Expect::Anything).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        // A server that announces nothing, or lies low, is stopped at the limit.
        let mut g = DownloadGuard::new(10, None, Expect::Anything).unwrap();
        let e = all(&mut g, &[b"123456", b"789012"]).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        // Once failed, always failed.
        assert!(g.push(b"x").is_err() && g.finish().is_err());
        let mut g = DownloadGuard::new(10, Some(4), Expect::Anything).unwrap();
        let e = all(&mut g, &[b"12345"]).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Service);
        // Exactly at the limit is fine.
        let mut g = DownloadGuard::new(10, Some(10), Expect::Anything).unwrap();
        assert_eq!(all(&mut g, &[b"0123456789"]).unwrap().len(), 10);
        let mut g = DownloadGuard::new(0, Some(0), Expect::Anything).unwrap();
        assert!(all(&mut g, &[]).unwrap().is_empty());
    }

    #[test]
    fn a_short_body_is_a_cut_connection() {
        let mut g = DownloadGuard::new(100, Some(10), Expect::Anything).unwrap();
        let e = all(&mut g, &[b"12345"]).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Network);
        assert!(e.is_retryable());
    }

    #[test]
    fn the_claim_is_held_against_the_first_bytes() {
        let html = b"<!DOCTYPE html><script>alert(1)</script>";
        let mut g = DownloadGuard::new(1000, None, Expect::Claimed("image/png".into())).unwrap();
        let e = all(&mut g, &[html]).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        assert!(!e.message().contains("script"));
        // A fitting claim and a generic one pass.
        let mut g = DownloadGuard::new(1000, None, Expect::Claimed("image/png".into())).unwrap();
        assert_eq!(all(&mut g, &[PNG]).unwrap(), PNG);
        let mut g = DownloadGuard::new(
            1000,
            None,
            Expect::Claimed("application/octet-stream".into()),
        )
        .unwrap();
        assert_eq!(all(&mut g, &[html]).unwrap(), html);
        // The check waits for enough bytes, whatever the piece sizes.
        let mut g = DownloadGuard::new(1000, None, Expect::Claimed("image/png".into())).unwrap();
        let pieces: Vec<&[u8]> = html.chunks(1).collect();
        assert!(all(&mut g, &pieces).is_err());
    }

    #[test]
    fn a_thumbnail_is_a_bitmap_or_nothing() {
        let mut g = DownloadGuard::new(1000, None, Expect::Bitmap).unwrap();
        assert_eq!(all(&mut g, &[PNG]).unwrap(), PNG);
        for bad in [&b"<svg/>"[..], b"<html>", b"", b"MZ\x90\0", b"%PDF-1.4"] {
            let mut g = DownloadGuard::new(1000, None, Expect::Bitmap).unwrap();
            assert_eq!(
                all(&mut g, &[bad]).unwrap_err().kind(),
                ErrorKind::InvalidInput,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn the_effective_limit_is_the_smallest() {
        assert_eq!(effective_limit(5, 10), 5);
        assert_eq!(effective_limit(50, 10), 10);
        assert_eq!(effective_limit(u64::MAX, u64::MAX), MAX_ATTACHMENT_BYTES);
        assert_eq!(effective_limit(0, 10), 0);
    }
}
