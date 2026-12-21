//! What the rules did to conversations, as the state shows it: a conversation can be listed
//! under another area than its account's, sorted below the others, or muted here. The map is
//! filled by the hub from the rules file (`hub/rules.rs`); nothing here is sent anywhere.

use std::collections::HashMap;

use super::{AccState, Slot, State, conv_key};
use crate::core::notify::Incoming;
use whinchat_protocol::Presence;

/// What the rules decided for one conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Route {
    /// Listed under this area instead of the account's.
    pub area: Option<String>,
    /// Listed after the others.
    pub low: bool,
    /// No unread number and no notification (a rule with `mute`).
    pub muted: bool,
}

impl Route {
    pub fn is_empty(&self) -> bool {
        self.area.is_none() && !self.low && !self.muted
    }
}

/// The routes by conversation key (`account|conversation`).
#[derive(Default)]
pub struct Routes(HashMap<String, Route>);

impl State {
    /// Replaces the routes (the rules page changed them, or the file was read).
    pub fn set_routes(&mut self, routes: HashMap<String, Route>) {
        self.routes = Routes(routes);
    }

    /// Whether a rule muted the conversation.
    pub(super) fn rule_muted(&self, key: &str) -> bool {
        self.routes.0.get(key).is_some_and(|r| r.muted)
    }

    /// Whether a rule put the conversation below the others.
    pub(super) fn rule_low(&self, key: &str) -> bool {
        self.routes.0.get(key).is_some_and(|r| r.low)
    }

    /// Whether the conversation is listed under the area that is shown: its own route when a
    /// rule gave one (and the area still exists), else its account's area.
    pub(super) fn conv_in_area(&self, slot: &Slot, key: &str) -> bool {
        if self.current_area.is_empty() {
            return true;
        }
        match self
            .routes
            .0
            .get(key)
            .and_then(|r| r.area.as_deref())
            .filter(|a| self.areas.iter().any(|x| x.id == *a))
        {
            Some(area) => area == self.current_area,
            None => self.in_current_area(slot),
        }
    }

    /// Whether an area exists (a rule names one by id).
    pub fn has_area(&self, id: &str) -> bool {
        self.area_id_in_use(id)
    }

    /// Whether the account is one the program knows: running, or stored and not started yet.
    pub fn account_known(&self, key: &str) -> bool {
        self.slot(key).is_some() || self.orphans.iter().any(|m| m.id == key)
    }

    /// What the notifications need to know about a conversation when the notice is not about
    /// a message (a scheduled message that went out): the same facts as for a message.
    pub fn probe_of(&self, key: &str, conversation: &str) -> Incoming {
        let Some(slot) = self.slot(key) else {
            return Incoming {
                account: key.to_string(),
                conversation: conversation.to_string(),
                ..Incoming::default()
            };
        };
        Incoming {
            account: key.to_string(),
            conversation: conversation.to_string(),
            viewed: self.reading(&conv_key(key, conversation)),
            blocked: slot.state == AccState::Blocked,
            presence_dnd: slot.presence == Presence::DoNotDisturb,
            area: slot.meta.area.clone(),
            ..Incoming::default()
        }
    }
}
