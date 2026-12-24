//! The hub's side of the focus profiles and the alarm mode: starting and ending a profile,
//! publishing its presence on the accounts that may share it, putting the presences back,
//! the timer and the schedule, and the alarm check of every new message.
//!
//! A profile publishes only on accounts that can set a presence, are not blocked and whose own
//! privacy setting for the presence is on; the others are listed with the reason. What the
//! person had set in Whinchat before is put back when the profile ends; an account whose
//! presence the person had not set here goes back to the service's own choice.
//!
//! A shared status runs the same way as a profile without a name: one presence on chosen
//! accounts until a time, nothing muted.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use whinchat_protocol::ErrorKind;

use super::{Inner, lock};
use crate::core::alarm::{AlarmPrefs, Probe};
use crate::core::contacts::book::person_keys;
use crate::core::focus::{self, Active, Due, FocusPrefs, Prev, Profile};
use crate::core::notify::{Incoming, Notification};
use crate::core::quick::when;
use crate::core::settings::Settings;
use crate::core::state::{State, presence_from_name};
use crate::core::statussync::Origin;
use crate::core::{FocusCommand, FocusView};

pub(super) struct FocusMode {
    prefs: Mutex<FocusPrefs>,
    alarm: Mutex<AlarmPrefs>,
    /// What the person set in Whinchat last, by account: `None` is "the service decides".
    manual: Mutex<HashMap<String, Option<String>>>,
    /// How the presence of the profile went, by account, for the interface.
    results: Mutex<BTreeMap<String, String>>,
    /// Serialises the writes of presences of the profiles and of the person.
    pub(super) work: tokio::sync::Mutex<()>,
}

impl FocusMode {
    pub(super) fn new(settings: &Settings) -> Self {
        Self {
            prefs: Mutex::new(settings.focus.clone()),
            alarm: Mutex::new(settings.alarm.clone()),
            manual: Mutex::new(HashMap::new()),
            results: Mutex::new(BTreeMap::new()),
            work: tokio::sync::Mutex::new(()),
        }
    }

    /// The person set a presence by hand on `account` (`""`: on all).
    pub(super) fn note_manual(&self, keys: &[String], presence: Option<&str>) {
        let mut m = lock(&self.manual);
        for k in keys {
            m.insert(k.clone(), presence.map(str::to_string));
        }
    }
}

impl Inner {
    fn now_and_offset(&self) -> (i64, i32) {
        (self.notify.clock_now(), self.notify.clock_offset())
    }

    /// Writes the profiles and the alarm into the settings file.
    fn focus_save(self: &Arc<Self>) {
        let (prefs, alarm) = (
            lock(&self.focus.prefs).clone(),
            lock(&self.focus.alarm).clone(),
        );
        self.save_settings(|s| {
            s.focus = prefs;
            s.alarm = alarm;
        });
        self.focus_apply_rules();
        self.notify_tray();
        (self.on_change)();
    }

    /// The notifier holds back what the profile that is on says.
    fn focus_apply_rules(&self) {
        let rules = lock(&self.focus.prefs).rules();
        self.notify_set_focus(rules);
    }

    /// The settings were replaced as a whole (import, undo, wipe).
    pub(super) fn focus_reload(&self, settings: &Settings) {
        *lock(&self.focus.prefs) = settings.focus.clone();
        *lock(&self.focus.alarm) = settings.alarm.clone();
        lock(&self.focus.results).clear();
        self.focus_apply_rules();
    }

    /// Start of the program: a profile that was on goes on (its presence is published again
    /// as the accounts come up); one that was being ended is put back.
    ///
    /// The accounts are not up yet here, so the presence goes again to every account the run
    /// changed (`previous`); whether one may still show it is checked when it is written.
    pub(super) fn focus_resume(self: &Arc<Self>) {
        self.focus_apply_rules();
        let mut prefs = lock(&self.focus.prefs);
        if let Some(a) = prefs.active.as_mut()
            && !a.ending
        {
            a.pending = a.previous.iter().map(|p| p.account.clone()).collect();
        }
    }

