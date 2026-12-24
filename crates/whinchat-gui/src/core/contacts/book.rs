//! The contact book: one person of several accounts as one contact, by the person's choice.
//!
//! The book holds only what the person did: which identities of which accounts belong together,
//! a name, notes and a colour for the contact, and the pairs they said are *not* the same
//! person. Nothing is ever merged by itself; a suggestion (see `suggest`) is only a hint. The
//! list the interface shows (`directory`) is the book plus the identities the accounts
//! currently show (`Seed`s), each of which is a contact of its own until it is merged.
//!
//! A merge keeps what each part had (its name and notes), so the unmerge gives every
//! identity back as it was. The book is stored sealed (see `sealed`) and never leaves this
//! device: it is not part of the settings export.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::{Value, json};

pub const VERSION: u64 = 1;
pub const MAX_CONTACTS: usize = 5_000;
pub const MAX_PARTS: usize = 10_000;
pub const MAX_DISMISSED: usize = 5_000;
pub const MAX_NAME_CHARS: usize = 128;
pub const MAX_NOTES_CHARS: usize = 4_096;
const MAX_FIELD_CHARS: usize = 256;
/// The most identities of the accounts that are listed (a bound for the interface).
pub const MAX_SEEDS: usize = 3_000;
/// The colours of the avatar a person can choose; `""` is the colour of the account.
pub const AVATARS: &[&str] = &[
    "", "blue", "green", "orange", "pink", "purple", "teal", "red", "gray",
];

/// An identity: one person of one account (`person` is the backend's id, `dm:<conversation>` for
/// a direct chat, or `name:<lower case name>` for a writer without an id).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IdKey {
    pub account: String,
    pub person: String,
}

impl IdKey {
    pub fn new(account: &str, person: &str) -> Self {
        Self {
            account: account.into(),
            person: person.into(),
        }
    }

    /// The id of the implicit entry of an identity that is in no contact.
    pub fn entry_id(&self) -> String {
        format!("i:{}|{}", self.account, self.person)
    }

    pub fn from_entry_id(id: &str) -> Option<Self> {
        let (account, person) = id.strip_prefix("i:")?.split_once('|')?;
        (!account.is_empty() && !person.is_empty()).then(|| Self::new(account, person))
    }
}

/// The keys under which a writer is known in an account: the id (when the service gives one),
/// the name, and the direct chat the message came in.
pub fn person_keys(
    sender_id: Option<&str>,
    sender_name: &str,
    direct_conversation: Option<&str>,
) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(id) = sender_id.filter(|i| !i.is_empty()) {
        keys.push(id.to_string());
    }
    let name = sender_name.trim().to_lowercase();
    if !name.is_empty() {
        keys.push(format!("name:{name}"));
    }
    if let Some(c) = direct_conversation.filter(|c| !c.is_empty()) {
        keys.push(format!("dm:{c}"));
    }
    keys
}

/// What an account currently shows of a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seed {
    pub key: IdKey,
    pub name: String,
    /// An address or a number the backend exposes, `None` when it does not.
    pub detail: Option<String>,
    /// The conversations to open for this person: `(id, title)`.
    pub convs: Vec<(String, String)>,
}

/// One identity of a contact, as it was when it was merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub key: IdKey,
    pub name: String,
    pub detail: Option<String>,
    /// The notes this part had before it was merged (given back by an unmerge).
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub id: String,
    pub name: String,
    pub notes: String,
    pub avatar: String,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Book {
    pub contacts: Vec<Contact>,
    /// Pairs of identities the person said are not the same person; each pair is ordered.
    dismissed: BTreeSet<(IdKey, IdKey)>,
    /// Changed since it was last written.
    pub dirty: bool,
}

/// An identity as the interface lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ident {
    pub key: IdKey,
    pub name: String,
    pub detail: Option<String>,
    pub convs: Vec<(String, String)>,
    /// The account shows this person now.
    pub live: bool,
}

/// A line of the contact list: a contact of the book, or an identity that is still alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub notes: String,
    pub avatar: String,
    /// The entry is a contact of the book (it has a name and notes of its own).
    pub saved: bool,
    pub idents: Vec<Ident>,
}

