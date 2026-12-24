//! Focus profiles: named sets of choices that apply together while the person works,
//! meets or is off work.
//!
//! A profile may publish one presence status on the accounts, mute accounts, areas and
//! conversations, choose what still notifies (everything, only the alarm contacts, nothing), end
//! by itself after a time and start by itself on a weekly schedule. Starting is manual unless the
//! person wrote a schedule. Ending puts the presences back as they were before the profile.
//!
//! This file is the pure part: the stored settings, the decision whether a schedule or a timer
//! starts or ends a profile (the time is passed in, so tests never sleep), the plan of which
//! accounts a presence reaches, and the rules the notifier applies. The hub does the writing.
//!
//! A shared status is a run without a named profile: one presence on chosen accounts until a
//! time. It is stored in the run itself (`Active::adhoc`) and mutes nothing.

use serde_json::{Value, json};

use super::notify::{Rule, local_parts};

/// Version of the stored `focus` object (`gui.json`).
pub const VERSION: u64 = 1;
pub const MAX_PROFILES: usize = 16;
/// The longest list of muted accounts, areas or conversations of one profile.
pub const MAX_LIST: usize = 200;
pub const MAX_RULES: usize = 16;
pub const MAX_NAME_CHARS: usize = 40;
/// The longest automatic end: one week.
pub const MAX_MINUTES: u32 = 7 * 24 * 60;
const MAX_ID_CHARS: usize = 256;
/// The presences a profile can publish, by the names of the contract.
pub const PRESENCES: &[&str] = &["available", "busy", "dnd", "away", "brb", "offline"];
/// The id of the shared status run. Not a valid profile id, so it never meets a named profile.
pub const SHARED_ID: &str = ":shared";

/// What still notifies while a profile is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Policy {
    /// Everything except what the profile mutes.
    #[default]
    All,
    /// Only alarm contacts and keywords (see `alarm`).
    Alarm,
    /// Nothing, not even an alarm.
    None,
}

impl Policy {
    pub fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Alarm => "alarm",
            Self::None => "none",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "all" => Some(Self::All),
            "alarm" => Some(Self::Alarm),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// The presence to publish; `None` leaves the status alone.
    pub presence: Option<String>,
    /// The accounts the presence is published on; empty is all that can.
    pub accounts: Vec<String>,
    pub mute_accounts: Vec<String>,
    pub mute_areas: Vec<String>,
    /// Conversations as `account|conversation`.
    pub mute_conversations: Vec<String>,
    pub policy: Policy,
    /// The profile ends by itself after this many minutes; 0 for never.
    pub auto_end_minutes: u32,
    /// Starts by itself in these spans (weekdays and times of the local time); empty is manual only.
    pub schedule: Vec<Rule>,
}

/// What a presence was before a profile changed it: `None` is "the service decides".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prev {
    pub account: String,
    pub presence: Option<String>,
}

/// The profile that is on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Active {
    pub profile: String,
    pub started_ms: i64,
    /// The moment it ends by itself; 0 for none.
    pub end_ms: i64,
    /// A schedule started it (and ends it).
    pub by_schedule: bool,
    /// The accounts the presence has still to be published on (not connected yet).
    pub pending: Vec<String>,
    /// What to put back; an entry goes once it is back.
    pub previous: Vec<Prev>,
    /// The profile is over: nothing is muted any more, the presences are being put back.
    pub ending: bool,
    /// A shared status: the run has no named profile, this is its presence and its accounts.
    pub adhoc: Option<Profile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FocusPrefs {
    pub profiles: Vec<Profile>,
    pub active: Option<Active>,
    /// A profile the person ended by hand while its schedule still covers the time: it does
    /// not start again until the schedule has ended once.
    pub suppressed: String,
}

/// What the notifier applies while a profile is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    pub policy: Policy,
    pub accounts: Vec<String>,
    pub areas: Vec<String>,
    pub conversations: Vec<String>,
}

