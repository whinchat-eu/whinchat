//! The people the search can filter by: the writers the index knows, joined into one entry
//! where the contact book says they are one person (merging is the person's own decision, see
//! `docs/contacts-focus.md`). A person is named by account and stable key, never by text.

use serde_json::{Value, json};

use super::{Inner, State};
use crate::core::contacts::suggest::norm_name;

/// The most people one answer lists.
const MAX_LISTED: usize = 30;
/// How many writers of the index are looked at (the picker is for the active ones).
const MAX_ROWS: usize = 5_000;

impl Inner {
    /// The people for the picker as JSON: `[{"id","name","messages","merged","idents":
    /// [{"accountId","person","accountName","accountColor","accountAbbr"}]}]`. `query` is a
    /// part of a name (of the writer or of the contact), `accounts_json` a list of account ids
    /// that narrows the list (all when empty or invalid). `"[]"` without a cache.
    pub(super) fn search_who(&self, query: &str, accounts_json: &str) -> String {
        let Some(w) = &self.cache else {
            return "[]".into();
        };
        let accounts: Vec<String> = serde_json::from_str::<Vec<String>>(accounts_json)
            .unwrap_or_default()
            .into_iter()
            .take(256)
            .collect();
        let rows = w.cache.people(&accounts, "", MAX_ROWS);
        let briefs = self.read(State::account_briefs);
        let q = norm_name(query.trim());
        // The contact of a writer, and the keys of the whole contact.
        let book = self.contact_parts();
        let mut out: Vec<(usize, String, Value)> = Vec::new();
        let mut taken = vec![false; rows.len()];
        let ident = |account: &str, person: &str| {
            let (label, color, abbr) = briefs.get(account).cloned().unwrap_or_default();
            json!({"accountId": account, "person": person, "accountName": label,
                   "accountColor": color, "accountAbbr": abbr})
        };
        for (contact_id, name, parts) in &book {
            let mut idents: Vec<Value> = Vec::new();
            let mut messages = 0;
            for (i, r) in rows.iter().enumerate() {
                if parts
                    .iter()
                    .any(|(a, p, _)| *a == r.account && *p == r.person)
                {
                    taken[i] = true;
                    messages += r.messages;
                }
            }
            if messages == 0 {
                continue;
            }
            for (a, p, _) in parts {
                if briefs.contains_key(a) && !p.starts_with("dm:") {
                    idents.push(ident(a, p));
                }
            }
            let named = q.is_empty()
                || norm_name(name).contains(&q)
                || parts.iter().any(|(_, _, n)| norm_name(n).contains(&q))
                || rows.iter().any(|r| {
                    parts
                        .iter()
                        .any(|(a, p, _)| *a == r.account && *p == r.person)
                        && norm_name(&r.name).contains(&q)
                });
            if named && !idents.is_empty() {
                let id = format!("c:{contact_id}");
                out.push((
                    messages,
                    name.to_lowercase(),
                    json!({"id": id, "name": name, "messages": messages,
                           "merged": idents.len() > 1, "idents": idents}),
                ));
            }
        }
        for (i, r) in rows.iter().enumerate() {
            if taken[i] || !briefs.contains_key(&r.account) {
                continue;
            }
            if !q.is_empty() && !norm_name(&r.name).contains(&q) {
                continue;
            }
            out.push((
                r.messages,
                r.name.to_lowercase(),
                json!({"id": format!("{}|{}", r.account, r.person), "name": r.name,
                       "messages": r.messages, "merged": false,
                       "idents": [ident(&r.account, &r.person)]}),
            ));
        }
        out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        out.truncate(MAX_LISTED);
        Value::Array(out.into_iter().map(|(_, _, v)| v).collect()).to_string()
    }
}
