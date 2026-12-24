//! The hub's side of the notifications: it feeds new messages to `core::notify`, hands what
//! that decides to the sink (with translated texts), keeps the pause and the settings, and
//! tells the tray and the launcher how many messages are unread.

use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use super::{Command, Inner, NotifyCommand, NotifyView, lock};
use crate::core::notify::{
    Body, Clock, Incoming, Notification, NotificationSink, Notifier, NotifyPrefs, NullSink, Out,
    PauseFor, SUMMARY_ID, SystemClock,
};
use crate::core::settings::Settings;
use crate::core::state::State;
use crate::core::tray::{NoTray, TrayEvent, TrayHost, TrayLabels, TrayState};

pub(super) struct Notify {
    notifier: Mutex<Notifier>,
    sink: Arc<dyn NotificationSink>,
    clock: Arc<dyn Clock>,
    /// Grows whenever the window is to be shown.
    show_request: AtomicI32,
    /// Grows whenever the program is to quit (the tray menu).
    quit_request: AtomicI32,
    tray: Arc<dyn TrayHost>,
    /// A tray host shows the icon: only then closing the window may leave the program running.
    tray_up: AtomicBool,
    /// What the tray was last told.
    tray_state: Mutex<TrayState>,
    was_paused: AtomicBool,
    /// The unread total last told to the sink; `MAX` before the first.
    last_unread: AtomicU32,
}

impl Notify {
    pub(super) fn new(
        sink: Option<Arc<dyn NotificationSink>>,
        clock: Option<Arc<dyn Clock>>,
        tray: Option<Arc<dyn TrayHost>>,
        settings: &Settings,
    ) -> Self {
        Self {
            notifier: Mutex::new(Notifier::new(
                settings.notifications.clone(),
                settings.notification_hide_content,
            )),
            sink: sink.unwrap_or_else(|| Arc::new(NullSink)),
            clock: clock.unwrap_or_else(|| Arc::new(SystemClock { offset: || 0 })),
            show_request: AtomicI32::new(0),
            quit_request: AtomicI32::new(0),
            tray: tray.unwrap_or_else(|| Arc::new(NoTray)),
            tray_up: AtomicBool::new(false),
            tray_state: Mutex::new(TrayState::default()),
            was_paused: AtomicBool::new(false),
            last_unread: AtomicU32::new(u32::MAX),
        }
    }

    pub(super) fn clock_now(&self) -> i64 {
        self.clock.now_ms()
    }

    pub(super) fn clock_offset(&self) -> i32 {
        self.clock.utc_offset_secs()
    }

    pub(super) fn sink(&self) -> &Arc<dyn NotificationSink> {
        &self.sink
    }

    pub(super) fn tray(&self) -> &Arc<dyn TrayHost> {
        &self.tray
    }
}

impl Inner {
    /// The time of the notification clock (the one the tests set).
    pub(super) fn notify_now_ms(&self) -> i64 {
        self.notify.clock.now_ms()
    }

    /// The panic lock: waiting notices go, those on screen are withdrawn.
    pub(super) fn notify_withdraw_all(&self) {
        let shown = lock(&self.notify.notifier).take_all();
        for id in shown {
            self.notify.sink.withdraw(&id);
        }
    }

    /// A new message came in: shows a notification when the rules say so.
    pub(super) fn notify_incoming(self: &Arc<Self>, incoming: &Incoming) {
        // The rules of the person decide first what is held back or let through.
        let incoming = &self.rules_apply(incoming);
        // An alarm contact or keyword of the person breaks through the quiet (see `core::alarm`).
        let mut incoming = incoming.clone();
        incoming.alarm |= self.alarm_check(&incoming);
        let incoming = &incoming;
        let hide = self.read(|s| s.notification_hide_content) || self.is_locked();
        let (now, offset) = (
            self.notify.clock.now_ms(),
            self.notify.clock.utc_offset_secs(),
        );
        let outs = {
            let mut n = lock(&self.notify.notifier);
            n.hide_content = hide;
            n.handle(incoming, now, offset)
        };
        self.deliver(outs);
    }