impl Rules {
    /// Whether a message is held back. An alarm passes unless nothing may notify.
    pub fn blocks(&self, account: &str, area: &str, conversation_key: &str, alarm: bool) -> bool {
        match self.policy {
            Policy::None => true,
            Policy::Alarm => !alarm,
            Policy::All => {
                !alarm
                    && (self.accounts.iter().any(|a| a == account)
                        || (!area.is_empty() && self.areas.iter().any(|a| a == area))
                        || self.conversations.iter().any(|c| c == conversation_key))
            }
        }
    }
}

/// What the clock says about the profile that is on or about to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Due {
    Nothing,
    Start(String),
    End,
    /// The schedule that was ended by hand is over: the profile may start by itself again.
    ClearSuppressed,
}

/// Why a presence does not reach an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// The service has no presence to set.
    Capability,
    /// The account is blocked by the security policy.
    Blocked,
    /// The account's own privacy setting says the presence is not shared.
    Privacy,
}

impl Skip {
    pub fn name(self) -> &'static str {
        match self {
            Self::Capability => "capability",
            Self::Blocked => "blocked",
            Self::Privacy => "privacy",
        }
    }
}

/// What the plan needs to know of one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub key: String,
    pub can_set: bool,
    pub blocked: bool,
    /// The account's privacy setting for the presence is "off".
    pub privacy_off: bool,
}

/// The accounts a profile's presence goes to, and the ones it does not (with the reason). Only
/// what the account's privacy setting allows is published.
pub fn plan(profile: &Profile, peers: &[Peer]) -> (Vec<String>, Vec<(String, Skip)>) {
    let (mut go, mut skip) = (Vec::new(), Vec::new());
    if profile.presence.is_none() {
        return (go, skip);
    }
    for p in peers {
        if !profile.accounts.is_empty() && !profile.accounts.contains(&p.key) {
            continue;
        }
        if p.blocked {
            skip.push((p.key.clone(), Skip::Blocked));
        } else if p.privacy_off {
            skip.push((p.key.clone(), Skip::Privacy));
        } else if !p.can_set {
            skip.push((p.key.clone(), Skip::Capability));
        } else {
            go.push(p.key.clone());
        }
    }
    (go, skip)
}

/// Which accounts can show a presence at all, whatever it is, and why the others cannot.
pub fn plan_any(peers: &[Peer]) -> (Vec<String>, Vec<(String, Skip)>) {
    let any = Profile {
        presence: Some(String::new()),
        ..Profile::default()
    };
    plan(&any, peers)
}

fn clean(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// An id of a profile: letters, digits, `-` and `_`, at most 32.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn strings(v: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in v.and_then(Value::as_array).into_iter().flatten() {
        let s = s.as_str().map_or_default(|t| clean(t, MAX_ID_CHARS));
        if !s.is_empty() && !out.contains(&s) && out.len() < MAX_LIST {
            out.push(s);
        }
    }
    out
}

