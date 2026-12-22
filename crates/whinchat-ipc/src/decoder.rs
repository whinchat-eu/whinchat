//! The decoder process: a separate, tighter sandboxed program
//! (`whinchat-decoder`) that decodes what the network sends and the interface
//! must not parse itself: images, link-preview pages and attachment headers.
//!
//! The decoder has no network, no file and no way to start anything
//! (`whinchat-sandbox`, profile `decoder`). It reads framed requests on its
//! standard input and writes framed answers on its standard output; what comes
//! back is only data it produced itself: a re-encoded PNG (no metadata, no
//! animation, limited size), plain strings of limited length, and verdicts.
//!
//! [`Decoder`] is the interface's side: it starts the process when it is
//! needed, gives every request a time limit, and starts a new process after a
//! crash or a timeout.
//!
//! Frames: `u32` big-endian length (1 ..= [`MAX_REQUEST_BYTES`] for requests,
//! [`MAX_RESPONSE_BYTES`] for answers), then a `postcard` value. Every
//! decoder here is total (a `Result`, never a panic). See `docs/sandbox.md`.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;
use whinchat_protocol::AttachmentKind;
use whinchat_sandbox::SandboxReport;

use crate::supervisor::{HostSandbox, Sandbox};

/// The largest request frame (an image of up to [`MAX_IMAGE_BYTES`] plus a
/// little).
pub const MAX_REQUEST_BYTES: usize = MAX_IMAGE_BYTES + 64 * 1024;
/// The largest answer frame.
pub const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
/// The largest image (encoded) the decoder looks at.
pub const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
/// The largest image side (pixels) it decodes; more is refused before any
/// pixel is allocated.
pub const MAX_IMAGE_SIDE: u32 = 16_384;
/// The most pixels it decodes (a decoded RGBA image of this size is 256 MiB).
pub const MAX_IMAGE_PIXELS: u64 = 64_000_000;
/// The most bytes the decoded picture may take before it is made smaller (width x height x
/// bytes per pixel as the decoder reports it, so 16 bits per channel count double). Larger
/// is refused before a buffer is made. 64 million pixels of 8-bit RGBA are exactly this.
pub const MAX_DECODED_BYTES: u64 = 256 * 1024 * 1024;
/// The largest `max_dim` a caller may ask for.
pub const MAX_THUMBNAIL_SIDE: u32 = 4096;
/// The largest page for a link preview (more is cut off).
pub const MAX_HTML_BYTES: usize = 2 * 1024 * 1024;
/// The largest page for [`Request::ParsePreview`]; the interface reads at most 256 KiB of a
/// page, so more than this is not from the interface.
pub const MAX_PREVIEW_HTML_BYTES: usize = 1024 * 1024;
/// The largest picture for [`Request::ParsePreview`] (encoded).
pub const MAX_PREVIEW_IMAGE_BYTES: usize = 2 * 1024 * 1024;
/// The longest base address for [`Request::ParsePreview`].
pub const MAX_PREVIEW_URL_BYTES: usize = 2048;
/// The side of the picture of a link preview, in pixels.
pub const PREVIEW_PICTURE_SIDE: u32 = 240;
/// The attachment bytes the decoder needs: the head of the file is enough to
/// tell what it is.
pub const MAX_HEAD_BYTES: usize = 4096;
/// The largest voice message (Opus in Ogg, encoded) the decoder looks at.
pub const MAX_VOICE_BYTES: usize = 8 * 1024 * 1024;
/// The longest voice message in seconds, decoded or recorded.
pub const MAX_VOICE_SECONDS: u32 = 300;
/// The sample rate of decoded voice PCM (mono, signed 16 bit, little endian).
pub const VOICE_RATE: u32 = 24_000;
/// The sample rate of the PCM [`Request::EncodeVoice`] takes (mono, signed 16 bit, little endian).
pub const VOICE_RECORD_RATE: u32 = 48_000;
/// The most bytes of decoded voice PCM an answer carries.
pub const MAX_VOICE_PCM_BYTES: usize = (MAX_VOICE_SECONDS * VOICE_RATE) as usize * 2;
/// The most bytes of recorded PCM an encode request carries.
pub const MAX_RECORD_PCM_BYTES: usize = (MAX_VOICE_SECONDS * VOICE_RECORD_RATE) as usize * 2;
/// The most Ogg pages, and the most Opus packets, one voice message may have.
pub const MAX_OGG_PAGES: usize = 200_000;
pub const MAX_OPUS_PACKETS: usize = 130_000;
/// The largest Opus packet, and the largest Ogg packet at all, in bytes.
pub const MAX_OGG_PACKET_BYTES: usize = 65_536;
/// The number of bars of a waveform, at most.
pub const WAVEFORM_BARS: usize = 64;
/// The largest grey picture of a QR scan: one side, and the pixels (a 1920 x 1080 camera frame).
pub const MAX_QR_SIDE: u32 = 4096;
pub const MAX_QR_PIXELS: usize = 1920 * 1080;
/// The longest text a QR scan answers, in bytes (the key and the safety-number codes are far
/// shorter; a longer code is refused, not cut).
pub const MAX_QR_TEXT_BYTES: usize = 512;

