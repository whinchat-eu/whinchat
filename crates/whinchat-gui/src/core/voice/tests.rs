//! The player and the recorder with fake devices and a clock the test moves.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

fn clock() -> (Arc<AtomicU64>, Clock) {
    let t = Arc::new(AtomicU64::new(0));
    let t2 = t.clone();
    (t, Arc::new(move || t2.load(Ordering::SeqCst)))
}

/// A clip of `ms` milliseconds at 24 kHz whose samples count up (so the position is visible).
fn clip(ms: u32) -> Arc<Clip> {
    let n = (ms * 24) as usize;
    Arc::new(Clip {
        duration_ms: ms,
        sample_rate: 24_000,
        pcm: (0..n).map(|i| (i % 30_000) as i16).collect(),
        peaks: vec![10; 8],
    })
}

fn player() -> (Arc<AtomicU64>, Player) {
    let (t, c) = clock();
    (t, Player::new(Box::new(ClockSink::new(c))))
}

fn at(t: &Arc<AtomicU64>, ms: u64) {
    t.store(ms * 1000, Ordering::SeqCst);
}

#[test]
fn a_clip_plays_to_its_end_and_stops_by_itself() {
    let (t, mut p) = player();
    p.play("k", clip(2000), 0).unwrap();
    assert_eq!(p.poll().key, "k");
    at(&t, 500);
    let v = p.poll();
    assert!(v.playing && !v.paused);
    assert!((499..=501).contains(&v.position_ms), "{}", v.position_ms);
    at(&t, 2500);
    let v = p.poll();
    assert!(
        !v.playing && v.key.is_empty() && v.position_ms == 0,
        "{v:?}"
    );
}

#[test]
fn pause_holds_the_position_and_resume_goes_on() {
    let (t, mut p) = player();
    p.play("k", clip(5000), 0).unwrap();
    at(&t, 1000);
    p.pause();
    at(&t, 4000);
    let v = p.poll();
    assert!(v.paused && !v.playing);
    assert!((999..=1001).contains(&v.position_ms), "{}", v.position_ms);
    p.resume().unwrap();
    at(&t, 4500);
    let v = p.poll();
    assert!(v.playing);
    assert!((1499..=1501).contains(&v.position_ms), "{}", v.position_ms);
}

#[test]
fn seek_moves_the_position_also_while_paused() {
    let (t, mut p) = player();
    p.play("k", clip(10_000), 0).unwrap();
    at(&t, 1000);
    p.seek(6000).unwrap();
    at(&t, 1500);
    let v = p.poll();
    assert!((6499..=6501).contains(&v.position_ms), "{}", v.position_ms);
    p.pause();
    p.seek(2000).unwrap();
    let v = p.poll();
    assert!(v.paused && v.position_ms == 2000, "{v:?}");
    p.resume().unwrap();
    at(&t, 2500);
    assert!((2999..=3001).contains(&p.poll().position_ms));
    // Past the end goes to the last moment, not beyond.
    p.seek(99_000).unwrap();
    assert!(p.poll().position_ms < 10_000);
}

#[test]
fn speed_keeps_the_position_and_shortens_the_time() {
    let (t, mut p) = player();
    p.play("k", clip(10_000), 0).unwrap();
    at(&t, 1000);
    p.set_speed(2.0).unwrap();
    assert!((999..=1001).contains(&p.poll().position_ms));
    // 1000 ms of real time are 2000 ms of the clip now.
    at(&t, 2000);
    let v = p.poll();
    assert!((2999..=3001).contains(&v.position_ms), "{}", v.position_ms);
    assert_eq!(v.speed, 2.0);
    // The rest, 7000 ms, takes 3500 ms.
    at(&t, 5400);
    assert!(p.poll().playing);
    at(&t, 5600);
    assert!(!p.poll().playing);
    // A speed set while paused applies on resume.
    p.play("k", clip(10_000), 0).unwrap();
    at(&t, 6000);
    p.pause();
    p.set_speed(1.5).unwrap();
    assert!(p.poll().paused);
    p.resume().unwrap();
    assert!(p.poll().playing);
}

#[test]
fn a_second_clip_replaces_the_first() {
    let (_t, mut p) = player();
    p.play("a", clip(3000), 0).unwrap();
    p.play("b", clip(3000), 0).unwrap();
    assert_eq!(p.poll().key, "b");
    p.stop();
    let v = p.poll();
    assert!(v.key.is_empty() && !v.playing);
}

