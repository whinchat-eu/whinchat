//! The hub's side of the contact book: the sealed store, the list the interface shows, the
//! changes the person makes, and the few places the book is read (the contact card, the
//! search, the mention completion, the alarm mode). Everything is local: there is no upload, no
//! sync and nothing is written back to a service.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use whinchat_protocol::{AccountId, Person};

use super::{Inner, lock};
use crate::core::contacts;
use crate::core::contacts::book::{Book, Seed, person_keys};
use crate::core::contacts::sealed::ContactStore;
use crate::core::state::State;
use crate::core::{ContactsCommand, ContactsView};

/// A contact for the person filter: id, name, and its identities as (account, key, name).
pub(super) type ContactParts = (String, String, Vec<(String, String, String)>);

/// What was shown last, so an unchanged book and an unchanged list cost no work.
#[derive(Default)]
struct Shown {
    revision: u64,
    seeds: Vec<Seed>,
    briefs: contacts::Briefs,
    json: String,
}

pub(super) struct ContactBook {
    store: ContactStore,
    /// Grows with every change of the book.
    revision: AtomicU64,
    shown: Mutex<Shown>,
}

impl ContactBook {
    pub(super) fn new(store: ContactStore) -> Self {
        Self {
            store,
            revision: AtomicU64::new(1),
            shown: Mutex::new(Shown::default()),
        }
    }

    pub(super) fn flush(&self) {
        self.store.flush();
    }

    /// The panic lock: the book leaves the memory.
    pub(super) fn lock_keys(&self) {
        self.store.lock_keys();
        self.changed();
    }

    /// The book is read again after the panic lock.
    pub(super) fn unlock(&self) {
        self.store.unlock();
        self.changed();
    }

    /// `true` when the book is in memory only or sealed under a new key now.
    pub(super) fn rotate_key(&self) -> bool {
        !self.store.persistent() || self.store.rotate_key()
    }

    pub(super) fn destroy(&self) {
        self.store.destroy();
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
    }
}

impl Inner {
    fn contact_seeds(&self) -> Vec<Seed> {
        self.read(State::contact_seeds)
    }

    pub(super) fn contacts_view(&self) -> ContactsView {
        let (seeds, briefs) = self.read(|s| (s.contact_seeds(), s.account_briefs()));
        let revision = self.contacts.revision.load(Ordering::SeqCst);
        let status = self.contacts.store.status().name().to_string();
        let mut shown = lock(&self.contacts.shown);
        if shown.revision != revision
            || shown.seeds != seeds
            || shown.briefs != briefs
            || shown.json.is_empty()
        {
            shown.json = self
                .contacts
                .store
                .read(|b| contacts::view_json(b, &seeds, &briefs, &status));
            shown.revision = revision;
            shown.seeds = seeds;
            shown.briefs = briefs;
        }
        ContactsView {
            json: shown.json.clone(),
            status,
        }
    }

    /// The entries that match `query` (at most a few): for the search and the mention list.
    pub(super) fn contacts_find(&self, query: &str) -> String {
        let (seeds, briefs) = self.read(|s| (s.contact_seeds(), s.account_briefs()));
        self.contacts.store.read(|b| {
            let all = b.directory(&seeds);
            let found: Vec<String> = contacts::find(&all, query)
                .into_iter()
                .map(|e| contacts::card_json(e, &briefs))
                .collect();
            format!("[{}]", found.join(","))
        })
    }

    /// The contact of a writer of an account (the card of a message), `""` when there is none.
    /// Looked up by the writer's name, and by id when the message has one.
    pub(super) fn contacts_card(&self, account: &str, name: &str, sender_id: &str) -> String {
        let (seeds, briefs) = self.read(|s| (s.contact_seeds(), s.account_briefs()));
        let keys = person_keys(Some(sender_id), name, None);
        self.contacts.store.read(|b| {
            let all = b.directory(&seeds);
            let of_book = b.contact_of(account, &keys).map(|c| c.id.clone());
            let wanted = |e: &contacts::book::Entry| {
                of_book.as_deref() == Some(e.id.as_str())
                    || (of_book.is_none()
                        && e.idents.iter().any(|i| {
                            i.key.account == account
                                && (keys.contains(&i.key.person)
                                    || i.name.to_lowercase() == name.trim().to_lowercase())
                        }))
            };
            all.iter()
                .find(|e| wanted(e))
                .map_or_else(String::new, |e| contacts::card_json(e, &briefs))
        })
    }