    // ---- the person's own presence choices ----

    /// What `Command::SetPresence` set, for the restore of a profile. The run that is on lets
    /// go of these accounts: the person's choice stays, during the run and after its end.
    pub(super) fn focus_note_manual(self: &Arc<Self>, keys: &[String], name: Option<&str>) {
        self.focus.note_manual(keys, name);
        let changed = lock(&self.focus.prefs).active.as_mut().is_some_and(|a| {
            let before = a.pending.len() + a.previous.len();
            a.pending.retain(|k| !keys.contains(k));
            a.previous.retain(|p| !keys.contains(&p.account));
            before != a.pending.len() + a.previous.len()
        });
        if changed {
            self.focus_save_quiet();
        }
    }

    // ---- starting and ending ----

    fn focus_start(self: &Arc<Self>, id: &str, minutes: u32, by_schedule: bool) {
        let (now, _) = self.now_and_offset();
        let Some(p) = lock(&self.focus.prefs).profile(id).cloned() else {
            return;
        };
        let minutes = if minutes > 0 {
            minutes
        } else {
            p.auto_end_minutes
        };
        let end_ms = if minutes > 0 {
            now + i64::from(minutes) * 60_000
        } else {
            0
        };
        self.focus_begin(p, None, end_ms, by_schedule);
    }

    /// A shared status: `presence` on `accounts` until `until`. Nothing happens when no chosen
    /// account may show it (the profile that is on stays then).
    fn focus_share(self: &Arc<Self>, presence: &str, accounts: Vec<String>, until: &str) {
        let (now, offset) = self.now_and_offset();
        let end_ms = match until {
            "30m" => now + 30 * 60_000,
            "1h" => now + 60 * 60_000,
            "2h" => now + 2 * 60 * 60_000,
            "4h" => now + 4 * 60 * 60_000,
            // As for "reply later": after midnight, tomorrow is still the next day.
            "tomorrow" => when::preset(until, now, offset).unwrap_or(now),
            _ => return,
        };
        let Some(p) = Profile::shared(presence, accounts) else {
            return;
        };
        if focus::plan(&p, &self.read(State::focus_peers)).0.is_empty() {
            return;
        }
        self.focus_begin(p.clone(), Some(p), end_ms, false);
    }

    /// Starts a run of `p` (`adhoc`: a shared status, then `p` is that).
    fn focus_begin(
        self: &Arc<Self>,
        p: Profile,
        adhoc: Option<Profile>,
        end_ms: i64,
        by_schedule: bool,
    ) {
        let (now, _) = self.now_and_offset();
        let peers = self.read(State::focus_peers);
        let mut restore_now = Vec::new();
        {
            let mut prefs = lock(&self.focus.prefs);
            let (go, skipped) = focus::plan(&p, &peers);
            let old = prefs.active.take();
            // What was there before the first profile is what is put back; a profile that
            // follows another keeps that snapshot.
            let mut previous: Vec<Prev> = Vec::new();
            if let Some(o) = old {
                for prev in o.previous {
                    if go.contains(&prev.account) {
                        previous.push(prev);
                    } else {
                        restore_now.push(prev);
                    }
                }
            }
            {
                let manual = lock(&self.focus.manual);
                for key in &go {
                    if !previous.iter().any(|x| x.account == *key) {
                        previous.push(Prev {
                            account: key.clone(),
                            presence: manual.get(key).cloned().flatten(),
                        });
                    }
                }
            }
            prefs.active = Some(Active {
                profile: p.id.clone(),
                started_ms: now,
                end_ms,
                by_schedule,
                pending: go.clone(),
                previous,
                ending: false,
                adhoc,
            });
            // Only starting the suppressed profile itself lifts the suppression.
            if prefs.suppressed == p.id {
                prefs.suppressed.clear();
            }
            let mut results = lock(&self.focus.results);
            results.clear();
            for key in &go {
                results.insert(key.clone(), "waiting".into());
            }
            for (key, why) in skipped {
                results.insert(key, format!("skipped-{}", why.name()));
            }
        }
        self.focus_save();
        // Those the new profile does not publish on get their presence back at once (best
        // effort: an account that is down then keeps what the old profile set).
        if !restore_now.is_empty() {
            let inner = self.clone();
            self.spawn(async move {
                let _one = inner.focus.work.lock().await;
                for prev in restore_now {
                    let wanted = prev.presence.as_deref().and_then(presence_from_name);
                    let _ = inner
                        .write_presence(&prev.account, wanted, Origin::Sync)
                        .await;
                }
            });
        }
        self.focus_work();
    }

