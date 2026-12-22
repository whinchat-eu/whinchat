//! Voice messages in the interface: the player, the recorder and the small amount of signal
//! processing they need. The sound devices sit behind two traits (`AudioSink`, `AudioSource`);
//! the real ones are Qt Multimedia objects in the bridge (`bridge/media.rs`, `cpp/audio_io.cpp`),
//! the fakes here drive the tests and the demo without a sound card.
//!
//! The player gets PCM that the decoder process made (`state/media.rs`); this file never
//! parses a file. The recorder keeps what the microphone gave in memory only; the encoder runs in
//! the decoder process (`whinchat-decoder`), and nothing touches the disk.

use std::sync::Arc;

use super::state::Clip;

/// The rate the sink plays at (the clip is converted to it).
pub const OUT_RATE: u32 = 48_000;
/// The rate the source records at.
pub const IN_RATE: u32 = whinchat_ipc::decoder::VOICE_RECORD_RATE;
/// The longest recording, in samples.
pub const MAX_RECORD_SAMPLES: usize =
    (whinchat_ipc::decoder::MAX_VOICE_SECONDS * whinchat_ipc::decoder::VOICE_RECORD_RATE) as usize;
/// The shortest recording that is sent (a tenth of a second).
pub const MIN_RECORD_SAMPLES: usize = IN_RATE as usize / 10;

/// Why a device could not be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioError {
    /// There is no output (or input) device.
    NoDevice,
    /// The device refused to start.
    Failed,
}

impl AudioError {
    /// The text key that tells the person.
    #[must_use]
    pub fn key(self, input: bool) -> &'static str {
        match (self, input) {
            (Self::NoDevice, false) => "voice-error-no-output",
            (Self::NoDevice, true) => "voice-error-no-input",
            (Self::Failed, false) => "voice-error-output",
            (Self::Failed, true) => "voice-error-input",
        }
    }
}

/// The sound output: plays mono PCM at [`OUT_RATE`].
pub trait AudioSink {
    /// Starts playing `pcm` from its beginning, replacing what plays.
    ///
    /// # Errors
    /// [`AudioError`] when there is no device or it cannot start.
    fn start(&mut self, pcm: &[i16]) -> Result<(), AudioError>;
    fn pause(&mut self);
    fn resume(&mut self);
    fn stop(&mut self);
    /// Microseconds of sound played since `start` (not counting a pause).
    fn played_us(&self) -> u64;
    /// The end of the PCM was reached.
    fn finished(&self) -> bool;
}

/// The microphone: mono PCM at [`IN_RATE`].
pub trait AudioSource {
    /// Opens the microphone.
    ///
    /// # Errors
    /// [`AudioError`] when there is no device or it cannot start.
    fn start(&mut self) -> Result<(), AudioError>;
    /// What was captured since the last call.
    fn drain(&mut self) -> Vec<i16>;
    /// Closes the microphone.
    fn stop(&mut self);
}

// ---- signal processing ----

/// The clip from `from_ms` on, at `speed`, as mono PCM at [`OUT_RATE`] (linear interpolation;
/// a faster speed raises the pitch, no time stretching is done).
#[must_use]
pub fn render(clip: &Clip, from_ms: u32, speed: f32) -> Vec<i16> {
    let speed = speed.clamp(0.5, 4.0);
    let rate = f64::from(clip.sample_rate.max(1));
    let start = (f64::from(from_ms) * rate / 1000.0) as usize;
    let src = clip.pcm.get(start..).unwrap_or_default();
    if src.is_empty() {
        return Vec::new();
    }
    // Source samples consumed per output sample.
    let step = rate / f64::from(OUT_RATE) * f64::from(speed);
    let n = (src.len() as f64 / step).floor() as usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let pos = i as f64 * step;
        let at = pos as usize;
        let frac = pos - at as f64;
        let a = f64::from(src[at]);
        let b = f64::from(*src.get(at + 1).unwrap_or(&src[at]));
        out.push((a + (b - a) * frac).round() as i16);
    }
    out
}

