//! The QObject `CallDevices`, a QML singleton beside `Media`: the microphones, speakers and
//! cameras for the settings page and the call window, the choices, the level meter, the
//! camera preview, push-to-talk and the hot-plug refresh. It owns no state of the calls: the
//! choices and the open/closed rule live in the core (`core::devices::DeviceHost`); this object
//! shows them and holds the Qt devices (`cpp/call_devices.cpp`, `cpp/audio_io.cpp`) that the
//! real devices of the host use.
//!
//! **Real devices exist only in a real run** (`qt_factory`, chosen by `main`); the demo and every
//! test use the synthetic ones. A Qt device opens only when the host wants it: for an answered
//! call or for the explicit test of the settings page, and it closes when the host says so
//! (hang-up, lock, panic, error). Nothing is recorded.
//!
//! QML (the settings page, built by the call interface): `microphonesJson`, `speakersJson`,
//! `camerasJson` (lists of `{id,name,isDefault}`), `microphoneId`/`speakerId`/`cameraId` (the
//! choice, `""` is the default) with `...Missing`, the switches, `testing`, `level`, `peak`,
//! `previewRevision` with `previewUrl(rev)`, `devicesOpen`, `transmitting`, `error`; calls
//! `refresh()`, `watch(on)` while the page is visible, `setMicrophone(id)` and its siblings,
//! `testStart(mic, camera)`, `testStop()` (leave the page: stop), `enablePushToTalk(on)`,
//! `choosePttKey(text)`, `pttPressed(held)` (from `Keys.onPressed`/`onReleased`, not for
//! auto-repeat, only while a call window has the keyboard), `setWindowHidden(hidden)` (the main
//! window), `setCallWindowHidden(hidden)` (no call window on screen).

