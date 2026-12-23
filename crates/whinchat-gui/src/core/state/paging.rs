//! The conversation list in pages (`Capabilities::conversation_paging`) and the title search
//! over all conversations of the accounts (`Capabilities::conversation_search`), see
//! `docs/conversations.md`.

use std::collections::HashSet;

use serde_json::json;
use whinchat_protocol::{Conversation, ConversationPage};

use super::{AccState, State, conv_key};

/// The most local title matches the search shows.
const LOCAL_HITS: usize = 8;

/// The title search: its query, the accounts it still waits for and what the services found.
#[derive(Default)]
pub struct ConvSearch {
    pub query: String,
    /// Accounts whose answer has not come yet.
    pending: HashSet<String>,
    /// Asked the services (not only the loaded lists).
    asked: bool,
    /// Conversation keys the services found, in their order.
    found: Vec<String>,
    /// A service gave as many hits as it was asked for: there may be more, the person should
    /// type more of the name.
    narrow: bool,
    /// Accounts whose service search failed: the person sees that, not "no hits".
    failed: Vec<String>,
}

impl State {
    /// A page of the account's conversation list. The first page replaces the start of the
    /// list: what was loaded beyond it stays (with its cursor), so that a reload does not throw
    /// the pages away that the person scrolled to. A later page is added at the end, without
    /// the conversations the list holds already (the list may have moved meanwhile).
    pub fn set_conversation_page(&mut self, key: &str, first: bool, page: ConversationPage) {
        let Some(slot) = self.slot(key) else {
            return;
        };
        let old = &slot.conversations;
        let (list, more) = if first {
            let n = page.conversations.len();
            let seen: HashSet<&str> = page.conversations.iter().map(|c| c.id.0.as_str()).collect();
            let beyond: Vec<Conversation> = old
                .iter()
                .skip(n)
                .filter(|c| !seen.contains(c.id.0.as_str()))
                .cloned()
                .collect();
            // Loaded further than this page: the old cursor goes on from there (none when the
            // pages reached the end). A longer list that did not come from pages (the cache
            // of an offline start) goes on from this page.
            let more = if beyond.is_empty() || (slot.more.is_none() && !slot.listed_all) {
                page.next
            } else {
                slot.more.clone()
            };
            let mut list = page.conversations;
            list.extend(beyond);
            (list, more)
        } else {
            let seen: HashSet<&str> = old.iter().map(|c| c.id.0.as_str()).collect();
            let mut list = old.clone();
            list.extend(
                page.conversations
                    .into_iter()
                    .filter(|c| !seen.contains(c.id.0.as_str())),
            );
            (list, page.next)
        };
        self.set_conversations(key, list);
        if let Some(s) = self.slot_mut(key) {
            s.listed_all = more.is_none();
            s.more = more;
        }
    }

    /// The cursor of the account's next page, `None` at the end or without paging.
    pub fn more_cursor(&self, key: &str) -> Option<String> {
        self.slot(key)
            .filter(|s| s.state != AccState::Blocked)
            .and_then(|s| s.more.clone())
    }

    /// The backend no longer takes the cursor: the list ends where it is.
    pub fn drop_more_cursor(&mut self, key: &str) {
        if let Some(s) = self.slot_mut(key) {
            s.more = None;
        }
    }

    /// The accounts with a further page.
    pub fn accounts_with_more(&self) -> Vec<String> {
        self.slots
            .iter()
            .filter(|s| s.state != AccState::Blocked && s.more.is_some())
            .map(|s| s.meta.id.clone())
            .collect()
    }

    /// Some account has conversations that are not loaded yet: the list shows that it goes on.
    pub fn conversations_more(&self) -> bool {
        self.slots
            .iter()
            .any(|s| s.state != AccState::Blocked && s.more.is_some())
    }

    // ---- the title search ----

    /// Starts a title search: the loaded lists answer at once, `servers` names the accounts
    /// that are asked as well. An empty query ends the search.
    pub fn begin_conv_search(&mut self, query: &str, servers: &[String]) {
        self.conv_search = ConvSearch {
            query: query.to_string(),
            pending: servers.iter().cloned().collect(),
            asked: !servers.is_empty(),
            found: Vec::new(),
            narrow: false,
            failed: Vec::new(),
        };
    }