/// Interleaved PCM of `channels` at `rate` to mono at [`IN_RATE`] (the average of the channels,
/// linear interpolation); for devices that do not give 48 kHz mono.
#[must_use]
pub fn to_record_format(samples: &[i16], channels: usize, rate: u32) -> Vec<i16> {
    let channels = channels.max(1);
    let mono: Vec<f32> = samples
        .chunks_exact(channels)
        .map(|f| f.iter().map(|s| f32::from(*s)).sum::<f32>() / channels as f32)
        .collect();
    if rate == IN_RATE || rate == 0 {
        return mono.iter().map(|s| s.round() as i16).collect();
    }
    let step = f64::from(rate) / f64::from(IN_RATE);
    let n = (mono.len() as f64 / step).floor() as usize;
    (0..n)
        .map(|i| {
            let pos = i as f64 * step;
            let at = pos as usize;
            let frac = (pos - at as f64) as f32;
            let a = mono[at];
            let b = *mono.get(at + 1).unwrap_or(&a);
            (a + (b - a) * frac).round() as i16
        })
        .collect()
}

/// The level of a chunk, 0.0 ..= 1.0 (root mean square, with a boost so speech shows).
#[must_use]
pub fn level_of(chunk: &[i16]) -> f32 {
    if chunk.is_empty() {
        return 0.0;
    }
    let sum: f64 = chunk.iter().map(|s| f64::from(*s).powi(2)).sum();
    let rms = (sum / chunk.len() as f64).sqrt() / 32768.0;
    ((rms * 4.0).sqrt() as f32).clamp(0.0, 1.0)
}

/// The waveform of a recording for the message: `bars` values, 0 ..= 255 (as the decoder's).
#[must_use]
pub fn peaks_of(pcm: &[i16], bars: usize) -> Vec<u8> {
    if pcm.is_empty() || bars == 0 {
        return Vec::new();
    }
    let bars = bars.min(pcm.len());
    let raw: Vec<f32> = (0..bars)
        .map(|i| {
            let (from, to) = (i * pcm.len() / bars, (i + 1) * pcm.len() / bars);
            f32::from(
                pcm[from..to]
                    .iter()
                    .map(|s| s.unsigned_abs())
                    .max()
                    .unwrap_or(0),
            )
        })
        .collect();
    let top = raw.iter().copied().fold(0.0f32, f32::max);
    if top <= 0.0 {
        return vec![0; bars];
    }
    raw.iter()
        .map(|p| ((p / top).sqrt() * 255.0).round().clamp(0.0, 255.0) as u8)
        .collect()
}

// ---- the player ----

/// What the interface shows of the player.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerView {
    /// The message that plays or is paused (`""` for none).
    pub key: String,
    pub playing: bool,
    pub paused: bool,
    pub position_ms: u32,
    pub speed: f32,
    /// The reason a start failed (a text key), `""` for none.
    pub error: &'static str,
}

struct Active {
    key: String,
    clip: Arc<Clip>,
    /// The position (ms of the clip) the sink's run began at.
    base_ms: u32,
    paused: bool,
    /// The sink must be started again before it plays (after a seek or speed change while paused).
    stale: bool,
}

/// Plays one clip at a time.
pub struct Player {
    sink: Box<dyn AudioSink>,
    active: Option<Active>,
    speed: f32,
    error: &'static str,
}

impl Player {
    #[must_use]
    pub fn new(sink: Box<dyn AudioSink>) -> Self {
        Self {
            sink,
            active: None,
            speed: 1.0,
            error: "",
        }
    }

    fn position_ms(&self) -> u32 {
        let Some(a) = &self.active else { return 0 };
        if a.stale {
            return a.base_ms;
        }
        let played_ms = (self.sink.played_us() as f64 / 1000.0 * f64::from(self.speed)) as u64;
        u32::try_from(u64::from(a.base_ms) + played_ms)
            .unwrap_or(u32::MAX)
            .min(a.clip.duration_ms)
    }

