// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Tokens minted from the stored refresh token, kept until they near
//! expiry (TASK-0458). [`super::oauth::access_token_expiring`] and
//! [`super::oauth::brokered_tokens`] used to ask Azure AD for a new token
//! on every call: the presence poll alone did 60 an hour, search
//! suggestions one per pause in typing, a channel upload one per chunk.
//!
//! Keyed by scope and identity (the profile, the sign-in's client and the
//! account), so another account's or another sign-in's token is never
//! handed out; cleared on sign-out and on a new sign-in. One mint at a
//! time per key: callers asking at once wait for the first one's token
//! instead of each minting one.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;

/// A kept token is renewed when less than this is left, as Teams renews
/// its tokens five minutes before they expire (and as
/// [`super::StoredToken::is_expired`] counts).
pub const RENEW_BEFORE: Duration = Duration::from_secs(300);

/// Most keys kept at once. A key is a scope (and, for an embedded app's
/// token, the app and its claims) of one account, so a handful is normal;
/// the bound stops a long run or a stream of odd requests from growing the
/// cache for ever. An entry also ends when its token expires: see
/// [`prune`].
pub const MAX_ENTRIES: usize = 64;

struct Entry<T> {
    value: T,
    until: Instant,
    /// The expiry by the wall clock too: an `Instant` stops while the
    /// machine sleeps, the service's clock doesn't.
    wall: super::StoredToken,
}

type Slot<T> = Arc<tokio::sync::Mutex<Option<Entry<T>>>>;

/// Minted tokens by key, each slot minted by one caller at a time.
pub struct TokenCache<T> {
    slots: Mutex<Option<HashMap<String, Slot<T>>>>,
    /// Bumped by [`TokenCache::clear`]: a mint that started before isn't
    /// kept.
    generation: AtomicU64,
}

impl<T: Clone> TokenCache<T> {
    pub const fn new() -> Self {
        Self {
            slots: Mutex::new(None),
            generation: AtomicU64::new(0),
        }
    }

    fn slot(&self, key: &str) -> Slot<T> {
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let map = slots.get_or_insert_with(HashMap::new);
        if !map.contains_key(key) {
            prune(map, MAX_ENTRIES - 1);
        }
        map.entry(key.to_string()).or_default().clone()
    }

    /// How many keys are kept (tests).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map_or(0, HashMap::len)
    }

    /// The kept token for `key` with the seconds it has left, or a new one
    /// from `mint` (the token and its lifetime in seconds), kept when it
    /// says how long it lasts. With `force` a kept one is replaced (an app
    /// asked for a fresh token). Errors aren't kept: the next call mints
    /// again.
    pub async fn get<F, Fut>(&self, key: &str, force: bool, mint: F) -> Result<(T, Option<u64>)>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(T, Option<u64>)>>,
    {
        let slot = self.slot(key);
        let mut kept = slot.lock().await;
        if !force
            && let Some(e) = kept.as_ref()
            && let Some(left) = e.until.checked_duration_since(Instant::now())
            && left > RENEW_BEFORE
            && !e.wall.is_expired()
        {
            tracing::debug!(
                target: crate::net::TARGET,
                left_s = left.as_secs(),
                "token reused"
            );
            // (the lesser of both clocks': after a suspend the monotonic one
            // has more left than the service counts)
            let left = left.as_secs().min(e.wall.secs_left().unwrap_or(u64::MAX));
            return Ok((e.value.clone(), Some(left)));
        }
        let generation = self.generation.load(Ordering::SeqCst);
        let asked = Instant::now();
        let (value, lifetime) = mint().await?;
        *kept = lifetime
            .filter(|_| self.generation.load(Ordering::SeqCst) == generation)
            .map(|secs| Entry {
                value: value.clone(),
                // (from when it was asked for: it can't last longer)
                // (clamped and checked: the lifetime comes from the network)
                until: super::tokens::deadline(asked, secs),
                wall: super::StoredToken::new(String::new(), Some(secs)),
            });
        Ok((value, lifetime))
    }

    /// Forget every kept token (sign-out, a new sign-in).
    pub fn clear(&self) {
        #[cfg(any(test, feature = "test-support"))]
        if crate::config::test_config::isolated() && self.clear_this_threads() {
            return;
        }
        self.generation.fetch_add(1, Ordering::SeqCst);
        *self
            .slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// Tests sign in on many threads at once, each its own "profile"
    /// (`oauth::identity_key` adds the thread to the key): one test's
    /// sign-in or sign-out forgets only its own thread's tokens, not those
    /// of tests running beside it. False (clear everything) for a cache
    /// whose keys name no thread.
    #[cfg(any(test, feature = "test-support"))]
    #[cfg_attr(ost_coverage, coverage(off))]
    fn clear_this_threads(&self) -> bool {
        const MARK: &str = "\nThreadId(";
        let mine = format!("\n{:?}\n", std::thread::current().id());
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(map) = slots.as_mut() else {
            return false;
        };
        if !map.keys().any(|k| k.contains(MARK)) {
            return false;
        }
        map.retain(|k, _| k.contains(MARK) && !k.contains(&mine));
        true
    }
}

