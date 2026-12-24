// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Attachments through the `Backend` trait: `send_attachment`,
//! `fetch_attachment`, `fetch_thumbnail` and the `Message::attachment_info`
//! of a chat message.
//!
//! The work is done by the OST-derived code of [`crate::api::files`]: a file
//! goes to the sender's `OneDrive` ("Microsoft Teams Chat Files"), is shared
//! with the chat's members and is posted as a message with a
//! `properties.files` record; a download goes through Graph's `/shares`
//! endpoint, a preview through Graph's thumbnails or Teams' media store
//! (AMS). This module is the trait-facing layer around it and adds what the
//! contract asks for:
//!
//! - **Limits before bytes.** `upload.size` is checked against
//!   [`MAX_SEND_BYTES`] before the source is opened; the real size of the
//!   file (or the inline buffer) must equal the declared size, else the call
//!   fails with `InvalidInput` before a byte is read, and again while it is
//!   read (a file that grew or shrank fails).
//! - **Streaming, bounded.** An upload reads the file a chunk of at most
//!   [`files::CHUNK`](crate::api::files) bytes at a time (a single request
//!   up to 4 MiB); a download is handed out in chunks of at most
//!   `CHUNK_BYTES` and never held whole.
//! - **Cancel on drop.** Dropping the upload future stops the transfer; an
//!   upload session that was begun is ended at Graph. Dropping a download
//!   stream closes the connection.
//! - **Nothing without a request.** A download or a preview is fetched only
//!   by the trait call. Listing a message fetches nothing.
//! - **Untrusted input.** File names are sanitised
//!   ([`whinchat_protocol::sanitize_filename`]); the declared size
//!   (`Content-Length`) is checked against the real bytes and the limit; the
//!   media type of the answer is a claim, compared with the first bytes by
//!   [`whinchat_protocol::DownloadGuard`]; a thumbnail must be a bitmap.
//! - **Hosts.** Only hosts of the `attachments` flow of the data sheet
//!   ([`crate::datasheet`]) are used; an address in a message that points
//!   anywhere else is refused with
//!   [`Refusal::NotAttachmentHost`](crate::security::Refusal). The switch
//!   `attachments` ([`feature::ATTACHMENTS`]) stops sending, fetching and
//!   previews.
//!
//! # Limits
//!
//! [`MAX_SEND_BYTES`] is 100 MiB, the ceiling of the contract (the older
//! code allowed 250 MiB for the app's own uploads). A download is limited by
//! the caller's `max_bytes` and the same ceiling; a preview by `max_bytes`
//! and 8 MiB. The service has limits of its own (Graph: 250 GB, the
//! person's quota); `413` answers `InvalidInput`, `507` (no space left)
//! `Service`.
//!
//! # What is not done
//!
//! Files in channels (`…@thread.tacv2`) go to the channel's own folder in
//! Teams; that is not in this tree, so a send into a channel is
//! `Unsupported`. The message carries no caption: the trait's call has no
//! text.

use crate::net::Capped as _;
use std::path::{Path, PathBuf};

use base64::Engine;
use tokio::io::{AsyncRead, AsyncReadExt};
use whinchat_protocol::content::{is_generic_type, kind_of, mime_of_name};
use whinchat_protocol::privacy::feature;
use whinchat_protocol::transfer::effective_limit;
use whinchat_protocol::{
    Attachment, AttachmentChunk, AttachmentId, AttachmentKind, AttachmentSource, AttachmentUpload,
    BoxStream, DownloadGuard, Error, ErrorKind, Expect, MAX_ATTACHMENT_BYTES, MAX_INLINE_BYTES,
    Result, sanitize_filename,
};

use crate::api::client::TeamsClient;
use crate::api::files::{self, FileAttachment};
use crate::corp_backend::map_error;
use crate::datasheet::flow_of;
use crate::security::{Guard, Refusal};

/// The largest file `send_attachment` takes, in bytes.
pub const MAX_SEND_BYTES: u64 = MAX_ATTACHMENT_BYTES;

/// The largest preview, in bytes.
pub const MAX_THUMBNAIL_BYTES: u64 = 8 * 1024 * 1024;

/// The marker and version of this backend's attachment ids.
const ID_PREFIX: &str = "t1:";

/// The folder `AttachmentSource::Path` must lie in (below the profile's
/// config folder): the interface copies a file here, then sends it. Made
/// owner-only when it is asked for. Runs in the instance's scope.
pub fn staging_dir() -> Result<PathBuf> {
    let dir = crate::config::Config::config_dir()
        .map_err(|e| map_error(&e))?
        .join(whinchat_protocol::paths::STAGING_DIR);
    crate::private_fs::create_private_dir(&dir).map_err(|_| {
        Error::new(
            ErrorKind::PermissionDenied,
            "The staging folder could not be made",
        )
    })?;
    Ok(dir)
}

