//! Desktop notifications: the decision whether a message is shown, per area
//! settings with a weekly do-not-disturb schedule, rate limiting and grouping.
//!
//! Everything here is plain logic: no clock of its own (the caller passes the
//! time in milliseconds and the offset of the local time zone), no I/O, no
//! sleeping. What is sent goes through the [`NotificationSink`] trait; the
//! real one talks D-Bus (`desktop.rs`), tests and `--demo` record.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

/// Version of the stored `notifications` object (`gui.json`, settings export).
pub const VERSION: u64 = 1;
/// At most this many rules per area, and at most this many areas with own settings.
pub const MAX_RULES: usize = 16;
pub const MAX_AREAS: usize = 32;
/// One notification per conversation in this time; the newest message waits and replaces.
pub const PER_CONVERSATION_MS: i64 = 3_000;
/// At most this many notifications in the window below; the rest becomes one summary.
pub const GLOBAL_MAX: usize = 10;
/// How many message ids the notifier remembers to recognise a replay.
const SEEN_MAX: usize = 512;
pub const GLOBAL_WINDOW_MS: i64 = 60_000;
/// A notification shows at most this many characters of a message.
pub const MAX_BODY_CHARS: usize = 200;
const DAY_MS: i64 = 86_400_000;

// ---- time ----

/// The time as the notification logic needs it. Injected, so tests never sleep.
pub trait Clock: Send + Sync {
    /// Milliseconds since the Unix epoch.
    fn now_ms(&self) -> i64;
    /// Seconds the local time is ahead of UTC (negative west of it).
    fn utc_offset_secs(&self) -> i32;
    /// The same at another moment (daylight saving changes); a clock that knows no zone
    /// rules says the current offset for every moment.
    fn utc_offset_at(&self, _ms: i64) -> i32 {
        self.utc_offset_secs()
    }
}

/// The real time; the zone offset comes from `offset` (the interface asks Qt).
pub struct SystemClock {
    pub offset: fn() -> i32,
}

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        super::state::now_ms()
    }

    fn utc_offset_secs(&self) -> i32 {
        (self.offset)()
    }
}

/// Weekday (Monday 0 to Sunday 6) and minute of the day (0 to 1439) of a moment in the local time.
pub fn local_parts(now_ms: i64, offset_secs: i32) -> (u8, u16) {
    let local = now_ms.div_euclid(1000) + i64::from(offset_secs);
    let days = local.div_euclid(86_400);
    let minute = local.rem_euclid(86_400) / 60;
    // 1970-01-01 was a Thursday (3).
    (
        u8::try_from((days + 3).rem_euclid(7)).unwrap_or(0),
        u16::try_from(minute).unwrap_or(0),
    )
}

/// The next 08:00 local time after `now_ms`, as a moment (the end of "until tomorrow").
pub fn next_morning(now_ms: i64, offset_secs: i32) -> i64 {
    let local = now_ms + i64::from(offset_secs) * 1000;
    let mut target = local.div_euclid(DAY_MS) * DAY_MS + 8 * 3_600_000;
    if target <= local {
        target += DAY_MS;
    }
    target - i64::from(offset_secs) * 1000
}

// ---- the schedule ----

/// A do-not-disturb rule: on these weekdays from `start` to `end`. When `end` is earlier
/// than `start` the span runs over midnight into the next day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    /// Bit 0 Monday to bit 6 Sunday.
    pub days: u8,
    /// Minute of the day, 0 to 1439.
    pub start: u16,
    pub end: u16,
}

fn parse_time(text: &str) -> Option<u16> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
    (h < 24 && m < 60).then(|| h * 60 + m)
}

fn time_text(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

impl Rule {
    /// `None` for a rule without days or with an empty span (start equal to end).
    pub fn new(days: u8, start: u16, end: u16) -> Option<Self> {
        let days = days & 0x7f;
        (days != 0 && start < 1440 && end < 1440 && start != end).then_some(Self {
            days,
            start,
            end,
        })
    }

    /// `{"days": [1..7 (Monday 1)], "start": "22:00", "end": "07:00"}`; a bad rule gives `None`.
    pub fn from_value(v: &Value) -> Option<Self> {
        let days = v
            .get("days")?
            .as_array()?
            .iter()
            .filter_map(Value::as_u64)
            .filter(|d| (1..=7).contains(d))
            .fold(0u8, |mask, d| mask | (1 << (d - 1)));
        Self::new(
            days,
            parse_time(v.get("start")?.as_str()?)?,
            parse_time(v.get("end")?.as_str()?)?,
        )
    }

    pub fn to_value(self) -> Value {
        let days: Vec<u8> = (0..7u8)
            .filter(|d| self.days & (1 << d) != 0)
            .map(|d| d + 1)
            .collect();
        json!({"days": days, "start": time_text(self.start), "end": time_text(self.end)})
    }

    /// Whether the moment (weekday Monday 0, minute of the day) is inside the rule.
    pub fn covers(self, weekday: u8, minute: u16) -> bool {
        let on = |d: u8| self.days & (1 << (d % 7)) != 0;
        if self.start < self.end {
            on(weekday) && (self.start..self.end).contains(&minute)
        } else {
            // Over midnight: the evening of a listed day, and the morning after it.
            (on(weekday) && minute >= self.start) || (on(weekday + 6) && minute < self.end)
        }
    }
}

// ---- settings ----

/// What one area decides (also used for "All", which every area without its own settings follows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AreaPrefs {
    pub enabled: bool,
    /// The notification says that a message came, not what it says.
    pub hide_content: bool,
    pub schedule: Vec<Rule>,
}

impl Default for AreaPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            hide_content: false,
            schedule: Vec::new(),
        }
    }
}