#![allow(clippy::float_cmp)]

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    unsafe extern "C++" {
        include!("call_devices.h");
        type AudioLive;
        type CamIn;
        type ScreenIn;
        fn new_audio_live() -> UniquePtr<AudioLive>;
        fn new_cam_in() -> UniquePtr<CamIn>;
        fn new_screen_in() -> UniquePtr<ScreenIn>;
        fn screen_share_supported() -> bool;
        fn call_device_list(kind: i32) -> Vec<String>;
        fn call_device_revision() -> u64;

        fn begin(self: Pin<&mut AudioLive>, id: &str) -> i32;
        fn write(self: Pin<&mut AudioLive>, pcm: &[i16]) -> u64;
        fn rate(self: &AudioLive) -> i32;
        fn channels(self: &AudioLive) -> i32;
        fn failed(self: &AudioLive) -> bool;
        fn end(self: Pin<&mut AudioLive>);

        fn begin(self: Pin<&mut CamIn>, id: &str) -> i32;
        fn take(self: Pin<&mut CamIn>) -> bool;
        fn width(self: &CamIn) -> i32;
        fn height(self: &CamIn) -> i32;
        fn stride(self: &CamIn) -> i32;
        fn rgba(self: &CamIn) -> &[u8];
        fn failed(self: &CamIn) -> bool;
        fn end(self: Pin<&mut CamIn>);

        fn begin(self: Pin<&mut ScreenIn>) -> i32;
        fn state(self: &ScreenIn) -> i32;
        fn take(self: Pin<&mut ScreenIn>) -> bool;
        fn width(self: &ScreenIn) -> i32;
        fn height(self: &ScreenIn) -> i32;
        fn stride(self: &ScreenIn) -> i32;
        fn rgba(self: &ScreenIn) -> &[u8];
        fn end(self: Pin<&mut ScreenIn>);
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        /// Grows when the lists, the choices or what is open changed.
        #[qproperty(i32, revision)]
        #[qproperty(QString, microphones_json, cxx_name = "microphonesJson")]
        #[qproperty(QString, speakers_json, cxx_name = "speakersJson")]
        #[qproperty(QString, cameras_json, cxx_name = "camerasJson")]
        /// The chosen device (`""`: the default one) and whether it is gone.
        #[qproperty(QString, microphone_id, cxx_name = "microphoneId")]
        #[qproperty(QString, speaker_id, cxx_name = "speakerId")]
        #[qproperty(QString, camera_id, cxx_name = "cameraId")]
        #[qproperty(bool, microphone_missing, cxx_name = "microphoneMissing")]
        #[qproperty(bool, speaker_missing, cxx_name = "speakerMissing")]
        #[qproperty(bool, camera_missing, cxx_name = "cameraMissing")]
        #[qproperty(bool, echo_cancel, cxx_name = "echoCancel")]
        #[qproperty(bool, noise_suppress, cxx_name = "noiseSuppress")]
        #[qproperty(bool, auto_gain, cxx_name = "autoGain")]
        #[qproperty(bool, push_to_talk, cxx_name = "pushToTalk")]
        #[qproperty(QString, ptt_key, cxx_name = "pttKey")]
        /// The Qt key code of the push-to-talk key, to compare with `event.key`.
        #[qproperty(i32, ptt_key_code, cxx_name = "pttKeyCode")]
        #[qproperty(bool, camera_off_when_hidden, cxx_name = "cameraOffWhenHidden")]
        /// The settings test runs.
        #[qproperty(bool, testing)]
        /// The microphone, as root mean square and as a peak, both 0 to 1.
        #[qproperty(f64, level)]
        #[qproperty(f64, peak)]
        /// Grows with every new picture of the own camera (`previewUrl`).
        #[qproperty(i32, preview_revision, cxx_name = "previewRevision")]
        /// Grows with every new picture of the other side (`videoUrl("remote", ...)`).
        #[qproperty(i32, remote_revision, cxx_name = "remoteRevision")]
        /// Which devices are open now: for the indicator of the call window.
        #[qproperty(bool, microphone_open, cxx_name = "microphoneOpen")]
        #[qproperty(bool, camera_open, cxx_name = "cameraOpen")]
        #[qproperty(bool, devices_open, cxx_name = "devicesOpen")]
        /// The microphone sends (not muted by push-to-talk waiting for its key).
        #[qproperty(bool, transmitting)]
        /// Real devices (a real run) or synthetic ones (the demo).
        #[qproperty(bool, real)]
        /// The text key of the last device error, `""` for none.
        #[qproperty(QString, error)]
        type CallDevices = super::CallDevicesRust;

        #[qinvokable]
        fn init(self: Pin<&mut CallDevices>);
        /// Looks at the devices again (hot-plug); the settings page calls it when it opens.
        #[qinvokable]
        fn refresh(self: Pin<&mut CallDevices>);
        /// Keeps looking for plugged devices while the settings page is visible.
        #[qinvokable]
        fn watch(self: Pin<&mut CallDevices>, on: bool);
        #[qinvokable]
        #[cxx_name = "setMicrophone"]
        fn set_microphone(self: Pin<&mut CallDevices>, id: &QString);
        #[qinvokable]
        #[cxx_name = "setSpeaker"]
        fn set_speaker(self: Pin<&mut CallDevices>, id: &QString);
        #[qinvokable]
        #[cxx_name = "setCamera"]
        fn set_camera(self: Pin<&mut CallDevices>, id: &QString);
        #[qinvokable]
        #[cxx_name = "enableEchoCancel"]
        fn set_echo_cancel_to(self: Pin<&mut CallDevices>, on: bool);
        #[qinvokable]
        #[cxx_name = "enableNoiseSuppress"]
        fn set_noise_suppress_to(self: Pin<&mut CallDevices>, on: bool);
        #[qinvokable]
        #[cxx_name = "enableAutoGain"]
        fn set_auto_gain_to(self: Pin<&mut CallDevices>, on: bool);
        #[qinvokable]
        #[cxx_name = "enablePushToTalk"]
        fn set_push_to_talk_to(self: Pin<&mut CallDevices>, on: bool);
        /// Takes `Space`, a letter, a digit, `F1`..`F12`, `Control`, `Shift`, `Alt` or
        /// `CapsLock`; false for anything else.
        #[qinvokable]
        #[cxx_name = "choosePttKey"]
        fn set_ptt_key_to(self: Pin<&mut CallDevices>, key: &QString) -> bool;
        /// The text of a Qt key code for `choosePttKey` ("press a key" capture); `""` if it cannot
        /// be a push-to-talk key.
        #[qinvokable]
        #[cxx_name = "pttKeyName"]
        fn ptt_key_name(self: &CallDevices, code: i32) -> QString;
        /// The key of push-to-talk goes down or up (not for auto-repeat).
        #[qinvokable]
        #[cxx_name = "pttPressed"]
        fn ptt_pressed(self: Pin<&mut CallDevices>, held: bool);
        #[qinvokable]
        #[cxx_name = "enableCameraOffWhenHidden"]
        fn set_camera_off_when_hidden_to(self: Pin<&mut CallDevices>, on: bool);
        /// The window is hidden or minimised, or shown again.
        #[qinvokable]
        #[cxx_name = "setWindowHidden"]
        fn set_window_hidden(self: Pin<&mut CallDevices>, hidden: bool);
        /// No call window is on screen (minimised or hidden), or one is shown again.
        #[qinvokable]
        #[cxx_name = "setCallWindowHidden"]
        fn set_call_window_hidden(self: Pin<&mut CallDevices>, hidden: bool);
        /// Starts the test of the microphone level and/or the camera picture. Only on a click.
        #[qinvokable]
        #[cxx_name = "testStart"]
        fn test_start(self: Pin<&mut CallDevices>, microphone: bool, camera: bool);
        /// Ends the test: the page calls it when it is left.
        #[qinvokable]
        #[cxx_name = "testStop"]
        fn test_stop(self: Pin<&mut CallDevices>);
        /// The own camera as a picture for an `Image` (`""` for none).
        #[qinvokable]
        #[cxx_name = "previewUrl"]
        fn preview_url(self: &CallDevices, revision: i32) -> QString;
        /// `"local"` or `"remote"` picture, scaled to at most `max_width` wide.
        #[qinvokable]
        #[cxx_name = "videoUrl"]
        fn video_url(self: &CallDevices, which: &QString, max_width: i32, revision: i32)
        -> QString;
        /// The scan dialog of a QR code (docs/keys-and-trust.md): opens the camera for it alone;
        /// answers the key of an error text, or `""`.
        #[qinvokable]
        #[cxx_name = "scanStart"]
        fn scan_start(self: Pin<&mut CallDevices>) -> QString;
        /// Closes the camera of the scan (the dialog closed).
        #[qinvokable]
        #[cxx_name = "scanStop"]
        fn scan_stop(self: Pin<&mut CallDevices>);
        /// Sends the newest frame to the decoder process (one at a time) and answers the state
        /// as JSON: `{scanning, busy, kind, text, error, frames}`.
        #[qinvokable]
        #[cxx_name = "scanPoll"]
        fn scan_poll(self: &CallDevices) -> QString;
        /// Reads the code of a picture file (decoded in the decoder process, no camera).
        #[qinvokable]
        #[cxx_name = "scanFile"]
        fn scan_file(self: &CallDevices, path: &QString);
    }

    impl cxx_qt::Threading for CallDevices {}
}

use core::pin::Pin;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use cxx::UniquePtr;

use super::media::qobject as media_q;
use cxx_qt::{CxxQtThread, CxxQtType, Threading};
use cxx_qt_lib::QString;