    fn focus_end(self: &Arc<Self>) {
        let (now, offset) = self.now_and_offset();
        {
            let mut prefs = lock(&self.focus.prefs);
            let Some(a) = prefs.active.as_mut() else {
                return;
            };
            let id = a.profile.clone();
            a.ending = true;
            a.pending.clear();
            // A profile whose plan still covers now is not started again by the timer, however it
            // ended (by hand, by its own end time, or by a plan that was edited).
            if prefs
                .profile(&id)
                .is_some_and(|p| FocusPrefs::covers(p, now, offset))
            {
                prefs.suppressed = id;
            }
            lock(&self.focus.results).clear();
        }
        self.focus_save();
        self.focus_work();
    }

    /// The timer: the schedule and the end of a profile, and the writes that wait.
    pub(super) fn focus_tick(self: &Arc<Self>) {
        let (now, offset) = self.now_and_offset();
        let due = lock(&self.focus.prefs).due(now, offset);
        match due {
            Due::Start(id) => self.focus_start(&id, 0, true),
            Due::End => self.focus_end(),
            Due::ClearSuppressed => {
                lock(&self.focus.prefs).suppressed.clear();
                self.focus_save();
            }
            Due::Nothing => {}
        }
        // A run that is being ended is cleared by the work even when nothing is left to put back.
        let busy = {
            let p = lock(&self.focus.prefs);
            p.active
                .as_ref()
                .is_some_and(|a| !a.pending.is_empty() || a.ending)
        };
        if busy {
            self.focus_work();
        }
    }

    /// Writes what is to be written: the presence of a profile that is on, or the presences of one
    /// that ended. An account that is not up yet waits for the next tick.
    fn focus_work(self: &Arc<Self>) {
        let inner = self.clone();
        self.spawn(async move {
            let _one = inner.focus.work.lock().await;
            inner.focus_publish().await;
            inner.focus_restore().await;
        });
    }

    async fn focus_publish(self: &Arc<Self>) {
        loop {
            let next = {
                let prefs = lock(&self.focus.prefs);
                let Some((a, p)) = prefs.running() else {
                    return;
                };
                let Some(presence) = p.presence.as_deref().and_then(presence_from_name) else {
                    return;
                };
                a.pending
                    .iter()
                    .find(|k| self.read(|s| s.account_connected(k)))
                    .map(|k| (k.clone(), presence, a.profile.clone(), p.clone()))
            };
            let Some((key, presence, profile, p)) = next else {
                return;
            };
            // May the account still show it (its privacy setting or the service may have changed,
            // also while the program was closed)?
            let peers: Vec<focus::Peer> = self
                .read(State::focus_peers)
                .into_iter()
                .filter(|x| x.key == key)
                .collect();
            if let Some((_, why)) = focus::plan(&p, &peers).1.first() {
                let mut prefs = lock(&self.focus.prefs);
                if let Some(a) = prefs.active.as_mut() {
                    a.pending.retain(|k| *k != key);
                }
                drop(prefs);
                lock(&self.focus.results).insert(key, format!("skipped-{}", why.name()));
                self.focus_save_quiet();
                continue;
            }
            let result = self
                .write_presence(&key, Some(presence), Origin::Sync)
                .await;
            let mut prefs = lock(&self.focus.prefs);
            // The profile ended or changed while the write was under way: nothing to note.
            let same = prefs
                .active
                .as_ref()
                .is_some_and(|a| a.profile == profile && !a.ending);
            if same && let Some(a) = prefs.active.as_mut() {
                match result {
                    Err(ErrorKind::NotSignedIn) => {
                        a.pending.retain(|k| *k != key);
                        a.pending.push(key.clone());
                        lock(&self.focus.results).insert(key, "waiting".into());
                        return;
                    }
                    Ok(()) => {
                        a.pending.retain(|k| *k != key);
                        lock(&self.focus.results).insert(key, "published".into());
                    }
                    Err(_) => {
                        a.pending.retain(|k| *k != key);
                        lock(&self.focus.results).insert(key, "failed".into());
                    }
                }
            } else {
                // The profile ended or changed meanwhile; what the end restores covers it.
                return;
            }
            drop(prefs);
            self.focus_save_quiet();
        }
    }