/// Drops the slots that hold no usable token (expired, never minted, or
/// failed) and, if more than `room` remain, those that expire first. A slot
/// in use (a mint waiting on it) stays: its caller holds it.
fn prune<T>(map: &mut HashMap<String, Slot<T>>, room: usize) {
    let now = Instant::now();
    // `until` of each idle slot (None: holds no live token).
    let mut idle: Vec<(String, Option<Instant>)> = Vec::new();
    for (k, s) in map.iter() {
        if Arc::strong_count(s) > 1 {
            continue;
        }
        let until = s
            .try_lock()
            .ok()
            .and_then(|e| e.as_ref().map(|e| e.until))
            .filter(|u| *u > now);
        idle.push((k.clone(), until));
    }
    for (k, _) in idle.iter().filter(|(_, u)| u.is_none()) {
        map.remove(k);
    }
    if map.len() > room {
        let mut live: Vec<_> = idle.into_iter().filter(|(_, u)| u.is_some()).collect();
        live.sort_by_key(|(_, u)| *u);
        for (k, _) in live.into_iter().take(map.len() - room) {
            map.remove(&k);
        }
    }
}

impl<T: Clone> Default for TokenCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// A mint that counts its calls and answers "token-<n>" lasting
    /// `lifetime` seconds.
    async fn minter(calls: &AtomicUsize, lifetime: Option<u64>) -> Result<(String, Option<u64>)> {
        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
        Ok((format!("token-{n}"), lifetime))
    }

    #[tokio::test]
    async fn a_token_is_reused_until_it_nears_expiry() {
        let cache = TokenCache::new();
        let calls = AtomicUsize::new(0);
        let (a, _) = cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        let (b, left) = cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("token-1", "token-1"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(left.is_some_and(|l| l > 3500 && l <= 3600), "{left:?}");
        // Another scope or identity mints its own.
        let (c, _) = cache
            .get("k2", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(c, "token-2");
    }

    /// After a suspend the monotonic clock is behind: a token it still
    /// counts as fresh, but the wall clock past its expiry, is minted again.
    #[tokio::test]
    async fn a_token_expired_by_the_wall_clock_is_minted_again() {
        let calls = AtomicUsize::new(0);
        let kept = |expires_at| Entry {
            value: "kept".to_string(),
            until: Instant::now() + Duration::from_secs(3600),
            wall: super::super::StoredToken {
                token: String::new(),
                expires_at: Some(expires_at),
            },
        };
        let cache = TokenCache::new();
        *cache.slot("k").lock().await = Some(kept(0));
        let (t, _) = cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(t, "token-1");
        // Fresh by both clocks: kept.
        let later = super::super::StoredToken::new(String::new(), Some(3600))
            .expires_at
            .unwrap();
        *cache.slot("k").lock().await = Some(kept(later));
        let (t, _) = cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(t, "kept");
        // What's left is the wall clock's when that is less.
        let sooner = super::super::StoredToken::new(String::new(), Some(1000))
            .expires_at
            .unwrap();
        *cache.slot("k").lock().await = Some(kept(sooner));
        let (t, left) = cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(t, "kept");
        assert!(left.is_some_and(|l| l <= 1000), "{left:?}");
    }

    #[tokio::test]
    async fn a_token_with_little_left_is_minted_again() {
        let cache = TokenCache::new();
        let calls = AtomicUsize::new(0);
        // Five minutes or less left: renewed at once.
        cache
            .get("k", false, || minter(&calls, Some(RENEW_BEFORE.as_secs())))
            .await
            .unwrap();
        let (t, _) = cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(t, "token-2");
        // One that says nothing of its lifetime isn't kept.
        let cache = TokenCache::new();
        cache
            .get("k", false, || minter(&calls, None))
            .await
            .unwrap();
        let (t, _) = cache
            .get("k", false, || minter(&calls, None))
            .await
            .unwrap();
        assert_eq!(t, "token-4");
    }

    #[tokio::test]
    async fn an_expiring_token_is_minted_again() {
        let calls = AtomicUsize::new(0);
        // A token kept with a second to spare over the renewal margin is
        // minted again once that second has passed.
        let cache = TokenCache::new();
        cache
            .get("k", false, || {
                minter(&calls, Some(RENEW_BEFORE.as_secs() + 1))
            })
            .await
            .unwrap();
        let (t, _) = cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(t, "token-1", "renewed too early");
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let (t, _) = cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(t, "token-2");
    }

    /// M6: a lifetime from the network too large for an `Instant` is
    /// clamped, not a panic.
    #[tokio::test]
    async fn a_huge_lifetime_is_kept_without_overflow() {
        let cache = TokenCache::new();
        let calls = AtomicUsize::new(0);
        cache
            .get("k", false, || minter(&calls, Some(u64::MAX)))
            .await
            .unwrap();
        let (t, left) = cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(t, "token-1");
        assert!(left.is_some_and(|l| l <= crate::auth::tokens::MAX_LIFETIME_SECS));
    }

    #[tokio::test]
    async fn the_cache_holds_a_bounded_number_of_keys() {
        let cache = TokenCache::new();
        let calls = AtomicUsize::new(0);
        // More keys than fit, each with a token: the oldest go, the
        // newest stay (and are reused).
        for n in 0..MAX_ENTRIES * 3 {
            let lifetime = 1000 + n as u64;
            cache
                .get(&format!("k{n}"), false, || minter(&calls, Some(lifetime)))
                .await
                .unwrap();
            assert!(cache.len() <= MAX_ENTRIES, "{} keys", cache.len());
        }
        assert_eq!(cache.len(), MAX_ENTRIES);
        let before = calls.load(Ordering::SeqCst);
        let last = format!("k{}", MAX_ENTRIES * 3 - 1);
        cache
            .get(&last, false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), before, "the newest was kept");
        // Keys whose mint failed or gave no lifetime hold nothing: they
        // never push out a token.
        let cache = TokenCache::new();
        for n in 0..MAX_ENTRIES * 3 {
            cache
                .get(&format!("k{n}"), false, || minter(&calls, None))
                .await
                .unwrap();
            let _ = cache
                .get(&format!("e{n}"), false, || async {
                    Err::<(String, Option<u64>), _>(anyhow::anyhow!("refused"))
                })
                .await;
        }
        assert!(cache.len() <= MAX_ENTRIES);
    }

    #[tokio::test]
    async fn an_expired_key_is_dropped_when_the_cache_is_full() {
        let cache = TokenCache::new();
        let calls = AtomicUsize::new(0);
        for n in 0..MAX_ENTRIES - 1 {
            cache
                .get(&format!("k{n}"), false, || minter(&calls, Some(1)))
                .await
                .unwrap();
        }
        assert_eq!(cache.len(), MAX_ENTRIES - 1);
        tokio::time::sleep(Duration::from_millis(1100)).await;
        // Room is made from what has expired, not from live tokens.
        cache
            .get("fresh", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        cache
            .get("fresh2", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(cache.len(), 2);
    }

    #[tokio::test]
    async fn clearing_forgets_every_token() {
        let cache = TokenCache::new();
        let calls = AtomicUsize::new(0);
        cache
            .get("a", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        cache
            .get("b", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        cache.clear();
        let (a, _) = cache
            .get("a", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(a, "token-3");
        // A mint under way when it is cleared isn't kept.
        let (b, _) = cache
            .get("b", false, || async {
                cache.clear();
                minter(&calls, Some(3600)).await
            })
            .await
            .unwrap();
        assert_eq!(b, "token-4");
        let (b, _) = cache
            .get("b", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(b, "token-5");
    }

    #[tokio::test]
    async fn forcing_replaces_the_kept_token_and_errors_are_not_kept() {
        let cache = TokenCache::new();
        let calls = AtomicUsize::new(0);
        cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        let (t, _) = cache
            .get("k", true, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(t, "token-2");
        let (t, _) = cache
            .get("k", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(t, "token-2");
        let failed = cache
            .get("e", false, || async {
                Err(anyhow::anyhow!("AADSTS700082"))
            })
            .await;
        assert!(failed.is_err());
        let (t, _) = cache
            .get("e", false, || minter(&calls, Some(3600)))
            .await
            .unwrap();
        assert_eq!(t, "token-3");
    }

    /// Callers asking at once get one mint's token.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn callers_at_once_share_one_mint() {
        let cache = Arc::new(TokenCache::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let (cache, calls) = (cache.clone(), calls.clone());
            tasks.push(tokio::spawn(async move {
                cache
                    .get("k", false, || async {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        minter(&calls, Some(3600)).await
                    })
                    .await
                    .unwrap()
                    .0
            }));
        }
        for t in tasks {
            assert_eq!(t.await.unwrap(), "token-1");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
