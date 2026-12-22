//! Reading a QR code for the key comparison (docs/keys-and-trust.md): frames of the camera of
//! the scan dialog, or a picture file, go to the decoder process (sandboxed, no network, no
//! files); only the bounded text of a code comes back. This process never decodes a picture.
//!
//! One frame is in the decoder at a time; frames that come meanwhile are dropped. Once a code
//! of this program is read, no more frames are sent until [`QrScan::reset`]. The text is
//! handed on only when it is a code of this program (`whinchat-key:` or `whinchat-mls:`); any
//! other code is said to be "not ours" and its text is dropped.

#[cfg(unix)]
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use tokio::runtime::Handle;
use whinchat_ipc::decoder::{DecodeError, MAX_IMAGE_BYTES, qr_text_ok};

use super::decode::ImageDecoder;
use super::devices::VideoFrame;

/// The prefixes of the codes this program reads.
const KINDS: [(&str, &str); 2] = [("whinchat-key:", "key"), ("whinchat-mls:", "mls")];

#[derive(Default, Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ScanView {
    /// A frame or a file is in the decoder.
    pub busy: bool,
    /// `key` or `mls` with its text, or `other` (a code that is not ours, without its text).
    pub kind: String,
    pub text: String,
    /// The key of the text of a failure (`qr-error-*`), or `""`.
    pub error: String,
    /// Frames sent to the decoder since the last reset.
    pub frames: u64,
}

pub struct QrScan {
    decoder: Option<Arc<dyn ImageDecoder>>,
    st: Mutex<ScanView>,
    /// Counts the resets: a result of a decode begun before the last reset is dropped.
    generation: AtomicU64,
}

fn lock(m: &Mutex<ScanView>) -> MutexGuard<'_, ScanView> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The kind of a text read from a code.
fn kind_of(text: &str) -> Option<&'static str> {
    KINDS
        .iter()
        .find(|(prefix, _)| text.starts_with(prefix))
        .map(|(_, kind)| *kind)
}

impl QrScan {
    #[must_use]
    pub fn new(decoder: Option<Arc<dyn ImageDecoder>>) -> Arc<Self> {
        Arc::new(Self {
            decoder,
            st: Mutex::new(ScanView::default()),
            generation: AtomicU64::new(0),
        })
    }

    /// What the dialog shows.
    #[must_use]
    pub fn view(&self) -> ScanView {
        lock(&self.st).clone()
    }

    /// Forgets the last result: a new scan begins.
    pub fn reset(&self) {
        let mut st = lock(&self.st);
        self.generation.fetch_add(1, Ordering::SeqCst);
        *st = ScanView::default();
    }

    /// Starts a decode unless one runs or a code of ours was read; its generation, or `None`
    /// when nothing started.
    fn begin(&self) -> Option<u64> {
        let mut st = lock(&self.st);
        if st.busy || st.kind == "key" || st.kind == "mls" {
            return None;
        }
        if self.decoder.is_none() {
            st.error = "qr-error-unavailable".into();
            return None;
        }
        st.busy = true;
        st.frames += 1;
        Some(self.generation.load(Ordering::SeqCst))
    }

    fn done(&self, generation: u64, result: Result<Option<String>, DecodeError>, from_file: bool) {
        let mut st = lock(&self.st);
        // The dialog closed or a picture was chosen meanwhile: this answer belongs to no one.
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        st.busy = false;
        match result {
            Ok(Some(text)) if qr_text_ok(&text) => match kind_of(&text) {
                Some(kind) => {
                    st.kind = kind.into();
                    st.text = text;
                    st.error.clear();
                }
                None => {
                    st.kind = "other".into();
                    st.text.clear();
                }
            },
            // A frame without a code is the normal case: the next frame tries again.
            Ok(_) if !from_file => {}
            Ok(_) => st.error = "qr-error-none".into(),
            Err(DecodeError::Unavailable) => st.error = "qr-error-unavailable".into(),
            Err(_) if from_file => st.error = "qr-error-picture".into(),
            Err(_) => st.error = "qr-error-failed".into(),
        }
    }

    /// Sends the grey part of a camera frame (the Y plane of I420) to the decoder.
    pub fn frame(self: &Arc<Self>, rt: &Handle, frame: &VideoFrame) {
        let (w, h) = (u32::from(frame.width), u32::from(frame.height));
        let Some(grey) = frame.i420.get(..(w * h) as usize).map(<[u8]>::to_vec) else {
            return;
        };
        let Some(generation) = self.begin() else {
            return;
        };
        let this = self.clone();
        rt.spawn(async move {
            let Some(d) = this.decoder.clone() else {
                return;
            };
            let r = d.scan_qr(w, h, &grey).await;
            this.done(generation, r, false);
        });
    }

    /// Reads a picture file (at most the decoder's image size) and sends it to the decoder.
    pub fn file(self: &Arc<Self>, rt: &Handle, path: &Path) {
        self.reset();
        let bytes = match read_bounded(path) {
            Ok(b) => b,
            Err(key) => {
                lock(&self.st).error = key.into();
                return;
            }
        };
        let Some(generation) = self.begin() else {
            return;
        };
        let this = self.clone();
        rt.spawn(async move {
            let Some(d) = this.decoder.clone() else {
                return;
            };
            let r = d.scan_qr(0, 0, &bytes).await;
            this.done(generation, r, true);
        });
    }
}