#[test]
fn a_missing_device_is_reported_and_nothing_plays() {
    let (_t, c) = clock();
    let mut sink = ClockSink::new(c);
    sink.fail = Some(AudioError::NoDevice);
    let mut p = Player::new(Box::new(sink));
    assert_eq!(p.play("k", clip(1000), 0), Err(AudioError::NoDevice));
    let v = p.poll();
    assert!(v.key.is_empty() && !v.playing);
    assert_eq!(v.error, "voice-error-no-output");
    assert_eq!(p.take_error(), "voice-error-no-output");
    assert_eq!(p.take_error(), "");
}

#[test]
fn rendering_changes_the_length_with_the_speed_and_the_start() {
    let c = clip(1000);
    // 24 kHz to 48 kHz doubles the samples; 2x speed halves them again.
    assert_eq!(render(&c, 0, 1.0).len(), 48_000);
    assert_eq!(render(&c, 0, 2.0).len(), 24_000);
    assert_eq!(render(&c, 500, 1.0).len(), 24_000);
    assert_eq!(render(&c, 1000, 1.0).len(), 0);
    assert_eq!(render(&c, 5000, 1.0).len(), 0);
    // The first samples are the clip's (interpolated in between).
    let out = render(&c, 0, 1.0);
    assert_eq!(out[0], 0);
    assert_eq!(out[2], c.pcm[1]);
}

#[test]
fn a_recording_is_kept_in_memory_and_handed_over_once() {
    let (t, c) = clock();
    let mut r = Recorder::new(Box::new(ClockSource::new(c)));
    assert!(!r.poll().recording);
    r.start().unwrap();
    at(&t, 1000);
    let v = r.poll();
    assert!(v.recording && (990..=1010).contains(&v.elapsed_ms), "{v:?}");
    assert!(v.level > 0.1);
    at(&t, 2000);
    let pcm = r.finish().unwrap();
    assert_eq!(pcm.len() % 2, 0);
    assert!(pcm.len() / 2 >= 95_000);
    // Nothing is left behind.
    assert!(!r.is_recording());
    assert_eq!(r.finish(), Err(RecordingError::NotRecording));
    assert_eq!(r.poll().elapsed_ms, 0);
}

#[test]
fn a_cancelled_or_too_short_recording_is_gone() {
    let (t, c) = clock();
    let mut r = Recorder::new(Box::new(ClockSource::new(c)));
    r.start().unwrap();
    at(&t, 50);
    assert_eq!(r.finish(), Err(RecordingError::TooShort));
    assert!(!r.is_recording());
    r.start().unwrap();
    at(&t, 5000);
    r.poll();
    r.cancel();
    assert!(!r.is_recording());
    assert_eq!(r.poll().elapsed_ms, 0);
    assert_eq!(r.finish(), Err(RecordingError::NotRecording));
}

#[test]
fn the_recording_stops_at_five_minutes() {
    let (t, c) = clock();
    let mut r = Recorder::new(Box::new(ClockSource::new(c)));
    r.start().unwrap();
    at(&t, 400_000);
    let v = r.poll();
    assert!(v.at_limit && v.recording);
    assert_eq!(v.elapsed_ms, 300_000);
    // Later time does not add more.
    at(&t, 500_000);
    assert_eq!(r.poll().elapsed_ms, 300_000);
    let pcm = r.finish().unwrap();
    assert_eq!(pcm.len(), MAX_RECORD_SAMPLES * 2);
}

#[test]
fn a_missing_microphone_never_starts_a_recording() {
    let (_t, c) = clock();
    let mut src = ClockSource::new(c);
    src.fail = Some(AudioError::NoDevice);
    let mut r = Recorder::new(Box::new(src));
    assert_eq!(r.start(), Err(AudioError::NoDevice));
    assert!(!r.is_recording());
    assert_eq!(AudioError::NoDevice.key(true), "voice-error-no-input");
}

