//! Files that go out and come in, on the interface's side of the trait.
//!
//! Sending: the size is checked against the backend's limit before a byte is
//! read; a file up to 1 MiB goes inline, a larger one is first copied into the
//! backend's staging folder (the only place a backend reads `AttachmentSource::Path`
//! from) under a name of our own, and the copy is removed again when the send ends
//! or is cancelled. Receiving: only on a call (never by itself); the bytes go to a
//! private `.part` file beside the target and are renamed when the stream ended
//! right; the name is the sanitised one. Nothing is opened or run.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use futures::{Stream, StreamExt};
use whinchat_protocol::attachment::MAX_INLINE_BYTES;
use whinchat_protocol::filename::unique_filename;
use whinchat_protocol::{
    AttachmentChunk, AttachmentSource, AttachmentUpload, Error, ErrorKind, sanitize_filename,
};

/// Why a file was not sent or saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachError {
    TooBig {
        size: u64,
        limit: u64,
    },
    NotAFile,
    Unreadable,
    /// A file above the inline size, and no staging folder is known.
    NoStaging,
    /// The target cannot be written.
    Save,
    /// What the backend said.
    Backend(ErrorKind),
}

impl From<&Error> for AttachError {
    fn from(e: &Error) -> Self {
        Self::Backend(e.kind())
    }
}

/// A size for people: `1.5 MiB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    #[allow(clippy::cast_precision_loss)] // a rounded figure for display
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

/// The media type for a name by its extension; empty when unknown. The backends
/// compare the first bytes with a claim, so a wrong guess is refused, not trusted.
pub fn mime_of(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map_or("", |(_, e)| e)
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "",
    }
}

/// Removes staged copies that a crash left behind (a finished or failed upload removes its own).
/// Only files older than a day go, so an upload that is still running is never touched.
/// The staging folder, opened without following a link in its place, and a path that names
/// exactly that open folder (keep the `File` while the path is used). The folder lies in the
/// host's own folder, where a compromised host can put a link to any folder of the person.
fn open_staging(dir: &Path) -> Result<(std::fs::File, PathBuf), AttachError> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let d = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(dir)
            .map_err(|_| AttachError::Save)?;
        let at = PathBuf::from(format!("/proc/self/fd/{}", d.as_raw_fd()));
        Ok((d, at))
    }
    // Elsewhere the host has no sandbox: it has the person's rights anyway.
    #[cfg(not(target_os = "linux"))]
    {
        let d = std::fs::File::open(dir).map_err(|_| AttachError::Save)?;
        Ok((d, dir.to_path_buf()))
    }
}

