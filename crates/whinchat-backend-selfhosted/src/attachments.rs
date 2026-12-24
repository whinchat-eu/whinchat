// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Attachments through the `Backend` trait for Nextcloud Talk.
//!
//! # How Talk does files
//!
//! A file is not a part of a chat message. It lives in the sender's files and
//! is shared into the room; the message only points at it.
//!
//! - **Send.** `PUT /remote.php/dav/files/{user}/{folder}/{name}` (`WebDAV`,
//!   the app password) with the folder the server names in its capabilities
//!   (`spreed.config.attachments.folder`, `/Talk` by default; made with
//!   `MKCOL` when missing), then the share, `POST
//!   /ocs/v2.php/apps/files_sharing/api/v1/shares` with `shareType=10` (a
//!   room) and `shareWith={token}`, which makes Talk post the message. This is
//!   the way the web interface does it; it works from Talk 13 on.
//!   `/chat/{token}/share` of the Talk API is for rich objects (cards,
//!   locations), not for files.
//! - **Receive.** The message carries `messageParameters.file` with the file
//!   id, the name, the size, the media type, the path in the reader's own
//!   files and whether a preview exists. The file is read with `GET
//!   /remote.php/dav/files/{user}/{path}`, the preview with `GET
//!   /index.php/core/preview?fileId={id}&x=..&y=..&forceIcon=0`.
//!
//! # Limits
//!
//! The server's upload limit is not published in the capabilities (the limit
//! of PHP does not apply to `WebDAV` `PUT`; a web server in front may have its
//! own and answers 413). The ceiling is [`MAX_BYTES`], 100 MiB, the
//! contract's, for a single `PUT`; a file above it is refused before it is
//! read. Chunked upload (`/remote.php/dav/uploads`, `MKCOL`, one `PUT` per
//! chunk, `MOVE`) is not done: it needs a session of several calls that must
//! be cleaned up, and 100 MiB in one request is what a `PUT` handles. The
//! answers 403, 404, 413 and 507 become `PermissionDenied`, `NotFound`,
//! `InvalidInput` and `Service`.
//!
//! # What the code guarantees
//!
//! - Sizes before bytes: `upload.size` above the limit, an inline buffer
//!   above 1 MiB, a source whose real size is not the declared one: all fail
//!   with `InvalidInput` before a request goes out (a file is checked with
//!   `fstat`, not read). While the file goes up it is counted: a file that
//!   grew or shrank stops the request.
//! - Streaming: a file is read 64 KiB at a time into the request, never held
//!   whole; a download is handed on in chunks of at most 64 KiB, checked by
//!   [`whinchat_protocol::DownloadGuard`] (limit, announced size, content
//!   against claimed type, bitmaps only for thumbnails).
//! - Cancel on drop: the upload future owns its request; dropping it ends
//!   the connection and the server drops the half-written file. The step
//!   between the upload and the share has no undo: a drop there leaves the
//!   file in the folder, unshared. Dropping a download stream closes it.
//! - Only the trait calls fetch anything; listing a message makes no request.
//! - Names are sanitised ([`whinchat_protocol::sanitize_filename`]) for the
//!   list and for the upload; a name taken in the folder gets ` (2)`, ...
//! - The privacy switch `attachments` stops all three calls.
//! - Redirects are never followed (the client's policy), so a server cannot
//!   send the app password to another host.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use whinchat_protocol::content::{is_generic_type, kind_of, mime_of_name};
use whinchat_protocol::filename::unique_filename;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::transfer::effective_limit;
use whinchat_protocol::{
    Attachment, AttachmentChunk, AttachmentId, AttachmentSource, AttachmentUpload, BoxStream,
    ConversationId, DataCategory, DownloadGuard, Error, ErrorKind, Expect, MAX_ATTACHMENT_BYTES,
    MAX_INLINE_BYTES, Result, sanitize_filename,
};

use crate::client::{Inner, Req, Session, lock, net_error, status_error};
use crate::ops::token;
use crate::talk::{ChatMessage, ocs_data};

/// The largest file `send_attachment` takes and `fetch_attachment` hands
/// out, in bytes.
pub const MAX_BYTES: u64 = MAX_ATTACHMENT_BYTES;

/// The largest preview, in bytes.
pub const MAX_THUMBNAIL_BYTES: u64 = 8 * 1024 * 1024;

/// The size of a preview asked for, in pixels (the longer side).
const PREVIEW_PIXELS: u32 = 384;

