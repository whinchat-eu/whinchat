//! Sound and picture devices of calls: microphone, speaker, camera and screen, behind traits.
//!
//! Every device sits behind a trait with a synthetic implementation (a tone, silence, a test
//! pattern, a fake screen). All tests and `--demo` use those; no test and no demo run opens a
//! real microphone, camera or screen. The real implementations (Qt Multimedia, `cpp/call_devices.cpp`
//! and `bridge/devices.rs`) are chosen only by the caller of the program (`main.rs`), never here.
//!
//! The [`DeviceHost`] is the one place that opens devices. It does so only for calls that were
//! accepted (the call actor tells it which calls are past answering), and it closes them again
//! when the last such call is over, on lock and panic, on an error, and, for the camera, while the
//! window is hidden (if the person chose that). The settings page may start a *test* of the
//! microphone and the camera (an explicit click, bounded in time); the same rules close it.
//! Nothing here records: frames go on to the call and are dropped.
//!
//! Frames are the ones of the media pipe (`whinchat_media::proto`): mono PCM, signed 16 bit,
//! 48 kHz, 20 ms (960 samples) and I420 pictures within the pipe's limits.
//! See `docs/device-privacy.md` and section 6 of `docs/calls-architecture.md`.

pub mod audioproc;
pub mod convert;
pub mod host;
pub mod prefs;
pub mod ring;
pub mod screen;
pub mod synthetic;

pub use host::{ActiveCall, DeviceHost, Failure, Target};
pub use prefs::DevicePrefs;
pub use synthetic::SyntheticDevices;

use std::sync::Arc;

use whinchat_media::proto::{FrameData, MediaFrame, Track};

/// Samples per second of every audio frame.
pub const SAMPLE_RATE: u32 = 48_000;
/// Samples in one frame of 20 ms.
pub const FRAME_SAMPLES: usize = 960;
/// The longest id of a device that is kept or accepted.
pub const MAX_ID_LEN: usize = 256;
/// The most devices of one kind that are listed.
pub const MAX_DEVICES: usize = 64;

/// What kind of device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    Microphone,
    Speaker,
    Camera,
}

/// The four places a device can be open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Microphone,
    Speaker,
    Camera,
    Screen,
}

impl Slot {
    #[cfg(test)]
    pub const ALL: [Slot; 4] = [Slot::Microphone, Slot::Speaker, Slot::Camera, Slot::Screen];

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// A device in a list. The id is stable (it names the device, not its place in the list) and
/// holds only `A-Za-z0-9%._~-` (the percent encoding of the system's own id); it is no secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Whether `id` can be a device id: empty (the default device) or the safe charset, not too long.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'%' | b'.' | b'_' | b'~' | b'-'))
}

/// Why a device did not open or stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    /// There is none (or the chosen one is gone and there is no default).
    NoDevice,
    /// It exists and does not start, or broke while running.
    Failed,
    /// The lock or the panic lock is on: nothing opens.
    Locked,
    /// This session cannot share the screen safely (no Wayland session, so no portal that asks).
    Refused,
    /// The person closed the system's dialog without choosing a screen or a window.
    Cancelled,
    /// The organisation's policy forbids calls (or video): nothing opens, not even for a test.
    Forbidden,
}

impl DeviceError {
    /// The key of the text the interface shows for it.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::NoDevice => "calldev-error-none",
            Self::Failed => "calldev-error-failed",
            Self::Locked => "calldev-error-locked",
            Self::Refused => "call-screen-refused",
            Self::Cancelled => "call-screen-cancelled",
            Self::Forbidden => "calldev-error-policy",
        }
    }
}

/// A picture: planar YUV 4:2:0, even sides.
#[derive(Clone, PartialEq, Eq)]
pub struct VideoFrame {
    pub width: u16,
    pub height: u16,
    pub i420: Vec<u8>,
}

impl std::fmt::Debug for VideoFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VideoFrame({}x{})", self.width, self.height)
    }
}

impl VideoFrame {
    /// The frame as the media pipe takes it.
    #[must_use]
    pub fn into_media(self, track: Track, pts_us: u64) -> MediaFrame {
        MediaFrame {
            track,
            pts_us,
            data: FrameData::Video {
                width: self.width,
                height: self.height,
                i420: self.i420,
            },
        }
    }

    /// Whether the sides and the length are what the media pipe accepts.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.clone().into_media(Track::Camera, 0).validate().is_ok()
    }
}