    /// The accounts whose service can search the titles (connected, not blocked).
    pub fn conv_search_accounts(&self) -> Vec<String> {
        self.slots
            .iter()
            .filter(|s| s.state == AccState::Connected && s.caps.conversation_search)
            .map(|s| s.meta.id.clone())
            .collect()
    }

    /// The answer of one account to the search for `query`; an answer to an older query is
    /// dropped. The conversations found join the account's list (so that they open like the
    /// others), after what is loaded. `full`: the service gave as many as it was asked for.
    pub fn conv_search_found(
        &mut self,
        key: &str,
        query: &str,
        found: Vec<Conversation>,
        full: bool,
    ) {
        if self.conv_search.query != query || !self.conv_search.pending.remove(key) {
            return;
        }
        self.conv_search.narrow |= full;
        let Some(slot) = self.slot(key) else {
            return;
        };
        // What was loaded already is a hit of the loaded list: only the new finds count as
        // "found on the server".
        let new: Vec<Conversation> = {
            let seen: HashSet<&str> = slot.conversations.iter().map(|c| c.id.0.as_str()).collect();
            found
                .into_iter()
                .filter(|c| !seen.contains(c.id.0.as_str()))
                .collect()
        };
        if new.is_empty() {
            return;
        }
        let keys: Vec<String> = new.iter().map(|c| conv_key(key, &c.id.0)).collect();
        let mut list = slot.conversations.clone();
        list.extend(new);
        let more = slot.more.clone();
        self.set_conversations(key, list);
        if let Some(s) = self.slot_mut(key) {
            s.more = more;
        }
        for k in keys {
            if !self.conv_search.found.contains(&k) {
                self.conv_search.found.push(k);
            }
        }
    }

    /// The search of one account's service for `query` failed.
    pub fn conv_search_failed(&mut self, key: &str, query: &str) {
        if self.conv_search.query == query && self.conv_search.pending.remove(key) {
            self.conv_search.failed.push(key.to_string());
        }
    }

    /// `{"query", "running", "server", "asked", "narrow", "failed": [account labels], "hits": [...]}`, `""` without a search. `hits`
    /// are those the services found that were not loaded (`fromServer: true`, first, so that
    /// they are in view) and then the loaded conversations whose title matches (at most 8).
    pub fn conv_search_json(&self) -> String {
        let q = self.conv_search.query.trim();
        if q.is_empty() {
            return String::new();
        }
        let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
        let rows = self.conversation_rows();
        let hit = |r: &super::ConvRow, server: bool| {
            json!({
                "key": r.key, "accountId": r.account_id, "convId": r.conv_id, "title": r.title,
                "kind": r.kind, "accountName": r.account_name, "accountColor": r.account_color,
                "accountAbbr": r.account_abbr, "fromServer": server,
            })
        };
        let found: HashSet<&str> = self.conv_search.found.iter().map(String::as_str).collect();
        let mut hits: Vec<serde_json::Value> = self
            .conv_search
            .found
            .iter()
            .filter_map(|k| rows.iter().find(|r| &r.key == k))
            .map(|r| hit(r, true))
            .collect();
        hits.extend(
            rows.iter()
                .filter(|r| !found.contains(r.key.as_str()))
                .filter(|r| {
                    let t = r.title.to_lowercase();
                    words.iter().all(|w| t.contains(w.as_str()))
                })
                .take(LOCAL_HITS)
                .map(|r| hit(r, false)),
        );
        json!({
            "query": q,
            "running": !self.conv_search.pending.is_empty(),
            "server": !self.conv_search_accounts().is_empty(),
            "asked": self.conv_search.asked,
            "narrow": self.conv_search.narrow,
            "failed": self
                .conv_search
                .failed
                .iter()
                .map(|k| self.slot(k).map_or_else(|| k.clone(), |s| s.meta.label.clone()))
                .collect::<Vec<_>>(),
            "hits": hits,
        })
        .to_string()
    }
}