    fn begin(&mut self, from_ms: u32) -> Result<(), AudioError> {
        let Some(a) = &mut self.active else {
            return Ok(());
        };
        let pcm = render(&a.clip, from_ms, self.speed);
        if pcm.is_empty() {
            // Nothing left to play: the end.
            self.sink.stop();
            self.active = None;
            return Ok(());
        }
        if let Err(e) = self.sink.start(&pcm) {
            self.sink.stop();
            self.active = None;
            self.error = e.key(false);
            return Err(e);
        }
        a.base_ms = from_ms;
        a.stale = false;
        a.paused = false;
        Ok(())
    }

    /// Plays `clip` of the message `key` from `from_ms`; what played before stops.
    ///
    /// # Errors
    /// [`AudioError`] when the device cannot start.
    pub fn play(&mut self, key: &str, clip: Arc<Clip>, from_ms: u32) -> Result<(), AudioError> {
        self.sink.stop();
        self.error = "";
        let from = if from_ms >= clip.duration_ms {
            0
        } else {
            from_ms
        };
        self.active = Some(Active {
            key: key.to_string(),
            clip,
            base_ms: from,
            paused: false,
            stale: true,
        });
        self.begin(from)
    }

    pub fn pause(&mut self) {
        if let Some(a) = self.active.as_mut().filter(|a| !a.paused) {
            // The position stays where it is; resuming continues the run.
            self.sink.pause();
            a.paused = true;
        }
    }

    /// Continues a paused clip.
    ///
    /// # Errors
    /// [`AudioError`] when the sink had to be started again and cannot.
    pub fn resume(&mut self) -> Result<(), AudioError> {
        let Some(a) = self.active.as_mut().filter(|a| a.paused) else {
            return Ok(());
        };
        if a.stale {
            let from = a.base_ms;
            return self.begin(from);
        }
        a.paused = false;
        self.sink.resume();
        Ok(())
    }

    pub fn stop(&mut self) {
        self.sink.stop();
        self.active = None;
    }

    /// Moves to `ms`; a paused clip stays paused.
    ///
    /// # Errors
    /// [`AudioError`] when the sink had to be started again and cannot.
    pub fn seek(&mut self, ms: u32) -> Result<(), AudioError> {
        let Some(a) = &mut self.active else {
            return Ok(());
        };
        let to = ms.min(a.clip.duration_ms.saturating_sub(1));
        if a.paused {
            self.sink.stop();
            a.base_ms = to;
            a.stale = true;
            return Ok(());
        }
        self.begin(to)
    }

    /// 1.0, 1.5 or 2.0 (any value from 0.5 to 4 is taken); the clip goes on from where it is.
    ///
    /// # Errors
    /// [`AudioError`] when the sink had to be started again and cannot.
    pub fn set_speed(&mut self, speed: f32) -> Result<(), AudioError> {
        let at = self.position_ms();
        self.speed = speed.clamp(0.5, 4.0);
        let Some(a) = &mut self.active else {
            return Ok(());
        };
        if a.paused {
            self.sink.stop();
            a.base_ms = at;
            a.stale = true;
            return Ok(());
        }
        self.begin(at)
    }

    /// Looks at the sink: the end of the clip ends the playback. Call it a few times a second
    /// while something plays.
    pub fn poll(&mut self) -> PlayerView {
        if let Some(a) = &self.active
            && !a.paused
            && !a.stale
            && self.sink.finished()
        {
            self.sink.stop();
            self.active = None;
        }
        PlayerView {
            key: self
                .active
                .as_ref()
                .map_or_else(String::new, |a| a.key.clone()),
            playing: self.active.as_ref().is_some_and(|a| !a.paused),
            paused: self.active.as_ref().is_some_and(|a| a.paused),
            position_ms: self.position_ms(),
            speed: self.speed,
            error: self.error,
        }
    }

    /// The error of the last start, cleared by reading it.
    pub fn take_error(&mut self) -> &'static str {
        std::mem::take(&mut self.error)
    }
}