// --- messages -------------------------------------------------------------

/// What the interface asks for.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Decode a PNG, JPEG, GIF (first frame) or WebP image and answer a PNG
    /// that fits in `max_dim` x `max_dim` (smaller images are not enlarged).
    DecodeImage { bytes: Vec<u8>, max_dim: u32 },
    /// Pull title, description, site name and image address out of a page.
    LinkPreview { html: Vec<u8> },
    /// Say what an attachment really is. `head` is its first bytes, `size` its
    /// full size.
    CheckAttachment {
        name: String,
        claimed_mime: String,
        head: Vec<u8>,
        size: u64,
    },
    /// (Last in the list: the numbers of the variants above are part of the pipe's format.)
    /// The link preview of a page the *interface* fetched (the decoder has no network):
    /// `html` is the head of the page (may be empty), `image` the bytes of the preview
    /// picture (may be empty), `base_url` the `https` address the page came from, against
    /// which a relative picture address is resolved. At least one of `html` and `image`
    /// is given. The answer is [`ParsedPreview`]; a picture that does not decode leaves
    /// the text intact and is reported in `image_error`.
    ParsePreview {
        html: Vec<u8>,
        image: Vec<u8>,
        base_url: String,
    },
    /// Voice messages, in the order of the list above (the numbers of the variants are the
    /// pipe's format, so new ones go last). Decode an Opus-in-Ogg file into mono PCM at
    /// [`VOICE_RATE`] with the length and waveform. The answer is [`Response::Voice`].
    DecodeVoice { bytes: Vec<u8> },
    /// Encode a recording (mono, 48 kHz, signed 16 bit little endian, at most
    /// [`MAX_VOICE_SECONDS`]) to Opus in Ogg. The answer is [`Response::VoiceEncoded`].
    EncodeVoice { pcm: Vec<u8> },
    /// QR codes (new variants go last). Read the first QR code in a grey picture
    /// (`width * height` bytes, one per pixel, row after row; at most [`MAX_QR_SIDE`] a side
    /// and [`MAX_QR_PIXELS`]). The answer is [`Response::Qr`].
    ScanQr {
        width: u32,
        height: u32,
        grey: Vec<u8>,
    },
    /// The same for a picture file (PNG, JPEG, GIF, WebP), decoded under the bounds of
    /// [`Request::DecodeImage`].
    ScanQrImage { bytes: Vec<u8> },
}

/// A request with the id the answer repeats.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RequestFrame {
    pub id: u64,
    pub request: Request,
}

/// The formats the decoder reads.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    WebP,
}

/// A decoded image, re-encoded by the decoder.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DecodedImage {
    /// The format of the input.
    pub format: ImageFormat,
    pub source_width: u32,
    pub source_height: u32,
    /// The size of `png`.
    pub width: u32,
    pub height: u32,
    /// An RGBA PNG without any ancillary data.
    pub png: Vec<u8>,
}

/// A voice message, decoded.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DecodedVoice {
    /// The length of the audio in milliseconds.
    pub duration_ms: u32,
    /// Always [`VOICE_RATE`].
    pub sample_rate: u32,
    /// Mono, signed 16 bit, little endian.
    pub pcm: Vec<u8>,
    /// The loudness of up to [`WAVEFORM_BARS`] equal parts of the clip, 0 ..= 255.
    pub peaks: Vec<u8>,
}

/// A recording, encoded.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct EncodedVoice {
    /// An Ogg file with one Opus stream (`audio/ogg`).
    pub ogg: Vec<u8>,
    pub duration_ms: u32,
    pub peaks: Vec<u8>,
}

/// What a page says about itself, as plain text.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkPreview {
    pub title: Option<String>,
    pub description: Option<String>,
    pub site_name: Option<String>,
    /// An absolute `https` address of a preview picture (nothing is fetched
    /// by the decoder).
    pub image_url: Option<String>,
}