/// How long a transfer may take altogether.
const TRANSFER_TIMEOUT: std::time::Duration = std::time::Duration::from_mins(30);

const DAV_FILES: &str = "/remote.php/dav/files";
const CAPABILITIES: &str = "/ocs/v2.php/cloud/capabilities";
const SHARES: &str = "/ocs/v2.php/apps/files_sharing/api/v1/shares";
const PREVIEW: &str = "/index.php/core/preview";
const DEFAULT_FOLDER: &str = "/Talk";
/// How many names are tried when the one wanted is taken.
const NAME_TRIES: usize = 20;
/// The marker and version of this backend's attachment ids.
const ID_PREFIX: &str = "d1:";
/// What a request body is cut into.
const BODY_PIECE: usize = 64 * 1024;

// --- Addresses -------------------------------------------------------------

/// Percent-encodes everything but the unreserved characters of RFC 3986.
fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The segments of a path in the user's files, encoded and joined by `/`.
/// `None` for a path with a `.` or `..` segment, a control character or a
/// name longer than 255 bytes, and for an empty one. Empty segments (`//`,
/// a leading or trailing `/`) are dropped.
fn enc_path(path: &str) -> Option<String> {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty()
        || segments.len() > 32
        || segments.iter().any(|s| {
            matches!(*s, "." | "..")
                || s.len() > 255
                || s.chars().any(char::is_control)
                || s.contains('\\')
        })
    {
        return None;
    }
    Some(
        segments
            .iter()
            .map(|s| enc(s))
            .collect::<Vec<_>>()
            .join("/"),
    )
}

// --- Ids and listing -------------------------------------------------------

/// What an attachment id stands for: the file of a share in a message.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
struct Target {
    /// The file id on the server (digits).
    i: String,
    /// The path in the reader's own files (`Talk/name.png`).
    p: String,
    /// The media type the message claims, may be empty.
    #[serde(default)]
    m: String,
    /// The size the message announces.
    #[serde(default)]
    s: Option<u64>,
    /// The name as shared, for the claim of its ending.
    #[serde(default)]
    n: String,
}

impl Target {
    fn id(&self) -> AttachmentId {
        let json = serde_json::to_string(self).unwrap_or_default();
        AttachmentId(format!(
            "{ID_PREFIX}{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
        ))
    }

    /// Reads an id the interface passed back. It is checked as strictly as
    /// anything from outside: it ends up in an address.
    fn parse(id: &AttachmentId) -> Result<Self> {
        let bad = || Error::new(ErrorKind::NotFound, "No such attachment");
        let raw = id.0.strip_prefix(ID_PREFIX).ok_or_else(bad)?;
        if id.0.len() > 8192 {
            return Err(bad());
        }
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(raw)
            .map_err(|_| bad())?;
        let t: Self = serde_json::from_slice(&bytes).map_err(|_| bad())?;
        let ok = !t.i.is_empty()
            && t.i.len() <= 20
            && t.i.bytes().all(|b| b.is_ascii_digit())
            && enc_path(&t.p).is_some()
            && t.m.len() <= 127
            && !t.m.chars().any(char::is_control)
            && t.n.len() <= 255;
        if ok { Ok(t) } else { Err(bad()) }
    }
}

/// The `{key}` placeholders of a message text, in order, with their
/// parameters (the objects of `messageParameters`).
fn placeholders(m: &ChatMessage) -> Vec<&Value> {
    let mut out = Vec::new();
    let mut rest = m.message.as_str();
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(after.len());
        if after[end..].starts_with('}')
            && end > 0
            && let Some(p) = m.parameters.get(&after[..end]).filter(|p| p.is_object())
        {
            out.push(p);
            rest = &after[end + 1..];
        } else {
            rest = after;
        }
    }
    out
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// A number the server may write as a JSON number or a string.
fn number(v: &Value, key: &str) -> Option<u64> {
    let n = v.get(key)?;
    n.as_u64().or_else(|| n.as_str()?.parse().ok())
}

