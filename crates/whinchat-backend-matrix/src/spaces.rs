// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Spaces: rooms that list other rooms (`m.space.child` events in the space,
//! `m.space.parent` events in the child) and the server's view of such a tree
//! (`GET /_matrix/client/v1/rooms/{roomId}/hierarchy`).
//!
//! What a server or a room sends is untrusted: every id, name and server name
//! is checked and capped here, and a parent that a child merely claims counts
//! only when the parent's own `m.space.child` event confirms it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState;
use matrix_sdk::ruma::OwnedServerName;
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::{Client, Room};
use serde_json::Value;
use url::Url;
use whinchat_protocol::{
    ConversationId, DataCategory, Error, ErrorKind, Result, Space, SpaceChildKind, SpaceRoom,
};

use crate::client::{Inner, map_err, map_http};

/// The most spaces listed, children per space, hierarchy rooms and servers
/// per room taken.
pub const MAX_SPACES: usize = 256;
pub const MAX_CHILDREN: usize = 1000;
pub const MAX_HIERARCHY: usize = 1000;
const MAX_VIA: usize = 8;
/// The most parents and children all listed spaces carry together. The list crosses to the
/// interface in one IPC frame, which holds at most 20 000 list elements, the spaces
/// themselves included.
const MAX_LINKS: usize = 20_000 - MAX_SPACES;
const MAX_NAME_CHARS: usize = 200;
const MAX_TOPIC_CHARS: usize = 500;
/// The longest answer of `/hierarchy` that is read (one page).
const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_PAGES: usize = 20;

/// A room id: `!` and an opaque part, which in older room versions ends in
/// `:server` and in version 12 and later is the bare hash. No blanks, control
/// characters or path separators.
#[must_use]
pub fn good_room_id(id: &str) -> bool {
    id.len() <= 255
        && id.len() >= 2
        && id.starts_with('!')
        && !id
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '/' || c == '\\')
}

/// A server name in a `via` list: host (or address) and an optional port.
fn good_server(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:[]".contains(&b))
}

fn text(v: Option<&Value>, max_chars: usize) -> Option<String> {
    let s: String = v?
        .as_str()?
        .chars()
        .filter(|c| !crate::sso::hidden(*c))
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect();
    (!s.is_empty()).then_some(s)
}

/// The usable `via` servers of a space event's content; empty when the
/// event removes the link (a link needs at least one).
fn via_of(content: &Value) -> Vec<String> {
    let Some(list) = content.get("via").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for s in list.iter().filter_map(Value::as_str) {
        if good_server(s) && !out.iter().any(|o| o == s) && out.len() < MAX_VIA {
            out.push(s.to_string());
        }
    }
    out
}

/// The rooms a space lists: the `state_key`s of its `m.space.child` events
/// that have a `via`, in the order given, without duplicates.
pub fn parse_children(events: &[Value]) -> Vec<String> {
    link_ids(events, "m.space.child")
}

/// The spaces a room claims to belong to (`m.space.parent`). A claim is
/// only a claim: see [`confirmed_parents`].
pub fn parse_parent_claims(events: &[Value]) -> Vec<String> {
    link_ids(events, "m.space.parent")
}

fn link_ids(events: &[Value], kind: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for ev in events {
        let (Some(t), Some(key), Some(content)) = (
            ev.get("type").and_then(Value::as_str),
            ev.get("state_key").and_then(Value::as_str),
            ev.get("content"),
        ) else {
            continue;
        };
        if t == kind
            && good_room_id(key)
            && !via_of(content).is_empty()
            && !out.iter().any(|o| o == key)
            && out.len() < MAX_CHILDREN
        {
            out.push(key.to_string());
        }
    }
    out
}

/// The claimed parents of `room` that list it as a child.
pub fn confirmed_parents(
    room: &str,
    claims: &[String],
    children_of: &BTreeMap<String, Vec<String>>,
) -> Vec<String> {
    claims
        .iter()
        .filter(|p| {
            children_of
                .get(*p)
                .is_some_and(|c| c.iter().any(|x| x == room))
        })
        .cloned()
        .collect()
}