/// The answer to [`Request::ParsePreview`].
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedPreview {
    /// The strings of the page; `image_url` is absolute (resolved against the base) and
    /// `https`, and is what the interface may fetch next.
    pub preview: LinkPreview,
    /// The picture, re-encoded as a PNG of at most [`PREVIEW_PICTURE_SIDE`] pixels a side.
    pub image: Option<DecodedImage>,
    /// Why the picture was not used, when one was given.
    pub image_error: Option<Refusal>,
}

/// The verdict on an attachment.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AttachmentCheck {
    /// The media type found in the bytes (`application/octet-stream` when
    /// nothing is recognised).
    pub sniffed_mime: String,
    pub kind: AttachmentKind,
    /// The claimed type is the sniffed one (or a harmless refinement of a
    /// text type).
    pub matches_claim: bool,
    /// The file is a program or script (by its bytes or by its extension):
    /// the interface should never open it directly.
    pub executable: bool,
    /// The name without folders, control characters or direction overrides,
    /// at most 128 bytes.
    pub safe_name: String,
    /// `size` is within `MAX_ATTACHMENT_BYTES`.
    pub size_ok: bool,
}

/// Why a request failed inside the decoder.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not an image of a supported format.
    Unsupported,
    /// Larger than the limits.
    TooLarge,
    /// The bytes do not decode.
    Malformed,
    /// A bad argument.
    BadRequest,
    /// The base address of a preview is not an `https` address the interface may fetch.
    BadUrl,
}

/// The answer to one request, or the first frame of a process (`Ready`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Response {
    /// Sent once at start (id 0): what the process's sandbox enforces.
    Ready(SandboxReport),
    Image(DecodedImage),
    Preview(LinkPreview),
    Attachment(AttachmentCheck),
    Refused(Refusal),
    /// The answer to [`Request::ParsePreview`].
    PreviewParsed(ParsedPreview),
    /// The answer to [`Request::DecodeVoice`].
    Voice(DecodedVoice),
    /// The answer to [`Request::EncodeVoice`].
    VoiceEncoded(EncodedVoice),
    /// The answer to [`Request::ScanQr`] and [`Request::ScanQrImage`]: the text of the first
    /// code found (UTF-8, at most [`MAX_QR_TEXT_BYTES`]), or `None` when no code was read.
    Qr(Option<String>),
}

/// An answer with the id of its request.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ResponseFrame {
    pub id: u64,
    pub response: Response,
}

// --- framing --------------------------------------------------------------

/// Why a frame cannot be read.
#[derive(Debug)]
pub enum FrameError {
    /// The input ends inside a frame.
    Incomplete,
    /// A length of 0 or above the limit.
    BadLength(usize),
    /// The payload is not a message of the expected type.
    Malformed(String),
    Io(io::Error),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Incomplete => f.write_str("incomplete frame"),
            Self::BadLength(n) => write!(f, "bad frame length {n}"),
            Self::Malformed(why) => write!(f, "malformed frame: {why}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// `value` with its length prefix.
///
/// # Errors
/// [`FrameError::BadLength`] when it is above `max`.
pub fn encode<T: Serialize>(value: &T, max: usize) -> Result<Vec<u8>, FrameError> {
    let mut out = postcard::to_extend(value, vec![0u8; 4])
        .map_err(|e| FrameError::Malformed(e.to_string()))?;
    let len = out.len() - 4;
    if len > max {
        return Err(FrameError::BadLength(len));
    }
    let n = u32::try_from(len).map_err(|_| FrameError::BadLength(len))?;
    out[..4].copy_from_slice(&n.to_be_bytes());
    Ok(out)
}

pub(crate) fn frame_len(head: [u8; 4], max: usize) -> Result<usize, FrameError> {
    let len = u32::from_be_bytes(head) as usize;
    if len == 0 || len > max {
        return Err(FrameError::BadLength(len));
    }
    Ok(len)
}

pub(crate) fn payload<T: DeserializeOwned>(payload: &[u8]) -> Result<T, FrameError> {
    let (v, rest) =
        postcard::take_from_bytes(payload).map_err(|e| FrameError::Malformed(e.to_string()))?;
    if !rest.is_empty() {
        return Err(FrameError::Malformed("trailing bytes".into()));
    }
    Ok(v)
}

/// Decodes the first request frame of `bytes` (length prefix and payload) and
/// says how many bytes it took.
///
/// FUZZ: entry point (`decoder_frame`). The decoder process reads its
/// requests with this; it must never panic and never allocate more than a
/// small multiple of the input, for any input.
///
/// # Errors
/// [`FrameError::Incomplete`] when `bytes` ends inside the frame, else
/// [`FrameError::BadLength`] or [`FrameError::Malformed`].
pub fn decode_request_frame(bytes: &[u8]) -> Result<(RequestFrame, usize), FrameError> {
    let head = bytes.first_chunk::<4>().ok_or(FrameError::Incomplete)?;
    let end = 4 + frame_len(*head, MAX_REQUEST_BYTES)?;
    let body = bytes.get(4..end).ok_or(FrameError::Incomplete)?;
    Ok((payload(body)?, end))
}

/// As [`decode_request_frame`] for an answer (what the interface reads from
/// a decoder process that may be compromised).
///
/// FUZZ: entry point (`decoder_frame`).
///
/// # Errors
/// As [`decode_request_frame`].
pub fn decode_response_frame(bytes: &[u8]) -> Result<(ResponseFrame, usize), FrameError> {
    let head = bytes.first_chunk::<4>().ok_or(FrameError::Incomplete)?;
    let end = 4 + frame_len(*head, MAX_RESPONSE_BYTES)?;
    let body = bytes.get(4..end).ok_or(FrameError::Incomplete)?;
    Ok((payload(body)?, end))
}

/// Reads one request frame from a blocking stream; `None` at a clean end
/// between frames. (The decoder process uses this on standard input.)
///
/// # Errors
/// See [`FrameError`].
pub fn read_request<R: Read>(r: &mut R) -> Result<Option<RequestFrame>, FrameError> {
    let mut head = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut head[got..])? {
            0 if got == 0 => return Ok(None),
            0 => return Err(FrameError::Incomplete),
            n => got += n,
        }
    }
    let len = frame_len(head, MAX_REQUEST_BYTES)?;
    // The buffer grows with what arrives, not with what the peer claims.
    let mut buf = Vec::new();
    let n = r.take(len as u64).read_to_end(&mut buf)?;
    if n < len {
        return Err(FrameError::Incomplete);
    }
    payload(&buf).map(Some)
}