/// The files of a message as the trait lists them. Nothing is fetched.
/// The name is sanitised; the type is the message's claim (what the server
/// knows of the file), the size the message's announcement.
#[must_use]
pub fn infos(m: &ChatMessage) -> Vec<Attachment> {
    if m.message_type == "comment_deleted" {
        return Vec::new();
    }
    placeholders(m)
        .into_iter()
        .filter(|p| text(p, "type") == "file")
        .filter_map(|p| {
            let file_id = match p.get("id")? {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return None,
            };
            let name = sanitize_filename(text(p, "name"));
            let mime = text(p, "mimetype").to_string();
            let mime = if mime.len() > 127 || mime.chars().any(char::is_control) {
                String::new()
            } else {
                mime
            };
            let target = Target {
                i: file_id,
                p: text(p, "path").to_string(),
                m: mime.clone(),
                s: number(p, "size"),
                n: name.clone(),
            };
            // (An id that would not read back is not offered.)
            let id = target.id();
            Target::parse(&id).ok()?;
            Some(Attachment {
                kind: kind_of(&mime, &name),
                thumbnail_available: text(p, "preview-available") == "yes",
                size: target.s,
                id,
                name,
                mime,
            })
        })
        .take(crate::talk::MAX_PER_MESSAGE)
        .collect()
}

// --- Sources ---------------------------------------------------------------

/// Where an upload's bytes are, checked against the declared size.
enum Source {
    Inline(Vec<u8>),
    /// A file inside the staging folder, resolved.
    File(PathBuf, u64),
}

/// Opens `path` if it lies inside `root` once every link is resolved and is
/// no link itself; a file only.
fn open_inside(root: &Path, path: &str) -> Result<(std::fs::File, PathBuf)> {
    let denied = || {
        Error::new(
            ErrorKind::PermissionDenied,
            "The file is not in the staging folder",
        )
    };
    let root = std::fs::canonicalize(root).map_err(|_| denied())?;
    let given = Path::new(path);
    let full = if given.is_absolute() {
        given.to_path_buf()
    } else {
        root.join(given)
    };
    let resolved = std::fs::canonicalize(&full).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::new(ErrorKind::NotFound, "No such file")
        } else {
            denied()
        }
    })?;
    if !resolved.starts_with(&root) {
        return Err(denied());
    }
    open_file(&resolved).map(|f| (f, resolved))
}

fn open_file(path: &Path) -> Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // (A link put in the place of the file after the check.)
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(path).map_err(|_| {
        Error::new(
            ErrorKind::PermissionDenied,
            "The file is not in the staging folder",
        )
    })
}

fn wrong_size() -> Error {
    Error::new(
        ErrorKind::InvalidInput,
        "The file's size is not the size announced",
    )
}

impl Source {
    /// Checks the source against `upload.size` without reading it.
    fn check(upload: &AttachmentUpload, staging: Option<PathBuf>) -> Result<Self> {
        match &upload.bytes_source {
            AttachmentSource::Inline(bytes) => {
                if bytes.len() > MAX_INLINE_BYTES {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        "The inline data is above the inline limit; send the file by path",
                    ));
                }
                if bytes.len() as u64 != upload.size {
                    return Err(wrong_size());
                }
                Ok(Self::Inline(bytes.clone()))
            }
            AttachmentSource::Path(p) => {
                let root = staging.ok_or_else(|| {
                    Error::new(ErrorKind::PermissionDenied, "There is no staging folder")
                })?;
                let (file, path) = open_inside(&root, p)?;
                let meta = file.metadata().map_err(|_| {
                    Error::new(ErrorKind::PermissionDenied, "The file cannot be read")
                })?;
                if !meta.is_file() {
                    return Err(Error::new(ErrorKind::InvalidInput, "Not a file"));
                }
                if meta.len() != upload.size {
                    return Err(wrong_size());
                }
                Ok(Self::File(path, meta.len()))
            }
            _ => Err(Error::new(
                ErrorKind::Unsupported,
                "This kind of source is not supported",
            )),
        }
    }

    /// A request body that reads the source a piece at a time, and a slot
    /// where a size that turns out wrong is left (the request then fails
    /// with a transport error that this explains).
    fn body(&self) -> Result<(reqwest::Body, Arc<Mutex<Option<Error>>>)> {
        let failure = Arc::new(Mutex::new(None));
        let (reader, size): (Box<dyn AsyncRead + Send + Unpin>, u64) = match self {
            Self::Inline(b) => (Box::new(std::io::Cursor::new(b.clone())), b.len() as u64),
            Self::File(path, size) => {
                let file = open_file(path)?;
                (Box::new(tokio::fs::File::from_std(file)), *size)
            }
        };
        struct Feed {
            reader: Box<dyn AsyncRead + Send + Unpin>,
            size: u64,
            sent: u64,
            done: bool,
        }
        impl Feed {
            /// The next piece; `None` at the end. Before the last piece goes
            /// out the source is asked for one byte more: a file that grew
            /// must fail the request, not go up cut (the request ends by
            /// itself once the announced length is there, so a check after
            /// the last piece would never run).
            async fn next(&mut self) -> Result<Option<Vec<u8>>> {
                if self.sent == self.size {
                    return Ok(None);
                }
                let want = usize::try_from((self.size - self.sent).min(BODY_PIECE as u64))
                    .unwrap_or(BODY_PIECE);
                let mut buf = vec![0u8; want];
                let n = match self.reader.read(&mut buf).await {
                    Ok(n) if n > 0 => n,
                    _ => return Err(wrong_size()),
                };
                buf.truncate(n);
                self.sent += n as u64;
                if self.sent == self.size {
                    let mut extra = [0u8; 1];
                    if !matches!(self.reader.read(&mut extra).await, Ok(0)) {
                        return Err(wrong_size());
                    }
                }
                Ok(Some(buf))
            }
        }
        let slot = failure.clone();
        let stream = futures::stream::unfold(
            Feed {
                reader,
                size,
                sent: 0,
                done: false,
            },
            move |mut f| {
                let slot = slot.clone();
                async move {
                    if f.done {
                        return None;
                    }
                    match f.next().await {
                        Ok(Some(piece)) => Some((Ok(piece), f)),
                        Ok(None) => None,
                        Err(e) => {
                            f.done = true;
                            let io = std::io::Error::other(e.message().to_string());
                            *lock(&slot) = Some(e);
                            Some((Err(io), f))
                        }
                    }
                }
            },
        );
        Ok((reqwest::Body::wrap_stream(stream), failure))
    }
}

