//! The host of the devices: the one place that opens a microphone, a speaker, a camera or a
//! screen.
//!
//! **The rule:** a device is open only while a call that was answered needs it (the call actor
//! hands the host the calls that are past answering, [`DeviceHost::sync_calls`]) or while the
//! person has a *test* running on the settings page (an explicit click; it ends when the page is
//! left, after a time limit, and on lock). Everything else is closed: when the last call ends,
//! on lock and panic ([`DeviceHost::lock_down`], which is synchronous), on any error, and for the
//! camera while the window is hidden if the person chose that. Nothing is recorded: frames go to
//! the call and are gone.
//!
//! The host is synchronous and has no clock of its own: whoever owns the cadence calls
//! [`DeviceHost::pump`] every 20 ms (the call actor during a call, the interface for a test), so
//! tests drive it by hand with synthetic devices.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use whinchat_media::proto::{FrameData, MediaFrame, Track};

use super::audioproc::{AudioProcessor, ProcConfig};
use super::convert::{Framer, level, pcm_from_bytes, pcm_to_bytes};
use super::prefs::DevicePrefs;
use super::ring::Ring;
use super::{
    AudioCapture, AudioPlayback, DeviceError, DeviceFactory, DeviceInfo, DeviceKind, FRAME_SAMPLES,
    ScreenCapture, ScreenState, Slot, VideoCapture, VideoFrame,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How long a test of the settings page may run.
pub const TEST_MAX: Duration = Duration::from_secs(300);
/// The camera of a call sends every this many ticks (25 pictures a second at 20 ms).
const VIDEO_EVERY: u64 = 2;

/// A call that is past answering: it may use the devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveCall {
    /// Names the call; the host does not look at it.
    pub id: String,
    /// The camera is on in this call.
    pub video: bool,
    /// The screen is shared in this call.
    pub screen: bool,
    /// The microphone is muted in this call (nothing of it is sent).
    pub muted: bool,
}

/// Which devices are open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenDevices {
    pub microphone: bool,
    pub speaker: bool,
    pub camera: bool,
    pub screen: bool,
}

impl OpenDevices {
    /// No device is open.
    #[must_use]
    pub fn none(&self) -> bool {
        !(self.microphone || self.speaker || self.camera || self.screen)
    }
}

/// A device that failed to open or broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    pub slot: Slot,
    pub error: DeviceError,
}

impl Failure {
    /// A call cannot go on without it (no sound in or out); a camera or screen only ends video.
    #[must_use]
    pub fn is_fatal_for_calls(&self) -> bool {
        matches!(self.slot, Slot::Microphone | Slot::Speaker)
    }
}

/// What a tick made, and for whom.
#[derive(Debug, Default)]
pub struct Pumped {
    /// Frames of 20 ms of the microphone, cleaned; for the targets with `audio`.
    pub audio: Vec<MediaFrame>,
    pub camera: Option<MediaFrame>,
    pub screen: Option<MediaFrame>,
    pub targets: Vec<Target>,
    pub failures: Vec<Failure>,
}

/// What one call gets of a tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub id: String,
    pub audio: bool,
    pub camera: bool,
    pub screen: bool,
}

/// How loud the microphone is, for the meter: both from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Level {
    pub rms: f32,
    /// The peak, falling slowly.
    pub peak: f32,
}

/// Which of the settings-page tests run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Test {
    mic: bool,
    camera: bool,
    started: Instant,
}

/// The device of a choice, as the settings page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// What the person chose (`""`: the default).
    pub chosen: String,
    /// What is used: the choice, or `""` (the default) when the chosen one is gone.
    pub effective: String,
    /// The chosen device is not there.
    pub missing: bool,
}

struct State {
    factory: Arc<dyn DeviceFactory>,
    prefs: DevicePrefs,
    prefs_path: Option<PathBuf>,
    locked: bool,
    /// The main window is hidden: the settings test ends, a held push-to-talk key is let go.
    hidden: bool,
    /// No call window is on screen: the camera of calls follows the windows that show it.
    call_hidden: bool,
    /// The policy: calls at all, and video (camera and screen) in them. A device that a call or
    /// a test of the settings page needs is not opened where the policy forbids the call.
    calls_ok: bool,
    video_ok: bool,
    calls: Vec<ActiveCall>,
    test: Option<Test>,
    /// The scan dialog of a QR code is open: the camera runs for it alone (core/qrscan.rs).
    scan: bool,
    test_max: Duration,
    mic: Box<dyn AudioCapture>,
    spk: Box<dyn AudioPlayback>,
    cam: Box<dyn VideoCapture>,
    screen: Box<dyn ScreenCapture>,
    /// The ids the open devices were opened with.
    open_ids: [String; 3],
    proc: AudioProcessor,
    framer: Framer,
    audio_sent: u64,
    tick: u64,
    level: Level,
    ptt_held: bool,
    gate_prev: bool,
    seen_revision: u64,
    local_video: Option<Arc<VideoFrame>>,
    remote_video: Option<Arc<VideoFrame>>,
    /// The ring or ringback that plays while no call is answered (`ring.rs`), and how far it is.
    ring: Option<Ring>,
    ring_n: u64,
}

fn proc_config(p: &DevicePrefs) -> ProcConfig {
    ProcConfig {
        echo_cancel: p.echo_cancel,
        noise_suppress: p.noise_suppress,
        auto_gain: p.auto_gain,
    }
}

impl State {
    fn list(&self, kind: DeviceKind) -> Vec<DeviceInfo> {
        let mut l = self.factory.list(kind);
        l.truncate(super::MAX_DEVICES);
        l
    }

    fn wanted_id(&self, kind: DeviceKind) -> &str {
        match kind {
            DeviceKind::Microphone => &self.prefs.microphone,
            DeviceKind::Speaker => &self.prefs.speaker,
            DeviceKind::Camera => &self.prefs.camera,
        }
    }

    fn selection(&self, kind: DeviceKind) -> Selection {
        let chosen = self.wanted_id(kind).to_string();
        let present = chosen.is_empty() || self.list(kind).iter().any(|d| d.id == chosen);
        Selection {
            effective: if present {
                chosen.clone()
            } else {
                String::new()
            },
            missing: !present,
            chosen,
        }
    }

    fn in_call(&self) -> bool {
        !self.calls.is_empty()
    }

    fn want_mic(&self) -> bool {
        self.calls_ok && (self.in_call() || self.test.is_some_and(|t| t.mic))
    }

    fn want_speaker(&self) -> bool {
        self.calls_ok && (self.in_call() || self.ring.is_some())
    }

    /// The ring plays only while no call is answered: a running call has the speaker to itself
    /// (a second call then rings in its window only).
    fn ringing(&self) -> bool {
        self.ring.is_some() && !self.in_call()
    }

    /// A call wants the camera: one has video on and a call window shows it (or the person keeps
    /// the camera on while hidden).
    fn call_camera(&self) -> bool {
        self.calls.iter().any(|c| c.video)
            && !(self.prefs.camera_off_when_hidden && self.call_hidden)
    }

