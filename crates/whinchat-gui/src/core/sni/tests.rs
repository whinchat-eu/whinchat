//! The tray against a private bus: a `dbus-daemon` of its own in a scratch directory and a fake
//! watcher on it, never the person's session. Without a `dbus-daemon` program the tests stop
//! early (they say so), so a build machine without one still passes.

use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use ashpd::zbus::message::Header;
use ashpd::zbus::wire::OwnedVariant;

use super::*;
use crate::core::tray::{TrayLabels, event_of};

// ---- a private bus ----

struct PrivateBus {
    child: Child,
    address: String,
    dir: crate::core::settings::TempDir,
}

impl PrivateBus {
    /// Starts the daemon, or `None` when there is none to start.
    fn start() -> Option<Self> {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = crate::core::settings::temp_dir(&format!(
            "sni-bus-{}",
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let socket = dir.join("bus");
        let config = dir.join("bus.conf");
        // The smallest session bus: one socket, own user only, no activation of services.
        std::fs::write(
            &config,
            format!(
                "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \
                 \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n\
                 <busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>\
                 <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
                 <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
                socket.display()
            ),
        )
        .ok()?;
        let child = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| eprintln!("no dbus-daemon: the tray bus test is skipped"))
            .ok()?;
        let bus = Self {
            child,
            address: format!("unix:path={}", socket.display()),
            dir,
        };
        for _ in 0..200 {
            if socket.exists() {
                return Some(bus);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        None
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---- a fake watcher ----

#[derive(Default)]
struct Seen {
    /// `(service argument, sender)` of every registration.
    registered: Mutex<Vec<(String, String)>>,
    host: AtomicBool,
}

struct FakeWatcher(Arc<Seen>);

#[ashpd::zbus::interface(name = "org.kde.StatusNotifierWatcher", crate = "ashpd::zbus")]
impl FakeWatcher {
    async fn register_status_notifier_item(
        &self,
        service: String,
        #[zbus(header)] header: Header<'_>,
    ) {
        let sender = header
            .sender()
            .map_or_else(String::new, ToString::to_string);
        self.0.registered.lock().unwrap().push((service, sender));
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        self.0.host.load(Ordering::SeqCst)
    }

    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_unregistered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

struct Watcher {
    conn: Connection,
    seen: Arc<Seen>,
}

async fn watcher(bus: &PrivateBus, host: bool) -> Watcher {
    let seen = Arc::new(Seen::default());
    seen.host.store(host, Ordering::SeqCst);
    let conn = zbus::connection::Builder::address(bus.address.as_str())
        .build()
        .await
        .unwrap();
    conn.object_server()
        .at(WATCHER_PATH, FakeWatcher(seen.clone()))
        .await
        .unwrap();
    conn.request_name(WATCHER).await.unwrap();
    Watcher { conn, seen }
}

impl Watcher {
    async fn host(&self, up: bool) {
        self.seen.host.store(up, Ordering::SeqCst);
        let iface = self
            .conn
            .object_server()
            .interface::<_, FakeWatcher>(WATCHER_PATH)
            .await
            .unwrap();
        let e = iface.signal_emitter();
        if up {
            FakeWatcher::status_notifier_host_registered(e)
                .await
                .unwrap();
        } else {
            FakeWatcher::status_notifier_host_unregistered(e)
                .await
                .unwrap();
        }
    }
}

// ---- helpers ----

/// The events the tray reports, in order.
fn listen(tray: &SniTray) -> Arc<Mutex<Vec<TrayEvent>>> {
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    tray.on_event(Arc::new(move |e| g.lock().unwrap().push(e)));
    got
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..400 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timeout waiting for: {what}");
}

fn labels() -> TrayLabels {
    TrayLabels {
        title: "Whinchat".into(),
        tooltip: "Whinchat".into(),
        open: "Open".into(),
        pause: "Pause".into(),
        lock: "Lock".into(),
        pause_30m: "30 minutes".into(),
        pause_1h: "1 hour".into(),
        pause_tomorrow: "Until tomorrow".into(),
        resume: "Resume".into(),
        focus: "Focus".into(),
        focus_end: "End focus".into(),
        quit: "Quit".into(),
    }
}

fn state(unread: u32, paused: bool) -> TrayState {
    TrayState {
        unread,
        paused,
        focus: Vec::new(),
        labels: labels(),
    }
}

/// A client of the tray's own objects, the way a panel talks to them.
async fn client(bus: &PrivateBus, sender: &str, path: &str, interface: &str) -> Proxy<'static> {
    let conn = zbus::connection::Builder::address(bus.address.as_str())
        .build()
        .await
        .unwrap();
    zbus::proxy::Builder::<Proxy>::new(&conn)
        .destination(sender.to_string())
        .path(path.to_string())
        .interface(interface.to_string())
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .unwrap()
}

type TestLayout = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);

// ---- the tests ----

#[tokio::test]
async fn the_icon_registers_by_path_and_serves_its_pixels_and_menu() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let w = watcher(&bus, true).await;
    let tray = SniTray::start(&Handle::current(), Bus::Address(bus.address.clone()));
    let events = listen(&tray);
    tray.update(&state(0, false));
    until("available", || {
        events.lock().unwrap().contains(&TrayEvent::Available(true))
    })
    .await;
    // The item is named by its path; the watcher takes the sender as its address.
    let (service, sender) = w.seen.registered.lock().unwrap()[0].clone();
    assert_eq!(service, ITEM_PATH);
    assert!(sender.starts_with(':'), "{sender}");

    let item = client(&bus, &sender, ITEM_PATH, "org.kde.StatusNotifierItem").await;
    // No unread: the application icon by name, no pixels.
    let name: String = item.get_property("IconName").await.unwrap();
    assert_eq!(name, APP_ID);
    let pix: Vec<Pixmap> = item.get_property("IconPixmap").await.unwrap();
    assert!(pix.is_empty());
    // Unread: the badge as pixels, the icon name empty, the tooltip says how many.
    let mut s = state(7, false);
    s.labels.tooltip = "Whinchat, 7 unread".into();
    tray.update(&s);
    let mut pixels = Vec::new();
    for _ in 0..200 {
        pixels = item
            .get_property::<Vec<Pixmap>>("IconPixmap")
            .await
            .unwrap();
        if !pixels.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(pixels.len(), 1);
    let (w_px, h_px, bytes) = &pixels[0];
    assert_eq!((*w_px, *h_px, bytes.len()), (64, 64, 64 * 64 * 4));
    assert_eq!(item.get_property::<String>("IconName").await.unwrap(), "");
    let tip: (String, Vec<Pixmap>, String, String) = item.get_property("ToolTip").await.unwrap();
    assert_eq!(
        (tip.2.as_str(), tip.3.as_str()),
        ("Whinchat", "Whinchat, 7 unread")
    );

    // A click on the icon opens the window.
    item.call::<_, _, ()>("Activate", &(0i32, 0i32))
        .await
        .unwrap();
    until("open", || events.lock().unwrap().contains(&TrayEvent::Open)).await;

    // The menu: Open, Pause (with four below), Lock, a line, Quit.
    let menu = client(&bus, &sender, MENU_PATH, "com.canonical.dbusmenu").await;
    let (revision, layout): (u32, TestLayout) = menu
        .call("GetLayout", &(0i32, -1i32, Vec::<String>::new()))
        .await
        .unwrap();
    assert!(revision >= 1);
    assert_eq!((layout.0, layout.2.len()), (0, 5));
    // Choosing an entry reports what it does; a hover or an unknown id does nothing.
    for id in [tray::OPEN, tray::PAUSE_30M, tray::RESUME, tray::QUIT, 99] {
        menu.call::<_, _, ()>("Event", &(id, "clicked", Variant::from(0i32), 0u32))
            .await
            .unwrap();
    }
    menu.call::<_, _, ()>("Event", &(tray::QUIT, "hovered", Variant::from(0i32), 0u32))
        .await
        .unwrap();
    until("menu events", || events.lock().unwrap().len() >= 6).await;
    let got = events.lock().unwrap().clone();
    assert_eq!(
        got[2..],
        [
            event_of(tray::OPEN).unwrap(),
            TrayEvent::Pause("30m"),
            TrayEvent::Pause("off"),
            TrayEvent::Quit
        ]
    );
    // Only "Resume" is hidden while nothing is paused.
    let props: Vec<(i32, HashMap<String, OwnedVariant>)> = menu
        .call(
            "GetGroupProperties",
            &(vec![tray::RESUME], Vec::<String>::new()),
        )
        .await
        .unwrap();
    assert_eq!(props.len(), 1);
    assert!(!bool::try_from(&props[0].1["visible"]).unwrap());
}

#[tokio::test]
async fn a_watcher_without_a_host_means_no_icon_until_a_host_comes() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let w = watcher(&bus, false).await;
    let tray = SniTray::start(&Handle::current(), Bus::Address(bus.address.clone()));
    let events = listen(&tray);
    until("registered", || {
        !w.seen.registered.lock().unwrap().is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !events.lock().unwrap().contains(&TrayEvent::Available(true)),
        "an icon nobody shows is no tray"
    );
    w.host(true).await;
    until("host", || {
        events.lock().unwrap().contains(&TrayEvent::Available(true))
    })
    .await;
    w.host(false).await;
    until("host gone", || {
        events.lock().unwrap().last() == Some(&TrayEvent::Available(false))
    })
    .await;
}

#[tokio::test]
async fn a_watcher_that_comes_late_or_goes_is_followed() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    // No watcher at first: the program goes on, nothing is reported as available.
    let tray = SniTray::start(&Handle::current(), Bus::Address(bus.address.clone()));
    let events = listen(&tray);
    tray.update(&state(1, false));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(events.lock().unwrap().is_empty());
    // The panel starts: the icon registers by itself.
    let w = watcher(&bus, true).await;
    until("late watcher", || {
        events.lock().unwrap().contains(&TrayEvent::Available(true))
    })
    .await;
    assert_eq!(w.seen.registered.lock().unwrap().len(), 1);
    // The panel dies: the icon is gone.
    drop(w);
    until("watcher gone", || {
        events.lock().unwrap().last() == Some(&TrayEvent::Available(false))
    })
    .await;
    // It comes back: registered again.
    let w = watcher(&bus, true).await;
    until("again", || {
        events.lock().unwrap().last() == Some(&TrayEvent::Available(true))
    })
    .await;
    assert_eq!(w.seen.registered.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_watcher_that_appears_while_the_tray_starts_gets_one_registration() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    // The watcher appears after the tray watches its name and before it looks the name up: it
    // is seen twice (the lookup and the change), and must be registered with once.
    let gate = Arc::new(Gate::default());
    let tray = SniTray::start(
        &Handle::current(),
        Bus::Gated(bus.address.clone(), gate.clone()),
    );
    let events = listen(&tray);
    tokio::time::timeout(Duration::from_secs(10), gate.reached.notified())
        .await
        .expect("the tray starts");
    let w = watcher(&bus, true).await;
    gate.open.notify_one();
    until("registered", || {
        events.lock().unwrap().contains(&TrayEvent::Available(true))
    })
    .await;
    // A second registration would follow at once.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(w.seen.registered.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn no_bus_is_quiet() {
    let tray = SniTray::start(
        &Handle::current(),
        Bus::Address("unix:path=/nonexistent/whinchat-test-bus".into()),
    );
    let events = listen(&tray);
    for n in 0..5 {
        tray.update(&state(n, n % 2 == 0));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !events.lock().unwrap().contains(&TrayEvent::Available(true)),
        "{:?}",
        events.lock().unwrap()
    );
}