impl AreaPrefs {
    fn from_value(v: &Value) -> Self {
        let mut schedule: Vec<Rule> = v
            .get("schedule")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Rule::from_value)
            .collect();
        schedule.truncate(MAX_RULES);
        Self {
            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            hide_content: v
                .get("hideContent")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            schedule,
        }
    }

    fn to_value(&self) -> Value {
        json!({"enabled": self.enabled, "hideContent": self.hide_content,
               "schedule": self.schedule.iter().map(|r| r.to_value()).collect::<Vec<_>>()})
    }

    /// Whether the schedule asks for quiet at this moment.
    pub fn quiet_at(&self, weekday: u8, minute: u16) -> bool {
        self.schedule.iter().any(|r| r.covers(weekday, minute))
    }
}

/// The saved notification settings: "All" (the defaults), areas with their own, the tray choice.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotifyPrefs {
    pub all: AreaPrefs,
    /// By area id; an area that is not in here follows `all`.
    pub areas: BTreeMap<String, AreaPrefs>,
    /// Closing the window leaves the program in the tray (default off).
    pub close_to_tray: bool,
}

impl NotifyPrefs {
    /// Reads the `notifications` value of the settings file; whatever is missing or wrong is
    /// the default, a newer version is not understood and gives the defaults.
    pub fn from_value(v: &Value) -> Self {
        if v.get("version").and_then(Value::as_u64) != Some(VERSION) {
            return Self::default();
        }
        let mut p = Self {
            all: v
                .get("all")
                .map_or_else(AreaPrefs::default, AreaPrefs::from_value),
            close_to_tray: v
                .get("closeToTray")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ..Self::default()
        };
        for a in v
            .get("areas")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(MAX_AREAS)
        {
            if let Some(id) = a
                .get("id")
                .and_then(Value::as_str)
                .filter(|i| !i.is_empty())
            {
                p.areas.insert(id.to_string(), AreaPrefs::from_value(a));
            }
        }
        p
    }

    /// Keys at every depth are fixed names (area ids are values), so an export can be checked
    /// against an allow list.
    pub fn to_value(&self) -> Value {
        let areas: Vec<Value> = self
            .areas
            .iter()
            .map(|(id, a)| {
                let mut v = a.to_value();
                v["id"] = json!(id);
                v
            })
            .collect();
        json!({"version": VERSION, "closeToTray": self.close_to_tray,
               "all": self.all.to_value(), "areas": areas})
    }

    /// The settings of an area (`""`, an unknown or no area is "All").
    pub fn for_area(&self, area: &str) -> &AreaPrefs {
        self.areas.get(area).unwrap_or(&self.all)
    }

    fn entry(&mut self, area: &str) -> Option<&mut AreaPrefs> {
        if area.is_empty() {
            return Some(&mut self.all);
        }
        if !self.areas.contains_key(area) && self.areas.len() >= MAX_AREAS {
            return None;
        }
        let base = self.all.clone();
        Some(self.areas.entry(area.to_string()).or_insert(base))
    }

    /// An area that has its own settings starts as a copy of "All".
    pub fn set_enabled(&mut self, area: &str, on: bool) {
        if let Some(p) = self.entry(area) {
            p.enabled = on;
        }
    }

    pub fn set_hide_content(&mut self, area: &str, on: bool) {
        if let Some(p) = self.entry(area) {
            p.hide_content = on;
        }
    }

    /// Replaces the rules of an area by those of a JSON array; broken rules are dropped.
    pub fn set_schedule(&mut self, area: &str, rules_json: &str) {
        let Ok(Value::Array(rules)) = serde_json::from_str::<Value>(rules_json) else {
            return;
        };
        if let Some(p) = self.entry(area) {
            p.schedule = rules.iter().filter_map(Rule::from_value).collect();
            p.schedule.truncate(MAX_RULES);
        }
    }

    /// Forgets the settings of an area that is gone.
    pub fn forget_area(&mut self, area: &str) {
        self.areas.remove(area);
    }
}

// ---- what comes in, what goes out ----

/// A new message, with what the decision needs to know about its surroundings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Incoming {
    pub account: String,
    pub conversation: String,
    /// The id of the message; `""` when unknown (then nothing is remembered).
    pub id: String,
    /// An edit or a deletion of a message that was there before: no news.
    pub revised: bool,
    /// The name of the conversation (or of the person in a direct chat).
    pub title: String,
    pub sender: String,
    /// The writer's id in the account; `""` when the service gives none.
    pub sender_id: String,
    pub text: String,
    /// A group or channel: the body says who wrote.
    pub group: bool,
    pub from_me: bool,
    pub muted: bool,
    /// The conversation is open in the pane the person works in.
    pub viewed: bool,
    /// The account is blocked by the security policy.
    pub blocked: bool,
    /// The account's own presence is do-not-disturb.
    pub presence_dnd: bool,
    /// The area of the account; `None` for an account without one.
    pub area: Option<String>,
    /// The message is an alarm (see `core::alarm`): it breaks through the mute of the
    /// conversation, do not disturb, the pause, the quiet hours and a focus profile.
    pub alarm: bool,
}

/// Why no notification is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    Own,
    Muted,
    Blocked,
    /// The conversation is open and the window is in use.
    Viewing,
    Disabled,
    Presence,
    Paused,
    Schedule,
    /// A focus profile holds it back.
    Focus,
}

/// The text of a notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    Text(String),
    /// "New message": the content stays private.
    Hidden,
}