#[test]
fn other_device_formats_become_mono_48k() {
    // Stereo at 48 kHz: the channels are averaged.
    let st = [100i16, 300, -100, -300];
    assert_eq!(to_record_format(&st, 2, IN_RATE), [200, -200]);
    // 24 kHz mono doubles in length.
    let up = to_record_format(&[0i16; 2400], 1, 24_000);
    assert_eq!(up.len(), 4800);
    // 96 kHz halves.
    let down = to_record_format(&vec![0i16; 9600], 1, 96_000);
    assert_eq!(down.len(), 4800);
    assert!(to_record_format(&[], 2, 44_100).is_empty());
    // A hostile channel count of 0 is taken as 1.
    assert_eq!(to_record_format(&[5, 6], 0, IN_RATE), [5, 6]);
}

#[test]
fn levels_and_peaks_stay_in_range() {
    assert_eq!(level_of(&[]), 0.0);
    assert_eq!(level_of(&[0; 100]), 0.0);
    assert!(level_of(&[i16::MAX; 100]) <= 1.0);
    assert!(level_of(&[i16::MIN; 100]) <= 1.0);
    let pcm: Vec<i16> = (0..1000)
        .map(|i| if i < 500 { 100 } else { 10_000 })
        .collect();
    let p = peaks_of(&pcm, 10);
    assert_eq!(p.len(), 10);
    assert_eq!(p[9], 255);
    assert!(p[0] < p[9]);
    assert!(peaks_of(&[], 10).is_empty());
    assert_eq!(peaks_of(&[0; 50], 10), vec![0; 10]);
    assert_eq!(peaks_of(&[1, 2, 3], 64).len(), 3);
}

/// A source that says whether the microphone is open.
struct OpenProbe(Arc<std::sync::atomic::AtomicBool>, ClockSource);

impl AudioSource for OpenProbe {
    fn start(&mut self) -> Result<(), AudioError> {
        self.1.start()?;
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
    fn drain(&mut self) -> Vec<i16> {
        self.1.drain()
    }
    fn stop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
        self.1.stop();
    }
}

#[test]
fn a_paused_recording_closes_the_microphone_and_keeps_what_was_recorded() {
    let (t, c) = clock();
    let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let is_open = || open.load(std::sync::atomic::Ordering::SeqCst);
    let mut r = Recorder::new(Box::new(OpenProbe(open.clone(), ClockSource::new(c))));
    r.start().unwrap();
    at(&t, 1000);
    r.pause();
    assert!(!is_open(), "paused: the microphone is closed");
    let v = r.poll();
    assert!(
        v.recording && v.paused && (990..=1010).contains(&v.elapsed_ms),
        "{v:?}"
    );
    assert!(v.level.abs() < f32::EPSILON);
    // Time while paused adds nothing; pausing again changes nothing.
    at(&t, 60_000);
    r.pause();
    assert!((990..=1010).contains(&r.poll().elapsed_ms));
    // Only a resume opens it again, and the recording goes on from where it was.
    r.resume().unwrap();
    assert!(is_open() && !r.poll().paused);
    at(&t, 61_000);
    assert!((1990..=2010).contains(&r.poll().elapsed_ms));
    // A paused recording can be sent as it is.
    r.pause();
    let pcm = r.finish().unwrap();
    // Two seconds, the paused minute not counted.
    let samples = pcm.len() / 2;
    assert!(
        (2 * IN_RATE as usize - 1000..=2 * IN_RATE as usize + 1000).contains(&samples),
        "{samples}"
    );
    assert!(!is_open() && !r.poll().paused);
    // Or cancelled: then nothing is left.
    r.start().unwrap();
    at(&t, 63_000);
    r.pause();
    r.cancel();
    assert!(!r.is_recording() && !is_open());
    assert_eq!(r.poll().elapsed_ms, 0);
    // Resume without a pause, and pause of nothing, do nothing.
    r.resume().unwrap();
    r.pause();
    assert!(!is_open() && !r.poll().recording);
}

#[test]
fn a_microphone_that_does_not_come_back_leaves_the_recording_paused() {
    let (t, c) = clock();
    let mut r = Recorder::new(Box::new(ClockSource::new(c)));
    r.start().unwrap();
    at(&t, 1000);
    r.pause();
    // A ClockSource that fails now stands for a microphone that was unplugged.
    let mut failing = ClockSource::new(clock().1);
    failing.fail = Some(AudioError::NoDevice);
    r.source = Box::new(failing);
    assert_eq!(r.resume(), Err(AudioError::NoDevice));
    let v = r.poll();
    assert!(v.paused && v.recording && v.elapsed_ms >= 990);
}
