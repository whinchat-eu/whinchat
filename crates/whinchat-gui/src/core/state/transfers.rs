//! What the interface knows about files in flight and previews: the transfers
//! (uploads and downloads with their progress), the previews that came back from
//! the decoder, and the people found for a mention.

use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};
use whinchat_protocol::Person;

use super::State;

/// Finished transfers kept for the interface to show (the oldest go first).
const KEEP: usize = 40;
/// Previews held, and the most bytes of them.
const MAX_THUMBS: usize = 48;
const MAX_THUMB_BYTES: usize = 12 * 1024 * 1024;

/// One transfer, as the interface lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub id: u64,
    pub upload: bool,
    pub account: String,
    pub conversation: String,
    pub message: String,
    pub attachment: String,
    pub name: String,
    pub total: u64,
    pub done: u64,
    /// `running`, `done`, `failed`, `cancelled`.
    pub state: &'static str,
    /// The text key and arguments of the reason of a failure.
    pub error: Option<(&'static str, Value)>,
    /// Where a download was saved.
    pub path: String,
}

/// The state of one preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Thumb {
    Loading,
    /// A `data:image/png;base64,` address of the decoder's PNG.
    Ready(String),
    Failed,
}

#[derive(Default)]
pub struct Transfers {
    list: Vec<Transfer>,
    next: u64,
    thumbs: HashMap<String, Thumb>,
    order: VecDeque<String>,
    pub thumbs_revision: u32,
    people: Vec<Person>,
    people_query: String,
    people_seq: u64,
}

impl Transfers {
    fn find(&mut self, id: u64) -> Option<&mut Transfer> {
        self.list.iter_mut().find(|t| t.id == id)
    }

    fn trim(&mut self) {
        while self.list.len() > KEEP {
            match self.list.iter().position(|t| t.state != "running") {
                Some(i) => self.list.remove(i),
                None => break,
            };
        }
    }

    fn thumb_bytes(&self) -> usize {
        self.thumbs
            .values()
            .map(|t| if let Thumb::Ready(u) = t { u.len() } else { 0 })
            .sum()
    }
}

/// The key of a file in a message, for transfers and previews.
pub fn file_key(account: &str, conversation: &str, message: &str, attachment: &str) -> String {
    format!("{account}|{conversation}|{message}|{attachment}")
}

impl State {
    /// Starts a download of a file; `None` when that file is being downloaded.
    pub fn begin_download(
        &mut self,
        account: &str,
        conversation: &str,
        message: &str,
        attachment: &str,
        name: &str,
        total: u64,
    ) -> Option<u64> {
        let tx = &mut self.mx;
        if tx.list.iter().any(|t| {
            !t.upload
                && t.state == "running"
                && (&t.account, &t.conversation, &t.message, &t.attachment)
                    == (
                        &account.to_string(),
                        &conversation.to_string(),
                        &message.to_string(),
                        &attachment.to_string(),
                    )
        }) {
            return None;
        }
        tx.next += 1;
        let id = tx.next;
        tx.list.push(Transfer {
            id,
            upload: false,
            account: account.into(),
            conversation: conversation.into(),
            message: message.into(),
            attachment: attachment.into(),
            name: name.into(),
            total,
            done: 0,
            state: "running",
            error: None,
            path: String::new(),
        });
        tx.trim();
        Some(id)
    }

    /// Starts an upload; the file name and size are shown while it runs.
    pub fn begin_upload(
        &mut self,
        account: &str,
        conversation: &str,
        name: &str,
        total: u64,
    ) -> u64 {
        let tx = &mut self.mx;
        tx.next += 1;
        let id = tx.next;
        tx.list.push(Transfer {
            id,
            upload: true,
            account: account.into(),
            conversation: conversation.into(),
            message: String::new(),
            attachment: String::new(),
            name: name.into(),
            total,
            done: 0,
            state: "running",
            error: None,
            path: String::new(),
        });
        tx.trim();
        id
    }

    pub fn transfer_progress(&mut self, id: u64, done: u64) {
        if let Some(t) = self.mx.find(id).filter(|t| t.state == "running") {
            t.done = done;
        }
    }

    pub fn transfer_total(&mut self, id: u64, total: u64) {
        if let Some(t) = self.mx.find(id) {
            t.total = total;
        }
    }