/// Writes one answer frame to a blocking stream and flushes.
///
/// # Errors
/// See [`FrameError`].
pub fn write_response<W: Write>(w: &mut W, frame: &ResponseFrame) -> Result<(), FrameError> {
    w.write_all(&encode(frame, MAX_RESPONSE_BYTES)?)?;
    w.flush()?;
    Ok(())
}

// --- the interface's side -------------------------------------------------

/// Why a call to the decoder failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The decoder refused the input.
    Refused(Refusal),
    /// The decoder did not answer in time; it was killed.
    Timeout,
    /// The decoder process died (a crash, an out-of-memory kill, the filter
    /// ending it) or broke the protocol; the next call starts a new one.
    Crashed,
    /// The decoder program cannot be started (missing, or the sandbox is not
    /// available and the decoder refuses to run without it).
    Unavailable,
    /// The caller's arguments are out of range (checked before anything is
    /// sent).
    BadArgument,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Refused(Refusal::Unsupported) => "not a supported image",
            Self::Refused(Refusal::TooLarge) => "too large",
            Self::Refused(Refusal::Malformed) => "cannot be decoded",
            Self::Refused(Refusal::BadRequest) => "bad request",
            Self::Refused(Refusal::BadUrl) => "bad address",
            Self::Timeout => "the decoder took too long",
            Self::Crashed => "the decoder stopped",
            Self::Unavailable => "the decoder cannot be started",
            Self::BadArgument => "bad argument",
        })
    }
}

impl std::error::Error for DecodeError {}

/// The result type of the decoder calls.
pub type CallResult<T> = std::result::Result<T, DecodeError>;

struct Session {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    next_id: u64,
    sandbox: SandboxReport,
}

/// The interface's handle on the decoder process.
pub struct Decoder {
    exe: PathBuf,
    timeout: Duration,
    session: Mutex<Option<Session>>,
    env: Vec<(String, String)>,
}

impl Decoder {
    /// A decoder at `exe` (started on first use) with a time limit of 10 s per
    /// request.
    #[must_use]
    pub fn new(exe: impl Into<PathBuf>) -> Self {
        Self {
            exe: exe.into(),
            timeout: Duration::from_secs(10),
            session: Mutex::new(None),
            env: Vec::new(),
        }
    }

