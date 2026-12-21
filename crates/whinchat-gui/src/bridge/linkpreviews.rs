//! The QObject `LinkPreviews`, a QML singleton beside `App`: the master switch of the link
//! previews and the previews that were asked for by a click. Like `App` it owns no state; it
//! mirrors `Core::link_previews` (see `core::linkpreview`). Nothing here fetches by itself:
//! `request` is called by the click on "Preview" and nothing else.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        /// Previews are available (a click is still needed for each). Settings > Privacy.
        #[qproperty(bool, enabled)]
        /// Grows when a preview or the switch changed; the second argument of `stateJson`.
        #[qproperty(i32, revision)]
        type LinkPreviews = super::LinkPreviewsRust;

        #[qinvokable]
        fn init(self: Pin<&mut LinkPreviews>);
        /// The click on "Preview" of one link: the only thing that fetches.
        #[qinvokable]
        fn request(self: &LinkPreviews, url: &QString);
        /// Closes the preview of a link.
        #[qinvokable]
        fn dismiss(self: &LinkPreviews, url: &QString);
        #[qinvokable]
        #[cxx_name = "setEnabled"]
        fn set_enabled_to(self: &LinkPreviews, on: bool);
        /// `{"state","host",...}` of one link, see `core::linkpreview::LinkPreviews::state_json`.
        #[qinvokable]
        #[cxx_name = "stateJson"]
        fn state_json(self: &LinkPreviews, url: &QString, revision: i32) -> QString;
        /// The host a click on "Preview" contacts first; `""` when the link cannot be previewed.
        #[qinvokable]
        #[cxx_name = "hostOf"]
        fn host_of(self: &LinkPreviews, url: &QString) -> QString;
    }

    impl cxx_qt::Threading for LinkPreviews {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

#[derive(Default)]
pub struct LinkPreviewsRust {
    enabled: bool,
    revision: i32,
}

impl qobject::LinkPreviews {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh);
        self.refresh();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let Some(service) = super::core().and_then(|c| c.link_previews()) else {
            return;
        };
        self.as_mut().set_enabled(service.enabled());
        let revision = i32::try_from(service.revision() % 1_000_000_000).unwrap_or(0);
        self.as_mut().set_revision(revision);
    }

    pub fn request(&self, url: &QString) {
        if let Some(service) = super::core().and_then(|c| c.link_previews()) {
            service.request(&url.to_string());
        }
    }

    pub fn dismiss(&self, url: &QString) {
        if let Some(service) = super::core().and_then(|c| c.link_previews()) {
            service.dismiss(&url.to_string());
        }
    }

    pub fn set_enabled_to(&self, on: bool) {
        if let Some(service) = super::core().and_then(|c| c.link_previews()) {
            service.set_enabled(on);
        }
    }

    pub fn state_json(&self, url: &QString, _revision: i32) -> QString {
        super::core().and_then(|c| c.link_previews()).map_or_else(
            || QString::from(r#"{"state":"off","host":""}"#),
            |s| QString::from(&s.state_json(&url.to_string())),
        )
    }

    pub fn host_of(&self, url: &QString) -> QString {
        super::core()
            .and_then(|c| c.link_previews())
            .map_or_else(QString::default, |s| {
                QString::from(&s.host_of(&url.to_string()))
            })
    }
}