fn clean(text: &str, max: usize, keep_newlines: bool) -> String {
    text.chars()
        .filter(|c| !c.is_control() || (keep_newlines && *c == '\n'))
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

fn ordered(a: &IdKey, b: &IdKey) -> (IdKey, IdKey) {
    if a <= b {
        (a.clone(), b.clone())
    } else {
        (b.clone(), a.clone())
    }
}

fn join_notes<'a>(notes: impl Iterator<Item = &'a str>) -> String {
    let all: Vec<&str> = notes.filter(|n| !n.is_empty()).collect();
    clean(&all.join("\n\n"), MAX_NOTES_CHARS, true)
}

impl Contact {
    fn all_notes(&self) -> String {
        join_notes(self.parts.iter().map(|p| p.notes.as_str()))
    }

    fn entry(&self, seeds: &BTreeMap<&IdKey, &Seed>) -> Entry {
        Entry {
            id: self.id.clone(),
            name: self.name.clone(),
            notes: self.notes.clone(),
            avatar: self.avatar.clone(),
            saved: true,
            idents: self
                .parts
                .iter()
                .map(|p| {
                    let live = seeds.get(&p.key);
                    Ident {
                        key: p.key.clone(),
                        name: live.map_or_else(|| p.name.clone(), |s| s.name.clone()),
                        detail: live
                            .and_then(|s| s.detail.clone())
                            .or_else(|| p.detail.clone()),
                        convs: live.map_or_default(|s| s.convs.clone()),
                        live: live.is_some(),
                    }
                })
                .collect(),
        }
    }
}

impl Book {
    pub fn is_empty(&self) -> bool {
        self.contacts.is_empty() && self.dismissed.is_empty()
    }

    fn touch(&mut self) -> bool {
        self.dirty = true;
        true
    }

    pub fn contact(&self, id: &str) -> Option<&Contact> {
        self.contacts.iter().find(|c| c.id == id)
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.contacts.iter().position(|c| c.id == id)
    }

    /// The contact that holds any of these keys of an account.
    pub fn contact_of(&self, account: &str, keys: &[String]) -> Option<&Contact> {
        self.contacts.iter().find(|c| {
            c.parts
                .iter()
                .any(|p| p.key.account == account && keys.contains(&p.key.person))
        })
    }

    fn parts_total(&self) -> usize {
        self.contacts.iter().map(|c| c.parts.len()).sum()
    }

    /// The list of the interface: the contacts of the book with what the accounts show now, then
    /// the identities that are alone. Sorted by name, without case.
    pub fn directory(&self, seeds: &[Seed]) -> Vec<Entry> {
        let by_key: BTreeMap<&IdKey, &Seed> = seeds.iter().map(|s| (&s.key, s)).collect();
        let mut out: Vec<Entry> = self.contacts.iter().map(|c| c.entry(&by_key)).collect();
        let held: HashSet<&IdKey> = self
            .contacts
            .iter()
            .flat_map(|c| c.parts.iter().map(|p| &p.key))
            .collect();
        for s in seeds
            .iter()
            .filter(|s| !held.contains(&s.key))
            .take(MAX_SEEDS)
        {
            out.push(Entry {
                id: s.key.entry_id(),
                name: s.name.clone(),
                notes: String::new(),
                avatar: String::new(),
                saved: false,
                idents: vec![Ident {
                    key: s.key.clone(),
                    name: s.name.clone(),
                    detail: s.detail.clone(),
                    convs: s.convs.clone(),
                    live: true,
                }],
            });
        }
        out.sort_by_cached_key(|e| (e.name.to_lowercase(), e.id.clone()));
        out
    }