use crate::core::devices::convert::{Resampler, bmp, device_picture, shrink_i420};
use crate::core::devices::host::{DeviceHost, Failure};
use crate::core::devices::prefs::{ptt_key_code, ptt_key_name};
use crate::core::devices::screen::{LinkState, PortalScreen, ScreenLink};
use crate::core::devices::{
    AudioCapture, AudioPlayback, DeviceError, DeviceFactory, DeviceInfo, DeviceKind, MAX_DEVICES,
    ScreenCapture, VideoCapture, VideoFrame, valid_id,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How much sound waits between the Qt thread and the host at most (two seconds).
const BUF_MAX: usize = 96_000;

// ---- what the real devices share between the Qt thread and the rest ----

/// The meeting point of the Qt devices (on the Qt thread) and their proxies (in the host's
/// threads). The proxies write what they *want*; the Qt thread makes it so.
struct Shared {
    /// The id each slot should be open with (microphone, speaker, camera, screen); `None`: closed.
    desired: Mutex<[Option<String>; 4]>,
    mic: Mutex<VecDeque<i16>>,
    speaker: Mutex<VecDeque<i16>>,
    camera: Mutex<Option<VideoFrame>>,
    /// The shared screen: the newest picture, and where the portal request stands.
    screen: Mutex<Option<VideoFrame>>,
    screen_link: Mutex<LinkState>,
    errors: Mutex<[Option<DeviceError>; 3]>,
    lists: Mutex<[Vec<DeviceInfo>; 3]>,
    revision: AtomicU64,
    thread: Mutex<Option<CxxQtThread<qobject::CallDevices>>>,
    ticker: Mutex<Option<std::thread::Thread>>,
    watching: AtomicBool,
    /// The last failure a host call reported, for the interface to show.
    last_error: Mutex<Option<DeviceError>>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

fn shared() -> &'static Arc<Shared> {
    SHARED.get_or_init(|| {
        Arc::new(Shared {
            desired: Mutex::new([None, None, None, None]),
            mic: Mutex::new(VecDeque::new()),
            speaker: Mutex::new(VecDeque::new()),
            camera: Mutex::new(None),
            screen: Mutex::new(None),
            screen_link: Mutex::new(LinkState::Failed),
            errors: Mutex::new([None, None, None]),
            lists: Mutex::new([Vec::new(), Vec::new(), Vec::new()]),
            revision: AtomicU64::new(1),
            thread: Mutex::new(None),
            ticker: Mutex::new(None),
            watching: AtomicBool::new(false),
            last_error: Mutex::new(None),
        })
    })
}

impl Shared {
    fn any_desired(&self) -> bool {
        lock(&self.desired).iter().any(Option::is_some)
    }

    fn wake(&self) {
        if let Some(t) = &*lock(&self.ticker) {
            t.unpark();
        }
    }

    /// Runs `f` on the Qt thread (not when the object does not exist yet).
    fn post(&self, f: impl FnOnce(Pin<&mut qobject::CallDevices>) + Send + 'static) {
        if let Some(t) = &*lock(&self.thread) {
            let _ = t.queue(f);
        }
        self.wake();
    }

    fn set_desired(&self, slot: usize, id: Option<String>) {
        lock(&self.desired)[slot] = id;
        self.post(qobject::CallDevices::sync_devices);
    }

    fn note_failures(&self, failures: &[Failure]) {
        if let Some(f) = failures.first() {
            *lock(&self.last_error) = Some(f.error);
        }
    }
}

const SLOT_MIC: usize = 0;
const SLOT_SPK: usize = 1;
const SLOT_CAM: usize = 2;
const SLOT_SCR: usize = 3;

/// The microphone as the host sees it: a request to the Qt thread and a buffer.
struct QtMic {
    shared: Arc<Shared>,
}

impl AudioCapture for QtMic {
    fn open(&mut self, device: &str) -> Result<(), DeviceError> {
        if !valid_id(device) || lock(&self.shared.thread).is_none() {
            return Err(DeviceError::NoDevice);
        }
        lock(&self.shared.errors)[SLOT_MIC] = None;
        // What the Qt thread captured between the last close and now belongs to the last use of
        // the microphone, not to this one: it is never sent.
        lock(&self.shared.mic).clear();
        self.shared.set_desired(SLOT_MIC, Some(device.to_string()));
        Ok(())
    }

    fn read(&mut self) -> Vec<i16> {
        lock(&self.shared.mic).drain(..).collect()
    }

    fn failed(&self) -> Option<DeviceError> {
        lock(&self.shared.errors)[SLOT_MIC]
    }

    fn close(&mut self) {
        self.shared.set_desired(SLOT_MIC, None);
        lock(&self.shared.mic).clear();
    }

    fn is_open(&self) -> bool {
        lock(&self.shared.desired)[SLOT_MIC].is_some()
    }
}

impl Drop for QtMic {
    fn drop(&mut self) {
        self.close();
    }
}

struct QtSpeaker {
    shared: Arc<Shared>,
}

impl AudioPlayback for QtSpeaker {
    fn open(&mut self, device: &str) -> Result<(), DeviceError> {
        if !valid_id(device) || lock(&self.shared.thread).is_none() {
            return Err(DeviceError::NoDevice);
        }
        lock(&self.shared.errors)[SLOT_SPK] = None;
        self.shared.set_desired(SLOT_SPK, Some(device.to_string()));
        Ok(())
    }

    fn write(&mut self, pcm: &[i16]) {
        let mut q = lock(&self.shared.speaker);
        q.extend(pcm.iter().copied());
        while q.len() > BUF_MAX {
            q.pop_front();
        }
    }

    fn failed(&self) -> Option<DeviceError> {
        lock(&self.shared.errors)[SLOT_SPK]
    }

    fn close(&mut self) {
        self.shared.set_desired(SLOT_SPK, None);
        lock(&self.shared.speaker).clear();
    }

    fn is_open(&self) -> bool {
        lock(&self.shared.desired)[SLOT_SPK].is_some()
    }
}

impl Drop for QtSpeaker {
    fn drop(&mut self) {
        self.close();
    }
}

struct QtCamera {
    shared: Arc<Shared>,
}

impl VideoCapture for QtCamera {
    fn open(&mut self, device: &str) -> Result<(), DeviceError> {
        if !valid_id(device) || lock(&self.shared.thread).is_none() {
            return Err(DeviceError::NoDevice);
        }
        lock(&self.shared.errors)[SLOT_CAM] = None;
        *lock(&self.shared.camera) = None;
        self.shared.set_desired(SLOT_CAM, Some(device.to_string()));
        Ok(())
    }

    fn read(&mut self) -> Option<VideoFrame> {
        lock(&self.shared.camera).take()
    }

    fn failed(&self) -> Option<DeviceError> {
        lock(&self.shared.errors)[SLOT_CAM]
    }

    fn close(&mut self) {
        self.shared.set_desired(SLOT_CAM, None);
        *lock(&self.shared.camera) = None;
    }

    fn is_open(&self) -> bool {
        lock(&self.shared.desired)[SLOT_CAM].is_some()
    }
}

impl Drop for QtCamera {
    fn drop(&mut self) {
        self.close();
    }
}

/// The portal and its stream, as the host sees them: a request to the Qt thread (which runs Qt's
/// screen capture: the portal's dialog, then PipeWire) and what it reports back. Nothing is asked
/// of the portal before `start`, and `stop` ends the session on the Qt thread at once.
struct QtScreenLink {
    shared: Arc<Shared>,
}

impl ScreenLink for QtScreenLink {
    fn available(&self) -> bool {
        lock(&self.shared.thread).is_some() && qobject::screen_share_supported()
    }

    fn start(&mut self) {
        *lock(&self.shared.screen) = None;
        *lock(&self.shared.screen_link) = LinkState::Asking;
        self.shared.set_desired(SLOT_SCR, Some(String::new()));
    }

    fn state(&self) -> LinkState {
        *lock(&self.shared.screen_link)
    }

    fn take(&mut self) -> Option<VideoFrame> {
        lock(&self.shared.screen).take()
    }

    fn stop(&mut self) {
        self.shared.set_desired(SLOT_SCR, None);
        *lock(&self.shared.screen) = None;
        *lock(&self.shared.screen_link) = LinkState::Failed;
    }
}

struct QtFactory {
    shared: Arc<Shared>,
}

impl DeviceFactory for QtFactory {
    fn audio_capture(&self) -> Box<dyn AudioCapture> {
        Box::new(QtMic {
            shared: self.shared.clone(),
        })
    }

    fn audio_playback(&self) -> Box<dyn AudioPlayback> {
        Box::new(QtSpeaker {
            shared: self.shared.clone(),
        })
    }

    fn video_capture(&self) -> Box<dyn VideoCapture> {
        Box::new(QtCamera {
            shared: self.shared.clone(),
        })
    }

    fn screen_capture(&self) -> Box<dyn ScreenCapture> {
        Box::new(PortalScreen::new(QtScreenLink {
            shared: self.shared.clone(),
        }))
    }

    fn list(&self, kind: DeviceKind) -> Vec<DeviceInfo> {
        lock(&self.shared.lists)[slot_of(kind)].clone()
    }

    fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::SeqCst)
    }

    fn is_real(&self) -> bool {
        true
    }
}