    async fn focus_restore(self: &Arc<Self>) {
        loop {
            let next = {
                let prefs = lock(&self.focus.prefs);
                match &prefs.active {
                    Some(a) if a.ending => a
                        .previous
                        .iter()
                        // An account that is still coming up waits; one that is up gets its status
                        // back, one that is gone or parked (signed out, not allowed) is dropped.
                        .find(|p| !self.read(|s| s.account_waiting(&p.account)))
                        .cloned(),
                    _ => return,
                }
            };
            let Some(prev) = next else {
                let mut prefs = lock(&self.focus.prefs);
                if prefs.active.as_ref().is_some_and(|a| a.previous.is_empty()) {
                    prefs.active = None;
                    drop(prefs);
                    self.focus_save();
                }
                return;
            };
            let known = self.read(|s| s.account_connected(&prev.account));
            if known {
                let wanted = prev.presence.as_deref().and_then(presence_from_name);
                // Another error: it is not tried again for ever; the service keeps what it has.
                if let Err(ErrorKind::NotSignedIn) = self
                    .write_presence(&prev.account, wanted, Origin::Sync)
                    .await
                {
                    return;
                }
            }
            let mut prefs = lock(&self.focus.prefs);
            if let Some(a) = prefs.active.as_mut() {
                a.previous.retain(|p| p.account != prev.account);
            }
            drop(prefs);
            self.focus_save_quiet();
            if lock(&self.focus.prefs)
                .active
                .as_ref()
                .is_some_and(|a| a.ending && a.previous.is_empty())
            {
                lock(&self.focus.prefs).active = None;
                self.focus_save();
                return;
            }
        }
    }

    /// The profiles for the tray menu: `(name, is on)`.
    pub(super) fn focus_for_tray(&self) -> Vec<(String, bool)> {
        let prefs = lock(&self.focus.prefs);
        let on = prefs.running().map(|(_, p)| p.id.clone());
        prefs
            .profiles
            .iter()
            .map(|p| (p.name.clone(), on.as_deref() == Some(p.id.as_str())))
            .collect()
    }

    /// A profile chosen in the tray menu, by its place in the list.
    pub(super) fn focus_quick(self: &Arc<Self>, index: usize) {
        let id = lock(&self.focus.prefs)
            .profiles
            .get(index)
            .map(|p| p.id.clone());
        if let Some(id) = id {
            self.focus_command(FocusCommand::Start { id, minutes: 0 });
        }
    }

    /// Persists the state of the profile without telling the interface twice.
    fn focus_save_quiet(self: &Arc<Self>) {
        let prefs = lock(&self.focus.prefs).clone();
        self.save_settings(|s| s.focus = prefs);
        (self.on_change)();
    }

    // ---- commands ----

