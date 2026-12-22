//! The QObject `Media`, a QML singleton beside `App` and `Messaging`: the image viewer's
//! pictures, the files of a conversation (the gallery), the player of voice messages and the
//! recorder. It owns no state of the messages: pictures and clips come from the core
//! (`core::hub::media`), which had the decoder process make them. It owns the two sound
//! devices (Qt Multimedia, `cpp/audio_io.cpp`) and drives them through `core::voice`.
//!
//! The microphone is opened only by `recordStart`, which the interface calls after a click and
//! the consent text; `WHINCHAT_FAKE_AUDIO=1` (and the demo) use devices that play and hear
//! nothing.

#![allow(clippy::float_cmp)]

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    unsafe extern "C++" {
        include!("audio_io.h");
        type AudioOut;
        type AudioIn;
        fn new_audio_out() -> UniquePtr<AudioOut>;
        fn new_audio_in() -> UniquePtr<AudioIn>;
        fn start(self: Pin<&mut AudioOut>, pcm: &[i16]) -> i32;
        fn pause(self: Pin<&mut AudioOut>);
        fn resume(self: Pin<&mut AudioOut>);
        fn stop(self: Pin<&mut AudioOut>);
        fn played_us(self: &AudioOut) -> u64;
        fn finished(self: &AudioOut) -> bool;
        fn begin(self: Pin<&mut AudioIn>) -> i32;
        /// The microphone with this id (`""`: the default one); used by `bridge/devices.rs`.
        fn begin_device(self: Pin<&mut AudioIn>, id: &str) -> i32;
        fn failed(self: &AudioIn) -> bool;
        fn drain(self: Pin<&mut AudioIn>) -> Vec<i16>;
        fn rate(self: &AudioIn) -> i32;
        fn end(self: Pin<&mut AudioIn>);
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        /// Grows when a picture or a voice clip changed; the last argument of the `...Info` calls.
        #[qproperty(i32, revision)]
        /// The voice message that plays or is paused (`""` for none), and how.
        #[qproperty(QString, playing_key, cxx_name = "playingKey")]
        #[qproperty(bool, playing)]
        #[qproperty(bool, paused)]
        #[qproperty(i32, position_ms, cxx_name = "positionMs")]
        #[qproperty(f64, speed)]
        /// The text key of the last playback error, `""` for none.
        #[qproperty(QString, play_error, cxx_name = "playError")]
        #[qproperty(bool, recording)]
        #[qproperty(i32, record_ms, cxx_name = "recordMs")]
        #[qproperty(f64, record_level, cxx_name = "recordLevel")]
        #[qproperty(bool, record_limit, cxx_name = "recordLimit")]
        #[qproperty(QString, record_error, cxx_name = "recordError")]
        /// The microphone is closed and the recording is kept (window minimised or hidden, lock).
        #[qproperty(bool, record_paused, cxx_name = "recordPaused")]
        /// `account|conversation` the recording is for (set by the interface; it outlives the
        /// pane that started it, so a paused recording is never lost from sight).
        #[qproperty(QString, record_owner, cxx_name = "recordOwner")]
        type Media = super::MediaRust;

        #[qinvokable]
        fn init(self: Pin<&mut Media>);
        /// The key of a file for the `...Info` and `...Url` calls.
        #[qinvokable]
        #[cxx_name = "fileKey"]
        fn file_key(
            self: &Media,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            attachment_id: &QString,
        ) -> QString;

        // ---- the image viewer and the gallery ----
        /// Fetches a picture and has the decoder process make a PNG of it. Only on this call.
        #[qinvokable]
        #[cxx_name = "viewImage"]
        fn view_image(
            self: &Media,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            attachment_id: &QString,
        );
        #[qinvokable]
        #[cxx_name = "pictureInfo"]
        fn picture_info(self: &Media, key: &QString, revision: i32) -> QString;
        #[qinvokable]
        #[cxx_name = "pictureUrl"]
        fn picture_url(self: &Media, key: &QString, revision: i32) -> QString;
        /// The files of the shown history of a conversation, newest first (JSON list).
        #[qinvokable]
        #[cxx_name = "filesJson"]
        fn files_json(self: &Media, account_id: &QString, conv_id: &QString) -> QString;

        // ---- voice messages ----
        #[qinvokable]
        #[cxx_name = "loadVoice"]
        fn load_voice(
            self: &Media,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            attachment_id: &QString,
        );
        #[qinvokable]
        #[cxx_name = "voiceInfo"]
        fn voice_info(self: &Media, key: &QString, revision: i32) -> QString;
        #[qinvokable]
        fn play(self: Pin<&mut Media>, key: &QString, from_ms: i32);
        #[qinvokable]
        fn pause(self: Pin<&mut Media>);
        #[qinvokable]
        fn resume(self: Pin<&mut Media>);
        #[qinvokable]
        fn stop(self: Pin<&mut Media>);
        #[qinvokable]
        fn seek(self: Pin<&mut Media>, ms: i32);
        #[qinvokable]
        #[cxx_name = "setPlaybackSpeed"]
        fn set_playback_speed(self: Pin<&mut Media>, speed: f64);
        /// Looks at the devices; the interface calls it a few times a second while it plays or
        /// records.
        #[qinvokable]
        fn poll(self: Pin<&mut Media>);

        // ---- recording ----
        /// The backend of the account has voice messages (the record button needs it).
        #[qinvokable]
        #[cxx_name = "canRecord"]
        fn can_record(self: &Media, account_id: &QString) -> bool;
        /// Opens the microphone. Only after a click and the consent text.
        #[qinvokable]
        #[cxx_name = "recordStart"]
        fn record_start(self: Pin<&mut Media>, account_id: &QString);
        /// Closes the microphone and sends the recording as a voice message.
        #[qinvokable]
        #[cxx_name = "recordSend"]
        fn record_send(self: Pin<&mut Media>, account_id: &QString, conv_id: &QString);
        /// Closes the microphone and drops the recording.
        #[qinvokable]
        #[cxx_name = "recordCancel"]
        fn record_cancel(self: Pin<&mut Media>);
        /// Closes the microphone and keeps the recording.
        #[qinvokable]
        #[cxx_name = "recordPause"]
        fn record_pause(self: Pin<&mut Media>);
        /// Opens the microphone again for a paused recording. Only after a click.
        #[qinvokable]
        #[cxx_name = "recordResume"]
        fn record_resume(self: Pin<&mut Media>);
        /// The longest recording in seconds.
        #[qinvokable]
        #[cxx_name = "maxRecordSeconds"]
        fn max_record_seconds(self: &Media) -> i32;
    }

    impl cxx_qt::Threading for Media {}
}