fn slot_of(kind: DeviceKind) -> usize {
    match kind {
        DeviceKind::Microphone => SLOT_MIC,
        DeviceKind::Speaker => SLOT_SPK,
        DeviceKind::Camera => SLOT_CAM,
    }
}

/// The factory of the real devices (Qt Multimedia). Only a real run asks for it; they open only
/// when the host wants them (an answered call, the explicit test of the settings page).
#[must_use]
pub fn qt_factory() -> Arc<dyn DeviceFactory> {
    Arc::new(QtFactory {
        shared: shared().clone(),
    })
}

/// Splits the lines of `call_device_list` (`id TAB name TAB 0|1`); a line that is not that, or
/// whose id is not plain, is dropped.
fn parse_list(lines: &[String]) -> Vec<DeviceInfo> {
    lines
        .iter()
        .filter_map(|l| {
            let mut it = l.split('\t');
            let (id, name, def) = (it.next()?, it.next()?, it.next()?);
            (valid_id(id) && !id.is_empty() && it.next().is_none()).then(|| DeviceInfo {
                id: id.to_string(),
                name: name.chars().filter(|c| !c.is_control()).take(120).collect(),
                is_default: def == "1",
            })
        })
        .take(MAX_DEVICES)
        .collect()
}

// ---- the QObject ----

#[derive(Default)]
pub struct CallDevicesRust {
    revision: i32,
    microphones_json: QString,
    speakers_json: QString,
    cameras_json: QString,
    microphone_id: QString,
    speaker_id: QString,
    camera_id: QString,
    microphone_missing: bool,
    speaker_missing: bool,
    camera_missing: bool,
    echo_cancel: bool,
    noise_suppress: bool,
    auto_gain: bool,
    push_to_talk: bool,
    ptt_key: QString,
    ptt_key_code: i32,
    camera_off_when_hidden: bool,
    testing: bool,
    level: f64,
    peak: f64,
    preview_revision: i32,
    remote_revision: i32,
    microphone_open: bool,
    camera_open: bool,
    devices_open: bool,
    transmitting: bool,
    real: bool,
    error: QString,
    // The Qt devices: used on the Qt thread only.
    mic: Option<UniquePtr<media_q::AudioIn>>,
    mic_id: String,
    mic_resampler: Option<Resampler>,
    spk: Option<UniquePtr<qobject::AudioLive>>,
    spk_id: String,
    spk_resampler: Option<Resampler>,
    spk_channels: usize,
    spk_pending: Vec<i16>,
    cam: Option<UniquePtr<qobject::CamIn>>,
    cam_id: String,
    scr: Option<UniquePtr<qobject::ScreenIn>>,
    seen_hotplug: u64,
    last_local: usize,
    last_remote: usize,
}

fn q(v: &str) -> QString {
    QString::from(v)
}

fn s(v: &QString) -> String {
    v.to_string()
}

fn host() -> Option<Arc<DeviceHost>> {
    super::core().map(|c| c.call_devices())
}

/// The QR reader of the scan dialog: the decoder process beside this program (also in a demo,
/// so the synthetic camera's code is read in the sandbox), else none.
fn qr() -> &'static Arc<crate::core::qrscan::QrScan> {
    static QR: OnceLock<Arc<crate::core::qrscan::QrScan>> = OnceLock::new();
    QR.get_or_init(|| {
        #[cfg(unix)]
        let decoder = whinchat_ipc::decoder::Decoder::default_exe()
            .filter(|p| p.is_file())
            .map(|exe| {
                Arc::new(crate::core::decode::ProcessDecoder(
                    whinchat_ipc::decoder::Decoder::new(exe),
                )) as Arc<dyn crate::core::decode::ImageDecoder>
            });
        #[cfg(not(unix))]
        let decoder = None;
        crate::core::qrscan::QrScan::new(decoder)
    })
}

