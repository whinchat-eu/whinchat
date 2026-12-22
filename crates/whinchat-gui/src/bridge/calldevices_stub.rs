//! TO BE REPLACED by the device layer of calls (the `devices` work): the QObject `CallDevices`
//! as the settings page "Calls" and the call windows use it. This stub holds synthetic lists and
//! opens nothing: no microphone, no camera, no speaker. The members (names and meaning) are the
//! contract the device layer has to keep; `tools/qml-preview/.../impl/CallDevices.qml` is the
//! mock of the same contract.

// The generated property code compares the doubles it holds.
#![allow(clippy::float_cmp)]

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        /// `[{"id","name"}]`
        #[qproperty(QString, microphones_json, cxx_name = "microphonesJson")]
        #[qproperty(QString, speakers_json, cxx_name = "speakersJson")]
        #[qproperty(QString, cameras_json, cxx_name = "camerasJson")]
        /// The ids of the chosen devices (`""`: the system's default).
        #[qproperty(QString, microphone)]
        #[qproperty(QString, speaker)]
        #[qproperty(QString, camera)]
        /// Microphone level 0 to 1 while `levelOn`.
        #[qproperty(f64, level)]
        #[qproperty(bool, level_on, cxx_name = "levelOn")]
        #[qproperty(bool, preview_on, cxx_name = "previewOn")]
        /// The camera picture as an image URL while `previewOn`, `""` otherwise.
        #[qproperty(QString, preview_url, cxx_name = "previewUrl")]
        /// The name of a device that went away during a call, `""` for none.
        #[qproperty(QString, lost)]
        #[qproperty(bool, push_to_talk_on, cxx_name = "pushToTalkOn")]
        #[qproperty(bool, ptt_down, cxx_name = "pttDown")]
        type CallDevices = super::CallDevicesRust;

        #[qinvokable]
        fn init(self: Pin<&mut CallDevices>);
        #[qinvokable]
        #[cxx_name = "selectMicrophone"]
        fn select_microphone(self: Pin<&mut CallDevices>, id: &QString);
        #[qinvokable]
        #[cxx_name = "selectSpeaker"]
        fn select_speaker(self: Pin<&mut CallDevices>, id: &QString);
        #[qinvokable]
        #[cxx_name = "selectCamera"]
        fn select_camera(self: Pin<&mut CallDevices>, id: &QString);
        #[qinvokable]
        #[cxx_name = "startLevel"]
        fn start_level(self: Pin<&mut CallDevices>);
        #[qinvokable]
        #[cxx_name = "stopLevel"]
        fn stop_level(self: Pin<&mut CallDevices>);
        #[qinvokable]
        #[cxx_name = "startPreview"]
        fn start_preview(self: Pin<&mut CallDevices>);
        #[qinvokable]
        #[cxx_name = "stopPreview"]
        fn stop_preview(self: Pin<&mut CallDevices>);
        #[qinvokable]
        #[cxx_name = "setPushToTalk"]
        fn set_push_to_talk(self: Pin<&mut CallDevices>, on: bool);
        #[qinvokable]
        #[cxx_name = "pttPressed"]
        fn ptt_pressed(self: Pin<&mut CallDevices>, down: bool);
        /// The ring of an incoming call, through the chosen speaker.
        #[qinvokable]
        #[cxx_name = "playRing"]
        fn play_ring(self: Pin<&mut CallDevices>, volume: i32);
        #[qinvokable]
        #[cxx_name = "stopRing"]
        fn stop_ring(self: Pin<&mut CallDevices>);
    }
}

use core::pin::Pin;

use cxx_qt_lib::QString;

pub struct CallDevicesRust {
    microphones_json: QString,
    speakers_json: QString,
    cameras_json: QString,
    microphone: QString,
    speaker: QString,
    camera: QString,
    level: f64,
    level_on: bool,
    preview_on: bool,
    preview_url: QString,
    lost: QString,
    push_to_talk_on: bool,
    ptt_down: bool,
}

impl Default for CallDevicesRust {
    fn default() -> Self {
        let list = |name: &str, id: &str| {
            QString::from(format!(r#"[{{"id":"{id}","name":"{name}"}}]"#).as_str())
        };
        Self {
            microphones_json: list("Synthetic microphone", "synthetic-mic"),
            speakers_json: list("Synthetic speaker", "synthetic-speaker"),
            cameras_json: list("Synthetic camera", "synthetic-camera"),
            microphone: QString::default(),
            speaker: QString::default(),
            camera: QString::default(),
            level: 0.0,
            level_on: false,
            preview_on: false,
            preview_url: QString::default(),
            lost: QString::default(),
            push_to_talk_on: false,
            ptt_down: false,
        }
    }
}

impl qobject::CallDevices {
    pub fn init(self: Pin<&mut Self>) {}
    pub fn select_microphone(mut self: Pin<&mut Self>, id: &QString) {
        self.as_mut().set_microphone(id.clone());
    }
    pub fn select_speaker(mut self: Pin<&mut Self>, id: &QString) {
        self.as_mut().set_speaker(id.clone());
    }
    pub fn select_camera(mut self: Pin<&mut Self>, id: &QString) {
        self.as_mut().set_camera(id.clone());
    }
    pub fn start_level(mut self: Pin<&mut Self>) {
        self.as_mut().set_level_on(true);
    }
    pub fn stop_level(mut self: Pin<&mut Self>) {
        self.as_mut().set_level_on(false);
        self.as_mut().set_level(0.0);
    }
    pub fn start_preview(mut self: Pin<&mut Self>) {
        self.as_mut().set_preview_on(true);
    }
    pub fn stop_preview(mut self: Pin<&mut Self>) {
        self.as_mut().set_preview_on(false);
    }
    pub fn set_push_to_talk(mut self: Pin<&mut Self>, on: bool) {
        self.as_mut().set_push_to_talk_on(on);
    }
    pub fn ptt_pressed(mut self: Pin<&mut Self>, down: bool) {
        self.as_mut().set_ptt_down(down);
    }
    pub fn play_ring(self: Pin<&mut Self>, _volume: i32) {}
    pub fn stop_ring(self: Pin<&mut Self>) {}
}
