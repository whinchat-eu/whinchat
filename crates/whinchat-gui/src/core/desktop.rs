//! The desktop's side of the notifications, over the session bus (Linux).
//!
//! Notifications go through the XDG notification portal
//! (`org.freedesktop.portal.Notification`, no permission needed in a sandbox); where there is
//! no portal they go through the older `org.freedesktop.Notifications`. The same connection
//! tells the launcher how many messages are unread (`com.canonical.Unity.LauncherEntry`).
//! Everything runs as one task that takes its work from a queue, so [`NotificationSink`]
//! calls never block. No session bus (a server, a test) means no notifications, quietly.
//! Message text reaches the bus only inside a notification; it is never logged.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use ashpd::desktop::Icon;
use ashpd::desktop::notification::{
    Category, Notification as PortalNotification, NotificationProxy, Priority,
};
use ashpd::zbus::{Connection, Proxy, wire::Variant};
use futures::StreamExt;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use super::notify::{Activate, Notification, NotificationSink};

/// The application id: icon name, desktop entry and launcher entry.
const APP_ID: &str = "eu.whinchat.Whinchat";
const LEGACY: &str = "org.freedesktop.Notifications";
const LEGACY_PATH: &str = "/org/freedesktop/Notifications";
/// The name of the default action of a notification (not `app.`: that one would start a second
/// instance through `org.freedesktop.Application` instead of reaching this one).
const ACTION: &str = "open";

enum Work {
    Send(Notification),
    Withdraw(String),
    Unread(u32),
}

/// The notification sink for the session bus.
pub struct DbusSink {
    queue: mpsc::UnboundedSender<Work>,
    activate: Arc<Mutex<Option<Activate>>>,
}

impl DbusSink {
    /// Starts the task on `rt`; it connects on its own and gives up quietly.
    pub fn start(rt: &Handle) -> Self {
        let (queue, rx) = mpsc::unbounded_channel();
        let activate = Arc::new(Mutex::new(None));
        rt.spawn(run(rx, activate.clone()));
        Self { queue, activate }
    }
}

impl NotificationSink for DbusSink {
    fn send(&self, notification: &Notification) {
        let _ = self.queue.send(Work::Send(notification.clone()));
    }

    fn withdraw(&self, id: &str) {
        let _ = self.queue.send(Work::Withdraw(id.to_string()));
    }

    fn unread(&self, count: u32) {
        let _ = self.queue.send(Work::Unread(count));
    }

    fn on_activate(&self, activate: Activate) {
        *self.activate.lock().unwrap_or_else(PoisonError::into_inner) = Some(activate);
    }
}

/// The target of a click: the conversation key (`account|conversation`; an account id never
/// holds `|`). Empty for the summary.
fn target_of(n: &Notification) -> String {
    if n.account.is_empty() {
        String::new()
    } else {
        super::state::conv_key(&n.account, &n.conversation)
    }
}

/// The account and the conversation of a target; both empty for none.
fn split_target(target: &str) -> (&str, &str) {
    target.split_once('|').unwrap_or(("", ""))
}

/// Markup of the legacy interface: the three characters that matter.
fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn clicked(activate: &Mutex<Option<Activate>>, target: &str) {
    let (account, conversation) = split_target(target);
    let f = activate
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(f) = f {
        f(account, conversation);
    }
}

/// How notifications go out.
enum Way {
    Portal(NotificationProxy),
    Legacy(Legacy),
}

struct Legacy {
    proxy: Proxy<'static>,
    /// The markup the server shows.
    markup: bool,
    /// The server's id of the notification of each of ours (to replace it), and the target of
    /// each server id (for a click).
    ids: Arc<Mutex<Ids>>,
}

#[derive(Default)]
struct Ids {
    by_notice: HashMap<String, u32>,
    target: HashMap<u32, String>,
}

