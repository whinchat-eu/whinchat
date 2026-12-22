//! Changes of the local network for calls: an address or a route that came or went (another
//! Wi-Fi, a cable, a VPN up or down) and a wake-up from standby. On one, the side of a call that
//! made the offer restarts ICE at once instead of waiting for its lost route to time out
//! (`docs/calls-architecture.md`, "ICE restart").
//!
//! The system's watcher needs no privilege, no bus and no socket: while a call has media it reads
//! three small files of the kernel once a second (`/proc/net/route`, `/proc/net/if_inet6`,
//! `/proc/net/fib_trie`) and compares a hash of them; a sleep shows as the boot clock
//! (`/proc/uptime`, which counts the time asleep) running ahead of the monotonic clock (which does
//! not). Nothing of it is kept, logged or sent. Every test uses [`Fake`].

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// What changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// An address or a route of this device.
    Network,
    /// The device woke from standby.
    Resumed,
}

/// Called for every change; watching ends when it returns `false` (the hub is gone).
pub type Notify = Box<dyn Fn(Change) -> bool + Send + Sync>;

/// A source of network changes.
pub trait NetWatch: Send + Sync + std::fmt::Debug {
    /// Starts watching on a thread of its own and returns at once. Changes are only looked for
    /// while `live` is set (a call has media); a change from before does not count.
    fn start(&self, live: Arc<AtomicBool>, changed: Notify);
    /// How long the hub waits for a burst of changes to end before it acts on it.
    fn settle(&self) -> Duration;
}

/// The watcher of this system (it does nothing where `/proc` is not Linux's).
#[must_use]
pub fn system() -> Arc<dyn NetWatch> {
    Arc::new(System)
}

/// How often the system's watcher looks while a call has media.
const EVERY: Duration = Duration::from_secs(1);
/// More time asleep than this between two looks counts as a wake-up.
const SLEPT: Duration = Duration::from_secs(3);

#[derive(Debug)]
struct System;

impl NetWatch for System {
    fn start(&self, live: Arc<AtomicBool>, changed: Notify) {
        if !cfg!(target_os = "linux") {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("whinchat-netwatch".into())
            .spawn(move || {
                let mut probe = Probe::default();
                // The hub holds the other handle of `live`: when it is gone, so is the watcher.
                while Arc::strong_count(&live) > 1 {
                    std::thread::sleep(EVERY);
                    if !live.load(Ordering::SeqCst) {
                        probe = Probe::default();
                        continue;
                    }
                    if let Some(change) = probe.look(fingerprint(), uptime(), Instant::now())
                        && !changed(change)
                    {
                        break;
                    }
                }
            });
        if spawned.is_err() {
            tracing::warn!(target: "whinchat::calls", "no network watcher: a changed network is only found by a lost route");
        }
    }

    fn settle(&self) -> Duration {
        // A Wi-Fi that drops and comes back is seen at two looks a second apart: one restart.
        EVERY + EVERY / 2
    }
}

/// A hash of the addresses and routes the kernel shows (an unreadable file counts as empty).
fn fingerprint() -> u64 {
    let mut h = DefaultHasher::new();
    for file in [
        "/proc/net/route",
        "/proc/net/if_inet6",
        "/proc/net/fib_trie",
    ] {
        std::fs::read(file).unwrap_or_default().hash(&mut h);
    }
    h.finish()
}

/// The time since boot including sleep (the first number of `/proc/uptime`).
fn uptime() -> Option<Duration> {
    parse_uptime(&std::fs::read_to_string("/proc/uptime").ok()?)
}

fn parse_uptime(text: &str) -> Option<Duration> {
    let secs: f64 = text.split_whitespace().next()?.parse().ok()?;
    Duration::try_from_secs_f64(secs).ok()
}

/// Compares one look with the one before.
#[derive(Default)]
struct Probe {
    last: Option<(u64, Option<Duration>, Instant)>,
}

impl Probe {
    /// The first look only takes the baseline.
    fn look(&mut self, fingerprint: u64, boot: Option<Duration>, now: Instant) -> Option<Change> {
        let last = self.last.replace((fingerprint, boot, now));
        let (fp, was_boot, then) = last?;
        // (`Instant` is the monotonic clock on Linux: it stands still while the device sleeps.)
        let asleep = match (was_boot, boot) {
            (Some(a), Some(b)) => {
                b.saturating_sub(a)
                    .saturating_sub(now.saturating_duration_since(then))
                    > SLEPT
            }
            _ => false,
        };
        if asleep {
            Some(Change::Resumed)
        } else {
            (fp != fingerprint).then_some(Change::Network)
        }
    }
}

/// How long the hub still waits for a burst that began at `first` to end: `settle` after the
/// newest change, but a burst that does not end is acted on four `settle` after its start.
#[must_use]
pub fn settle_wait(first: Instant, now: Instant, settle: Duration) -> Duration {
    settle.min((first + settle * 4).saturating_duration_since(now))
}

/// A watcher for tests: [`Fake::fire`] reports a change.
#[cfg(test)]
pub struct Fake {
    settle: Duration,
    hub: std::sync::Mutex<Option<(Arc<AtomicBool>, Notify)>>,
}

#[cfg(test)]
impl std::fmt::Debug for Fake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fake")
            .field("settle", &self.settle)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
impl Fake {
    pub fn new(settle: Duration) -> Arc<Self> {
        Arc::new(Self {
            settle,
            hub: std::sync::Mutex::new(None),
        })
    }

