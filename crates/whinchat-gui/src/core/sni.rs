//! The tray icon over the session bus: a `StatusNotifierItem` with a `com.canonical.dbusmenu`
//! menu, served by this program (Linux). No Qt Widgets, no extra crate: the D-Bus library that
//! already carries the notifications serves both objects.
//!
//! The icon registers with the watcher by object path, so the watcher takes the unique name
//! of this connection as the item's address. That needs no bus name of its own, which a
//! sandbox would not let the program own. The watcher can come and go (the panel restarts):
//! the icon registers again when it appears, and [`TrayEvent::Available`] says whether a
//! host is there to show it. Without a session bus, without a watcher or without a host the
//! program logs that once and goes on; nothing here can stop it.

// The D-Bus interfaces take `&self` for every property and name every argument, used or not.
#![allow(clippy::unused_self, clippy::used_underscore_binding)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ashpd::zbus::{
    self, Connection, Proxy, fdo,
    object_server::SignalEmitter,
    wire::{Structure, Type, Variant},
};
use futures::StreamExt;
use serde::Serialize;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use super::tray::{self, TrayEvent, TrayEvents, TrayHost, TrayState};
use super::trayicon;

const APP_ID: &str = "eu.whinchat.Whinchat";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";

/// A picture as the protocol sends it: width, height, `ARGB32` bytes.
type Pixmap = (i32, i32, Vec<u8>);
type Props = HashMap<String, Variant<'static>>;

/// Where the program connects: the session bus, or an address (tests).
pub enum Bus {
    Session,
    #[cfg(test)]
    Address(String),
    /// An address, and a stop between watching the watcher's name and looking it up.
    #[cfg(test)]
    Gated(String, Arc<Gate>),
}

/// The stop of [`Bus::Gated`]: the task says it `reached` it and waits until it is `open`.
#[cfg(test)]
#[derive(Default)]
pub struct Gate {
    pub reached: tokio::sync::Notify,
    pub open: tokio::sync::Notify,
}

/// The tray icon of the desktop.
pub struct SniTray {
    queue: mpsc::UnboundedSender<TrayState>,
    events: Arc<Mutex<Option<TrayEvents>>>,
}

impl SniTray {
    /// Starts the task on `rt`; it connects on its own and gives up quietly.
    pub fn start(rt: &Handle, bus: Bus) -> Self {
        let (queue, rx) = mpsc::unbounded_channel();
        let events = Arc::new(Mutex::new(None));
        let shared = Arc::new(Shared {
            state: Mutex::new(TrayState::default()),
            revision: AtomicU32::new(1),
            events: events.clone(),
            up: AtomicBool::new(false),
        });
        rt.spawn(run(rx, shared, bus));
        Self { queue, events }
    }
}

impl TrayHost for SniTray {
    fn update(&self, state: &TrayState) {
        let _ = self.queue.send(state.clone());
    }

    fn on_event(&self, events: TrayEvents) {
        *self.events.lock().unwrap_or_else(PoisonError::into_inner) = Some(events);
    }
}

/// What the two objects and the task share.
struct Shared {
    state: Mutex<TrayState>,
    /// The revision of the menu layout; grows with every change of it.
    revision: AtomicU32,
    events: Arc<Mutex<Option<TrayEvents>>>,
    /// The last availability told to the program.
    up: AtomicBool,
}

impl Shared {
    fn emit(&self, event: TrayEvent) {
        let f = self
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(f) = f {
            f(event);
        }
    }