// ---- the recorder ----

/// What the interface shows of the recorder.
#[derive(Clone, Debug, PartialEq)]
pub struct RecorderView {
    pub recording: bool,
    pub elapsed_ms: u32,
    /// 0.0 ..= 1.0, the loudness of the last chunk.
    pub level: f32,
    /// The longest length was reached; the microphone is closed, the recording can be sent.
    pub at_limit: bool,
    /// Paused (window minimised or hidden, lock): the microphone is closed, what was recorded is
    /// kept until the person resumes, sends or cancels.
    pub paused: bool,
}

/// Why a recording cannot be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingError {
    NotRecording,
    TooShort,
}

pub struct Recorder {
    source: Box<dyn AudioSource>,
    pcm: Vec<i16>,
    recording: bool,
    at_limit: bool,
    paused: bool,
    level: f32,
}

impl Recorder {
    #[must_use]
    pub fn new(source: Box<dyn AudioSource>) -> Self {
        Self {
            source,
            pcm: Vec::new(),
            recording: false,
            at_limit: false,
            paused: false,
            level: 0.0,
        }
    }

    /// Opens the microphone. Only a deliberate action of the person calls this.
    ///
    /// # Errors
    /// [`AudioError`] when there is no microphone or it cannot start.
    pub fn start(&mut self) -> Result<(), AudioError> {
        if self.recording {
            return Ok(());
        }
        self.wipe();
        self.source.start()?;
        self.recording = true;
        Ok(())
    }

    fn wipe(&mut self) {
        self.pcm.fill(0);
        self.pcm.clear();
        self.pcm.shrink_to_fit();
        self.at_limit = false;
        self.paused = false;
        self.level = 0.0;
    }

    /// Takes the last piece the microphone gave (up to the longest length).
    fn take_rest(&mut self) {
        let chunk = self.source.drain();
        let room = MAX_RECORD_SAMPLES - self.pcm.len();
        self.pcm.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }

    /// Closes the microphone and keeps what was recorded (a window that nobody sees, the lock).
    pub fn pause(&mut self) {
        if !self.recording || self.paused || self.at_limit {
            return;
        }
        self.take_rest();
        self.source.stop();
        self.paused = true;
        self.level = 0.0;
    }

    /// Opens the microphone again after [`Recorder::pause`]. Only a click of the person.
    ///
    /// # Errors
    /// [`AudioError`] when the microphone cannot start; the recording stays paused.
    pub fn resume(&mut self) -> Result<(), AudioError> {
        if !self.paused {
            return Ok(());
        }
        self.source.start()?;
        self.paused = false;
        Ok(())
    }

    /// Takes what the microphone gave; closes it at the longest length.
    pub fn poll(&mut self) -> RecorderView {
        if self.recording && !self.at_limit && !self.paused {
            let chunk = self.source.drain();
            self.level = level_of(&chunk);
            let room = MAX_RECORD_SAMPLES - self.pcm.len();
            self.pcm.extend_from_slice(&chunk[..chunk.len().min(room)]);
            if self.pcm.len() >= MAX_RECORD_SAMPLES {
                self.at_limit = true;
                self.source.stop();
            }
        }
        RecorderView {
            recording: self.recording,
            elapsed_ms: u32::try_from(self.pcm.len() as u64 * 1000 / u64::from(IN_RATE))
                .unwrap_or(u32::MAX),
            level: if self.at_limit { 0.0 } else { self.level },
            at_limit: self.at_limit,
            paused: self.paused,
        }
    }

    /// Ends the recording: the microphone is closed and the PCM (little endian bytes) handed
    /// over; nothing stays here.
    ///
    /// # Errors
    /// [`RecordingError`] when nothing records or it is too short (then it is dropped).
    pub fn finish(&mut self) -> Result<Vec<u8>, RecordingError> {
        if !self.recording {
            return Err(RecordingError::NotRecording);
        }
        if !self.at_limit && !self.paused {
            self.take_rest();
        }
        self.source.stop();
        self.recording = false;
        if self.pcm.len() < MIN_RECORD_SAMPLES {
            self.wipe();
            return Err(RecordingError::TooShort);
        }
        let bytes = self.pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        self.wipe();
        Ok(bytes)
    }