    /// The time of the notification clock and the offset of the local zone (`hub/quick.rs`
    /// sets reminders by it, so tests that set the clock steer them too).
    /// What the focus profile that is on holds back; `None` without one.
    pub(super) fn notify_focus_rules(&self) -> Option<crate::core::focus::Rules> {
        lock(&self.notify.notifier).focus.clone()
    }

    pub(super) fn notify_clock(&self) -> (i64, i32) {
        (
            self.notify.clock.now_ms(),
            self.notify.clock.utc_offset_secs(),
        )
    }

    /// Whether a notification about this conversation may be shown now by the rules of
    /// the notifications (pause, quiet hours, area, presence); `Ok(hidden)` says that the
    /// content must stay private. For notices that are not messages (`hub/quick.rs`).
    pub(super) fn notify_decide(
        &self,
        incoming: &Incoming,
    ) -> Result<bool, crate::core::notify::Skip> {
        // Locked: the title of a conversation is content too.
        let hide = self.is_locked() || self.read(|s| s.notification_hide_content);
        let (now, offset) = self.notify_clock();
        let mut n = lock(&self.notify.notifier);
        n.hide_content = hide;
        n.decide(incoming, now, offset)?;
        let area = incoming.area.as_deref().unwrap_or("");
        Ok(n.hide_content || n.prefs.for_area(area).hide_content)
    }

    /// Whether the manual pause is on at `now_ms`.
    pub(super) fn notify_paused(&self, now_ms: i64) -> bool {
        lock(&self.notify.notifier).paused_until(now_ms).is_some()
    }

    /// Takes a notice away that is not a message (the sink forgets what it does not know).
    pub(super) fn notify_withdraw(&self, id: &str) {
        self.notify.sink.withdraw(id);
    }

    /// Hands a notice that is not a message to the sink.
    pub(super) fn notify_send(&self, n: &Notification) {
        self.notify.sink.send(n);
        (self.on_change)();
    }

    /// Whether a notice about a conversation (that is not a message) may be shown now: the
    /// pause, the quiet hours, the area and the presence decide as for a message. `Some(hidden)`
    /// says whether the content must stay private; `None` holds the notice back.
    pub(super) fn notify_allows(&self, incoming: &Incoming) -> Option<bool> {
        // Locked: the title of a conversation is content too.
        let hide = self.is_locked() || self.read(|s| s.notification_hide_content);
        let (now, offset) = (
            self.notify.clock.now_ms(),
            self.notify.clock.utc_offset_secs(),
        );
        let mut n = lock(&self.notify.notifier);
        n.hide_content = hide;
        n.decide(incoming, now, offset).ok()?;
        let area = incoming.area.as_deref().unwrap_or("");
        Some(n.hide_content || n.prefs.for_area(area).hide_content)
    }

    /// Tells that someone asked to verify keys. It is a security matter, so it
    /// does not wait for the pause or the quiet hours; with hidden content the
    /// text does not name the person.
    pub(super) fn notify_verification(&self, account: &str, person: &str) {
        let hide = self.read(|s| s.notification_hide_content) || self.is_locked();
        let body = self.read(|s| {
            if person.is_empty() {
                s.tr("notify-verify-device", None)
            } else if hide {
                s.tr("notify-verify-person-hidden", None)
            } else {
                s.tr(
                    "notify-verify-person",
                    Some(&json!({ "person": person }).to_string()),
                )
            }
        });
        self.notify.sink.send(&Notification {
            id: format!("verify:{account}"),
            title: self.read(|s| s.tr("notify-verify-title", None)),
            body,
            account: account.to_string(),
            conversation: String::new(),
            ..Notification::default()
        });
        (self.on_change)();
    }

    /// Translates what was decided and gives it to the sink.
    fn deliver(&self, outs: Vec<Out>) {
        // While the panic lock is on, neither the text nor the name of a conversation is shown.
        let locked = self.is_locked();
        for out in outs {
            let n = match out {
                Out::Notice(n) => Notification {
                    body: match n.body {
                        Body::Text(t) if !locked => t,
                        _ => self.read(|s| s.tr("notify-new-message", None)),
                    },
                    title: if locked {
                        self.read(|s| s.tr("notify-title", None))
                    } else if n.alarm {
                        self.alarm_title(&n.title)
                    } else {
                        n.title
                    },
                    id: n.id,
                    account: n.account,
                    conversation: n.conversation,
                    urgent: n.alarm,
                    sound: n.alarm && self.alarm_sound(),
                },
                Out::Summary(count) => Notification {
                    id: SUMMARY_ID.into(),
                    title: self.read(|s| s.tr("notify-title", None)),
                    body: self
                        .read(|s| s.tr("notify-summary", Some(&format!("{{\"n\": {count}}}")))),
                    account: String::new(),
                    conversation: String::new(),
                    ..Notification::default()
                },
            };
            self.notify.sink.send(&n);
        }
        (self.on_change)();
    }

