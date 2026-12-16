//! Additions to the state of the settings sync work: the status sync switches
//! and the placeholders of imported accounts.

use super::{AccState, State};
use crate::core::statussync::Peer;

impl State {
    pub fn set_sync_out(&mut self, key: &str, on: bool) -> bool {
        self.slot_mut(key).map(|s| s.meta.sync_out = on).is_some()
    }

    pub fn set_sync_in(&mut self, key: &str, on: bool) -> bool {
        self.slot_mut(key).map(|s| s.meta.sync_in = on).is_some()
    }

    /// What the status sync needs to know about every running account.
    pub fn sync_peers(&self) -> Vec<Peer> {
        self.slots
            .iter()
            .map(|s| Peer {
                key: s.meta.id.clone(),
                sync_out: s.meta.sync_out,
                sync_in: s.meta.sync_in,
                can_set: s.caps.presence && s.state != AccState::Blocked,
            })
            .collect()
    }
}
