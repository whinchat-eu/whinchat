//! Attachments: what a message carries, how a file goes out and comes in.
//!
//! The shapes are made for a backend behind IPC. A file never travels as one
//! blob: it goes out as a path the backend can reach, or as a small inline
//! buffer, and it comes in as a stream of bounded chunks. A backend in its
//! own process then never has to hold a whole file in one message, and a
//! limit is checked before the first byte moves.

use crate::model::AttachmentId;

/// The hard ceiling for any attachment, 100 MiB. A backend's own limit
/// (`Capabilities::max_attachment_bytes`) is at or below it.
pub const MAX_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024;

/// The largest `AttachmentSource::Inline` buffer, 1 MiB. Larger files go by
/// path.
pub const MAX_INLINE_BYTES: usize = 1024 * 1024;

/// The largest `AttachmentChunk::data`, 64 KiB.
pub const CHUNK_BYTES: usize = 64 * 1024;

/// What kind of file an attachment is, for the icon and the preview.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttachmentKind {
    Image,
    Video,
    Audio,
    Document,
    #[default]
    Other,
}

/// A file attached to a message.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Attachment {
    pub id: AttachmentId,
    pub name: String,
    /// Media type, empty when unknown.
    pub mime: String,
    /// Size in bytes, when the service tells.
    pub size: Option<u64>,
    pub kind: AttachmentKind,
    /// `fetch_thumbnail` has a small preview image.
    pub thumbnail_available: bool,
}

/// Where the bytes of an upload are.
///
/// `Path` is for files of any size. It must lie inside a folder the backend
/// may read: the interface and the backend agree on it (the backend's own
/// data directory or a staging folder below it). A backend resolves the path,
/// follows no link out of that folder and answers `ErrorKind::PermissionDenied`
/// for anything else; a path from the interface is never trusted. `Inline` is
/// for small files (`MAX_INLINE_BYTES`) and for backends that cannot reach the
/// interface's files. Over IPC a transport may move `Inline` bytes in binary
/// frames; the JSON form is an array of numbers, which is why it stays small.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttachmentSource {
    Path(String),
    Inline(Vec<u8>),
}

/// The most values of a voice message's waveform that a backend passes on.
pub const MAX_WAVEFORM_VALUES: usize = 100;

/// What a voice message adds to the file: its length and a waveform to draw.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceMeta {
    /// The length of the recording in milliseconds.
    pub duration_ms: u32,
    /// The loudness of up to 100 equal parts of it, 0 ..= 255.
    pub waveform: Vec<u8>,
}

/// A file to send.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AttachmentUpload {
    /// File name as the others see it, without a folder.
    pub name: String,
    /// Media type, empty when unknown.
    pub mime: String,
    /// Size in bytes; the backend checks it against its limit before it reads
    /// anything and again while reading.
    pub size: u64,
    pub bytes_source: AttachmentSource,
    /// The file is a voice message (Opus in Ogg, `audio/ogg`): a backend that has them sends it
    /// as one (`Capabilities::voice_messages`), the others send the file as it is.
    #[serde(default)]
    pub voice: Option<VoiceMeta>,
}

/// One piece of a downloaded file.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AttachmentChunk {
    /// Position of `data` in the file.
    pub offset: u64,
    /// At most `CHUNK_BYTES`.
    pub data: Vec<u8>,
}