    pub(super) fn focus_command(self: &Arc<Self>, c: FocusCommand) {
        match c {
            FocusCommand::Start { id, minutes } => {
                if lock(&self.focus.prefs).profile(&id).is_some() {
                    self.focus_start(&id, minutes, false);
                }
            }
            FocusCommand::End => self.focus_end(),
            FocusCommand::Share {
                presence,
                accounts,
                until,
            } => self.focus_share(&presence, accounts, &until),
            FocusCommand::Save(json) => self.focus_save_profile(&json),
            FocusCommand::Delete(id) => {
                let was_on = lock(&self.focus.prefs)
                    .active
                    .as_ref()
                    .is_some_and(|a| a.profile == id && !a.ending);
                if was_on {
                    self.focus_end();
                }
                lock(&self.focus.prefs).remove(&id);
                self.focus_save();
            }
            FocusCommand::SetAlarmEnabled(on) => self.alarm_change(|a| a.enabled = on),
            FocusCommand::SetAlarmSound(on) => self.alarm_change(|a| a.sound = on),
            FocusCommand::SetAlarmContact { id, on } => {
                let known = self.contact_ids().contains(&id);
                if known || !on {
                    self.alarm_change(|a| a.set_contact(&id, on));
                }
            }
            FocusCommand::SetAlarmSender {
                account,
                person,
                name,
                on,
            } => self.alarm_change(|a| a.set_sender(&account, &person, &name, on)),
            FocusCommand::AddKeyword { text, whole_word } => {
                self.alarm_change(|a| {
                    a.add_keyword(&text, whole_word);
                });
            }
            FocusCommand::RemoveKeyword(i) => self.alarm_change(|a| a.remove_keyword(i)),
            FocusCommand::TestAlarm => self.alarm_test(),
        }
    }

    fn focus_save_profile(self: &Arc<Self>, json: &str) {
        let Ok(mut v) = serde_json::from_str::<Value>(json) else {
            return;
        };
        {
            let prefs = lock(&self.focus.prefs);
            let given = v.get("id").and_then(Value::as_str).unwrap_or_default();
            if prefs.profile(given).is_none() {
                v["id"] =
                    json!(prefs.fresh_id(u64::try_from(self.now_and_offset().0).unwrap_or(0)));
            }
        }
        let Some(profile) = Profile::from_value(&v) else {
            return;
        };
        let (changed, running) = {
            let mut prefs = lock(&self.focus.prefs);
            let ok = prefs.upsert(profile.clone());
            let on = prefs
                .active
                .as_ref()
                .is_some_and(|a| a.profile == profile.id && !a.ending);
            (ok, on)
        };
        if changed {
            self.focus_save();
            // Changed while on: the new choices count from now on (the presence is written again).
            if running {
                self.focus_start_again(&profile.id);
            }
        }
    }

    fn focus_start_again(self: &Arc<Self>, id: &str) {
        let (end_ms, by_schedule) = {
            let prefs = lock(&self.focus.prefs);
            let Some(a) = &prefs.active else { return };
            (a.end_ms, a.by_schedule)
        };
        let minutes = if end_ms > 0 {
            u32::try_from(((end_ms - self.now_and_offset().0).max(60_000)) / 60_000).unwrap_or(1)
        } else {
            0
        };
        // A profile with an end keeps that end; one without gets the length it now has.
        self.focus_start(id, minutes, by_schedule);
    }

    // ---- the alarm ----

    fn alarm_change(self: &Arc<Self>, f: impl FnOnce(&mut AlarmPrefs)) {
        f(&mut lock(&self.focus.alarm));
        self.focus_save();
    }

    pub(super) fn alarm_sound(&self) -> bool {
        lock(&self.focus.alarm).sound
    }

    pub(super) fn alarm_title(&self, title: &str) -> String {
        self.read(|s| s.tr("notify-alarm", Some(&json!({ "title": title }).to_string())))
    }

    /// Whether a new message is an alarm (the mode is on and the message matches).
    pub(super) fn alarm_check(&self, i: &Incoming) -> bool {
        let alarm = lock(&self.focus.alarm);
        if !alarm.enabled || alarm.is_empty() {
            return false;
        }
        let keys = person_keys(
            Some(i.sender_id.as_str()),
            &i.sender,
            (!i.group).then_some(i.conversation.as_str()),
        );
        let contact = self.contact_id_of(&i.account, &keys);
        alarm
            .check(&Probe {
                account: &i.account,
                keys: &keys,
                contact: contact.as_deref(),
                text: &i.text,
            })
            .is_some()
    }

