//! What the interface shows of Matrix spaces and of the single sign-on a
//! homeserver offers: the switcher that filters the conversation list, the
//! rooms of a space the account has not joined, and the providers of the
//! sign-in page.
//!
//! A space is only shown when its backend has `Capabilities::spaces`; the
//! switcher does not exist for other backends. Everything that comes from a
//! server (names, topics) is data: the JSON texts are built with `serde_json`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use whinchat_protocol::{ErrorKind, Space, SpaceChildKind, SpaceRoom, SsoOptions};

use super::{State, conv_key, error_key};

/// The spaces of every account, the one selected and the open room list.
#[derive(Default)]
pub struct SpacesState {
    by_account: BTreeMap<String, Vec<Space>>,
    /// `account|space id` of the selected space; `""` for all conversations.
    current: String,
    rooms: RoomsView,
}

/// The rooms of one space as the server lists them.
#[derive(Default)]
struct RoomsView {
    account: String,
    space: String,
    /// `""` (closed), `loading`, `ready` or `failed`.
    state: &'static str,
    rooms: Vec<SpaceRoom>,
    /// Rooms a join runs for.
    joining: BTreeSet<String>,
    error: &'static str,
    /// Names the request an answer belongs to; a later request wins.
    seq: u64,
}

/// The sign-in options of the server the person typed.
#[derive(Default)]
pub struct SsoView {
    server: String,
    /// `""`, `checking`, `ready` (the server offers single sign-on), `none` or `failed`.
    state: &'static str,
    providers: Vec<(String, String)>,
    seq: u64,
}

impl State {
    // ---- spaces ----

    /// The spaces of `key`'s account, as the backend listed them.
    pub fn spaces_set(&mut self, key: &str, spaces: Vec<Space>) {
        if spaces.is_empty() {
            self.spaces.by_account.remove(key);
        } else {
            self.spaces.by_account.insert(key.to_string(), spaces);
        }
        if !self.space_exists(&self.spaces.current) {
            self.spaces.current.clear();
        }
    }

    /// An account is gone: so are its spaces.
    pub fn spaces_forget(&mut self, key: &str) {
        self.spaces_set(key, Vec::new());
    }

    fn space_exists(&self, current: &str) -> bool {
        current.is_empty()
            || self.spaces.by_account.iter().any(|(k, list)| {
                list.iter()
                    .any(|s| !s.invited && conv_key(k, &s.id.0) == current)
            })
    }

    /// Selects a space (`""` for none). `false` when it does not exist (or
    /// is only an invitation), nothing changes then.
    pub fn space_select(&mut self, account: &str, space: &str) -> bool {
        let key = if space.is_empty() {
            String::new()
        } else {
            conv_key(account, space)
        };
        if !self.space_exists(&key) {
            return false;
        }
        self.spaces.current = key;
        true
    }

    /// Whether a conversation shows in the list under the selected space: all
    /// of an account's conversations when no space is selected, else the
    /// rooms of the space and of the spaces below it (and nothing of other
    /// accounts).
    pub fn in_current_space(&self, account: &str, conversation: &str) -> bool {
        let cur = &self.spaces.current;
        if cur.is_empty() {
            return true;
        }
        let Some((acc, space)) = cur.split_once('|') else {
            return true;
        };
        acc == account && self.space_members(account, space).contains(conversation)
    }

    /// The ids of the rooms below `space`, nested spaces included. A loop of
    /// spaces ends where it closes.
    fn space_members(&self, account: &str, space: &str) -> BTreeSet<String> {
        let list = self
            .spaces
            .by_account
            .get(account)
            .map_or(&[][..], Vec::as_slice);
        let mut seen = BTreeSet::from([space.to_string()]);
        let mut open = vec![space.to_string()];
        let mut rooms = BTreeSet::new();
        while let Some(id) = open.pop() {
            let Some(s) = list.iter().find(|s| s.id.0 == id) else {
                continue;
            };
            for c in &s.children {
                rooms.insert(c.0.clone());
                if seen.insert(c.0.clone()) {
                    open.push(c.0.clone());
                }
            }
        }
        rooms
    }

    fn space_unread(&self, account: &str, space: &str) -> u32 {
        let members = self.space_members(account, space);
        self.slot(account).map_or(0, |slot| {
            slot.conversations
                .iter()
                .filter(|c| members.contains(&c.id.0) && !c.muted)
                .map(|c| {
                    self.unread
                        .get(&conv_key(account, &c.id.0))
                        .copied()
                        .unwrap_or(0)
                })
                .sum()
        })
    }

    // ---- the rooms of a space ----

    /// Starts a request for the rooms of `space`; the number names it.
    pub fn space_rooms_begin(&mut self, account: &str, space: &str) -> u64 {
        let seq = self.spaces.rooms.seq + 1;
        self.spaces.rooms = RoomsView {
            account: account.to_string(),
            space: space.to_string(),
            state: "loading",
            seq,
            ..RoomsView::default()
        };
        seq
    }

    pub fn space_rooms_loaded(&mut self, seq: u64, result: Result<Vec<SpaceRoom>, ErrorKind>) {
        let v = &mut self.spaces.rooms;
        if v.seq != seq {
            return;
        }
        match result {
            Ok(rooms) => {
                v.rooms = rooms;
                v.state = "ready";
            }
            Err(kind) => {
                v.error = error_key(kind);
                v.state = "failed";
            }
        }
    }