    /// The conversation was opened or read: its notification goes away.
    pub(super) fn notify_read(&self, account: &str, conversation: &str) {
        if lock(&self.notify.notifier).read(account, conversation) {
            self.notify
                .sink
                .withdraw(&crate::core::notify::notice_id(account, conversation));
        }
    }

    /// The unread total changed: badge of the launcher.
    pub(super) fn notify_unread(&self, total: u32) {
        if self.notify.last_unread.swap(total, Ordering::SeqCst) != total {
            self.notify.sink.unread(total);
        }
    }

    /// The tray shows the unread number, the pause and the texts in the program's language.
    /// Tells it only when one of them changed.
    pub(super) fn notify_tray(&self) {
        let now = self.notify.clock.now_ms();
        let paused = lock(&self.notify.notifier).paused_until(now).is_some();
        let focus = self.focus_for_tray();
        let sharing = self.screen_shared();
        let state = self.read(|s| {
            let unread = s.unread_total();
            let tr = |key: &str| s.tr(key, None);
            TrayState {
                unread,
                paused,
                focus,
                labels: TrayLabels {
                    title: tr("tray-tooltip"),
                    tooltip: if sharing {
                        // Never hidden: the tray says it too while the screen is shared.
                        tr("tray-tooltip-sharing")
                    } else if unread == 0 {
                        tr("tray-tooltip")
                    } else {
                        s.tr("tray-tooltip-unread", Some(&format!("{{\"n\": {unread}}}")))
                    },
                    open: tr("tray-open"),
                    pause: tr("tray-pause"),
                    lock: tr("tray-lock"),
                    pause_30m: tr("notify-pause-30m"),
                    pause_1h: tr("notify-pause-1h"),
                    pause_tomorrow: tr("notify-pause-tomorrow"),
                    resume: tr("notify-pause-off"),
                    quit: tr("tray-quit"),
                    focus: tr("tray-focus"),
                    focus_end: tr("tray-focus-end"),
                },
            }
        });
        let mut last = lock(&self.notify.tray_state);
        if *last != state {
            self.notify.tray.update(&state);
            *last = state;
        }
    }

    /// What the person did with the tray icon, or whether a host shows it.
    pub(super) fn tray_event(self: &Arc<Self>, event: TrayEvent) {
        match event {
            TrayEvent::Open => self.show_window(),
            TrayEvent::Lock => self.panic_lock(),
            TrayEvent::Pause(how) => self.notify_command(NotifyCommand::Pause(how.to_string())),
            // Locked: nobody at the tray changes the status of the accounts.
            TrayEvent::Focus(_) if self.is_locked() => {}
            TrayEvent::Focus(None) => self.focus_command(crate::core::FocusCommand::End),
            TrayEvent::Focus(Some(i)) => self.focus_quick(i),
            TrayEvent::Quit => {
                self.notify.quit_request.fetch_add(1, Ordering::SeqCst);
                (self.on_change)();
            }
            TrayEvent::Available(up) => {
                self.notify.tray_up.store(up, Ordering::SeqCst);
                (self.on_change)();
            }
        }
    }

    /// The focus profile that is on holds back what its rules say.
    pub(super) fn notify_set_focus(&self, rules: Option<crate::core::focus::Rules>) {
        lock(&self.notify.notifier).focus = rules;
    }

    /// The settings were replaced as a whole (import, undo, wipe).
    pub(super) fn notify_reload(&self, settings: &Settings) {
        self.focus_reload(settings);
        let mut n = lock(&self.notify.notifier);
        n.prefs = settings.notifications.clone();
        n.hide_content = settings.notification_hide_content;
    }

