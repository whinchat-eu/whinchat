//! The hub's side of the link previews (see `core::linkpreview`): the connection log, the
//! switch of the data sheet, and the accessor of the bridge. Small on purpose.

use std::sync::Arc;

use super::Inner;

impl Inner {
    /// Every request of a preview is a line of the connection log (host and sizes only), and
    /// the data sheet shows the switch.
    pub(super) fn wire_link_previews(self: &Arc<Self>) {
        let Some(service) = &self.link_previews else {
            return;
        };
        let weak = Arc::downgrade(self);
        service.on_traffic(Arc::new(move |rec| {
            if let Some(inner) = weak.upgrade() {
                let entry = inner.update(|s| s.push_app_traffic(&rec));
                inner.append_traffic(entry);
            }
        }));
        self.sync_link_previews_view();
    }

    pub(super) fn sync_link_previews_view(&self) {
        if let Some(service) = &self.link_previews {
            let on = service.enabled();
            self.update(|s| s.set_link_previews_view(on));
        }
    }

    /// The switch of the data sheet (the same as Settings > Privacy).
    pub(super) fn set_link_previews(&self, on: bool) {
        if let Some(service) = &self.link_previews {
            service.set_enabled(on);
            self.sync_link_previews_view();
        }
    }

    /// Previews and their switch go back to the defaults with the rest of the local data
    /// (the file itself is deleted with the others).
    pub(super) fn reset_link_previews(&self) {
        if let Some(service) = &self.link_previews {
            service.reset();
            self.sync_link_previews_view();
        }
    }
}

impl super::Core {
    /// The link previews of this run, for the bridge; `None` without them (tests).
    pub fn link_previews(&self) -> Option<Arc<crate::core::linkpreview::LinkPreviews>> {
        self.inner.link_previews.clone()
    }
}