    /// The contact an entry id means; an implicit entry becomes a contact of the book.
    fn resolve(&mut self, entry_id: &str, seeds: &[Seed]) -> Option<usize> {
        if let Some(i) = self.position(entry_id) {
            return Some(i);
        }
        let key = IdKey::from_entry_id(entry_id)?;
        // A key the stored form would not give back (too long, control characters, spaces at
        // the ends) would leave the contact on a ghost identity after the next start.
        let stable = |t: &str| clean(t, MAX_FIELD_CHARS, false) == t;
        if !stable(&key.account) || !stable(&key.person) {
            return None;
        }
        // A stale id of an identity that has joined a contact since means that contact.
        if let Some(i) = self
            .contacts
            .iter()
            .position(|c| c.parts.iter().any(|p| p.key == key))
        {
            return Some(i);
        }
        if self.contacts.len() >= MAX_CONTACTS || self.parts_total() >= MAX_PARTS {
            return None;
        }
        let seed = seeds.iter().find(|s| s.key == key)?;
        let part = Part {
            key,
            name: clean(&seed.name, MAX_NAME_CHARS, false),
            detail: seed
                .detail
                .as_deref()
                .map(|d| clean(d, MAX_FIELD_CHARS, false))
                .filter(|d| !d.is_empty()),
            notes: String::new(),
        };
        let id = self.fresh_id();
        self.contacts.push(Contact {
            id,
            name: part.name.clone(),
            notes: String::new(),
            avatar: String::new(),
            parts: vec![part],
        });
        Some(self.contacts.len() - 1)
    }

    fn fresh_id(&self) -> String {
        let mut n = self.contacts.len() as u64 + 1;
        loop {
            let id = format!("c-{n:x}");
            if self.position(&id).is_none() {
                return id;
            }
            n += 1;
        }
    }

    /// Merges two entries into one contact, named after the first. Returns the id of the
    /// contact, or `None` when nothing was merged (the same entry, an unknown one, or the
    /// book is full).
    pub fn merge(&mut self, a: &str, b: &str, seeds: &[Seed]) -> Option<String> {
        if a == b {
            return None;
        }
        // Both must exist before anything is created.
        let known = |this: &Self, id: &str| {
            this.position(id).is_some()
                || IdKey::from_entry_id(id).is_some_and(|k| seeds.iter().any(|s| s.key == k))
        };
        if !known(self, a) || !known(self, b) {
            return None;
        }
        let before = self.contacts.clone();
        let (Some(ia), Some(ib)) = (self.resolve(a, seeds), self.resolve(b, seeds)) else {
            self.contacts = before;
            return None;
        };
        if ia == ib {
            self.contacts = before;
            return None;
        }
        let other = self.contacts[ib].clone();
        let mine = &mut self.contacts[ia];
        mine.notes = join_notes([mine.notes.as_str(), other.notes.as_str()].into_iter());
        if mine.avatar.is_empty() {
            mine.avatar = other.avatar;
        }
        mine.parts.extend(other.parts);
        let id = mine.id.clone();
        let keys: HashSet<IdKey> = mine.parts.iter().map(|p| p.key.clone()).collect();
        self.contacts.remove(ib);
        // The merged identities are not "not the same person" any more.
        self.dismissed
            .retain(|(a, b)| !(keys.contains(a) && keys.contains(b)));
        self.touch();
        Some(id)
    }

    /// Takes part `index` out of a contact as a contact of its own, with the name and notes it
    /// had before the merge. Returns the id of the new contact.
    pub fn unmerge(&mut self, id: &str, index: usize) -> Option<String> {
        let i = self.position(id)?;
        if self.contacts[i].parts.len() < 2 || index >= self.contacts[i].parts.len() {
            return None;
        }
        let new_id = self.fresh_id();
        let c = &mut self.contacts[i];
        let was_joined = c.notes == c.all_notes();
        let part = c.parts.remove(index);
        if was_joined {
            c.notes = c.all_notes();
        }
        if c.name == part.name
            && let Some(first) = c.parts.first()
            && first.name != part.name
        {
            c.name = first.name.clone();
        }
        let split = Contact {
            id: new_id.clone(),
            name: part.name.clone(),
            notes: part.notes.clone(),
            avatar: String::new(),
            parts: vec![part],
        };
        self.contacts.push(split);
        self.touch();
        Some(new_id)
    }

