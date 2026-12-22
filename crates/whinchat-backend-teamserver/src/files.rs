// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Files: upload into a channel, download of an attachment and of its preview.
//!
//! * Upload: `POST /api/v4/files?channel_id=..&filename=..` with the bytes as the body, then a
//!   post that names the file (`file_ids`). The body is read piece by piece from a file inside
//!   the staging folder (`<config>/whinchat/teamserver/<profile>/staging`, the same rule as
//!   Talk: no link leads out of it, the size must be the one announced) or from the small
//!   inline buffer.
//! * Download: `GET /api/v4/files/{id}`; the preview: `GET /api/v4/files/{id}/preview`. Both go
//!   through [`DownloadGuard`] (size limit, announced size, content check).
//! * The privacy switch `attachments` stops all three calls. Redirects are never followed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt};
use whinchat_protocol::content::{essence, is_generic_type, mime_of_name};
use whinchat_protocol::privacy::feature;
use whinchat_protocol::transfer::effective_limit;
use whinchat_protocol::{
    AttachmentChunk, AttachmentId, AttachmentSource, AttachmentUpload, BoxStream, ConversationId,
    DataCategory, DownloadGuard, Error, ErrorKind, Expect, MAX_ATTACHMENT_BYTES, MAX_INLINE_BYTES,
    Result, sanitize_filename,
};

use crate::api::{FileInfo, valid_id};
use crate::client::{Inner, Req, Session, lock, net_error, status_error};

/// The largest file `send_attachment` takes and `fetch_attachment` hands out, in bytes
/// (the server's own default limit is the same).
pub const MAX_BYTES: u64 = MAX_ATTACHMENT_BYTES;
/// The largest preview taken.
pub const MAX_THUMBNAIL_BYTES: u64 = 8 * 1024 * 1024;
const TRANSFER_TIMEOUT: std::time::Duration = std::time::Duration::from_mins(30);
const BODY_PIECE: usize = 64 * 1024;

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

#[derive(Deserialize, Default)]
#[serde(default)]
struct Uploaded {
    file_infos: Vec<FileInfo>,
}

impl Inner {
    /// The folder `AttachmentSource::Path` must lie in, below the state folder of the backend:
    /// `<state dir>/<profile>/staging`; made owner-only when asked for. `Unsupported` for a
    /// backend that has no state folder.
    pub fn staging_dir(&self) -> Result<PathBuf> {
        let base = self.env.state_dir.as_ref().ok_or_else(|| {
            Error::new(ErrorKind::Unsupported, "This backend has no staging folder")
        })?;
        let dir = whinchat_protocol::paths::teamserver_staging_in(base, &self.profile).ok_or_else(
            || Error::new(ErrorKind::Unsupported, "This profile has no staging folder"),
        )?;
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

    pub async fn send_attachment(
        &self,
        s: &Session,
        c: &ConversationId,
        upload: &AttachmentUpload,
    ) -> Result<()> {
        self.gate()?;
        crate::ops::check(&c.0, "conversation")?;
        // Before a byte is read, and before a request is made.
        if upload.size > MAX_BYTES {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("The file is larger than the limit of {MAX_BYTES} bytes"),
            ));
        }
        let source = Source::check(upload, self.staging_dir().ok())?;
        let name = sanitize_filename(&upload.name);
        let (body, failure) = source.body()?;
        let r = Req::post("/files", feature::ATTACHMENTS, DataCategory::Files)
            .query("channel_id", &c.0)
            .query("filename", &name)
            .timeout(TRANSFER_TIMEOUT);
        let (req, server, bytes_out) = self.prepare(&r).await?;
        let sent = req
            .header("Content-Type", "application/octet-stream")
            .header("Content-Length", upload.size)
            .body(body)
            .send()
            .await;
        self.record(&server, r.feature, r.category, bytes_out + upload.size, 0);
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
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(status_error(status));
        }
        let bytes = resp.bytes().await.map_err(net_error)?;
        let up: Uploaded =
            serde_json::from_slice(&bytes).map_err(|_| crate::client::unexpected())?;
        let id = up
            .file_infos
            .first()
            .map(|f| f.id.clone())
            .filter(|i| valid_id(i))
            .ok_or_else(crate::client::unexpected)?;
        self.create_post(s, &c.0, "", None, &[id]).await.map(drop)
    }

    /// What the server says about a file (name, size, type).
    async fn file_info(&self, id: &AttachmentId) -> Result<FileInfo> {
        if !valid_id(&id.0) {
            return Err(Error::new(ErrorKind::NotFound, "No such attachment"));
        }
        self.fetch(Req::get(
            &format!("/files/{}/info", id.0),
            feature::ATTACHMENTS,
            DataCategory::Files,
        ))
        .await
    }

    pub async fn fetch_attachment(
        &self,
        id: &AttachmentId,
        max_bytes: u64,
    ) -> Result<BoxStream<'static, Result<AttachmentChunk>>> {
        self.gate()?;
        let limit = effective_limit(max_bytes, MAX_BYTES);
        let info = self.file_info(id).await?;
        // The server announced it: no request for a file that is too large.
        if u64::try_from(info.size).is_ok_and(|n| n > limit) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("The file is larger than the limit of {limit} bytes"),
            ));
        }
        let r = Req::get(
            &format!("/files/{}", id.0),
            feature::ATTACHMENTS,
            DataCategory::Files,
        )
        .timeout(TRANSFER_TIMEOUT);
        let resp = self.open(&r).await?;
        let header = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        // The server's own answer is the best claim; the file's, then the name's ending.
        let claim = [header, info.mime_type.as_str(), mime_of_name(&info.name)]
            .into_iter()
            .find(|c| !is_generic_type(c))
            .map_or_else(String::new, essence);
        let guard = DownloadGuard::new(limit, resp.content_length(), Expect::Claimed(claim))?;
        Ok(chunks(resp, guard))
    }

    pub async fn fetch_thumbnail(
        &self,
        id: &AttachmentId,
        max_bytes: u64,
    ) -> Result<BoxStream<'static, Result<AttachmentChunk>>> {
        self.gate()?;
        if !valid_id(&id.0) {
            return Err(Error::new(ErrorKind::NotFound, "No such attachment"));
        }
        let limit = effective_limit(max_bytes, MAX_THUMBNAIL_BYTES);
        let r = Req::get(
            &format!("/files/{}/thumbnail", id.0),
            feature::ATTACHMENTS,
            DataCategory::Files,
        )
        .timeout(TRANSFER_TIMEOUT);
        let resp = self.open(&r).await?;
        let guard = DownloadGuard::new(limit, resp.content_length(), Expect::Bitmap)?;
        Ok(chunks(resp, guard))
    }

    /// Sends `r` and returns the answer if it is a success, its body not read yet.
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

/// The chunks of a response's body, checked by `guard` as they go by. The stream ends after its
/// first error.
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
