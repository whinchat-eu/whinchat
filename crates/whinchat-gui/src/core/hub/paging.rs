//! The conversation list in pages and the title search over all conversations, see
//! `docs/conversations.md`. The first page comes with the connection; further pages when the
//! person scrolls to the end of the list (`Command::LoadMoreConversations`) and a few in the
//! background, one at a time with a pause in between, so that no service sees a burst.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use whinchat_protocol::ErrorKind;

use super::{Inner, LIMIT, lock};

/// Pages the background loads after the first one, per account and connection.
const FILL_PAGES: usize = 4;
/// The pause before each page of the background fill.
const FILL_GAP: Duration = Duration::from_secs(2);
/// The most conversations one account's service search returns.
const SEARCH_HITS: usize = 20;
/// The longest query that goes to a service.
const MAX_QUERY_CHARS: usize = 200;
/// The shortest query, as the message search.
const MIN_QUERY_CHARS: usize = 3;

/// What runs per account.
#[derive(Default)]
pub(super) struct Paging {
    /// A page is under way.
    loading: HashSet<String>,
    /// The background fill runs.
    filling: HashSet<String>,
}

impl Inner {
    /// Loads the first page when the backend pages. `false` when it does not: the caller loads
    /// the list as before. An error is the caller's too (`Err`).
    pub(super) async fn reload_first_page(
        self: &Arc<Self>,
        key: &str,
    ) -> Option<whinchat_protocol::Result<()>> {
        if !self.read(|s| s.slot(key).is_some_and(|s| s.caps.conversation_paging)) {
            return None;
        }
        let (instance, account) = (self.instance(key)?, self.read(|s| s.account_of(key))?);
        match instance.conversations_page(&account, None, LIMIT).await {
            Ok(page) => {
                self.update(|s| s.set_conversation_page(key, true, page));
                self.cache_whole_list(key);
                self.start_fill(key);
                Some(Ok(()))
            }
            // A backend that says it pages but does not (an older host): the old way.
            Err(e) if e.kind() == ErrorKind::Unsupported => None,
            Err(e) => Some(Err(e)),
        }
    }

    fn cache_whole_list(&self, key: &str) {
        let all = self.read(|s| s.slot(key).map(|s| s.conversations.clone()));
        if let Some(all) = all {
            self.cache_conversations(key, &all);
        }
    }

    /// The next page of one account; `false` when there is none, one is under way, or it failed.
    pub(super) async fn load_more_conversations(self: &Arc<Self>, key: &str) -> bool {
        // The cursor is read and moved on under the mark, so that no second call takes the
        // same cursor between the answer and the update.
        if !lock(&self.paging).loading.insert(key.to_string()) {
            return false;
        }
        let result = self.load_next_page(key).await;
        lock(&self.paging).loading.remove(key);
        result
    }

    async fn load_next_page(self: &Arc<Self>, key: &str) -> bool {
        let Some(cursor) = self.read(|s| s.more_cursor(key)) else {
            return false;
        };
        let (Some(instance), Some(account)) =
            (self.instance(key), self.read(|s| s.account_of(key)))
        else {
            return false;
        };
        let result = instance
            .conversations_page(&account, Some(&cursor), LIMIT)
            .await;
        match result {
            Ok(page) => {
                self.update(|s| s.set_conversation_page(key, false, page));
                self.cache_whole_list(key);
                true
            }
            Err(e) => {
                tracing::debug!(
                    "the next page of the conversation list failed: {:?}",
                    e.kind()
                );
                // A cursor the backend no longer takes is dropped, else the list would ask
                // again and again; anything else is tried again on the next scroll.
                if matches!(
                    e.kind(),
                    ErrorKind::InvalidInput | ErrorKind::NotFound | ErrorKind::Unsupported
                ) {
                    self.update(|s| s.drop_more_cursor(key));
                }
                false
            }
        }
    }

    /// The person scrolled to the end of the list: the next page of every account that has one.
    pub(super) fn load_more_all(self: &Arc<Self>) {
        for key in self.read(super::State::accounts_with_more) {
            let inner = self.clone();
            self.spawn(async move {
                inner.load_more_conversations(&key).await;
            });
        }
    }

    /// A few pages in the background, one at a time; at most one fill per account.
    fn start_fill(self: &Arc<Self>, key: &str) {
        if self.read(|s| s.more_cursor(key).is_none())
            || !lock(&self.paging).filling.insert(key.to_string())
        {
            return;
        }
        let (inner, key) = (self.clone(), key.to_string());
        self.spawn(async move {
            for _ in 0..FILL_PAGES {
                tokio::time::sleep(FILL_GAP).await;
                if inner.read(|s| s.is_blocked(&key)) || !inner.load_more_conversations(&key).await
                {
                    break;
                }
            }
            lock(&inner.paging).filling.remove(&key);
        });
    }

    /// The title search: the loaded lists at once; with `server` also the services of the
    /// accounts that can search (one request each, only on the person's demand).
    pub(super) fn conv_search(self: &Arc<Self>, query: &str, server: bool) {
        let q: String = query.trim().chars().take(MAX_QUERY_CHARS).collect();
        if q.chars().count() < MIN_QUERY_CHARS {
            self.update(|s| s.begin_conv_search("", &[]));
            return;
        }
        let accounts = if server {
            self.read(super::State::conv_search_accounts)
        } else {
            Vec::new()
        };
        self.update(|s| s.begin_conv_search(&q, &accounts));
        for key in accounts {
            let (Some(instance), Some(account)) =
                (self.instance(&key), self.read(|s| s.account_of(&key)))
            else {
                self.update(|s| s.conv_search_failed(&key, &q));
                continue;
            };
            let (inner, q) = (self.clone(), q.clone());
            self.spawn(async move {
                match instance
                    .search_conversations(&account, &q, SEARCH_HITS)
                    .await
                {
                    Ok(found) => {
                        let full = found.len() >= SEARCH_HITS;
                        inner.update(|s| s.conv_search_found(&key, &q, found, full));
                    }
                    Err(e) => {
                        tracing::debug!("the conversation search failed: {:?}", e.kind());
                        inner.update(|s| s.conv_search_failed(&key, &q));
                    }
                }
            });
        }
    }
}