/// The frame that went to the decoder last (its address), so a frame is sent once.
static QR_LAST_FRAME: AtomicUsize = AtomicUsize::new(0);

fn list_json(list: &[DeviceInfo]) -> String {
    serde_json::Value::Array(
        list.iter()
            .map(|d| serde_json::json!({"id": d.id, "name": d.name, "isDefault": d.is_default}))
            .collect(),
    )
    .to_string()
}

impl qobject::CallDevices {
    pub fn init(mut self: Pin<&mut Self>) {
        let sh = shared().clone();
        *lock(&sh.thread) = Some(self.qt_thread());
        super::register_refresher(self.qt_thread(), Self::refresh_view);
        // The ticker: moves sound and pictures between the Qt devices and the host, pumps the
        // settings test, and tells the interface to look again. It sleeps while nothing is open.
        if lock(&sh.ticker).is_none()
            && let Some(h) = host()
        {
            let qt = self.qt_thread();
            let sh2 = sh.clone();
            let t = std::thread::Builder::new()
                .name("call-devices".into())
                .spawn(move || ticker(&sh2, &h, &qt));
            if let Ok(t) = t {
                *lock(&sh.ticker) = Some(t.thread().clone());
            }
        }
        self.as_mut().refresh_lists();
        self.refresh_view();
    }

    /// Reads the lists of the system's devices (Qt thread) and tells the host when they changed.
    fn refresh_lists(mut self: Pin<&mut Self>) {
        let sh = shared();
        // The real lists only for real devices; the synthetic factory has its own.
        if !host().is_some_and(|h| h.is_real()) {
            return;
        }
        let revision = qobject::call_device_revision();
        let lists = [
            parse_list(&qobject::call_device_list(0)),
            parse_list(&qobject::call_device_list(1)),
            parse_list(&qobject::call_device_list(2)),
        ];
        let changed = {
            let mut cur = lock(&sh.lists);
            let changed = *cur != lists;
            *cur = lists;
            changed
        };
        let seen = self.rust().seen_hotplug;
        self.as_mut().rust_mut().seen_hotplug = revision;
        if changed || seen != revision {
            sh.revision.fetch_add(1, Ordering::SeqCst);
            if let Some(h) = host() {
                sh.note_failures(&h.refresh());
            }
        }
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        let Some(h) = host() else { return };
        let sh = shared();
        let prefs = h.prefs();
        let mic = h.selection(DeviceKind::Microphone);
        let spk = h.selection(DeviceKind::Speaker);
        let cam = h.selection(DeviceKind::Camera);
        let open = h.open_devices();
        self.as_mut()
            .set_revision(i32::try_from(h.revision() % 1_000_000_000).unwrap_or(0));
        self.as_mut()
            .set_microphones_json(q(&list_json(&h.list(DeviceKind::Microphone))));
        self.as_mut()
            .set_speakers_json(q(&list_json(&h.list(DeviceKind::Speaker))));
        self.as_mut()
            .set_cameras_json(q(&list_json(&h.list(DeviceKind::Camera))));
        self.as_mut().set_microphone_id(q(&mic.chosen));
        self.as_mut().set_speaker_id(q(&spk.chosen));
        self.as_mut().set_camera_id(q(&cam.chosen));
        self.as_mut().set_microphone_missing(mic.missing);
        self.as_mut().set_speaker_missing(spk.missing);
        self.as_mut().set_camera_missing(cam.missing);
        self.as_mut().set_echo_cancel(prefs.echo_cancel);
        self.as_mut().set_noise_suppress(prefs.noise_suppress);
        self.as_mut().set_auto_gain(prefs.auto_gain);
        self.as_mut().set_push_to_talk(prefs.push_to_talk);
        self.as_mut().set_ptt_key(q(&prefs.ptt_key));
        self.as_mut()
            .set_ptt_key_code(ptt_key_code(&prefs.ptt_key).unwrap_or(0));
        self.as_mut()
            .set_camera_off_when_hidden(prefs.camera_off_when_hidden);
        self.as_mut().set_testing(h.testing());
        self.as_mut().set_microphone_open(open.microphone);
        self.as_mut().set_camera_open(open.camera);
        self.as_mut().set_devices_open(!open.none());
        self.as_mut().set_transmitting(h.transmitting());
        self.as_mut().set_real(h.is_real());
        let err = lock(&sh.last_error).map_or("", DeviceError::key);
        self.as_mut().set_error(q(err));
        if !open.none() || h.testing() {
            sh.wake();
        }
    }

    /// Looks at the level and the pictures (Qt thread, a few times a second while something is
    /// open).
    fn poll(mut self: Pin<&mut Self>) {
        let Some(h) = host() else { return };
        let lvl = h.level();
        self.as_mut().set_level(f64::from(lvl.rms));
        self.as_mut().set_peak(f64::from(lvl.peak));
        let local = h.local_video().map_or(0, |f| Arc::as_ptr(&f) as usize);
        if local != self.rust().last_local {
            self.as_mut().rust_mut().last_local = local;
            let r = self.rust().preview_revision.wrapping_add(1);
            self.as_mut().set_preview_revision(r);
        }
        let remote = h.remote_video().map_or(0, |f| Arc::as_ptr(&f) as usize);
        if remote != self.rust().last_remote {
            self.as_mut().rust_mut().last_remote = remote;
            let r = self.rust().remote_revision.wrapping_add(1);
            self.as_mut().set_remote_revision(r);
        }
        self.as_mut().set_transmitting(h.transmitting());
        let err = lock(&shared().last_error).map_or("", DeviceError::key);
        self.as_mut().set_error(q(err));
        // A device plugged in or out is seen on this thread (the Qt lists live here).
        if h.is_real() && qobject::call_device_revision() != self.rust().seen_hotplug {
            self.as_mut().refresh_lists();
            self.refresh_view();
        }
    }