    /// `whinchat-decoder` next to the running executable.
    #[must_use]
    pub fn default_exe() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.join("whinchat-decoder"))
    }

    /// Replaces the time limit of one request.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets an environment variable of the process (the environment is
    /// otherwise empty; for tests).
    #[must_use]
    pub fn with_env(mut self, name: &str, value: &str) -> Self {
        self.env.push((name.to_string(), value.to_string()));
        self
    }

    /// Decodes `bytes` (PNG, JPEG, GIF, WebP) and answers a PNG of at most
    /// `max_dim` x `max_dim` pixels (1 ..= [`MAX_THUMBNAIL_SIDE`]).
    ///
    /// # Errors
    /// [`DecodeError`]: a refusal, a timeout, a crash.
    pub async fn decode_image(&self, bytes: &[u8], max_dim: u32) -> CallResult<DecodedImage> {
        if !(1..=MAX_THUMBNAIL_SIDE).contains(&max_dim) {
            return Err(DecodeError::BadArgument);
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(DecodeError::Refused(Refusal::TooLarge));
        }
        match self
            .call(Request::DecodeImage {
                bytes: bytes.to_vec(),
                max_dim,
            })
            .await?
        {
            Response::Image(i) if image_is_sane(&i, max_dim) => Ok(i),
            other => refusal_or_crash(other),
        }
    }

    /// The title, description, site name and picture address of a page.
    ///
    /// # Errors
    /// As [`Self::decode_image`].
    pub async fn link_preview(&self, html: &[u8]) -> CallResult<LinkPreview> {
        let html = &html[..html.len().min(MAX_HTML_BYTES)];
        match self
            .call(Request::LinkPreview {
                html: html.to_vec(),
            })
            .await?
        {
            Response::Preview(p) if preview_is_sane(&p) => Ok(p),
            other => refusal_or_crash(other),
        }
    }

    /// The link preview of a page the interface fetched: the strings of `html` (the head of
    /// the page, may be empty), the picture in `image` (may be empty) as a small PNG, and
    /// `base_url`, the `https` address the page came from. At least one of the two byte
    /// strings must be given. The decoder has no network; everything it needs comes in
    /// this call.
    ///
    /// # Errors
    /// [`DecodeError::BadArgument`] before anything is sent for nothing to parse, a page or
    /// picture over the limits or an address that is no `https` address;
    /// otherwise as [`Self::decode_image`].
    pub async fn parse_preview(
        &self,
        html: &[u8],
        image: &[u8],
        base_url: &str,
    ) -> CallResult<ParsedPreview> {
        if (html.is_empty() && image.is_empty())
            || html.len() > MAX_PREVIEW_HTML_BYTES
            || image.len() > MAX_PREVIEW_IMAGE_BYTES
            || base_url.len() > MAX_PREVIEW_URL_BYTES
            || !base_url.starts_with("https://")
        {
            return Err(DecodeError::BadArgument);
        }
        let want_picture = !image.is_empty();
        match self
            .call(Request::ParsePreview {
                html: html.to_vec(),
                image: image.to_vec(),
                base_url: base_url.to_string(),
            })
            .await?
        {
            Response::PreviewParsed(p) if parsed_preview_is_sane(&p, want_picture) => Ok(p),
            other => refusal_or_crash(other),
        }
    }

    /// What an attachment is, from its name, the type the sender claims, its
    /// first bytes and its size.
    ///
    /// # Errors
    /// As [`Self::decode_image`].
    pub async fn check_attachment(
        &self,
        name: &str,
        claimed_mime: &str,
        head: &[u8],
        size: u64,
    ) -> CallResult<AttachmentCheck> {
        let head = &head[..head.len().min(MAX_HEAD_BYTES)];
        match self
            .call(Request::CheckAttachment {
                name: name.chars().take(1024).collect(),
                claimed_mime: claimed_mime.chars().take(256).collect(),
                head: head.to_vec(),
                size,
            })
            .await?
        {
            Response::Attachment(a) if attachment_is_sane(&a) => Ok(a),
            other => refusal_or_crash(other),
        }
    }

    /// Decodes a voice message (Opus in Ogg) to mono PCM at [`VOICE_RATE`] with its length and a
    /// waveform. Nothing longer than [`MAX_VOICE_SECONDS`] is accepted.
    ///
    /// # Errors
    /// [`DecodeError::BadArgument`] for nothing or more than [`MAX_VOICE_BYTES`] bytes before
    /// anything is sent; otherwise as [`Self::decode_image`].
    pub async fn decode_voice(&self, bytes: &[u8]) -> CallResult<DecodedVoice> {
        if bytes.is_empty() || bytes.len() > MAX_VOICE_BYTES {
            return Err(DecodeError::BadArgument);
        }
        match self
            .call(Request::DecodeVoice {
                bytes: bytes.to_vec(),
            })
            .await?
        {
            Response::Voice(v) if voice_is_sane(&v) => Ok(v),
            other => refusal_or_crash(other),
        }
    }

    /// Encodes a recording (mono, [`VOICE_RECORD_RATE`], signed 16 bit little endian) to Opus in
    /// Ogg.
    ///
    /// # Errors
    /// [`DecodeError::BadArgument`] for less than a tenth of a second or more than
    /// [`MAX_VOICE_SECONDS`] of audio, before anything is sent; otherwise as
    /// [`Self::decode_image`].
    pub async fn encode_voice(&self, pcm: &[u8]) -> CallResult<EncodedVoice> {
        if !pcm.len().is_multiple_of(2)
            || pcm.len() < (VOICE_RECORD_RATE as usize / 10) * 2
            || pcm.len() > MAX_RECORD_PCM_BYTES
        {
            return Err(DecodeError::BadArgument);
        }
        match self
            .call(Request::EncodeVoice { pcm: pcm.to_vec() })
            .await?
        {
            Response::VoiceEncoded(v) if encoded_voice_is_sane(&v) => Ok(v),
            other => refusal_or_crash(other),
        }
    }

    /// The text of the first QR code in a grey picture, `None` when there is none.
    ///
    /// # Errors
    /// [`DecodeError::BadArgument`] for sides of 0, above [`MAX_QR_SIDE`] or [`MAX_QR_PIXELS`]
    /// pixels, or a length that is not `width * height`, before anything is sent; otherwise as
    /// [`Self::decode_image`].
    pub async fn scan_qr(
        &self,
        width: u32,
        height: u32,
        grey: &[u8],
    ) -> CallResult<Option<String>> {
        if !qr_size_ok(width, height, grey.len()) {
            return Err(DecodeError::BadArgument);
        }
        match self
            .call(Request::ScanQr {
                width,
                height,
                grey: grey.to_vec(),
            })
            .await?
        {
            Response::Qr(t) if t.as_ref().is_none_or(|t| qr_text_ok(t)) => Ok(t),
            other => refusal_or_crash(other),
        }
    }

    /// The text of the first QR code in a picture file.
    ///
    /// # Errors
    /// As [`Self::decode_image`].
    pub async fn scan_qr_image(&self, bytes: &[u8]) -> CallResult<Option<String>> {
        if bytes.is_empty() {
            return Err(DecodeError::BadArgument);
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(DecodeError::Refused(Refusal::TooLarge));
        }
        match self
            .call(Request::ScanQrImage {
                bytes: bytes.to_vec(),
            })
            .await?
        {
            Response::Qr(t) if t.as_ref().is_none_or(|t| qr_text_ok(t)) => Ok(t),
            other => refusal_or_crash(other),
        }
    }

    /// What the running decoder's sandbox enforces, `None` before the first
    /// request.
    pub async fn sandbox_report(&self) -> Option<SandboxReport> {
        self.session
            .lock()
            .await
            .as_ref()
            .map(|s| s.sandbox.clone())
    }

    /// The operating system's id of the running process, `None` while there is
    /// none (before the first request, after a crash).
    pub async fn process_id(&self) -> Option<u32> {
        self.session
            .lock()
            .await
            .as_ref()
            .and_then(|s| s.child.id())
    }

    /// Ends the process (the next request starts a new one).
    pub async fn shutdown(&self) {
        if let Some(mut s) = self.session.lock().await.take() {
            let _ = s.child.kill().await;
        }
    }

    async fn start(&self) -> CallResult<Session> {
        let mut cmd = std::process::Command::new(&self.exe);
        cmd.env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Read by the decoder in debug builds only (`whinchat-sandbox`).
        if let Some(v) = std::env::var_os("WHINCHAT_SANDBOX") {
            cmd.env("WHINCHAT_SANDBOX", v);
        }
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        let mut cmd = tokio::process::Command::from(cmd);
        cmd.kill_on_drop(true).process_group(0);
        HostSandbox
            .apply(&mut cmd)
            .map_err(|_| DecodeError::Unavailable)?;
        let mut child = cmd.spawn().map_err(|_| DecodeError::Unavailable)?;
        let (Some(stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(DecodeError::Unavailable);
        };
        // The first frame says that the sandbox is on; a process that cannot
        // put it on ends instead, and that is "unavailable", not a crash.
        let ready = tokio::time::timeout(self.timeout, read_response(&mut stdout)).await;
        if let Ok(Ok(ResponseFrame {
            id: 0,
            response: Response::Ready(sandbox),
        })) = ready
        {
            return Ok(Session {
                child,
                stdin,
                stdout,
                next_id: 1,
                sandbox,
            });
        }
        let _ = child.kill().await;
        Err(DecodeError::Unavailable)
    }

    async fn call(&self, request: Request) -> CallResult<Response> {
        let mut guard = self.session.lock().await;
        if guard.is_none() {
            *guard = Some(self.start().await?);
        }
        let s = guard.as_mut().expect("just started");
        let id = s.next_id;
        s.next_id += 1;
        let bytes = encode(&RequestFrame { id, request }, MAX_REQUEST_BYTES)
            .map_err(|_| DecodeError::BadArgument)?;
        let exchange = async {
            s.stdin.write_all(&bytes).await?;
            s.stdin.flush().await?;
            read_response(&mut s.stdout).await
        };
        let outcome = tokio::time::timeout(self.timeout, exchange).await;
        match outcome {
            Ok(Ok(frame)) if frame.id == id => Ok(frame.response),
            failure => {
                // A timeout, a crash, a wrong id or garbage: the process is
                // not trusted any more.
                let timed_out = failure.is_err();
                if let Some(mut dead) = guard.take() {
                    let _ = dead.child.kill().await;
                }
                Err(if timed_out {
                    DecodeError::Timeout
                } else {
                    DecodeError::Crashed
                })
            }
        }
    }
}

