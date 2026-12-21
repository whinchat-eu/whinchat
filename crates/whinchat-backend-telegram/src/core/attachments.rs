// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Files for Telegram (EXPERIMENTAL; only run against the fake of TDLib).
//!
//! # How TDLib does files
//!
//! - **Send.** `sendMessage` with `inputMessageDocument` and an
//!   `inputFileLocal` path. TDLib reads the path itself while it uploads, so
//!   the file must stay until Telegram confirmed the message. The file name
//!   others see is the last part of the path, so the file is first copied to
//!   `<staging>/.send-<unique>/<safe name>` (a folder of its own, owner-only)
//!   and the copy is removed once the send is confirmed or failed. A send that
//!   stays pending (offline) leaves its copy, because TDLib still needs it.
//! - **Receive.** A message of media carries `file` objects (an id, a size,
//!   no content). Listing a message reads nothing of them. The attachment id
//!   is the message's (`m<id>`); a fetch reads the message again, finds the
//!   file in it and asks TDLib for it with `downloadFile` (synchronous, on the
//!   person's click only). TDLib puts it below its files folder; the backend
//!   opens it there and hands it out in chunks, then asks TDLib to delete its
//!   copy (TDLib's file folder is not encrypted).
//!
//! # What the code guarantees
//!
//! - The size is checked before any byte is read or requested: `upload.size`
//!   against `MAX_BYTES` and against the real size (`fstat`, not a read); a
//!   fetch against the size the message announced, before `downloadFile`.
//! - A path is resolved, must lie inside the staging folder, is opened without
//!   following a link and must be a regular file. Anything else is
//!   `PermissionDenied`. A downloaded file must lie inside TDLib's files folder
//!   of the profile.
//! - Names are sanitised (`sanitize_filename`) for the list and for the upload.
//! - Nothing is downloaded by itself: only `fetch_attachment` and
//!   `fetch_thumbnail` ask TDLib for a file, and at start TDLib's own
//!   auto-download is switched off.
//! - No file name, path or content goes into an error text.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;
use whinchat_protocol::content::{is_generic_type, mime_of_name};
use whinchat_protocol::privacy::feature;
use whinchat_protocol::transfer::effective_limit;
use whinchat_protocol::{
    AccountId, AttachmentChunk, AttachmentId, AttachmentSource, AttachmentUpload, BoxStream,
    CHUNK_BYTES, ConversationId, DownloadGuard, Error, ErrorKind, Expect, MAX_ATTACHMENT_BYTES,
    MAX_INLINE_BYTES, Result, sanitize_filename,
};

use super::{Core, chat_id, word};
use crate::decode::{self, attachment_message, num};

/// The largest file `send_attachment` takes and `fetch_attachment` hands out.
pub const MAX_BYTES: u64 = MAX_ATTACHMENT_BYTES;

/// The largest preview, in bytes.
const MAX_THUMBNAIL_BYTES: u64 = 8 * 1024 * 1024;

/// How urgent a download is to TDLib (1 to 32): a person waits for it.
const PRIORITY: u8 = 32;

/// `<root>/telegram/<profile>/staging`: the folder `AttachmentSource::Path` must lie
/// in. `None` for a name that is not a profile's.
pub fn staging_path(root: &Path, profile: &str) -> Option<PathBuf> {
    whinchat_protocol::paths::telegram_staging_in(root, profile)
}

fn invalid(text: &str) -> Error {
    word(ErrorKind::InvalidInput, text)
}

fn denied() -> Error {
    word(
        ErrorKind::PermissionDenied,
        "The file is not in the folder this backend may read",
    )
}

fn wrong_size() -> Error {
    invalid("The file's size is not the size announced")
}

fn too_large() -> Error {
    invalid("The file is larger than this backend sends")
}

fn private_dir(dir: &Path, recursive: bool) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(recursive);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// Opens an existing file without following a link at the end.
fn open_file(path: &Path) -> std::io::Result<File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut opts, libc::O_NOFOLLOW);
    opts.open(path)
}

