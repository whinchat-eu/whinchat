//! What the person chose about devices, in `devices.json` beside the settings file: the ids of the
//! microphone, the speaker and the camera (names of devices, no secrets), the processing
//! switches and push-to-talk. Kept apart from `gui.json` like the privacy choices, so that a
//! settings export or import neither carries nor changes them. Broken values give the defaults.

use std::path::Path;

use serde_json::{Value, json};

use super::{MAX_ID_LEN, valid_id};

/// The file is a few lines; a bigger one is not ours.
const MAX_FILE: u64 = 16 * 1024;

/// The keys that can be a push-to-talk key, as text and as the Qt key code.
const PTT_KEYS: &[(&str, i32)] = &[
    ("Space", 0x20),
    ("Control", 0x0100_0021),
    ("Shift", 0x0100_0020),
    ("Alt", 0x0100_0023),
    ("CapsLock", 0x0100_0024),
];

/// The Qt key code of a push-to-talk key (`Space`, a letter or digit, `F1`..`F12`, `Control`,
/// `Shift`, `Alt`, `CapsLock`); `None` for anything else.
#[must_use]
pub fn ptt_key_code(key: &str) -> Option<i32> {
    if let Some((_, c)) = PTT_KEYS.iter().find(|(n, _)| *n == key) {
        return Some(*c);
    }
    let b = key.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_uppercase() || b[0].is_ascii_digit()) {
        return Some(i32::from(b[0]));
    }
    let n: i32 = key.strip_prefix('F')?.parse().ok()?;
    ((1..=12).contains(&n) && key == format!("F{n}")).then_some(0x0100_0030 + n - 1)
}

/// The text of a push-to-talk key for a Qt key code (the reverse of [`ptt_key_code`]).
#[must_use]
pub fn ptt_key_name(code: i32) -> Option<String> {
    if let Some((n, _)) = PTT_KEYS.iter().find(|(_, c)| *c == code) {
        return Some((*n).to_string());
    }
    if (0x41..=0x5a).contains(&code) || (0x30..=0x39).contains(&code) {
        return u8::try_from(code).ok().map(|b| char::from(b).to_string());
    }
    if (0x0100_0030..=0x0100_003b).contains(&code) {
        return Some(format!("F{}", code - 0x0100_0030 + 1));
    }
    None
}

/// What the person chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePrefs {
    /// The id of the microphone; `""` is the system's default.
    pub microphone: String,
    pub speaker: String,
    pub camera: String,
    /// Takes what the speaker plays out of the microphone signal. Default on.
    pub echo_cancel: bool,
    /// Takes steady noise out of the microphone signal. Default on.
    pub noise_suppress: bool,
    /// Levels the voice. Default off (it can pump).
    pub auto_gain: bool,
    /// The microphone is silent unless the key is held, while a call window has the keyboard.
    pub push_to_talk: bool,
    pub ptt_key: String,
    /// The camera stops while the window is hidden and comes back when it is shown. Default on.
    pub camera_off_when_hidden: bool,
}

impl Default for DevicePrefs {
    fn default() -> Self {
        Self {
            microphone: String::new(),
            speaker: String::new(),
            camera: String::new(),
            echo_cancel: true,
            noise_suppress: true,
            auto_gain: false,
            push_to_talk: false,
            ptt_key: "Space".into(),
            camera_off_when_hidden: true,
        }
    }
}

