//! Devices that make up their sound and pictures: a tone, silence or noise for the microphone, a
//! moving test pattern for the camera and the screen, a speaker that keeps what it was given. They
//! are what every test and `--demo` use; they touch no hardware.
//!
//! [`Probe`] counts what is open, so a test can state "no device is open" (the privacy rule of
//! calls) on the devices themselves, not on the bookkeeping of the host.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use super::{
    AudioCapture, AudioPlayback, DeviceError, DeviceFactory, DeviceInfo, DeviceKind, FRAME_SAMPLES,
    ScreenCapture, Slot, VideoCapture, VideoFrame,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What the synthetic microphone makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// A sine of 440 Hz at about -10 dBFS.
    Tone,
    #[cfg_attr(not(test), allow(dead_code, reason = "tests choose silence"))]
    Silence,
}

/// What the synthetic devices did, for tests.
#[derive(Default)]
pub struct Probe {
    open: [AtomicUsize; 4],
    opened_total: [AtomicUsize; 4],
    #[cfg_attr(not(test), allow(dead_code, reason = "read by tests"))]
    last_id: Mutex<[String; 4]>,
    fail_open: Mutex<[Option<DeviceError>; 4]>,
    broken: Mutex<[Option<DeviceError>; 4]>,
    played: Mutex<Vec<i16>>,
    /// Every sample the speaker was ever given (`played` keeps only the last ten seconds).
    written: AtomicU64,
    signal: Mutex<Option<Signal>>,
}

impl Probe {
    /// How many devices of this slot are open now.
    #[cfg(test)]
    #[must_use]
    pub fn open_now(&self, slot: Slot) -> usize {
        self.open[slot.index()].load(Ordering::SeqCst)
    }

    /// How many times a device of this slot was opened in all.
    #[cfg(test)]
    #[must_use]
    pub fn opened_total(&self, slot: Slot) -> usize {
        self.opened_total[slot.index()].load(Ordering::SeqCst)
    }

    /// Whether any device at all is open.
    #[cfg(test)]
    #[must_use]
    pub fn any_open(&self) -> bool {
        Slot::ALL.iter().any(|s| self.open_now(*s) > 0)
    }

    /// The id the last open of this slot asked for (`""`: the default).
    #[cfg(test)]
    #[must_use]
    pub fn last_id(&self, slot: Slot) -> String {
        lock(&self.last_id)[slot.index()].clone()
    }

    /// The next open of this slot fails with `error` (once).
    #[cfg(test)]
    pub fn fail_next_open(&self, slot: Slot, error: DeviceError) {
        lock(&self.fail_open)[slot.index()] = Some(error);
    }

    /// The open device of this slot reports `error` from now on (or `None`: it works again).
    #[cfg(test)]
    pub fn break_device(&self, slot: Slot, error: Option<DeviceError>) {
        lock(&self.broken)[slot.index()] = error;
    }

    /// What the speaker was given.
    #[cfg(test)]
    #[must_use]
    pub fn played(&self) -> Vec<i16> {
        lock(&self.played).clone()
    }

    /// How many samples the speaker was given in all.
    #[cfg(test)]
    #[must_use]
    pub fn written(&self) -> u64 {
        self.written.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub fn set_signal(&self, signal: Signal) {
        *lock(&self.signal) = Some(signal);
    }

    fn signal(&self) -> Signal {
        (*lock(&self.signal)).unwrap_or(Signal::Tone)
    }

    fn opened(&self, slot: Slot, id: &str) -> Result<(), DeviceError> {
        if let Some(e) = lock(&self.fail_open)[slot.index()].take() {
            return Err(e);
        }
        self.open[slot.index()].fetch_add(1, Ordering::SeqCst);
        self.opened_total[slot.index()].fetch_add(1, Ordering::SeqCst);
        lock(&self.last_id)[slot.index()] = id.to_string();
        Ok(())
    }

    fn closed(&self, slot: Slot) {
        self.open[slot.index()].fetch_sub(1, Ordering::SeqCst);
    }

    fn failure(&self, slot: Slot) -> Option<DeviceError> {
        lock(&self.broken)[slot.index()]
    }
}

/// The synthetic microphone.
struct Mic {
    probe: Arc<Probe>,
    lists: Arc<Lists>,
    open: bool,
    n: u64,
}

impl AudioCapture for Mic {
    fn open(&mut self, device: &str) -> Result<(), DeviceError> {
        if self.open {
            return Ok(());
        }
        self.lists.require(DeviceKind::Microphone, device)?;
        self.probe.opened(Slot::Microphone, device)?;
        self.open = true;
        Ok(())
    }