impl Profile {
    /// A profile of a JSON object; `None` without a usable id or name.
    pub fn from_value(v: &Value) -> Option<Self> {
        let id = v.get("id")?.as_str().filter(|i| valid_id(i))?.to_string();
        let name = clean(v.get("name")?.as_str()?, MAX_NAME_CHARS);
        if name.is_empty() {
            return None;
        }
        let presence = v
            .get("presence")
            .and_then(Value::as_str)
            .filter(|p| PRESENCES.contains(p))
            .map(str::to_string);
        let mut schedule: Vec<Rule> = v
            .get("schedule")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Rule::from_value)
            .collect();
        schedule.truncate(MAX_RULES);
        Some(Self {
            id,
            name,
            presence,
            accounts: strings(v.get("accounts")),
            mute_accounts: strings(v.get("muteAccounts")),
            mute_areas: strings(v.get("muteAreas")),
            mute_conversations: strings(v.get("muteConversations")),
            policy: v
                .get("policy")
                .and_then(Value::as_str)
                .and_then(Policy::parse)
                .unwrap_or_default(),
            auto_end_minutes: v
                .get("autoEndMinutes")
                .and_then(Value::as_u64)
                .map_or(0, |m| {
                    u32::try_from(m.min(u64::from(MAX_MINUTES))).unwrap_or(0)
                }),
            schedule,
        })
    }

    /// The profile of a shared status: a presence on chosen accounts, nothing else. `None`
    /// without a presence or without accounts (an empty list would mean all).
    pub fn shared(presence: &str, accounts: Vec<String>) -> Option<Self> {
        (PRESENCES.contains(&presence) && !accounts.is_empty()).then(|| Self {
            id: SHARED_ID.into(),
            presence: Some(presence.into()),
            accounts,
            ..Self::default()
        })
    }

    fn shared_from_value(v: &Value) -> Option<Self> {
        Self::shared(v.get("presence")?.as_str()?, strings(v.get("accounts")))
    }

    pub fn to_value(&self) -> Value {
        json!({
            "id": self.id, "name": self.name, "presence": self.presence,
            "accounts": self.accounts, "muteAccounts": self.mute_accounts,
            "muteAreas": self.mute_areas, "muteConversations": self.mute_conversations,
            "policy": self.policy.name(), "autoEndMinutes": self.auto_end_minutes,
            "schedule": self.schedule.iter().map(|r| r.to_value()).collect::<Vec<_>>(),
        })
    }
}

impl Active {
    fn from_value(v: &Value) -> Option<Self> {
        let adhoc = v.get("adhoc").and_then(Profile::shared_from_value);
        let profile = if adhoc.is_some() {
            SHARED_ID.to_string()
        } else {
            v.get("profile")?
                .as_str()
                .filter(|p| valid_id(p))?
                .to_string()
        };
        let num = |k: &str| v.get(k).and_then(Value::as_i64).unwrap_or(0).max(0);
        let previous = v
            .get("previous")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(MAX_LIST)
            .filter_map(|p| {
                let account = clean(p.get("account")?.as_str()?, MAX_ID_CHARS);
                let presence = p
                    .get("presence")
                    .and_then(Value::as_str)
                    .filter(|x| PRESENCES.contains(x))
                    .map(str::to_string);
                (!account.is_empty()).then_some(Prev { account, presence })
            })
            .collect();
        Some(Self {
            profile,
            started_ms: num("startedMs"),
            end_ms: num("endMs"),
            by_schedule: v.get("bySchedule").and_then(Value::as_bool) == Some(true),
            pending: strings(v.get("pending")),
            previous,
            ending: v.get("ending").and_then(Value::as_bool) == Some(true),
            adhoc,
        })
    }

    fn to_value(&self) -> Value {
        let mut v = json!({
            "profile": self.profile, "startedMs": self.started_ms, "endMs": self.end_ms,
            "bySchedule": self.by_schedule, "pending": self.pending, "ending": self.ending,
            "previous": self.previous.iter()
                .map(|p| json!({"account": p.account, "presence": p.presence}))
                .collect::<Vec<_>>(),
        });
        // Only a shared status has the key: the stored form of a profile run stays as it was.
        if let Some(a) = &self.adhoc {
            v["adhoc"] = json!({"presence": a.presence, "accounts": a.accounts});
        }
        v
    }
}