/// Opens `path` if it lies inside `root` once every link is resolved; a
/// relative path is taken from `root`. Returns the file and its size, a
/// regular file only.
fn open_inside(root: &Path, path: &str) -> Result<(File, u64)> {
    let root = std::fs::canonicalize(root).map_err(|_| denied())?;
    let given = Path::new(path);
    let full = if given.is_absolute() {
        given.to_path_buf()
    } else {
        root.join(given)
    };
    let resolved = std::fs::canonicalize(&full).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            word(ErrorKind::NotFound, "No such file")
        } else {
            denied()
        }
    })?;
    if !resolved.starts_with(&root) {
        return Err(denied());
    }
    let file = open_file(&resolved).map_err(|_| denied())?;
    let meta = file.metadata().map_err(|_| denied())?;
    if !meta.is_file() {
        return Err(invalid("Not a file"));
    }
    Ok((file, meta.len()))
}

/// Where an upload's bytes are, checked against the declared size.
enum Source {
    Inline(Vec<u8>),
    File(File),
}

impl Source {
    /// Checks the source against `upload.size` without reading it.
    fn check(upload: &AttachmentUpload, staging: impl FnOnce() -> Result<PathBuf>) -> Result<Self> {
        match &upload.bytes_source {
            AttachmentSource::Inline(bytes) => {
                if bytes.len() > MAX_INLINE_BYTES {
                    return Err(invalid(
                        "The inline data is above the inline limit; send the file by path",
                    ));
                }
                if bytes.len() as u64 != upload.size {
                    return Err(wrong_size());
                }
                Ok(Self::Inline(bytes.clone()))
            }
            AttachmentSource::Path(p) => {
                let (file, len) = open_inside(&staging()?, p)?;
                if len > MAX_BYTES {
                    return Err(too_large());
                }
                if len != upload.size {
                    return Err(wrong_size());
                }
                Ok(Self::File(file))
            }
            _ => Err(word(
                ErrorKind::Unsupported,
                "This kind of source is not supported",
            )),
        }
    }
}

/// A private copy of a file to send, in a folder of its own; removed with
/// [`Outbox::remove`].
struct Outbox {
    dir: PathBuf,
    file: PathBuf,
}

