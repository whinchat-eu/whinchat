//! What the person chose for the ring of a call (settings file `gui.json`, key `calls`): ring
//! sound and its volume and the desktop notification of an incoming call. Plain logic; nothing is
//! read or written here. Devices, echo cancellation, noise suppression and push to talk live in
//! `devices/prefs.rs`, "Hide my IP address" is `Settings::calls_hide_ip`.
//!
//! The values belong to this computer, so the settings export leaves them out, like the comfort
//! data (`backup.rs`).

use serde_json::{Value, json};

/// Version of the stored `calls` object.
pub const VERSION: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallPrefs {
    /// An incoming call rings (a sound) when the rules for notifications allow it. Stored for
    /// the ring tone; nothing plays one yet and the settings page does not offer the switch.
    pub ring_sound: bool,
    /// Volume of the ring, 0 to 100 (stored, see `ring_sound`).
    pub ring_volume: u8,
    /// An incoming call also asks the desktop for a notification (a call that rings in the
    /// window of its own needs none).
    pub notify: bool,
}

impl Default for CallPrefs {
    fn default() -> Self {
        Self {
            ring_sound: true,
            ring_volume: 70,
            notify: true,
        }
    }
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
        if let Some(n) = v.get("ringVolume").and_then(Value::as_u64) {
            p.ring_volume = u8::try_from(n.min(100)).unwrap_or(100);
        }
        p
    }

    pub fn to_value(&self) -> Value {
        json!({
            "version": VERSION,
            "ringSound": self.ring_sound,
            "ringVolume": self.ring_volume,
            "notify": self.notify,
        })
    }

    /// Sets one value by its name (`ringSound`, `ringVolume`, ...). `false` for an unknown name or
    /// a value that does not fit; nothing changes then.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let on = || match value {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        };
        match key {
            "ringSound" => on().map(|b| self.ring_sound = b).is_some(),
            "notify" => on().map(|b| self.notify = b).is_some(),
            "ringVolume" => value
                .parse::<u8>()
                .ok()
                .filter(|n| *n <= 100)
                .map(|n| self.ring_volume = n)
                .is_some(),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_ring_and_notify() {
        let p = CallPrefs::default();
        assert!(p.ring_sound && p.notify);
        assert_eq!(p.ring_volume, 70);
    }

    #[test]
    fn a_value_survives_the_round_trip() {
        let mut p = CallPrefs::default();
        assert!(p.set("ringVolume", "35"));
        assert!(p.set("notify", "false"));
        assert_eq!(CallPrefs::from_value(&p.to_value()), p);
    }

    #[test]
    fn what_does_not_fit_changes_nothing() {
        let mut p = CallPrefs::default();
        for (k, v) in [
            ("ringSound", "yes"),
            ("ringVolume", "101"),
            ("ringVolume", "-1"),
            ("ringVolume", "x"),
            // The devices and the hidden address have their own homes.
            ("hideIp", "true"),
            ("pttKey", "F9"),
            ("echoCancel", "true"),
            ("unknown", "true"),
        ] {
            assert!(!p.set(k, v), "{k}={v}");
        }
        assert_eq!(p, CallPrefs::default());
    }

    #[test]
    fn a_damaged_or_newer_file_gives_the_defaults() {
        assert_eq!(CallPrefs::from_value(&Value::Null), CallPrefs::default());
        let newer = json!({"version": 2, "ringVolume": 5});
        assert_eq!(CallPrefs::from_value(&newer), CallPrefs::default());
        let hostile = json!({"version": 1, "ringVolume": 9999, "ringSound": "yes"});
        let p = CallPrefs::from_value(&hostile);
        assert_eq!((p.ring_volume, p.ring_sound), (100, true));
    }
}