// The decoder process is the untrusted side: what it answers is checked
// against the limits it promises before the interface uses it. A violation
// counts as a crash (`refusal_or_crash`), so the process is not trusted again.

/// The PNG says the size the answer claims, the size fits `max_dim`, and the
/// signature and header are those of a PNG (so the interface's own PNG reader
/// never meets a decompression bomb or a different format).
fn image_is_sane(i: &DecodedImage, max_dim: u32) -> bool {
    let p = &i.png;
    let dims = |at: usize| p.get(at..at + 4)?.try_into().ok().map(u32::from_be_bytes);
    p.starts_with(b"\x89PNG\r\n\x1a\n")
        && p.get(12..16) == Some(b"IHDR")
        && dims(16) == Some(i.width)
        && dims(20) == Some(i.height)
        && (1..=max_dim).contains(&i.width)
        && (1..=max_dim).contains(&i.height)
}

/// Strings no longer than the decoder cuts them (in bytes, four per char) and
/// an `https` picture address.
fn preview_is_sane(p: &LinkPreview) -> bool {
    let within = |v: &Option<String>, chars: usize| v.as_ref().is_none_or(|s| s.len() <= chars * 4);
    within(&p.title, 200)
        && within(&p.description, 500)
        && within(&p.site_name, 100)
        && p.image_url
            .as_ref()
            .is_none_or(|u| u.len() <= 2048 && u.starts_with("https://"))
}

