//! cxx-qt bridge: the `QObject` `App` and the list models for QML.
// The invokables must take `&self` (cxx-qt generates the QObject glue around them).
#![allow(
    clippy::doc_markdown,
    clippy::redundant_closure_for_method_calls,
    clippy::unnecessary_box_returns,
    clippy::unused_self
)]
pub mod ai;
pub mod app;
pub mod calendar;
pub mod comfort;
pub mod contacts;
pub mod convo;
pub mod crashreports;
pub mod focus;
pub mod linkpreviews;
pub mod media;
pub mod messaging;
pub mod models;
pub mod notifications;
pub mod pgp;
pub mod privlock;
pub mod quick;
pub mod sched;
pub mod windows;

use core::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use cxx_qt::{CxxQtThread, Threading};

use crate::core::Core;

static CORE: OnceLock<Arc<Core>> = OnceLock::new();

/// Everything that wants to refresh from the core when it changes.
static REFRESHERS: Mutex<Vec<Box<dyn Fn() + Send + Sync>>> = Mutex::new(Vec::new());

/// Hands the core to the bridge; call before the QML engine loads.
pub fn install_core(core: Arc<Core>) {
    let _ = CORE.set(core);
}

pub fn core() -> Option<&'static Arc<Core>> {
    CORE.get()
}

/// Called by the core, from any thread, when its state changed.
pub fn notify_change() {
    let refreshers = REFRESHERS.lock().unwrap_or_else(PoisonError::into_inner);
    for r in refreshers.iter() {
        r();
    }
}

/// Runs `refresh` on the Qt thread of the object whenever the core changed.
/// Changes that come in while a refresh is queued share it.
pub fn register_refresher<T>(thread: CxxQtThread<T>, refresh: fn(Pin<&mut T>))
where
    T: Threading + 'static,
{
    let queued = Arc::new(AtomicBool::new(false));
    let r = move || {
        if queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let queued = queued.clone();
        let _ = thread.queue(move |obj| {
            queued.store(false, Ordering::Release);
            refresh(obj);
        });
    };
    REFRESHERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Box::new(r));
}