/// Cuts the parents and children of `spaces` to [`MAX_LINKS`] in all; the spaces late in
/// the list lose theirs first.
fn fit_links(spaces: &mut [Space]) {
    let mut left = MAX_LINKS;
    for s in spaces {
        s.parents.truncate(left);
        left -= s.parents.len();
        s.children.truncate(left);
        left -= s.children.len();
    }
}

/// One page of a hierarchy answer, parsed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct HierarchyPage {
    /// The rooms below the space asked for, not the space itself.
    pub rooms: Vec<SpaceRoom>,
    /// The token of the next page, when there is one.
    pub next: Option<String>,
}

/// Parses a `/hierarchy` answer for the space `root`. `joined` is always
/// `false` here (the caller knows which rooms the account is in).
pub fn parse_hierarchy(body: &[u8], root: &str) -> Result<HierarchyPage> {
    let bad = || Error::new(ErrorKind::Service, "The server's answer was not understood");
    let v: Value = serde_json::from_slice(body).map_err(|_| bad())?;
    let rooms = v.get("rooms").and_then(Value::as_array).ok_or_else(bad)?;
    // What the spaces of the page say about their children: servers to join
    // through and whether the child is suggested. Only a space that the space asked for
    // reaches (itself, or a child it lists, and so on) is believed, and the nearest one
    // wins: another space below could list the same room with a server of its own choosing.
    // (child, servers to join through, suggested) per space
    type Listed<'a> = Vec<(&'a str, Vec<String>, bool)>;
    let mut states: BTreeMap<&str, Listed> = BTreeMap::new();
    for r in rooms {
        let (Some(id), Some(list)) = (
            r.get("room_id").and_then(Value::as_str),
            r.get("children_state").and_then(Value::as_array),
        ) else {
            continue;
        };
        if states.contains_key(id) {
            continue;
        }
        let mut children = Vec::new();
        for ev in list.iter().take(MAX_CHILDREN) {
            let (Some("m.space.child"), Some(key), Some(content)) = (
                ev.get("type").and_then(Value::as_str),
                ev.get("state_key").and_then(Value::as_str),
                ev.get("content"),
            ) else {
                continue;
            };
            let via = via_of(content);
            if good_room_id(key) && !via.is_empty() {
                let suggested = content.get("suggested").and_then(Value::as_bool) == Some(true);
                children.push((key, via, suggested));
            }
        }
        states.insert(id, children);
    }
    // The starting points: the space asked for; on a later page that does not hold it, the
    // spaces of the page that no other space of the page lists.
    let mut queue: VecDeque<&str> = if states.contains_key(root) {
        VecDeque::from([root])
    } else {
        let listed: BTreeSet<&str> = states
            .values()
            .flat_map(|c| c.iter().map(|(k, _, _)| *k))
            .collect();
        states
            .keys()
            .copied()
            .filter(|id| !listed.contains(id))
            .collect()
    };
    let mut links: BTreeMap<String, (Vec<String>, bool)> = BTreeMap::new();
    let mut visited: BTreeSet<&str> = BTreeSet::new();
    while let Some(space) = queue.pop_front() {
        if !visited.insert(space) {
            continue;
        }
        for (key, via, suggested) in states.get(space).into_iter().flatten() {
            links
                .entry((*key).to_string())
                .or_insert_with(|| (via.clone(), *suggested));
            if states.contains_key(*key) {
                queue.push_back(key);
            }
        }
    }
    let mut out = HierarchyPage::default();
    let mut seen = BTreeSet::new();
    for r in rooms {
        let Some(id) = r.get("room_id").and_then(Value::as_str) else {
            continue;
        };
        if id == root || !good_room_id(id) || !seen.insert(id.to_string()) {
            continue;
        }
        if out.rooms.len() >= MAX_HIERARCHY {
            break;
        }
        let (via, suggested) = links.get(id).cloned().unwrap_or_default();
        let kind = if r.get("room_type").and_then(Value::as_str) == Some("m.space") {
            SpaceChildKind::Space
        } else {
            SpaceChildKind::Room
        };
        out.rooms.push(SpaceRoom {
            id: ConversationId(id.to_string()),
            name: text(r.get("name"), MAX_NAME_CHARS)
                .or_else(|| text(r.get("canonical_alias"), MAX_NAME_CHARS))
                .unwrap_or_else(|| id.to_string()),
            topic: text(r.get("topic"), MAX_TOPIC_CHARS),
            kind,
            joined_members: r
                .get("num_joined_members")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            joined: false,
            suggested,
            via,
        });
    }
    out.next = text(v.get("next_batch"), 512);
    Ok(out)
}