/// As [`preview_is_sane`], and the picture is a small PNG that matches its header; a picture
/// or an error only when one was given.
fn parsed_preview_is_sane(p: &ParsedPreview, want_picture: bool) -> bool {
    preview_is_sane(&p.preview)
        && (want_picture || (p.image.is_none() && p.image_error.is_none()))
        && (p.image.is_none() || p.image_error.is_none())
        && p.image
            .as_ref()
            .is_none_or(|i| image_is_sane(i, PREVIEW_PICTURE_SIDE))
}

/// A file name without folders or control characters, and short strings.
fn attachment_is_sane(a: &AttachmentCheck) -> bool {
    a.safe_name.len() <= 128
        && !a
            .safe_name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
        && a.sniffed_mime.len() <= 256
}

fn voice_is_sane(v: &DecodedVoice) -> bool {
    let samples = v.pcm.len() / 2;
    v.pcm.len().is_multiple_of(2)
        && v.pcm.len() <= MAX_VOICE_PCM_BYTES
        && v.sample_rate == VOICE_RATE
        && v.peaks.len() <= WAVEFORM_BARS
        && u64::from(v.duration_ms) == samples as u64 * 1000 / u64::from(VOICE_RATE)
}

fn encoded_voice_is_sane(v: &EncodedVoice) -> bool {
    v.ogg.starts_with(b"OggS")
        && v.ogg.len() <= MAX_VOICE_BYTES
        && v.peaks.len() <= WAVEFORM_BARS
        && v.duration_ms <= MAX_VOICE_SECONDS * 1000 + 1000
}

fn refusal_or_crash<T>(other: Response) -> CallResult<T> {
    match other {
        Response::Refused(r) => Err(DecodeError::Refused(r)),
        _ => Err(DecodeError::Crashed),
    }
}

