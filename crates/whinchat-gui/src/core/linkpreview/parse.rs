//! The parsing side of a link preview: the bytes of a page and of a picture go to the decoder
//! process (no network, no files, its own sandbox) and come back as a few short plain strings
//! and a small PNG. This interface process parses none of it.

use whinchat_ipc::decoder::ParsedPreview;
use whinchat_protocol::BoxFuture;

/// Why the decoder gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    /// The decoder refused the bytes (too large, malformed, a bad address).
    Refused,
    /// There is no decoder (not installed, or the sandbox cannot be put on).
    Unavailable,
    /// It stopped, or it took too long.
    Failed,
}

pub trait PreviewParser: Send + Sync {
    /// The preview of the page head `html` (may be empty) and the picture `image` (may be empty),
    /// for the page at `base` (an `https` address).
    fn parse<'a>(
        &'a self,
        html: &'a [u8],
        image: &'a [u8],
        base: &'a str,
    ) -> BoxFuture<'a, Result<ParsedPreview, ParseError>>;
}

/// The decoder process.
#[cfg(unix)]
pub struct ProcessParser(pub whinchat_ipc::decoder::Decoder);

#[cfg(unix)]
impl PreviewParser for ProcessParser {
    fn parse<'a>(
        &'a self,
        html: &'a [u8],
        image: &'a [u8],
        base: &'a str,
    ) -> BoxFuture<'a, Result<ParsedPreview, ParseError>> {
        use whinchat_ipc::decoder::DecodeError;
        Box::pin(async move {
            self.0.parse_preview(html, image, base).await.map_err(|e| {
                crate::core::crashreport::note_decoder(&e);
                match e {
                    DecodeError::Refused(_) | DecodeError::BadArgument => ParseError::Refused,
                    DecodeError::Unavailable => ParseError::Unavailable,
                    DecodeError::Timeout | DecodeError::Crashed => ParseError::Failed,
                }
            })
        })
    }
}

/// No decoder: every preview fails with "unavailable". (Never a fallback parser in this process.)
pub struct NoParser;

impl PreviewParser for NoParser {
    fn parse<'a>(
        &'a self,
        _html: &'a [u8],
        _image: &'a [u8],
        _base: &'a str,
    ) -> BoxFuture<'a, Result<ParsedPreview, ParseError>> {
        Box::pin(async { Err(ParseError::Unavailable) })
    }
}