    fn alarm_test(&self) {
        let hide = self.read(|s| s.notification_hide_content);
        let body = if hide {
            self.read(|s| s.tr("notify-new-message", None))
        } else {
            self.read(|s| s.tr("notify-alarm-test", None))
        };
        self.notify_send(&Notification {
            id: "alarm-test".into(),
            title: self.alarm_title(&self.read(|s| s.tr("notify-alarm-test-title", None))),
            body,
            urgent: true,
            sound: self.alarm_sound(),
            ..Notification::default()
        });
    }

    /// A merged contact keeps being an alarm contact when one of its parts was.
    pub(super) fn alarm_contact_merged(self: &Arc<Self>, before: &[String], after: &str) {
        let mut alarm = lock(&self.focus.alarm);
        if before.iter().any(|b| alarm.contacts.contains(b)) {
            alarm.set_contact(after, true);
        }
    }

    /// Alarm contacts that are not in the book any more are dropped.
    pub(super) fn alarm_prune_contacts(self: &Arc<Self>) {
        let ids = self.contact_ids();
        let stale: Vec<String> = lock(&self.focus.alarm)
            .contacts
            .iter()
            .filter(|c| !ids.contains(c))
            .cloned()
            .collect();
        if stale.is_empty() {
            return;
        }
        {
            let mut alarm = lock(&self.focus.alarm);
            for s in &stale {
                alarm.forget_contact(s);
            }
        }
        self.focus_save();
    }

    pub(super) fn alarm_forget_account(self: &Arc<Self>, key: &str) {
        let had = lock(&self.focus.alarm)
            .senders
            .iter()
            .any(|s| s.account == key);
        if had {
            lock(&self.focus.alarm).forget_account(key);
            self.focus_save();
        }
    }

    // ---- what the interface shows ----

    pub(super) fn focus_view(&self) -> FocusView {
        let prefs = lock(&self.focus.prefs).clone();
        let results = lock(&self.focus.results).clone();
        let active = prefs.active_profile();
        let active_json = active.map_or_else(
            || "null".to_string(),
            |(a, p)| {
                json!({
                    "id": p.id, "name": p.name, "presence": p.presence,
                    "policy": p.policy.name(), "startedMs": a.started_ms, "endMs": a.end_ms,
                    "bySchedule": a.by_schedule, "ending": a.ending, "shared": a.adhoc.is_some(),
                    "results": results.iter()
                        .map(|(k, v)| json!({"account": k, "state": v}))
                        .collect::<Vec<_>>(),
                })
                .to_string()
            },
        );
        // Every account, and whether it could show a shared status.
        let peers_json = self.read(|s| {
            let peers = s.focus_peers();
            let (_, skipped) = focus::plan_any(&peers);
            let rows = peers.iter().map(|p| {
                let state = skipped
                    .iter()
                    .find(|(k, _)| *k == p.key)
                    .map_or_else(|| "ok".into(), |(_, why)| format!("skipped-{}", why.name()));
                json!({"account": p.key, "name": s.account_label(&p.key), "state": state})
            });
            Value::Array(rows.collect()).to_string()
        });
        FocusView {
            profiles_json: Value::Array(prefs.profiles.iter().map(Profile::to_value).collect())
                .to_string(),
            active_json,
            peers_json,
            alarm_json: lock(&self.focus.alarm).to_value().to_string(),
            active_id: active
                .filter(|(a, _)| !a.ending)
                .map_or_default(|(_, p)| p.id.clone()),
            active_name: active
                .filter(|(a, _)| !a.ending)
                .map_or_default(|(_, p)| p.name.clone()),
            end_ms: active.map_or(0, |(a, _)| a.end_ms),
        }
    }
}
