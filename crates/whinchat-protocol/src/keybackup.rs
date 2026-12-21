//! Server-side backup of the keys of end-to-end encryption, restored with a
//! recovery key.
//!
//! The backup is opt-in: nothing is backed up until the person asks for it
//! (`enable_key_backup`). The backend hands the recovery key out once, when
//! the backup is set up; it is never stored by Whinchat, and it must not end
//! up in logs or in the traffic log. [`RecoveryKey`] makes that hard to get
//! wrong: its `Debug` output is redacted and its text is erased on drop.

use zeroize::Zeroize;

/// A recovery key (or a recovery passphrase the person typed). The text is
/// a secret: it has no `Display`, `Debug` shows nothing, and the memory is
/// overwritten when the value is dropped.
#[derive(serde::Serialize, serde::Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(transparent)]
pub struct RecoveryKey(String);

impl RecoveryKey {
    #[must_use]
    pub fn new(text: String) -> Self {
        Self(text)
    }

    /// The secret text; use it only to hand it to the person or to the
    /// service, never to log it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryKey(<redacted>)")
    }
}

impl Drop for RecoveryKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Where the key backup of an account stands.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyBackupState {
    /// Not known (yet).
    Unknown,
    /// There is no backup: the person did not ask for one.
    Disabled,
    /// A backup exists, but this device lacks its secrets: `restore_key_backup`
    /// with the recovery key fixes that.
    Incomplete,
    /// A backup exists and this device has everything it needs.
    Enabled,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_never_shows_in_debug_output() {
        let k = RecoveryKey::new("EsTc 1234".into());
        assert!(!format!("{k:?}").contains("1234"));
        assert!(!format!("{:?}", Some(&k)).contains("EsTc"));
        assert_eq!(k.expose(), "EsTc 1234");
    }
}
