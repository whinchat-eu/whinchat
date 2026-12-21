//! The tray icon as the core sees it: what it shows, what its menu holds and what the person
//! can do with it. Pure; the desktop's side is `core::sni` (Linux), a recording fake serves
//! the tests.
//!
//! The tray is not Qt's: Qt Labs Platform needs Qt Widgets for its menu, which a program
//! with a plain `QGuiApplication` does not have, and then no icon appears at all. The
//! core talks the `StatusNotifierItem` protocol itself and therefore knows for sure whether an
//! icon is on screen (`TrayEvent::Available`). The setting "close to tray" depends on that
//! knowledge: without a visible icon, closing the window must quit.

use std::sync::Arc;
#[cfg(test)]
use std::sync::{Mutex, PoisonError};

/// What the person did with the tray, or what happened to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEvent {
    /// The icon was clicked or "Open" chosen: show the window.
    Open,
    /// A pause was chosen: `30m`, `1h`, `tomorrow` or `off`.
    Pause(&'static str),
    /// A focus profile was chosen (its place in the list of the menu); `None` ends the one that is on.
    Focus(Option<usize>),
    /// "Lock now" was chosen: the panic lock.
    Lock,
    Quit,
    /// A tray host shows the icon (or does not any more).
    Available(bool),
}

pub type TrayEvents = Arc<dyn Fn(TrayEvent) + Send + Sync>;

/// The translated texts of the tray.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayLabels {
    pub title: String,
    /// The second line of the tooltip: the plain name, or the number of unread messages.
    pub tooltip: String,
    pub open: String,
    pub pause: String,
    /// The entry of the panic lock.
    pub lock: String,
    pub pause_30m: String,
    pub pause_1h: String,
    pub pause_tomorrow: String,
    pub resume: String,
    pub quit: String,
    /// The submenu of the focus profiles, and its entry that ends the profile that is on.
    pub focus: String,
    pub focus_end: String,
}

/// Everything the tray shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayState {
    pub unread: u32,
    /// A manual pause of the notifications is on.
    pub paused: bool,
    /// The focus profiles for the quick switch: `(name, is on)`; none hides the submenu.
    pub focus: Vec<(String, bool)>,
    pub labels: TrayLabels,
}

/// The tray icon of the desktop. Calls never block.
pub trait TrayHost: Send + Sync {
    /// The icon, the tooltip and the menu are to show this.
    fn update(&self, state: &TrayState);
    /// Where events go. Set once, before the first `update`.
    fn on_event(&self, events: TrayEvents);
}

/// No tray: the desktop has none, or this is a demo or a test.
pub struct NoTray;

impl TrayHost for NoTray {
    fn update(&self, _: &TrayState) {}
    fn on_event(&self, _: TrayEvents) {}
}

/// Records what it gets and shows nothing; tests send events through [`RecordingTray::emit`].
#[cfg(test)]
#[derive(Default)]
pub struct RecordingTray {
    states: Mutex<Vec<TrayState>>,
    events: Mutex<Option<TrayEvents>>,
}

#[cfg(test)]
impl RecordingTray {
    pub fn states(&self) -> Vec<TrayState> {
        self.states
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn emit(&self, event: TrayEvent) {
        let f = self
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(f) = f {
            f(event);
        }
    }
}

#[cfg(test)]
impl TrayHost for RecordingTray {
    fn update(&self, state: &TrayState) {
        self.states
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(state.clone());
    }

    fn on_event(&self, events: TrayEvents) {
        *self.events.lock().unwrap_or_else(PoisonError::into_inner) = Some(events);
    }
}

// ---- the menu ----

pub const ROOT: i32 = 0;
pub const OPEN: i32 = 1;
pub const PAUSE: i32 = 2;
pub const SEPARATOR: i32 = 3;
pub const QUIT: i32 = 4;
pub const LOCK: i32 = 5;
pub const PAUSE_30M: i32 = 21;
pub const PAUSE_1H: i32 = 22;
pub const PAUSE_TOMORROW: i32 = 23;
pub const RESUME: i32 = 24;
pub const FOCUS: i32 = 5;
pub const FOCUS_END: i32 = 25;
/// The id of the first focus profile; the others follow.
pub const FOCUS_FIRST: i32 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub id: i32,
    pub parent: i32,
    pub label: String,
    pub separator: bool,
    pub visible: bool,
}

