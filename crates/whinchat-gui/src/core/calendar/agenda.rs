//! The merged, read-only agenda over all accounts that can read a calendar.
//!
//! The events of each account are fetched through [`CalendarAccess`] and kept
//! in memory only, per account ([`AgendaCache`]); nothing is written to disk
//! (the encrypted message cache is not involved). The refresh policy:
//!
//! - an entry is fresh for `ttl_ms` (five minutes); a query inside the range
//!   of a fresh entry is served from memory;
//! - a forced refresh still waits `min_gap_ms` (15 s) after the last fetch of
//!   that account;
//! - an account that failed is not asked again before a back-off that doubles
//!   from `backoff_base_ms` (1 min) up to `backoff_max_ms` (15 min); its
//!   earlier events stay in the agenda, marked stale;
//! - an account whose calendar changed ([`AgendaCache::invalidate`]) is
//!   fetched again at the next refresh (the gap still applies);
//! - signing out an account ([`AgendaCache::forget`]) drops its events.
//!
//! Time comes in as a parameter, so every rule is testable.

use std::collections::HashMap;
use std::sync::Arc;

use futures::future::join_all;
use whinchat_protocol::{CalendarEvent, ErrorKind, TimeRange};

use super::access::{CalendarAccess, overlaps};

/// How an account shows in the agenda.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgendaAccount {
    /// The account key (`backend:profile`).
    pub key: String,
    pub label: String,
    /// 1 to 3 characters.
    pub abbr: String,
    /// `#rrggbb`.
    pub color: String,
}

/// One event of the agenda, with the account it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgendaItem {
    pub account: String,
    pub abbr: String,
    pub color: String,
    pub event: CalendarEvent,
}

/// The refresh policy, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshPolicy {
    pub ttl_ms: i64,
    pub min_gap_ms: i64,
    pub backoff_base_ms: i64,
    pub backoff_max_ms: i64,
}

impl Default for RefreshPolicy {
    fn default() -> Self {
        Self {
            ttl_ms: 5 * 60_000,
            min_gap_ms: 15_000,
            backoff_base_ms: 60_000,
            backoff_max_ms: 15 * 60_000,
        }
    }
}

struct Entry {
    range: TimeRange,
    events: Vec<CalendarEvent>,
    fetched_ms: i64,
    /// Set by [`AgendaCache::invalidate`]: stale whatever the age.
    dirty: bool,
    failures: u32,
    retry_at_ms: i64,
    last_error: Option<ErrorKind>,
    /// The permission a failed fetch named (`Calendars.Read`), kept for the interface.
    last_scope: Option<String>,
}

/// The permission an error text names (`Calendars.ReadWrite`), if it names one.
pub fn scope_in(message: &str) -> Option<String> {
    let at = message.find("Calendars.")?;
    let scope: String = message[at..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.')
        .collect();
    Some(scope.trim_end_matches('.').to_string())
}

/// What a refresh did for one account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Fetched anew.
    Fetched,
    /// The cache was fresh and covered the range.
    Cached,
    /// Too soon after the last fetch, or backing off after a failure.
    Waiting,
    /// The account has no calendar to read.
    NoCalendar,
    /// The fetch failed; earlier events (if any) stay, marked stale.
    Failed(ErrorKind),
}

/// The per-account result of [`AgendaCache::refresh`].
pub type RefreshReport = Vec<(String, Outcome)>;

#[derive(Default)]
pub struct AgendaCache {
    policy: RefreshPolicy,
    entries: HashMap<String, Entry>,
}

impl AgendaCache {
    pub fn new(policy: RefreshPolicy) -> Self {
        Self {
            policy,
            entries: HashMap::new(),
        }
    }

    /// Drops everything held for `account` (sign-out, removal).
    pub fn forget(&mut self, account: &str) {
        self.entries.remove(account);
    }

    /// Drops everything.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Marks the account's events stale (its calendar changed).
    pub fn invalidate(&mut self, account: &str) {
        if let Some(e) = self.entries.get_mut(account) {
            e.dirty = true;
        }
    }

    /// Like [`AgendaCache::invalidate`], and the gap since the last fetch does not
    /// apply: the person's own write (or the conflict it ran into) is a reason to
    /// read at once. There is one such read per confirmed write.
    pub fn invalidate_now(&mut self, account: &str) {
        if let Some(e) = self.entries.get_mut(account) {
            e.dirty = true;
            e.fetched_ms = 0;
            e.retry_at_ms = 0;
        }
    }

    /// The event `id` of `account`, as the last fetch saw it.
    pub fn find(&self, account: &str, id: &str) -> Option<CalendarEvent> {
        self.entries
            .get(account)?
            .events
            .iter()
            .find(|e| e.id.0 == id)
            .cloned()
    }

    /// Whether the events of `account` shown for `range` are stale: older
    /// than the time to live, invalidated, or from a failed fetch.
    pub fn is_stale(&self, account: &str, range: TimeRange, now_ms: i64) -> bool {
        self.entries.get(account).is_none_or(|e| {
            e.dirty
                || e.last_error.is_some()
                || now_ms.saturating_sub(e.fetched_ms) >= self.policy.ttl_ms
                || !covers(e.range, range)
        })
    }

