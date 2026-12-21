//! The JSON the calendar view and the mirroring settings show (the `Calendar`
//! singleton of `docs/gui-contract.md`). Pure: no state, no clock, no backend.
//!
//! The view is read only. It carries what the agenda holds in memory, the
//! overlaps between accounts, and per account why it may have nothing to show
//! (switched off, permission missing with the permission's name, failed).

use std::collections::HashMap;

use serde_json::{Value, json};
use whinchat_protocol::{BusyStatus, ErrorKind, TimeRange};

use super::agenda::{AgendaAccount, AgendaItem};
use super::conflicts::ConflictGroup;
use super::sync::{Mode, OpKind, Report, Stop};

/// The most events one view lists.
pub const MAX_EVENTS: usize = 2_000;

/// Why an account has or has not events in the view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountState {
    /// Events are shown (possibly none).
    Ok,
    /// The first fetch is under way.
    Loading,
    /// The calendar is switched off for this account in the privacy settings.
    Off,
    /// The service refused: the permission is missing; `scope` names it when known.
    Denied { scope: Option<String> },
    /// The fetch failed; the older events (if any) stay.
    Failed(ErrorKind),
    /// The account is blocked by its security policy.
    Blocked,
}

/// One account of the view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountView {
    pub account: AgendaAccount,
    pub state: AccountState,
}

/// The name of an error kind in the interface (`calendar-error-<name>`).
pub fn kind_name(k: ErrorKind) -> &'static str {
    match k {
        ErrorKind::NotSignedIn | ErrorKind::SessionExpired => "sign-in",
        ErrorKind::Network => "network",
        ErrorKind::RateLimited => "rate-limited",
        ErrorKind::PermissionDenied => "denied",
        ErrorKind::InsecureConnection => "insecure",
        _ => "service",
    }
}

fn account_json(a: &AccountView) -> Value {
    let (status, scope, error) = match &a.state {
        AccountState::Ok => ("ok", None, ""),
        AccountState::Loading => ("loading", None, ""),
        AccountState::Off => ("off", None, ""),
        AccountState::Denied { scope } => ("denied", scope.as_deref(), ""),
        AccountState::Failed(k) => ("error", None, kind_name(*k)),
        AccountState::Blocked => ("blocked", None, ""),
    };
    json!({
        "key": a.account.key, "label": a.account.label, "abbr": a.account.abbr,
        "color": a.account.color, "status": status, "scope": scope.unwrap_or(""),
        "error": error,
    })
}

/// The id of an event across accounts.
pub fn event_key(item: &AgendaItem) -> String {
    format!("{}\u{1f}{}", item.account, item.event.id.0)
}

/// `{"startMs","endMs","accounts":[...],"events":[...],"conflicts":[...]}`.
///
/// `items` are in agenda order; every event that is part of a conflict group
/// carries `conflict` (the index in `conflicts`) and `conflictWith` (the
/// labels of the other accounts of the group). Events are not changed, only
/// described; a hidden title is the empty text and the interface says "busy".
pub fn agenda_json(
    range: TimeRange,
    accounts: &[AccountView],
    items: &[AgendaItem],
    groups: &[ConflictGroup],
    loading: bool,
) -> String {
    let label_of: HashMap<&str, &str> = accounts
        .iter()
        .map(|a| (a.account.key.as_str(), a.account.label.as_str()))
        .collect();
    let mut group_of: HashMap<String, usize> = HashMap::new();
    for (n, g) in groups.iter().enumerate() {
        for i in &g.items {
            group_of.insert(event_key(i), n);
        }
    }
    let events: Vec<Value> = items
        .iter()
        .take(MAX_EVENTS)
        .map(|i| {
            let e = &i.event;
            let conflict = group_of.get(&event_key(i)).copied();
            let with: Vec<&str> = conflict.map_or_else(Vec::new, |g| {
                groups[g]
                    .accounts()
                    .into_iter()
                    .filter(|a| *a != i.account)
                    .filter_map(|a| label_of.get(a).copied())
                    .collect()
            });
            json!({
                "id": event_key(i), "account": i.account, "abbr": i.abbr, "color": i.color,
                "title": e.title.as_deref().unwrap_or(""),
                "startMs": e.start_ms, "endMs": e.end_ms, "allDay": e.all_day,
                "status": busy_name(e.busy_status),
                "location": e.location.as_deref().unwrap_or(""),
                "mirrored": e.origin_marker.is_some(),
                "conflict": conflict.map_or(-1, |g| i64::try_from(g).unwrap_or(-1)),
                "conflictWith": with,
            })
        })
        .collect();
    let conflicts: Vec<Value> = groups
        .iter()
        .map(|g| {
            json!({
                "startMs": g.start_ms, "endMs": g.end_ms,
                "accounts": g.accounts(),
                "count": g.items.len(),
            })
        })
        .collect();
    json!({
        "startMs": range.start_ms, "endMs": range.end_ms, "loading": loading,
        "accounts": accounts.iter().map(account_json).collect::<Vec<_>>(),
        "events": events, "conflicts": conflicts,
    })
    .to_string()
}