/// Reads one answer from the process's output. Not cancel-safe; the caller
/// kills the process when it gives up.
async fn read_response<R: tokio::io::AsyncRead + Unpin>(r: &mut R) -> io::Result<ResponseFrame> {
    let bad = |e: FrameError| io::Error::new(io::ErrorKind::InvalidData, e.to_string());
    let mut head = [0u8; 4];
    r.read_exact(&mut head).await?;
    let len = frame_len(head, MAX_RESPONSE_BYTES).map_err(bad)?;
    let mut buf = Vec::new();
    let n = r.take(len as u64).read_to_end(&mut buf).await?;
    if n < len {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
    }
    payload(&buf).map_err(bad)
}

/// Whether the sides and the length of a grey picture are what a QR scan takes.
#[must_use]
pub fn qr_size_ok(width: u32, height: u32, len: usize) -> bool {
    (1..=MAX_QR_SIDE).contains(&width)
        && (1..=MAX_QR_SIDE).contains(&height)
        && (width as usize) * (height as usize) <= MAX_QR_PIXELS
        && len == (width as usize) * (height as usize)
}

/// Whether the text of a code may be handed on: not too long, no control characters (the
/// decoder made it UTF-8 already).
#[must_use]
pub fn qr_text_ok(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_QR_TEXT_BYTES && !text.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_and_hostile_input_is_an_error() {
        let req = RequestFrame {
            id: 7,
            request: Request::LinkPreview {
                html: b"<title>x</title>".to_vec(),
            },
        };
        let bytes = encode(&req, MAX_REQUEST_BYTES).unwrap();
        let (back, used) = decode_request_frame(&bytes).unwrap();
        assert_eq!((back, used), (req, bytes.len()));
        let resp = ResponseFrame {
            id: 7,
            response: Response::Refused(Refusal::Malformed),
        };
        let bytes = encode(&resp, MAX_RESPONSE_BYTES).unwrap();
        assert_eq!(decode_response_frame(&bytes).unwrap().0, resp);

        // Length 0, above the limit, short, trailing garbage, random bytes.
        assert!(matches!(
            decode_request_frame(&[0, 0, 0, 0]),
            Err(FrameError::BadLength(0))
        ));
        assert!(matches!(
            decode_request_frame(&[0xff, 0xff, 0xff, 0xff, 1]),
            Err(FrameError::BadLength(_))
        ));
        assert!(matches!(
            decode_request_frame(&[0, 0, 0, 9, 1, 2]),
            Err(FrameError::Incomplete)
        ));
        assert!(matches!(
            decode_request_frame(&[]),
            Err(FrameError::Incomplete)
        ));
        let mut seed = 0x1234_5678_u32;
        for len in 0..300 {
            let junk: Vec<u8> = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect();
            let _ = decode_request_frame(&junk);
            let _ = decode_response_frame(&junk);
            // A plausible length in front of the junk.
            let mut framed = (junk.len() as u32).to_be_bytes().to_vec();
            framed.extend(&junk);
            let _ = decode_request_frame(&framed);
            let _ = decode_response_frame(&framed);
        }
    }

    #[test]
    fn a_stream_reader_stops_at_a_clean_end_and_on_a_short_frame() {
        let req = RequestFrame {
            id: 1,
            request: Request::DecodeImage {
                bytes: vec![1, 2, 3],
                max_dim: 64,
            },
        };
        let mut bytes = encode(&req, MAX_REQUEST_BYTES).unwrap();
        bytes.extend(encode(&req, MAX_REQUEST_BYTES).unwrap());
        let mut r = &bytes[..];
        assert_eq!(read_request(&mut r).unwrap(), Some(req.clone()));
        assert_eq!(read_request(&mut r).unwrap(), Some(req));
        assert_eq!(read_request(&mut r).unwrap(), None);
        let mut cut = &bytes[..bytes.len() / 2 - 1];
        assert!(matches!(
            read_request(&mut cut),
            Err(FrameError::Incomplete)
        ));
    }

    #[test]
    fn arguments_are_checked_before_a_process_starts() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let d = Decoder::new("/nonexistent/whinchat-decoder");
            assert_eq!(
                d.decode_image(b"x", 0).await.unwrap_err(),
                DecodeError::BadArgument
            );
            assert_eq!(
                d.decode_image(b"x", MAX_THUMBNAIL_SIDE + 1)
                    .await
                    .unwrap_err(),
                DecodeError::BadArgument
            );
            assert_eq!(
                d.decode_image(&vec![0; MAX_IMAGE_BYTES + 1], 64)
                    .await
                    .unwrap_err(),
                DecodeError::Refused(Refusal::TooLarge)
            );
            // A missing program is "unavailable".
            assert_eq!(
                d.decode_image(b"x", 64).await.unwrap_err(),
                DecodeError::Unavailable
            );
        });
    }
}