/// A notification as decided; the interface translates [`Body::Hidden`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Same for the same conversation: a new one replaces the old.
    pub id: String,
    pub title: String,
    pub body: Body,
    pub account: String,
    pub conversation: String,
    /// An alarm: shown even when the notifications are limited.
    pub alarm: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    Notice(Notice),
    /// The notifications held back by the limit, as one: "N new messages".
    Summary(u32),
}

/// A notification with its final texts, as the sink gets it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Notification {
    pub id: String,
    pub title: String,
    pub body: String,
    /// Where a click leads; both empty for the summary (it only shows the window).
    pub account: String,
    pub conversation: String,
    /// An alarm: the desktop is asked to show it as urgent.
    pub urgent: bool,
    /// An alarm that may make a sound (the person chose it).
    pub sound: bool,
}

/// The id of the notification of a conversation.
pub fn notice_id(account: &str, conversation: &str) -> String {
    super::state::conv_key(account, conversation)
}

/// The id of the summary.
pub const SUMMARY_ID: &str = "summary";

/// A click on a notification: `account` and `conversation`.
pub type Activate = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Where notifications go. Must not block: the real one hands over to a task.
pub trait NotificationSink: Send + Sync {
    fn send(&self, notification: &Notification);
    /// The conversation was read here: take its notification away.
    fn withdraw(&self, _id: &str) {}
    /// The total of unread messages, for the badge of the launcher.
    fn unread(&self, _count: u32) {}
    /// What is called when the person clicks a notification (the default action).
    fn on_activate(&self, _activate: Activate) {}
    /// The notifications that were not sent but recorded, for a sink that records (the demo).
    fn recorded(&self) -> Option<Vec<Notification>> {
        None
    }
}

/// Shows nothing and records nothing: a desktop without a notification service.
pub struct NullSink;

impl NotificationSink for NullSink {
    fn send(&self, _: &Notification) {}
}

/// Records what it gets and shows nothing: tests and `--demo`.
#[derive(Default)]
pub struct RecordingSink {
    log: Mutex<Vec<Notification>>,
    withdrawn: Mutex<Vec<String>>,
    badge: Mutex<Option<u32>>,
    activate: Mutex<Option<Activate>>,
    /// Every `send`, also the ones that replaced an older notice.
    calls: std::sync::atomic::AtomicUsize,
}

impl RecordingSink {
    #[cfg(test)]
    pub fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn sent(&self) -> Vec<Notification> {
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[cfg(test)]
    pub fn withdrawn(&self) -> Vec<String> {
        self.withdrawn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[cfg(test)]
    pub fn badge(&self) -> Option<u32> {
        *self.badge.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The person clicks the notification of this conversation (tests).
    #[cfg(test)]
    pub fn click(&self, account: &str, conversation: &str) {
        let f = self
            .activate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(f) = f {
            f(account, conversation);
        }
    }
}

impl NotificationSink for RecordingSink {
    fn send(&self, n: &Notification) {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        // Same id: the new one replaces the old, as on the desktop.
        log.retain(|o| o.id != n.id);
        log.push(n.clone());
        // The demo shows the list; it stays short.
        if log.len() > 20 {
            log.remove(0);
        }
    }

    fn withdraw(&self, id: &str) {
        self.withdrawn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(id.to_string());
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|o| o.id != id);
    }

    fn unread(&self, count: u32) {
        *self.badge.lock().unwrap_or_else(PoisonError::into_inner) = Some(count);
    }

    fn on_activate(&self, activate: Activate) {
        *self.activate.lock().unwrap_or_else(PoisonError::into_inner) = Some(activate);
    }

    fn recorded(&self) -> Option<Vec<Notification>> {
        Some(self.sent())
    }
}

/// Shortens a message to what a notification shows: control characters become spaces.
pub fn shorten(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > MAX_BODY_CHARS {
        let cut: String = flat.chars().take(MAX_BODY_CHARS - 1).collect();
        format!("{cut}…")
    } else {
        flat
    }
}

// ---- the notifier ----

/// For how long the person pauses the notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseFor {
    Minutes(u32),
    /// Until 08:00 the next morning, local time.
    Tomorrow,
    Off,
}

impl PauseFor {
    /// `30m`, `1h`, `tomorrow`, `off`; anything else is `None`.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "30m" => Some(Self::Minutes(30)),
            "1h" => Some(Self::Minutes(60)),
            "tomorrow" => Some(Self::Tomorrow),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

/// Decides, limits and groups. One per program.
pub struct Notifier {
    pub prefs: NotifyPrefs,
    /// The global "no message text" switch of the privacy settings.
    pub hide_content: bool,
    /// The window is shown and in use.
    pub window_active: bool,
    /// What the focus profile that is on holds back; `None` without one.
    pub focus: Option<super::focus::Rules>,
    paused_until: Option<i64>,
    /// When the last notification of a conversation went out.
    last: HashMap<String, i64>,
    /// The newest notice of a conversation that waits for its 3 seconds.
    pending: BTreeMap<String, Notice>,
    /// When the notifications of the last minute went out.
    sent: VecDeque<i64>,
    /// Messages the global limit held back.
    overflow: u32,
    /// Conversations that have a notification on screen.
    shown: BTreeSet<String>,
    /// The messages seen lately (account, conversation, id), oldest first. A restarted
    /// backend process may send events again; those must not notify twice.
    seen: VecDeque<String>,
    seen_set: BTreeSet<String>,
}

impl Notifier {
    pub fn new(prefs: NotifyPrefs, hide_content: bool) -> Self {
        Self {
            prefs,
            hide_content,
            window_active: false,
            focus: None,
            paused_until: None,
            last: HashMap::new(),
            pending: BTreeMap::new(),
            sent: VecDeque::new(),
            overflow: 0,
            shown: BTreeSet::new(),
            seen: VecDeque::new(),
            seen_set: BTreeSet::new(),
        }
    }