    /// Gives every identity of a contact back as it was. A contact the person never named or
    /// wrote notes on is dropped (the identity is listed again by itself).
    pub fn split_all(&mut self, id: &str) -> bool {
        let Some(i) = self.position(id) else {
            return false;
        };
        let c = self.contacts.remove(i);
        let one = c.parts.len() == 1;
        let mut avatar = c.avatar.clone();
        for part in c.parts {
            if one
                && part.notes.is_empty()
                && part.name == c.name
                && c.notes.is_empty()
                && avatar.is_empty()
            {
                continue;
            }
            let id = self.fresh_id();
            self.contacts.push(Contact {
                id,
                name: part.name.clone(),
                notes: part.notes.clone(),
                // The colour stays with the first identity.
                avatar: std::mem::take(&mut avatar),
                parts: vec![part],
            });
        }
        self.touch()
    }

    /// Makes a lone identity a contact of the book (it can then be named, merged and used for the
    /// alarm). `false` when it is one already.
    pub fn keep(&mut self, entry_id: &str, seeds: &[Seed]) -> bool {
        let made = self.contacts.len();
        self.resolve(entry_id, seeds).is_some() && self.contacts.len() != made && self.touch()
    }

    pub fn rename(&mut self, entry_id: &str, name: &str, seeds: &[Seed]) -> bool {
        let name = clean(name, MAX_NAME_CHARS, false);
        if name.is_empty() {
            return false;
        }
        let made = self.contacts.len();
        let Some(i) = self.resolve(entry_id, seeds) else {
            return false;
        };
        let created = self.contacts.len() != made;
        let c = &mut self.contacts[i];
        if c.name == name {
            return created && self.touch();
        }
        if c.parts.len() == 1 {
            c.parts[0].name = name.clone();
        }
        c.name = name;
        self.touch()
    }

    pub fn set_notes(&mut self, entry_id: &str, notes: &str, seeds: &[Seed]) -> bool {
        let notes = clean(notes, MAX_NOTES_CHARS, true);
        let made = self.contacts.len();
        let Some(i) = self.resolve(entry_id, seeds) else {
            return false;
        };
        let created = self.contacts.len() != made;
        let c = &mut self.contacts[i];
        if c.notes == notes {
            return created && self.touch();
        }
        if c.parts.len() == 1 {
            c.parts[0].notes = notes.clone();
        }
        c.notes = notes;
        self.touch()
    }

    pub fn set_avatar(&mut self, entry_id: &str, avatar: &str, seeds: &[Seed]) -> bool {
        if !AVATARS.contains(&avatar) {
            return false;
        }
        let made = self.contacts.len();
        let Some(i) = self.resolve(entry_id, seeds) else {
            return false;
        };
        if self.contacts[i].avatar == avatar {
            return self.contacts.len() != made && self.touch();
        }
        self.contacts[i].avatar = avatar.to_string();
        self.touch()
    }

    /// The person says two entries are not the same person: no suggestion for them again.
    pub fn dismiss(&mut self, a: &Entry, b: &Entry) -> bool {
        let before = self.dismissed.len();
        for x in &a.idents {
            for y in &b.idents {
                if self.dismissed.len() < MAX_DISMISSED && x.key != y.key {
                    self.dismissed.insert(ordered(&x.key, &y.key));
                }
            }
        }
        self.dismissed.len() != before && self.touch()
    }

    /// Whether any identity of `a` was dismissed against any of `b`.
    pub fn is_dismissed(&self, a: &Entry, b: &Entry) -> bool {
        !self.dismissed.is_empty()
            && a.idents.iter().any(|x| {
                b.idents
                    .iter()
                    .any(|y| self.dismissed.contains(&ordered(&x.key, &y.key)))
            })
    }

    /// Forgets every "not the same person"; the suggestions come back.
    pub fn clear_dismissed(&mut self) -> bool {
        let had = !self.dismissed.is_empty();
        self.dismissed.clear();
        had && self.touch()
    }

    pub fn dismissed_count(&self) -> usize {
        self.dismissed.len()
    }