fn sweep_stale(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let limit = std::time::Duration::from_hours(24);
    for e in entries.flatten() {
        let path = e.path();
        let stale = path.extension().is_some_and(|x| x == "upload")
            && e.metadata().is_ok_and(|m| {
                m.is_file()
                    && m.modified()
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > limit)
            });
        if stale {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A copy in the staging folder; removed when dropped.
#[derive(Debug)]
pub struct Staged(PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// An upload ready to send, and the staged copy that has to live until then.
#[derive(Debug)]
pub struct Prepared {
    pub upload: AttachmentUpload,
    /// Held for its `Drop`: the staged copy goes when this does.
    #[allow(dead_code)]
    pub staged: Option<Staged>,
}

fn private_new(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

fn random_name() -> Option<String> {
    use std::fmt::Write as _;
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).ok()?;
    let mut s = String::with_capacity(16);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    Some(s)
}

/// Checks and prepares the file at `path` for a backend with `limit` bytes.
/// Blocking; call it off the runtime's threads.
///
/// # Errors
/// [`AttachError`]: too big (nothing was read), not a regular file, unreadable,
/// or too big for the inline path with no staging folder.
pub fn prepare_upload(
    path: &Path,
    limit: u64,
    staging: Option<&Path>,
) -> Result<Prepared, AttachError> {
    let meta = std::fs::metadata(path).map_err(|_| AttachError::Unreadable)?;
    if !meta.is_file() {
        return Err(AttachError::NotAFile);
    }
    let size = meta.len();
    if size > limit {
        return Err(AttachError::TooBig { size, limit });
    }
    let name = sanitize_filename(
        &path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
    );
    let mime = mime_of(&name).to_string();
    let mut file = std::fs::File::open(path).map_err(|_| AttachError::Unreadable)?;
    if size <= MAX_INLINE_BYTES as u64 {
        let mut bytes = Vec::new();
        (&mut file)
            .take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| AttachError::Unreadable)?;
        // The file changed while it was read.
        if bytes.len() as u64 != size {
            return Err(AttachError::Unreadable);
        }
        return Ok(Prepared {
            upload: AttachmentUpload {
                voice: None,
                name,
                mime,
                size,
                bytes_source: AttachmentSource::Inline(bytes),
            },
            staged: None,
        });
    }
    let dir = staging.ok_or(AttachError::NoStaging)?;
    let (_open, at) = open_staging(dir)?;
    sweep_stale(&at);
    let name_on_disk = format!("{}.upload", random_name().ok_or(AttachError::Unreadable)?);
    let target = dir.join(&name_on_disk);
    let mut out = private_new(&at.join(&name_on_disk)).map_err(|_| AttachError::Save)?;
    let staged = Staged(target.clone());
    let mut buf = vec![0u8; 64 * 1024];
    let mut copied = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|_| AttachError::Unreadable)?;
        if n == 0 {
            break;
        }
        copied += n as u64;
        if copied > limit {
            return Err(AttachError::TooBig {
                size: copied,
                limit,
            });
        }
        out.write_all(&buf[..n]).map_err(|_| AttachError::Save)?;
    }
    out.sync_all().map_err(|_| AttachError::Save)?;
    if copied != size {
        return Err(AttachError::Unreadable);
    }
    Ok(Prepared {
        upload: AttachmentUpload {
            voice: None,
            name,
            mime,
            size,
            bytes_source: AttachmentSource::Path(target.to_string_lossy().into_owned()),
        },
        staged: Some(staged),
    })
}

/// As [`prepare_upload`], for bytes that do not come from a file the person points at: a file
/// out of the store of scheduled messages. `fill` writes the `size` bytes; a small one goes
/// inline, a larger one into the staging folder (removed with the returned value).
/// Blocking; call it off the runtime's threads.
///
/// # Errors
/// [`AttachError`]: no staging folder for a large file, a write that failed, or `fill`
/// giving another number of bytes than `size`.
pub fn prepare_from(
    name: String,
    mime: String,
    size: u64,
    staging: Option<&Path>,
    fill: impl FnOnce(&mut dyn Write) -> Result<(), AttachError>,
) -> Result<Prepared, AttachError> {
    let name = sanitize_filename(&name);
    if size <= MAX_INLINE_BYTES as u64 {
        let mut bytes = Vec::new();
        fill(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err(AttachError::Unreadable);
        }
        return Ok(Prepared {
            upload: AttachmentUpload {
                voice: None,
                name,
                mime,
                size,
                bytes_source: AttachmentSource::Inline(bytes),
            },
            staged: None,
        });
    }
    let dir = staging.ok_or(AttachError::NoStaging)?;
    let (_open, at) = open_staging(dir)?;
    sweep_stale(&at);
    let name_on_disk = format!("{}.upload", random_name().ok_or(AttachError::Unreadable)?);
    let target = dir.join(&name_on_disk);
    let mut out = private_new(&at.join(&name_on_disk)).map_err(|_| AttachError::Save)?;
    let staged = Staged(target.clone());
    fill(&mut out)?;
    out.sync_all().map_err(|_| AttachError::Save)?;
    let written = out.metadata().map_err(|_| AttachError::Save)?.len();
    if written != size {
        return Err(AttachError::Unreadable);
    }
    Ok(Prepared {
        upload: AttachmentUpload {
            voice: None,
            name,
            mime,
            size,
            bytes_source: AttachmentSource::Path(target.to_string_lossy().into_owned()),
        },
        staged: Some(staged),
    })
}