/// The state events of `kind` in `room` as JSON.
async fn state_json(room: &Room, kind: &str) -> Vec<Value> {
    room.get_state_events(StateEventType::from(kind))
        .await
        .map_or_else(
            |_| Vec::new(),
            |v| {
                v.iter()
                    .filter_map(|e| {
                        let raw = match e {
                            RawAnySyncOrStrippedState::Sync(r) => r.json().get(),
                            RawAnySyncOrStrippedState::Stripped(r) => r.json().get(),
                        };
                        serde_json::from_str(raw).ok()
                    })
                    .collect()
            },
        )
}

impl Inner {
    /// The spaces the account is in or is invited to.
    pub async fn spaces(&self, client: &Client) -> Result<Vec<Space>> {
        let mut spaces: Vec<(Room, bool)> = client
            .joined_rooms()
            .into_iter()
            .filter(|r| r.is_space())
            .map(|r| (r, false))
            .collect();
        spaces.extend(
            client
                .invited_rooms()
                .into_iter()
                .filter(|r| r.is_space())
                .map(|r| (r, true)),
        );
        spaces.truncate(MAX_SPACES);
        let mut children_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut claims_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut names = BTreeMap::new();
        for (room, invited) in &spaces {
            let id = room.room_id().to_string();
            let name = room
                .display_name()
                .await
                .map_or_else(|_| id.clone(), |n| n.to_string());
            names.insert(id.clone(), clean_display(&name, &id));
            if !invited {
                children_of.insert(
                    id.clone(),
                    parse_children(&state_json(room, "m.space.child").await),
                );
                claims_of.insert(
                    id,
                    parse_parent_claims(&state_json(room, "m.space.parent").await),
                );
            }
        }
        // A space is also a child of another space: the parent's list says so;
        // the space's own claim (`m.space.parent`) is accepted when confirmed.
        let mut out = Vec::new();
        for (room, invited) in &spaces {
            let id = room.room_id().to_string();
            let claims = claims_of.get(&id).cloned().unwrap_or_default();
            let mut parents = confirmed_parents(&id, &claims, &children_of);
            for (p, kids) in &children_of {
                if kids.contains(&id) && !parents.contains(p) {
                    parents.push(p.clone());
                }
            }
            out.push(Space {
                children: children_of.get(&id).map_or_else(Vec::new, |c| {
                    c.iter().cloned().map(ConversationId).collect()
                }),
                parents: parents.into_iter().map(ConversationId).collect(),
                name: names.get(&id).cloned().unwrap_or_default(),
                id: ConversationId(id),
                invited: *invited,
            });
        }
        fit_links(&mut out);
        self.record("messages", DataCategory::Contacts, 0, 0);
        Ok(out)
    }