use core::pin::Pin;
use std::sync::OnceLock;

use cxx::UniquePtr;
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;

use crate::core::media::{MediaCommand, Pcm};
use crate::core::voice::{
    AudioError, AudioSink, AudioSource, ClockSink, ClockSource, Player, Recorder, to_record_format,
};

static FAKE_AUDIO: OnceLock<bool> = OnceLock::new();

/// Plays and records nothing (the demo, tests, `WHINCHAT_FAKE_AUDIO=1`). Call before the first use.
pub fn use_fake_audio(on: bool) {
    let _ = FAKE_AUDIO.set(on);
}

fn fake_audio() -> bool {
    *FAKE_AUDIO.get_or_init(|| std::env::var_os("WHINCHAT_FAKE_AUDIO").is_some())
}

/// The Qt sound output as an `AudioSink`.
struct QtSink(UniquePtr<qobject::AudioOut>);

impl AudioSink for QtSink {
    fn start(&mut self, pcm: &[i16]) -> Result<(), AudioError> {
        match self.0.pin_mut().start(pcm) {
            0 => Ok(()),
            1 => Err(AudioError::NoDevice),
            _ => Err(AudioError::Failed),
        }
    }
    fn pause(&mut self) {
        self.0.pin_mut().pause();
    }
    fn resume(&mut self) {
        self.0.pin_mut().resume();
    }
    fn stop(&mut self) {
        self.0.pin_mut().stop();
    }
    fn played_us(&self) -> u64 {
        self.0.played_us()
    }
    fn finished(&self) -> bool {
        self.0.finished()
    }
}

/// The Qt microphone as an `AudioSource`: 48 kHz mono when the device has it, else converted.
struct QtSource(UniquePtr<qobject::AudioIn>);