    /// The account is gone: so are its identities.
    pub fn forget_account(&mut self, account: &str) -> bool {
        let before = (self.contacts.clone(), self.dismissed.len());
        for c in &mut self.contacts {
            c.parts.retain(|p| p.key.account != account);
        }
        self.contacts.retain(|c| !c.parts.is_empty());
        self.dismissed
            .retain(|(a, b)| a.account != account && b.account != account);
        let changed = before.0 != self.contacts || before.1 != self.dismissed.len();
        changed && self.touch()
    }

    /// Reads the stored form; `None` when it is not a book of this version. What is wrong in
    /// it is dropped: an identity is in one contact only, the limits hold.
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        let v: Value = serde_json::from_slice(bytes).ok()?;
        if v.get("v").and_then(Value::as_u64) != Some(VERSION) {
            return None;
        }
        let text = |x: &Value, k: &str, max: usize| {
            clean(
                x.get(k).and_then(Value::as_str).unwrap_or_default(),
                max,
                k == "notes",
            )
        };
        let mut book = Self::default();
        let mut seen: HashSet<IdKey> = HashSet::new();
        for c in v
            .get("contacts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if book.contacts.len() >= MAX_CONTACTS {
                break;
            }
            let mut parts: Vec<Part> = Vec::new();
            for p in c
                .get("parts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let key = IdKey::new(
                    &text(p, "account", MAX_FIELD_CHARS),
                    &text(p, "person", MAX_FIELD_CHARS),
                );
                if key.account.is_empty()
                    || key.person.is_empty()
                    || seen.contains(&key)
                    || parts.iter().any(|x| x.key == key)
                    || seen.len() + parts.len() >= MAX_PARTS
                {
                    continue;
                }
                let detail = Some(text(p, "detail", MAX_FIELD_CHARS)).filter(|d| !d.is_empty());
                parts.push(Part {
                    key,
                    name: text(p, "name", MAX_NAME_CHARS),
                    detail,
                    notes: text(p, "notes", MAX_NOTES_CHARS),
                });
            }
            let id = text(c, "id", 32);
            if parts.is_empty() || id.is_empty() || book.position(&id).is_some() {
                continue;
            }
            seen.extend(parts.iter().map(|p| p.key.clone()));
            let avatar = text(c, "avatar", 16);
            book.contacts.push(Contact {
                name: Some(text(c, "name", MAX_NAME_CHARS))
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| parts[0].name.clone()),
                notes: text(c, "notes", MAX_NOTES_CHARS),
                avatar: if AVATARS.contains(&avatar.as_str()) {
                    avatar
                } else {
                    String::new()
                },
                id,
                parts,
            });
        }
        for d in v
            .get("dismissed")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some([a1, p1, a2, p2]) = d.as_array().map(|a| {
                let s = |i: usize| {
                    clean(
                        a.get(i).and_then(Value::as_str).unwrap_or_default(),
                        MAX_FIELD_CHARS,
                        false,
                    )
                };
                [s(0), s(1), s(2), s(3)]
            }) else {
                continue;
            };
            let (x, y) = (IdKey::new(&a1, &p1), IdKey::new(&a2, &p2));
            if !a1.is_empty()
                && !p1.is_empty()
                && !a2.is_empty()
                && !p2.is_empty()
                && x != y
                && book.dismissed.len() < MAX_DISMISSED
            {
                book.dismissed.insert(ordered(&x, &y));
            }
        }
        Some(book)
    }

    pub fn to_vec(&self) -> Vec<u8> {
        let contacts: Vec<Value> = self
            .contacts
            .iter()
            .map(|c| {
                json!({
                    "id": c.id, "name": c.name, "notes": c.notes, "avatar": c.avatar,
                    "parts": c.parts.iter().map(|p| json!({
                        "account": p.key.account, "person": p.key.person, "name": p.name,
                        "detail": p.detail, "notes": p.notes,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        let dismissed: Vec<Value> = self
            .dismissed
            .iter()
            .map(|(a, b)| json!([a.account, a.person, b.account, b.person]))
            .collect();
        serde_json::to_vec(&json!({"v": VERSION, "contacts": contacts, "dismissed": dismissed}))
            .unwrap_or_default()
    }
}