fn busy_name(b: BusyStatus) -> &'static str {
    match b {
        BusyStatus::Free => "free",
        BusyStatus::Tentative => "tentative",
        BusyStatus::Busy => "busy",
        BusyStatus::OutOfOffice => "oof",
        BusyStatus::WorkingElsewhere => "elsewhere",
        _ => "busy",
    }
}

// ---- the mirroring settings ----

/// What the last run or dry run of a pair did, as the settings show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairStatus {
    /// `running`, `done` or `stopped`.
    pub state: &'static str,
    pub dry: bool,
    /// What a dry run would do, or what the run planned and then did (counts only).
    pub create: u32,
    pub update: u32,
    pub delete: u32,
    pub unchanged: usize,
    /// Why it did not (fully) happen; `""` for nothing special.
    pub stop: &'static str,
    pub failed: usize,
    pub at_ms: i64,
}

impl PairStatus {
    pub fn running(dry: bool, at_ms: i64) -> Self {
        Self {
            state: "running",
            dry,
            create: 0,
            update: 0,
            delete: 0,
            unchanged: 0,
            stop: "",
            failed: 0,
            at_ms,
        }
    }

    /// From a report: a dry run shows what is planned, a real run what was done.
    pub fn from_report(r: &Report, at_ms: i64) -> Self {
        let dry = r.mode == Mode::DryRun;
        let planned = |k: OpKind| {
            u32::try_from(r.planned.iter().filter(|(o, _)| *o == k).count()).unwrap_or(u32::MAX)
        };
        let (create, update, delete) = if dry {
            (
                planned(OpKind::Create),
                planned(OpKind::Update),
                planned(OpKind::Delete),
            )
        } else {
            (r.created, r.updated, r.deleted)
        };
        let stop = r.stopped.map_or("", stop_name);
        Self {
            state: if r.stopped.is_some() {
                "stopped"
            } else {
                "done"
            },
            dry,
            create,
            update,
            delete,
            unchanged: r.unchanged,
            stop,
            failed: r.failed.len(),
            at_ms,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "state": self.state, "dry": self.dry, "create": self.create, "update": self.update,
            "delete": self.delete, "unchanged": self.unchanged, "stop": self.stop,
            "failed": self.failed, "atMs": self.at_ms,
        })
    }
}

/// The name of a stop (`calendar-stop-<name>`).
pub fn stop_name(s: Stop) -> &'static str {
    match s {
        Stop::Disabled => "disabled",
        Stop::KillSwitch => "kill",
        Stop::RunCap => "run-cap",
        Stop::DayCap => "day-cap",
        Stop::RateLimited => "rate-limited",
        Stop::BackingOff { .. } => "backing-off",
        Stop::SourceUnreadable(_) => "source",
        Stop::TargetUnreadable(_) => "target",
        Stop::TargetUnwritable => "unwritable",
        Stop::MarkerNotStored => "marker",
    }
}

/// One ordered pair of accounts in the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairView {
    pub source: String,
    pub target: String,
    pub target_label: String,
    pub target_abbr: String,
    pub target_color: String,
    pub busy_block: bool,
    pub realtime: bool,
    /// The target can create, change and delete events.
    pub can_write: bool,
    /// The permission that is missing for `can_write`, when the backend names one.
    pub write_scope: String,
    /// The calendar or its sync is switched off for one of the two accounts.
    pub off: bool,
    pub status: Option<PairStatus>,
}

/// `[{"source","target",...}]`.
pub fn pairs_json(pairs: &[PairView]) -> String {
    Value::Array(
        pairs
            .iter()
            .map(|p| {
                json!({
                    "source": p.source, "target": p.target, "targetLabel": p.target_label,
                    "targetAbbr": p.target_abbr, "targetColor": p.target_color,
                    "busyBlock": p.busy_block, "realtime": p.realtime,
                    "canWrite": p.can_write, "writeScope": p.write_scope, "off": p.off,
                    "status": p.status.as_ref().map(PairStatus::to_json),
                })
            })
            .collect(),
    )
    .to_string()
}