    fn want_camera(&self) -> bool {
        if !self.calls_ok || !self.video_ok {
            return false;
        }
        let off = self.prefs.camera_off_when_hidden;
        self.call_camera()
            || (self.test.is_some_and(|t| t.camera) && !(off && self.hidden))
            || (self.scan && !self.hidden)
    }

    fn want_screen(&self) -> bool {
        self.calls_ok && self.video_ok && self.calls.iter().any(|c| c.screen)
    }

    fn open_now(&self) -> OpenDevices {
        OpenDevices {
            microphone: self.mic.is_open(),
            speaker: self.spk.is_open(),
            camera: self.cam.is_open(),
            screen: self.screen.is_open(),
        }
    }

    fn close_mic(&mut self) {
        self.mic.close();
        self.framer.clear();
        self.level = Level::default();
        self.ptt_held = false;
        self.gate_prev = false;
        self.proc = AudioProcessor::new(proc_config(&self.prefs));
    }

    fn close_all(&mut self) {
        self.close_mic();
        self.spk.close();
        self.cam.close();
        self.screen.close();
        self.local_video = None;
        self.remote_video = None;
    }

    /// Opens what is wanted and closes what is not, switching a device whose choice changed or
    /// vanished. Returns what could not be opened.
    fn reconcile(&mut self) -> Vec<Failure> {
        let mut failures = Vec::new();
        if self.locked {
            self.close_all();
            if self.in_call() || self.test.is_some() {
                failures.push(Failure {
                    slot: Slot::Microphone,
                    error: DeviceError::Locked,
                });
            }
            return failures;
        }
        // Microphone.
        let sel = self.selection(DeviceKind::Microphone).effective;
        if self.mic.is_open() && (!self.want_mic() || self.open_ids[0] != sel) {
            self.close_mic();
        }
        if self.want_mic() && !self.mic.is_open() {
            match self.mic.open(&sel) {
                Ok(()) => self.open_ids[0] = sel,
                Err(error) => failures.push(Failure {
                    slot: Slot::Microphone,
                    error,
                }),
            }
        }
        // Speaker.
        let sel = self.selection(DeviceKind::Speaker).effective;
        if self.spk.is_open() && (!self.want_speaker() || self.open_ids[1] != sel) {
            self.spk.close();
        }
        if self.want_speaker() && !self.spk.is_open() {
            match self.spk.open(&sel) {
                Ok(()) => self.open_ids[1] = sel,
                Err(error) => failures.push(Failure {
                    slot: Slot::Speaker,
                    error,
                }),
            }
        }
        // Camera.
        let sel = self.selection(DeviceKind::Camera).effective;
        if self.cam.is_open() && (!self.want_camera() || self.open_ids[2] != sel) {
            self.cam.close();
            self.local_video = None;
        }
        if self.want_camera() && !self.cam.is_open() {
            match self.cam.open(&sel) {
                Ok(()) => self.open_ids[2] = sel,
                Err(error) => {
                    // A test without a camera is over; a call goes on without video.
                    if let Some(t) = &mut self.test {
                        t.camera = false;
                    }
                    failures.push(Failure {
                        slot: Slot::Camera,
                        error,
                    });
                }
            }
        }
        // Screen.
        if self.screen.is_open() && !self.want_screen() {
            self.screen.close();
        }
        if self.want_screen()
            && !self.screen.is_open()
            && let Err(error) = self.screen.open()
        {
            // A refused or failed share is not tried again by itself: the person asks again.
            self.calls.iter_mut().for_each(|c| c.screen = false);
            failures.push(Failure {
                slot: Slot::Screen,
                error,
            });
        }
        if !self.in_call() {
            self.remote_video = None;
        }
        if self.test.is_some_and(|t| !t.mic && !t.camera) {
            self.test = None;
        }
        failures
    }
}

/// The host. Shared by the call actor, the lock and the interface.
pub struct DeviceHost {
    st: Mutex<State>,
    /// Grows with every change the interface shows (lists, choices, what is open).
    revision: AtomicU64,
    notify: Arc<dyn Fn() + Send + Sync>,
}