impl AudioSource for QtSource {
    fn start(&mut self) -> Result<(), AudioError> {
        match self.0.pin_mut().begin() {
            0 => Ok(()),
            1 => Err(AudioError::NoDevice),
            _ => Err(AudioError::Failed),
        }
    }
    fn drain(&mut self) -> Vec<i16> {
        let chunk = self.0.pin_mut().drain();
        let rate = u32::try_from(self.0.rate()).unwrap_or(0);
        // shortcut: converted chunk by chunk (no filter state); only for devices that do not
        // give 48 kHz mono, upgrade to a streaming resampler if that turns out audible.
        to_record_format(&chunk, 1, rate)
    }
    fn stop(&mut self) {
        self.0.pin_mut().end();
    }
}

#[derive(Default)]
pub struct MediaRust {
    revision: i32,
    playing_key: QString,
    playing: bool,
    paused: bool,
    position_ms: i32,
    speed: f64,
    play_error: QString,
    recording: bool,
    record_ms: i32,
    record_level: f64,
    record_limit: bool,
    record_error: QString,
    record_paused: bool,
    record_owner: QString,
    player: Option<Player>,
    recorder: Option<Recorder>,
}

fn q(v: &str) -> QString {
    QString::from(v)
}

fn s(v: &QString) -> String {
    v.to_string()
}

fn send(c: MediaCommand) {
    if let Some(core) = super::core() {
        core.media(c);
    }
}

impl MediaRust {
    fn player(&mut self) -> &mut Player {
        self.player.get_or_insert_with(|| {
            let sink: Box<dyn AudioSink> = if fake_audio() {
                Box::new(ClockSink::new(crate::core::voice::wall_clock()))
            } else {
                Box::new(QtSink(qobject::new_audio_out()))
            };
            Player::new(sink)
        })
    }

    fn recorder(&mut self) -> &mut Recorder {
        self.recorder.get_or_insert_with(|| {
            let source: Box<dyn AudioSource> = if fake_audio() {
                Box::new(ClockSource::new(crate::core::voice::wall_clock()))
            } else {
                Box::new(QtSource(qobject::new_audio_in()))
            };
            Recorder::new(source)
        })
    }
}

impl qobject::Media {
    pub fn init(mut self: Pin<&mut Self>) {
        self.as_mut().set_speed(1.0);
        super::register_refresher(self.qt_thread(), Self::refresh);
        self.refresh();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let revision = i32::try_from(core.media_revision() % 1_000_000_000).unwrap_or(0);
        self.as_mut().set_revision(revision);
        // A clip the core dropped (the panic lock) stops playing.
        let key = s(self.playing_key());
        if !key.is_empty() && core.voice_clip(&key).is_none() {
            self.as_mut().stop();
        }
    }

    pub fn file_key(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        attachment_id: &QString,
    ) -> QString {
        q(&crate::core::file_key(
            &s(account_id),
            &s(conv_id),
            &s(message_id),
            &s(attachment_id),
        ))
    }

    pub fn view_image(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        attachment_id: &QString,
    ) {
        send(MediaCommand::ViewImage {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
            attachment: s(attachment_id),
        });
    }

