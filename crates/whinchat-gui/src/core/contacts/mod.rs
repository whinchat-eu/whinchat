//! The unified contacts: the people of all accounts as one list, linked by hand.
//!
//! `book` is the data and every change of it, `suggest` finds entries that may be one person
//! (a hint, never applied), `sealed` keeps the book encrypted on this device. See
//! `docs/contacts-focus.md`.

pub mod book;
pub mod sealed;
pub mod suggest;

#[cfg(test)]
mod tests;

use serde_json::{Value, json};

use std::collections::BTreeMap;

use book::{Book, Entry, Seed};

/// How the interface draws an account: its label, colour and abbreviation, by account id.
pub type Briefs = BTreeMap<String, (String, String, String)>;

/// At most this many hits of a search.
pub const MAX_FOUND: usize = 8;

fn entry_json(e: &Entry, briefs: &Briefs) -> Value {
    json!({
        "id": e.id, "name": e.name, "notes": e.notes, "avatar": e.avatar,
        "saved": e.saved, "merged": e.idents.len() > 1,
        "idents": e.idents.iter().map(|i| json!({
            "account": i.key.account, "person": i.key.person, "name": i.name,
            "accountLabel": briefs.get(&i.key.account).map(|b| b.0.as_str()),
            "accountColor": briefs.get(&i.key.account).map(|b| b.1.as_str()),
            "accountAbbr": briefs.get(&i.key.account).map(|b| b.2.as_str()),
            "detail": i.detail, "live": i.live,
            "convs": i.convs.iter().map(|(id, title)| json!({"id": id, "title": title})).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

/// What the interface shows: `{"status","dismissed","entries","suggestions"}`.
pub fn view_json(book: &Book, seeds: &[Seed], briefs: &Briefs, status: &str) -> String {
    let entries = book.directory(seeds);
    let suggestions = suggest::suggestions(&entries, book);
    json!({
        "status": status,
        "dismissed": book.dismissed_count(),
        "entries": entries.iter().map(|e| entry_json(e, briefs)).collect::<Vec<_>>(),
        "suggestions": suggestions.iter()
            .map(|s| json!({"a": s.a, "b": s.b, "why": s.why.name()}))
            .collect::<Vec<_>>(),
    })
    .to_string()
}

/// The entries whose name (or the name of one identity) holds `query`, without case; the
/// contacts of the book first.
pub fn find<'a>(entries: &'a [Entry], query: &str) -> Vec<&'a Entry> {
    let q = suggest::norm_name(query);
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<&Entry> = entries
        .iter()
        .filter(|e| {
            suggest::norm_name(&e.name).contains(&q)
                || e.idents
                    .iter()
                    .any(|i| suggest::norm_name(&i.name).contains(&q))
        })
        .collect();
    hits.sort_by_key(|e| !e.saved);
    hits.truncate(MAX_FOUND);
    hits
}

/// One entry as the JSON the interface shows (the contact card).
pub fn card_json(e: &Entry, briefs: &Briefs) -> String {
    entry_json(e, briefs).to_string()
}
