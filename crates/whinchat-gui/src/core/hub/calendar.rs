//! The hub's side of the calendar: the read-only agenda over all accounts, the
//! mirroring settings, and the scheduler of the real-time mirroring.
//!
//! - The agenda is fetched on request (the view was opened, paged or
//!   refreshed), kept in memory only, and shown with the conflicts between
//!   accounts. Nothing is fetched while no view asks for it.
//! - The switches of the mirroring are stored per account in the account
//!   store. They are off by default, never leave the machine (the settings
//!   export does not carry them) and an import cannot switch them on.
//! - The scheduler ([`Inner::calendar_tick`]) only exists after
//!   `Core::start_calendar_scheduler`, which a real run calls and a demo run
//!   or a test does not. A tick does nothing for a pair that is not switched
//!   on for real time, whose accounts are not connected, or for which the
//!   calendar or its mirroring is switched off in the privacy settings. The
//!   engine itself (`core::calendar::sync`) keeps the origin marker rules:
//!   only blocks this program made are changed or deleted, blocks are never
//!   mirrored again, writes are capped, and a failing pair backs off.
//!
//! Nothing here logs titles, places, people or ids of events.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::Mutex as AsyncMutex;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{AccountId, ErrorKind, TimeRange};

mod edit;

use super::{Inner, lock};
use crate::core::calendar::access::{BackendAccess, CalendarAccess};
use crate::core::calendar::agenda::{AgendaAccount, AgendaCache};
use crate::core::calendar::conflicts::{self, ConflictSettings};
use crate::core::calendar::settings::{self, SettingError};
use crate::core::calendar::sync::{Caps, Engine, KillSwitch, Mode, PairRun, TokioPause, Trigger};
use crate::core::calendar::view::{
    self, AccountState, AccountView, PairStatus, PairView, stop_name,
};
use crate::core::state::{AccState, State, now_ms};
use crate::core::store::{CalendarPair, StoreData};
use crate::core::{CalendarCommand, CalendarView};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// The longest period a view may ask for.
const MAX_SPAN_MS: i64 = 62 * DAY_MS;
/// What is fetched beyond the shown period, on each side, so that paging is cheap.
const MARGIN_MS: i64 = 7 * DAY_MS;
/// The window the mirroring looks at: from a day ago to four weeks ahead.
const SYNC_BEHIND_MS: i64 = DAY_MS;
const SYNC_AHEAD_MS: i64 = 28 * DAY_MS;
/// The permission the corporate backend needs to read a calendar.
const CORP_READ_SCOPE: &str = "Calendars.Read";
const CORP_WRITE_SCOPE: &str = "Calendars.ReadWrite";

#[derive(Default)]
struct Shown {
    /// The period the view shows.
    range: Option<TimeRange>,
    agenda_json: String,
    loading: bool,
    status: HashMap<(String, String), PairStatus>,
}

/// What the hub keeps for the calendar.
pub(super) struct Cal {
    agenda: AsyncMutex<AgendaCache>,
    engine: AsyncMutex<Engine>,
    shown: Mutex<Shown>,
    /// The waiting proposal to write an appointment and the last result.
    edit: Mutex<edit::Edit>,
}

impl Cal {
    pub(super) fn new() -> Self {
        Self {
            agenda: AsyncMutex::new(AgendaCache::default()),
            engine: AsyncMutex::new(Engine::new(
                Caps::default(),
                KillSwitch::default(),
                Arc::new(TokioPause),
            )),
            shown: Mutex::new(Shown::default()),
            edit: Mutex::new(edit::Edit::default()),
        }
    }
}

/// What the hub needs to know of one account for the calendar.
struct CalAccount {
    key: String,
    account: AccountId,
    agenda: AgendaAccount,
    backend: String,
    /// The backend says it can list calendars and events.
    can_read: bool,
    can_write: bool,
    /// The person allowed editing appointments of this account (default off).
    edit_allowed: bool,
    blocked: bool,
    connected: bool,
    /// The calendar is switched off in the privacy settings.
    cal_off: bool,
    /// The mirroring is switched off in the privacy settings.
    sync_off: bool,
}