/// The path a file chooser handed over: a `file://` address (percent-encoded) or
/// an absolute path. `None` for anything else.
pub fn path_of(url: &str) -> Option<PathBuf> {
    let raw = match url.strip_prefix("file://") {
        Some(rest) => {
            // `file://host/path` is no local file; `file:///path` and `file://localhost/path` are.
            let rest = rest.strip_prefix("localhost").unwrap_or(rest);
            if !rest.starts_with('/') {
                return None;
            }
            percent_decode(rest)?
        }
        None => url.to_string(),
    };
    // A drive path of a Windows file chooser: `/C:/dir/file`.
    let raw = match raw.as_bytes() {
        [b'/', d, b':', ..] if d.is_ascii_alphabetic() && cfg!(windows) => raw[1..].to_string(),
        _ => raw,
    };
    let p = PathBuf::from(&raw);
    (p.is_absolute() && !raw.contains('\0')).then_some(p)
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A `.part` file beside the target: removed when dropped, unless it was
/// renamed to its place.
struct Part {
    path: PathBuf,
    done: bool,
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Where a download goes: the folder of `requested` (it has to exist) and its
/// sanitised file name. A name that had to be changed never replaces a file
/// that is there.
///
/// # Errors
/// [`AttachError::Save`] when the folder is not one.
pub fn target_of(requested: &Path) -> Result<PathBuf, AttachError> {
    let dir = requested
        .parent()
        .filter(|d| d.is_dir())
        .ok_or(AttachError::Save)?;
    let asked = requested
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let name = sanitize_filename(&asked);
    if name == asked {
        return Ok(dir.join(name));
    }
    Ok(target_in(dir, &name))
}

/// A file name for `name` inside `dir` that no file there has yet (`name` is made safe first).
/// For a folder the person chose: nothing in it is replaced.
///
/// # Errors
/// [`AttachError::Save`] when `dir` is not a folder.
pub fn target_in_dir(dir: &Path, name: &str) -> Result<PathBuf, AttachError> {
    if !dir.is_dir() {
        return Err(AttachError::Save);
    }
    Ok(target_in(dir, &sanitize_filename(name)))
}

fn target_in(dir: &Path, name: &str) -> PathBuf {
    dir.join(unique_filename(name, |n| {
        std::fs::read_dir(dir).is_ok_and(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().to_lowercase() == n)
        })
    }))
}

