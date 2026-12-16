//! Status sync: an optional transfer of a presence change to other accounts.
//!
//! Per account two switches, both off by default: `sync_out` ("share my status
//! with other accounts") and `sync_in` ("follow the status of other accounts").
//! A change the person makes on account A reaches account B when A shares, B
//! follows and B's backend can set a presence.
//!
//! Loops cannot happen by construction and are guarded three more ways:
//!
//! - Only a change the person makes ([`Origin::User`]) is ever propagated. A
//!   change that came from the sync ([`Origin::Sync`]) is written to its
//!   account and stops there, so A -> B -> A does not exist.
//! - Presence events of the backend's stream for an account whose presence the
//!   core set less than [`ECHO_WINDOW`] ago are ignored: they are the
//!   service's echo, not a decision of the person.
//! - A target gets at most [`RATE_MAX`] sync writes per [`RATE_WINDOW`].
//!
//! Nothing in here talks to a backend or reads a clock: the hub passes the
//! time in, which keeps every rule testable.

use std::collections::{HashMap, VecDeque};

/// How long after the core set a presence the backend's presence events for
/// that account are taken as echoes and ignored.
pub const ECHO_WINDOW_MS: u64 = 10_000;
/// The window of the rate limit.
pub const RATE_WINDOW_MS: u64 = 60_000;
/// Sync writes one target accepts per [`RATE_WINDOW_MS`].
pub const RATE_MAX: usize = 10;

/// Where a presence change came from; the marker the core carries with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The person chose it.
    User,
    /// The status sync wrote it. Never propagated again.
    Sync,
}

/// What the planner needs to know about one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub key: String,
    pub sync_out: bool,
    pub sync_in: bool,
    /// The account runs and its backend can set a presence (`set_presence`).
    pub can_set: bool,
}

/// The accounts that get the change of `source`: none for a change that came
/// from the sync or for a source that does not share; else every other
/// account that follows and can set a presence.
pub fn targets(source: &str, origin: Origin, peers: &[Peer]) -> Vec<String> {
    if origin == Origin::Sync {
        return Vec::new();
    }
    let shares = peers.iter().any(|p| p.key == source && p.sync_out);
    if !shares {
        return Vec::new();
    }
    peers
        .iter()
        .filter(|p| p.key != source && p.sync_in && p.can_set)
        .map(|p| p.key.clone())
        .collect()
}

/// What the core remembers of the presence it set, per account.
#[derive(Debug, Default)]
pub struct Guard {
    last_set: HashMap<String, (u64, Origin)>,
    writes: HashMap<String, VecDeque<u64>>,
}

impl Guard {
    /// The core is about to set (or has just set) the presence of `key`.
    pub fn note_set(&mut self, key: &str, origin: Origin, now_ms: u64) {
        self.last_set.insert(key.to_string(), (now_ms, origin));
    }

    /// Whether a presence event of `key` now is an echo of what the core set.
    pub fn is_echo(&self, key: &str, now_ms: u64) -> bool {
        self.last_set
            .get(key)
            .is_some_and(|(t, _)| now_ms.saturating_sub(*t) < ECHO_WINDOW_MS)
    }

    /// The origin of the last presence the core set for `key`, if it is still
    /// inside the echo window.
    pub fn recent_origin(&self, key: &str, now_ms: u64) -> Option<Origin> {
        self.last_set
            .get(key)
            .filter(|(t, _)| now_ms.saturating_sub(*t) < ECHO_WINDOW_MS)
            .map(|(_, o)| *o)
    }

    /// Counts a sync write to `key`; `false` when the target is over its rate
    /// (the write is then not made).
    pub fn allow_sync_write(&mut self, key: &str, now_ms: u64) -> bool {
        let q = self.writes.entry(key.to_string()).or_default();
        while q
            .front()
            .is_some_and(|t| now_ms.saturating_sub(*t) >= RATE_WINDOW_MS)
        {
            q.pop_front();
        }
        if q.len() >= RATE_MAX {
            return false;
        }
        q.push_back(now_ms);
        true
    }

    /// An account is gone.
    pub fn forget(&mut self, key: &str) {
        self.last_set.remove(key);
        self.writes.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(key: &str, out: bool, inn: bool, can: bool) -> Peer {
        Peer {
            key: key.into(),
            sync_out: out,
            sync_in: inn,
            can_set: can,
        }
    }

    #[test]
    fn default_off_reaches_nobody() {
        let peers = [peer("a", false, false, true), peer("b", false, false, true)];
        assert!(targets("a", Origin::User, &peers).is_empty());
        assert!(targets("b", Origin::User, &peers).is_empty());
    }

    #[test]
    fn a_target_needs_a_sharing_source_a_following_peer_and_set_presence() {
        let peers = [
            peer("a", true, false, true),
            peer("b", false, true, true),
            peer("c", false, true, false),
            peer("d", false, false, true),
        ];
        assert_eq!(targets("a", Origin::User, &peers), ["b"]);
        // b follows but does not share: its own change goes nowhere.
        assert!(targets("b", Origin::User, &peers).is_empty());
        // An unknown source shares nothing.
        assert!(targets("x", Origin::User, &peers).is_empty());
    }

    #[test]
    fn a_change_from_the_sync_is_never_propagated() {
        let peers = [peer("a", true, true, true), peer("b", true, true, true)];
        assert_eq!(targets("a", Origin::User, &peers), ["b"]);
        assert!(targets("b", Origin::Sync, &peers).is_empty());
    }

    #[test]
    fn echoes_are_ignored_for_ten_seconds_only() {
        let mut g = Guard::default();
        assert!(!g.is_echo("a", 0));
        g.note_set("a", Origin::Sync, 1_000);
        assert!(g.is_echo("a", 1_000) && g.is_echo("a", 10_999));
        assert!(!g.is_echo("a", 11_000));
        assert_eq!(g.recent_origin("a", 2_000), Some(Origin::Sync));
        assert_eq!(g.recent_origin("a", 20_000), None);
        assert!(!g.is_echo("b", 2_000));
        g.forget("a");
        assert!(!g.is_echo("a", 2_000));
    }

    #[test]
    fn sync_writes_are_rate_limited_per_target() {
        let mut g = Guard::default();
        for i in 0..RATE_MAX {
            assert!(g.allow_sync_write("b", i as u64));
        }
        assert!(!g.allow_sync_write("b", 1_000));
        assert!(
            g.allow_sync_write("c", 1_000),
            "another target is not limited"
        );
        // The window moves on.
        assert!(g.allow_sync_write("b", RATE_WINDOW_MS + 1));
    }
}