impl CalAccount {
    /// Shown in the calendar view. A corporate account without the permission
    /// is shown too, so that the view can say which permission is missing.
    fn listed(&self) -> bool {
        self.can_read || self.backend == "corp"
    }
}

/// The permission that writing needs, for the backend (empty when it names none).
fn backend_scope(backend: &str) -> String {
    if backend == "corp" {
        CORP_WRITE_SCOPE.to_string()
    } else {
        String::new()
    }
}

fn scope_default(backend: &str) -> Option<String> {
    (backend == "corp").then(|| CORP_READ_SCOPE.to_string())
}

impl Inner {
    /// At least one account offers a calendar (for the command palette).
    pub(super) fn calendar_offered(&self) -> bool {
        self.calendar_accounts().iter().any(CalAccount::listed)
    }

    fn calendar_accounts(&self) -> Vec<CalAccount> {
        self.read(|s| {
            s.slots
                .iter()
                .filter(|slot| !slot.meta.placeholder)
                .map(|slot| CalAccount {
                    key: slot.meta.id.clone(),
                    account: slot.account.id.clone(),
                    agenda: AgendaAccount {
                        key: slot.meta.id.clone(),
                        label: slot.meta.label.clone(),
                        abbr: slot.meta.abbr.clone(),
                        color: slot.meta.color.clone(),
                    },
                    backend: slot.meta.backend.clone(),
                    can_read: slot.caps.calendar_read,
                    can_write: slot.caps.calendar_write,
                    edit_allowed: slot.meta.calendar_edit,
                    blocked: slot.state == AccState::Blocked,
                    connected: slot.state == AccState::Connected,
                    cal_off: slot.meta.disabled_features.contains(feature::CALENDAR),
                    sync_off: slot.meta.disabled_features.contains(feature::CALENDAR_SYNC),
                })
                .collect()
        })
    }

    /// What the `Calendar` singleton shows.
    pub(super) fn calendar_view(&self) -> CalendarView {
        let accounts = self.calendar_accounts();
        let shown = lock(&self.cal.shown);
        let pairs = self.pair_views(&accounts, &shown.status);
        CalendarView {
            available: accounts.iter().any(CalAccount::listed),
            loading: shown.loading,
            agenda_json: shown.agenda_json.clone(),
            pairs_json: view::pairs_json(&pairs),
            edit_json: self.calendar_edit_json(&accounts),
        }
    }