/// Writes a download stream to `target`: in order, at most `limit` bytes, exactly
/// `expected` when it is known. `progress` gets the bytes written so far. The
/// file appears under its name only when everything arrived; a dropped call
/// (a cancel) or an error leaves nothing behind.
///
/// # Errors
/// [`AttachError`]: what the stream said, a gap in the offsets, a wrong size, or
/// a write that failed.
pub async fn save_stream<S>(
    mut stream: S,
    target: &Path,
    expected: Option<u64>,
    limit: u64,
    mut progress: impl FnMut(u64) + Send,
) -> Result<u64, AttachError>
where
    S: Stream<Item = Result<AttachmentChunk, Error>> + Unpin + Send,
{
    let dir = target.parent().ok_or(AttachError::Save)?;
    let part_path = dir.join(format!(".{}.part", random_name().ok_or(AttachError::Save)?));
    let mut file = private_new(&part_path).map_err(|_| AttachError::Save)?;
    let mut part = Part {
        path: part_path,
        done: false,
    };
    let mut written = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| AttachError::from(&e))?;
        if chunk.offset != written {
            return Err(AttachError::Backend(ErrorKind::Service));
        }
        written += chunk.data.len() as u64;
        if written > limit || expected.is_some_and(|e| written > e) {
            return Err(AttachError::TooBig {
                size: written,
                limit: expected.map_or(limit, |e| e.min(limit)),
            });
        }
        file.write_all(&chunk.data).map_err(|_| AttachError::Save)?;
        progress(written);
    }
    if expected.is_some_and(|e| e != written) {
        return Err(AttachError::Backend(ErrorKind::Service));
    }
    file.sync_all().map_err(|_| AttachError::Save)?;
    drop(file);
    std::fs::rename(&part.path, target).map_err(|_| AttachError::Save)?;
    part.done = true;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("whinchat-attach-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn chunks(parts: &[&[u8]]) -> Vec<Result<AttachmentChunk, Error>> {
        let mut offset = 0u64;
        parts
            .iter()
            .map(|p| {
                let c = AttachmentChunk {
                    offset,
                    data: p.to_vec(),
                };
                offset += p.len() as u64;
                Ok(c)
            })
            .collect()
    }

    #[test]
    fn sizes_are_written_for_people() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(human_size(100 * 1024 * 1024), "100.0 MiB");
    }

    #[test]
    fn a_small_file_goes_inline_with_a_clean_name() {
        let d = dir("inline");
        let p = d.join("report\u{202E}.PNG");
        std::fs::write(&p, b"abc").unwrap();
        let r = prepare_upload(&p, 1000, None).unwrap();
        assert_eq!(r.upload.name, "report.PNG");
        assert_eq!(r.upload.mime, "image/png");
        assert_eq!(
            r.upload.bytes_source,
            AttachmentSource::Inline(b"abc".to_vec())
        );
        assert!(r.staged.is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_limit_is_checked_before_a_byte_is_read() {
        let d = dir("limit");
        let p = d.join("big.bin");
        std::fs::write(&p, vec![1u8; 2000]).unwrap();
        assert_eq!(
            prepare_upload(&p, 1000, Some(&d)).unwrap_err(),
            AttachError::TooBig {
                size: 2000,
                limit: 1000
            }
        );
        // Nothing was staged.
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn stale_staged_copies_of_a_crashed_run_are_swept_and_fresh_ones_stay() {
        let d = dir("sweep");
        let old = d.join("old.upload");
        let fresh = d.join("fresh.upload");
        let other = d.join("keep.txt");
        for p in [&old, &fresh, &other] {
            std::fs::write(p, b"x").unwrap();
        }
        let two_days = std::time::SystemTime::now() - std::time::Duration::from_hours(48);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(two_days)
            .unwrap();
        sweep_stale(&d);
        assert!(!old.exists() && fresh.exists() && other.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_large_file_is_staged_privately_and_the_copy_goes_with_the_handle() {
        let d = dir("stage");
        let staging = d.join("staging");
        std::fs::create_dir(&staging).unwrap();
        let p = d.join("data.bin");
        let body = vec![7u8; MAX_INLINE_BYTES + 5];
        std::fs::write(&p, &body).unwrap();
        assert_eq!(
            prepare_upload(&p, u64::MAX, None).unwrap_err(),
            AttachError::NoStaging
        );
        let r = prepare_upload(&p, u64::MAX, Some(&staging)).unwrap();
        let AttachmentSource::Path(copy) = &r.upload.bytes_source else {
            panic!("a path")
        };
        assert!(Path::new(copy).starts_with(&staging));
        assert_eq!(std::fs::read(copy).unwrap(), body);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(copy).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(!copy.contains("data.bin"));
        drop(r);
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(d);
    }

    /// The staging folder lies in the host's own folder: a compromised host can put a link to
    /// any folder of the person in its place. The copy never goes there, and the sweep of old
    /// copies never deletes there.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_staging_folder_that_is_a_link_gets_no_copy_and_no_sweep() {
        let d = dir("stagelink");
        let elsewhere = d.join("documents");
        std::fs::create_dir(&elsewhere).unwrap();
        let old = elsewhere.join("keep.upload");
        std::fs::write(&old, b"x").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_hours(48))
            .unwrap();
        let staging = d.join("staging");
        std::os::unix::fs::symlink(&elsewhere, &staging).unwrap();
        let p = d.join("data.bin");
        std::fs::write(&p, vec![7u8; MAX_INLINE_BYTES + 5]).unwrap();
        assert_eq!(
            prepare_upload(&p, u64::MAX, Some(&staging)).unwrap_err(),
            AttachError::Save
        );
        let big = (MAX_INLINE_BYTES + 5) as u64;
        assert_eq!(
            prepare_from("n".into(), String::new(), big, Some(&staging), |w| {
                w.write_all(&vec![1u8; MAX_INLINE_BYTES + 5])
                    .map_err(|_| AttachError::Save)
            })
            .unwrap_err(),
            AttachError::Save
        );
        let left: Vec<_> = std::fs::read_dir(&elsewhere)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["keep.upload"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_folder_and_a_missing_file_are_not_sent() {
        let d = dir("notfile");
        assert_eq!(
            prepare_upload(&d, 10, None).unwrap_err(),
            AttachError::NotAFile
        );
        assert_eq!(
            prepare_upload(&d.join("none"), 10, None).unwrap_err(),
            AttachError::Unreadable
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn file_addresses_become_paths_and_nothing_else_does() {
        assert_eq!(
            path_of("file:///home/a/My%20File.txt"),
            Some(PathBuf::from("/home/a/My File.txt"))
        );
        assert_eq!(
            path_of("file://localhost/tmp/x"),
            Some(PathBuf::from("/tmp/x"))
        );
        assert_eq!(path_of("/tmp/x"), Some(PathBuf::from("/tmp/x")));
        for bad in [
            "file://server/share/x",
            "http://example.invalid/x",
            "relative/x",
            "file:///a%00b",
            "file:///a%zz",
            "file:///a%2",
            "",
        ] {
            assert_eq!(path_of(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn a_download_appears_under_its_name_only_when_it_ended_right() {
        let d = dir("save");
        let target = d.join("out.txt");
        let mut seen = Vec::new();
        let n = save_stream(
            futures::stream::iter(chunks(&[b"hello ", b"world"])),
            &target,
            Some(11),
            100,
            |w| seen.push(w),
        )
        .await
        .unwrap();
        assert_eq!((n, seen), (11, vec![6, 11]));
        assert_eq!(std::fs::read(&target).unwrap(), b"hello world");
        // No `.part` file is left.
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn a_broken_download_leaves_nothing() {
        let d = dir("broken");
        let target = d.join("out.bin");
        let run = |items: Vec<Result<AttachmentChunk, Error>>, expected, limit| {
            let target = target.clone();
            async move {
                save_stream(
                    futures::stream::iter(items),
                    &target,
                    expected,
                    limit,
                    |_| {},
                )
                .await
            }
        };
        // The stream ends with an error.
        let mut items = chunks(&[b"abc"]);
        items.push(Err(Error::new(ErrorKind::InvalidInput, "refused")));
        assert_eq!(
            run(items, None, 100).await.unwrap_err(),
            AttachError::Backend(ErrorKind::InvalidInput)
        );
        // Shorter, longer or gapped.
        assert!(run(chunks(&[b"abc"]), Some(5), 100).await.is_err());
        assert!(run(chunks(&[b"abcdef"]), Some(5), 100).await.is_err());
        assert!(matches!(
            run(chunks(&[b"abcdef"]), None, 4).await.unwrap_err(),
            AttachError::TooBig { .. }
        ));
        let gap = vec![Ok(AttachmentChunk {
            offset: 3,
            data: b"x".to_vec(),
        })];
        assert!(run(gap, None, 100).await.is_err());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn a_cancelled_download_removes_its_part_file() {
        let d = dir("cancel");
        let target = d.join("out.bin");
        let (tx, rx) = futures::channel::mpsc::unbounded::<Result<AttachmentChunk, Error>>();
        tx.unbounded_send(Ok(AttachmentChunk {
            offset: 0,
            data: b"abc".to_vec(),
        }))
        .unwrap();
        let t = target.clone();
        let task = tokio::spawn(async move { save_stream(rx, &t, None, 100, |_| {}).await });
        // Wait until the part file exists, then cancel.
        for _ in 0..200 {
            if std::fs::read_dir(&d).unwrap().count() == 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        task.abort();
        let _ = task.await;
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        drop(tx);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_target_has_a_clean_name_and_never_replaces_for_a_changed_one() {
        let d = dir("target");
        assert_eq!(target_of(&d.join("a.txt")).unwrap(), d.join("a.txt"));
        // The person's own name that is fine is theirs to overwrite (the dialog asked).
        std::fs::write(d.join("a.txt"), b"old").unwrap();
        assert_eq!(target_of(&d.join("a.txt")).unwrap(), d.join("a.txt"));
        // A name that had to change does not land on a file that is there.
        std::fs::write(d.join("x_y.txt"), b"old").unwrap();
        let t = target_of(&d.join("x\u{202E}:y.txt")).unwrap();
        assert_ne!(t, d.join("x_y.txt"));
        assert!(t.starts_with(&d));
        assert!(target_of(&d.join("nodir").join("a")).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_chosen_folder_gets_a_free_clean_name() {
        let d = dir("folder");
        assert_eq!(target_in_dir(&d, "a.txt").unwrap(), d.join("a.txt"));
        std::fs::write(d.join("a.txt"), b"old").unwrap();
        let t = target_in_dir(&d, "a.txt").unwrap();
        assert_ne!(t, d.join("a.txt"));
        assert_eq!(t.parent(), Some(d.as_path()));
        let hostile = target_in_dir(&d, "../../up.txt").unwrap();
        assert_eq!(hostile.parent(), Some(d.as_path()));
        assert!(target_in_dir(&d.join("none"), "a").is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