    fn state(&self) -> TrayState {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Tells the program whether a host shows the icon, when that changed.
    fn available(&self, up: bool) {
        if self.up.swap(up, Ordering::SeqCst) != up {
            self.emit(TrayEvent::Available(up));
        }
    }
}

// ---- the item ----

struct Item(Arc<Shared>);

fn pixmaps(state: &TrayState) -> Vec<Pixmap> {
    if state.unread == 0 {
        Vec::new()
    } else {
        vec![trayicon::argb(state.unread)]
    }
}

#[ashpd::zbus::interface(name = "org.kde.StatusNotifierItem", crate = "ashpd::zbus")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> String {
        "Communications".into()
    }

    #[zbus(property)]
    fn id(&self) -> String {
        APP_ID.into()
    }

    #[zbus(property)]
    fn title(&self) -> String {
        self.0.state().labels.title
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "Active".into()
    }

    #[zbus(property)]
    fn window_id(&self) -> u32 {
        0
    }

    /// The application icon; with unread messages the badge (`IconPixmap`) replaces it.
    #[zbus(property)]
    fn icon_name(&self) -> String {
        if self.0.state().unread == 0 {
            APP_ID.into()
        } else {
            String::new()
        }
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        pixmaps(&self.0.state())
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_movie_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        let s = self.0.state();
        (String::new(), Vec::new(), s.labels.title, s.labels.tooltip)
    }

    /// A click opens the window; the menu is for the secondary button.
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> zbus::wire::OwnedObjectPath {
        zbus::wire::ObjectPath::from_static_str_unchecked(MENU_PATH).into()
    }

    fn activate(&self, _x: i32, _y: i32) {
        self.0.emit(TrayEvent::Open);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        self.0.emit(TrayEvent::Open);
    }

    /// The host shows its own menu from the `Menu` object.
    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: String) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_title(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

// ---- the menu ----

struct Menu(Arc<Shared>);

fn props(item: &tray::MenuItem, has_children: bool) -> Props {
    let mut p = Props::new();
    if item.separator {
        p.insert("type".into(), Variant::from("separator".to_string()));
    } else {
        p.insert("label".into(), Variant::from(item.label.clone()));
    }
    p.insert("enabled".into(), Variant::from(true));
    p.insert("visible".into(), Variant::from(item.visible));
    if has_children {
        p.insert(
            "children-display".into(),
            Variant::from("submenu".to_string()),
        );
    }
    p
}

/// A menu entry with what is below it, as the method `GetLayout` returns it: `(ia{sv}av)`.
#[derive(Serialize, Type)]
#[zbus(crate = "ashpd::zbus::wire")]
struct Layout(i32, Props, Vec<Variant<'static>>);

/// The entry `id` and what is below it, `depth` levels deep (`-1` for all).
fn layout(items: &[tray::MenuItem], id: i32, depth: i32) -> Option<Layout> {
    let (properties, children) = if id == tray::ROOT {
        (Props::new(), true)
    } else {
        let item = items.iter().find(|i| i.id == id)?;
        let kids = items.iter().any(|i| i.parent == id);
        (props(item, kids), kids)
    };
    let mut below = Vec::new();
    if children && depth != 0 {
        for child in items.iter().filter(|i| i.parent == id) {
            let l = layout(items, child.id, depth - 1)?;
            let s = Structure::builder()
                .add_field(l.0)
                .add_field(l.1)
                .add_field(l.2)
                .build()
                .ok()?;
            below.push(Variant::Structure(s));
        }
    }
    Some(Layout(id, properties, below))
}

#[ashpd::zbus::interface(name = "com.canonical.dbusmenu", crate = "ashpd::zbus")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> String {
        "ltr".into()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "normal".into()
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> fdo::Result<(u32, Layout)> {
        let items = tray::menu(&self.0.state());
        let layout = layout(&items, parent_id, recursion_depth)
            .ok_or_else(|| fdo::Error::InvalidArgs("no such menu entry".into()))?;
        Ok((self.0.revision.load(Ordering::SeqCst), layout))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, Props)> {
        let items = tray::menu(&self.0.state());
        let all = |id: i32| -> Option<(i32, Props)> {
            if id == tray::ROOT {
                return Some((id, Props::new()));
            }
            let item = items.iter().find(|i| i.id == id)?;
            Some((id, props(item, items.iter().any(|i| i.parent == id))))
        };
        if ids.is_empty() {
            return std::iter::once(tray::ROOT)
                .chain(items.iter().map(|i| i.id))
                .filter_map(all)
                .collect();
        }
        ids.into_iter().filter_map(all).collect()
    }

    fn get_property(&self, id: i32, name: String) -> fdo::Result<Variant<'static>> {
        let items = tray::menu(&self.0.state());
        let item = items
            .iter()
            .find(|i| i.id == id)
            .ok_or_else(|| fdo::Error::InvalidArgs("no such menu entry".into()))?;
        props(item, items.iter().any(|i| i.parent == id))
            .remove(&name)
            .ok_or_else(|| fdo::Error::InvalidArgs("no such property".into()))
    }

    fn event(&self, id: i32, event_id: String, _data: Variant<'_>, _timestamp: u32) {
        if event_id == "clicked"
            && let Some(event) = tray::event_of(id)
        {
            self.0.emit(event);
        }
    }

    fn event_group(&self, events: Vec<(i32, String, Variant<'_>, u32)>) -> Vec<i32> {
        for (id, event_id, data, timestamp) in events {
            self.event(id, event_id, data, timestamp);
        }
        Vec::new()
    }

    /// Nothing is built lazily: the layout is always current.
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

// ---- the task ----

async fn connect(bus: &Bus) -> zbus::Result<Connection> {
    match bus {
        Bus::Session => Connection::session().await,
        #[cfg(test)]
        Bus::Address(a) | Bus::Gated(a, _) => {
            zbus::connection::Builder::address(a.as_str()).build().await
        }
    }
}

/// Registers the item with the watcher and asks whether a host is there to show it.
async fn register(watcher: &Proxy<'_>) -> bool {
    if watcher
        .call::<_, _, ()>("RegisterStatusNotifierItem", &(ITEM_PATH,))
        .await
        .is_err()
    {
        return false;
    }
    host_there(watcher).await
}

/// The unique name of the watcher's process, `None` without a watcher.
async fn watcher_owner(conn: &Connection) -> Option<String> {
    let bus = fdo::DBusProxy::new(conn).await.ok()?;
    let name = ashpd::zbus::names::BusName::try_from(WATCHER).ok()?;
    bus.get_name_owner(name).await.ok().map(|o| o.to_string())
}

async fn host_there(watcher: &Proxy<'_>) -> bool {
    watcher
        .get_property::<bool>("IsStatusNotifierHostRegistered")
        .await
        .unwrap_or(false)
}

/// Logs once that there is no tray; the program closes its window normally then.
fn no_tray(why: &str) {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        tracing::info!("no tray icon ({why}): closing the window quits the program");
    }
}

async fn run(mut rx: mpsc::UnboundedReceiver<TrayState>, shared: Arc<Shared>, bus: Bus) {
    let Some(conn) = serve(&shared, &bus).await else {
        // Nothing to show the icon on: take the updates and drop them.
        shared.available(false);
        while rx.recv().await.is_some() {}
        return;
    };
    // The host flag is read on demand: a watcher need not announce changes of it as
    // property changes.
    let watcher = zbus::proxy::Builder::<Proxy>::new(&conn)
        .destination(WATCHER)
        .path(WATCHER_PATH)
        .interface(WATCHER)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await;
    let Ok(watcher) = watcher else {
        no_tray("no watcher proxy");
        shared.available(false);
        while rx.recv().await.is_some() {}
        return;
    };
    let (mut owner, mut host_up, mut host_down) = (
        watcher.receive_owner_changed().await.ok(),
        watcher
            .receive_signal("StatusNotifierHostRegistered")
            .await
            .ok(),
        watcher
            .receive_signal("StatusNotifierHostUnregistered")
            .await
            .ok(),
    );
    // The watcher may already be there; a missing one is the common case on a desktop
    // without a tray.
    #[cfg(test)]
    if let Bus::Gated(_, gate) = &bus {
        gate.reached.notify_one();
        gate.open.notified().await;
    }
    let mut known_owner = watcher_owner(&conn).await;
    check(&shared, &watcher, known_owner.is_some(), true).await;
    loop {
        tokio::select! {
            update = rx.recv() => {
                let Some(update) = update else { return };
                change(&conn, &shared, update).await;
            }
            Some(o) = next(&mut owner) => {
                // The watcher appeared (register again) or went (the icon is gone). A watcher
                // that appeared while the start looked it up comes here too: it is the one
                // already registered with, so it gets no second registration.
                let o = o.map(|n| n.to_string());
                if o != known_owner {
                    known_owner = o;
                    check(&shared, &watcher, known_owner.is_some(), true).await;
                }
            }
            Some(()) = next_signal(&mut host_up) => {
                check(&shared, &watcher, known_owner.is_some(), false).await;
            }
            Some(()) = next_signal(&mut host_down) => {
                check(&shared, &watcher, known_owner.is_some(), false).await;
            }
        }
    }
}

async fn next<S, T>(stream: &mut Option<S>) -> Option<T>
where
    S: futures::Stream<Item = T> + Unpin,
{
    match stream {
        Some(s) => s.next().await,
        None => std::future::pending().await,
    }
}

async fn next_signal(stream: &mut Option<zbus::proxy::SignalStream<'_>>) -> Option<()> {
    next(stream).await.map(|_| ())
}

/// Re-reads the watcher's state: registers (`again`) and sets the availability.
async fn check(shared: &Shared, watcher: &Proxy<'_>, there: bool, again: bool) {
    if !there {
        no_tray("no StatusNotifierWatcher on the bus");
        shared.available(false);
        return;
    }
    let up = if again {
        register(watcher).await
    } else {
        host_there(watcher).await
    };
    if !up {
        no_tray("no StatusNotifierHost");
    }
    shared.available(up);
}

/// Connects and serves the two objects.
async fn serve(shared: &Arc<Shared>, bus: &Bus) -> Option<Connection> {
    let Ok(conn) = connect(bus).await else {
        no_tray("no session bus");
        return None;
    };
    let server = conn.object_server();
    let ok = server.at(ITEM_PATH, Item(shared.clone())).await.is_ok()
        && server.at(MENU_PATH, Menu(shared.clone())).await.is_ok();
    if !ok {
        no_tray("the tray objects could not be served");
        return None;
    }
    Some(conn)
}

/// Takes a new state and tells the host what changed.
async fn change(conn: &Connection, shared: &Shared, new: TrayState) {
    let old = std::mem::replace(
        &mut *shared.state.lock().unwrap_or_else(PoisonError::into_inner),
        new.clone(),
    );
    if old == new {
        return;
    }
    let server = conn.object_server();
    if let Ok(item) = server.interface::<_, Item>(ITEM_PATH).await {
        let e = item.signal_emitter();
        if old.unread != new.unread {
            let _ = Item::new_icon(e).await;
        }
        if old.labels.title != new.labels.title {
            let _ = Item::new_title(e).await;
        }
        if old.labels.tooltip != new.labels.tooltip || old.unread != new.unread {
            let _ = Item::new_tool_tip(e).await;
        }
    }
    if tray::menu(&old) != tray::menu(&new)
        && let Ok(menu) = server.interface::<_, Menu>(MENU_PATH).await
    {
        let revision = shared.revision.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = Menu::layout_updated(menu.signal_emitter(), revision, tray::ROOT).await;
    }
}

#[cfg(test)]
mod tests;