    fn pair_views(
        &self,
        accounts: &[CalAccount],
        status: &HashMap<(String, String), PairStatus>,
    ) -> Vec<PairView> {
        let stored: HashMap<(String, String), CalendarPair> = self.read(|s| {
            s.slots
                .iter()
                .flat_map(|slot| {
                    slot.meta
                        .calendar_pairs
                        .iter()
                        .map(|p| ((slot.meta.id.clone(), p.target.clone()), p.clone()))
                })
                .collect()
        });
        let mut out = Vec::new();
        for src in accounts.iter().filter(|a| a.can_read) {
            for dst in accounts.iter().filter(|a| a.can_read && a.key != src.key) {
                let key = (src.key.clone(), dst.key.clone());
                let pair = stored
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| CalendarPair::new(&dst.key));
                out.push(PairView {
                    source: src.key.clone(),
                    target: dst.key.clone(),
                    target_label: dst.agenda.label.clone(),
                    target_abbr: dst.agenda.abbr.clone(),
                    target_color: dst.agenda.color.clone(),
                    busy_block: pair.busy_block,
                    realtime: pair.realtime,
                    can_write: dst.can_write,
                    write_scope: if dst.can_write || dst.backend != "corp" {
                        String::new()
                    } else {
                        CORP_WRITE_SCOPE.to_string()
                    },
                    off: src.cal_off || dst.cal_off || src.sync_off || dst.sync_off,
                    status: status.get(&key).cloned(),
                });
            }
        }
        out
    }

    pub(super) fn calendar_command(self: &Arc<Self>, c: CalendarCommand) {
        match c {
            CalendarCommand::SetRange { start_ms, end_ms } => {
                if start_ms < 0 || end_ms <= start_ms {
                    return;
                }
                let end_ms = end_ms.min(start_ms.saturating_add(MAX_SPAN_MS));
                lock(&self.cal.shown).range = Some(TimeRange { start_ms, end_ms });
                self.calendar_spawn_refresh(false);
            }
            CalendarCommand::Refresh { force } => self.calendar_spawn_refresh(force),
            CalendarCommand::SetBusyBlock { source, target, on } => {
                self.calendar_set(&source, &target, |d| {
                    settings::set_busy_block(d, &source, &target, on)
                });
            }
            CalendarCommand::SetRealtime {
                source,
                target,
                on,
                confirmed,
            } => {
                self.calendar_set(&source, &target, |d| {
                    settings::set_realtime(d, &source, &target, on, confirmed)
                });
            }
            CalendarCommand::DryRun { source, target } => {
                self.calendar_spawn_run(source, target, Mode::DryRun, Trigger::Manual);
            }
            CalendarCommand::MirrorNow { source, target } => {
                self.calendar_spawn_run(source, target, Mode::Apply, Trigger::Manual);
            }
            CalendarCommand::SetEditAllowed { account, on } => {
                self.calendar_set_edit_allowed(&account, on);
            }
            CalendarCommand::ProposeEdit {
                op,
                account,
                event,
                draft,
            } => self.calendar_propose(op, account, event, draft),
            CalendarCommand::ConfirmEdit { token } => self.calendar_confirm(&token),
            CalendarCommand::CancelEdit => self.calendar_cancel_edit(),
            CalendarCommand::DismissEditResult => self.calendar_dismiss_edit_result(),
        }
    }

    /// Changes a pair's switches through the checked functions of
    /// `core::calendar::settings`, then stores them.
    fn calendar_set(
        self: &Arc<Self>,
        source: &str,
        target: &str,
        change: impl FnOnce(&mut StoreData) -> Result<(), SettingError>,
    ) {
        let mut data = self.read(State::store_data);
        if change(&mut data).is_err() {
            // Refused (unknown account, no warning, ...): nothing changes.
            (self.on_change)();
            return;
        }
        let pairs = data
            .accounts
            .iter()
            .find(|a| a.id == source)
            .map_or_else(Vec::new, |a| a.calendar_pairs.clone());
        let on = pairs
            .iter()
            .find(|p| p.target == target)
            .is_some_and(|p| p.busy_block);
        self.update(|s| {
            if let Some(slot) = s.slots.iter_mut().find(|x| x.meta.id == source) {
                slot.meta.calendar_pairs = pairs;
            }
        });
        self.persist_store();
        // A pair that is switched off starts clean when it is switched on again.
        lock(&self.cal.shown)
            .status
            .remove(&(source.to_string(), target.to_string()));
        if !on {
            let (inner, s, t) = (self.clone(), source.to_string(), target.to_string());
            self.spawn(async move { inner.cal.engine.lock().await.reset_pair(&s, &t) });
        }
        (self.on_change)();
    }

    fn calendar_spawn_refresh(self: &Arc<Self>, force: bool) {
        let inner = self.clone();
        self.spawn(async move { inner.calendar_refresh(force).await });
    }

    fn account_state(a: &CalAccount, cache: &AgendaCache, has_instance: bool) -> AccountState {
        if a.blocked {
            return AccountState::Blocked;
        }
        if a.cal_off {
            return AccountState::Off;
        }
        if !has_instance {
            return AccountState::Loading;
        }
        match cache.last_error(&a.key) {
            Some(ErrorKind::PermissionDenied) => AccountState::Denied {
                scope: cache
                    .last_scope(&a.key)
                    .map(ToString::to_string)
                    .or_else(|| scope_default(&a.backend)),
            },
            Some(kind) => AccountState::Failed(kind),
            None => AccountState::Ok,
        }
    }

    /// Fetches what the view needs and rebuilds its JSON.
    async fn calendar_refresh(self: &Arc<Self>, force: bool) {
        let Some(range) = lock(&self.cal.shown).range else {
            return;
        };
        lock(&self.cal.shown).loading = true;
        (self.on_change)();
        let accounts = self.calendar_accounts();
        let now = now_ms();
        let mut fetch: Vec<(AgendaAccount, Arc<dyn CalendarAccess>)> = Vec::new();
        let mut instances: HashMap<String, bool> = HashMap::new();
        for a in accounts.iter().filter(|a| a.listed()) {
            let instance = self.instance(&a.key);
            instances.insert(a.key.clone(), instance.is_some());
            if a.blocked || a.cal_off {
                continue;
            }
            let Some(instance) = instance else { continue };
            let access = if a.can_read {
                BackendAccess::new(instance, a.account.clone())
            } else {
                BackendAccess::trying(instance, a.account.clone())
            };
            fetch.push((a.agenda.clone(), Arc::new(access)));
        }
        let mut cache = self.cal.agenda.lock().await;
        for a in &accounts {
            if a.blocked || a.cal_off || !a.listed() {
                cache.forget(&a.key);
            }
        }
        let due = force
            || fetch
                .iter()
                .any(|(a, _)| cache.is_stale(&a.key, range, now));
        if due {
            let wide = TimeRange {
                start_ms: range.start_ms.saturating_sub(MARGIN_MS),
                end_ms: range.end_ms.saturating_add(MARGIN_MS),
            };
            cache.refresh(&fetch, wide, now, force).await;
        }
        let listed: Vec<&CalAccount> = accounts.iter().filter(|a| a.listed()).collect();
        let views: Vec<AccountView> = listed
            .iter()
            .map(|a| AccountView {
                account: a.agenda.clone(),
                state: Self::account_state(a, &cache, instances.get(&a.key).copied() == Some(true)),
            })
            .collect();
        let shown_accounts: Vec<AgendaAccount> = listed
            .iter()
            .filter(|a| !a.blocked && !a.cal_off)
            .map(|a| a.agenda.clone())
            .collect();
        let items = cache.query(&shown_accounts, range);
        drop(cache);
        let groups = conflicts::detect(&items, &ConflictSettings::default());
        let json = view::agenda_json(range, &views, &items, &groups, false);
        {
            let mut shown = lock(&self.cal.shown);
            shown.agenda_json = json;
            shown.loading = false;
        }
        (self.on_change)();
    }

    fn calendar_spawn_run(
        self: &Arc<Self>,
        source: String,
        target: String,
        mode: Mode,
        trigger: Trigger,
    ) {
        let inner = self.clone();
        self.spawn(async move {
            inner
                .calendar_run_pair(&source, &target, mode, trigger, false)
                .await;
        });
    }

    fn set_status(&self, source: &str, target: &str, status: PairStatus) {
        lock(&self.cal.shown)
            .status
            .insert((source.to_string(), target.to_string()), status);
        (self.on_change)();
    }

    /// Runs the engine for one pair. `quiet` (the scheduler) leaves the status
    /// alone when nothing happened.
    async fn calendar_run_pair(
        self: &Arc<Self>,
        source: &str,
        target: &str,
        mode: Mode,
        trigger: Trigger,
        quiet: bool,
    ) {
        let accounts = self.calendar_accounts();
        let (Some(src), Some(dst)) = (
            accounts.iter().find(|a| a.key == source),
            accounts.iter().find(|a| a.key == target),
        ) else {
            return;
        };
        if source == target || !src.can_read || !dst.can_read || src.blocked || dst.blocked {
            return;
        }
        let at = now_ms();
        let refused = |stop: &'static str| PairStatus {
            state: "stopped",
            stop,
            ..PairStatus::running(mode == Mode::DryRun, at)
        };
        if src.cal_off || dst.cal_off || src.sync_off || dst.sync_off {
            if !quiet {
                self.set_status(source, target, refused("off"));
            }
            return;
        }
        let (Some(src_instance), Some(dst_instance)) =
            (self.instance(source), self.instance(target))
        else {
            return;
        };
        let pair = self
            .read(|s| {
                s.slots
                    .iter()
                    .find(|x| x.meta.id == source)
                    .and_then(|x| x.meta.calendar_pairs.iter().find(|p| p.target == target))
                    .cloned()
            })
            .unwrap_or_else(|| CalendarPair::new(target));
        let window = TimeRange {
            start_ms: at - SYNC_BEHIND_MS,
            end_ms: at + SYNC_AHEAD_MS,
        };
        let run = PairRun::new(source, &pair, trigger, mode, window);
        let src_access = BackendAccess::new(src_instance, src.account.clone());
        let dst_access = BackendAccess::new(dst_instance, dst.account.clone());
        // The scheduler never waits for a run that is under way.
        let mut engine = if quiet {
            match self.cal.engine.try_lock() {
                Ok(e) => e,
                Err(_) => return,
            }
        } else {
            self.cal.engine.lock().await
        };
        if !quiet {
            self.set_status(
                source,
                target,
                PairStatus::running(mode == Mode::DryRun, at),
            );
        }
        let report = engine.run_pair(&src_access, &dst_access, &run, at).await;
        drop(engine);
        if report.stopped.is_some() {
            tracing::info!(
                "calendar pair stopped: {}",
                report.stopped.map_or("", stop_name)
            );
        }
        let status = PairStatus::from_report(&report, at);
        let changed = report.writes() > 0 || !report.is_clean();
        if mode == Mode::Apply && report.writes() > 0 {
            // The calendars changed: the view reads them again when it is next asked.
            let mut cache = self.cal.agenda.lock().await;
            cache.invalidate(source);
            cache.invalidate(target);
        }
        let same = lock(&self.cal.shown)
            .status
            .get(&(source.to_string(), target.to_string()))
            .is_some_and(|old| {
                PairStatus {
                    at_ms: at,
                    ..old.clone()
                } == status
            });
        if !quiet || changed || !same {
            self.set_status(source, target, status);
        }
    }

    /// One step of the scheduler: runs every pair that is switched on for real
    /// time and can run. Called by the timer of `Core::start_calendar_scheduler`.
    pub(super) async fn calendar_tick(self: &Arc<Self>) {
        let due: Vec<(String, String)> = {
            let accounts = self.calendar_accounts();
            let ok = |key: &str, write: bool| {
                accounts.iter().any(|a| {
                    a.key == key
                        && a.can_read
                        && (a.can_write || !write)
                        && a.connected
                        && !a.cal_off
                        && !a.sync_off
                })
            };
            self.read(|s| {
                s.slots
                    .iter()
                    .flat_map(|slot| {
                        slot.meta
                            .calendar_pairs
                            .iter()
                            .filter(|p| p.busy_block && p.realtime)
                            .map(|p| (slot.meta.id.clone(), p.target.clone()))
                    })
                    .filter(|(src, dst)| ok(src, false) && ok(dst, true))
                    .collect()
            })
        };
        for (source, target) in due {
            self.calendar_run_pair(&source, &target, Mode::Apply, Trigger::Realtime, true)
                .await;
        }
    }

    /// Drops what the calendar holds for a signed-out account: its events, and
    /// every pair that names it.
    pub(super) fn calendar_forget(self: &Arc<Self>, key: &str) {
        self.update(|s| {
            for slot in &mut s.slots {
                slot.meta.calendar_pairs.retain(|p| p.target != key);
                if slot.meta.id == key {
                    slot.meta.calendar_pairs.clear();
                }
            }
        });
        {
            let mut shown = lock(&self.cal.shown);
            shown
                .status
                .retain(|(src, dst), _| src != key && dst != key);
        }
        {
            let mut edit = lock(&self.cal.edit);
            if edit.pending.as_ref().is_some_and(|p| p.account == key) {
                edit.pending = None;
            }
        }
        let (inner, key) = (self.clone(), key.to_string());
        self.spawn(async move {
            inner.cal.agenda.lock().await.forget(&key);
            inner.calendar_refresh(false).await;
        });
    }

    /// Drops everything in memory (all local data was deleted).
    pub(super) fn calendar_clear(self: &Arc<Self>) {
        *lock(&self.cal.shown) = Shown::default();
        *lock(&self.cal.edit) = edit::Edit::default();
        let inner = self.clone();
        self.spawn(async move { inner.cal.agenda.lock().await.clear() });
    }
}
