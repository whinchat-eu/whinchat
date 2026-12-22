//! Screen sharing in a call: what the person asked, what the screen device says, and what the
//! interface shows. The device host owns the portal session (`core/devices/screen.rs`); this
//! file only keeps the call rows in step with it, so that "sharing" is shown if and only if
//! pictures really flow (see `docs/screen-sharing.md`).

use std::sync::Arc;

use super::{Actor, CallKey, Inner, lock};
use crate::core::devices::{DeviceError, Failure, ScreenState, Slot};
use whinchat_protocol::CallState;

/// The text key that says why a share did not start or stopped.
fn note_for(error: DeviceError) -> &'static str {
    match error {
        DeviceError::Refused => "call-screen-refused",
        DeviceError::Cancelled => "call-screen-cancelled",
        // The lock ends the calls itself; it needs no note.
        DeviceError::Locked => "",
        // The policy forbids it: say so in the words of the call's own policy message.
        DeviceError::Forbidden => "call-end-policy",
        DeviceError::NoDevice | DeviceError::Failed => "call-screen-failed",
    }
}

impl Inner {
    /// A share is live or waiting for the person's choice (for the tray's tooltip).
    pub(in crate::core::hub) fn screen_shared(&self) -> bool {
        lock(&self.calls.book)
            .calls()
            .iter()
            .any(crate::core::calls::Record::wants_screen)
    }

    /// Brings the rows in step with the screen device. Called after every tick and request.
    pub(in crate::core::hub) fn refresh_sharing(&self) {
        let state = self.calls.devices.screen_state();
        let allowed = self.policy.screen_share_allowed();
        let mut book = lock(&self.calls.book);
        let keys: Vec<CallKey> = book
            .calls()
            .iter()
            .filter(|r| r.wants_screen())
            .map(|r| (r.account.clone(), r.info.id.clone()))
            .collect();
        let mut changed = false;
        let mut stop = false;
        for (k, c) in keys {
            let Some(r) = book.get_mut(&k, &c) else {
                continue;
            };
            let (sharing, asking) = match state {
                ScreenState::Live if allowed => (true, false),
                ScreenState::Asking if allowed => (false, true),
                // Closed under the row (a failure was reported separately), or the policy
                // forbids sharing now.
                _ => (false, false),
            };
            stop |= !allowed;
            if (r.sharing, r.share_asking) != (sharing, asking) {
                r.sharing = sharing;
                r.share_asking = asking;
                changed = true;
            }
        }
        drop(book);
        if stop {
            // The policy changed under a running share: close it now, with the next sync.
            self.calls.devices.stop_screen();
        }
        if changed {
            self.calls_changed();
            self.notify_tray();
        }
    }

    /// A screen that was refused, cancelled in the dialog or ended: only the share stops, the call
    /// goes on.
    pub(in crate::core::hub) fn screen_failed(&self, failures: &[Failure]) {
        let Some(f) = failures.iter().find(|f| f.slot == Slot::Screen) else {
            return;
        };
        let note = note_for(f.error);
        {
            let mut book = lock(&self.calls.book);
            let keys: Vec<CallKey> = book
                .calls()
                .iter()
                .filter(|r| r.wants_screen())
                .map(|r| (r.account.clone(), r.info.id.clone()))
                .collect();
            for (k, c) in keys {
                if let Some(r) = book.get_mut(&k, &c) {
                    r.sharing = false;
                    r.share_asking = false;
                    r.screen_note = note;
                }
            }
        }
        self.calls_changed();
        self.notify_tray();
    }
}

impl Actor {
    /// The person asks to share or to stop. A request is never more than a request: the row says
    /// "asking" until the device host reports that the person chose in the system's dialog.
    pub(super) async fn set_screen_share(
        &mut self,
        inner: &Arc<Inner>,
        key: &str,
        call: &whinchat_protocol::CallId,
        enabled: bool,
    ) {
        let touched = lock(&inner.calls.book).get_mut(key, call).map(|r| {
            if enabled {
                if r.state == CallState::Active && !r.wants_screen() {
                    r.share_asking = true;
                    r.screen_note = "";
                }
            } else {
                r.sharing = false;
                r.share_asking = false;
            }
        });
        if touched.is_none() {
            return;
        }
        // Closing is synchronous here: the screen is closed before this returns.
        self.sync_devices(inner).await;
        inner.refresh_sharing();
        inner.calls_changed();
        inner.notify_tray();
    }
}