/// The menu: Open, Pause with its submenu, Lock now, a line, Quit. "Resume" shows only while paused.
pub fn menu(state: &TrayState) -> Vec<MenuItem> {
    let l = &state.labels;
    let item = |id, parent, label: &str| MenuItem {
        id,
        parent,
        label: label.to_string(),
        separator: false,
        visible: true,
    };
    let mut items = vec![
        item(OPEN, ROOT, &l.open),
        item(PAUSE, ROOT, &l.pause),
        item(LOCK, ROOT, &l.lock),
    ];
    if !state.focus.is_empty() {
        items.push(item(FOCUS, ROOT, &l.focus));
    }
    items.extend([
        MenuItem {
            separator: true,
            ..item(SEPARATOR, ROOT, "")
        },
        item(QUIT, ROOT, &l.quit),
        item(PAUSE_30M, PAUSE, &l.pause_30m),
        item(PAUSE_1H, PAUSE, &l.pause_1h),
        item(PAUSE_TOMORROW, PAUSE, &l.pause_tomorrow),
        MenuItem {
            visible: state.paused,
            ..item(RESUME, PAUSE, &l.resume)
        },
    ]);
    if !state.focus.is_empty() {
        for (i, (name, on)) in state.focus.iter().enumerate() {
            let id = FOCUS_FIRST + i32::try_from(i).unwrap_or(0);
            let label = if *on {
                format!("\u{2713} {name}")
            } else {
                name.clone()
            };
            items.push(item(id, FOCUS, &label));
        }
        items.push(MenuItem {
            visible: state.focus.iter().any(|(_, on)| *on),
            ..item(FOCUS_END, FOCUS, &l.focus_end)
        });
    }
    items
}

/// What choosing a menu entry does.
pub fn event_of(id: i32) -> Option<TrayEvent> {
    Some(match id {
        OPEN => TrayEvent::Open,
        LOCK => TrayEvent::Lock,
        PAUSE_30M => TrayEvent::Pause("30m"),
        PAUSE_1H => TrayEvent::Pause("1h"),
        PAUSE_TOMORROW => TrayEvent::Pause("tomorrow"),
        RESUME => TrayEvent::Pause("off"),
        QUIT => TrayEvent::Quit,
        FOCUS_END => TrayEvent::Focus(None),
        FOCUS_FIRST.. => TrayEvent::Focus(Some(usize::try_from(id - FOCUS_FIRST).ok()?)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(paused: bool) -> TrayState {
        TrayState {
            unread: 3,
            paused,
            focus: Vec::new(),
            labels: TrayLabels {
                open: "Open".into(),
                pause: "Pause".into(),
                resume: "Resume".into(),
                quit: "Quit".into(),
                ..TrayLabels::default()
            },
        }
    }

    #[test]
    fn the_menu_has_open_pause_lock_a_line_and_quit() {
        let m = menu(&state(false));
        let top: Vec<_> = m.iter().filter(|i| i.parent == ROOT).collect();
        assert_eq!(
            top.iter().map(|i| i.id).collect::<Vec<_>>(),
            [OPEN, PAUSE, LOCK, SEPARATOR, QUIT]
        );
        assert!(top[3].separator);
        assert_eq!(top[0].label, "Open");
        let sub: Vec<_> = m.iter().filter(|i| i.parent == PAUSE).collect();
        assert_eq!(sub.len(), 4);
    }

    #[test]
    fn resume_shows_only_while_paused() {
        let resume = |paused| {
            menu(&state(paused))
                .into_iter()
                .find(|i| i.id == RESUME)
                .unwrap()
                .visible
        };
        assert!(!resume(false));
        assert!(resume(true));
    }

    #[test]
    fn every_entry_that_does_something_has_an_event() {
        assert_eq!(event_of(OPEN), Some(TrayEvent::Open));
        assert_eq!(event_of(QUIT), Some(TrayEvent::Quit));
        assert_eq!(event_of(LOCK), Some(TrayEvent::Lock));
        assert_eq!(event_of(PAUSE_30M), Some(TrayEvent::Pause("30m")));
        assert_eq!(event_of(PAUSE_1H), Some(TrayEvent::Pause("1h")));
        assert_eq!(event_of(PAUSE_TOMORROW), Some(TrayEvent::Pause("tomorrow")));
        assert_eq!(event_of(RESUME), Some(TrayEvent::Pause("off")));
        // The submenu parent, the line and an unknown id do nothing.
        for id in [ROOT, PAUSE, SEPARATOR, 99, -1] {
            assert_eq!(event_of(id), None);
        }
        // Every pause the menu offers is one the notifier knows.
        for id in [PAUSE_30M, PAUSE_1H, PAUSE_TOMORROW, RESUME] {
            let Some(TrayEvent::Pause(how)) = event_of(id) else {
                panic!("a pause")
            };
            assert!(crate::core::notify::PauseFor::parse(how).is_some(), "{how}");
        }
    }

    #[test]
    fn the_recording_tray_hands_events_on() {
        let t = RecordingTray::default();
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        t.on_event(Arc::new(move |e| g.lock().unwrap().push(e)));
        t.update(&state(false));
        t.emit(TrayEvent::Available(true));
        assert_eq!(*got.lock().unwrap(), [TrayEvent::Available(true)]);
        assert_eq!(t.states().len(), 1);
    }
}