    /// The last error of an account's fetch, while it lasts.
    pub fn last_error(&self, account: &str) -> Option<ErrorKind> {
        self.entries.get(account).and_then(|e| e.last_error)
    }

    /// The permission named by the last failure of an account, while it lasts.
    pub fn last_scope(&self, account: &str) -> Option<&str> {
        self.entries
            .get(account)
            .and_then(|e| e.last_scope.as_deref())
    }

    /// Fetches what is due. `force` skips the time to live (not the gap and
    /// not the back-off). Accounts are fetched concurrently.
    pub async fn refresh(
        &mut self,
        accounts: &[(AgendaAccount, Arc<dyn CalendarAccess>)],
        range: TimeRange,
        now_ms: i64,
        force: bool,
    ) -> RefreshReport {
        let mut report: RefreshReport = Vec::new();
        let mut due: Vec<usize> = Vec::new();
        for (i, (a, access)) in accounts.iter().enumerate() {
            if !access.can_read() {
                self.entries.remove(&a.key);
                report.push((a.key.clone(), Outcome::NoCalendar));
                continue;
            }
            match self.entries.get(&a.key) {
                Some(e) if now_ms < e.retry_at_ms => {
                    report.push((a.key.clone(), Outcome::Waiting));
                }
                Some(e)
                    if e.last_error.is_none()
                        && !e.dirty
                        && covers(e.range, range)
                        && now_ms.saturating_sub(e.fetched_ms) < self.policy.ttl_ms
                        && !force =>
                {
                    report.push((a.key.clone(), Outcome::Cached));
                }
                Some(e)
                    if now_ms.saturating_sub(e.fetched_ms) < self.policy.min_gap_ms
                        && e.last_error.is_none()
                        && covers(e.range, range) =>
                {
                    report.push((a.key.clone(), Outcome::Waiting));
                }
                _ => due.push(i),
            }
        }
        let results = join_all(due.iter().map(|&i| accounts[i].1.list_events(range))).await;
        for (&i, result) in due.iter().zip(results) {
            let key = accounts[i].0.key.clone();
            match result {
                Ok(mut events) => {
                    events.sort_by(|a, b| {
                        (a.start_ms, a.end_ms, &a.id.0).cmp(&(b.start_ms, b.end_ms, &b.id.0))
                    });
                    self.entries.insert(
                        key.clone(),
                        Entry {
                            range,
                            events,
                            fetched_ms: now_ms,
                            dirty: false,
                            failures: 0,
                            retry_at_ms: 0,
                            last_error: None,
                            last_scope: None,
                        },
                    );
                    report.push((key, Outcome::Fetched));
                }
                Err(e) => {
                    let kind = e.kind();
                    let policy = self.policy;
                    let entry = self.entries.entry(key.clone()).or_insert(Entry {
                        range,
                        events: Vec::new(),
                        fetched_ms: now_ms,
                        dirty: false,
                        failures: 0,
                        retry_at_ms: 0,
                        last_error: None,
                        last_scope: None,
                    });
                    entry.failures = entry.failures.saturating_add(1);
                    let wait = policy
                        .backoff_base_ms
                        .saturating_mul(1_i64 << (entry.failures - 1).min(20))
                        .min(policy.backoff_max_ms);
                    entry.retry_at_ms = now_ms.saturating_add(wait);
                    entry.last_error = Some(kind);
                    entry.last_scope = (kind == ErrorKind::PermissionDenied)
                        .then(|| scope_in(e.message()))
                        .flatten();
                    // (A fetch of a wider range that failed leaves the older
                    // range's events in place: their range is theirs.)
                    report.push((key, Outcome::Failed(kind)));
                }
            }
        }
        report
    }

    /// The merged agenda for `range`, in the order of `accounts`' colours and
    /// abbreviations; only accounts in `accounts` are shown (a signed-out
    /// account does not appear). Sorted by start, end, account, id.
    pub fn query(&self, accounts: &[AgendaAccount], range: TimeRange) -> Vec<AgendaItem> {
        let mut out: Vec<(usize, AgendaItem)> = Vec::new();
        for (order, a) in accounts.iter().enumerate() {
            let Some(e) = self.entries.get(&a.key) else {
                continue;
            };
            for ev in e.events.iter().filter(|ev| overlaps(ev, range)) {
                out.push((
                    order,
                    AgendaItem {
                        account: a.key.clone(),
                        abbr: a.abbr.clone(),
                        color: a.color.clone(),
                        event: ev.clone(),
                    },
                ));
            }
        }
        out.sort_by(|(oa, a), (ob, b)| {
            (a.event.start_ms, a.event.end_ms, *oa, &a.event.id.0).cmp(&(
                b.event.start_ms,
                b.event.end_ms,
                *ob,
                &b.event.id.0,
            ))
        });
        out.into_iter().map(|(_, i)| i).collect()
    }
}

fn covers(have: TimeRange, want: TimeRange) -> bool {
    have.start_ms <= want.start_ms && have.end_ms >= want.end_ms
}