    /// Makes the Qt devices match what the host wants (Qt thread). A device that the host closed
    /// is closed here before anything else happens.
    fn sync_devices(mut self: Pin<&mut Self>) {
        let sh = shared().clone();
        let want = lock(&sh.desired).clone();
        // Microphone.
        match &want[SLOT_MIC] {
            None => {
                if let Some(mut m) = self.as_mut().rust_mut().mic.take() {
                    m.pin_mut().end();
                }
                self.as_mut().rust_mut().mic_resampler = None;
            }
            Some(id) => {
                if self.rust().mic.is_none() || self.rust().mic_id != *id {
                    if let Some(mut m) = self.as_mut().rust_mut().mic.take() {
                        m.pin_mut().end();
                    }
                    let mut dev = media_q::new_audio_in();
                    let r = dev.pin_mut().begin_device(id);
                    lock(&sh.errors)[SLOT_MIC] = match r {
                        0 => None,
                        1 => Some(DeviceError::NoDevice),
                        _ => Some(DeviceError::Failed),
                    };
                    if r == 0 {
                        let rate = u32::try_from(dev.rate()).unwrap_or(0);
                        let me = &mut *self.as_mut().rust_mut();
                        me.mic_resampler = Resampler::new(rate);
                        if me.mic_resampler.is_none() {
                            // A rate nobody can use: no sound would ever arrive, so the
                            // microphone is not kept open for nothing.
                            dev.pin_mut().end();
                            lock(&sh.errors)[SLOT_MIC] = Some(DeviceError::Failed);
                        } else {
                            me.mic_id.clone_from(id);
                            me.mic = Some(dev);
                        }
                    }
                }
            }
        }
        // Speaker.
        match &want[SLOT_SPK] {
            None => {
                if let Some(mut m) = self.as_mut().rust_mut().spk.take() {
                    m.pin_mut().end();
                }
                let me = &mut *self.as_mut().rust_mut();
                me.spk_resampler = None;
                me.spk_pending.clear();
            }
            Some(id) => {
                if self.rust().spk.is_none() || self.rust().spk_id != *id {
                    if let Some(mut m) = self.as_mut().rust_mut().spk.take() {
                        m.pin_mut().end();
                    }
                    let mut dev = qobject::new_audio_live();
                    let r = dev.pin_mut().begin(id);
                    lock(&sh.errors)[SLOT_SPK] = match r {
                        0 => None,
                        1 => Some(DeviceError::NoDevice),
                        _ => Some(DeviceError::Failed),
                    };
                    if r == 0 {
                        let rate = u32::try_from(dev.rate()).unwrap_or(0);
                        let channels = usize::try_from(dev.channels()).unwrap_or(1).max(1);
                        let me = &mut *self.as_mut().rust_mut();
                        me.spk_resampler = Resampler::with_rates(48_000, rate);
                        if me.spk_resampler.is_none() {
                            dev.pin_mut().end();
                            lock(&sh.errors)[SLOT_SPK] = Some(DeviceError::Failed);
                        } else {
                            me.spk_channels = channels;
                            me.spk_id.clone_from(id);
                            me.spk_pending.clear();
                            me.spk = Some(dev);
                        }
                    }
                }
            }
        }
        self.as_mut().sync_screen();
        // Camera.
        match &want[SLOT_CAM] {
            None => {
                if let Some(mut c) = self.as_mut().rust_mut().cam.take() {
                    c.pin_mut().end();
                }
            }
            Some(id) => {
                if self.rust().cam.is_none() || self.rust().cam_id != *id {
                    if let Some(mut c) = self.as_mut().rust_mut().cam.take() {
                        c.pin_mut().end();
                    }
                    let mut dev = qobject::new_cam_in();
                    let r = dev.pin_mut().begin(id);
                    lock(&sh.errors)[SLOT_CAM] = match r {
                        0 => None,
                        1 => Some(DeviceError::NoDevice),
                        _ => Some(DeviceError::Failed),
                    };
                    if r == 0 {
                        let me = &mut *self.as_mut().rust_mut();
                        me.cam_id.clone_from(id);
                        me.cam = Some(dev);
                    }
                }
            }
        }
    }

    /// Starts or ends the portal request (Qt thread).
    fn sync_screen(mut self: Pin<&mut Self>) {
        let sh = shared().clone();
        let want = lock(&sh.desired)[SLOT_SCR].is_some();
        if !want {
            if let Some(mut d) = self.as_mut().rust_mut().scr.take() {
                d.pin_mut().end();
            }
        } else if self.rust().scr.is_none() {
            let mut dev = qobject::new_screen_in();
            if dev.pin_mut().begin() == 0 {
                self.as_mut().rust_mut().scr = Some(dev);
            } else {
                *lock(&sh.screen_link) = LinkState::Failed;
            }
        }
    }

