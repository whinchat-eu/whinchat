//! The hub's side of the message cache: what is written when, what is read
//! when an account is not connected, the global search and the cache settings.
//!
//! Writes go through one worker thread, so they stay in order and the disk and the
//! keyring never block the async runtime. Nothing here runs without a cache
//! (`CoreConfig::key_store`): demo and tests have none.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

use serde_json::{Value, json};
use whinchat_protocol::{Conversation, ConversationId, Event, Message};

use super::{Arc, Command, Duration, Inner, Mutex, State, lock};
use crate::core::cache::{Cache, Filters, Retention};

/// A query shorter than this is the filter of the conversation list, not a search.
pub const MIN_QUERY_CHARS: usize = 3;
/// How many hits the interface gets.
const HITS: usize = 50;
/// How often the cache does its upkeep.
const TICK: Duration = Duration::from_secs(60);

type Job = Box<dyn FnOnce(&Cache) + Send>;

enum Work {
    Run(Job),
    Flush(mpsc::Sender<()>),
}

/// The cache and its writer thread.
pub struct Wire {
    pub cache: Cache,
    tx: Mutex<mpsc::Sender<Work>>,
    search_seq: AtomicU64,
}

impl Wire {
    pub fn start(cache: Cache) -> Arc<Self> {
        let (tx, rx) = mpsc::channel::<Work>();
        let worker = cache.clone();
        let spawned = std::thread::Builder::new()
            .name("cache-writer".into())
            .spawn(move || {
                for work in rx {
                    match work {
                        Work::Run(job) => job(&worker),
                        Work::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
                worker.checkpoint();
            });
        if spawned.is_err() {
            tracing::warn!("the cache writer did not start");
        }
        Arc::new(Self {
            cache,
            tx: Mutex::new(tx),
            search_seq: AtomicU64::new(0),
        })
    }

    pub fn run(&self, job: impl FnOnce(&Cache) + Send + 'static) {
        let _ = lock(&self.tx).send(Work::Run(Box::new(job)));
    }

    /// Waits until everything handed in so far is written.
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if lock(&self.tx).send(Work::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(10));
        }
    }
}