    fn read(&mut self) -> Vec<i16> {
        if !self.open {
            return Vec::new();
        }
        let tone = self.probe.signal() == Signal::Tone;
        let out = (0..FRAME_SAMPLES as u64)
            .map(|i| {
                if tone {
                    let t = (self.n + i) as f64 / 48_000.0;
                    (10_000.0 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as i16
                } else {
                    0
                }
            })
            .collect();
        self.n += FRAME_SAMPLES as u64;
        out
    }

    fn failed(&self) -> Option<DeviceError> {
        self.open
            .then(|| self.probe.failure(Slot::Microphone))
            .flatten()
    }

    fn close(&mut self) {
        if self.open {
            self.open = false;
            self.probe.closed(Slot::Microphone);
        }
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.close();
    }
}

/// The synthetic speaker: keeps the last ten seconds.
struct Speaker {
    probe: Arc<Probe>,
    lists: Arc<Lists>,
    open: bool,
}

impl AudioPlayback for Speaker {
    fn open(&mut self, device: &str) -> Result<(), DeviceError> {
        if self.open {
            return Ok(());
        }
        self.lists.require(DeviceKind::Speaker, device)?;
        self.probe.opened(Slot::Speaker, device)?;
        self.open = true;
        Ok(())
    }

    fn write(&mut self, pcm: &[i16]) {
        if !self.open {
            return;
        }
        let mut played = lock(&self.probe.played);
        self.probe
            .written
            .fetch_add(pcm.len() as u64, Ordering::SeqCst);
        played.extend_from_slice(pcm);
        let cap = 480_000;
        if played.len() > cap {
            let drop = played.len() - cap;
            played.drain(..drop);
        }
    }

    fn failed(&self) -> Option<DeviceError> {
        self.open
            .then(|| self.probe.failure(Slot::Speaker))
            .flatten()
    }

    fn close(&mut self) {
        if self.open {
            self.open = false;
            self.probe.closed(Slot::Speaker);
        }
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.close();
    }
}

/// A moving test pattern: a grey ramp with a bar that travels, so frames differ.
fn pattern(width: u16, height: u16, n: u64) -> VideoFrame {
    let (w, h) = (usize::from(width), usize::from(height));
    let mut i420 = vec![128_u8; w * h * 3 / 2];
    let bar = (n as usize * 8) % w;
    for y in 0..h {
        for x in 0..w {
            let ramp = 40 + (x * 150 / w) as u8;
            i420[y * w + x] = if x >= bar && x < bar + 16 { 235 } else { ramp };
        }
    }
    VideoFrame {
        width,
        height,
        i420,
    }
}

/// The code the synthetic camera shows while the scan dialog is open: the comparison code of a
/// made-up key (it matches no key of the demo, so the dialog shows its warning).
pub const DEMO_CODE: &str = "whinchat-key:1?fp=0123456789ABCDEF0123456789ABCDEF01234567&uid=Demo%20Bob%20%3Cbob%40example.invalid%3E";

/// A frame with [`DEMO_CODE`] as a QR code, black on white, in the middle.
fn code_frame() -> VideoFrame {
    static FRAME: std::sync::OnceLock<VideoFrame> = std::sync::OnceLock::new();
    FRAME
        .get_or_init(|| {
            let (w, h) = (320_usize, 240_usize);
            let mut i420 = vec![128_u8; w * h * 3 / 2];
            i420[..w * h].fill(235);
            let rows = crate::core::pgp::qr::rows(DEMO_CODE).unwrap_or_default();
            let n = rows.len();
            let scale = (h / (n + 8).max(1)).max(1);
            let (x0, y0) = ((w - n * scale) / 2, (h - n * scale) / 2);
            for (my, row) in rows.iter().enumerate() {
                for (mx, c) in row.chars().enumerate() {
                    if c == '1' {
                        for y in 0..scale {
                            let at = (y0 + my * scale + y) * w + x0 + mx * scale;
                            i420[at..at + scale].fill(16);
                        }
                    }
                }
            }
            VideoFrame {
                width: w as u16,
                height: h as u16,
                i420,
            }
        })
        .clone()
}

/// The synthetic camera.
struct Camera {
    probe: Arc<Probe>,
    lists: Arc<Lists>,
    open: bool,
    n: u64,
    scanning: Arc<AtomicBool>,
}

impl VideoCapture for Camera {
    fn open(&mut self, device: &str) -> Result<(), DeviceError> {
        if self.open {
            return Ok(());
        }
        self.lists.require(DeviceKind::Camera, device)?;
        self.probe.opened(Slot::Camera, device)?;
        self.open = true;
        Ok(())
    }

