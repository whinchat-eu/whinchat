// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Token storage and management

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The longest lifetime a token's `expires_in` counts for. Microsoft's
/// tokens last a day at most; a larger value (a malformed answer) is cut
/// to this rather than overflowing the expiry arithmetic (TASK-0471).
pub const MAX_LIFETIME_SECS: u64 = 30 * 24 * 3600;

/// The longest lifetime a new token counts for: [`MAX_LIFETIME_SECS`], or
/// in a test-harness build `WHINCHAT_TEST_TOKEN_LIFETIME` seconds (a live check
/// sees the tokens refresh across an expiry; release builds ignore it).
fn max_lifetime_secs() -> u64 {
    crate::dev_env_string("WHINCHAT_TEST_TOKEN_LIFETIME")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map_or(MAX_LIFETIME_SECS, |s| s.min(MAX_LIFETIME_SECS))
}

/// A token's lifetime from its `expires_in` seconds, clamped to
/// [`MAX_LIFETIME_SECS`].
pub fn lifetime(expires_in_secs: u64) -> Duration {
    Duration::from_secs(expires_in_secs.min(max_lifetime_secs()))
}

/// When a token that lasts `expires_in_secs` from `start` expires, never
/// overflowing (`start` itself if the sum can't be had: renewed at once).
pub fn deadline(start: Instant, expires_in_secs: u64) -> Instant {
    start
        .checked_add(lifetime(expires_in_secs))
        .unwrap_or(start)
}

/// Seconds since the UNIX epoch; 0 on a clock set before 1970.
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Stored access token
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredToken {
    pub token: String,
    pub expires_at: Option<u64>,
}

/// A secret's stand-in in `Debug` output: its length only, so a debug
/// print or log line never holds a token.
pub struct Redacted<'a>(pub &'a str);

impl std::fmt::Debug for Redacted<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<redacted, {} chars>", self.0.len())
    }
}

/// An optional secret's stand-in in `Debug` output.
pub fn redacted(secret: &Option<String>) -> Option<Redacted<'_>> {
    secret.as_deref().map(Redacted)
}

impl std::fmt::Debug for StoredToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredToken")
            .field("token", &Redacted(&self.token))
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl StoredToken {
    pub fn new(token: String, expires_in_secs: Option<u64>) -> Self {
        let expires_at =
            expires_in_secs.map(|secs| unix_now().saturating_add(secs.min(max_lifetime_secs())));

        Self { token, expires_at }
    }

    /// The lesser of `monotonic` seconds left and what the wall clock
    /// leaves (when the expiry is known): after a suspend the monotonic
    /// clock has more left than the service counts.
    pub fn secs_left(&self, monotonic: u64) -> u64 {
        self.expires_at.map_or(monotonic, |exp| {
            monotonic.min(exp.saturating_sub(unix_now()))
        })
    }

    pub fn is_expired(&self) -> bool {
        match self.expires_at {
            // Consider expired if less than 5 minutes remaining
            Some(exp) => unix_now().saturating_add(300) >= exp,
            None => false,
        }
    }
}

/// Token store trait for different storage backends
pub trait TokenStore {
    fn get_access_token(&self) -> Option<StoredToken>;
    fn set_access_token(&mut self, token: String, expires_in: Option<u64>);
    fn get_refresh_token(&self) -> Option<String>;
    fn set_refresh_token(&mut self, token: String);
    fn clear_tokens(&mut self);
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    /// M6: an `expires_in` from the network can't overflow the expiry
    /// arithmetic (a wrapped sum made the token look expired for ever; an
    /// `Instant` sum panicked).
    #[test]
    fn a_huge_lifetime_is_clamped_not_overflowed() {
        let t = StoredToken::new("t".into(), Some(u64::MAX));
        let exp = t.expires_at.unwrap();
        let now = unix_now();
        assert!(exp > now && exp <= now + MAX_LIFETIME_SECS, "{exp}");
        assert!(!t.is_expired());
        // A stored expiry at the very end of time isn't expired either.
        let far = StoredToken {
            token: "t".into(),
            expires_at: Some(u64::MAX),
        };
        assert!(!far.is_expired());
        assert_eq!(lifetime(u64::MAX), Duration::from_secs(MAX_LIFETIME_SECS));
        assert_eq!(lifetime(3599), Duration::from_secs(3599));
        let start = Instant::now();
        assert_eq!(
            deadline(start, u64::MAX),
            start + Duration::from_secs(MAX_LIFETIME_SECS)
        );
        assert_eq!(deadline(start, 60), start + Duration::from_secs(60));
    }

    #[test]
    fn a_short_lifetime_is_expired_within_five_minutes() {
        assert!(StoredToken::new("t".into(), Some(299)).is_expired());
        assert!(!StoredToken::new("t".into(), Some(3599)).is_expired());
        assert!(!StoredToken::new("t".into(), None).is_expired());
    }
}