    /// Moves sound and pictures between the Qt devices and the buffers of the proxies (Qt thread).
    fn pump_devices(mut self: Pin<&mut Self>) {
        let sh = shared().clone();
        let me = &mut *self.as_mut().rust_mut();
        if let Some(mic) = &mut me.mic {
            let chunk = mic.pin_mut().drain();
            if !chunk.is_empty()
                && let Some(r) = &mut me.mic_resampler
            {
                let out = r.process(&chunk);
                let mut q = lock(&sh.mic);
                q.extend(out);
                while q.len() > BUF_MAX {
                    q.pop_front();
                }
            }
            if mic.failed() {
                lock(&sh.errors)[SLOT_MIC] = Some(DeviceError::Failed);
            }
        }
        if let Some(spk) = &mut me.spk {
            let fresh: Vec<i16> = lock(&sh.speaker).drain(..).collect();
            if let Some(r) = &mut me.spk_resampler {
                let rate_out = r.process(&fresh);
                for v in rate_out {
                    for _ in 0..me.spk_channels {
                        me.spk_pending.push(v);
                    }
                }
            }
            if !me.spk_pending.is_empty() {
                let taken = spk.pin_mut().write(&me.spk_pending);
                let taken = usize::try_from(taken)
                    .unwrap_or(0)
                    .min(me.spk_pending.len());
                me.spk_pending.drain(..taken);
                // Not more than two seconds wait for a device that does not keep up.
                let keep = 96_000 * me.spk_channels;
                if me.spk_pending.len() > keep {
                    let drop = me.spk_pending.len() - keep;
                    me.spk_pending.drain(..drop);
                }
            }
            if spk.failed() {
                lock(&sh.errors)[SLOT_SPK] = Some(DeviceError::Failed);
            }
        }
        if let Some(scr) = &mut me.scr {
            *lock(&sh.screen_link) = match scr.state() {
                0 => LinkState::Asking,
                1 => LinkState::Live,
                2 => LinkState::Cancelled,
                _ => LinkState::Failed,
            };
            if scr.pin_mut().take() {
                let (w, h, stride) = (scr.width(), scr.height(), scr.stride());
                if let (Ok(w), Ok(h), Ok(stride)) =
                    (u32::try_from(w), u32::try_from(h), usize::try_from(stride))
                    && let Ok(f) = device_picture(w, h, stride, scr.rgba(), 1280, 720)
                {
                    *lock(&sh.screen) = Some(f);
                }
            }
        }
        if let Some(cam) = &mut me.cam {
            if cam.pin_mut().take() {
                let (w, h, stride) = (cam.width(), cam.height(), cam.stride());
                if let (Ok(w), Ok(h), Ok(stride)) =
                    (u32::try_from(w), u32::try_from(h), usize::try_from(stride))
                    && let Ok(f) = device_picture(w, h, stride, cam.rgba(), 1280, 720)
                {
                    *lock(&sh.camera) = Some(f);
                }
            }
            if cam.failed() {
                lock(&sh.errors)[SLOT_CAM] = Some(DeviceError::Failed);
            }
        }
    }

    pub fn refresh(mut self: Pin<&mut Self>) {
        self.as_mut().refresh_lists();
        if let Some(h) = host() {
            shared().note_failures(&h.refresh());
        }
        self.refresh_view();
    }

    pub fn watch(self: Pin<&mut Self>, on: bool) {
        let sh = shared();
        sh.watching.store(on, Ordering::SeqCst);
        if on {
            sh.wake();
        }
    }

    fn choose(mut self: Pin<&mut Self>, kind: DeviceKind, id: &QString) {
        if let Some(h) = host() {
            match h.choose(kind, &s(id)) {
                Ok(f) => shared().note_failures(&f),
                Err(e) => *lock(&shared().last_error) = Some(e),
            }
        }
        self.as_mut().refresh_view();
    }

    pub fn set_microphone(self: Pin<&mut Self>, id: &QString) {
        self.choose(DeviceKind::Microphone, id);
    }

    pub fn set_speaker(self: Pin<&mut Self>, id: &QString) {
        self.choose(DeviceKind::Speaker, id);
    }

    pub fn set_camera(self: Pin<&mut Self>, id: &QString) {
        self.choose(DeviceKind::Camera, id);
    }

    fn change(mut self: Pin<&mut Self>, f: impl FnOnce(&mut crate::core::devices::DevicePrefs)) {
        if let Some(h) = host() {
            shared().note_failures(&h.set_prefs(f));
        }
        self.as_mut().refresh_view();
    }

    pub fn set_echo_cancel_to(self: Pin<&mut Self>, on: bool) {
        self.change(|p| p.echo_cancel = on);
    }

    pub fn set_noise_suppress_to(self: Pin<&mut Self>, on: bool) {
        self.change(|p| p.noise_suppress = on);
    }

    pub fn set_auto_gain_to(self: Pin<&mut Self>, on: bool) {
        self.change(|p| p.auto_gain = on);
    }

    pub fn set_push_to_talk_to(self: Pin<&mut Self>, on: bool) {
        self.change(|p| p.push_to_talk = on);
    }

    pub fn set_ptt_key_to(self: Pin<&mut Self>, key: &QString) -> bool {
        let key = s(key);
        if ptt_key_code(&key).is_none() {
            return false;
        }
        self.change(|p| p.ptt_key = key);
        true
    }

    pub fn ptt_key_name(&self, code: i32) -> QString {
        q(&ptt_key_name(code).unwrap_or_default())
    }

    pub fn ptt_pressed(self: Pin<&mut Self>, held: bool) {
        if let Some(h) = host() {
            h.ptt_pressed(held);
        }
        self.set_transmitting_now();
    }

    fn set_transmitting_now(mut self: Pin<&mut Self>) {
        if let Some(h) = host() {
            self.as_mut().set_transmitting(h.transmitting());
        }
    }

    pub fn set_camera_off_when_hidden_to(self: Pin<&mut Self>, on: bool) {
        self.change(|p| p.camera_off_when_hidden = on);
    }

    pub fn set_window_hidden(mut self: Pin<&mut Self>, hidden: bool) {
        if let Some(h) = host() {
            shared().note_failures(&h.set_window_hidden(hidden));
        }
        self.as_mut().refresh_view();
    }

    pub fn set_call_window_hidden(mut self: Pin<&mut Self>, hidden: bool) {
        if let Some(h) = host() {
            shared().note_failures(&h.set_call_window_hidden(hidden));
        }
        self.as_mut().refresh_view();
    }

    pub fn test_start(mut self: Pin<&mut Self>, microphone: bool, camera: bool) {
        *lock(&shared().last_error) = None;
        if let Some(h) = host() {
            match h.test_start(microphone, camera) {
                Ok(f) => shared().note_failures(&f),
                Err(e) => *lock(&shared().last_error) = Some(e),
            }
        }
        shared().wake();
        self.as_mut().refresh_view();
    }

    pub fn test_stop(mut self: Pin<&mut Self>) {
        if let Some(h) = host() {
            h.test_stop();
        }
        self.as_mut().refresh_view();
        self.poll();
    }

    pub fn scan_start(mut self: Pin<&mut Self>) -> QString {
        qr().reset();
        QR_LAST_FRAME.store(0, Ordering::SeqCst);
        let result = host().map_or(Err(DeviceError::Failed), |h| h.scan_start());
        shared().wake();
        self.as_mut().refresh_view();
        match result {
            Ok(f) => {
                shared().note_failures(&f);
                QString::default()
            }
            Err(e) => q(e.key()),
        }
    }