    fn read(&mut self) -> Option<VideoFrame> {
        if !self.open {
            return None;
        }
        self.n += 1;
        if self.scanning.load(Ordering::SeqCst) {
            return Some(code_frame());
        }
        Some(pattern(320, 180, self.n))
    }

    fn failed(&self) -> Option<DeviceError> {
        self.open
            .then(|| self.probe.failure(Slot::Camera))
            .flatten()
    }

    fn close(&mut self) {
        if self.open {
            self.open = false;
            self.probe.closed(Slot::Camera);
        }
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.close();
    }
}

/// The synthetic screen.
struct Screen {
    probe: Arc<Probe>,
    open: bool,
    n: u64,
}

impl ScreenCapture for Screen {
    fn open(&mut self) -> Result<(), DeviceError> {
        if self.open {
            return Ok(());
        }
        self.probe.opened(Slot::Screen, "")?;
        self.open = true;
        Ok(())
    }

    fn read(&mut self) -> Option<VideoFrame> {
        if !self.open {
            return None;
        }
        self.n += 1;
        Some(pattern(640, 360, self.n))
    }

    fn failed(&self) -> Option<DeviceError> {
        self.open
            .then(|| self.probe.failure(Slot::Screen))
            .flatten()
    }

    fn close(&mut self) {
        if self.open {
            self.open = false;
            self.probe.closed(Slot::Screen);
        }
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.close();
    }
}

/// The lists of devices of the synthetic factory.
struct Lists {
    mics: Mutex<Vec<DeviceInfo>>,
    speakers: Mutex<Vec<DeviceInfo>>,
    cameras: Mutex<Vec<DeviceInfo>>,
    revision: AtomicU64,
}

impl Lists {
    fn of(&self, kind: DeviceKind) -> &Mutex<Vec<DeviceInfo>> {
        match kind {
            DeviceKind::Microphone => &self.mics,
            DeviceKind::Speaker => &self.speakers,
            DeviceKind::Camera => &self.cameras,
        }
    }

    /// An id must be in the list, or empty (the default): as a real system would answer.
    fn require(&self, kind: DeviceKind, id: &str) -> Result<(), DeviceError> {
        let list = lock(self.of(kind));
        if list.is_empty() {
            return Err(DeviceError::NoDevice);
        }
        if id.is_empty() || list.iter().any(|d| d.id == id) {
            Ok(())
        } else {
            Err(DeviceError::NoDevice)
        }
    }
}

fn info(id: &str, name: &str, is_default: bool) -> DeviceInfo {
    DeviceInfo {
        id: id.to_string(),
        name: name.to_string(),
        is_default,
    }
}

/// The factory of synthetic devices.
pub struct SyntheticDevices {
    probe: Arc<Probe>,
    lists: Arc<Lists>,
    scanning: Arc<AtomicBool>,
}

impl Default for SyntheticDevices {
    fn default() -> Self {
        Self::new()
    }
}

impl SyntheticDevices {
    #[must_use]
    pub fn new() -> Self {
        Self {
            probe: Arc::new(Probe::default()),
            lists: Arc::new(Lists {
                mics: Mutex::new(vec![
                    info("synthetic-mic-1", "Synthetic microphone", true),
                    info("synthetic-mic-2", "Synthetic headset microphone", false),
                ]),
                speakers: Mutex::new(vec![
                    info("synthetic-speaker-1", "Synthetic speakers", true),
                    info("synthetic-speaker-2", "Synthetic headphones", false),
                ]),
                cameras: Mutex::new(vec![
                    info("synthetic-camera-1", "Synthetic camera", true),
                    info("synthetic-camera-2", "Synthetic second camera", false),
                ]),
                revision: AtomicU64::new(1),
            }),
            scanning: Arc::new(AtomicBool::new(false)),
        }
    }

    /// What the devices did.
    #[cfg(test)]
    #[must_use]
    pub fn probe(&self) -> Arc<Probe> {
        self.probe.clone()
    }

    /// Plugs a device in (it becomes the default if `is_default`).
    #[cfg(test)]
    pub fn plug(&self, kind: DeviceKind, device: DeviceInfo) {
        let mut list = lock(self.lists.of(kind));
        if device.is_default {
            list.iter_mut().for_each(|d| d.is_default = false);
        }
        list.push(device);
        self.lists.revision.fetch_add(1, Ordering::SeqCst);
    }