async fn legacy(conn: &Connection, activate: Arc<Mutex<Option<Activate>>>) -> Option<Legacy> {
    let proxy = Proxy::new(conn, LEGACY, LEGACY_PATH, LEGACY).await.ok()?;
    let caps: Vec<String> = proxy.call("GetCapabilities", &()).await.ok()?;
    let ids = Arc::new(Mutex::new(Ids::default()));
    if let Ok(mut clicks) = proxy.receive_signal("ActionInvoked").await {
        let ids = ids.clone();
        tokio::spawn(async move {
            while let Some(m) = clicks.next().await {
                if let Ok((id, action)) = m.body().deserialize::<(u32, String)>()
                    && action == "default"
                {
                    let target = ids
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .target
                        .get(&id)
                        .cloned();
                    if let Some(t) = target {
                        clicked(&activate, &t);
                    }
                }
            }
        });
    }
    if let Ok(mut closed) = proxy.receive_signal("NotificationClosed").await {
        let ids = ids.clone();
        tokio::spawn(async move {
            while let Some(m) = closed.next().await {
                if let Ok((id, _reason)) = m.body().deserialize::<(u32, u32)>() {
                    let mut ids = ids.lock().unwrap_or_else(PoisonError::into_inner);
                    ids.target.remove(&id);
                    ids.by_notice.retain(|_, v| *v != id);
                }
            }
        });
    }
    Some(Legacy {
        proxy,
        markup: caps.iter().any(|c| c == "body-markup"),
        ids,
    })
}

impl Legacy {
    async fn send(&self, n: &Notification) -> bool {
        let replaces = self
            .ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .by_notice
            .get(&n.id)
            .copied()
            .unwrap_or(0);
        let body = if self.markup {
            escape_markup(&n.body)
        } else {
            n.body.clone()
        };
        let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
        hints.insert("desktop-entry", Variant::new(APP_ID));
        hints.insert("category", Variant::new("im.received"));
        if n.urgent {
            // 2 is "critical" in the notification specification.
            hints.insert("urgency", Variant::new(2u8));
            if n.sound {
                hints.insert("sound-name", Variant::new("message-new-instant"));
            }
        }
        let reply: Result<u32, _> = self
            .proxy
            .call(
                "Notify",
                &(
                    "Whinchat",
                    replaces,
                    APP_ID,
                    n.title.as_str(),
                    body.as_str(),
                    vec!["default", "Open"],
                    hints,
                    -1i32,
                ),
            )
            .await;
        let Ok(id) = reply else {
            return false;
        };
        let mut ids = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
        ids.by_notice.insert(n.id.clone(), id);
        ids.target.insert(id, target_of(n));
        true
    }

    async fn withdraw(&self, notice: &str) {
        let id = self
            .ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .by_notice
            .remove(notice);
        if let Some(id) = id {
            let _: Result<(), _> = self.proxy.call("CloseNotification", &(id,)).await;
        }
    }
}

async fn run(mut rx: mpsc::UnboundedReceiver<Work>, activate: Arc<Mutex<Option<Activate>>>) {
    let Ok(conn) = Connection::session().await else {
        tracing::info!("no session bus: desktop notifications are off");
        while rx.recv().await.is_some() {}
        return;
    };
    // The portal when there is one, else the older interface.
    let mut way = match NotificationProxy::with_connection(conn.clone()).await {
        Ok(p) => {
            // The stream of clicks borrows its proxy: a second one lives in the task.
            let (conn, activate) = (conn.clone(), activate.clone());
            tokio::spawn(async move {
                let Ok(proxy) = NotificationProxy::with_connection(conn).await else {
                    return;
                };
                let Ok(mut clicks) = proxy.receive_action_invoked().await else {
                    return;
                };
                while let Some(action) = clicks.next().await {
                    if action.name() == ACTION {
                        let target = action
                            .parameter()
                            .first()
                            .and_then(|v| Variant::try_from(v).ok())
                            .and_then(|v| v.downcast::<String>().ok())
                            .unwrap_or_default();
                        clicked(&activate, &target);
                    }
                }
            });
            Some(Way::Portal(p))
        }
        Err(_) => legacy(&conn, activate.clone()).await.map(Way::Legacy),
    };
    if way.is_none() {
        tracing::info!("no notification service: desktop notifications are off");
    }
    while let Some(work) = rx.recv().await {
        match work {
            Work::Send(n) => {
                let sent = match &way {
                    Some(Way::Portal(p)) => {
                        let target = target_of(&n);
                        let notification = PortalNotification::new(&n.title)
                            .body(n.body.as_str())
                            .icon(Icon::with_names([APP_ID]))
                            .category(if n.urgent && n.sound {
                                Category::AlarmRinging
                            } else {
                                Category::ImMessage
                            })
                            .priority(if n.urgent {
                                Priority::Urgent
                            } else {
                                Priority::Normal
                            })
                            .default_action(ACTION)
                            .default_action_target(Variant::new(target));
                        p.add_notification(&n.id, notification).await.is_ok()
                    }
                    Some(Way::Legacy(l)) => l.send(&n).await,
                    None => true,
                };
                // The portal is not there after all (or refuses this program): the older
                // interface takes over from now on.
                if !sent && matches!(way, Some(Way::Portal(_))) {
                    tracing::info!("the notification portal refused: using the older interface");
                    way = legacy(&conn, activate.clone()).await.map(Way::Legacy);
                    if let Some(Way::Legacy(l)) = &way {
                        l.send(&n).await;
                    }
                }
            }
            Work::Withdraw(id) => match &way {
                Some(Way::Portal(p)) => {
                    let _ = p.remove_notification(&id).await;
                }
                Some(Way::Legacy(l)) => l.withdraw(&id).await,
                None => {}
            },
            Work::Unread(count) => badge(&conn, count).await,
        }
    }
}