impl Outbox {
    /// Copies `source` (`size` bytes, counted while copying) to
    /// `<staging>/.send-<unique>/<name>`.
    fn make(staging: &Path, name: &str, source: Source, size: u64) -> Result<Self> {
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = staging.join(format!(
            ".send-{}-{}-{nanos}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let failed = || word(ErrorKind::Service, "The file could not be prepared");
        private_dir(&dir, false).map_err(|_| failed())?;
        let out = Self {
            file: dir.join(name),
            dir,
        };
        let done = (|| {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
            let mut f = opts.open(&out.file).map_err(|_| failed())?;
            match source {
                Source::Inline(b) => f.write_all(&b).map_err(|_| failed()),
                Source::File(src) => {
                    // One byte more than announced shows a file that grew.
                    let n = std::io::copy(&mut src.take(size.saturating_add(1)), &mut f)
                        .map_err(|_| failed())?;
                    if n == size { Ok(()) } else { Err(wrong_size()) }
                }
            }
        })();
        match done {
            Ok(()) => Ok(out),
            Err(e) => {
                out.remove();
                Err(e)
            }
        }
    }

    fn remove(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Asks TDLib to let go of a download when the caller is done with it, or
/// gives up: cancels one still running, deletes the copy in TDLib's folder.
struct Cleanup {
    core: Arc<Core>,
    file_id: i64,
    cancel: bool,
    delete: bool,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (core, file_id, cancel, delete) =
            (self.core.clone(), self.file_id, self.cancel, self.delete);
        rt.spawn(async move {
            if cancel {
                let _ = core
                    .call(json!({"@type": "cancelDownloadFile", "file_id": file_id,
                        "only_if_pending": false}))
                    .await;
            }
            if delete {
                let _ = core
                    .call(json!({"@type": "deleteFile", "file_id": file_id}))
                    .await;
            }
        });
    }
}

/// What the stream of a download carries along.
struct Reading {
    file: Option<File>,
    guard: DownloadGuard,
    ready: VecDeque<AttachmentChunk>,
    done: bool,
    _cleanup: Cleanup,
}

impl Reading {
    /// The next chunk, an error, or `None` at the end.
    async fn next(&mut self) -> Option<Result<AttachmentChunk>> {
        loop {
            if let Some(c) = self.ready.pop_front() {
                return Some(Ok(c));
            }
            if self.done {
                return None;
            }
            let mut file = self.file.take()?;
            let read = tokio::task::spawn_blocking(move || {
                let mut buf = vec![0u8; CHUNK_BYTES];
                let n = file.read(&mut buf);
                (file, n.map(|n| buf.drain(..n).collect::<Vec<u8>>()))
            })
            .await;
            let step = match read {
                Ok((file, Ok(data))) if data.is_empty() => {
                    drop(file);
                    self.guard.finish()
                }
                Ok((file, Ok(data))) => {
                    self.file = Some(file);
                    self.guard.push(&data)
                }
                _ => Err(word(ErrorKind::Service, "The file could not be read")),
            };
            match step {
                Ok(chunks) => {
                    self.done = self.file.is_none();
                    self.ready.extend(chunks);
                }
                Err(e) => {
                    self.done = true;
                    return Some(Err(e));
                }
            }
        }
    }
}

impl Core {
    /// `<root>/telegram/<profile>/staging`, made owner-only. `Unsupported` without a
    /// data folder.
    pub fn staging_dir(&self) -> Result<PathBuf> {
        let root =
            self.env.root.as_deref().ok_or_else(|| {
                word(ErrorKind::Unsupported, "This backend has no staging folder")
            })?;
        let dir = staging_path(root, &self.profile)
            .ok_or_else(|| word(ErrorKind::Unsupported, "This profile has no staging folder"))?;
        private_dir(&dir, true).or_else(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(word(
                    ErrorKind::PermissionDenied,
                    "The staging folder could not be made",
                ))
            }
        })?;
        Ok(dir)
    }

    /// TDLib's own auto-download is off: a file comes down only when the
    /// person asks. Best effort; an old TDLib may not know the settings.
    pub(super) async fn no_auto_download(self: Arc<Self>) {
        for network in [
            "networkTypeMobile",
            "networkTypeWiFi",
            "networkTypeRoaming",
            "networkTypeOther",
        ] {
            let _ = self
                .call(json!({"@type": "setAutoDownloadSettings",
                "settings": {"@type": "autoDownloadSettings", "is_auto_download_enabled": false,
                    "max_photo_file_size": 0, "max_video_file_size": 0, "max_other_file_size": 0,
                    "video_upload_bitrate": 0, "preload_large_videos": false,
                    "preload_next_audio": false, "preload_stories": false,
                    "use_less_data_for_calls": false},
                "type": {"@type": network}}))
                .await;
        }
    }

    pub async fn send_attachment(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        upload: &AttachmentUpload,
    ) -> Result<()> {
        self.allow(feature::ATTACHMENTS)?;
        // Before a byte is read, and before a request is made.
        if upload.size > MAX_BYTES {
            return Err(too_large());
        }
        let source = Source::check(upload, || self.staging_dir())?;
        self.ready(account).await?;
        let chat = chat_id(conversation)?;
        let name = sanitize_filename(&upload.name);
        let staging = self.staging_dir()?;
        let size = upload.size;
        let outbox =
            tokio::task::spawn_blocking(move || Outbox::make(&staging, &name, source, size))
                .await
                .map_err(|_| word(ErrorKind::Service, "The file could not be prepared"))??;
        let content = match &upload.voice {
            // A recording (Opus in Ogg) goes out as a voice note, with its length and waveform.
            Some(v) => json!({"@type": "inputMessageVoiceNote",
                "voice_note": {"@type": "inputFileLocal", "path": outbox.file},
                "duration": v.duration_ms.div_ceil(1000),
                "waveform": waveform_of(&v.waveform)}),
            None => json!({"@type": "inputMessageDocument",
                "document": {"@type": "inputFileLocal", "path": outbox.file},
                "disable_content_type_detection": true}),
        };
        let request = json!({"@type": "sendMessage", "chat_id": chat,
            "input_message_content": content});
        let sent = self.deliver(request, self.env.timing.transfer).await;
        // A copy that TDLib may still be uploading stays; any other goes.
        if !matches!(sent, Ok(false)) {
            outbox.remove();
        }
        sent.map(|_| ())
    }

    pub async fn fetch_attachment(
        self: &Arc<Self>,
        account: &AccountId,
        conversation: &ConversationId,
        attachment: &AttachmentId,
        max_bytes: u64,
        thumbnail: bool,
    ) -> Result<BoxStream<'static, Result<AttachmentChunk>>> {
        self.allow(feature::ATTACHMENTS)?;
        let wanted = attachment_message(attachment)
            .ok_or_else(|| word(ErrorKind::NotFound, "No such attachment"))?;
        self.ready(account).await?;
        let chat = chat_id(conversation)?;
        let limit = effective_limit(
            max_bytes,
            if thumbnail {
                MAX_THUMBNAIL_BYTES
            } else {
                MAX_BYTES
            },
        );
        let message = self
            .call(json!({"@type": "getMessage", "chat_id": chat, "message_id": wanted}))
            .await?;
        if num(&message["id"]) != Some(wanted) || num(&message["chat_id"]) != Some(chat) {
            return Err(word(ErrorKind::NotFound, "No such attachment"));
        }
        let media = decode::media(&message["content"])
            .ok_or_else(|| word(ErrorKind::NotFound, "The message has no attachment"))?;
        let (file, expect, declared) = if thumbnail {
            let t = media
                .thumb
                .ok_or_else(|| word(ErrorKind::NotFound, "The attachment has no preview"))?;
            (t, Expect::Bitmap, decode::file_size(t))
        } else {
            let claim = [media.mime.as_str(), mime_of_name(&media.name)]
                .into_iter()
                .find(|c| !is_generic_type(c))
                .unwrap_or_default()
                .to_string();
            (media.file, Expect::Claimed(claim), media.size)
        };
        // The message announced it: no request for a file that is too large.
        if declared.is_some_and(|d| d > limit) {
            return Err(invalid("The file is larger than the allowed size"));
        }
        let file_id = num(&file["id"])
            .ok_or_else(|| word(ErrorKind::NotFound, "The attachment has no file"))?;
        let mut cleanup = Cleanup {
            core: self.clone(),
            file_id,
            cancel: true,
            delete: false,
        };
        let done = self
            .call_for(
                json!({"@type": "downloadFile", "file_id": file_id, "priority": PRIORITY,
                    "offset": 0, "limit": 0, "synchronous": true}),
                self.env.timing.transfer,
            )
            .await?;
        cleanup.cancel = false;
        let local = &done["local"];
        let path = local["path"].as_str().filter(|p| !p.is_empty());
        let (Some(path), true) = (path, local["is_downloading_completed"] == true) else {
            return Err(word(ErrorKind::Service, "The download did not finish"));
        };
        let files = self
            .db_dir()
            .map(|d| d.join("files"))
            .ok_or_else(|| word(ErrorKind::Unsupported, "There is no data directory"))?;
        let (file, len) = open_inside(&files, path)?;
        // (Inside TDLib's folder: its copy is ours to delete from here on.)
        cleanup.delete = true;
        if len > limit {
            return Err(invalid("The file is larger than the allowed size"));
        }
        if declared.is_some_and(|d| d != len) {
            return Err(word(
                ErrorKind::Service,
                "The file's size is not the size announced",
            ));
        }
        let guard = DownloadGuard::new(limit, Some(len), expect)?;
        let reading = Reading {
            file: Some(file),
            guard,
            ready: VecDeque::new(),
            done: false,
            _cleanup: cleanup,
        };
        Ok(Box::pin(futures::stream::unfold(
            reading,
            |mut r| async move { r.next().await.map(|c| (c, r)) },
        )))
    }
}