    pub fn picture_info(&self, key: &QString, _revision: i32) -> QString {
        super::core().map_or_else(|| q(r#"{"state":"none"}"#), |c| q(&c.picture_info(&s(key))))
    }

    pub fn picture_url(&self, key: &QString, _revision: i32) -> QString {
        super::core().map_or_else(QString::default, |c| q(&c.picture_url(&s(key))))
    }

    pub fn files_json(&self, account_id: &QString, conv_id: &QString) -> QString {
        super::core().map_or_else(
            || q("[]"),
            |c| q(&c.conversation_files(&s(account_id), &s(conv_id))),
        )
    }

    pub fn load_voice(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        attachment_id: &QString,
    ) {
        send(MediaCommand::LoadVoice {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
            attachment: s(attachment_id),
        });
    }

    pub fn voice_info(&self, key: &QString, _revision: i32) -> QString {
        super::core().map_or_else(|| q(r#"{"state":"none"}"#), |c| q(&c.voice_info(&s(key))))
    }

    pub fn play(mut self: Pin<&mut Self>, key: &QString, from_ms: i32) {
        let key = s(key);
        let Some(clip) = super::core().and_then(|c| c.voice_clip(&key)) else {
            return;
        };
        let from = u32::try_from(from_ms).unwrap_or(0);
        let _ = self.as_mut().rust_mut().player().play(&key, clip, from);
        self.poll();
    }

    pub fn pause(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().player().pause();
        self.poll();
    }

    pub fn resume(mut self: Pin<&mut Self>) {
        let _ = self.as_mut().rust_mut().player().resume();
        self.poll();
    }

    pub fn stop(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().player().stop();
        self.poll();
    }

    pub fn seek(mut self: Pin<&mut Self>, ms: i32) {
        let _ = self
            .as_mut()
            .rust_mut()
            .player()
            .seek(u32::try_from(ms).unwrap_or(0));
        self.poll();
    }

    pub fn set_playback_speed(mut self: Pin<&mut Self>, speed: f64) {
        let _ = self.as_mut().rust_mut().player().set_speed(speed as f32);
        self.poll();
    }

    pub fn poll(mut self: Pin<&mut Self>) {
        let v = self.as_mut().rust_mut().player().poll();
        let error = self.as_mut().rust_mut().player().take_error();
        self.as_mut().set_playing_key(q(&v.key));
        self.as_mut().set_playing(v.playing);
        self.as_mut().set_paused(v.paused);
        self.as_mut()
            .set_position_ms(i32::try_from(v.position_ms).unwrap_or(i32::MAX));
        self.as_mut().set_speed(f64::from(v.speed));
        if !error.is_empty() {
            self.as_mut().set_play_error(q(error));
        } else if v.playing {
            self.as_mut().set_play_error(QString::default());
        }
        if self.rust().recorder.is_some() {
            let r = self.as_mut().rust_mut().recorder().poll();
            self.as_mut().set_recording(r.recording);
            self.as_mut()
                .set_record_ms(i32::try_from(r.elapsed_ms).unwrap_or(i32::MAX));
            self.as_mut().set_record_level(f64::from(r.level));
            self.as_mut().set_record_limit(r.at_limit);
            self.as_mut().set_record_paused(r.paused);
            if !r.recording {
                self.as_mut().set_record_owner(QString::default());
            }
        }
    }

    pub fn can_record(&self, account_id: &QString) -> bool {
        super::core().is_some_and(|c| c.voice_messages_allowed(&s(account_id)))
    }

    pub fn record_start(mut self: Pin<&mut Self>, account_id: &QString) {
        self.as_mut().set_record_error(QString::default());
        let allowed = super::core().is_some_and(|c| c.voice_messages_allowed(&s(account_id)));
        if !allowed {
            self.as_mut().set_record_error(q("voice-error-off"));
            return;
        }
        // The microphone and the player do not run at once.
        self.as_mut().rust_mut().player().stop();
        match self.as_mut().rust_mut().recorder().start() {
            Ok(()) => self.poll(),
            Err(e) => self.as_mut().set_record_error(q(e.key(true))),
        }
    }

    pub fn record_send(mut self: Pin<&mut Self>, account_id: &QString, conv_id: &QString) {
        let result = self.as_mut().rust_mut().recorder().finish();
        match result {
            Ok(bytes) => send(MediaCommand::SendVoice {
                account: s(account_id),
                conversation: s(conv_id),
                pcm: Pcm(bytes),
            }),
            Err(crate::core::voice::RecordingError::TooShort) => {
                self.as_mut().set_record_error(q("voice-error-short"));
            }
            Err(crate::core::voice::RecordingError::NotRecording) => {}
        }
        self.poll();
    }

    pub fn record_cancel(mut self: Pin<&mut Self>) {
        if self.rust().recorder.is_some() {
            self.as_mut().rust_mut().recorder().cancel();
        }
        self.poll();
    }

    pub fn record_pause(mut self: Pin<&mut Self>) {
        if self.rust().recorder.is_some() {
            self.as_mut().rust_mut().recorder().pause();
        }
        self.poll();
    }

    pub fn record_resume(mut self: Pin<&mut Self>) {
        if self.rust().recorder.is_none() {
            return;
        }
        // The microphone and the player do not run at once.
        self.as_mut().rust_mut().player().stop();
        if let Err(e) = self.as_mut().rust_mut().recorder().resume() {
            self.as_mut().set_record_error(q(e.key(true)));
        } else {
            self.as_mut().set_record_error(QString::default());
        }
        self.poll();
    }

    pub fn max_record_seconds(&self) -> i32 {
        i32::try_from(crate::core::Core::max_voice_seconds()).unwrap_or(300)
    }
}