fn filters_from(json: &str, state: &State) -> Option<Filters> {
    let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    let strings = |k: &str| -> Vec<String> {
        v[k].as_array().map_or_else(Vec::new, |a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
    };
    let mut accounts = strings("accounts");
    if let Some(area) = v["area"].as_str().filter(|a| !a.is_empty()) {
        let in_area = state.accounts_in_area(area);
        accounts = if accounts.is_empty() {
            in_area
        } else {
            accounts
                .into_iter()
                .filter(|a| in_area.contains(a))
                .collect()
        };
        if accounts.is_empty() {
            return None;
        }
    }
    let conversation = match (
        v["conversation"]["accountId"].as_str(),
        v["conversation"]["convId"].as_str(),
    ) {
        (Some(a), Some(c)) if !a.is_empty() && !c.is_empty() => {
            Some((a.to_string(), c.to_string()))
        }
        _ => None,
    };
    let time = |k: &str| v[k].as_i64().filter(|t| *t > 0);
    Some(Filters {
        accounts,
        conversation,
        sender: v["sender"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(100)
            .collect(),
        from_ms: time("fromMs"),
        to_ms: time("toMs"),
        has_attachment: v["hasAttachment"].as_bool().unwrap_or(false),
    })
}

impl Inner {
    // ---- writing ----

    pub(super) fn cache_conversations(&self, key: &str, list: &[Conversation]) {
        let Some(w) = &self.cache else { return };
        if !self.read(|s| s.account_usable(key)) {
            return;
        }
        let (k, list) = (key.to_string(), list.to_vec());
        w.run(move |c| c.store_conversations(&k, &list));
    }

    pub(super) fn cache_messages(&self, key: &str, list: &[Message]) {
        self.convo_note(key, list);
        let Some(w) = &self.cache else { return };
        if !self.read(|s| s.account_usable(key)) {
            return;
        }
        let (k, list) = (key.to_string(), list.to_vec());
        w.run(move |c| {
            c.store_messages(&k, &list);
        });
    }

    pub(super) fn cache_event(&self, key: &str, event: &Event) {
        self.convo_event(key, event);
        let Some(w) = &self.cache else { return };
        if matches!(
            event,
            Event::Message(_) | Event::MessageEdited(_) | Event::MessageDeleted { .. }
        ) {
            let (k, e) = (key.to_string(), event.clone());
            w.run(move |c| c.apply_event(&k, &e));
        }
    }

    /// The account was removed: its cache and its key go.
    pub(super) fn cache_remove_account(&self, key: &str) {
        let Some(w) = &self.cache else { return };
        let k = key.to_string();
        w.run(move |c| c.remove_account(&k));
    }

    /// "Delete all local data": every cache and every key, also of `known` accounts.
    /// Blocks until the writer is done; call from a blocking thread.
    pub(super) fn cache_wipe_everything(&self, known: &[String]) {
        if let Some(w) = &self.cache {
            w.flush();
            w.cache.wipe_everything(known);
        }
    }

    // ---- reading while an account is not connected ----

    pub(super) async fn cached_conversations(&self, key: &str) -> Vec<Conversation> {
        let Some(w) = &self.cache else {
            return Vec::new();
        };
        let (c, k) = (w.cache.clone(), key.to_string());
        self.rt
            .spawn_blocking(move || c.conversations(&k))
            .await
            .unwrap_or_default()
    }

    pub(super) async fn cached_messages(
        &self,
        key: &str,
        conversation: &ConversationId,
    ) -> Vec<Message> {
        let Some(w) = &self.cache else {
            return Vec::new();
        };
        let (c, k, conv) = (w.cache.clone(), key.to_string(), conversation.0.clone());
        self.rt
            .spawn_blocking(move || c.messages(&k, &conv, super::LIMIT))
            .await
            .unwrap_or_default()
    }

    /// Whether the account is coming back from being down (a reason to resync).
    pub(super) fn was_down(&self, key: &str) -> bool {
        self.cache.is_some()
            && self.read(|s| {
                s.slot(key)
                    .is_some_and(|x| matches!(x.state.name(), "offline" | "reconnecting"))
            })
    }

    // ---- search ----

    pub(super) fn search(self: &Arc<Self>, query: &str, filters: &str) {
        let Some(w) = self.cache.clone() else { return };
        let query = query.trim().to_string();
        let seq = w.search_seq.fetch_add(1, Ordering::SeqCst) + 1;
        if query.chars().count() < MIN_QUERY_CHARS {
            self.update(|s| s.set_search_json(String::new()));
            return;
        }
        let (inner, filters) = (self.clone(), filters.to_string());
        self.rt.spawn_blocking(move || {
            let (found, building) = match inner.read(|s| filters_from(&filters, s)) {
                Some(f) => w.cache.search(&query, &f, HITS),
                None => (Default::default(), false),
            };
            let hits: Vec<Value> = inner.read(|s| {
                found
                    .hits
                    .iter()
                    .filter_map(|h| {
                        let (label, color, abbr) = s.account_card(&h.account)?;
                        Some(json!({
                            "accountId": h.account,
                            "accountName": label,
                            "accountColor": color,
                            "accountAbbr": abbr,
                            "convId": h.conversation,
                            "convTitle": s.conversation_title(&h.account, &h.conversation).unwrap_or_default(),
                            "messageId": h.message,
                            "sender": h.sender,
                            "sentAtMs": h.sent_ms,
                            "fromMe": h.from_me,
                            "snippet": h.snippet,
                        }))
                    })
                    .collect()
            });
            let out = json!({"query": query, "building": building, "total": found.total, "hits": hits});
            // A newer search overtook this one.
            if w.search_seq.load(Ordering::SeqCst) == seq {
                inner.update(|s| s.set_search_json(out.to_string()));
            }
        });
    }

    pub(super) fn clear_search(&self) {
        if let Some(w) = &self.cache {
            w.search_seq.fetch_add(1, Ordering::SeqCst);
        }
        self.update(|s| s.set_search_json(String::new()));
    }

    /// Opens a conversation at one message: the conversation is selected, the cached
    /// neighbours of the message are put into the history, the interface is told to
    /// scroll there.
    pub(super) fn open_message(self: &Arc<Self>, account: &str, conversation: &str, message: &str) {
        let (inner, account, conv, message) = (
            self.clone(),
            account.to_string(),
            conversation.to_string(),
            message.to_string(),
        );
        self.spawn(async move {
            if inner.read(|s| s.conversation_title(&account, &conv).is_none()) {
                let list = inner.cached_conversations(&account).await;
                inner.update(|s| s.set_cached_conversations(&account, list));
            }
            let Some(job) = inner.update(|s| s.select(&account, &conv)) else {
                return;
            };
            inner.update(|s| s.set_jump(&message));
            if let Some(w) = &inner.cache {
                let (c, k, cv, m) = (
                    w.cache.clone(),
                    account.clone(),
                    conv.clone(),
                    message.clone(),
                );
                let around = inner
                    .rt
                    .spawn_blocking(move || c.around(&k, &cv, &m, 20, 20))
                    .await
                    .unwrap_or_default();
                inner.update(|s| s.merge_around(&account, &job.conversation, &around));
            }
            inner.load_history(job);
        });
    }

    // ---- settings ----

    /// Computes the numbers of the settings page and puts them into the state.
    pub(super) fn refresh_cache_view(self: &Arc<Self>) {
        let Some(w) = self.cache.clone() else {
            self.update(|s| {
                s.set_cache_json(
                    json!({"available": false, "rotation": super::rotatewire::status_name()})
                        .to_string(),
                );
            });
            return;
        };
        let (inner, keys) = (self.clone(), self.read(State::keys));
        let max_days = self.policy.retention_cap_days();
        let ticket = self.privlock.view_ticket();
        self.rt.spawn_blocking(move || {
            let status = w.cache.status(&keys);
            let accounts: Vec<Value> = keys
                .iter()
                .filter_map(|k| {
                    let v = status.get(k)?;
                    Some(json!({
                        "accountId": k,
                        "retention": v.retention.name(),
                        "state": v.state,
                        "bytes": v.bytes,
                        "messages": v.messages,
                    }))
                })
                .collect();
            let out = json!({
                "available": true,
                "building": w.cache.building(),
                "indexed": w.cache.indexed(),
                "retentions": Retention::ALL
                    .into_iter()
                    .filter(|r| r.clamped(max_days) == *r)
                    .map(Retention::name)
                    .collect::<Vec<_>>(),
                "accounts": accounts,
                "rotation": super::rotatewire::status_name(),
            });
            // A refresh that was overtaken by a newer one (a lock, an unlock) does not write.
            inner.update(|s| {
                if inner.privlock.view_current(ticket) {
                    s.set_cache_json(out.to_string());
                }
            });
        });
    }

    pub(super) fn set_cache_retention(self: &Arc<Self>, account: &str, name: &str) {
        let (Some(w), Some(r)) = (&self.cache, Retention::from_name(name)) else {
            return;
        };
        if self.read(|s| s.slot(account).is_none()) {
            return;
        }
        let (inner, k) = (self.clone(), account.to_string());
        w.run(move |c| {
            c.set_retention(&k, r);
            inner.refresh_cache_view();
        });
    }

    pub(super) fn clear_cache(self: &Arc<Self>, account: Option<&str>) {
        let Some(w) = &self.cache else { return };
        let (inner, k) = (self.clone(), account.map(String::from));
        w.run(move |c| {
            match &k {
                Some(a) => c.wipe_account(a),
                None => c.clear_all(),
            }
            inner.refresh_cache_view();
        });
    }

    /// Starts the index build and the upkeep; call once at the start.
    pub(super) fn start_cache(self: &Arc<Self>) {
        let Some(w) = self.cache.clone() else {
            self.refresh_cache_view();
            return;
        };
        let inner = self.clone();
        w.cache.start_loading(move || {
            inner.refresh_cache_view();
            // The badge of the "@ me" list counts what the cache already holds.
            inner.convo_load_cached();
        });
        self.refresh_cache_view();
        let weak = Arc::downgrade(self);
        self.rt.spawn(async move {
            loop {
                tokio::time::sleep(TICK).await;
                let Some(inner) = weak.upgrade() else { return };
                if let Some(w) = &inner.cache {
                    w.run(Cache::tick);
                }
                inner.refresh_cache_view();
            }
        });
    }

    /// The commands of the cache and the search.
    pub(super) fn cache_command(self: &Arc<Self>, command: Command) {
        match command {
            Command::SetCacheRetention(a, n) => self.set_cache_retention(&a, &n),
            Command::ClearCache(a) => self.clear_cache(Some(&a)),
            Command::ClearAllCaches => self.clear_cache(None),
            Command::RefreshCache => self.refresh_cache_view(),
            Command::Search { query, filters } => self.search(&query, &filters),
            Command::ClearSearch => self.clear_search(),
            Command::OpenMessage {
                account,
                conversation,
                message,
            } => self.open_message(&account, &conversation, &message),
            Command::ClearJump => self.update(|s| s.set_jump("")),
            _ => {}
        }
    }
}