/// A regular file of at most `MAX_IMAGE_BYTES`, opened without following a link (and without
/// waiting for the writer of a FIFO).
#[cfg(not(unix))]
fn read_bounded(_path: &Path) -> Result<Vec<u8>, &'static str> {
    Err("qr-error-open")
}

#[cfg(unix)]
fn read_bounded(path: &Path) -> Result<Vec<u8>, &'static str> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "qr-error-open")?;
    let meta = file.metadata().map_err(|_| "qr-error-open")?;
    if !meta.is_file() {
        return Err("qr-error-open");
    }
    if meta.len() > MAX_IMAGE_BYTES as u64 {
        return Err("qr-error-too-large");
    }
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "qr-error-open")?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("qr-error-too-large");
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use whinchat_protocol::BoxFuture;

    /// Answers the text it was made with, and counts the calls.
    struct Fake(Option<String>, AtomicUsize);
    impl ImageDecoder for Fake {
        fn decode<'a>(&'a self, _: &'a [u8], _: u32) -> BoxFuture<'a, Option<Vec<u8>>> {
            Box::pin(async { None })
        }
        fn scan_qr<'a>(
            &'a self,
            _: u32,
            _: u32,
            _: &'a [u8],
        ) -> BoxFuture<'a, Result<Option<String>, DecodeError>> {
            self.1.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { Ok(self.0.clone()) })
        }
    }

    fn frame() -> VideoFrame {
        VideoFrame {
            width: 4,
            height: 2,
            i420: vec![0; 12],
        }
    }

    fn run(scan: &Arc<QrScan>, rt: &tokio::runtime::Runtime) -> ScanView {
        scan.frame(rt.handle(), &frame());
        for _ in 0..200 {
            if !scan.view().busy {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        scan.view()
    }

    #[test]
    fn a_key_code_is_handed_on_and_then_no_more_frames_go_out() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let text = "whinchat-key:1?fp=0123456789ABCDEF0123456789ABCDEF01234567";
        let fake = Arc::new(Fake(Some(text.into()), AtomicUsize::new(0)));
        let scan = QrScan::new(Some(fake.clone()));
        let v = run(&scan, &rt);
        assert_eq!((v.kind.as_str(), v.text.as_str()), ("key", text));
        run(&scan, &rt);
        assert_eq!(fake.1.load(Ordering::SeqCst), 1, "read once, then rest");
        scan.reset();
        run(&scan, &rt);
        assert_eq!(fake.1.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn other_codes_and_hostile_text_are_not_handed_on() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        for (text, kind) in [
            ("https://example.invalid/phish", "other"),
            ("whinchat-key:1?fp=00\u{1b}[2J", ""),
            ("", ""),
        ] {
            let scan = QrScan::new(Some(Arc::new(Fake(Some(text.into()), AtomicUsize::new(0)))));
            let v = run(&scan, &rt);
            assert_eq!(v.kind, kind, "{text:?}");
            assert!(v.text.is_empty(), "{text:?}");
        }
        let long = format!("whinchat-key:{}", "a".repeat(600));
        let scan = QrScan::new(Some(Arc::new(Fake(Some(long), AtomicUsize::new(0)))));
        assert!(run(&scan, &rt).text.is_empty());
        // No code in a frame: no error, the next frame tries.
        let scan = QrScan::new(Some(Arc::new(Fake(None, AtomicUsize::new(0)))));
        assert_eq!(
            run(&scan, &rt),
            ScanView {
                frames: 1,
                ..ScanView::default()
            }
        );
        // No decoder: said, nothing runs.
        let scan = QrScan::new(None);
        assert_eq!(run(&scan, &rt).error, "qr-error-unavailable");
    }

    #[test]
    fn an_answer_from_before_a_reset_is_dropped() {
        let text = "whinchat-key:1?fp=0123456789ABCDEF0123456789ABCDEF01234567";
        let scan = QrScan::new(Some(Arc::new(Fake(None, AtomicUsize::new(0)))));
        let old = scan.begin().unwrap();
        // The dialog closes and opens again while the frame is in the decoder.
        scan.reset();
        scan.done(old, Ok(Some(text.into())), false);
        assert_eq!(
            scan.view(),
            ScanView::default(),
            "the old answer is not taken"
        );
        let new = scan.begin().unwrap();
        scan.done(new, Ok(Some(text.into())), false);
        assert_eq!(scan.view().text, text);
    }

    #[test]
    fn a_picture_file_is_read_bounded_and_without_following_a_link() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let scan = QrScan::new(Some(Arc::new(Fake(None, AtomicUsize::new(0)))));
        scan.file(rt.handle(), &dir.path().join("missing.png"));
        assert_eq!(scan.view().error, "qr-error-open");
        scan.file(rt.handle(), dir.path());
        assert_eq!(scan.view().error, "qr-error-open", "a folder");
        let pic = dir.path().join("code.png");
        std::fs::write(&pic, b"picture").unwrap();
        let link = dir.path().join("link.png");
        std::os::unix::fs::symlink(&pic, &link).unwrap();
        scan.file(rt.handle(), &link);
        assert_eq!(scan.view().error, "qr-error-open", "a link is not followed");
        let big = dir.path().join("big.png");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_IMAGE_BYTES as u64 + 1)
            .unwrap();
        scan.file(rt.handle(), &big);
        assert_eq!(scan.view().error, "qr-error-too-large");
        scan.file(rt.handle(), &pic);
        for _ in 0..200 {
            if !scan.view().busy {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            scan.view().error,
            "qr-error-none",
            "a picture without a code says so"
        );
    }
}