    pub fn space_rooms_close(&mut self) {
        let seq = self.spaces.rooms.seq;
        self.spaces.rooms = RoomsView {
            seq,
            ..RoomsView::default()
        };
    }

    /// The list that is open: its account and space.
    pub fn space_rooms_open(&self) -> Option<(String, String)> {
        let v = &self.spaces.rooms;
        (!v.state.is_empty()).then(|| (v.account.clone(), v.space.clone()))
    }

    /// A join starts; `false` when it runs already.
    pub fn space_join_begin(&mut self, room: &str) -> bool {
        let v = &mut self.spaces.rooms;
        v.error = "";
        v.joining.insert(room.to_string())
    }

    pub fn space_join_done(&mut self, room: &str, result: Result<(), ErrorKind>) {
        let v = &mut self.spaces.rooms;
        v.joining.remove(room);
        match result {
            Ok(()) => {
                if let Some(r) = v.rooms.iter_mut().find(|r| r.id.0 == room) {
                    r.joined = true;
                }
            }
            Err(kind) => v.error = error_key(kind),
        }
    }

    /// The servers the hierarchy named for `room`, for its join.
    pub fn space_room_via(&self, room: &str) -> Vec<String> {
        self.spaces
            .rooms
            .rooms
            .iter()
            .find(|r| r.id.0 == room)
            .map(|r| r.via.clone())
            .unwrap_or_default()
    }

    /// `App.spacesJson`.
    pub fn spaces_json(&self) -> String {
        let mut items = Vec::new();
        for slot in &self.slots {
            if !slot.caps.spaces || slot.state == super::AccState::Blocked {
                continue;
            }
            let Some(list) = self.spaces.by_account.get(&slot.meta.id) else {
                continue;
            };
            // The spaces nobody in the list contains come first, each followed by the
            // spaces below it.
            let child_of: BTreeSet<&str> = list
                .iter()
                .flat_map(|s| s.children.iter().map(|c| c.0.as_str()))
                .collect();
            let mut order: Vec<(&Space, usize)> = Vec::new();
            let mut seen = BTreeSet::new();
            let mut stack: Vec<(&Space, usize)> = list
                .iter()
                .rev()
                .filter(|s| !child_of.contains(s.id.0.as_str()) || s.invited)
                .map(|s| (s, 0))
                .collect();
            while let Some((s, depth)) = stack.pop() {
                if !seen.insert(s.id.0.as_str()) {
                    continue;
                }
                order.push((s, depth));
                for c in s.children.iter().rev() {
                    if let Some(sub) = list.iter().find(|x| x.id == *c) {
                        stack.push((sub, depth + 1));
                    }
                }
            }
            // A loop of spaces that nothing else contains: still shown, at the top.
            for s in list {
                if seen.insert(s.id.0.as_str()) {
                    order.push((s, 0));
                }
            }
            for (s, depth) in order {
                let key = conv_key(&slot.meta.id, &s.id.0);
                items.push(json!({
                    "key": key,
                    "account": slot.meta.id,
                    "accountName": slot.meta.label,
                    "id": s.id.0,
                    "name": s.name,
                    "depth": depth,
                    "invited": s.invited,
                    "rooms": s.children.len(),
                    "unread": if s.invited { 0 } else { self.space_unread(&slot.meta.id, &s.id.0) },
                    "selected": key == self.spaces.current,
                }));
            }
        }
        let r = &self.spaces.rooms;
        let rooms: Vec<_> = r
            .rooms
            .iter()
            .map(|x| {
                json!({
                    "id": x.id.0,
                    "name": x.name,
                    "topic": x.topic,
                    "space": x.kind == SpaceChildKind::Space,
                    "members": x.joined_members,
                    "suggested": x.suggested,
                    "joined": x.joined,
                    "joining": r.joining.contains(&x.id.0),
                })
            })
            .collect();
        json!({
            "available": !items.is_empty(),
            "current": self.spaces.current,
            "spaces": items,
            "rooms": {
                "state": if r.state.is_empty() { "closed" } else { r.state },
                "account": r.account,
                "space": r.space,
                "items": rooms,
                "error": if r.error.is_empty() { String::new() } else { self.tr(r.error, None) },
            },
        })
        .to_string()
    }

    // ---- single sign-on ----

    /// A look at the server `server` starts; the number names it.
    pub fn sso_begin(&mut self, server: &str) -> u64 {
        let seq = self.sso.seq + 1;
        self.sso = SsoView {
            server: server.to_string(),
            state: "checking",
            seq,
            ..SsoView::default()
        };
        seq
    }

    /// What the server offers. `usable` is false for a backend without
    /// `Capabilities::sso_sign_in`.
    pub fn sso_known(&mut self, seq: u64, usable: bool, result: Result<SsoOptions, ErrorKind>) {
        if self.sso.seq != seq {
            return;
        }
        match result {
            Ok(o) if usable && o.sso => {
                self.sso.providers = o.providers.into_iter().map(|p| (p.id, p.name)).collect();
                self.sso.state = "ready";
            }
            Ok(_) => self.sso.state = "none",
            // A server that does not answer is no reason to hide the password form.
            Err(_) => self.sso.state = "failed",
        }
    }

    /// `App.ssoJson`.
    pub fn sso_json(&self) -> String {
        let v = &self.sso;
        json!({
            "state": if v.state.is_empty() { "idle" } else { v.state },
            "server": v.server,
            "providers": v.providers.iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>(),
        })
        .to_string()
    }
}