/// The badge on the launcher entry (Plasma, Dash to Dock and others listen for it).
async fn badge(conn: &Connection, count: u32) {
    let mut props: HashMap<&str, Variant<'_>> = HashMap::new();
    props.insert("count", Variant::new(i64::from(count)));
    props.insert("count-visible", Variant::new(count > 0));
    let _ = conn
        .emit_signal(
            None::<&str>,
            "/com/canonical/unity/launcherentry/1",
            "com.canonical.Unity.LauncherEntry",
            "Update",
            &(format!("application://{APP_ID}.desktop"), props),
        )
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_target_is_the_conversation_key() {
        let n = Notification {
            id: "x".into(),
            title: "t".into(),
            body: "b".into(),
            account: "corp:a1".into(),
            conversation: "room|1".into(),
            ..Notification::default()
        };
        let target = target_of(&n);
        assert_eq!(split_target(&target), ("corp:a1", "room|1"));
        // The summary leads nowhere in particular.
        let summary = Notification {
            account: String::new(),
            conversation: String::new(),
            ..n
        };
        assert_eq!(target_of(&summary), "");
        assert_eq!(split_target(""), ("", ""));
        assert_eq!(split_target("garbage"), ("", ""));
    }

    #[test]
    fn markup_is_escaped_for_the_legacy_interface() {
        assert_eq!(escape_markup("a <b> & c"), "a &lt;b&gt; &amp; c");
        assert_eq!(escape_markup("plain"), "plain");
    }

    #[test]
    fn a_click_reaches_the_registered_function() {
        let seen: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let slot: Mutex<Option<Activate>> = Mutex::new(None);
        clicked(&slot, "a|b");
        assert!(seen.lock().unwrap().is_empty(), "nobody listens yet");
        let s = seen.clone();
        *slot.lock().unwrap() = Some(Arc::new(move |a, c| {
            s.lock().unwrap().push((a.to_string(), c.to_string()));
        }));
        clicked(&slot, "corp:x|c1");
        clicked(&slot, "");
        assert_eq!(
            *seen.lock().unwrap(),
            [
                ("corp:x".to_string(), "c1".to_string()),
                (String::new(), String::new())
            ]
        );
    }

    #[test]
    fn the_sink_queues_without_a_bus_and_never_blocks() {
        // No task reads the queue here: the calls still return at once.
        let (queue, mut rx) = mpsc::unbounded_channel();
        let sink = DbusSink {
            queue,
            activate: Arc::default(),
        };
        let n = Notification {
            id: "i".into(),
            title: "t".into(),
            body: "b".into(),
            account: "a".into(),
            conversation: "c".into(),
            ..Notification::default()
        };
        sink.send(&n);
        sink.withdraw("i");
        sink.unread(3);
        assert!(matches!(rx.try_recv(), Ok(Work::Send(_))));
        assert!(matches!(rx.try_recv(), Ok(Work::Withdraw(_))));
        assert!(matches!(rx.try_recv(), Ok(Work::Unread(3))));
    }
}
