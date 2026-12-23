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
pub mod calls;
pub mod comfort;
pub mod contacts;
pub mod convo;
pub mod crashreports;
pub mod devices;
pub mod focus;
pub mod linkpreviews;
pub mod media;
pub mod messaging;
pub mod mls;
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

#[cfg(test)]
mod tests {
    /// A singleton registers its refresher in `init`; one that Main.qml never starts stays
    /// empty in the real app (the QML tests use mocks and would not show it).
    #[test]
    fn main_qml_starts_every_singleton_with_an_init() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let main = std::fs::read_to_string(dir.join("qml/Main.qml")).unwrap();
        let mut found = 0;
        for entry in std::fs::read_dir(dir.join("src/bridge")).unwrap() {
            let path = entry.unwrap().path();
            if path.ends_with("mod.rs") {
                continue; // holds this test
            }
            let src = std::fs::read_to_string(path).unwrap();
            for part in src.split("fn init(self: Pin<&mut ").skip(1) {
                let Some((name, rest)) = part.split_once(">);") else {
                    continue; // the definition `fn init(self: Pin<&mut Self>) {`
                };
                assert!(!rest.is_empty() && !name.contains(' '), "{name}");
                assert!(
                    main.contains(&format!("{name}.init()")),
                    "{name}.init() is not called in Main.qml"
                );
                found += 1;
            }
        }
        assert!(found >= 15, "found only {found}");
    }

    /// Qt's `Text` reads a string that looks like markup as rich text (`AutoText`), and rich
    /// text loads `<img src>` from any server: a foreign string (a reaction, a name) in such an
    /// item contacts that server without a click. So every `Text` names its format.
    #[test]
    fn every_qml_text_item_names_its_format() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("qml");
        let mut missing = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "qml") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            for (at, _) in src.match_indices("Text {") {
                // The type `Text` only, not `FooText {` or `Some.Text {`.
                if src[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '.')
                {
                    continue;
                }
                let mut depth = 0;
                let end = src[at..]
                    .char_indices()
                    .find(|&(_, c)| {
                        depth += i32::from(c == '{') - i32::from(c == '}');
                        c == '}' && depth == 0
                    })
                    .map_or(src.len(), |(i, _)| at + i);
                if !src[at..end].contains("textFormat:") {
                    let line = src[..at].lines().count();
                    missing.push(format!("{}:{line}", path.display()));
                }
            }
        }
        assert!(missing.is_empty(), "Text without textFormat: {missing:?}");
    }

    /// Qt Quick Layouts have no `forceLayout()` (only the positioners `Column`/`Row` do): the
    /// compiled QML throws there, and the rest of the function never runs (the manual did not
    /// scroll to a hit).
    #[test]
    fn no_qml_file_calls_force_layout() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("qml");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "qml") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            for (at, _) in src.match_indices(".forceLayout()") {
                found.push(format!("{}:{}", path.display(), src[..at].lines().count()));
            }
        }
        assert!(found.is_empty(), "forceLayout() called: {found:?}");
    }
}