/// The microphone: mono PCM at 48 kHz, whatever the device does itself.
pub trait AudioCapture: Send {
    /// Opens the device with this id (`""`: the default one). Real devices may report a failure
    /// later through [`AudioCapture::failed`].
    fn open(&mut self, device: &str) -> Result<(), DeviceError>;
    /// What was captured since the last call (any length, mono, 48 kHz).
    fn read(&mut self) -> Vec<i16>;
    /// The device broke after it was opened.
    fn failed(&self) -> Option<DeviceError> {
        None
    }
    fn close(&mut self);
    fn is_open(&self) -> bool;
}

/// The speaker: mono PCM at 48 kHz.
pub trait AudioPlayback: Send {
    fn open(&mut self, device: &str) -> Result<(), DeviceError>;
    fn write(&mut self, pcm: &[i16]);
    fn failed(&self) -> Option<DeviceError> {
        None
    }
    fn close(&mut self);
    fn is_open(&self) -> bool;
}

/// The camera.
pub trait VideoCapture: Send {
    fn open(&mut self, device: &str) -> Result<(), DeviceError>;
    /// The newest picture since the last call, if there is a new one.
    fn read(&mut self) -> Option<VideoFrame>;
    fn failed(&self) -> Option<DeviceError> {
        None
    }
    fn close(&mut self);
    fn is_open(&self) -> bool;
}

/// Where a screen capture stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenState {
    Closed,
    /// Asked for; the system's dialog is open and the person has not chosen yet. No picture is
    /// taken, nothing is shared.
    Asking,
    /// The person chose; pictures flow.
    Live,
}

/// The screen (a window or a monitor the person picks in the system's own dialog, each time).
/// The real one is [`screen::PortalScreen`] (see `docs/screen-sharing.md`); the synthetic one is
/// live at once.
pub trait ScreenCapture: Send {
    /// Starts the request. A real screen answers `Err(DeviceError::Refused)` where it cannot ask
    /// the person; it is `Asking` until the person chose, and then reads pictures.
    fn open(&mut self) -> Result<(), DeviceError>;
    fn state(&self) -> ScreenState {
        if self.is_open() {
            ScreenState::Live
        } else {
            ScreenState::Closed
        }
    }
    fn read(&mut self) -> Option<VideoFrame>;
    fn failed(&self) -> Option<DeviceError> {
        None
    }
    fn close(&mut self);
    fn is_open(&self) -> bool;
}

/// Makes devices and lists them. Listing opens nothing.
pub trait DeviceFactory: Send + Sync {
    fn audio_capture(&self) -> Box<dyn AudioCapture>;
    fn audio_playback(&self) -> Box<dyn AudioPlayback>;
    fn video_capture(&self) -> Box<dyn VideoCapture>;
    fn screen_capture(&self) -> Box<dyn ScreenCapture>;
    /// The devices of a kind, the default one marked.
    fn list(&self, kind: DeviceKind) -> Vec<DeviceInfo>;
    /// Grows when a device was plugged in or out.
    fn revision(&self) -> u64;
    /// Whether the devices are real (a real run) or synthetic.
    fn is_real(&self) -> bool;
    /// The scan dialog of a QR code opened or closed (the synthetic camera then shows a code).
    fn scanning(&self, _on: bool) {}
}

/// Which devices a core uses. The default is synthetic: nothing real is ever opened unless the
/// program's `main` asks for it.
#[derive(Clone)]
pub struct DevicesConfig {
    pub factory: Arc<dyn DeviceFactory>,
}

impl Default for DevicesConfig {
    fn default() -> Self {
        Self {
            factory: Arc::new(SyntheticDevices::new()),
        }
    }
}

impl std::fmt::Debug for DevicesConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DevicesConfig(real: {})", self.factory.is_real())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_short_and_plain() {
        assert!(valid_id(""));
        assert!(valid_id("alsa_input.pci-0000%3A00%3A1f.3.analog-stereo"));
        assert!(!valid_id("a b"));
        assert!(!valid_id("a/b"));
        assert!(!valid_id("ä"));
        assert!(!valid_id("a\nb"));
        assert!(!valid_id(&"a".repeat(MAX_ID_LEN + 1)));
        assert!(valid_id(&"a".repeat(MAX_ID_LEN)));
    }

    #[test]
    fn video_frames_are_checked_like_the_pipe_does() {
        let ok = VideoFrame {
            width: 32,
            height: 16,
            i420: vec![0; 32 * 16 * 3 / 2],
        };
        assert!(ok.is_valid());
        let odd = VideoFrame {
            width: 33,
            height: 16,
            i420: vec![0; 33 * 16 * 3 / 2],
        };
        assert!(!odd.is_valid());
        let short = VideoFrame {
            width: 32,
            height: 16,
            i420: vec![0; 10],
        };
        assert!(!short.is_valid());
    }
}