/// The staging folder of the profile `profile` (`""` is the first account's),
/// the same folder [`staging_dir`] makes inside that instance; it need not exist.
/// `None` for a name that is not a profile's. A front end copies a file there
/// before it sends it by path.
pub fn staging_path(profile: &str) -> Option<PathBuf> {
    crate::config::profile_dir(profile)
        .ok()
        .map(|d| d.join(whinchat_protocol::paths::STAGING_DIR))
}

fn refused(r: &Refusal) -> Error {
    Error::new(r.error_kind(), r.to_string())
}

/// The host of an https address, in lower case.
fn https_host(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    (u.scheme() == "https")
        .then(|| u.host_str().map(str::to_ascii_lowercase))
        .flatten()
}

/// The switch of the person (and the organization): without it nothing
/// moves.
fn gate(guard: &Guard) -> Result<()> {
    if guard.feature_allowed(feature::ATTACHMENTS) {
        Ok(())
    } else {
        Err(refused(&Refusal::FeatureOff(
            "attachments".into(),
            feature::ATTACHMENTS.into(),
        )))
    }
}

/// Whether `url` is on a host of the `attachments` flow of the data sheet
/// and the switch is on. Anything else is refused.
fn check_host(guard: &Guard, url: &str) -> Result<()> {
    gate(guard)?;
    let host = https_host(url).ok_or_else(|| {
        Error::new(
            ErrorKind::InvalidInput,
            "The attachment has no https address",
        )
    })?;
    match flow_of(guard.sheet(), &host) {
        Some(f) if f.feature == feature::ATTACHMENTS => Ok(()),
        _ => Err(refused(&Refusal::NotAttachmentHost(host))),
    }
}

// --- Ids and listing -------------------------------------------------------

/// The longest attachment id read back.
const MAX_ID: usize = 8192;

/// What an attachment id stands for.
#[derive(Debug, PartialEq, Eq)]
struct Target {
    /// The file's address in `OneDrive` or `SharePoint`.
    source: String,
    /// The preview picture in the media store, or empty.
    preview: String,
    /// The name's ending, the weakest claim of the type.
    ext: String,
}

impl Target {
    fn id(&self) -> AttachmentId {
        let text = format!("{}\n{}\n{}", self.source, self.preview, self.ext);
        AttachmentId(format!(
            "{ID_PREFIX}{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text)
        ))
    }

    /// Reads an id the interface passed back. It names an address, so it
    /// is checked like any address from outside: its host is checked
    /// again when it is used.
    fn parse(id: &AttachmentId) -> Result<Self> {
        let bad = || Error::new(ErrorKind::NotFound, "No such attachment");
        let raw = id.0.strip_prefix(ID_PREFIX).ok_or_else(bad)?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(raw)
            .map_err(|_| bad())?;
        let text = String::from_utf8(bytes).map_err(|_| bad())?;
        let mut parts = text.split('\n');
        let (Some(source), Some(preview), Some(ext), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(bad());
        };
        if source.is_empty()
            || ext.len() > 16
            || !ext.chars().all(|c| c.is_ascii_alphanumeric())
            || id.0.len() > MAX_ID
        {
            return Err(bad());
        }
        Ok(Self {
            source: source.to_string(),
            preview: preview.to_string(),
            ext: ext.to_ascii_lowercase(),
        })
    }

    fn claim(&self) -> &'static str {
        mime_of_name(&format!("x.{}", self.ext))
    }
}

/// The attachments of a message as the trait lists them. Nothing is
/// fetched; names are sanitised, the type is the claim of the name's
/// ending, the size is not known (the records carry none).
#[must_use]
pub fn infos(files: &[FileAttachment]) -> Vec<Attachment> {
    files
        .iter()
        .filter(|f| f.file_type != "deeplink")
        .filter_map(|f| {
            let source = if f.object_url.is_empty() {
                &f.share_url
            } else {
                &f.object_url
            };
            if !source.starts_with("https://") {
                return None;
            }
            let name = sanitize_filename(&f.name);
            let mime = mime_of_name(&name).to_string();
            let kind = kind_of(&mime, &name);
            // Only what `Target::parse` takes back: an ending it refuses
            // ("code-workspace", "c++") is left out, a preview that doesn't
            // fit too; a record whose id can't be read is not listed.
            let ext = f.file_type.to_ascii_lowercase();
            let mut target = Target {
                source: source.clone(),
                preview: f.preview_url.clone(),
                ext: if ext.len() <= 16 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
                    ext
                } else {
                    String::new()
                },
            };
            if target.preview.contains('\n') || target.id().0.len() > MAX_ID {
                target.preview.clear();
            }
            if target.source.contains('\n') || target.id().0.len() > MAX_ID {
                return None;
            }
            let office = matches!(
                f.file_type.to_ascii_lowercase().as_str(),
                "pdf" | "docx" | "xlsx" | "pptx" | "doc" | "xls" | "ppt"
            );
            Some(Attachment {
                id: target.id(),
                thumbnail_available: !target.preview.is_empty()
                    || matches!(kind, AttachmentKind::Image | AttachmentKind::Video)
                    || office,
                name,
                mime,
                size: None,
                kind,
            })
        })
        .collect()
}

