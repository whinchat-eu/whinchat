//! Mirroring busy time between accounts: a planner and a runner.
//!
//! For an ordered pair (A to B) every event of A that takes time becomes a
//! block in B's calendar: title [`BUSY_TITLE`], the start, the end and the
//! all-day flag of the source, status busy, and an origin marker
//! ([`super::marker`]). Nothing else of the source is copied: no title, place,
//! organizer, attendees, link or notes.
//!
//! # The planner
//!
//! [`plan`] is a pure function of what the source and the target hold. It
//! creates a block for a source event that has none, updates a block whose
//! time (or content) differs from its source (a moved event), and deletes a
//! block whose source is gone. It
//! - never mirrors an event that carries any origin marker (so a block is
//!   never mirrored again, and A to B to A cannot loop),
//! - touches only target events whose marker is one this pair made
//!   ([`super::marker::is_from`]); events without a marker, or with another
//!   marker, are never changed or deleted,
//! - removes a second copy of the same source event (a duplicate),
//! - does not delete anything when the source came back empty while several
//!   blocks exist (a failed or partial read must not wipe the target); the
//!   report says so.
//!
//! # The runner
//!
//! [`Engine::run_pair`] lists both calendars, plans, and applies the plan
//! through [`CalendarAccess`], with
//! - a gate: the pair's switch must be on for the trigger (manual needs
//!   `busy_block`, real time needs `realtime`); a dry run needs neither and
//!   writes nothing;
//! - a hard cap on writes per run and per day ([`Caps`], default 50 and 200)
//!   over all pairs: the run stops and says so;
//! - a kill switch ([`KillSwitch`]), checked before every write, that stays
//!   tripped until it is reset;
//! - retries of transient errors, a stop on `RateLimited` followed by a
//!   back-off, and a re-plan after an etag conflict (the copy changed
//!   meanwhile, or exists already);
//! - a check that the backend kept the marker: a backend that does not would
//!   turn blocks into events that look real, so the run deletes what it just
//!   made and the pair stays off until reset.
//!
//! Running twice with nothing changed does nothing.
//!
//! Reports carry counts, error kinds and marker hashes, never titles, places
//! or people.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use whinchat_protocol::{
    BoxFuture, BusyStatus, Calendar, CalendarEvent, CalendarEventId, CalendarId, ErrorKind,
    TimeRange,
};

use super::access::CalendarAccess;
use super::marker;
use crate::core::store::CalendarPair;

/// The title of every block. Fixed; a source's title never goes here.
pub const BUSY_TITLE: &str = "Busy";
const DAY_MS: i64 = 86_400_000;

/// Which events become blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    /// Mirror tentative events (default off).
    pub include_tentative: bool,
    /// Mirror free events (default off).
    pub include_free: bool,
    /// Mirror all-day events (default on).
    pub include_all_day: bool,
    /// Only these calendars of the source; `None` for all.
    pub source_calendars: Option<Vec<CalendarId>>,
    /// Delete blocks even when the source came back empty (default off).
    pub allow_mass_delete: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            include_tentative: false,
            include_free: false,
            include_all_day: true,
            source_calendars: None,
            allow_mass_delete: false,
        }
    }
}

impl Rules {
    pub fn from_pair(p: &CalendarPair) -> Self {
        Self {
            include_tentative: p.include_tentative,
            include_all_day: p.include_all_day,
            ..Self::default()
        }
    }
}

/// Whether a source event becomes a block.
pub fn eligible(e: &CalendarEvent, rules: &Rules) -> bool {
    if e.origin_marker.is_some() {
        return false; // a block (ours or anyone's): never mirrored again
    }
    if e.all_day && !rules.include_all_day {
        return false;
    }
    if !e.all_day && e.end_ms <= e.start_ms {
        return false; // no duration: nothing to block
    }
    if let Some(cals) = &rules.source_calendars
        && !cals.contains(&e.calendar_id)
    {
        return false;
    }
    match e.busy_status {
        BusyStatus::Free | BusyStatus::WorkingElsewhere => rules.include_free,
        BusyStatus::Tentative => rules.include_tentative,
        _ => true,
    }
}