    /// Plugs a device out; the first that is left becomes the default if the default went.
    #[cfg(test)]
    pub fn unplug(&self, kind: DeviceKind, id: &str) {
        let mut list = lock(self.lists.of(kind));
        list.retain(|d| d.id != id);
        if !list.is_empty() && !list.iter().any(|d| d.is_default) {
            list[0].is_default = true;
        }
        self.lists.revision.fetch_add(1, Ordering::SeqCst);
    }
}

impl DeviceFactory for SyntheticDevices {
    fn audio_capture(&self) -> Box<dyn AudioCapture> {
        Box::new(Mic {
            probe: self.probe.clone(),
            lists: self.lists.clone(),
            open: false,
            n: 0,
        })
    }

    fn audio_playback(&self) -> Box<dyn AudioPlayback> {
        Box::new(Speaker {
            probe: self.probe.clone(),
            lists: self.lists.clone(),
            open: false,
        })
    }

    fn video_capture(&self) -> Box<dyn VideoCapture> {
        Box::new(Camera {
            probe: self.probe.clone(),
            lists: self.lists.clone(),
            open: false,
            n: 0,
            scanning: self.scanning.clone(),
        })
    }

    fn screen_capture(&self) -> Box<dyn ScreenCapture> {
        Box::new(Screen {
            probe: self.probe.clone(),
            open: false,
            n: 0,
        })
    }

    fn list(&self, kind: DeviceKind) -> Vec<DeviceInfo> {
        lock(self.lists.of(kind)).clone()
    }

    fn revision(&self) -> u64 {
        self.lists.revision.load(Ordering::SeqCst)
    }

    fn is_real(&self) -> bool {
        false
    }

    fn scanning(&self, on: bool) {
        self.scanning.store(on, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_counts_while_it_is_open_and_when_it_is_dropped() {
        let f = SyntheticDevices::new();
        let p = f.probe();
        let mut mic = f.audio_capture();
        assert!(!p.any_open());
        mic.open("").unwrap();
        mic.open("").unwrap(); // a second open changes nothing
        assert_eq!(p.open_now(Slot::Microphone), 1);
        assert_eq!(mic.read().len(), FRAME_SAMPLES);
        drop(mic); // forgotten without a close
        assert!(!p.any_open());
        assert_eq!(p.opened_total(Slot::Microphone), 1);
    }

    #[test]
    fn only_listed_ids_open_and_failures_can_be_forced() {
        let f = SyntheticDevices::new();
        let p = f.probe();
        let mut cam = f.video_capture();
        assert_eq!(cam.open("nope"), Err(DeviceError::NoDevice));
        cam.open("synthetic-camera-2").unwrap();
        assert_eq!(p.last_id(Slot::Camera), "synthetic-camera-2");
        let frame = cam.read().unwrap();
        assert!(frame.is_valid());
        assert_ne!(frame, cam.read().unwrap(), "the pattern moves");
        cam.close();
        p.fail_next_open(Slot::Camera, DeviceError::Failed);
        assert_eq!(cam.open(""), Err(DeviceError::Failed));
        assert!(cam.open("").is_ok(), "the failure was for one try");
        p.break_device(Slot::Camera, Some(DeviceError::Failed));
        assert_eq!(cam.failed(), Some(DeviceError::Failed));
    }

    #[test]
    fn plugging_changes_the_lists_and_the_revision() {
        let f = SyntheticDevices::new();
        let r = f.revision();
        f.plug(
            DeviceKind::Microphone,
            info("usb-1", "USB microphone", true),
        );
        assert!(f.revision() > r);
        let list = f.list(DeviceKind::Microphone);
        assert_eq!(list.iter().filter(|d| d.is_default).count(), 1);
        assert!(list.last().unwrap().is_default);
        f.unplug(DeviceKind::Microphone, "usb-1");
        let list = f.list(DeviceKind::Microphone);
        assert_eq!(list.len(), 2);
        assert!(list[0].is_default);
        for id in ["synthetic-mic-1", "synthetic-mic-2"] {
            f.unplug(DeviceKind::Microphone, id);
        }
        assert_eq!(
            f.audio_capture().open(""),
            Err(DeviceError::NoDevice),
            "no device at all"
        );
    }

    #[test]
    fn the_speaker_keeps_what_it_was_given_and_the_signal_can_be_silent() {
        let f = SyntheticDevices::new();
        let p = f.probe();
        let mut spk = f.audio_playback();
        spk.write(&[1, 2, 3]); // closed: dropped
        assert!(p.played().is_empty());
        spk.open("").unwrap();
        spk.write(&[1, 2, 3]);
        assert_eq!(p.played(), vec![1, 2, 3]);
        let mut mic = f.audio_capture();
        mic.open("").unwrap();
        assert!(mic.read().iter().any(|&s| s != 0));
        p.set_signal(Signal::Silence);
        assert!(mic.read().iter().all(|&s| s == 0));
    }
}
