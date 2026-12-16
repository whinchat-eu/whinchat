//! Conflicts between events of different accounts.
//!
//! Two events conflict when they overlap in time and belong to different
//! accounts. Overlap is half-open (`[start, end)`), so back-to-back events do
//! not conflict; a zero-length event counts as one millisecond. A group is a
//! set of events linked by such overlaps (event 1 overlaps 2 and 2 overlaps 3
//! make one group). Events that are free, or tentative when the setting says
//! so, are left out; so are the blocks this program mirrored (they carry an
//! origin marker and only repeat an event that is itself in the agenda). All-day events are
//! left out unless the setting says otherwise.

use super::agenda::AgendaItem;
use whinchat_protocol::BusyStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictSettings {
    /// Free time (and "working elsewhere") does not conflict. Default on.
    pub ignore_free: bool,
    /// Tentative events do not conflict. Default off.
    pub ignore_tentative: bool,
    /// All-day events take part (as whole days). Default off.
    pub include_all_day: bool,
}

impl Default for ConflictSettings {
    fn default() -> Self {
        Self {
            ignore_free: true,
            ignore_tentative: false,
            include_all_day: false,
        }
    }
}

/// A set of events that overlap across accounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictGroup {
    /// The earliest start and the latest end of the group.
    pub start_ms: i64,
    pub end_ms: i64,
    /// Ordered by start, end, account, id.
    pub items: Vec<AgendaItem>,
}

impl ConflictGroup {
    /// The accounts in the group, sorted, each once.
    pub fn accounts(&self) -> Vec<&str> {
        let mut a: Vec<&str> = self.items.iter().map(|i| i.account.as_str()).collect();
        a.sort_unstable();
        a.dedup();
        a
    }
}

/// The most events looked at; more are left out (the agenda of a few weeks
/// holds a few hundred).
pub const MAX_ITEMS: usize = 20_000;

fn counts(i: &AgendaItem, s: &ConflictSettings) -> bool {
    let e = &i.event;
    if e.origin_marker.is_some() || (e.all_day && !s.include_all_day) {
        return false;
    }
    match e.busy_status {
        BusyStatus::Free | BusyStatus::WorkingElsewhere => !s.ignore_free,
        BusyStatus::Tentative => !s.ignore_tentative,
        _ => true,
    }
}

fn end_of(i: &AgendaItem) -> i64 {
    i.event.end_ms.max(i.event.start_ms.saturating_add(1))
}

struct Sets(Vec<usize>);

impl Sets {
    fn find(&mut self, mut x: usize) -> usize {
        while self.0[x] != x {
            self.0[x] = self.0[self.0[x]];
            x = self.0[x];
        }
        x
    }
    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0[b] = a;
        }
    }
}

/// The conflict groups among `items` (any order), ordered by start.
pub fn detect(items: &[AgendaItem], settings: &ConflictSettings) -> Vec<ConflictGroup> {
    let mut list: Vec<&AgendaItem> = items
        .iter()
        .filter(|i| counts(i, settings))
        .take(MAX_ITEMS)
        .collect();
    list.sort_by(|a, b| {
        (a.event.start_ms, end_of(a), &a.account, &a.event.id.0).cmp(&(
            b.event.start_ms,
            end_of(b),
            &b.account,
            &b.event.id.0,
        ))
    });
    let mut sets = Sets((0..list.len()).collect());
    let mut linked = vec![false; list.len()];
    // Sweep: `active` holds earlier events that still run at the start of the next one.
    let mut active: Vec<usize> = Vec::new();
    for (n, item) in list.iter().enumerate() {
        active.retain(|&k| end_of(list[k]) > item.event.start_ms);
        for &k in &active {
            if list[k].account != item.account {
                sets.union(k, n);
                linked[k] = true;
                linked[n] = true;
            }
        }
        active.push(n);
    }
    let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
    for (n, _) in linked.iter().enumerate().filter(|(_, l)| **l) {
        let root = sets.find(n);
        match groups.iter_mut().find(|(r, _)| *r == root) {
            Some((_, v)) => v.push(n),
            None => groups.push((root, vec![n])),
        }
    }
    groups
        .into_iter()
        .map(|(_, members)| {
            let items: Vec<AgendaItem> = members.iter().map(|&n| list[n].clone()).collect();
            ConflictGroup {
                start_ms: items.iter().map(|i| i.event.start_ms).min().unwrap_or(0),
                end_ms: items.iter().map(end_of).max().unwrap_or(0),
                items,
            }
        })
        .collect()
}