/// The block for a source event.
fn desired(src: &CalendarEvent, marker: &str, calendar: &CalendarId) -> CalendarEvent {
    CalendarEvent {
        id: CalendarEventId::default(),
        calendar_id: calendar.clone(),
        title: Some(BUSY_TITLE.to_string()),
        start_ms: src.start_ms,
        end_ms: src.end_ms.max(src.start_ms),
        all_day: src.all_day,
        busy_status: BusyStatus::Busy,
        organizer: None,
        location: None,
        online_meeting_url: None,
        etag: None,
        origin_marker: Some(marker.to_string()),
        recurring: false,
    }
}

/// Whether `copy` says what `src` says (the same time, in the same way).
fn same_slot(want: &CalendarEvent, copy: &CalendarEvent) -> bool {
    let time = if want.all_day && copy.all_day {
        // The calendars may place a date in different zones: the same days.
        let days =
            |e: &CalendarEvent| ((e.end_ms - e.start_ms) as f64 / DAY_MS as f64).round() as i64;
        (want.start_ms - copy.start_ms).abs() <= 14 * 3_600_000 && days(want) == days(copy)
    } else {
        want.start_ms == copy.start_ms && want.end_ms == copy.end_ms
    };
    time && want.all_day == copy.all_day
        && copy.title.as_deref() == Some(BUSY_TITLE)
        && copy.busy_status == BusyStatus::Busy
        && copy.location.is_none()
        && copy.organizer.is_none()
        && copy.online_meeting_url.is_none()
}