    /// People of the contact book for the mention list of `account`: contacts that have an
    /// identity there with a real user id (not a direct chat) and whose name holds `query`.
    pub(super) fn contacts_people(&self, account: &str, query: &str) -> Vec<Person> {
        let q = contacts::suggest::norm_name(query);
        if q.is_empty() {
            return Vec::new();
        }
        self.contacts.store.read(|b| {
            let mut out = Vec::new();
            for c in &b.contacts {
                let named = contacts::suggest::norm_name(&c.name).contains(&q)
                    || c.parts
                        .iter()
                        .any(|p| contacts::suggest::norm_name(&p.name).contains(&q));
                if !named {
                    continue;
                }
                for p in c
                    .parts
                    .iter()
                    .filter(|p| p.key.account == account)
                    .filter(|p| {
                        !p.key.person.starts_with("dm:") && !p.key.person.starts_with("name:")
                    })
                {
                    out.push(Person {
                        id: AccountId(p.key.person.clone()),
                        display_name: p.name.clone(),
                        detail: p.detail.clone(),
                    });
                }
            }
            out.truncate(8);
            out
        })
    }

    /// The contacts of the book as `(id, name, [(account, person key, name)])`, for the person
    /// filter of the search.
    pub(super) fn contact_parts(&self) -> Vec<ContactParts> {
        self.contacts.store.read(|b| {
            b.contacts
                .iter()
                .map(|c| {
                    let parts = c
                        .parts
                        .iter()
                        .map(|p| (p.key.account.clone(), p.key.person.clone(), p.name.clone()))
                        .collect();
                    (c.id.clone(), c.name.clone(), parts)
                })
                .collect()
        })
    }

    /// The contact id of a writer, for the alarm mode.
    pub(super) fn contact_id_of(&self, account: &str, keys: &[String]) -> Option<String> {
        self.contacts
            .store
            .read(|b| b.contact_of(account, keys).map(|c| c.id.clone()))
    }

    /// The book changed: write it (off the caller's thread), and tell the interface.
    fn contacts_saved(self: &std::sync::Arc<Self>) {
        self.contacts.changed();
        let inner = self.clone();
        self.rt.spawn_blocking(move || {
            let _io = lock(&inner.io);
            inner.contacts.flush();
        });
        (self.on_change)();
    }

    pub(super) fn contacts_command(self: &std::sync::Arc<Self>, c: ContactsCommand) {
        let seeds = self.contact_seeds();
        let (changed, merged) = self.contacts.store.change(|b: &mut Book| match c {
            ContactsCommand::Merge { a, b: other } => {
                let ids = b
                    .contact(&a)
                    .map(|c| c.id.clone())
                    .into_iter()
                    .chain(b.contact(&other).map(|c| c.id.clone()))
                    .collect::<Vec<_>>();
                let id = b.merge(&a, &other, &seeds);
                (id.is_some(), id.map(|id| (id, ids)))
            }
            ContactsCommand::Unmerge { id, part } => (b.unmerge(&id, part).is_some(), None),
            ContactsCommand::SplitAll(id) => (b.split_all(&id), None),
            ContactsCommand::Keep(id) => (b.keep(&id, &seeds), None),
            ContactsCommand::Rename { id, name } => (b.rename(&id, &name, &seeds), None),
            ContactsCommand::SetNotes { id, notes } => (b.set_notes(&id, &notes, &seeds), None),
            ContactsCommand::SetAvatar { id, avatar } => (b.set_avatar(&id, &avatar, &seeds), None),
            ContactsCommand::Dismiss { a, b: other } => {
                let all = b.directory(&seeds);
                let find = |id: &str| all.iter().find(|e| e.id == id).cloned();
                match (find(&a), find(&other)) {
                    (Some(x), Some(y)) => (b.dismiss(&x, &y), None),
                    _ => (false, None),
                }
            }
            ContactsCommand::ClearDismissed => (b.clear_dismissed(), None),
        });
        if !changed {
            return;
        }
        // A contact that was an alarm contact stays one when it is merged into another.
        if let Some((id, ids)) = merged {
            self.alarm_contact_merged(&ids, &id);
        }
        self.alarm_prune_contacts();
        self.contacts_saved();
    }

    /// An account is gone: so are its identities in the book.
    pub(super) fn contacts_forget_account(self: &std::sync::Arc<Self>, key: &str) {
        if self.contacts.store.change(|b| b.forget_account(key)) {
            self.alarm_prune_contacts();
            self.alarm_forget_account(key);
            self.contacts_saved();
        } else {
            self.alarm_forget_account(key);
        }
    }

    /// The ids of the contacts that exist.
    pub(super) fn contact_ids(&self) -> Vec<String> {
        self.contacts
            .store
            .read(|b| b.contacts.iter().map(|c| c.id.clone()).collect())
    }
}