    /// The end of a transfer: `Ok(path)` (empty for an upload) or the reason.
    pub fn finish_transfer(&mut self, id: u64, result: Result<String, (&'static str, Value)>) {
        let Some(t) = self.mx.find(id).filter(|t| t.state == "running") else {
            return;
        };
        match result {
            Ok(path) => {
                t.state = "done";
                t.done = t.total.max(t.done);
                t.path = path;
            }
            Err(e) => {
                t.state = "failed";
                t.error = Some(e);
            }
        }
    }

    /// The person cancelled; the hub aborts the task.
    pub fn cancel_transfer(&mut self, id: u64) -> bool {
        match self.mx.find(id).filter(|t| t.state == "running") {
            Some(t) => {
                t.state = "cancelled";
                true
            }
            None => false,
        }
    }

    /// Takes a finished transfer out of the list.
    pub fn dismiss_transfer(&mut self, id: u64) {
        self.mx.list.retain(|t| t.id != id || t.state == "running");
    }

    pub fn transfers_json(&self) -> String {
        Value::Array(
            self.mx
                .list
                .iter()
                .map(|t| {
                    json!({
                        "id": t.id,
                        "direction": if t.upload { "up" } else { "down" },
                        "accountId": t.account,
                        "convId": t.conversation,
                        "messageId": t.message,
                        "attachmentId": t.attachment,
                        "name": t.name,
                        "total": t.total,
                        "done": t.done,
                        "state": t.state,
                        "error": t.error.as_ref().map_or_else(String::new, |(k, a)| self.tr(k, Some(&a.to_string()))),
                        "path": t.path,
                    })
                })
                .collect(),
        )
        .to_string()
    }

    // ---- previews ----

    /// Marks a preview as wanted. `false` when it is there or on its way (or
    /// failed: a failed one is not asked for again in this run).
    pub fn thumb_begin(&mut self, key: &str) -> bool {
        if self.mx.thumbs.contains_key(key) {
            return false;
        }
        self.mx.thumbs.insert(key.to_string(), Thumb::Loading);
        self.mx.order.push_back(key.to_string());
        true
    }

    pub fn thumb_done(&mut self, key: &str, data_url: Option<String>) {
        let Some(slot) = self.mx.thumbs.get_mut(key) else {
            return;
        };
        *slot = data_url.map_or(Thumb::Failed, Thumb::Ready);
        // The oldest previews go when there are too many or they are too big.
        while self.mx.order.len() > MAX_THUMBS || self.mx.thumb_bytes() > MAX_THUMB_BYTES {
            let Some(old) = self.mx.order.pop_front() else {
                break;
            };
            if old == key {
                self.mx.order.push_back(old);
                break;
            }
            self.mx.thumbs.remove(&old);
        }
        self.mx.thumbs_revision += 1;
    }

    pub fn thumb_url(&self, key: &str) -> String {
        match self.mx.thumbs.get(key) {
            Some(Thumb::Ready(u)) => u.clone(),
            _ => String::new(),
        }
    }

    /// Previews of a conversation are forgotten (the account was removed).
    pub fn forget_thumbs(&mut self, account: &str) {
        let prefix = format!("{account}|");
        self.mx.thumbs.retain(|k, _| !k.starts_with(&prefix));
        self.mx.order.retain(|k| !k.starts_with(&prefix));
        self.mx.thumbs_revision += 1;
        self.forget_media(Some(account));
    }

    /// The panic lock: every preview picture and the people found for a mention are dropped.
    pub fn forget_previews_and_people(&mut self) {
        self.mx.thumbs.clear();
        self.mx.order.clear();
        self.mx.thumbs_revision += 1;
        self.forget_media(None);
        self.people_clear();
    }

    // ---- people for mentions ----

    /// A new search was asked for; answers of older ones are dropped.
    pub fn people_begin(&mut self, query: &str) -> u64 {
        self.mx.people_seq += 1;
        self.mx.people_query = query.to_string();
        self.mx.people_seq
    }

    pub fn people_found(&mut self, seq: u64, people: Vec<Person>) {
        if seq == self.mx.people_seq {
            self.mx.people = people;
        }
    }

    pub fn people_clear(&mut self) {
        self.mx.people_seq += 1;
        self.mx.people.clear();
        self.mx.people_query.clear();
    }

    pub fn people_json(&self) -> String {
        Value::Array(
            self.mx
                .people
                .iter()
                .map(|p| {
                    json!({
                        "id": p.id.0,
                        "name": p.display_name,
                        "detail": p.detail.clone().unwrap_or_default(),
                    })
                })
                .collect(),
        )
        .to_string()
    }

    pub fn people_query(&self) -> String {
        self.mx.people_query.clone()
    }

    pub fn thumbs_revision(&self) -> u32 {
        self.mx.thumbs_revision
    }
}