// --- The calls -------------------------------------------------------------

impl Inner {
    /// The folder `AttachmentSource::Path` must lie in, below the state
    /// folder of the backend: `<state dir>/<profile>/staging`; made
    /// owner-only when asked for. `Unsupported` for a backend that has no
    /// state folder (one that keeps nothing on disk).
    pub fn staging_dir(&self) -> Result<PathBuf> {
        let base = self.env.state_dir.as_ref().ok_or_else(|| {
            Error::new(ErrorKind::Unsupported, "This backend has no staging folder")
        })?;
        let dir =
            whinchat_protocol::paths::talk_staging_in(base, &self.profile).ok_or_else(|| {
                Error::new(ErrorKind::Unsupported, "This profile has no staging folder")
            })?;
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&dir).map_err(|_| {
            Error::new(
                ErrorKind::PermissionDenied,
                "The staging folder could not be made",
            )
        })?;
        Ok(dir)
    }

    /// Fails unless the person allows attachments.
    fn gate(&self) -> Result<()> {
        if self.privacy().feature_enabled(feature::ATTACHMENTS) {
            Ok(())
        } else {
            Err(Error::new(
                ErrorKind::PermissionDenied,
                "Attachments are switched off",
            ))
        }
    }

    /// The folder Talk wants uploads in, from the server's capabilities, and
    /// whether Talk allows file shares at all.
    async fn talk_folder(&self) -> Result<String> {
        let r = self
            .send(Req::get(
                CAPABILITIES,
                feature::ATTACHMENTS,
                DataCategory::Files,
            ))
            .await?
            .ok()?;
        let data: Value = ocs_data(&r.body)?;
        let cfg = data.pointer("/capabilities/spreed/config/attachments");
        if cfg.and_then(|c| c.get("allowed")).and_then(Value::as_bool) == Some(false) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "The server does not allow files in Talk",
            ));
        }
        let folder = cfg
            .and_then(|c| c.get("folder"))
            .and_then(Value::as_str)
            .filter(|f| enc_path(f).is_some())
            .unwrap_or(DEFAULT_FOLDER);
        Ok(folder.trim_matches('/').to_string())
    }

    /// Makes the folder (each level of it); one that is there is fine.
    async fn make_folder(&self, s: &Session, folder: &str) -> Result<()> {
        let mut so_far = String::new();
        for seg in folder.split('/').filter(|s| !s.is_empty()) {
            if !so_far.is_empty() {
                so_far.push('/');
            }
            so_far.push_str(&enc(seg));
            let path = format!("{DAV_FILES}/{}/{so_far}", enc(&s.user));
            let mkcol = Method::from_bytes(b"MKCOL")
                .map_err(|_| Error::new(ErrorKind::Service, "The request could not be made"))?;
            let r = self
                .send(Req::new(
                    mkcol,
                    &path,
                    feature::ATTACHMENTS,
                    DataCategory::Files,
                ))
                .await?;
            // 201 made, 405 there already.
            if !matches!(r.status, 200..=299 | 405) {
                return Err(status_error(r.status));
            }
        }
        Ok(())
    }

    /// Whether `name` exists in the folder.
    async fn exists(&self, s: &Session, folder: &str, name: &str) -> Result<bool> {
        let path = remote_path(s, folder, name)?;
        let r = self
            .send(Req::new(
                Method::HEAD,
                &path,
                feature::ATTACHMENTS,
                DataCategory::Files,
            ))
            .await?;
        match r.status {
            200..=299 => Ok(true),
            404 => Ok(false),
            other => Err(status_error(other)),
        }
    }

    /// One `PUT` of the source as `name`, refused when the name is taken
    /// (`If-None-Match: *`). `Ok(false)`: it was taken.
    async fn put(
        &self,
        s: &Session,
        folder: &str,
        name: &str,
        source: &Source,
        size: u64,
    ) -> Result<bool> {
        let path = remote_path(s, folder, name)?;
        let (body, failure) = source.body()?;
        let r = Req::new(
            Method::PUT,
            &path,
            feature::ATTACHMENTS,
            DataCategory::Files,
        )
        .timeout(TRANSFER_TIMEOUT);
        let (req, server, bytes_out) = self.prepare(&r).await?;
        let sent = req
            .header("If-None-Match", "*")
            .header("Content-Length", size.to_string())
            .header("Content-Type", "application/octet-stream")
            .body(body)
            .send()
            .await;
        // (The traffic: what went out; the answer's body is not read.)
        self.record(
            &server,
            feature::ATTACHMENTS,
            DataCategory::Files,
            bytes_out + size,
            0,
        );
        let resp = match sent {
            Ok(r) => r,
            Err(e) => {
                // A source that was not the size announced explains the failure.
                if let Some(own) = lock(&failure).take() {
                    return Err(own);
                }
                return Err(net_error(e));
            }
        };
        match resp.status().as_u16() {
            200..=299 => Ok(true),
            412 => Ok(false),
            other => Err(status_error(other)),
        }
    }

    pub async fn send_attachment(
        &self,
        s: &Session,
        c: &ConversationId,
        upload: &AttachmentUpload,
    ) -> Result<()> {
        self.gate()?;
        let room = token(c)?;
        // Before a byte is read, and before a request is made.
        if upload.size > MAX_BYTES {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("The file is larger than the limit of {MAX_BYTES} bytes"),
            ));
        }
        let source = Source::check(upload, self.staging_dir().ok())?;
        let wanted = sanitize_filename(&upload.name);

        let folder = self.talk_folder().await?;
        self.make_folder(s, &folder).await?;
        // A name that is free; a race for it is met by the refusal of the PUT.
        let mut tried: Vec<String> = Vec::new();
        let mut stored = None;
        for _ in 0..NAME_TRIES {
            let name = unique_filename(&wanted, |n| tried.iter().any(|t| t.to_lowercase() == n));
            if self.exists(s, &folder, &name).await?
                || !self.put(s, &folder, &name, &source, upload.size).await?
            {
                tried.push(name);
                continue;
            }
            stored = Some(name);
            break;
        }
        let name = stored.ok_or_else(|| {
            Error::new(
                ErrorKind::Conflict,
                "No free name for the file in the folder",
            )
        })?;

        let reference = reference_id(&name, upload.size);
        let remote = format!("/{folder}/{name}");
        self.send(
            Req::post(SHARES, feature::ATTACHMENTS, DataCategory::Files)
                .form("path", remote)
                .form("shareType", 10)
                .form("shareWith", room)
                .form("referenceId", reference),
        )
        .await?
        .ok()?;
        Ok(())
    }

    pub async fn fetch_attachment(
        &self,
        s: &Session,
        id: &AttachmentId,
        max_bytes: u64,
    ) -> Result<BoxStream<'static, Result<AttachmentChunk>>> {
        self.gate()?;
        let t = Target::parse(id)?;
        let limit = effective_limit(max_bytes, MAX_BYTES);
        // The message announced it: no request for a file that is too large.
        if t.s.is_some_and(|n| n > limit) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("The file is larger than the limit of {limit} bytes"),
            ));
        }
        let path =
            enc_path(&t.p).ok_or_else(|| Error::new(ErrorKind::NotFound, "No such attachment"))?;
        let r = Req::get(
            &format!("{DAV_FILES}/{}/{path}", enc(&s.user)),
            feature::ATTACHMENTS,
            DataCategory::Files,
        )
        .timeout(TRANSFER_TIMEOUT);
        let resp = self.open(&r).await?;
        let claim = {
            let header = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            // The server's own answer is the best claim; the message's, then
            // the name's ending, when it says nothing.
            [header, t.m.as_str(), mime_of_name(&t.n)]
                .into_iter()
                .find(|c| !is_generic_type(c))
                .unwrap_or_default()
                .to_string()
        };
        let guard = DownloadGuard::new(limit, resp.content_length(), Expect::Claimed(claim))?;
        Ok(chunks(resp, guard))
    }

    pub async fn fetch_thumbnail(
        &self,
        id: &AttachmentId,
        max_bytes: u64,
    ) -> Result<BoxStream<'static, Result<AttachmentChunk>>> {
        self.gate()?;
        let t = Target::parse(id)?;
        let limit = effective_limit(max_bytes, MAX_THUMBNAIL_BYTES);
        let r = Req::get(PREVIEW, feature::ATTACHMENTS, DataCategory::Files)
            .query("fileId", &t.i)
            .query("x", PREVIEW_PIXELS)
            .query("y", PREVIEW_PIXELS)
            .query("a", 1)
            .query("forceIcon", 0)
            .timeout(TRANSFER_TIMEOUT);
        let resp = self.open(&r).await?;
        let guard = DownloadGuard::new(limit, resp.content_length(), Expect::Bitmap)?;
        Ok(chunks(resp, guard))
    }

    /// Sends `r` and returns the answer if it is a success, its body not
    /// read yet.
    async fn open(&self, r: &Req) -> Result<reqwest::Response> {
        let (req, server, bytes_out) = self.prepare(r).await?;
        let resp = req.send().await.map_err(net_error)?;
        self.record(
            &server,
            r.feature,
            r.category,
            bytes_out,
            resp.content_length().unwrap_or(0),
        );
        if resp.status().is_success() {
            Ok(resp)
        } else {
            Err(status_error(resp.status().as_u16()))
        }
    }
}