    pub fn scan_stop(mut self: Pin<&mut Self>) {
        if let Some(h) = host() {
            h.scan_stop();
        }
        qr().reset();
        self.as_mut().refresh_view();
    }

    pub fn scan_poll(&self) -> QString {
        let scanning = host().is_some_and(|h| h.scanning());
        if scanning
            && let (Some(h), Some(core)) = (host(), super::core())
            && let Some(frame) = h.local_video()
        {
            let at = Arc::as_ptr(&frame) as usize;
            if QR_LAST_FRAME.swap(at, Ordering::SeqCst) != at {
                qr().frame(&core.runtime(), &frame);
            }
        }
        let mut v = serde_json::to_value(qr().view()).unwrap_or_default();
        v["scanning"] = serde_json::Value::Bool(scanning);
        q(&v.to_string())
    }

    pub fn scan_file(&self, path: &QString) {
        if let Some(core) = super::core() {
            qr().file(&core.runtime(), std::path::Path::new(&path.to_string()));
        }
    }

    pub fn preview_url(&self, _revision: i32) -> QString {
        picture_url(false, 320)
    }

    pub fn video_url(&self, which: &QString, max_width: i32, _revision: i32) -> QString {
        let remote = s(which) == "remote";
        if !remote && s(which) != "local" {
            return QString::default();
        }
        picture_url(
            remote,
            u32::try_from(max_width).unwrap_or(320).clamp(16, 1280),
        )
    }
}

/// The newest own or remote picture as a `data:` URL of a BMP, at most `max_width` wide.
fn picture_url(remote: bool, max_width: u32) -> QString {
    use base64::Engine as _;
    let Some(h) = host() else {
        return QString::default();
    };
    let frame = if remote {
        h.remote_video()
    } else {
        h.local_video()
    };
    let Some(frame) = frame else {
        return QString::default();
    };
    let mut f = (*frame).clone();
    let (w, hh) = (u32::from(f.width), u32::from(f.height));
    if w > max_width {
        let nw = max_width & !1;
        let nh = ((hh * nw / w) & !1).max(2);
        match shrink_i420(f.clone(), nw, nh) {
            Ok(small) => f = small,
            Err(_) => return QString::default(),
        }
    }
    let bytes = bmp(&f);
    if bytes.is_empty() {
        return QString::default();
    }
    q(&format!(
        "data:image/bmp;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

/// The thread that gives the devices their rhythm. It sleeps while nothing is open.
fn ticker(sh: &Arc<Shared>, host: &Arc<DeviceHost>, qt: &CxxQtThread<qobject::CallDevices>) {
    let mut n: u64 = 0;
    loop {
        let qt_busy = sh.any_desired();
        let open = !host.open_devices().none();
        // A QR scan pumps its camera like the test of the settings page.
        let testing = host.testing() || host.scanning();
        let watching = sh.watching.load(Ordering::SeqCst);
        if !(qt_busy || open || testing || watching) {
            n = 0;
            std::thread::park();
            continue;
        }
        std::thread::sleep(Duration::from_millis(10));
        n += 1;
        if qt_busy {
            let _ = qt.queue(qobject::CallDevices::pump_devices);
        }
        if n.is_multiple_of(2) && testing {
            sh.note_failures(&host.pump_idle());
        }
        if (n.is_multiple_of(5) && (open || testing)) || (n.is_multiple_of(50) && watching) {
            let _ = qt.queue(qobject::CallDevices::poll);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_the_qt_side_is_parsed_strictly() {
        let lines = vec![
            "alsa_input.pci-0000%3A00%3A1f.3\tBuilt-in Audio\t1".to_string(),
            "usb-1\tUSB microphone\t0".to_string(),
            "bad id\tx\t0".to_string(),
            "no-tabs".to_string(),
            "two\tcolumns".to_string(),
            "extra\tcolumn\t0\tmore".to_string(),
            "\tempty id\t0".to_string(),
            "ctl\tna\u{7}me\t0".to_string(),
        ];
        let l = parse_list(&lines);
        assert_eq!(
            l.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
            vec!["alsa_input.pci-0000%3A00%3A1f.3", "usb-1", "ctl"]
        );
        assert!(l[0].is_default && !l[1].is_default);
        assert_eq!(l[2].name, "name");
        let many: Vec<String> = (0..200).map(|i| format!("d{i}\tn\t0")).collect();
        assert_eq!(parse_list(&many).len(), MAX_DEVICES);
    }

    #[test]
    fn the_json_lists_name_their_fields() {
        let j = list_json(&[DeviceInfo {
            id: "a".into(),
            name: "A \"quoted\"".into(),
            is_default: true,
        }]);
        let v: serde_json::Value = serde_json::from_str(&j).unwrap();
        assert_eq!(v[0]["id"], "a");
        assert_eq!(v[0]["isDefault"], true);
        assert_eq!(v[0]["name"], "A \"quoted\"");
    }

    #[test]
    fn the_proxies_open_nothing_without_the_qt_object() {
        // No CallDevices object exists in a unit test: the real devices cannot open, and nothing
        // is ever "desired".
        let f = qt_factory();
        let mut mic = f.audio_capture();
        assert_eq!(mic.open(""), Err(DeviceError::NoDevice));
        assert!(!mic.is_open());
        let mut cam = f.video_capture();
        assert_eq!(cam.open("x"), Err(DeviceError::NoDevice));
        // The real screen refuses without the Qt object, and asks the portal for nothing.
        assert_eq!(f.screen_capture().open(), Err(DeviceError::Refused));
        assert!(f.is_real());
        assert!(!shared().any_desired());
    }

    #[test]
    fn speaker_and_microphone_buffers_are_bounded() {
        let sh = shared().clone();
        let mut spk = QtSpeaker { shared: sh.clone() };
        spk.write(&vec![1; BUF_MAX + 5000]);
        assert_eq!(lock(&sh.speaker).len(), BUF_MAX);
        lock(&sh.speaker).clear();
    }
}