    /// The rooms below `space`, as the server lists them; `joined` says
    /// which of them the account is in.
    pub async fn hierarchy(
        &self,
        client: &Client,
        space: &ConversationId,
        limit: usize,
    ) -> Result<Vec<SpaceRoom>> {
        if !good_room_id(&space.0) {
            return Err(Error::new(ErrorKind::InvalidInput, "Not a Matrix room id"));
        }
        let limit = limit.clamp(1, MAX_HIERARCHY);
        let server = self.server()?;
        let token = client
            .access_token()
            .ok_or_else(|| Error::new(ErrorKind::NotSignedIn, "No account is signed in"))?;
        let mut rooms: Vec<SpaceRoom> = Vec::new();
        let mut from: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut url = Url::parse(server.as_str())
                .map_err(|_| Error::new(ErrorKind::InvalidInput, "The server address is odd"))?;
            url.path_segments_mut()
                .map_err(|()| Error::new(ErrorKind::InvalidInput, "The server address is odd"))?
                .pop_if_empty()
                .extend(["_matrix", "client", "v1", "rooms", &space.0, "hierarchy"]);
            {
                let mut q = url.query_pairs_mut();
                q.append_pair("limit", &(limit - rooms.len()).min(100).to_string());
                if let Some(f) = &from {
                    q.append_pair("from", f);
                }
            }
            let mut resp = self
                .http
                .get(url)
                .bearer_auth(&token)
                .timeout(std::time::Duration::from_secs(30))
                .send()
                .await
                .map_err(|e| map_http(&matrix_sdk::HttpError::Reqwest(e)))?;
            let status = resp.status();
            let mut body = Vec::new();
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| map_http(&matrix_sdk::HttpError::Reqwest(e)))?
            {
                if body.len() + chunk.len() > MAX_BODY {
                    return Err(Error::new(
                        ErrorKind::Service,
                        "The server's answer is too long",
                    ));
                }
                body.extend_from_slice(&chunk);
            }
            if !status.is_success() {
                return Err(match status.as_u16() {
                    401 => Error::new(
                        ErrorKind::SessionExpired,
                        "The sign-in is no longer valid; sign in again",
                    ),
                    403 => Error::new(
                        ErrorKind::PermissionDenied,
                        "The server refused the request",
                    ),
                    404 => Error::new(ErrorKind::NotFound, "The server does not have it"),
                    429 => Error::new(ErrorKind::RateLimited, "The server is limiting requests"),
                    _ => Error::new(ErrorKind::Service, "The server reported an error"),
                });
            }
            self.record("messages", DataCategory::Contacts, 0, body.len() as u64);
            let page = parse_hierarchy(&body, &space.0)?;
            for r in page.rooms {
                if rooms.len() < limit && !rooms.iter().any(|x| x.id == r.id) {
                    rooms.push(r);
                }
            }
            match page.next {
                Some(n) if rooms.len() < limit => from = Some(n),
                _ => break,
            }
        }
        for r in &mut rooms {
            r.joined =
                r.id.0
                    .parse()
                    .ok()
                    .and_then(|id: matrix_sdk::ruma::OwnedRoomId| client.get_room(&id))
                    .is_some_and(|room| room.state() == matrix_sdk::RoomState::Joined);
        }
        Ok(rooms)
    }

    /// Joins `room` (or accepts the invitation to it), through the servers in
    /// `via`.
    pub async fn join_room(
        &self,
        client: &Client,
        room: &ConversationId,
        via: &[String],
    ) -> Result<()> {
        let id: matrix_sdk::ruma::OwnedRoomId = room
            .0
            .parse()
            .ok()
            .filter(|_| good_room_id(&room.0))
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "Not a Matrix room id"))?;
        let servers: Vec<OwnedServerName> = via
            .iter()
            .filter(|s| good_server(s))
            .take(MAX_VIA)
            .filter_map(|s| OwnedServerName::try_from(s.as_str()).ok())
            .collect();
        let target = matrix_sdk::ruma::OwnedRoomOrAliasId::from(id);
        client
            .join_room_by_id_or_alias(&target, &servers)
            .await
            .map_err(|e| map_err(&e))?;
        self.record("messages", DataCategory::Messages, 0, 0);
        Ok(())
    }
}

fn clean_display(name: &str, fallback: &str) -> String {
    text(Some(&Value::String(name.to_string())), MAX_NAME_CHARS)
        .unwrap_or_else(|| fallback.to_string())
}

#[cfg(test)]
mod tests;