impl FocusPrefs {
    /// Reads the stored object; what is wrong is dropped, a newer version gives the defaults.
    pub fn from_value(v: &Value) -> Self {
        if v.get("version").and_then(Value::as_u64) != Some(VERSION) {
            return Self::default();
        }
        let mut p = Self::default();
        for x in v
            .get("profiles")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(profile) = Profile::from_value(x)
                && p.profiles.len() < MAX_PROFILES
                && p.profile(&profile.id).is_none()
            {
                p.profiles.push(profile);
            }
        }
        p.active = v
            .get("active")
            .and_then(Active::from_value)
            .filter(|a| a.adhoc.is_some() || p.profile(&a.profile).is_some());
        p.suppressed = v
            .get("suppressed")
            .and_then(Value::as_str)
            .filter(|s| valid_id(s))
            .unwrap_or_default()
            .to_string();
        p
    }

    pub fn to_value(&self) -> Value {
        json!({
            "version": VERSION,
            "profiles": self.profiles.iter().map(Profile::to_value).collect::<Vec<_>>(),
            "active": self.active.as_ref().map(Active::to_value),
            "suppressed": self.suppressed,
        })
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// Adds or replaces a profile; `false` when the list is full.
    pub fn upsert(&mut self, profile: Profile) -> bool {
        if let Some(i) = self.profiles.iter().position(|p| p.id == profile.id) {
            self.profiles[i] = profile;
            return true;
        }
        if self.profiles.len() >= MAX_PROFILES {
            return false;
        }
        self.profiles.push(profile);
        true
    }

    /// Removes a profile; the one that is on goes with it (the hub puts the presences back).
    pub fn remove(&mut self, id: &str) {
        self.profiles.retain(|p| p.id != id);
    }

    /// A free id for a new profile.
    pub fn fresh_id(&self, seed: u64) -> String {
        let mut n = seed;
        loop {
            let id = format!("p{n:x}");
            if self.profile(&id).is_none() {
                return id;
            }
            n = n.wrapping_add(1);
        }
    }

    /// The run and its profile (the shared status has its own), also while it is being ended.
    pub fn active_profile(&self) -> Option<(&Active, &Profile)> {
        let a = self.active.as_ref()?;
        Some((a, a.adhoc.as_ref().or_else(|| self.profile(&a.profile))?))
    }

    /// The profile that is on, as long as it is not being ended.
    pub fn running(&self) -> Option<(&Active, &Profile)> {
        self.active_profile().filter(|(a, _)| !a.ending)
    }

    /// What the notifier applies; `None` when no profile is on. A shared status mutes nothing.
    pub fn rules(&self) -> Option<Rules> {
        let (a, p) = self.running()?;
        if a.adhoc.is_some() {
            return None;
        }
        Some(Rules {
            policy: p.policy,
            accounts: p.mute_accounts.clone(),
            areas: p.mute_areas.clone(),
            conversations: p.mute_conversations.clone(),
        })
    }

    pub(crate) fn covers(profile: &Profile, now_ms: i64, offset_secs: i32) -> bool {
        let (day, minute) = local_parts(now_ms, offset_secs);
        profile.schedule.iter().any(|r| r.covers(day, minute))
    }

    /// What the time asks for. Called now and then (the timer of the hub).
    pub fn due(&self, now_ms: i64, offset_secs: i32) -> Due {
        if let Some(a) = &self.active {
            if a.ending {
                return Due::Nothing;
            }
            let Some((_, p)) = self.active_profile() else {
                return Due::End;
            };
            if a.end_ms > 0 && now_ms >= a.end_ms {
                return Due::End;
            }
            if a.by_schedule && !Self::covers(p, now_ms, offset_secs) {
                return Due::End;
            }
            return Due::Nothing;
        }
        if !self.suppressed.is_empty() {
            let still = self
                .profile(&self.suppressed)
                .is_some_and(|p| Self::covers(p, now_ms, offset_secs));
            if !still {
                return Due::ClearSuppressed;
            }
        }
        self.profiles
            .iter()
            .find(|p| p.id != self.suppressed && Self::covers(p, now_ms, offset_secs))
            .map_or(Due::Nothing, |p| Due::Start(p.id.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2024-01-01 was a Monday; `at(day, h, m)` is that day of January 2024 (UTC).
    fn at(day: i64, h: i64, m: i64) -> i64 {
        (1_704_067_200 + (day - 1) * 86_400 + h * 3_600 + m * 60) * 1000
    }

    fn profile(id: &str) -> Profile {
        Profile {
            id: id.into(),
            name: id.to_uppercase(),
            presence: Some("dnd".into()),
            ..Profile::default()
        }
    }

    fn scheduled() -> FocusPrefs {
        let mut p = profile("work");
        p.schedule = vec![Rule::new(0b001_1111, 9 * 60, 17 * 60).unwrap()];
        let mut prefs = FocusPrefs::default();
        prefs.upsert(p);
        prefs.upsert(profile("manual"));
        prefs
    }

    fn on(prefs: &mut FocusPrefs, id: &str, by_schedule: bool, end_ms: i64) {
        prefs.active = Some(Active {
            profile: id.into(),
            by_schedule,
            end_ms,
            ..Active::default()
        });
    }

    #[test]
    fn nothing_starts_without_a_schedule() {
        let mut prefs = FocusPrefs::default();
        prefs.upsert(profile("manual"));
        assert_eq!(prefs.due(at(1, 12, 0), 0), Due::Nothing);
        assert!(prefs.rules().is_none());
    }

    #[test]
    fn a_schedule_starts_and_ends_a_profile_with_the_clock_given() {
        let mut prefs = scheduled();
        assert_eq!(prefs.due(at(1, 8, 59), 0), Due::Nothing);
        assert_eq!(prefs.due(at(1, 9, 0), 0), Due::Start("work".into()));
        // Saturday: not a listed day.
        assert_eq!(prefs.due(at(6, 10, 0), 0), Due::Nothing);
        // The zone counts: 08:30 UTC is 09:30 at +1 h.
        assert_eq!(prefs.due(at(1, 8, 30), 3600), Due::Start("work".into()));
        on(&mut prefs, "work", true, 0);
        assert_eq!(prefs.due(at(1, 16, 59), 0), Due::Nothing);
        assert_eq!(prefs.due(at(1, 17, 0), 0), Due::End);
    }

    #[test]
    fn a_manual_profile_ignores_the_schedule_and_ends_on_its_timer() {
        let mut prefs = scheduled();
        on(&mut prefs, "work", false, at(1, 11, 0));
        // Outside the schedule, but started by hand: it stays.
        assert_eq!(prefs.due(at(1, 10, 59), 0), Due::Nothing);
        assert_eq!(prefs.due(at(1, 11, 0), 0), Due::End);
        on(&mut prefs, "manual", false, 0);
        assert_eq!(prefs.due(at(30, 3, 0), 0), Due::Nothing, "no end set");
        prefs.remove("manual");
        assert_eq!(prefs.due(at(1, 3, 0), 0), Due::End, "its profile is gone");
    }

    #[test]
    fn ending_by_hand_does_not_restart_it_until_the_schedule_is_over() {
        let mut prefs = scheduled();
        prefs.suppressed = "work".into();
        assert_eq!(prefs.due(at(1, 10, 0), 0), Due::Nothing);
        assert_eq!(prefs.due(at(1, 17, 1), 0), Due::ClearSuppressed);
        prefs.suppressed.clear();
        assert_eq!(prefs.due(at(2, 9, 0), 0), Due::Start("work".into()));
    }

    #[test]
    fn rules_hold_back_what_the_profile_says_and_an_alarm_passes() {
        let r = |policy| Rules {
            policy,
            accounts: vec!["corp:a".into()],
            areas: vec!["w".into()],
            conversations: vec!["corp:b|c1".into()],
        };
        let all = r(Policy::All);
        assert!(all.blocks("corp:a", "", "corp:a|x", false));
        assert!(all.blocks("corp:z", "w", "corp:z|x", false));
        assert!(all.blocks("corp:b", "", "corp:b|c1", false));
        assert!(!all.blocks("corp:b", "", "corp:b|c2", false));
        assert!(
            !all.blocks("corp:a", "w", "corp:b|c1", true),
            "an alarm passes"
        );
        let only = r(Policy::Alarm);
        assert!(only.blocks("corp:q", "", "corp:q|x", false));
        assert!(!only.blocks("corp:q", "", "corp:q|x", true));
        let none = r(Policy::None);
        assert!(
            none.blocks("corp:q", "", "corp:q|x", true),
            "none means none"
        );
        // An account without an area is not muted by an empty area name.
        let blank = Rules {
            areas: vec![String::new()],
            ..r(Policy::All)
        };
        assert!(!blank.blocks("corp:q", "", "corp:q|x", false));
    }

    #[test]
    fn a_profile_ending_mutes_nothing() {
        let mut prefs = scheduled();
        on(&mut prefs, "manual", false, 0);
        prefs.profiles[1].policy = Policy::None;
        assert!(prefs.rules().is_some());
        prefs.active.as_mut().unwrap().ending = true;
        assert!(prefs.rules().is_none());
        assert_eq!(prefs.due(at(1, 12, 0), 0), Due::Nothing);
    }

    fn peer(key: &str, can: bool, blocked: bool, privacy_off: bool) -> Peer {
        Peer {
            key: key.into(),
            can_set: can,
            blocked,
            privacy_off,
        }
    }

    #[test]
    fn the_presence_reaches_only_accounts_that_may_share_it() {
        let peers = [
            peer("a", true, false, false),
            peer("b", true, false, true),
            peer("c", false, false, false),
            peer("d", true, true, false),
        ];
        let mut p = profile("x");
        let (go, skip) = plan(&p, &peers);
        assert_eq!(go, ["a"]);
        assert_eq!(
            skip,
            [
                ("b".to_string(), Skip::Privacy),
                ("c".to_string(), Skip::Capability),
                ("d".to_string(), Skip::Blocked)
            ]
        );
        // A choice of accounts limits the plan; no presence publishes nothing.
        p.accounts = vec!["a".into(), "b".into()];
        let (go, skip) = plan(&p, &peers);
        assert_eq!((go, skip.len()), (vec!["a".to_string()], 1));
        p.presence = None;
        assert_eq!(plan(&p, &peers), (vec![], vec![]));
    }

    #[test]
    fn stored_form_round_trips_and_hostile_input_is_cleaned() {
        let mut prefs = scheduled();
        prefs.profiles[0].mute_accounts = vec!["corp:a".into()];
        prefs.profiles[0].policy = Policy::Alarm;
        prefs.profiles[0].auto_end_minutes = 90;
        on(&mut prefs, "work", true, 5);
        prefs.active.as_mut().unwrap().previous = vec![Prev {
            account: "corp:a".into(),
            presence: Some("away".into()),
        }];
        prefs.active.as_mut().unwrap().pending = vec!["corp:b".into()];
        assert_eq!(FocusPrefs::from_value(&prefs.to_value()), prefs);
        for bad in [
            json!(null),
            json!([1]),
            json!({"version": 9}),
            json!({"version": 1, "profiles": [1, {"id": "../x", "name": "n"}, {"id": "ok"}, {"id": "ok", "name": "\u{1}"}]}),
        ] {
            assert!(FocusPrefs::from_value(&bad).profiles.is_empty());
        }
        let many: Vec<Value> = (0..100)
            .map(|i| {
                json!({"id": format!("p{i}"), "name": "x".repeat(500), "presence": "bogus",
                            "policy": "weird", "autoEndMinutes": u64::MAX,
                            "muteAccounts": (0..1000).map(|n| n.to_string()).collect::<Vec<_>>()})
            })
            .collect();
        let p = FocusPrefs::from_value(&json!({"version": 1, "profiles": many}));
        assert_eq!(p.profiles.len(), MAX_PROFILES);
        let first = &p.profiles[0];
        assert_eq!(first.name.chars().count(), MAX_NAME_CHARS);
        assert!(first.presence.is_none() && first.policy == Policy::All);
        assert_eq!(first.auto_end_minutes, MAX_MINUTES);
        assert_eq!(first.mute_accounts.len(), MAX_LIST);
        // An active profile that does not exist is dropped.
        let q = FocusPrefs::from_value(&json!({"version": 1, "active": {"profile": "nope"}}));
        assert!(q.active.is_none());
    }

    #[test]
    fn a_shared_status_ends_on_its_time_mutes_nothing_and_round_trips() {
        assert!(
            Profile::shared("dnd", vec![]).is_none(),
            "no accounts is not all"
        );
        assert!(Profile::shared("auto", vec!["a".into()]).is_none());
        let mut prefs = scheduled();
        let shared = Profile::shared("busy", vec!["corp:a".into(), "corp:b".into()]).unwrap();
        prefs.active = Some(Active {
            profile: SHARED_ID.into(),
            end_ms: at(1, 13, 0),
            previous: vec![Prev {
                account: "corp:a".into(),
                presence: None,
            }],
            adhoc: Some(shared.clone()),
            ..Active::default()
        });
        assert!(prefs.rules().is_none(), "a shared status mutes nothing");
        assert_eq!(prefs.running().map(|(_, p)| p), Some(&shared));
        // A schedule does not start while it runs; its time ends it.
        assert_eq!(prefs.due(at(1, 12, 59), 0), Due::Nothing);
        assert_eq!(prefs.due(at(1, 13, 0), 0), Due::End);
        let v = prefs.to_value();
        assert_eq!(v["active"]["adhoc"]["presence"], "busy");
        assert_eq!(FocusPrefs::from_value(&v), prefs);
        // It never takes the place of a named profile, whatever its stored id says.
        let mut odd = v.clone();
        odd["active"]["profile"] = json!("work");
        assert_eq!(FocusPrefs::from_value(&odd), prefs);
        // A broken shared status is dropped, not read as a profile run.
        let mut broken = v;
        broken["active"]["adhoc"]["accounts"] = json!([]);
        assert!(FocusPrefs::from_value(&broken).active.is_none());
    }

    #[test]
    fn a_stored_run_of_an_older_version_loads_unchanged() {
        // Written before the shared status existed: no `adhoc` key anywhere.
        let old = json!({
            "version": 1,
            "profiles": [{"id": "work", "name": "Work", "presence": "dnd", "accounts": [],
                          "muteAccounts": [], "muteAreas": [], "muteConversations": [],
                          "policy": "alarm", "autoEndMinutes": 30, "schedule": []}],
            "active": {"profile": "work", "startedMs": 1, "endMs": 2, "bySchedule": false,
                       "pending": ["corp:a"], "ending": false,
                       "previous": [{"account": "corp:a", "presence": "away"}]},
            "suppressed": "",
        });
        let prefs = FocusPrefs::from_value(&old);
        let a = prefs.active.as_ref().unwrap();
        assert!(a.adhoc.is_none());
        assert_eq!((a.profile.as_str(), a.end_ms), ("work", 2));
        assert_eq!(prefs.rules().unwrap().policy, Policy::Alarm);
        // Written back, the run has exactly the keys it had.
        assert_eq!(prefs.to_value(), old);
    }

    #[test]
    fn ids_are_fresh_and_valid() {
        let mut prefs = FocusPrefs::default();
        let a = prefs.fresh_id(7);
        assert!(valid_id(&a));
        prefs.upsert(profile(&a));
        assert_ne!(prefs.fresh_id(7), a);
        assert!(!valid_id("") && !valid_id("a b") && !valid_id(&"x".repeat(33)));
        for i in 0..MAX_PROFILES + 3 {
            prefs.upsert(profile(&format!("q{i}")));
        }
        assert_eq!(prefs.profiles.len(), MAX_PROFILES);
        assert!(!prefs.upsert(profile("overflow")));
    }
}