/// TDLib's waveform of a voice note: up to 100 values of 5 bits (0 to 31), packed one after the
/// other from the low bit of each byte, as base64.
fn waveform_of(values: &[u8]) -> String {
    use base64::Engine as _;
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for v in values.iter().take(whinchat_protocol::MAX_WAVEFORM_VALUES) {
        acc |= u32::from(v >> 3) << bits;
        bits += 5;
        while bits >= 8 {
            out.push((acc & 0xff) as u8);
            acc >>= 8;
            bits -= 8;
        }
    }
    if bits > 0 {
        out.push((acc & 0xff) as u8);
    }
    base64::engine::general_purpose::STANDARD.encode(out)
}

#[cfg(test)]
mod waveform_tests {
    use super::waveform_of;
    use base64::Engine as _;

    fn bytes(values: &[u8]) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(waveform_of(values))
            .unwrap()
    }

    #[test]
    fn values_are_packed_five_bits_each_from_the_low_bit() {
        // 255 >> 3 = 31, 0, 8 >> 3 = 1: bits 11111 00000 00001 -> low byte first.
        assert_eq!(bytes(&[255, 0, 8]), [0b0001_1111, 0b0000_0100]);
        assert!(bytes(&[]).is_empty());
        assert_eq!(bytes(&[255; 8]).len(), 5, "40 bits");
    }

    #[test]
    fn no_more_than_the_limit_goes_out() {
        let many = vec![200u8; 1000];
        assert_eq!(bytes(&many).len(), (100 * 5usize).div_ceil(8));
    }
}