// --- Sending ---------------------------------------------------------------

/// Whether a conversation is a channel (its files live in the channel's
/// folder, which this tree does not do).
fn is_channel(conversation: &str) -> bool {
    conversation.ends_with("@thread.tacv2")
}

/// The source of an upload, checked against the declared size before
/// anything is read from it.
async fn open_source(
    source: &AttachmentSource,
    size: u64,
) -> Result<Box<dyn AsyncRead + Send + Unpin>> {
    let wrong = || {
        Error::new(
            ErrorKind::InvalidInput,
            "The file's size is not the size announced",
        )
    };
    match source {
        AttachmentSource::Inline(bytes) => {
            if bytes.len() > MAX_INLINE_BYTES {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "The inline data is above the inline limit; send the file by path",
                ));
            }
            if bytes.len() as u64 != size {
                return Err(wrong());
            }
            Ok(Box::new(std::io::Cursor::new(bytes.clone())))
        }
        AttachmentSource::Path(p) => {
            let file = open_staged(p)?;
            let meta = file
                .metadata()
                .map_err(|_| Error::new(ErrorKind::PermissionDenied, "The file cannot be read"))?;
            if !meta.is_file() {
                return Err(Error::new(ErrorKind::InvalidInput, "Not a file"));
            }
            if meta.len() != size {
                return Err(wrong());
            }
            Ok(Box::new(tokio::fs::File::from_std(file)))
        }
        _ => Err(Error::new(
            ErrorKind::Unsupported,
            "This kind of source is not supported",
        )),
    }
}

/// Opens `path` if, and only if, it lies inside the staging folder once
/// every link is resolved, and is not itself a link.
fn open_staged(path: &str) -> Result<std::fs::File> {
    let denied = || {
        Error::new(
            ErrorKind::PermissionDenied,
            "The file is not in the staging folder",
        )
    };
    let root = std::fs::canonicalize(staging_dir()?).map_err(|_| denied())?;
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
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // (A link put in the place of the file after the check.)
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(&resolved).map_err(|_| denied())
}

/// Sends a file into a chat: upload to the sender's `OneDrive`, share with
/// the members, post the message. Dropping the future cancels it.
pub(crate) async fn send(
    client: &TeamsClient,
    guard: &Guard,
    chat: &str,
    upload: &AttachmentUpload,
) -> Result<()> {
    gate(guard)?;
    if is_channel(chat) {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "Files in channels are not supported",
        ));
    }
    // Before any byte is read.
    if upload.size > MAX_SEND_BYTES {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("The file is larger than the limit of {MAX_SEND_BYTES} bytes"),
        ));
    }
    let name = sanitize_filename(&upload.name);
    let mut source = open_source(&upload.bytes_source, upload.size).await?;
    let item_path = format!(
        "/me/drive/root:/{}/{}:",
        files::seg(files::CHAT_FILES_FOLDER),
        files::seg(&name)
    );
    let item: serde_json::Value = if upload.size <= files::SIMPLE_UPLOAD_MAX as u64 {
        // At most 4 MiB, read once; one byte more is read to see a source
        // that is longer than announced.
        let mut bytes = Vec::with_capacity(usize::try_from(upload.size).unwrap_or(0));
        (&mut source)
            .take(upload.size + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| Error::new(ErrorKind::Service, "The file could not be read"))?;
        if bytes.len() as u64 != upload.size {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "The file's size is not the size announced",
            ));
        }
        client
            .graph_put_bytes(
                &format!("{item_path}/content?@microsoft.graph.conflictBehavior=rename"),
                bytes,
                "application/octet-stream",
            )
            .await
            .map_err(|e| map_error(&e))?
            .json_capped()
            .await
            .map_err(|_| Error::new(ErrorKind::Service, "The upload's answer was not understood"))?
    } else {
        files::upload_in_session(
            client,
            &item_path,
            &mut source,
            upload.size,
            "rename",
            &|_| {},
        )
        .await
        .map_err(|e| map_error(&e))?
    };
    let record = files::finish_chat_upload(client, chat, &name, &item)
        .await
        .map_err(|e| map_error(&e))?;
    files::send_with_files(client, chat, "", vec![record])
        .await
        .map_err(|e| map_error(&e))
}