    /// The moment a manual pause ends, `None` when not paused.
    pub fn paused_until(&self, now_ms: i64) -> Option<i64> {
        self.paused_until.filter(|t| *t > now_ms)
    }

    pub fn pause(&mut self, how: PauseFor, now_ms: i64, offset_secs: i32) {
        self.paused_until = match how {
            PauseFor::Minutes(m) => Some(now_ms + i64::from(m) * 60_000),
            PauseFor::Tomorrow => Some(next_morning(now_ms, offset_secs)),
            PauseFor::Off => None,
        };
    }

    /// Whether a notification would be shown at this moment for an account of `area`
    /// (without looking at the conversation).
    fn quiet(&self, area: &str, now_ms: i64, offset_secs: i32) -> Option<Skip> {
        if self.paused_until(now_ms).is_some() {
            return Some(Skip::Paused);
        }
        let (weekday, minute) = local_parts(now_ms, offset_secs);
        self.prefs
            .for_area(area)
            .quiet_at(weekday, minute)
            .then_some(Skip::Schedule)
    }

    /// Whether this message is shown, and if not why.
    pub fn decide(&self, i: &Incoming, now_ms: i64, offset_secs: i32) -> Result<(), Skip> {
        let area = i.area.as_deref().unwrap_or("");
        if i.from_me {
            return Err(Skip::Own);
        }
        if i.muted && !i.alarm {
            return Err(Skip::Muted);
        }
        if i.blocked {
            return Err(Skip::Blocked);
        }
        if i.viewed && self.window_active {
            return Err(Skip::Viewing);
        }
        let key = super::state::conv_key(&i.account, &i.conversation);
        if self
            .focus
            .as_ref()
            .is_some_and(|f| f.blocks(&i.account, area, &key, i.alarm))
        {
            return Err(Skip::Focus);
        }
        if i.alarm {
            // Named by the person: it needs neither the mute of the conversation, nor the
            // area's switch, the presence, the pause or the quiet hours.
            return Ok(());
        }
        if !self.prefs.for_area(area).enabled {
            return Err(Skip::Disabled);
        }
        if i.presence_dnd {
            return Err(Skip::Presence);
        }
        self.quiet(area, now_ms, offset_secs).map_or(Ok(()), Err)
    }

    /// A message came in. Returns what goes out now.
    pub fn handle(&mut self, i: &Incoming, now_ms: i64, offset_secs: i32) -> Vec<Out> {
        let mut out = self.poll(now_ms);
        if i.revised || self.seen_before(i) || self.decide(i, now_ms, offset_secs).is_err() {
            return out;
        }
        let area = i.area.as_deref().unwrap_or("");
        let hidden = self.hide_content || self.prefs.for_area(area).hide_content;
        let body = if hidden {
            Body::Hidden
        } else {
            let text = shorten(&i.text);
            Body::Text(if i.group && !i.sender.is_empty() {
                format!("{}: {text}", i.sender)
            } else {
                text
            })
        };
        let notice = Notice {
            id: notice_id(&i.account, &i.conversation),
            title: shorten(&i.title),
            body,
            account: i.account.clone(),
            conversation: i.conversation.clone(),
            alarm: i.alarm,
        };
        if self
            .last
            .get(&notice.id)
            .is_some_and(|t| (0..PER_CONVERSATION_MS).contains(&(now_ms - t)))
        {
            // A flood in one conversation: the newest message waits and replaces the older.
            self.pending.insert(notice.id.clone(), notice);
            return out;
        }
        self.emit(notice, now_ms, &mut out);
        out
    }

    /// Remembers the message; true if it was seen before (a replay after a resync).
    fn seen_before(&mut self, i: &Incoming) -> bool {
        if i.id.is_empty() {
            return false;
        }
        let key = format!("{}\u{1f}{}\u{1f}{}", i.account, i.conversation, i.id);
        if !self.seen_set.insert(key.clone()) {
            return true;
        }
        self.seen.push_back(key);
        if self.seen.len() > SEEN_MAX
            && let Some(old) = self.seen.pop_front()
        {
            self.seen_set.remove(&old);
        }
        false
    }

    fn emit(&mut self, notice: Notice, now_ms: i64, out: &mut Vec<Out>) {
        // An alarm is never folded into the summary.
        if self.sent.len() >= GLOBAL_MAX && !notice.alarm {
            self.overflow += 1;
            return;
        }
        self.sent.push_back(now_ms);
        self.last.insert(notice.id.clone(), now_ms);
        self.shown.insert(notice.id.clone());
        out.push(Out::Notice(notice));
    }

    /// Time has passed: releases the notices that waited out their 3 seconds and, once the
    /// last minute has room again, the summary of what the limit held back.
    pub fn poll(&mut self, now_ms: i64) -> Vec<Out> {
        let mut out = Vec::new();
        // A time in the future (the wall clock went back) counts as over, or nothing would
        // leave the window until the clock caught up again.
        let over = |t: i64, window: i64| t > now_ms || now_ms - t >= window;
        while self
            .sent
            .front()
            .is_some_and(|t| over(*t, GLOBAL_WINDOW_MS))
        {
            self.sent.pop_front();
        }
        self.last
            .retain(|_, t| !over(*t, PER_CONVERSATION_MS.max(GLOBAL_WINDOW_MS)));
        let due: Vec<String> = self
            .pending
            .keys()
            .filter(|k| {
                self.last
                    .get(*k)
                    .is_none_or(|t| over(*t, PER_CONVERSATION_MS))
            })
            .cloned()
            .collect();
        for key in due {
            if let Some(n) = self.pending.remove(&key) {
                self.emit(n, now_ms, &mut out);
            }
        }
        if self.overflow > 0 && self.sent.len() < GLOBAL_MAX {
            self.sent.push_back(now_ms);
            out.push(Out::Summary(std::mem::take(&mut self.overflow)));
        }
        out
    }