impl DeviceHost {
    /// `prefs_path`: where the choices are kept (`None`: nowhere). `notify` tells the interface
    /// that something it shows changed.
    pub fn new(
        factory: Arc<dyn DeviceFactory>,
        prefs_path: Option<PathBuf>,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        let prefs = prefs_path
            .as_deref()
            .map_or_else(DevicePrefs::default, DevicePrefs::load);
        let seen_revision = factory.revision();
        let st = State {
            mic: factory.audio_capture(),
            spk: factory.audio_playback(),
            cam: factory.video_capture(),
            screen: factory.screen_capture(),
            proc: AudioProcessor::new(proc_config(&prefs)),
            factory,
            prefs,
            prefs_path,
            locked: false,
            hidden: false,
            call_hidden: false,
            calls_ok: true,
            video_ok: true,
            calls: Vec::new(),
            test: None,
            scan: false,
            test_max: TEST_MAX,
            open_ids: [String::new(), String::new(), String::new()],
            framer: Framer::default(),
            audio_sent: 0,
            tick: 0,
            level: Level::default(),
            ptt_held: false,
            gate_prev: false,
            seen_revision,
            local_video: None,
            remote_video: None,
            ring: None,
            ring_n: 0,
        };
        Arc::new(Self {
            st: Mutex::new(st),
            revision: AtomicU64::new(1),
            notify,
        })
    }

    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
        (self.notify)();
    }

    /// Grows when something the interface shows changed.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    /// The organisation's policy for calls: whether calls are allowed at all, and whether video
    /// (camera and screen) is. Where it says no, no device opens for a call or a test, whatever
    /// the interface asks. Set once when the hub starts.
    pub fn set_policy(&self, calls: bool, video: bool) {
        {
            let mut st = lock(&self.st);
            st.calls_ok = calls;
            st.video_ok = video;
            st.reconcile();
        }
        self.changed();
    }

    /// Whether the devices are real ones (only the program's `main` makes that so).
    #[must_use]
    pub fn is_real(&self) -> bool {
        lock(&self.st).factory.is_real()
    }

    // ---- what is open ----

    /// Which devices are open (asked of the devices themselves).
    #[must_use]
    pub fn open_devices(&self) -> OpenDevices {
        lock(&self.st).open_now()
    }

    /// Where the screen stands: closed, waiting for the person in the system's dialog, or live.
    #[must_use]
    pub fn screen_state(&self) -> ScreenState {
        lock(&self.st).screen.state()
    }

    /// Closes the screen at once (the share was stopped by a rule); the calls stay.
    pub fn stop_screen(&self) {
        {
            let mut st = lock(&self.st);
            st.calls.iter_mut().for_each(|c| c.screen = false);
            st.screen.close();
        }
        self.changed();
    }

    /// Panics unless every device is closed (for tests of the privacy rule).
    #[cfg(test)]
    pub fn assert_closed(&self) {
        let o = self.open_devices();
        assert!(o.none(), "a device is open: {o:?}");
    }

    // ---- calls ----

    /// Tells the host which calls are past answering. Devices open for them and close when the
    /// list is empty. Returns what failed; the actor ends a call whose microphone or speaker
    /// failed and turns video off when the camera did.
    pub fn sync_calls(&self, calls: &[ActiveCall]) -> Vec<Failure> {
        let failures = {
            let mut st = lock(&self.st);
            if st.calls == calls && !st.locked {
                // Nothing new: only an earlier failure is tried again by the caller's next change.
                return Vec::new();
            }
            st.calls = calls.to_vec();
            let cfg = proc_config(&st.prefs);
            st.proc.set_config(cfg);
            st.reconcile()
        };
        self.changed();
        failures
    }

    /// One tick of 20 ms: reads the open devices, cleans the sound and says what goes to whom.
    pub fn pump(&self) -> Pumped {
        let mut out = Pumped::default();
        let mut notify = false;
        {
            let mut st = lock(&self.st);
            st.tick = st.tick.wrapping_add(1);
            if st.locked {
                if !st.open_now().none() {
                    st.close_all();
                    notify = true;
                }
            } else {
                let rev = st.factory.revision();
                if rev != st.seen_revision {
                    st.seen_revision = rev;
                    out.failures.extend(st.reconcile());
                    notify = true;
                }
                if st.test.is_some_and(|t| t.started.elapsed() > st.test_max) {
                    st.test = None;
                    out.failures.extend(st.reconcile());
                    notify = true;
                }
                Self::read_devices(&mut st, &mut out);
                if !out.failures.is_empty() {
                    notify = true;
                }
            }
        }
        if notify {
            self.changed();
        }
        out
    }

    fn read_devices(st: &mut State, out: &mut Pumped) {
        // The microphone.
        if st.mic.is_open() {
            if let Some(error) = st.mic.failed() {
                st.close_mic();
                if let Some(t) = &mut st.test {
                    t.mic = false;
                }
                out.failures.push(Failure {
                    slot: Slot::Microphone,
                    error,
                });
            } else {
                let raw = st.mic.read();
                st.framer.push(&raw);
                while let Some(mut frame) = st.framer.pop() {
                    let (rms, peak) = level(&frame);
                    st.level = Level {
                        rms,
                        peak: peak.max(st.level.peak * 0.9),
                    };
                    if st.in_call() {
                        Self::audio_frame(st, &mut frame, out);
                    }
                }
            }
        }
        // The speaker only breaks; it is written to by `play`, and here while it rings.
        if st.spk.is_open()
            && let Some(error) = st.spk.failed()
        {
            st.spk.close();
            out.failures.push(Failure {
                slot: Slot::Speaker,
                error,
            });
        } else if st.spk.is_open()
            && st.ringing()
            && let Some(ring) = st.ring
        {
            let mut frame = [0_i16; FRAME_SAMPLES];
            ring.fill(st.ring_n, &mut frame);
            st.ring_n += FRAME_SAMPLES as u64;
            st.spk.write(&frame);
        }
        // The camera.
        if st.cam.is_open() {
            if let Some(error) = st.cam.failed() {
                st.cam.close();
                st.local_video = None;
                if let Some(t) = &mut st.test {
                    t.camera = false;
                }
                out.failures.push(Failure {
                    slot: Slot::Camera,
                    error,
                });
            } else if let Some(frame) = st.cam.read()
                && frame.is_valid()
            {
                let frame = Arc::new(frame);
                st.local_video = Some(frame.clone());
                // Open for the settings test alone (the call windows hidden): not the call's.
                if st.tick.is_multiple_of(VIDEO_EVERY) && st.call_camera() {
                    out.camera = Some((*frame).clone().into_media(Track::Camera, st.tick * 20_000));
                }
            }
        }
        // The screen.
        if st.screen.is_open() {
            if let Some(error) = st.screen.failed() {
                st.screen.close();
                // Not opened again by a later reconcile: the person asks again.
                st.calls.iter_mut().for_each(|c| c.screen = false);
                out.failures.push(Failure {
                    slot: Slot::Screen,
                    error,
                });
            } else if let Some(frame) = st.screen.read()
                && frame.is_valid()
                && st.tick.is_multiple_of(VIDEO_EVERY)
            {
                out.screen = Some(frame.into_media(Track::Screen, st.tick * 20_000));
            }
        }
        // Who gets what.
        let video_due = out.camera.is_some();
        let screen_due = out.screen.is_some();
        let audio_due = !out.audio.is_empty();
        out.targets = st
            .calls
            .iter()
            .map(|c| Target {
                id: c.id.clone(),
                audio: audio_due && !c.muted,
                camera: video_due && c.video,
                screen: screen_due && c.screen,
            })
            .collect();
        if !st.in_call() {
            out.camera = None;
            out.screen = None;
        }
    }

    /// Cleans one frame of the microphone and adds it to the output when it may be sent.
    fn audio_frame(st: &mut State, frame: &mut [i16], out: &mut Pumped) {
        st.proc.process(frame);
        let gate = !st.prefs.push_to_talk || st.ptt_held;
        let send = gate || st.gate_prev;
        if gate != st.gate_prev {
            // A short fade instead of a click when the gate opens or closes.
            let n = frame.len() as f32;
            for (i, s) in frame.iter_mut().enumerate() {
                let k = i as f32 / n;
                let g = if gate { k } else { 1.0 - k };
                *s = (f32::from(*s) * g) as i16;
            }
        }
        st.gate_prev = gate;
        if send && frame.len() == FRAME_SAMPLES {
            let pts = st.audio_sent * 1_000_000 / u64::from(super::SAMPLE_RATE);
            st.audio_sent += FRAME_SAMPLES as u64;
            out.audio.push(MediaFrame {
                track: Track::Audio,
                pts_us: pts,
                data: FrameData::Audio {
                    pcm: pcm_to_bytes(frame),
                },
            });
        }
    }

    /// Sound that came from the other side: it goes to the speaker and, as the reference, to the
    /// echo canceller. Dropped when no call is on.
    pub fn play(&self, pcm: &[u8]) {
        let mut st = lock(&self.st);
        if st.locked || !st.spk.is_open() {
            return;
        }
        let samples = pcm_from_bytes(pcm);
        st.proc.far_end(&samples);
        st.spk.write(&samples);
    }

    /// A picture of the other side for `CallDevices.videoUrl("remote")`. The call view reads its
    /// pictures from `calls.frames` (`callframe.rs`, one per call), so only tests feed this slot.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_remote_video(&self, frame: VideoFrame) {
        let mut st = lock(&self.st);
        if st.locked || !st.in_call() || !frame.is_valid() {
            return;
        }
        st.remote_video = Some(Arc::new(frame));
        drop(st);
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    /// The newest picture of the other side.
    #[must_use]
    pub fn remote_video(&self) -> Option<Arc<VideoFrame>> {
        lock(&self.st).remote_video.clone()
    }

    /// The newest picture of the own camera (a call or the settings test).
    #[must_use]
    pub fn local_video(&self) -> Option<Arc<VideoFrame>> {
        lock(&self.st).local_video.clone()
    }

    /// Starts, changes or stops the ring tone (`None`: quiet). The speaker opens for it on the
    /// chosen device and closes when it stops; nothing plays while locked. A ring that stops
    /// closes the speaker even when a call keeps it, so no ring left in its buffer is heard.
    /// Returns what failed to open (never fatal: the ring window still shows).
    pub fn set_ring(&self, ring: Option<Ring>) -> Vec<Failure> {
        let failures = {
            let mut st = lock(&self.st);
            let ring = if st.locked { None } else { ring };
            if st.ring == ring {
                return Vec::new();
            }
            if st.ring.map(|r| r.tone) != ring.map(|r| r.tone) {
                st.ring_n = 0;
                if st.ringing() {
                    st.spk.close();
                }
            }
            st.ring = ring;
            st.reconcile()
        };
        self.changed();
        failures
    }

    /// Whether a ring tone is going to the speaker now.
    #[cfg(test)]
    #[must_use]
    pub fn ring_playing(&self) -> bool {
        let st = lock(&self.st);
        st.ringing() && st.spk.is_open() && !st.locked
    }

    // ---- the lock, the panic lock, the window ----

    /// Closes every device at once and keeps them closed until [`DeviceHost::unlock`]: the lock
    /// screen and the panic lock call this synchronously (the calls are ended through the
    /// actor right after).
    pub fn lock_down(&self) {
        {
            let mut st = lock(&self.st);
            st.locked = true;
            st.calls.clear();
            st.test = None;
            st.ring = None;
            st.scan = false;
            st.factory.scanning(false);
            st.close_all();
        }
        self.changed();
    }

    /// Lets devices open again (a new call or a new test must ask).
    pub fn unlock(&self) {
        lock(&self.st).locked = false;
        self.changed();
    }

    /// The window is hidden (tray, minimised) or shown. With the choice "camera off when hidden"
    /// (the default) the camera closes while it is hidden and opens again when it is shown.
    pub fn set_window_hidden(&self, hidden: bool) -> Vec<Failure> {
        let failures = {
            let mut st = lock(&self.st);
            if st.hidden == hidden {
                return Vec::new();
            }
            st.hidden = hidden;
            if hidden {
                st.ptt_held = false;
                // A test of the settings page is for someone who looks at it: hidden to the
                // tray or minimised, it ends (the microphone does not listen to nobody). So
                // does a scan of a QR code.
                st.test = None;
                st.scan = false;
                st.factory.scanning(false);
            }
            st.reconcile()
        };
        self.changed();
        failures
    }

    /// No call window is on screen (all minimised or hidden), or one is shown again. The camera
    /// of calls follows the windows that show it, not the main window: with "camera off when
    /// hidden" (the default) it closes and opens again when a call window is shown.
    pub fn set_call_window_hidden(&self, hidden: bool) -> Vec<Failure> {
        let failures = {
            let mut st = lock(&self.st);
            if st.call_hidden == hidden {
                return Vec::new();
            }
            st.call_hidden = hidden;
            if hidden {
                st.ptt_held = false;
            }
            st.reconcile()
        };
        self.changed();
        failures
    }

    // ---- the settings page ----

    /// The devices of a kind, the default one marked.
    #[must_use]
    pub fn list(&self, kind: DeviceKind) -> Vec<DeviceInfo> {
        lock(&self.st).list(kind)
    }

    /// The choice of a kind and what is used.
    #[must_use]
    pub fn selection(&self, kind: DeviceKind) -> Selection {
        lock(&self.st).selection(kind)
    }

    /// Looks at the devices again (hot-plug): a device that went away is replaced by the default
    /// one, one that came back is used again.
    pub fn refresh(&self) -> Vec<Failure> {
        let failures = {
            let mut st = lock(&self.st);
            st.seen_revision = st.factory.revision();
            st.reconcile()
        };
        self.changed();
        failures
    }

    /// Chooses a device (`""`: the default). An id that is not plain is refused.
    pub fn choose(&self, kind: DeviceKind, id: &str) -> Result<Vec<Failure>, DeviceError> {
        if !super::valid_id(id) {
            return Err(DeviceError::NoDevice);
        }
        let failures = {
            let mut st = lock(&self.st);
            match kind {
                DeviceKind::Microphone => st.prefs.microphone = id.to_string(),
                DeviceKind::Speaker => st.prefs.speaker = id.to_string(),
                DeviceKind::Camera => st.prefs.camera = id.to_string(),
            }
            Self::save(&st);
            st.reconcile()
        };
        self.changed();
        Ok(failures)
    }

    fn save(st: &State) {
        if let Some(p) = &st.prefs_path
            && st.prefs.save(p).is_err()
        {
            tracing::warn!(target: "whinchat::devices", "the device choices could not be saved");
        }
    }

    /// What the person chose besides the devices.
    #[must_use]
    pub fn prefs(&self) -> DevicePrefs {
        lock(&self.st).prefs.clone()
    }

    /// Back to the defaults, without writing a file (the wipe removed it).
    pub fn forget_prefs(&self) {
        let mut st = lock(&self.st);
        st.prefs = DevicePrefs::default();
        let cfg = proc_config(&st.prefs);
        st.proc.set_config(cfg);
        st.ptt_held = false;
    }

    /// Changes the choices that are no device ids (the id fields of `prefs` are ignored: use
    /// [`DeviceHost::choose`]).
    pub fn set_prefs(&self, f: impl FnOnce(&mut DevicePrefs)) -> Vec<Failure> {
        let failures = {
            let mut st = lock(&self.st);
            let mut p = st.prefs.clone();
            f(&mut p);
            // Ids only through `choose`; a key only when it is one.
            p.microphone = st.prefs.microphone.clone();
            p.speaker = st.prefs.speaker.clone();
            p.camera = st.prefs.camera.clone();
            if super::prefs::ptt_key_code(&p.ptt_key).is_none() {
                p.ptt_key = st.prefs.ptt_key.clone();
            }
            st.prefs = p;
            let cfg = proc_config(&st.prefs);
            st.proc.set_config(cfg);
            if !st.prefs.push_to_talk {
                st.ptt_held = false;
            }
            Self::save(&st);
            st.reconcile()
        };
        self.changed();
        failures
    }

    /// Starts the test of the settings page: the level of the microphone, the picture of the
    /// camera. Only on an explicit click; ends with [`DeviceHost::test_stop`], after
    /// [`TEST_MAX`], and on lock.
    pub fn test_start(&self, mic: bool, camera: bool) -> Result<Vec<Failure>, DeviceError> {
        let failures = {
            let mut st = lock(&self.st);
            if st.locked {
                return Err(DeviceError::Locked);
            }
            if !mic && !camera {
                return Ok(Vec::new());
            }
            if (mic && !st.calls_ok) || (camera && !(st.calls_ok && st.video_ok)) {
                return Err(DeviceError::Forbidden);
            }
            st.test = Some(Test {
                mic,
                camera,
                started: Instant::now(),
            });
            st.reconcile()
        };
        self.changed();
        Ok(failures)
    }

    /// Opens the camera for the scan dialog of a QR code, and only for it: not while locked, not
    /// where the policy forbids video, never while the window is hidden. Ends with
    /// [`DeviceHost::scan_stop`], on lock and when the window is hidden.
    pub fn scan_start(&self) -> Result<Vec<Failure>, DeviceError> {
        let failures = {
            let mut st = lock(&self.st);
            if st.locked {
                return Err(DeviceError::Locked);
            }
            if !(st.calls_ok && st.video_ok) {
                return Err(DeviceError::Forbidden);
            }
            if st.hidden {
                return Err(DeviceError::Failed);
            }
            st.scan = true;
            st.factory.scanning(true);
            let failures = st.reconcile();
            if !st.cam.is_open() {
                st.scan = false;
                st.factory.scanning(false);
                return Err(failures.first().map_or(DeviceError::NoDevice, |f| f.error));
            }
            failures
        };
        self.changed();
        Ok(failures)
    }

    /// Closes the camera of the scan (the dialog closed).
    pub fn scan_stop(&self) {
        {
            let mut st = lock(&self.st);
            st.scan = false;
            st.factory.scanning(false);
            st.reconcile();
        }
        self.changed();
    }

    /// Whether the camera runs for a scan.
    #[must_use]
    pub fn scanning(&self) -> bool {
        let st = lock(&self.st);
        st.scan && st.cam.is_open()
    }

    /// Ends the test (leaving the page does this).
    pub fn test_stop(&self) {
        {
            let mut st = lock(&self.st);
            st.test = None;
            st.reconcile();
        }
        self.changed();
    }

    /// Whether a test runs.
    #[must_use]
    pub fn testing(&self) -> bool {
        lock(&self.st).test.is_some()
    }

    /// One tick of the test, for the interface's timer: does nothing during a call or a ring
    /// (the actor pumps then) and nothing when no device is open.
    pub fn pump_idle(&self) -> Vec<Failure> {
        let busy = {
            let st = lock(&self.st);
            st.in_call() || st.ring.is_some()
        };
        if busy {
            return Vec::new();
        }
        self.pump().failures
    }

    /// How loud the microphone is now.
    #[must_use]
    pub fn level(&self) -> Level {
        lock(&self.st).level
    }

    /// Only for tests: how long a test may run.
    #[cfg(test)]
    pub fn set_test_limit(&self, max: Duration) {
        lock(&self.st).test_max = max;
    }

    // ---- push to talk ----

    /// The key of push-to-talk goes down or up (the call window has the keyboard). Without the
    /// choice switched on this changes nothing.
    pub fn ptt_pressed(&self, held: bool) {
        let mut st = lock(&self.st);
        if st.prefs.push_to_talk && !st.locked {
            st.ptt_held = held;
        } else {
            st.ptt_held = false;
        }
    }

    /// Whether the microphone is sending now (it is not when push-to-talk waits for its key).
    #[must_use]
    pub fn transmitting(&self) -> bool {
        let st = lock(&self.st);
        st.mic.is_open() && st.in_call() && (!st.prefs.push_to_talk || st.ptt_held)
    }

    /// The processing the capture path runs.
    #[cfg(test)]
    pub fn processing(&self) -> ProcConfig {
        lock(&self.st).proc.config()
    }

    /// Only for tests: the probability of speech that the noise suppressor saw.
    #[cfg(test)]
    pub fn speech(&self) -> f32 {
        lock(&self.st).proc.speech()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::devices::synthetic::{Probe, Signal, SyntheticDevices};

    fn host() -> (Arc<DeviceHost>, Arc<SyntheticDevices>, Arc<Probe>) {
        host_at(None)
    }

    fn host_at(path: Option<PathBuf>) -> (Arc<DeviceHost>, Arc<SyntheticDevices>, Arc<Probe>) {
        let f = Arc::new(SyntheticDevices::new());
        let p = f.probe();
        let h = DeviceHost::new(f.clone(), path, Arc::new(|| {}));
        (h, f, p)
    }

    #[test]
    fn the_camera_runs_for_a_qr_scan_only_while_the_dialog_is_open_and_shown() {
        let (h, _, p) = host();
        assert!(!h.scanning());
        h.scan_start().unwrap();
        assert!(h.scanning());
        assert_eq!(p.open_now(Slot::Camera), 1);
        assert_eq!(p.open_now(Slot::Microphone), 0, "no microphone for a scan");
        h.pump_idle();
        let frame = h.local_video().expect("a picture");
        assert_eq!(
            (frame.width, frame.height),
            (320, 240),
            "the synthetic code"
        );
        h.scan_stop();
        assert!(!h.scanning());
        assert_eq!(
            p.open_now(Slot::Camera),
            0,
            "the dialog closed: the camera too"
        );
        // Hidden (tray, minimised): the scan ends and does not come back by itself.
        h.scan_start().unwrap();
        h.set_window_hidden(true);
        assert_eq!(p.open_now(Slot::Camera), 0);
        h.set_window_hidden(false);
        assert!(!h.scanning());
        assert_eq!(p.open_now(Slot::Camera), 0);
        assert_eq!(h.scan_start().map(|_| ()), Ok(()));
        // The lock (and the panic lock) close it at once; while locked nothing opens.
        h.lock_down();
        assert_eq!(p.open_now(Slot::Camera), 0);
        assert_eq!(h.scan_start().map(|_| ()), Err(DeviceError::Locked));
        h.unlock();
        assert_eq!(
            p.open_now(Slot::Camera),
            0,
            "unlock opens nothing by itself"
        );
        // A policy without video: no camera, not even for a scan.
        h.set_policy(true, false);
        assert_eq!(h.scan_start().map(|_| ()), Err(DeviceError::Forbidden));
        h.set_policy(true, true);
        // A camera that fails to open says so, and nothing stays open.
        p.fail_next_open(Slot::Camera, DeviceError::NoDevice);
        assert_eq!(h.scan_start().map(|_| ()), Err(DeviceError::NoDevice));
        assert!(!h.scanning());
        // A video call whose windows are hidden (camera off while hidden): the camera opens for
        // the scan in the main window, but none of its pictures goes to the call.
        h.sync_calls(&[call("a", true)]);
        h.set_call_window_hidden(true);
        assert_eq!(p.open_now(Slot::Camera), 0);
        h.scan_start().unwrap();
        assert!(h.scanning());
        for _ in 0..4 {
            let out = h.pump();
            assert!(
                out.camera.is_none(),
                "a picture of the scan went to the call"
            );
            assert!(out.targets.iter().all(|t| !t.camera));
        }
        assert!(h.local_video().is_some(), "the scan sees the code");
        h.scan_stop();
        assert_eq!(p.open_now(Slot::Camera), 0);
    }

    fn call(id: &str, video: bool) -> ActiveCall {
        ActiveCall {
            id: id.into(),
            video,
            screen: false,
            muted: false,
        }
    }

    #[test]
    fn a_policy_that_forbids_calls_keeps_every_device_closed_even_for_a_test() {
        let (h, _, p) = host();
        h.set_policy(false, false);
        assert_eq!(
            h.test_start(true, false).err(),
            Some(DeviceError::Forbidden)
        );
        assert_eq!(
            h.test_start(false, true).err(),
            Some(DeviceError::Forbidden)
        );
        assert_eq!(h.test_start(true, true).err(), Some(DeviceError::Forbidden));
        assert!(!h.testing());
        // Not even a call that was somehow reported as answered opens a thing.
        let mut c = call("a", true);
        c.screen = true;
        assert!(h.sync_calls(&[c]).is_empty());
        h.assert_closed();
        assert!(!p.any_open());
        assert_eq!(p.opened_total(Slot::Microphone), 0);
        assert_eq!(p.opened_total(Slot::Camera), 0);
    }

    #[test]
    fn a_policy_that_forbids_video_leaves_the_microphone_and_closes_the_camera() {
        let (h, _, p) = host();
        h.set_policy(true, false);
        assert!(h.test_start(true, false).is_ok());
        assert!(h.open_devices().microphone);
        assert_eq!(h.test_start(true, true).err(), Some(DeviceError::Forbidden));
        h.test_stop();
        let mut c = call("a", true);
        c.screen = true;
        assert!(h.sync_calls(&[c]).is_empty());
        let o = h.open_devices();
        assert!(o.microphone && o.speaker && !o.camera && !o.screen, "{o:?}");
        assert_eq!(p.opened_total(Slot::Camera), 0);
        assert_eq!(p.opened_total(Slot::Screen), 0);
    }

    #[test]
    fn hiding_the_window_ends_the_settings_test_and_closes_its_devices() {
        let (h, _, p) = host();
        assert!(h.test_start(true, true).unwrap().is_empty());
        let o = h.open_devices();
        assert!(o.microphone && o.camera, "{o:?}");
        assert!(h.set_window_hidden(true).is_empty());
        assert!(!h.testing());
        h.assert_closed();
        assert!(!p.any_open());
        // Showing the window starts nothing again: a test needs a new click.
        assert!(h.set_window_hidden(false).is_empty());
        assert!(!h.testing());
        h.assert_closed();
        // A call is not a test: the microphone of an answered call goes on while hidden.
        h.sync_calls(&[call("a", false)]);
        assert!(h.set_window_hidden(true).is_empty());
        assert!(h.open_devices().microphone);
    }

    #[test]
    fn nothing_is_open_until_a_call_needs_it() {
        let (h, _, p) = host();
        h.assert_closed();
        assert!(!p.any_open());
        assert!(h.sync_calls(&[call("a", false)]).is_empty());
        let o = h.open_devices();
        assert!(o.microphone && o.speaker && !o.camera && !o.screen, "{o:?}");
        assert!(h.sync_calls(&[]).is_empty());
        h.assert_closed();
        assert!(!p.any_open());
        assert_eq!(p.opened_total(Slot::Microphone), 1);
    }

    #[test]
    fn the_camera_follows_video_and_the_screen_follows_sharing() {
        let (h, _, p) = host();
        h.sync_calls(&[call("a", false)]);
        assert!(!h.open_devices().camera);
        h.sync_calls(&[call("a", true)]);
        assert!(h.open_devices().camera);
        let mut shared = call("a", true);
        shared.screen = true;
        h.sync_calls(&[shared]);
        assert!(h.open_devices().screen);
        h.sync_calls(&[call("a", false)]);
        let o = h.open_devices();
        assert!(!o.camera && !o.screen && o.microphone);
        h.sync_calls(&[]);
        assert!(!p.any_open());
    }

    #[test]
    fn a_tick_gives_audio_to_every_target_that_is_not_muted() {
        let (h, _, _) = host();
        let mut muted = call("b", false);
        muted.muted = true;
        h.sync_calls(&[call("a", false), muted]);
        let t = h.pump();
        assert_eq!(t.audio.len(), 1);
        assert!(t.audio[0].validate().is_ok());
        assert_eq!(
            t.targets
                .iter()
                .map(|x| (x.id.as_str(), x.audio))
                .collect::<Vec<_>>(),
            vec![("a", true), ("b", false)]
        );
        assert!(t.camera.is_none() && t.failures.is_empty());
        // The pts of audio advance by 20 ms.
        let t2 = h.pump();
        assert_eq!(t2.audio[0].pts_us - t.audio[0].pts_us, 20_000);
    }

    #[test]
    fn video_comes_every_other_tick_and_is_valid() {
        let (h, _, _) = host();
        h.sync_calls(&[call("a", true)]);
        let sent: Vec<bool> = (0..4).map(|_| h.pump().camera.is_some()).collect();
        assert_eq!(sent.iter().filter(|b| **b).count(), 2);
        assert!(h.local_video().unwrap().is_valid());
        let cam = loop {
            if let Some(c) = h.pump().camera {
                break c;
            }
        };
        assert!(cam.validate().is_ok());
    }

    #[test]
    fn lock_down_closes_at_once_and_nothing_opens_until_unlock() {
        let (h, _, p) = host();
        h.sync_calls(&[call("a", true)]);
        h.test_start(true, true).unwrap();
        assert!(p.any_open());
        h.lock_down();
        assert!(!p.any_open(), "closed in the same call, not later");
        // A call that still tries gets "locked" and nothing is opened.
        let f = h.sync_calls(&[call("a", true)]);
        assert_eq!(f[0].error, DeviceError::Locked);
        assert!(!p.any_open());
        assert_eq!(h.test_start(true, false), Err(DeviceError::Locked));
        assert!(h.pump().audio.is_empty());
        h.play(&[0; 1920]);
        h.unlock();
        assert!(h.sync_calls(&[call("a", false)]).is_empty());
        assert!(h.open_devices().microphone);
    }

    #[test]
    fn a_missing_microphone_is_reported_and_leaves_nothing_open() {
        let (h, _, p) = host();
        p.fail_next_open(Slot::Microphone, DeviceError::NoDevice);
        let f = h.sync_calls(&[call("a", false)]);
        assert_eq!(f.len(), 1);
        assert!(f[0].is_fatal_for_calls());
        h.sync_calls(&[]);
        assert!(!p.any_open());
        // A camera that fails is not fatal.
        p.fail_next_open(Slot::Camera, DeviceError::Failed);
        let f = h.sync_calls(&[call("a", true)]);
        assert_eq!(f.len(), 1);
        assert!(!f[0].is_fatal_for_calls());
        assert!(!h.open_devices().camera && h.open_devices().microphone);
    }

    #[test]
    fn a_device_that_breaks_while_running_is_closed_and_reported() {
        let (h, _, p) = host();
        h.sync_calls(&[call("a", true)]);
        p.break_device(Slot::Camera, Some(DeviceError::Failed));
        let t = h.pump();
        assert!(t.failures.iter().any(|f| f.slot == Slot::Camera));
        assert!(!h.open_devices().camera);
        p.break_device(Slot::Microphone, Some(DeviceError::Failed));
        let t = h.pump();
        assert!(
            t.failures
                .iter()
                .any(|f| f.slot == Slot::Microphone && f.is_fatal_for_calls())
        );
        assert!(!h.open_devices().microphone);
    }

    #[test]
    fn a_vanished_device_falls_back_to_the_default_and_comes_back() {
        let (h, f, p) = host();
        h.choose(DeviceKind::Microphone, "synthetic-mic-2").unwrap();
        h.sync_calls(&[call("a", false)]);
        assert_eq!(p.last_id(Slot::Microphone), "synthetic-mic-2");
        f.unplug(DeviceKind::Microphone, "synthetic-mic-2");
        let t = h.pump(); // the pump sees the hot-plug
        assert!(t.failures.is_empty());
        assert!(h.open_devices().microphone);
        assert_eq!(p.last_id(Slot::Microphone), "", "the default now");
        let s = h.selection(DeviceKind::Microphone);
        assert!(s.missing && s.chosen == "synthetic-mic-2" && s.effective.is_empty());
        f.plug(
            DeviceKind::Microphone,
            DeviceInfo {
                id: "synthetic-mic-2".into(),
                name: "back".into(),
                is_default: false,
            },
        );
        h.pump();
        assert_eq!(p.last_id(Slot::Microphone), "synthetic-mic-2");
        assert!(!h.selection(DeviceKind::Microphone).missing);
        assert_eq!(p.open_now(Slot::Microphone), 1, "never two at once");
    }

    #[test]
    fn choosing_switches_the_open_device_and_bad_ids_are_refused() {
        let (h, _, p) = host();
        h.sync_calls(&[call("a", true)]);
        h.choose(DeviceKind::Camera, "synthetic-camera-2").unwrap();
        assert_eq!(p.last_id(Slot::Camera), "synthetic-camera-2");
        assert_eq!(p.open_now(Slot::Camera), 1);
        assert!(h.choose(DeviceKind::Camera, "a b").is_err());
        assert!(h.choose(DeviceKind::Speaker, &"x".repeat(300)).is_err());
        assert_eq!(h.prefs().camera, "synthetic-camera-2");
    }

    #[test]
    fn the_choices_are_kept_in_a_private_file() {
        let dir = crate::core::settings::temp_dir("devicehost");
        let path = dir.join("devices.json");
        let (h, _, _) = host_at(Some(path.clone()));
        h.choose(DeviceKind::Microphone, "synthetic-mic-2").unwrap();
        h.set_prefs(|p| {
            p.noise_suppress = false;
            p.push_to_talk = true;
            p.ptt_key = "F9".into();
            // These two are ignored here.
            p.speaker = "other".into();
            p.ptt_key = "F9".into();
        });
        let (h2, _, _) = host_at(Some(path));
        let p = h2.prefs();
        assert_eq!(p.microphone, "synthetic-mic-2");
        assert_eq!(p.speaker, "");
        assert!(!p.noise_suppress && p.push_to_talk && p.ptt_key == "F9");
        h2.set_prefs(|p| p.ptt_key = "Enter".into());
        assert_eq!(h2.prefs().ptt_key, "F9", "not a key: unchanged");
    }

    #[test]
    fn the_test_opens_what_was_asked_and_ends_on_stop_limit_and_lock() {
        let (h, _, p) = host();
        h.test_start(true, false).unwrap();
        let o = h.open_devices();
        assert!(o.microphone && !o.camera && !o.speaker);
        h.pump_idle();
        assert!(h.level().rms > 0.1, "the meter shows the tone");
        h.test_stop();
        h.assert_closed();
        assert_eq!(h.level(), Level::default());
        // Camera test: the preview frame exists and goes with the test.
        h.test_start(false, true).unwrap();
        h.pump_idle();
        assert!(h.local_video().is_some());
        h.test_stop();
        assert!(h.local_video().is_none());
        // The time limit.
        h.set_test_limit(Duration::from_millis(0));
        h.test_start(true, true).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        h.pump_idle();
        h.assert_closed();
        assert!(!h.testing() && !p.any_open());
        // And the lock.
        h.set_test_limit(TEST_MAX);
        h.test_start(true, true).unwrap();
        h.lock_down();
        h.assert_closed();
        assert!(!h.testing());
    }

    #[test]
    fn a_test_that_cannot_open_its_camera_ends_and_says_so() {
        let (h, _, p) = host();
        p.fail_next_open(Slot::Camera, DeviceError::NoDevice);
        let f = h.test_start(false, true).unwrap();
        assert_eq!(f[0].slot, Slot::Camera);
        assert!(!h.testing());
        h.assert_closed();
    }

    #[test]
    fn pump_idle_leaves_the_frames_of_a_call_to_the_actor() {
        let (h, _, _) = host();
        h.sync_calls(&[call("a", false)]);
        h.pump_idle();
        let t = h.pump();
        assert_eq!(t.audio.len(), 1, "the idle pump took nothing");
    }

    #[test]
    fn the_camera_closes_while_the_call_windows_are_hidden_if_chosen() {
        let (h, _, p) = host();
        h.sync_calls(&[call("a", true)]);
        assert!(h.open_devices().camera);
        h.set_call_window_hidden(true);
        let o = h.open_devices();
        assert!(
            !o.camera && o.microphone,
            "the call goes on, without picture"
        );
        assert_eq!(p.open_now(Slot::Camera), 0, "the device itself is closed");
        h.set_call_window_hidden(false);
        assert!(
            h.open_devices().camera,
            "shown again: the picture comes back"
        );
        // The camera follows the window that shows it: the main window in the tray changes
        // nothing while a call window is on screen.
        h.set_window_hidden(true);
        assert!(h.open_devices().camera);
        h.set_window_hidden(false);
        h.set_prefs(|p| p.camera_off_when_hidden = false);
        h.set_call_window_hidden(true);
        assert!(h.open_devices().camera, "the person chose to keep it");
        h.set_call_window_hidden(false);
        h.sync_calls(&[]);
        assert!(!p.any_open());
    }

    #[test]
    fn the_settings_test_camera_follows_the_main_window_not_the_call_windows() {
        let (h, _, p) = host();
        h.set_call_window_hidden(true);
        assert!(h.test_start(false, true).unwrap().is_empty());
        assert!(h.open_devices().camera, "the test is on the main window");
        h.set_window_hidden(true);
        assert!(!p.any_open());
    }

    /// The camera that a test of the settings page opens while the call windows are hidden is
    /// the test's: the video call whose camera is off for its hidden windows gets no picture.
    #[test]
    fn a_camera_opened_for_the_settings_test_sends_nothing_to_a_call_whose_windows_are_hidden() {
        let (h, _, p) = host();
        h.sync_calls(&[call("a", true)]);
        h.set_call_window_hidden(true);
        assert_eq!(p.open_now(Slot::Camera), 0);
        h.test_start(false, true).unwrap();
        assert_eq!(p.open_now(Slot::Camera), 1, "the test shows a picture");
        for _ in 0..4 {
            let out = h.pump();
            assert!(out.camera.is_none(), "a picture went to the call");
            assert!(out.targets.iter().all(|t| !t.camera));
        }
        assert!(h.local_video().is_some(), "the preview of the test");
        // Shown again: the call has its picture.
        h.set_call_window_hidden(false);
        assert!((0..4).any(|_| h.pump().camera.is_some()));
    }

    #[test]
    fn push_to_talk_sends_only_while_the_key_is_held_and_fades() {
        let (h, _, _) = host();
        h.set_prefs(|p| p.push_to_talk = true);
        h.sync_calls(&[call("a", false)]);
        assert!(h.pump().audio.is_empty(), "key not held: nothing is sent");
        assert!(!h.transmitting());
        h.ptt_pressed(true);
        assert!(h.transmitting());
        let t = h.pump();
        assert_eq!(t.audio.len(), 1);
        let FrameData::Audio { pcm } = &t.audio[0].data else {
            panic!()
        };
        let s = pcm_from_bytes(pcm);
        assert!(
            s[0].abs() < 300 && s[900..].iter().any(|v| v.abs() > 3000),
            "faded in"
        );
        assert!(h.pump().audio[0].validate().is_ok());
        h.ptt_pressed(false);
        let t = h.pump(); // the closing frame, faded out
        assert_eq!(t.audio.len(), 1);
        assert!(h.pump().audio.is_empty());
        // Switching it off makes the microphone send again, and a held key is forgotten.
        h.ptt_pressed(true);
        h.set_prefs(|p| p.push_to_talk = false);
        assert!(h.transmitting());
        h.ptt_pressed(true); // no effect when off
        h.set_prefs(|p| p.push_to_talk = true);
        assert!(!h.transmitting());
    }

    #[test]
    fn a_hidden_window_and_the_lock_release_the_push_to_talk_key() {
        let (h, _, _) = host();
        h.set_prefs(|p| p.push_to_talk = true);
        h.sync_calls(&[call("a", false)]);
        h.ptt_pressed(true);
        h.set_window_hidden(true);
        assert!(!h.transmitting());
        h.set_window_hidden(false);
        h.ptt_pressed(true);
        h.lock_down();
        h.unlock();
        h.sync_calls(&[call("a", false)]);
        assert!(!h.transmitting());
    }

    #[test]
    fn silence_from_the_microphone_still_makes_valid_frames_and_the_meter_reads_zero() {
        let (h, _, p) = host();
        p.set_signal(Signal::Silence);
        h.sync_calls(&[call("a", false)]);
        let t = h.pump();
        assert_eq!(t.audio.len(), 1);
        assert_eq!(h.level().rms, 0.0);
    }

    #[test]
    fn the_far_end_reaches_the_speaker_only_during_a_call() {
        let (h, _, p) = host();
        h.play(&[1, 0, 2, 0]);
        assert!(p.played().is_empty());
        h.sync_calls(&[call("a", false)]);
        h.play(&[1, 0, 2, 0]);
        assert_eq!(p.played(), vec![1, 2]);
        h.sync_calls(&[]);
        h.play(&[3, 0]);
        assert_eq!(p.played(), vec![1, 2]);
    }

    #[test]
    fn remote_pictures_exist_only_during_a_call_and_only_if_valid() {
        let (h, _, _) = host();
        let ok = VideoFrame {
            width: 32,
            height: 16,
            i420: vec![9; 32 * 16 * 3 / 2],
        };
        h.set_remote_video(ok.clone());
        assert!(h.remote_video().is_none());
        h.sync_calls(&[call("a", false)]);
        h.set_remote_video(VideoFrame {
            width: 31,
            height: 16,
            i420: vec![0; 10],
        });
        assert!(h.remote_video().is_none());
        h.set_remote_video(ok);
        assert!(h.remote_video().is_some());
        h.sync_calls(&[]);
        assert!(h.remote_video().is_none());
    }

    #[test]
    fn the_processing_follows_the_switches_and_cleans_the_frames() {
        let (h, _, _) = host();
        h.sync_calls(&[call("a", false)]);
        assert!(h.processing().noise_suppress && h.processing().echo_cancel);
        h.set_prefs(|p| {
            p.noise_suppress = false;
            p.echo_cancel = false;
        });
        assert!(!h.processing().noise_suppress && !h.processing().echo_cancel);
        let t = h.pump();
        let FrameData::Audio { pcm } = &t.audio[0].data else {
            panic!()
        };
        // With everything off the frame is the tone as it is.
        assert!(pcm_from_bytes(pcm).iter().any(|v| v.abs() > 9000));
        h.set_prefs(|p| p.noise_suppress = true);
        for _ in 0..30 {
            h.pump();
        }
        assert!(h.speech() >= 0.0);
    }

    fn ring(tone: super::super::ring::Tone) -> Option<Ring> {
        Some(Ring { tone, volume: 70 })
    }

    #[test]
    fn a_ring_plays_its_tone_on_the_chosen_speaker_and_nothing_else_opens() {
        use super::super::ring::Tone;
        let (h, f, p) = host();
        let id = f.list(DeviceKind::Speaker)[1].id.clone();
        assert!(h.choose(DeviceKind::Speaker, &id).unwrap().is_empty());
        assert!(h.set_ring(ring(Tone::Ring)).is_empty());
        assert!(h.ring_playing());
        let o = h.open_devices();
        assert!(
            o.speaker && !o.microphone && !o.camera && !o.screen,
            "{o:?}"
        );
        assert_eq!(p.last_id(Slot::Speaker), id);
        for _ in 0..25 {
            h.pump();
        }
        // Half a second of the tone, as the generator makes it.
        let mut want = vec![0_i16; 25 * FRAME_SAMPLES];
        ring(Tone::Ring).unwrap().fill(0, &mut want);
        assert_eq!(p.played(), want);
        assert!(p.played().iter().any(|s| s.abs() > 1_000));
        // The settings page's timer does not write it a second time.
        assert!(h.pump_idle().is_empty());
        assert_eq!(p.written(), want.len() as u64);
        assert_eq!(p.opened_total(Slot::Microphone), 0);
        assert!(h.set_ring(None).is_empty());
        h.assert_closed();
        h.pump();
        assert_eq!(p.written(), want.len() as u64);
    }

    #[test]
    fn answering_stops_the_ring_and_the_call_gets_a_fresh_speaker() {
        use super::super::ring::Tone;
        let (h, _, p) = host();
        h.set_ring(ring(Tone::Ring));
        h.pump();
        assert_eq!(p.opened_total(Slot::Speaker), 1);
        // The actor's order: the ring goes, then the answered call comes.
        h.set_ring(None);
        h.sync_calls(&[call("a", false)]);
        assert!(!h.ring_playing());
        assert_eq!(
            p.opened_total(Slot::Speaker),
            2,
            "the ring's buffer is dropped"
        );
        let before = p.written();
        h.pump();
        assert_eq!(p.written(), before, "no ring during the call");
        // A second call that rings during the call does not play over it.
        h.set_ring(ring(Tone::Ring));
        h.pump();
        assert_eq!(p.written(), before);
        assert!(!h.ring_playing());
    }

    #[test]
    fn the_lock_stops_the_ring_at_once_and_keeps_it_quiet() {
        use super::super::ring::Tone;
        let (h, _, p) = host();
        h.set_ring(ring(Tone::Ringback));
        h.pump();
        h.lock_down();
        h.assert_closed();
        assert!(!p.any_open());
        let before = p.written();
        // The actor asks again while locked: nothing opens, nothing plays.
        assert!(h.set_ring(ring(Tone::Ringback)).is_empty());
        h.pump();
        h.assert_closed();
        assert_eq!(p.written(), before);
        h.unlock();
        h.set_ring(ring(Tone::Ringback));
        assert!(h.ring_playing());
    }

    #[test]
    fn a_speaker_that_does_not_open_leaves_the_ring_silent_and_harms_nothing() {
        use super::super::ring::Tone;
        let (h, _, p) = host();
        p.fail_next_open(Slot::Speaker, DeviceError::NoDevice);
        let f = h.set_ring(ring(Tone::Ring));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].slot, Slot::Speaker);
        assert!(!h.ring_playing());
        h.pump();
        assert_eq!(p.written(), 0);
    }
}