/// What to do to one block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Create this block (its marker is in it).
    Create(CalendarEvent),
    /// Replace the block `copy.id` (with `copy.etag`) by this content.
    Update(CalendarEvent),
    /// Delete a block.
    Delete {
        calendar: CalendarId,
        id: CalendarEventId,
        etag: Option<String>,
        why: DeleteWhy,
        marker: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteWhy {
    /// The source event is gone (or no longer mirrored).
    SourceGone,
    /// A second block of the same source event.
    Duplicate,
}

impl Op {
    pub fn kind(&self) -> OpKind {
        match self {
            Self::Create(_) => OpKind::Create,
            Self::Update(_) => OpKind::Update,
            Self::Delete { .. } => OpKind::Delete,
        }
    }

    pub fn marker(&self) -> &str {
        match self {
            Self::Create(e) | Self::Update(e) => e.origin_marker.as_deref().unwrap_or(""),
            Self::Delete { marker, .. } => marker,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpKind {
    Create,
    Update,
    Delete,
}

/// The plan for one run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub ops: Vec<Op>,
    /// Source events whose block is right as it is.
    pub unchanged: usize,
    /// Source events left out because they are blocks themselves.
    pub skipped_marked: usize,
    /// Source events left out by the rules.
    pub skipped_rules: usize,
    /// Deletions left out because the source came back empty.
    pub deletes_held_back: usize,
}

/// What [`plan`] needs.
pub struct PlanInput<'a> {
    pub source_account: &'a str,
    pub target_calendar: &'a CalendarId,
    /// What the source holds in the window (all its calendars).
    pub source: &'a [CalendarEvent],
    /// What the target holds in the window (all its calendars).
    pub target: &'a [CalendarEvent],
    pub rules: &'a Rules,
}

/// The pure planner.
pub fn plan(input: &PlanInput<'_>) -> Plan {
    let mut out = Plan::default();
    // The blocks this pair made, by source hash; several are duplicates.
    let mut copies: HashMap<String, Vec<&CalendarEvent>> = HashMap::new();
    for t in input.target {
        if let Some(m) = t.origin_marker.as_deref()
            && marker::is_from(m, input.source_account)
            && let Some(parsed) = marker::parse(m)
        {
            copies.entry(parsed.event).or_default().push(t);
        }
    }
    for v in copies.values_mut() {
        v.sort_by(|a, b| a.id.0.cmp(&b.id.0));
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut ops_create: Vec<Op> = Vec::new();
    let mut ops_update: Vec<Op> = Vec::new();
    let mut ops_dup: Vec<Op> = Vec::new();
    let mut ops_gone: Vec<Op> = Vec::new();
    for s in input.source {
        if s.origin_marker.is_some() {
            out.skipped_marked += 1;
            continue;
        }
        if !eligible(s, input.rules) {
            out.skipped_rules += 1;
            continue;
        }
        let m = marker::make(input.source_account, &s.id.0);
        let hash = marker::parse(&m).map_or_else(String::new, |p| p.event);
        if !seen.insert(hash.clone()) {
            continue; // the same source event listed twice
        }
        let want = desired(s, &m, input.target_calendar);
        match copies.get(&hash).map(Vec::as_slice) {
            None | Some([]) => ops_create.push(Op::Create(want)),
            Some([first, rest @ ..]) => {
                if same_slot(&want, first) && first.origin_marker.as_deref() == Some(m.as_str()) {
                    out.unchanged += 1;
                } else {
                    let mut e = want;
                    e.id = first.id.clone();
                    e.calendar_id = first.calendar_id.clone();
                    e.etag = first.etag.clone();
                    ops_update.push(Op::Update(e));
                }
                for dup in rest {
                    ops_dup.push(delete_op(dup, DeleteWhy::Duplicate));
                }
            }
        }
    }
    let orphans: Vec<&CalendarEvent> = copies
        .iter()
        .filter(|(h, _)| !seen.contains(*h))
        .flat_map(|(_, v)| v.iter().copied())
        .collect();
    let blocks_total = copies.values().map(Vec::len).sum::<usize>();
    // A source that came back empty while blocks exist: a failed read looks like
    // this. Hold the deletions back unless the person allowed it.
    let source_empty = input.source.is_empty();
    if source_empty && blocks_total >= 3 && !input.rules.allow_mass_delete {
        out.deletes_held_back = orphans.len();
    } else {
        let mut o: Vec<&CalendarEvent> = orphans;
        o.sort_by(|a, b| a.id.0.cmp(&b.id.0));
        ops_gone.extend(o.into_iter().map(|c| delete_op(c, DeleteWhy::SourceGone)));
    }
    out.ops.extend(ops_dup);
    out.ops.extend(ops_update);
    out.ops.extend(ops_create);
    out.ops.extend(ops_gone);
    out
}

fn delete_op(c: &CalendarEvent, why: DeleteWhy) -> Op {
    Op::Delete {
        calendar: c.calendar_id.clone(),
        id: c.id.clone(),
        etag: c.etag.clone(),
        why,
        marker: c.origin_marker.clone().unwrap_or_default(),
    }
}

// ---- the runner ----

/// The hard caps on writes, over all pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    pub per_run: u32,
    pub per_day: u32,
}

impl Default for Caps {
    fn default() -> Self {
        Self {
            per_run: 50,
            per_day: 200,
        }
    }
}

/// The kill switch: once tripped nothing is written until it is reset.
#[derive(Debug, Clone, Default)]
pub struct KillSwitch(Arc<AtomicBool>);

impl KillSwitch {
    pub fn trip(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn reset(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
    pub fn is_tripped(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// How the runner waits between tries (the tests do not wait).
pub trait Pause: Send + Sync {
    fn pause(&self, d: Duration) -> BoxFuture<'_, ()>;
}

/// Waits on the tokio clock.
pub struct TokioPause;

impl Pause for TokioPause {
    fn pause(&self, d: Duration) -> BoxFuture<'_, ()> {
        Box::pin(tokio::time::sleep(d))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Nothing runs.
    Off,
    /// Plan and report; write nothing.
    DryRun,
    /// Plan and write.
    Apply,
}

/// What started the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The person asked ("mirror now"): needs `busy_block`.
    Manual,
    /// The real-time sync: needs `realtime`.
    Realtime,
}

/// One run of one pair.
#[derive(Debug, Clone)]
pub struct PairRun {
    pub source: String,
    pub target: String,
    pub settings: CalendarPair,
    pub mode: Mode,
    pub trigger: Trigger,
    pub window: TimeRange,
    pub rules: Rules,
    /// The calendar of the target the blocks go to; `None` picks its main one.
    pub target_calendar: Option<CalendarId>,
}

impl PairRun {
    /// A run of a stored pair; the mode is `Off` until the caller says.
    pub fn new(
        source: &str,
        pair: &CalendarPair,
        trigger: Trigger,
        mode: Mode,
        window: TimeRange,
    ) -> Self {
        Self {
            source: source.to_string(),
            target: pair.target.clone(),
            settings: pair.clone(),
            mode,
            trigger,
            window,
            rules: Rules::from_pair(pair),
            target_calendar: None,
        }
    }
}

/// Why a run did not (fully) happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The mode is off, or the pair's switch is not on for this trigger.
    Disabled,
    KillSwitch,
    /// The cap for one run was reached.
    RunCap,
    /// The cap for one day was reached.
    DayCap,
    /// The service limits requests; the pair backs off.
    RateLimited,
    /// A recent failure: not before `until_ms`.
    BackingOff {
        until_ms: i64,
    },
    /// The source cannot be read (or failed with this kind).
    SourceUnreadable(Option<ErrorKind>),
    /// The target cannot be listed (or failed with this kind).
    TargetUnreadable(Option<ErrorKind>),
    /// The target cannot be written, or has no calendar to write to.
    TargetUnwritable,
    /// The target's backend does not keep the marker: the pair stays off.
    MarkerNotStored,
}

/// One operation that did not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed {
    pub kind: OpKind,
    pub error: ErrorKind,
}

/// What a run did or, in a dry run, would do. No titles, places or people.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub source: String,
    pub target: String,
    pub mode: Mode,
    /// What the planner wants (the last plan of the run).
    pub planned: Vec<(OpKind, String)>,
    pub created: u32,
    pub updated: u32,
    pub deleted: u32,
    pub unchanged: usize,
    pub deletes_held_back: usize,
    pub failed: Vec<Failed>,
    pub stopped: Option<Stop>,
}

impl Report {
    fn new(run: &PairRun) -> Self {
        Self {
            source: run.source.clone(),
            target: run.target.clone(),
            mode: run.mode,
            planned: Vec::new(),
            created: 0,
            updated: 0,
            deleted: 0,
            unchanged: 0,
            deletes_held_back: 0,
            failed: Vec::new(),
            stopped: None,
        }
    }

    fn stopped(run: &PairRun, why: Stop) -> Self {
        let mut r = Self::new(run);
        r.stopped = Some(why);
        r
    }

    /// Writes made.
    pub fn writes(&self) -> u32 {
        self.created + self.updated + self.deleted
    }

    /// Nothing left to do and nothing went wrong.
    pub fn is_clean(&self) -> bool {
        self.stopped.is_none() && self.failed.is_empty()
    }
}

#[derive(Debug, Default, Clone)]
struct PairState {
    backoff_until_ms: i64,
    failures: u32,
    marker_unsafe: bool,
}

#[derive(Debug, Default, Clone)]
struct Ledger {
    /// The UTC day (days since 1970) the count belongs to.
    day: i64,
    count: u32,
}

/// Most re-plans after conflicts in one run.
const MAX_REPLANS: u32 = 2;
/// The back-off after a rate limit or a failed run, doubling.
const BACKOFF_BASE_MS: i64 = 60_000;
const BACKOFF_MAX_MS: i64 = 15 * 60_000;

/// The mirroring engine: caps, kill switch and the state of every pair.
pub struct Engine {
    caps: Caps,
    kill: KillSwitch,
    pause: Arc<dyn Pause>,
    ledger: Ledger,
    states: HashMap<(String, String), PairState>,
    /// (account, event id) of blocks this engine made: a second line of
    /// defence against mirroring them back.
    made: HashSet<(String, String)>,
    max_attempts: u32,
}

impl Engine {
    pub fn new(caps: Caps, kill: KillSwitch, pause: Arc<dyn Pause>) -> Self {
        Self {
            caps,
            kill,
            pause,
            ledger: Ledger::default(),
            states: HashMap::new(),
            made: HashSet::new(),
            max_attempts: 3,
        }
    }

    pub fn kill_switch(&self) -> &KillSwitch {
        &self.kill
    }

    /// Writes counted for the current day.
    pub fn writes_today(&self) -> u32 {
        self.ledger.count
    }

    /// Lets a pair that stopped on a marker that was not stored run again
    /// (after the person looked into it).
    pub fn reset_pair(&mut self, source: &str, target: &str) {
        self.states
            .remove(&(source.to_string(), target.to_string()));
    }

    fn day_of(now_ms: i64) -> i64 {
        now_ms.div_euclid(DAY_MS)
    }

    /// The day counter at `now_ms`. A clock that moves back keeps the
    /// counter of the later day (no reset by skew).
    fn roll(&mut self, now_ms: i64) {
        let day = Self::day_of(now_ms);
        if day > self.ledger.day {
            self.ledger = Ledger { day, count: 0 };
        }
    }

    fn room(&mut self, run_writes: u32) -> Option<Stop> {
        if self.kill.is_tripped() {
            return Some(Stop::KillSwitch);
        }
        if run_writes >= self.caps.per_run {
            return Some(Stop::RunCap);
        }
        if self.ledger.count >= self.caps.per_day {
            return Some(Stop::DayCap);
        }
        None
    }

    fn back_off(&mut self, key: &(String, String), now_ms: i64) {
        let st = self.states.entry(key.clone()).or_default();
        st.failures = st.failures.saturating_add(1);
        let wait = BACKOFF_BASE_MS
            .saturating_mul(1_i64 << (st.failures - 1).min(20))
            .min(BACKOFF_MAX_MS);
        st.backoff_until_ms = now_ms.saturating_add(wait);
    }

    /// Runs one pair once.
    pub async fn run_pair(
        &mut self,
        src: &dyn CalendarAccess,
        dst: &dyn CalendarAccess,
        run: &PairRun,
        now_ms: i64,
    ) -> Report {
        let key = (run.source.clone(), run.target.clone());
        if run.mode == Mode::Off {
            return Report::stopped(run, Stop::Disabled);
        }
        if self.kill.is_tripped() {
            return Report::stopped(run, Stop::KillSwitch);
        }
        if run.mode == Mode::Apply {
            let on = match run.trigger {
                Trigger::Manual => run.settings.busy_block,
                Trigger::Realtime => run.settings.busy_block && run.settings.realtime,
            };
            if !on || run.source == run.target {
                return Report::stopped(run, Stop::Disabled);
            }
        }
        let state = self.states.get(&key).cloned().unwrap_or_default();
        if state.marker_unsafe {
            return Report::stopped(run, Stop::MarkerNotStored);
        }
        if run.mode == Mode::Apply && now_ms < state.backoff_until_ms {
            return Report::stopped(
                run,
                Stop::BackingOff {
                    until_ms: state.backoff_until_ms,
                },
            );
        }
        if !src.can_read() {
            return Report::stopped(run, Stop::SourceUnreadable(None));
        }
        if !dst.can_read() {
            return Report::stopped(run, Stop::TargetUnreadable(None));
        }
        if run.mode == Mode::Apply && !dst.can_write() {
            return Report::stopped(run, Stop::TargetUnwritable);
        }
        self.roll(now_ms);
        let mut report = Report::new(run);
        let target_calendar = match &run.target_calendar {
            Some(c) => c.clone(),
            None => match main_calendar(dst).await {
                Ok(Some(c)) => c,
                Ok(None) => {
                    report.stopped = Some(Stop::TargetUnwritable);
                    return report;
                }
                Err(k) => {
                    report.stopped = Some(Stop::TargetUnreadable(Some(k)));
                    return report;
                }
            },
        };
        let mut replans = 0;
        let mut run_writes = 0u32;
        'plan: loop {
            let source = match src.list_events(run.window).await {
                Ok(v) => v,
                Err(e) => {
                    report.stopped = Some(Stop::SourceUnreadable(Some(e.kind())));
                    if run.mode == Mode::Apply {
                        self.back_off(&key, now_ms);
                    }
                    return report;
                }
            };
            let target = match dst.list_events(run.window).await {
                Ok(v) => v,
                Err(e) => {
                    report.stopped = Some(Stop::TargetUnreadable(Some(e.kind())));
                    if run.mode == Mode::Apply {
                        self.back_off(&key, now_ms);
                    }
                    return report;
                }
            };
            // Blocks this engine made are never sources, whatever their marker says.
            let source: Vec<CalendarEvent> = source
                .into_iter()
                .filter(|e| !self.made.contains(&(run.source.clone(), e.id.0.clone())))
                .collect();
            let plan = plan(&PlanInput {
                source_account: &run.source,
                target_calendar: &target_calendar,
                source: &source,
                target: &target,
                rules: &run.rules,
            });
            report.unchanged = plan.unchanged;
            report.deletes_held_back = plan.deletes_held_back;
            report.planned = plan
                .ops
                .iter()
                .map(|o| (o.kind(), o.marker().to_string()))
                .collect();
            if run.mode == Mode::DryRun {
                return report;
            }
            report.failed.clear();
            report.planned.clear();
            let mut conflict = false;
            for op in &plan.ops {
                if let Some(stop) = self.room(run_writes) {
                    report.stopped = Some(stop);
                    return report;
                }
                match self.apply(dst, op, &mut report, &run.target).await {
                    Applied::Done => {
                        run_writes += 1;
                        self.ledger.count += 1;
                    }
                    Applied::Conflict => {
                        run_writes += 1;
                        self.ledger.count += 1;
                        conflict = true;
                        // (Dropped again when the next plan gets through.)
                        report.failed.push(Failed {
                            kind: op.kind(),
                            error: ErrorKind::Conflict,
                        });
                    }
                    Applied::Failed(kind) => {
                        report.failed.push(Failed {
                            kind: op.kind(),
                            error: kind,
                        });
                        if kind == ErrorKind::RateLimited {
                            self.back_off(&key, now_ms);
                            report.stopped = Some(Stop::RateLimited);
                            return report;
                        }
                    }
                    Applied::MarkerLost => {
                        self.states.entry(key.clone()).or_default().marker_unsafe = true;
                        report.stopped = Some(Stop::MarkerNotStored);
                        return report;
                    }
                }
            }
            if conflict && replans < MAX_REPLANS {
                replans += 1;
                // Something changed under us: read both sides again.
                continue 'plan;
            }
            break;
        }
        if report.failed.iter().any(|f| f.error != ErrorKind::Conflict) {
            self.back_off(&key, now_ms);
        } else {
            self.states.remove(&key);
        }
        report
    }

    /// One write, with retries of transient errors.
    async fn apply(
        &mut self,
        dst: &dyn CalendarAccess,
        op: &Op,
        report: &mut Report,
        target_account: &str,
    ) -> Applied {
        let mut attempt = 0u32;
        loop {
            if self.kill.is_tripped() {
                return Applied::Failed(ErrorKind::Service);
            }
            let result: Result<(), whinchat_protocol::Error> = match op {
                Op::Create(e) => match dst.create_event(e).await {
                    Ok(stored) => {
                        // The marker must survive the trip, or the block looks like a real event.
                        if stored.origin_marker != e.origin_marker {
                            // Take back what was just made.
                            let _ = dst
                                .delete_event(
                                    &stored.calendar_id,
                                    &stored.id,
                                    stored.etag.as_deref(),
                                )
                                .await;
                            return Applied::MarkerLost;
                        }
                        self.made
                            .insert((target_account.to_string(), stored.id.0.clone()));
                        report.created += 1;
                        Ok(())
                    }
                    Err(e) => Err(e),
                },
                Op::Update(e) => dst.update_event(e).await.map(|_| {
                    report.updated += 1;
                }),
                Op::Delete {
                    calendar, id, etag, ..
                } => dst
                    .delete_event(calendar, id, etag.as_deref())
                    .await
                    .or_else(|e| {
                        // Gone already: the aim is reached.
                        if e.kind() == ErrorKind::NotFound {
                            Ok(())
                        } else {
                            Err(e)
                        }
                    })
                    .map(|()| {
                        report.deleted += 1;
                    }),
            };
            match result {
                Ok(()) => return Applied::Done,
                Err(e) if e.kind() == ErrorKind::Conflict => return Applied::Conflict,
                Err(e) if e.kind() == ErrorKind::Network && attempt + 1 < self.max_attempts => {
                    attempt += 1;
                    self.pause
                        .pause(Duration::from_millis(250 * (1 << attempt)))
                        .await;
                }
                Err(e) => return Applied::Failed(e.kind()),
            }
        }
    }
}

enum Applied {
    Done,
    Conflict,
    Failed(ErrorKind),
    MarkerLost,
}

/// The calendar the blocks go to: the account's main writable one.
async fn main_calendar(dst: &dyn CalendarAccess) -> Result<Option<CalendarId>, ErrorKind> {
    let list: Vec<Calendar> = dst.list_calendars().await.map_err(|e| e.kind())?;
    Ok(list
        .iter()
        .find(|c| c.primary && c.writable)
        .or_else(|| list.iter().find(|c| c.writable))
        .map(|c| c.id.clone()))
}