    /// The panic lock: every notice that waits is dropped, and the ids of those on screen are
    /// handed out (the sink withdraws them).
    pub fn take_all(&mut self) -> Vec<String> {
        self.pending.clear();
        std::mem::take(&mut self.shown).into_iter().collect()
    }

    /// The conversation was opened or read: drops what waits for it. `true` when it had a
    /// notification on screen (the sink withdraws it).
    pub fn read(&mut self, account: &str, conversation: &str) -> bool {
        let id = notice_id(account, conversation);
        self.pending.remove(&id);
        self.shown.remove(&id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clock the test sets.
    struct Fake {
        now: std::sync::atomic::AtomicI64,
        offset: i32,
    }

    impl Clock for Fake {
        fn now_ms(&self) -> i64 {
            self.now.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn utc_offset_secs(&self) -> i32 {
            self.offset
        }
    }

    /// 2024-01-01 was a Monday. `at(day, h, m)`: that day of January 2024 (UTC) at h:m.
    fn at(day: i64, h: i64, m: i64) -> i64 {
        (1_704_067_200 + (day - 1) * 86_400 + h * 3_600 + m * 60) * 1000
    }

    fn msg(conv: &str) -> Incoming {
        Incoming {
            account: "corp:a".into(),
            conversation: conv.into(),
            title: "Ada".into(),
            sender: "Ada".into(),
            text: "hello there".into(),
            ..Incoming::default()
        }
    }

    fn notifier() -> Notifier {
        Notifier::new(NotifyPrefs::default(), false)
    }

    fn rule(days: &[u8], start: &str, end: &str) -> Rule {
        Rule::from_value(&json!({"days": days, "start": start, "end": end})).unwrap()
    }

    #[test]
    fn the_local_time_is_the_clock_plus_the_offset() {
        assert_eq!(local_parts(at(1, 0, 0), 0), (0, 0));
        assert_eq!(local_parts(at(1, 23, 59), 0), (0, 1439));
        // Monday 23:30 UTC is Tuesday 01:30 in Berlin in winter (+1 h would be 00:30; use +2 h).
        assert_eq!(local_parts(at(1, 23, 30), 2 * 3600), (1, 90));
        // West of UTC the day goes back: Monday 01:00 UTC is Sunday evening in New York.
        assert_eq!(local_parts(at(1, 1, 0), -5 * 3600), (6, 20 * 60));
        assert_eq!(local_parts(0, 0), (3, 0), "1970-01-01 was a Thursday");
        assert_eq!(local_parts(-1000, 0), (2, 1439), "before the epoch too");
    }

    #[test]
    fn a_rule_covers_its_weekdays_and_overnight_spans_run_into_the_next_day() {
        let day = rule(&[1, 2, 3, 4, 5], "09:00", "17:00");
        assert!(day.covers(0, 9 * 60) && day.covers(4, 16 * 60 + 59));
        assert!(!day.covers(0, 17 * 60), "the end is open");
        assert!(!day.covers(0, 8 * 60 + 59));
        assert!(!day.covers(5, 12 * 60), "Saturday is not listed");
        // Fridays 22:00 to 07:00: the night of Friday to Saturday.
        let night = rule(&[5], "22:00", "07:00");
        assert!(night.covers(4, 22 * 60) && night.covers(4, 23 * 60 + 59));
        assert!(
            night.covers(5, 6 * 60 + 59),
            "Saturday morning belongs to Friday's span"
        );
        assert!(!night.covers(5, 7 * 60));
        assert!(!night.covers(5, 22 * 60), "Saturday night is not listed");
        assert!(
            !night.covers(4, 6 * 60),
            "Friday morning belongs to Thursday's span"
        );
        // Sunday night runs into Monday.
        let sunday = rule(&[7], "23:00", "06:00");
        assert!(sunday.covers(0, 5 * 60) && sunday.covers(6, 23 * 60 + 30));
        assert!(!sunday.covers(1, 5 * 60));
    }

    #[test]
    fn bad_rules_are_dropped() {
        for bad in [
            json!({"days": [], "start": "09:00", "end": "17:00"}),
            json!({"days": [1], "start": "09:00", "end": "09:00"}),
            json!({"days": [1], "start": "24:00", "end": "09:00"}),
            json!({"days": [1], "start": "9", "end": "10:00"}),
            json!({"days": [8, 0], "start": "09:00", "end": "10:00"}),
            json!({"days": [1], "start": 900, "end": "10:00"}),
            json!({"start": "09:00", "end": "10:00"}),
        ] {
            assert!(Rule::from_value(&bad).is_none(), "{bad}");
        }
        assert!(
            Rule::from_value(&json!({"days": [1, 9], "start": "9:05", "end": "10:00"})).is_some()
        );
        let r = rule(&[7, 1], "07:30", "08:00");
        assert_eq!(
            r.to_value(),
            json!({"days": [1, 7], "start": "07:30", "end": "08:00"})
        );
    }

    #[test]
    fn the_schedule_silences_in_local_time() {
        let mut n = notifier();
        n.prefs.all.schedule = vec![rule(&[1, 2, 3, 4, 5], "22:00", "07:00")];
        let m = msg("c1");
        // Monday 21:59 UTC: not yet. In a zone 2 hours ahead it is Tuesday 00:00: quiet.
        assert_eq!(n.decide(&m, at(1, 21, 59), 0), Ok(()));
        assert_eq!(n.decide(&m, at(1, 22, 0), 0), Err(Skip::Schedule));
        assert_eq!(n.decide(&m, at(1, 21, 59), 2 * 3600), Err(Skip::Schedule));
        assert_eq!(n.decide(&m, at(2, 7, 0), 0), Ok(()));
        // Friday's night ends Saturday 07:00; Saturday evening is free.
        assert_eq!(n.decide(&m, at(6, 3, 0), 0), Err(Skip::Schedule));
        assert_eq!(n.decide(&m, at(6, 23, 0), 0), Ok(()));
    }

    #[test]
    fn an_area_follows_all_until_it_has_its_own() {
        let mut p = NotifyPrefs::default();
        p.all.schedule = vec![rule(&[1], "00:00", "12:00")];
        assert_eq!(p.for_area("w"), &p.all);
        p.set_enabled("w", false);
        assert!(!p.for_area("w").enabled);
        assert_eq!(
            p.for_area("w").schedule.len(),
            1,
            "it started as a copy of All"
        );
        assert!(p.for_area("p").enabled && p.for_area("").enabled);
        p.set_schedule(
            "w",
            r#"[{"days":[2],"start":"10:00","end":"11:00"},{"nope":1}]"#,
        );
        assert_eq!(p.for_area("w").schedule, vec![rule(&[2], "10:00", "11:00")]);
        p.set_schedule("w", "not json");
        assert_eq!(
            p.for_area("w").schedule.len(),
            1,
            "a bad list changes nothing"
        );
        p.set_hide_content("", true);
        assert!(p.all.hide_content && !p.for_area("w").hide_content);
        p.forget_area("w");
        assert!(p.for_area("w").enabled);
        // Not more areas than the cap.
        for i in 0..MAX_AREAS + 5 {
            p.set_enabled(&format!("a{i}"), false);
        }
        assert_eq!(p.areas.len(), MAX_AREAS);
    }

    #[test]
    fn the_area_of_the_account_decides() {
        let mut n = notifier();
        n.prefs.set_enabled("work", false);
        n.prefs
            .set_schedule("private", r#"[{"days":[1],"start":"00:00","end":"23:59"}]"#);
        let now = at(1, 12, 0);
        let mut m = msg("c1");
        m.area = Some("work".into());
        assert_eq!(n.decide(&m, now, 0), Err(Skip::Disabled));
        m.area = Some("private".into());
        assert_eq!(n.decide(&m, now, 0), Err(Skip::Schedule));
        m.area = None;
        assert_eq!(n.decide(&m, now, 0), Ok(()), "no area: the All defaults");
        m.area = Some("unknown".into());
        assert_eq!(n.decide(&m, now, 0), Ok(()));
    }

    #[test]
    fn nothing_is_shown_for_own_muted_blocked_viewed_or_busy() {
        let mut n = notifier();
        let now = at(1, 12, 0);
        let base = msg("c1");
        let with = |f: &dyn Fn(&mut Incoming)| {
            let mut m = base.clone();
            f(&mut m);
            m
        };
        assert_eq!(n.decide(&base, now, 0), Ok(()));
        assert_eq!(
            n.decide(&with(&|m| m.from_me = true), now, 0),
            Err(Skip::Own)
        );
        assert_eq!(
            n.decide(&with(&|m| m.muted = true), now, 0),
            Err(Skip::Muted)
        );
        assert_eq!(
            n.decide(&with(&|m| m.blocked = true), now, 0),
            Err(Skip::Blocked)
        );
        assert_eq!(
            n.decide(&with(&|m| m.presence_dnd = true), now, 0),
            Err(Skip::Presence)
        );
        // Open, but the window is not in use: still shown.
        let viewed = with(&|m| m.viewed = true);
        assert_eq!(n.decide(&viewed, now, 0), Ok(()));
        n.window_active = true;
        assert_eq!(n.decide(&viewed, now, 0), Err(Skip::Viewing));
        assert_eq!(
            n.decide(&base, now, 0),
            Ok(()),
            "another conversation is shown"
        );
        // A manual pause, until its end.
        n.pause(PauseFor::Minutes(30), now, 0);
        assert_eq!(n.decide(&base, now, 0), Err(Skip::Paused));
        assert_eq!(n.decide(&base, now + 30 * 60_000 - 1, 0), Err(Skip::Paused));
        assert_eq!(n.decide(&base, now + 30 * 60_000, 0), Ok(()));
        assert_eq!(n.paused_until(now), Some(now + 30 * 60_000));
        assert_eq!(n.paused_until(now + 30 * 60_000), None);
        n.pause(PauseFor::Off, now, 0);
        assert_eq!(n.decide(&base, now, 0), Ok(()));
    }

    #[test]
    fn until_tomorrow_is_the_next_eight_in_the_morning_of_the_local_time() {
        // Monday 10:00 UTC: Tuesday 08:00.
        assert_eq!(next_morning(at(1, 10, 0), 0), at(2, 8, 0));
        // Monday 03:00 UTC: the same morning.
        assert_eq!(next_morning(at(1, 3, 0), 0), at(1, 8, 0));
        assert_eq!(
            next_morning(at(1, 8, 0), 0),
            at(2, 8, 0),
            "exactly eight: tomorrow"
        );
        // Monday 23:00 UTC is Tuesday 01:00 at +2 h: Tuesday 08:00 local = 06:00 UTC.
        assert_eq!(next_morning(at(1, 23, 0), 2 * 3600), at(2, 6, 0));
        // And west of UTC: Monday 10:00 UTC is 05:00 at -5 h: Monday 08:00 local = 13:00 UTC.
        assert_eq!(next_morning(at(1, 10, 0), -5 * 3600), at(1, 13, 0));
        let mut n = notifier();
        n.pause(PauseFor::Tomorrow, at(1, 10, 0), 0);
        assert_eq!(n.paused_until(at(1, 10, 0)), Some(at(2, 8, 0)));
        assert_eq!(PauseFor::parse("1h"), Some(PauseFor::Minutes(60)));
        assert_eq!(PauseFor::parse("30m"), Some(PauseFor::Minutes(30)));
        assert_eq!(PauseFor::parse("a week"), None);
    }

    fn notices(out: &[Out]) -> Vec<&Notice> {
        out.iter()
            .filter_map(|o| match o {
                Out::Notice(n) => Some(n),
                Out::Summary(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_notice_has_the_conversation_as_title_and_the_text_as_body() {
        let mut n = notifier();
        let out = n.handle(&msg("c1"), at(1, 12, 0), 0);
        let n1 = notices(&out)[0].clone();
        assert_eq!(n1.title, "Ada");
        assert_eq!(n1.body, Body::Text("hello there".into()));
        assert_eq!(
            (n1.account.as_str(), n1.conversation.as_str()),
            ("corp:a", "c1")
        );
        // In a group the body says who wrote.
        let mut g = msg("c2");
        g.group = true;
        g.title = "Team".into();
        g.sender = "Bo".into();
        g.text = "line one\nline  two\u{7}".into();
        let out = n.handle(&g, at(1, 12, 0), 0);
        assert_eq!(
            notices(&out)[0].body,
            Body::Text("Bo: line one line two".into())
        );
        let long = shorten(&"x".repeat(500));
        assert_eq!(long.chars().count(), MAX_BODY_CHARS);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn content_is_hidden_by_the_global_switch_or_by_the_area() {
        let now = at(1, 12, 0);
        let mut n = Notifier::new(NotifyPrefs::default(), true);
        let out = n.handle(&msg("c1"), now, 0);
        assert_eq!(notices(&out)[0].body, Body::Hidden);
        assert_eq!(notices(&out)[0].title, "Ada", "the name stays");
        let mut n = notifier();
        n.prefs.set_hide_content("work", true);
        let mut m = msg("c1");
        m.area = Some("work".into());
        assert_eq!(notices(&n.handle(&m, now, 0))[0].body, Body::Hidden);
        m.area = Some("private".into());
        m.conversation = "c2".into();
        assert!(matches!(
            notices(&n.handle(&m, now, 0))[0].body,
            Body::Text(_)
        ));
    }

    #[test]
    fn a_replayed_message_or_an_edit_never_notifies_again() {
        let mut n = notifier();
        let now = at(1, 12, 0);
        let first = Incoming {
            id: "m1".into(),
            ..msg("c1")
        };
        assert_eq!(n.handle(&first, now, 0).len(), 1);
        // The backend process restarted and sent the same event again, later.
        assert!(n.handle(&first, now + 60_000, 0).is_empty());
        // Another conversation with the same id is another message.
        let other = Incoming {
            id: "m1".into(),
            ..msg("c2")
        };
        assert_eq!(n.handle(&other, now + 60_000, 0).len(), 1);
        // An edit is no news; neither is a deletion.
        let edit = Incoming {
            id: "m2".into(),
            revised: true,
            ..msg("c3")
        };
        assert!(n.handle(&edit, now + 120_000, 0).is_empty());
        // The memory is bounded: the oldest ids are forgotten.
        for i in 0..=SEEN_MAX {
            let m = Incoming {
                id: format!("x{i}"),
                ..msg("c9")
            };
            n.handle(&m, now + 200_000, 0);
        }
        assert_eq!(n.seen.len(), SEEN_MAX);
        assert_eq!(n.seen.len(), n.seen_set.len());
    }

    #[test]
    fn a_flood_in_one_conversation_collapses_to_one_notice_per_three_seconds() {
        let mut n = notifier();
        let t0 = at(1, 12, 0);
        let text = |t: &str| {
            let mut m = msg("c1");
            m.text = t.into();
            m
        };
        let first = n.handle(&text("one"), t0, 0);
        assert_eq!(notices(&first).len(), 1);
        for (i, t) in ["two", "three", "four"].iter().enumerate() {
            let at_ms = t0 + 500 * (i64::try_from(i).unwrap() + 1);
            assert!(n.handle(&text(t), at_ms, 0).is_empty(), "{t} waits");
        }
        assert!(n.poll(t0 + 2999).is_empty());
        // After three seconds the newest one goes out, in place of the older ones.
        let later = n.poll(t0 + 3000);
        assert_eq!(notices(&later).len(), 1);
        assert_eq!(notices(&later)[0].body, Body::Text("four".into()));
        assert_eq!(notices(&later)[0].id, first_id(&first));
        assert!(n.poll(t0 + 3001).is_empty(), "only once");
        // Another conversation is not held back.
        assert_eq!(notices(&n.handle(&msg("c2"), t0 + 3100, 0)).len(), 1);
    }

    fn first_id(out: &[Out]) -> String {
        notices(out)[0].id.clone()
    }

    #[test]
    fn at_most_ten_a_minute_then_one_summary() {
        let mut n = notifier();
        let t0 = at(1, 12, 0);
        let mut shown = 0;
        for i in 0..10 {
            let out = n.handle(&msg(&format!("c{i}")), t0 + i * 100, 0);
            shown += notices(&out).len();
        }
        assert_eq!(shown, 10);
        // Seven more in other conversations: held back, counted.
        for i in 10..17 {
            let out = n.handle(&msg(&format!("c{i}")), t0 + 5_000 + i * 10, 0);
            assert!(out.is_empty(), "over the limit");
        }
        assert!(n.poll(t0 + 59_000).is_empty(), "the minute is not over");
        // The first ones leave the window: room again, one summary.
        let out = n.poll(t0 + 60_000);
        assert_eq!(out, vec![Out::Summary(7)]);
        assert!(n.poll(t0 + 60_001).is_empty(), "one summary only");
        // And normal service goes on.
        assert_eq!(notices(&n.handle(&msg("c99"), t0 + 61_000, 0)).len(), 1);
    }

    #[test]
    fn the_wall_clock_going_back_does_not_hold_notices_back() {
        let mut n = notifier();
        let t0 = at(1, 12, 0);
        for i in 0..10 {
            assert_eq!(
                notices(&n.handle(&msg(&format!("c{i}")), t0 + i * 100, 0)).len(),
                1
            );
        }
        // The clock goes back an hour: the stamps of the last minute now lie in the future.
        let back = t0 - 3_600_000;
        assert_eq!(
            notices(&n.handle(&msg("c10"), back, 0)).len(),
            1,
            "not held back"
        );
        // A conversation notified just before the jump is not held for the hour either.
        assert_eq!(notices(&n.handle(&msg("c0"), back + 1_000, 0)).len(), 1);
    }

    #[test]
    fn what_is_skipped_never_counts_toward_the_limits() {
        let mut n = notifier();
        let t0 = at(1, 12, 0);
        let mut own = msg("c1");
        own.from_me = true;
        for i in 0..30 {
            assert!(n.handle(&own, t0 + i, 0).is_empty());
        }
        assert_eq!(notices(&n.handle(&msg("c1"), t0 + 100, 0)).len(), 1);
    }

    #[test]
    fn reading_a_conversation_drops_what_waits_and_says_whether_to_withdraw() {
        let mut n = notifier();
        let t0 = at(1, 12, 0);
        n.handle(&msg("c1"), t0, 0);
        n.handle(&msg("c1"), t0 + 100, 0);
        assert!(n.read("corp:a", "c1"), "it has a notification on screen");
        assert!(!n.read("corp:a", "c1"), "not twice");
        assert!(n.poll(t0 + 5000).is_empty(), "the waiting one is gone");
        assert!(!n.read("corp:a", "other"));
    }

    #[test]
    fn the_saved_form_round_trips_and_is_read_defensively() {
        let mut p = NotifyPrefs {
            close_to_tray: true,
            ..NotifyPrefs::default()
        };
        p.all.hide_content = true;
        p.all.schedule = vec![rule(&[1, 2], "22:00", "06:30")];
        p.set_enabled("w", false);
        p.set_schedule("w", r#"[{"days":[6,7],"start":"00:00","end":"12:00"}]"#);
        let v = p.to_value();
        assert_eq!(v["version"], 1);
        assert_eq!(NotifyPrefs::from_value(&v), p);
        // Missing, wrong or newer: defaults, never a failure.
        assert_eq!(NotifyPrefs::from_value(&json!({})), NotifyPrefs::default());
        assert_eq!(
            NotifyPrefs::from_value(&Value::Null),
            NotifyPrefs::default()
        );
        assert_eq!(
            NotifyPrefs::from_value(&json!({"version": 2, "all": {"enabled": false}})),
            NotifyPrefs::default()
        );
        let odd = NotifyPrefs::from_value(&json!({"version": 1, "closeToTray": "yes",
            "all": {"enabled": "no", "schedule": "x"},
            "areas": [{"id": ""}, {"enabled": false}, {"id": "a", "enabled": false}, 5]}));
        assert!(odd.all.enabled && !odd.close_to_tray);
        assert_eq!(odd.areas.len(), 1);
        assert!(!odd.areas["a"].enabled);
        // Not more than the caps.
        let many: Vec<Value> = (0..40)
            .map(|i| json!({"days": [1], "start": "01:00", "end": format!("02:{:02}", i % 60)}))
            .collect();
        let capped = NotifyPrefs::from_value(&json!({"version": 1, "all": {"schedule": many}}));
        assert_eq!(capped.all.schedule.len(), MAX_RULES);
    }

    #[test]
    fn the_recording_sink_replaces_by_id_and_withdraws() {
        let sink = RecordingSink::default();
        let n = |id: &str, body: &str| Notification {
            id: id.into(),
            title: "t".into(),
            body: body.into(),
            account: "a".into(),
            conversation: "c".into(),
            ..Notification::default()
        };
        sink.send(&n("x", "one"));
        sink.send(&n("y", "other"));
        sink.send(&n("x", "two"));
        assert_eq!(
            sink.sent()
                .iter()
                .map(|n| n.body.as_str())
                .collect::<Vec<_>>(),
            ["other", "two"]
        );
        sink.withdraw("y");
        assert_eq!(sink.sent().len(), 1);
        assert_eq!(sink.withdrawn(), ["y"]);
        sink.unread(4);
        assert_eq!(sink.badge(), Some(4));
        assert_eq!(sink.recorded().map(|r| r.len()), Some(1));
    }

    #[test]
    fn the_injected_clock_gives_time_and_zone() {
        let c = Fake {
            now: std::sync::atomic::AtomicI64::new(at(3, 9, 0)),
            offset: 3600,
        };
        assert_eq!(local_parts(c.now_ms(), c.utc_offset_secs()), (2, 10 * 60));
    }

    #[test]
    fn a_time_far_out_of_range_is_refused_without_overflowing() {
        for bad in ["65535:0", "24:00", "0:60", "1:65535", "-1:00", "x:y", "12"] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
        assert_eq!(parse_time(" 22:30 "), Some(22 * 60 + 30));
    }
}