/// `/remote.php/dav/files/{user}/{folder}/{name}`.
fn remote_path(s: &Session, folder: &str, name: &str) -> Result<String> {
    let dir = enc_path(folder)
        .ok_or_else(|| Error::new(ErrorKind::Service, "The server named an unusable folder"))?;
    Ok(format!("{DAV_FILES}/{}/{dir}/{}", enc(&s.user), enc(name)))
}

/// An id for the share that tells Talk which message is which (hex).
fn reference_id(name: &str, size: u64) -> String {
    use std::hash::{BuildHasher, Hash, Hasher};
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    name.hash(&mut h);
    size.hash(&mut h);
    COUNT
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .hash(&mut h);
    std::time::SystemTime::now().hash(&mut h);
    format!("{:016x}{:016x}", h.finish(), size)
}

/// The chunks of a response's body, checked by `guard` as they go by. The
/// stream ends after its first error.
fn chunks(
    resp: reqwest::Response,
    guard: DownloadGuard,
) -> BoxStream<'static, Result<AttachmentChunk>> {
    struct Pump {
        resp: reqwest::Response,
        guard: DownloadGuard,
        queue: std::collections::VecDeque<AttachmentChunk>,
        done: bool,
    }
    let pump = Pump {
        resp,
        guard,
        queue: std::collections::VecDeque::new(),
        done: false,
    };
    Box::pin(futures::stream::unfold(pump, |mut p| async move {
        loop {
            if let Some(c) = p.queue.pop_front() {
                return Some((Ok(c), p));
            }
            if p.done {
                return None;
            }
            let step = match p.resp.chunk().await {
                Ok(Some(piece)) => p.guard.push(&piece),
                Ok(None) => {
                    p.done = true;
                    p.guard.finish()
                }
                Err(_) => Err(Error::new(ErrorKind::Network, "The transfer broke off")),
            };
            match step {
                Ok(c) => p.queue.extend(c),
                Err(e) => {
                    p.done = true;
                    return Some((Err(e), p));
                }
            }
        }
    }))
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