// --- Receiving -------------------------------------------------------------

/// What a download hands out: a body to read piece by piece, or a small
/// one already read.
enum Body {
    Response(reqwest::Response),
    Bytes(Option<Vec<u8>>),
}

impl Body {
    async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Response(r) => r
                .chunk()
                .await
                .map(|c| c.map(|b| b.to_vec()))
                .map_err(|_| Error::new(ErrorKind::Network, "The transfer broke off")),
            Self::Bytes(b) => Ok(b.take()),
        }
    }
}

/// The chunks of `body`, checked by `guard` as they go by. The stream ends
/// after its first error.
fn chunks(body: Body, guard: DownloadGuard) -> BoxStream<'static, Result<AttachmentChunk>> {
    struct Pump {
        body: Body,
        guard: DownloadGuard,
        queue: std::collections::VecDeque<AttachmentChunk>,
        done: bool,
    }
    let pump = Pump {
        body,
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
            let step = match p.body.next().await {
                Ok(Some(piece)) => p.guard.push(&piece),
                Ok(None) => {
                    p.done = true;
                    p.guard.finish()
                }
                Err(e) => Err(e),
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

/// The claim of a download: the answer's type, or the name's ending when
/// that says nothing.
fn claim_of(resp: &reqwest::Response, target: &Target) -> String {
    let header = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if is_generic_type(header) {
        target.claim().to_string()
    } else {
        header.to_string()
    }
}

/// Downloads an attachment as a stream of chunks.
pub(crate) async fn fetch(
    client: &TeamsClient,
    guard: &Guard,
    id: &AttachmentId,
    max_bytes: u64,
) -> Result<BoxStream<'static, Result<AttachmentChunk>>> {
    let target = Target::parse(id)?;
    check_host(guard, &target.source)?;
    let limit = effective_limit(max_bytes, MAX_SEND_BYTES);
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(target.source.as_bytes());
    let resp = client
        .graph_get(&format!("/shares/u!{token}/driveItem/content"))
        .await
        .map_err(|e| map_error(&e))?;
    // The size the service announces, before the first byte moves.
    let declared = resp.content_length();
    let expect = Expect::Claimed(claim_of(&resp, &target));
    let guard = DownloadGuard::new(limit, declared, expect)?;
    Ok(chunks(Body::Response(resp), guard))
}

/// Downloads the preview of an attachment as a stream of chunks.
pub(crate) async fn fetch_thumbnail(
    client: &TeamsClient,
    guard: &Guard,
    id: &AttachmentId,
    max_bytes: u64,
) -> Result<BoxStream<'static, Result<AttachmentChunk>>> {
    let target = Target::parse(id)?;
    check_host(guard, &target.source)?;
    let limit = effective_limit(max_bytes, MAX_THUMBNAIL_BYTES);
    let (body, declared) = if target.preview.is_empty() {
        let resp = client
            .graph_get_opt(&files::thumbnail_path(&target.source))
            .await
            .map_err(|e| map_error(&e))?
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "The file has no preview"))?;
        let declared = resp.content_length();
        (Body::Response(resp), declared)
    } else {
        // The media store's picture, read up to the limit (a preview is
        // small; the bound is the caller's and 8 MiB).
        check_host(guard, &target.preview)?;
        if !crate::api::messages::is_ams_url(&target.preview) {
            return Err(refused(&Refusal::NotAttachmentHost(
                https_host(&target.preview).unwrap_or_default(),
            )));
        }
        let cap = usize::try_from(limit).unwrap_or(usize::MAX);
        let bytes = client
            .ams_get_capped(&target.preview, cap)
            .await
            .map_err(|e| {
                // (The capped reader fails with a text when the body is
                // above the cap.)
                let m = map_error(&e);
                if format!("{e:#}").contains("larger than") {
                    Error::new(ErrorKind::InvalidInput, m.message())
                } else {
                    m
                }
            })?;
        let len = bytes.len() as u64;
        (Body::Bytes(Some(bytes)), Some(len))
    };
    let guard = DownloadGuard::new(limit, declared, Expect::Bitmap)?;
    Ok(chunks(body, guard))
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
