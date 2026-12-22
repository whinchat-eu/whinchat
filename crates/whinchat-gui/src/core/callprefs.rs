//! What the person chose for calls (settings file `gui.json`, key `calls`): ring sound and its
//! volume, the desktop notification of an incoming call, echo cancellation, noise suppression,
//! push to talk and "Hide my IP address". Plain logic; nothing is read or written here.
//!
//! The values belong to this computer (a key chord, devices' behaviour), so the settings export
//! leaves them out, like the comfort data (`backup.rs`).

use serde_json::{Value, json};

/// Version of the stored `calls` object.
pub const VERSION: u64 = 1;
/// The longest key chord kept (`Ctrl+Alt+Shift+F12` is 19).
const MAX_KEY_CHARS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallPrefs {
    /// An incoming call rings (a sound) when the rules for notifications allow it.
    pub ring_sound: bool,
    /// Volume of the ring, 0 to 100.
    pub ring_volume: u8,
    /// An incoming call also asks the desktop for a notification (a call that rings in the
    /// window of its own needs none).
    pub notify: bool,
    pub echo_cancel: bool,
    pub noise_suppress: bool,
    /// The microphone is open only while the push-to-talk key is held.
    pub ptt_enabled: bool,
    /// The key chord of push to talk as the interface writes it (`F9`, `Ctrl+Space`).
    pub ptt_key: String,
    /// Relay only: the other side never sees this computer's address.
    pub hide_ip: bool,
}

impl Default for CallPrefs {
    fn default() -> Self {
        Self {
            ring_sound: true,
            ring_volume: 70,
            notify: true,
            echo_cancel: true,
            noise_suppress: true,
            ptt_enabled: false,
            ptt_key: String::new(),
            hide_ip: false,
        }
    }
}

/// A key chord that is safe to keep: letters, digits, `+` and nothing else.
fn chord_ok(k: &str) -> bool {
    k.chars().count() <= MAX_KEY_CHARS
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '+')
        && !k.starts_with('+')
        && !k.contains("++")
}

impl CallPrefs {
    /// Reads the `calls` value of the settings file; whatever is missing or wrong is the
    /// default, a newer version is not understood.
    pub fn from_value(v: &Value) -> Self {
        let mut p = Self::default();
        if v.get("version").and_then(Value::as_u64) != Some(VERSION) {
            return p;
        }
        let flag = |k: &str, d: bool| v.get(k).and_then(Value::as_bool).unwrap_or(d);
        p.ring_sound = flag("ringSound", p.ring_sound);
        p.notify = flag("notify", p.notify);
        p.echo_cancel = flag("echoCancel", p.echo_cancel);
        p.noise_suppress = flag("noiseSuppress", p.noise_suppress);
        p.ptt_enabled = flag("pttEnabled", p.ptt_enabled);
        p.hide_ip = flag("hideIp", p.hide_ip);
        if let Some(n) = v.get("ringVolume").and_then(Value::as_u64) {
            p.ring_volume = u8::try_from(n.min(100)).unwrap_or(100);
        }
        if let Some(k) = v
            .get("pttKey")
            .and_then(Value::as_str)
            .filter(|k| chord_ok(k))
        {
            p.ptt_key = k.to_string();
        }
        p
    }

    pub fn to_value(&self) -> Value {
        json!({
            "version": VERSION,
            "ringSound": self.ring_sound,
            "ringVolume": self.ring_volume,
            "notify": self.notify,
            "echoCancel": self.echo_cancel,
            "noiseSuppress": self.noise_suppress,
            "pttEnabled": self.ptt_enabled,
            "pttKey": self.ptt_key,
            "hideIp": self.hide_ip,
        })
    }

    /// Sets one value by its name (`hideIp`, `ringVolume`, ...). `false` for an unknown name or a
    /// value that does not fit; nothing changes then.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let on = || match value {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        };
        match key {
            "ringSound" => on().map(|b| self.ring_sound = b).is_some(),
            "notify" => on().map(|b| self.notify = b).is_some(),
            "echoCancel" => on().map(|b| self.echo_cancel = b).is_some(),
            "noiseSuppress" => on().map(|b| self.noise_suppress = b).is_some(),
            "pttEnabled" => on().map(|b| self.ptt_enabled = b).is_some(),
            "hideIp" => on().map(|b| self.hide_ip = b).is_some(),
            "ringVolume" => value
                .parse::<u8>()
                .ok()
                .filter(|n| *n <= 100)
                .map(|n| self.ring_volume = n)
                .is_some(),
            "pttKey" if value.is_empty() || chord_ok(value) => {
                self.ptt_key = value.to_string();
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_ring_and_share_the_address_but_record_nothing() {
        let p = CallPrefs::default();
        assert!(p.ring_sound && p.notify && p.echo_cancel && p.noise_suppress);
        assert!(!p.ptt_enabled && !p.hide_ip && p.ptt_key.is_empty());
    }

    #[test]
    fn a_value_survives_the_round_trip() {
        let mut p = CallPrefs::default();
        assert!(p.set("hideIp", "true"));
        assert!(p.set("ringVolume", "35"));
        assert!(p.set("pttKey", "Ctrl+F9"));
        assert!(p.set("pttEnabled", "true"));
        assert_eq!(CallPrefs::from_value(&p.to_value()), p);
    }

    #[test]
    fn what_does_not_fit_changes_nothing() {
        let mut p = CallPrefs::default();
        for (k, v) in [
            ("hideIp", "yes"),
            ("ringVolume", "101"),
            ("ringVolume", "-1"),
            ("ringVolume", "x"),
            ("pttKey", "Ctrl+Alt+<script>"),
            ("pttKey", "+F9"),
            ("pttKey", "Ctrl++F9"),
            ("pttKey", &"A".repeat(41)),
            ("unknown", "true"),
        ] {
            assert!(!p.set(k, v), "{k}={v}");
        }
        assert_eq!(p, CallPrefs::default());
        // An empty chord clears the key.
        assert!(p.set("pttKey", "F9") && p.set("pttKey", ""));
        assert!(p.ptt_key.is_empty());
    }

    #[test]
    fn a_damaged_or_newer_file_gives_the_defaults() {
        assert_eq!(CallPrefs::from_value(&Value::Null), CallPrefs::default());
        let newer = json!({"version": 2, "hideIp": true});
        assert_eq!(CallPrefs::from_value(&newer), CallPrefs::default());
        let hostile = json!({"version": 1, "ringVolume": 9999, "pttKey": "<x>", "hideIp": "yes"});
        let p = CallPrefs::from_value(&hostile);
        assert_eq!(
            (p.ring_volume, p.ptt_key.as_str(), p.hide_ip),
            (100, "", false)
        );
    }
}