impl DevicePrefs {
    /// Every value that is missing or wrong gives its default.
    pub fn from_value(v: &Value) -> Self {
        let d = Self::default();
        let flag = |k: &str, def: bool| v.get(k).and_then(Value::as_bool).unwrap_or(def);
        let id = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .filter(|s| s.len() <= MAX_ID_LEN && valid_id(s))
                .map_or_else(String::new, String::from)
        };
        Self {
            microphone: id("microphone"),
            speaker: id("speaker"),
            camera: id("camera"),
            echo_cancel: flag("echoCancel", d.echo_cancel),
            noise_suppress: flag("noiseSuppress", d.noise_suppress),
            auto_gain: flag("autoGain", d.auto_gain),
            push_to_talk: flag("pushToTalk", d.push_to_talk),
            ptt_key: v
                .get("pttKey")
                .and_then(Value::as_str)
                .filter(|k| ptt_key_code(k).is_some())
                .map_or(d.ptt_key, String::from),
            camera_off_when_hidden: flag("cameraOffWhenHidden", d.camera_off_when_hidden),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "version": 1,
            "microphone": self.microphone,
            "speaker": self.speaker,
            "camera": self.camera,
            "echoCancel": self.echo_cancel,
            "noiseSuppress": self.noise_suppress,
            "autoGain": self.auto_gain,
            "pushToTalk": self.push_to_talk,
            "pttKey": self.ptt_key,
            "cameraOffWhenHidden": self.camera_off_when_hidden,
        })
    }

    /// A missing, broken or oversized file gives the defaults.
    pub fn load(path: &Path) -> Self {
        crate::core::fsutil::read_bounded(path, MAX_FILE)
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map_or_else(Self::default, |v| Self::from_value(&v))
    }

    /// Writes the file atomically, private.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut text = serde_json::to_string_pretty(&self.to_value())?;
        text.push('\n');
        crate::core::fsutil::write_private_atomic(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_to_talk_keys_map_both_ways() {
        for key in [
            "Space", "V", "7", "F1", "F12", "Control", "CapsLock", "Alt", "Shift",
        ] {
            let code = ptt_key_code(key).unwrap_or_else(|| panic!("{key}"));
            assert_eq!(ptt_key_name(code).as_deref(), Some(key));
        }
        for bad in [
            "", "v", "F0", "F13", "F01", "Ctrl+V", "Enter", "VV", "Ä", "Escape",
        ] {
            assert_eq!(ptt_key_code(bad), None, "{bad}");
        }
        assert_eq!(ptt_key_name(0x0100_0000), None); // Escape
        assert_eq!(ptt_key_name(0x61), None); // lower case letter: Qt key codes are upper case
    }

    #[test]
    fn defaults_are_the_careful_ones() {
        let p = DevicePrefs::default();
        assert!(p.echo_cancel && p.noise_suppress && !p.auto_gain && !p.push_to_talk);
        assert!(p.camera_off_when_hidden);
        assert!(p.microphone.is_empty() && p.speaker.is_empty() && p.camera.is_empty());
    }

    #[test]
    fn save_and_load_round_trip_and_broken_values_give_defaults() {
        let dir = crate::core::settings::temp_dir("deviceprefs");
        let path = dir.join("devices.json");
        let p = DevicePrefs {
            microphone: "alsa_input.usb-1".into(),
            speaker: "alsa_output.pci-2".into(),
            camera: "video0".into(),
            echo_cancel: false,
            noise_suppress: false,
            auto_gain: true,
            push_to_talk: true,
            ptt_key: "F9".into(),
            camera_off_when_hidden: false,
        };
        p.save(&path).unwrap();
        assert_eq!(DevicePrefs::load(&path), p);
        std::fs::write(
            &path,
            r#"{"microphone":"a b","speaker":7,"camera":"ok-1","echoCancel":"yes","pttKey":"Enter","autoGain":true}"#,
        )
        .unwrap();
        let q = DevicePrefs::load(&path);
        assert_eq!(q.microphone, "");
        assert_eq!(q.speaker, "");
        assert_eq!(q.camera, "ok-1");
        assert!(q.echo_cancel, "a wrong type gives the default");
        assert!(q.auto_gain);
        assert_eq!(q.ptt_key, "Space");
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(DevicePrefs::load(&path), DevicePrefs::default());
        std::fs::write(&path, " ".repeat(20_000)).unwrap();
        assert_eq!(DevicePrefs::load(&path), DevicePrefs::default());
        std::fs::write(
            &path,
            format!(r#"{{"microphone":"{}"}}"#, "a".repeat(MAX_ID_LEN + 1)),
        )
        .unwrap();
        assert_eq!(DevicePrefs::load(&path).microphone, "");
    }
}