    /// Drops the recording and closes the microphone.
    pub fn cancel(&mut self) {
        if self.recording {
            self.source.stop();
        }
        self.recording = false;
        self.wipe();
    }

    #[cfg(test)]
    pub(crate) fn is_recording(&self) -> bool {
        self.recording
    }
}

// ---- devices that play and record nothing ----

/// A source of time in microseconds.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// A clock on the wall time, for the demo.
#[must_use]
pub fn wall_clock() -> Clock {
    let start = std::time::Instant::now();
    Arc::new(move || u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX))
}

/// A sound output that plays nothing: it counts the time of the PCM it was given.
pub struct ClockSink {
    clock: Clock,
    len_us: u64,
    started_at: Option<u64>,
    paused_at: Option<u64>,
    paused_total: u64,
    /// `start` fails with this (a test of the error path).
    pub fail: Option<AudioError>,
}

impl ClockSink {
    #[must_use]
    pub fn new(clock: Clock) -> Self {
        Self {
            clock,
            len_us: 0,
            started_at: None,
            paused_at: None,
            paused_total: 0,
            fail: None,
        }
    }
}

impl AudioSink for ClockSink {
    fn start(&mut self, pcm: &[i16]) -> Result<(), AudioError> {
        if let Some(e) = self.fail {
            return Err(e);
        }
        self.len_us = pcm.len() as u64 * 1_000_000 / u64::from(OUT_RATE);
        self.started_at = Some((self.clock)());
        self.paused_at = None;
        self.paused_total = 0;
        Ok(())
    }
    fn pause(&mut self) {
        if self.started_at.is_some() && self.paused_at.is_none() {
            self.paused_at = Some((self.clock)());
        }
    }
    fn resume(&mut self) {
        if let Some(p) = self.paused_at.take() {
            self.paused_total += (self.clock)().saturating_sub(p);
        }
    }
    fn stop(&mut self) {
        self.started_at = None;
        self.paused_at = None;
    }
    fn played_us(&self) -> u64 {
        let Some(s) = self.started_at else { return 0 };
        let now = self.paused_at.unwrap_or_else(|| (self.clock)());
        now.saturating_sub(s)
            .saturating_sub(self.paused_total)
            .min(self.len_us)
    }
    fn finished(&self) -> bool {
        self.started_at.is_some() && self.paused_at.is_none() && self.played_us() >= self.len_us
    }
}

/// A microphone that hears a tone: it gives the samples of the time that passed.
pub struct ClockSource {
    clock: Clock,
    started_at: Option<u64>,
    given: u64,
    pub fail: Option<AudioError>,
}

impl ClockSource {
    #[must_use]
    pub fn new(clock: Clock) -> Self {
        Self {
            clock,
            started_at: None,
            given: 0,
            fail: None,
        }
    }
}

impl AudioSource for ClockSource {
    fn start(&mut self) -> Result<(), AudioError> {
        if let Some(e) = self.fail {
            return Err(e);
        }
        self.started_at = Some((self.clock)());
        self.given = 0;
        Ok(())
    }
    fn drain(&mut self) -> Vec<i16> {
        let Some(s) = self.started_at else {
            return Vec::new();
        };
        let total = (self.clock)().saturating_sub(s) * u64::from(IN_RATE) / 1_000_000;
        let out = (self.given..total)
            .map(|i| {
                let t = i as f64 / f64::from(IN_RATE);
                ((t * 440.0 * std::f64::consts::TAU).sin() * 6000.0) as i16
            })
            .collect();
        self.given = total;
        out
    }
    fn stop(&mut self) {
        self.started_at = None;
    }
}

#[cfg(test)]
mod tests;