    /// Whether the hub wants changes now (a call has media).
    pub fn live(&self) -> bool {
        self.hub
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(live, _)| live.load(Ordering::SeqCst))
    }

    /// Reports a change as the system's watcher would: only while the hub wants changes.
    pub fn fire(&self, change: Change) -> bool {
        let hub = self.hub.lock().unwrap();
        match hub.as_ref() {
            Some((live, notify)) if live.load(Ordering::SeqCst) => notify(change),
            _ => false,
        }
    }
}

#[cfg(test)]
impl NetWatch for Fake {
    fn start(&self, live: Arc<AtomicBool>, changed: Notify) {
        *self.hub.lock().unwrap() = Some((live, changed));
    }

    fn settle(&self) -> Duration {
        self.settle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn the_first_look_is_the_baseline_and_only_a_difference_counts() {
        let t = Instant::now();
        let mut p = Probe::default();
        assert_eq!(p.look(1, Some(S * 100), t), None);
        assert_eq!(p.look(1, Some(S * 101), t + S), None);
        assert_eq!(p.look(2, Some(S * 102), t + S * 2), Some(Change::Network));
        assert_eq!(p.look(2, Some(S * 103), t + S * 3), None);
        // Without a boot clock only the addresses count.
        assert_eq!(p.look(2, None, t + S * 4), None);
        assert_eq!(p.look(3, None, t + S * 5), Some(Change::Network));
        // A fresh probe (after a call) does not compare with the old one.
        let mut p = Probe::default();
        assert_eq!(p.look(9, Some(S), t), None);
    }

    #[test]
    fn a_boot_clock_that_ran_ahead_is_a_wake_up() {
        let t = Instant::now();
        let mut p = Probe::default();
        assert_eq!(p.look(1, Some(S * 100), t), None);
        // A slow look (2 s late) is not a sleep.
        assert_eq!(p.look(1, Some(S * 103), t + S * 3), None);
        // Ten minutes on the boot clock, one second on the monotonic one: it slept.
        assert_eq!(p.look(1, Some(S * 703), t + S * 4), Some(Change::Resumed));
        // A wake-up is told even when the network changed with it.
        assert_eq!(p.look(2, Some(S * 1300), t + S * 5), Some(Change::Resumed));
        // A boot clock that goes back (it cannot, but) is no wake-up.
        assert_eq!(p.look(2, Some(S), t + S * 6), None);
    }

    #[test]
    fn uptime_is_read_from_its_first_number() {
        assert_eq!(
            parse_uptime("168108.74 1731508.02\n"),
            Some(Duration::from_millis(168_108_740))
        );
        for bad in ["", " ", "x 1", "-1 2", "inf 1", "NaN"] {
            assert_eq!(parse_uptime(bad), None, "{bad:?}");
        }
        if cfg!(target_os = "linux") {
            assert!(uptime().is_some());
        }
        // The kernel's files are read without trouble (and the same twice when nothing changed is
        // not asserted: the machine running the test may change its network).
        let _ = fingerprint();
    }

    #[test]
    fn a_burst_waits_for_quiet_but_not_for_ever() {
        let t = Instant::now();
        let s = Duration::from_millis(100);
        assert_eq!(settle_wait(t, t, s), s);
        assert_eq!(settle_wait(t, t + s * 2, s), s);
        assert_eq!(settle_wait(t, t + s * 3 + s / 2, s), s / 2);
        assert_eq!(settle_wait(t, t + s * 4, s), Duration::ZERO);
        assert_eq!(settle_wait(t, t + s * 9, s), Duration::ZERO);
    }

    #[test]
    fn the_fake_tells_only_while_the_hub_listens() {
        let fake = Fake::new(S);
        assert!(!fake.fire(Change::Network), "nobody started it");
        let live = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = seen.clone();
        fake.start(
            live.clone(),
            Box::new(move |_| {
                counter.fetch_add(1, Ordering::SeqCst);
                true
            }),
        );
        assert!(!fake.live() && !fake.fire(Change::Network));
        live.store(true, Ordering::SeqCst);
        assert!(fake.live() && fake.fire(Change::Resumed));
        assert_eq!(seen.load(Ordering::SeqCst), 1);
    }
}
