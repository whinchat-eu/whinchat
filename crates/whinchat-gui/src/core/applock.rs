//! The passphrase of the app lock: a salted PBKDF2-HMAC-SHA-256 hash, never the passphrase, and the
//! delay after wrong tries. The lock screen is a barrier for someone at the keyboard of an unlocked
//! session; it is not a protection against code that runs as the same user (see
//! `docs/privacy-features.md`).

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD as B64;
use sha2::Sha256;

/// OWASP's figure for PBKDF2-HMAC-SHA-256. The tests of the whole program (an unoptimised build)
/// use a small number; what they check does not depend on it.
const ROUNDS: u32 = if cfg!(test) { 1000 } else { 600_000 };
/// A stored hash that asks for more rounds is not ours (the file could be made to stall us).
const MAX_ROUNDS: u32 = 5_000_000;
const SALT_BYTES: usize = 16;
const HASH_BYTES: usize = 32;
const PREFIX: &str = "pbkdf2-sha256";
/// A passphrase is at least this many characters and at most this many bytes.
pub const MIN_CHARS: usize = 8;
pub const MAX_BYTES: usize = 256;

pub fn valid_passphrase(pass: &str) -> bool {
    pass.chars().count() >= MIN_CHARS && pass.len() <= MAX_BYTES
}

fn derive(pass: &str, salt: &[u8], rounds: u32) -> [u8; HASH_BYTES] {
    pbkdf2::pbkdf2_hmac_array::<Sha256, HASH_BYTES>(pass.as_bytes(), salt, rounds)
}

fn make(pass: &str, rounds: u32) -> Option<String> {
    let mut salt = [0u8; SALT_BYTES];
    getrandom::fill(&mut salt).ok()?;
    let h = derive(pass, &salt, rounds);
    Some(format!(
        "{PREFIX}${rounds}${}${}",
        B64.encode(salt),
        B64.encode(h)
    ))
}

/// The text to store for `pass`; `None` when the passphrase is not acceptable or the system has
/// no randomness.
pub fn hash(pass: &str) -> Option<String> {
    valid_passphrase(pass).then(|| make(pass, ROUNDS)).flatten()
}

/// Whether `pass` is the passphrase of `stored`. Anything that is not a hash of ours is `false`.
pub fn verify(pass: &str, stored: &str) -> bool {
    let mut it = stored.split('$');
    let (Some(PREFIX), Some(rounds), Some(salt), Some(want), None) =
        (it.next(), it.next(), it.next(), it.next(), it.next())
    else {
        return false;
    };
    let (Ok(rounds), Ok(salt), Ok(want)) =
        (rounds.parse::<u32>(), B64.decode(salt), B64.decode(want))
    else {
        return false;
    };
    if rounds == 0 || rounds > MAX_ROUNDS || salt.len() != SALT_BYTES || want.len() != HASH_BYTES {
        return false;
    }
    let got = derive(pass, &salt, rounds);
    // No early exit: the time does not tell how many bytes matched.
    got.iter().zip(&want).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

/// Wrong tries and the wait they cause: free for three, then 2, 4, 8, ... up to 60 seconds.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Throttle {
    fails: u32,
    until_ms: i64,
}

impl Throttle {
    /// The milliseconds still to wait, `None` when a try is allowed.
    pub fn wait(&self, now_ms: i64) -> Option<i64> {
        (self.until_ms > now_ms).then(|| self.until_ms - now_ms)
    }

    /// The moment the next try is allowed (0 when it is now).
    pub fn until_ms(&self) -> i64 {
        self.until_ms
    }

    pub fn failed(&mut self, now_ms: i64) {
        self.fails = self.fails.saturating_add(1);
        if self.fails > 3 {
            let secs = 1u64 << (self.fails - 3).min(6);
            let secs = secs.min(60);
            self.until_ms = now_ms.saturating_add(i64::try_from(secs * 1000).unwrap_or(60_000));
        }
    }

    pub fn succeeded(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_verifies_only_its_own_passphrase_and_never_holds_it() {
        let h = make("correct horse battery", 1000).unwrap();
        assert!(h.starts_with("pbkdf2-sha256$1000$"));
        assert!(!h.contains("correct"));
        assert!(verify("correct horse battery", &h));
        assert!(!verify("correct horse batterx", &h));
        assert!(!verify("", &h));
        // Two hashes of one passphrase differ (a salt each) and both verify.
        let h2 = make("correct horse battery", 1000).unwrap();
        assert_ne!(h, h2);
        assert!(verify("correct horse battery", &h2));
    }

    #[test]
    fn what_is_not_a_hash_of_ours_never_verifies() {
        let ok = make("correct horse battery", 10).unwrap();
        let parts: Vec<&str> = ok.split('$').collect();
        let with_rounds = |r: &str| format!("{}${r}${}${}", parts[0], parts[2], parts[3]);
        for bad in [
            "",
            "plain",
            "pbkdf2-sha256$$$",
            &with_rounds("0"),
            &with_rounds("5000001"),
            &with_rounds("-1"),
            &with_rounds("99999999999"),
            &format!("{ok}$extra"),
            &format!("x{ok}"),
            "pbkdf2-sha256$10$AAAA$AAAA",
            &format!("{}${}$!!$!!", parts[0], parts[1]),
        ] {
            assert!(!verify("correct horse battery", bad), "{bad}");
        }
    }

    #[test]
    fn the_passphrase_has_a_size() {
        assert!(!valid_passphrase("short"));
        assert!(valid_passphrase("eight chars"));
        assert!(valid_passphrase("äöüßäöüß"));
        assert!(!valid_passphrase(&"x".repeat(MAX_BYTES + 1)));
        assert!(hash("short").is_none());
        let h = hash("a long enough one").unwrap();
        assert!(h.contains(&format!("${ROUNDS}$")));
        assert!(verify("a long enough one", &h));
    }

    #[test]
    fn wrong_tries_cost_time_and_a_right_one_resets() {
        let mut t = Throttle::default();
        for _ in 0..3 {
            t.failed(1000);
            assert!(t.wait(1000).is_none());
        }
        t.failed(1000);
        assert_eq!(t.wait(1000), Some(2000));
        assert!(t.wait(3000).is_none());
        t.failed(3000);
        assert_eq!(t.wait(3000), Some(4000));
        for _ in 0..40 {
            t.failed(0);
        }
        assert_eq!(t.wait(0), Some(60_000));
        t.succeeded();
        assert!(t.wait(0).is_none());
    }
}