    /// Time passed: notices that waited their turn, the end of a pause.
    pub(super) fn notify_tick(&self) {
        let now = self.notify.clock.now_ms();
        let (outs, paused) = {
            let mut n = lock(&self.notify.notifier);
            (n.poll(now), n.paused_until(now).is_some())
        };
        self.deliver(outs);
        if self.notify.was_paused.swap(paused, Ordering::SeqCst) != paused {
            self.notify_tray();
            (self.on_change)();
        }
    }

    fn show_window(&self) {
        self.notify.show_request.fetch_add(1, Ordering::SeqCst);
        (self.on_change)();
    }

    pub(super) fn notify_command(self: &Arc<Self>, command: NotifyCommand) {
        let change = |inner: &Arc<Self>, f: &dyn Fn(&mut NotifyPrefs)| {
            let prefs = {
                let mut n = lock(&inner.notify.notifier);
                f(&mut n.prefs);
                n.prefs.clone()
            };
            inner.save_settings(|s| s.notifications = prefs);
            (inner.on_change)();
        };
        match command {
            NotifyCommand::SetEnabled { area, on } => change(self, &|p| p.set_enabled(&area, on)),
            NotifyCommand::SetHideContent { area, on } => {
                change(self, &|p| p.set_hide_content(&area, on));
            }
            NotifyCommand::SetSchedule { area, rules_json } => {
                change(self, &|p| p.set_schedule(&area, &rules_json));
            }
            NotifyCommand::SetCloseToTray(on) => change(self, &|p| p.close_to_tray = on),
            NotifyCommand::ForgetArea(area) => change(self, &|p| p.forget_area(&area)),
            NotifyCommand::Pause(how) => {
                let Some(how) = PauseFor::parse(&how) else {
                    return;
                };
                let (now, offset) = (
                    self.notify.clock.now_ms(),
                    self.notify.clock.utc_offset_secs(),
                );
                let paused = {
                    let mut n = lock(&self.notify.notifier);
                    n.pause(how, now, offset);
                    n.paused_until(now).is_some()
                };
                self.notify.was_paused.store(paused, Ordering::SeqCst);
                self.notify_tray();
                (self.on_change)();
            }
            NotifyCommand::WindowActive(on) => {
                lock(&self.notify.notifier).window_active = on;
            }
            NotifyCommand::Open {
                account,
                conversation,
            } => {
                if !account.is_empty() && !conversation.is_empty() {
                    // A chat in a window of its own comes to the front there, and the main
                    // window stays as it is.
                    if self
                        .read(|s| s.window_id_of(&account, &conversation))
                        .is_some()
                    {
                        self.dispatch(Command::Window(crate::core::WindowCommand::Open {
                            account,
                            conversation,
                        }));
                        return;
                    }
                    self.dispatch(Command::Select {
                        account,
                        conversation,
                    });
                }
                self.show_window();
            }
            NotifyCommand::Show => self.show_window(),
        }
    }

    /// An area is gone: so are its notification settings.
    pub(super) fn notify_forget_area(self: &Arc<Self>, area: &str) {
        let known = lock(&self.notify.notifier).prefs.areas.contains_key(area);
        if known {
            self.notify_command(NotifyCommand::ForgetArea(area.to_string()));
        }
    }

    pub(super) fn notify_view(&self) -> NotifyView {
        let now = self.notify.clock.now_ms();
        let (prefs, paused) = {
            let n = lock(&self.notify.notifier);
            (n.prefs.clone(), n.paused_until(now))
        };
        let tray_available = self.notify.tray_up.load(Ordering::SeqCst);
        NotifyView {
            prefs_json: prefs.to_value().to_string(),
            paused_until_ms: paused.unwrap_or(0),
            close_to_tray: prefs.close_to_tray,
            unread: self.read(State::unread_total),
            tray_available,
            keep_in_tray: prefs.close_to_tray && tray_available,
            show_request: self.notify.show_request.load(Ordering::SeqCst),
            quit_request: self.notify.quit_request.load(Ordering::SeqCst),
            recorded_json: self.notify.sink.recorded().map_or_else(String::new, |r| {
                serde_json::Value::Array(
                    r.iter()
                        .map(|n| serde_json::json!({"title": n.title, "body": n.body}))
                        .collect(),
                )
                .to_string()
            }),
        }
    }
}
