//! The search index and the message store in memory.
//!
//! Nothing here is ever written to a disk: it is built from the decrypted
//! records of the cache and lives in RAM only. It holds the messages (for
//! offline reading and for snippets) and an inverted index over their words.
//! Words are folded (`text.rs`); every query word matches as a prefix; several
//! words must all match; `"a phrase in quotes"` must match as a sequence.
//! Ranking mixes how exact the words match with how recent the message is.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::filters::{self, AttachKind, PersonRow, Who};
use super::record::CachedMsg;
use super::text::{self, Tok};

/// The most index terms one prefix expands to.
const MAX_EXPANSION: usize = 256;
/// The most words (or phrases) of a query that count.
const MAX_QUERY_TERMS: usize = 8;
/// Characters of a snippet before and after the first match.
const SNIPPET_BEFORE: usize = 40;
const SNIPPET_AFTER: usize = 100;

/// What a person reads of a stored message: its source syntax (`**bold**`, `\_`) would
/// split words and break phrases for the search.
fn plain(text: &str) -> String {
    crate::core::markdown::strip(text)
}

struct Doc {
    conv: u32,
    msg: CachedMsg,
}

/// What the memory holds is bounded in bytes too, not only in messages: one message may be 64 KiB.
pub const DEFAULT_MAX_BYTES: usize = 256 * 1024 * 1024;

/// What a message costs in memory, roughly: its strings, about as many bytes again for the words
/// of the index, and the bookkeeping.
fn cost(m: &CachedMsg) -> usize {
    200 + m.id.len()
        + m.conv.len()
        + m.sender.len()
        + 2 * m.text.len()
        + m.attachments.iter().map(String::len).sum::<usize>()
}

impl Drop for Doc {
    /// The text of a removed message does not stay behind in freed memory.
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.msg.text.zeroize();
        self.msg.sender.zeroize();
        self.msg.sender_id.zeroize();
        self.msg.id.zeroize();
        self.msg.conv.zeroize();
        self.msg.attachments.iter_mut().for_each(Zeroize::zeroize);
    }
}

/// The filters of a search. Empty or `None` means no restriction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filters {
    /// Only these accounts (account keys).
    pub accounts: Vec<String>,
    /// Only this conversation: account key and conversation id.
    pub conversation: Option<(String, String)>,
    /// Only messages whose sender contains this text (folded).
    pub sender: String,
    /// Only messages written by these people (account and key, see `filters.rs`). A list
    /// that names nobody the index knows matches nothing.
    pub people: Vec<Who>,
    /// Both ends count; a start after the end matches nothing.
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub has_attachment: bool,
    /// Only messages with an attached file of this kind.
    pub attachment: Option<AttachKind>,
}

/// What the index knows of one writer of one account.
struct PersonStat {
    name: String,
    /// The time of the message the name comes from.
    named_at: i64,
    messages: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub account: String,
    pub conversation: String,
    pub message: String,
    pub sender: String,
    pub sent_ms: i64,
    pub from_me: bool,
    /// The text around the first match: escaped, matches in `<b>`, for `Text.StyledText`.
    pub snippet: String,
    pub score: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub hits: Vec<Hit>,
    /// Messages that matched in all, also those beyond the limit.
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum QTerm {
    Word(String),
    Phrase(Vec<String>),
}

fn parse_query(query: &str) -> Vec<QTerm> {
    let mut terms = Vec::new();
    for (i, part) in query.split('"').enumerate() {
        let words: Vec<String> = text::tokens(part).into_iter().map(|t| t.norm).collect();
        if i % 2 == 1 && words.len() > 1 {
            terms.push(QTerm::Phrase(words));
        } else {
            terms.extend(words.into_iter().map(QTerm::Word));
        }
    }
    terms.truncate(MAX_QUERY_TERMS);
    terms
}

/// Whether the messages with their folded tokens contain the words in a row; the last
/// may be a prefix.
fn has_phrase(toks: &[Tok], words: &[String]) -> bool {
    let n = words.len();
    toks.windows(n).any(|w| {
        w.iter().zip(words).enumerate().all(|(i, (t, q))| {
            if i + 1 == n {
                t.norm.starts_with(q.as_str())
            } else {
                t.norm == *q
            }
        })
    })
}

fn escape_into(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' | '\r' | '\t' => out.push(' '),
            c => out.push(c),
        }
    }
}

/// The text around the first matching word, with the matches in `<b>`.
fn snippet(text: &str, toks: &[Tok], words: &[&str]) -> String {
    let matches = |t: &Tok| words.iter().any(|w| t.norm.starts_with(w));
    let Some(first) = toks.iter().find(|t| matches(t)) else {
        let end = text
            .char_indices()
            .nth(SNIPPET_AFTER)
            .map_or(text.len(), |(i, _)| i);
        let mut out = String::new();
        escape_into(&mut out, &text[..end]);
        if end < text.len() {
            out.push('…');
        }
        return out;
    };
    let back = text[..first.start]
        .char_indices()
        .rev()
        .nth(SNIPPET_BEFORE - 1)
        .map_or(0, |(i, _)| i);
    let end = text[first.start..]
        .char_indices()
        .nth(SNIPPET_AFTER)
        .map_or(text.len(), |(i, _)| first.start + i);
    let mut out = String::new();
    if back > 0 {
        out.push('…');
    }
    let mut at = back;
    for t in toks
        .iter()
        .filter(|t| t.start >= back && t.end <= end && matches(t))
    {
        escape_into(&mut out, &text[at..t.start]);
        out.push_str("<b>");
        escape_into(&mut out, &text[t.start..t.end]);
        out.push_str("</b>");
        at = t.end;
    }
    escape_into(&mut out, &text[at..end]);
    if end < text.len() {
        out.push('…');
    }
    out
}

pub struct Index {
    accounts: Vec<String>,
    account_ids: HashMap<String, u16>,
    convs: Vec<(u16, String)>,
    conv_ids: HashMap<(u16, String), u32>,
    docs: Vec<Option<Box<Doc>>>,
    lookup: HashMap<(u32, String), u32>,
    postings: BTreeMap<String, Vec<u32>>,
    by_time: BTreeSet<(i64, u32)>,
    by_conv: HashMap<u32, BTreeSet<(i64, u32)>>,
    /// The writers, by account and key: for the person picker of the search.
    people: HashMap<(u16, String), PersonStat>,
    live: usize,
    /// The estimated bytes of the messages held (`cost`).
    bytes: usize,
    max_bytes: usize,
    /// Removed documents whose numbers may still be in the posting lists.
    stale: usize,
    max_docs: usize,
}

impl Drop for Index {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        // The words are in plain text; the documents wipe themselves (`Doc`).
        for (mut word, _) in std::mem::take(&mut self.postings) {
            word.zeroize();
        }
        for ((_, mut id), _) in std::mem::take(&mut self.lookup) {
            id.zeroize();
        }
        for ((_, mut key), mut stat) in std::mem::take(&mut self.people) {
            key.zeroize();
            stat.name.zeroize();
        }
    }
}

/// The document lists of one query term: (all that match, those that match exactly).
type TermLists<'a> = Vec<(Cow<'a, [u32]>, &'a [u32])>;

/// What `upsert` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Added,
    Replaced,
    Unchanged,
}

impl Index {
    #[allow(dead_code)] // used by `Cache::forget_memory`, which the panic lock calls
    pub fn max_docs(&self) -> usize {
        self.max_docs
    }

    pub fn new(max_docs: usize) -> Self {
        Self {
            accounts: Vec::new(),
            account_ids: HashMap::new(),
            convs: Vec::new(),
            conv_ids: HashMap::new(),
            docs: Vec::new(),
            lookup: HashMap::new(),
            postings: BTreeMap::new(),
            by_time: BTreeSet::new(),
            by_conv: HashMap::new(),
            people: HashMap::new(),
            live: 0,
            bytes: 0,
            max_bytes: DEFAULT_MAX_BYTES,
            stale: 0,
            max_docs: max_docs.max(1),
        }
    }

    /// Another bound of bytes (tests).
    #[cfg(test)]
    pub fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes.max(1);
        self
    }

    /// The estimated bytes of the messages held.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Overwrites the texts of all messages held (before the index is dropped).
    pub fn scrub(&mut self) {
        use zeroize::Zeroize;
        for doc in self.docs.iter_mut().flatten() {
            doc.msg.text.zeroize();
            doc.msg.sender.zeroize();
            doc.msg.attachments.iter_mut().for_each(Zeroize::zeroize);
        }
    }

    /// The messages held.
    pub fn live(&self) -> usize {
        self.live
    }

    fn account_idx(&mut self, account: &str) -> u16 {
        if let Some(i) = self.account_ids.get(account) {
            return *i;
        }
        let i = u16::try_from(self.accounts.len()).unwrap_or(u16::MAX);
        self.accounts.push(account.to_string());
        self.account_ids.insert(account.to_string(), i);
        i
    }

    fn conv_idx(&mut self, account: u16, conv: &str) -> u32 {
        if let Some(i) = self.conv_ids.get(&(account, conv.to_string())) {
            return *i;
        }
        let i = u32::try_from(self.convs.len()).unwrap_or(u32::MAX);
        self.convs.push((account, conv.to_string()));
        self.conv_ids.insert((account, conv.to_string()), i);
        i
    }

    fn find_conv(&self, account: &str, conv: &str) -> Option<u32> {
        let a = *self.account_ids.get(account)?;
        self.conv_ids.get(&(a, conv.to_string())).copied()
    }

    fn doc(&self, id: u32) -> Option<&Doc> {
        self.docs.get(id as usize)?.as_deref()
    }

    /// Adds a message or replaces the one with the same id.
    pub fn upsert(&mut self, account: &str, msg: &CachedMsg) -> Change {
        let a = self.account_idx(account);
        let c = self.conv_idx(a, &msg.conv);
        let mut change = Change::Added;
        if let Some(&old) = self.lookup.get(&(c, msg.id.clone())) {
            if self.doc(old).is_some_and(|d| d.msg.same_content(msg)) {
                return Change::Unchanged;
            }
            self.remove_doc(old);
            change = Change::Replaced;
        }
        let did = u32::try_from(self.docs.len()).expect("fewer than 4 billion messages");
        let mut words: Vec<String> = text::tokens(&plain(&msg.text))
            .into_iter()
            .map(|t| t.norm)
            .collect();
        words.extend(
            msg.attachments
                .iter()
                .flat_map(|n| text::tokens(n))
                .map(|t| t.norm),
        );
        words.sort_unstable();
        words.dedup();
        for w in words {
            self.postings.entry(w).or_default().push(did);
        }
        let time = msg.time();
        let stat = self
            .people
            .entry((
                a,
                filters::person_key(msg.sender_id.as_deref(), &msg.sender),
            ))
            .or_insert_with(|| PersonStat {
                name: msg.sender.clone(),
                named_at: i64::MIN,
                messages: 0,
            });
        stat.messages += 1;
        if time >= stat.named_at {
            stat.named_at = time;
            stat.name.clone_from(&msg.sender);
        }
        self.by_time.insert((time, did));
        self.by_conv.entry(c).or_default().insert((time, did));
        self.lookup.insert((c, msg.id.clone()), did);
        self.docs.push(Some(Box::new(Doc {
            conv: c,
            msg: msg.clone(),
        })));
        self.live += 1;
        self.bytes += cost(msg);
        change
    }

    fn remove_doc(&mut self, did: u32) -> Option<Box<Doc>> {
        let doc = self.docs.get_mut(did as usize)?.take()?;
        let time = doc.msg.time();
        self.by_time.remove(&(time, did));
        if let Some(set) = self.by_conv.get_mut(&doc.conv) {
            set.remove(&(time, did));
        }
        self.lookup.remove(&(doc.conv, doc.msg.id.clone()));
        let who = (
            self.convs[doc.conv as usize].0,
            filters::person_key(doc.msg.sender_id.as_deref(), &doc.msg.sender),
        );
        if let Some(stat) = self.people.get_mut(&who) {
            stat.messages = stat.messages.saturating_sub(1);
            if stat.messages == 0 {
                self.people.remove(&who);
            }
        }
        self.live -= 1;
        self.bytes = self.bytes.saturating_sub(cost(&doc.msg));
        self.stale += 1;
        if self.stale >= 1024 && self.stale > self.live / 2 {
            self.vacuum();
        }
        Some(doc)
    }

    /// Drops the numbers of removed messages from the posting lists.
    pub fn vacuum(&mut self) {
        let docs = &self.docs;
        self.postings.retain(|_, list| {
            list.retain(|d| docs[*d as usize].is_some());
            !list.is_empty()
        });
        self.stale = 0;
    }

    /// Removes one message; whether it was there.
    pub fn remove(&mut self, account: &str, conv: &str, id: &str) -> bool {
        let Some(c) = self.find_conv(account, conv) else {
            return false;
        };
        let Some(&did) = self.lookup.get(&(c, id.to_string())) else {
            return false;
        };
        self.remove_doc(did).is_some()
    }

    fn conv_docs(&self, account: &str) -> Vec<(u32, Vec<u32>)> {
        let Some(&a) = self.account_ids.get(account) else {
            return Vec::new();
        };
        self.convs
            .iter()
            .enumerate()
            .filter(|(_, (acc, _))| *acc == a)
            .filter_map(|(c, _)| {
                let c = c as u32;
                self.by_conv
                    .get(&c)
                    .map(|s| (c, s.iter().map(|(_, d)| *d).collect()))
            })
            .collect()
    }

    /// Removes every message of a conversation; how many.
    pub fn remove_conversation(&mut self, account: &str, conv: &str) -> usize {
        let Some(c) = self.find_conv(account, conv) else {
            return 0;
        };
        let ids: Vec<u32> = self
            .by_conv
            .get(&c)
            .map_or_else(Vec::new, |s| s.iter().map(|(_, d)| *d).collect());
        ids.into_iter()
            .filter(|d| self.remove_doc(*d).is_some())
            .count()
    }

    /// Removes every message of an account; how many.
    pub fn remove_account(&mut self, account: &str) -> usize {
        let ids: Vec<u32> = self
            .conv_docs(account)
            .into_iter()
            .flat_map(|(_, d)| d)
            .collect();
        ids.into_iter()
            .filter(|d| self.remove_doc(*d).is_some())
            .count()
    }

    /// Removes the messages of an account that are older than `cutoff_ms`; how many.
    pub fn prune_before(&mut self, account: &str, cutoff_ms: i64) -> usize {
        let mut n = 0;
        for (c, _) in self.conv_docs(account) {
            let old: Vec<u32> = self.by_conv.get(&c).map_or_else(Vec::new, |s| {
                s.range(..(cutoff_ms, 0)).map(|(_, d)| *d).collect()
            });
            n += old
                .into_iter()
                .filter(|d| self.remove_doc(*d).is_some())
                .count();
        }
        n
    }

    /// Keeps the number of messages and their bytes within the bounds by dropping the oldest
    /// ones (to 90 % of them, so it does not run at every message). Returns, per
    /// account, the time before which everything was dropped and how many messages went.
    pub fn enforce_bound(&mut self) -> Vec<(String, i64, usize)> {
        if self.live <= self.max_docs && self.bytes <= self.max_bytes {
            return Vec::new();
        }
        let target = self.max_docs - self.max_docs / 10;
        let target_bytes = self.max_bytes - self.max_bytes / 10;
        let mut cutoffs: BTreeMap<u16, (i64, usize)> = BTreeMap::new();
        let mut last_time = i64::MIN;
        while let Some(&(time, did)) = self.by_time.first() {
            if self.live <= target && self.bytes <= target_bytes && time != last_time {
                break;
            }
            last_time = time;
            if let Some(doc) = self.remove_doc(did) {
                let a = self.convs[doc.conv as usize].0;
                let e = cutoffs.entry(a).or_insert((i64::MIN, 0));
                e.0 = e.0.max(time.saturating_add(1));
                e.1 += 1;
            } else {
                self.by_time.remove(&(time, did));
            }
        }
        cutoffs
            .into_iter()
            .map(|(a, (t, n))| (self.accounts[a as usize].clone(), t, n))
            .collect()
    }

    pub fn count(&self, account: &str) -> usize {
        let Some(&a) = self.account_ids.get(account) else {
            return 0;
        };
        self.convs
            .iter()
            .enumerate()
            .filter(|(_, (acc, _))| *acc == a)
            .filter_map(|(c, _)| self.by_conv.get(&(c as u32)))
            .map(BTreeSet::len)
            .sum()
    }

    /// The newest `limit` messages of a conversation, oldest first.
    pub fn conversation(&self, account: &str, conv: &str, limit: usize) -> Vec<CachedMsg> {
        let Some(c) = self.find_conv(account, conv) else {
            return Vec::new();
        };
        let mut v: Vec<CachedMsg> = self
            .by_conv
            .get(&c)
            .into_iter()
            .flat_map(|s| s.iter().rev().take(limit))
            .filter_map(|(_, d)| self.doc(*d).map(|d| d.msg.clone()))
            .collect();
        v.reverse();
        v
    }

    /// Up to `before` messages before, the message itself and up to `after` after
    /// it, oldest first; empty when the message is not known.
    pub fn around(
        &self,
        account: &str,
        conv: &str,
        id: &str,
        before: usize,
        after: usize,
    ) -> Vec<CachedMsg> {
        let Some(c) = self.find_conv(account, conv) else {
            return Vec::new();
        };
        let Some(&did) = self.lookup.get(&(c, id.to_string())) else {
            return Vec::new();
        };
        let (Some(doc), Some(set)) = (self.doc(did), self.by_conv.get(&c)) else {
            return Vec::new();
        };
        let key = (doc.msg.time(), did);
        let mut v: Vec<CachedMsg> = set
            .range(..key)
            .rev()
            .take(before)
            .filter_map(|(_, d)| self.doc(*d).map(|d| d.msg.clone()))
            .collect();
        v.reverse();
        v.extend(
            set.range(key..)
                .take(after + 1)
                .filter_map(|(_, d)| self.doc(*d).map(|d| d.msg.clone())),
        );
        v
    }

    /// The writers the index knows, for the person picker: those of `accounts` (all when
    /// empty) whose name holds `query` (folded; empty means all), the most active first.
    pub fn people(&self, accounts: &[String], query: &str, limit: usize) -> Vec<PersonRow> {
        let wanted: Option<Vec<u16>> = (!accounts.is_empty()).then(|| {
            accounts
                .iter()
                .filter_map(|a| self.account_ids.get(a).copied())
                .collect()
        });
        let q = text::fold(query.trim());
        let mut rows: Vec<PersonRow> = self
            .people
            .iter()
            .filter(|((a, _), _)| wanted.as_ref().is_none_or(|w| w.contains(a)))
            .filter(|(_, s)| q.is_empty() || text::fold(&s.name).contains(&q))
            .map(|((a, key), s)| PersonRow {
                account: self.accounts[*a as usize].clone(),
                person: key.clone(),
                name: s.name.clone(),
                messages: s.messages,
            })
            .collect();
        rows.sort_by(|x, y| {
            y.messages
                .cmp(&x.messages)
                .then_with(|| x.name.to_lowercase().cmp(&y.name.to_lowercase()))
                .then_with(|| x.account.cmp(&y.account))
                .then_with(|| x.person.cmp(&y.person))
        });
        rows.truncate(limit);
        rows
    }

    /// Every message of an account, oldest first (for a compaction).
    pub fn all_of(&self, account: &str) -> Vec<CachedMsg> {
        let mut v: Vec<(i64, u32)> = self
            .conv_docs(account)
            .into_iter()
            .flat_map(|(c, _)| self.by_conv[&c].iter().copied())
            .collect();
        v.sort_unstable();
        v.into_iter()
            .filter_map(|(_, d)| self.doc(d).map(|d| d.msg.clone()))
            .collect()
    }

    /// The newest `limit` messages of an account that mention it, newest first.
    pub fn mentions_of(&self, account: &str, limit: usize) -> Vec<CachedMsg> {
        let mut v: Vec<CachedMsg> = self
            .all_of(account)
            .into_iter()
            .filter(|m| m.mentions_me)
            .collect();
        v.sort_by_key(|m| std::cmp::Reverse(m.time()));
        v.truncate(limit);
        v
    }

    /// The documents that contain `word` as a whole word or as a prefix: the
    /// sorted numbers, and the part of them that is an exact word.
    fn candidates(&self, word: &str) -> (Cow<'_, [u32]>, &[u32]) {
        let exact: &[u32] = self.postings.get(word).map_or(&[], Vec::as_slice);
        let mut lists: Vec<&Vec<u32>> = Vec::new();
        for (_, list) in self
            .postings
            .range::<str, _>((std::ops::Bound::Included(word), std::ops::Bound::Unbounded))
            .take_while(|(t, _)| t.starts_with(word))
            .take(MAX_EXPANSION)
        {
            lists.push(list);
        }
        match lists.len() {
            0 => (Cow::Borrowed(&[]), exact),
            1 => (Cow::Borrowed(lists[0].as_slice()), exact),
            _ => {
                let mut all: Vec<u32> = lists.into_iter().flatten().copied().collect();
                all.sort_unstable();
                all.dedup();
                (Cow::Owned(all), exact)
            }
        }
    }

    /// Searches. `now_ms` is the time recency is measured from.
    pub fn search(&self, query: &str, filters: &Filters, limit: usize, now_ms: i64) -> Found {
        let terms = parse_query(query);
        if terms.is_empty() || limit == 0 {
            return Found::default();
        }
        // The lists each term needs: all matching documents and the exact ones.
        let mut per_term: Vec<TermLists<'_>> = Vec::new();
        for t in &terms {
            let words: &[String] = match t {
                QTerm::Word(w) => std::slice::from_ref(w),
                QTerm::Phrase(ws) => ws,
            };
            let mut lists = Vec::new();
            for (i, w) in words.iter().enumerate() {
                let last = i + 1 == words.len();
                let (all, exact) = self.candidates(w);
                // Inside a phrase only the last word is a prefix.
                let all = if last { all } else { Cow::Borrowed(exact) };
                lists.push((all, exact));
            }
            per_term.push(lists);
        }
        // Intersect every list of every term; the shortest drives.
        let mut flat: Vec<&Cow<'_, [u32]>> = per_term.iter().flatten().map(|(a, _)| a).collect();
        flat.sort_by_key(|l| l.len());
        let Some((first, rest)) = flat.split_first() else {
            return Found::default();
        };
        let accounts: Option<Vec<u16>> = (!filters.accounts.is_empty()).then(|| {
            filters
                .accounts
                .iter()
                .filter_map(|a| self.account_ids.get(a).copied())
                .collect()
        });
        let conv = match &filters.conversation {
            Some((a, c)) => match self.find_conv(a, c) {
                Some(c) => Some(c),
                None => return Found::default(),
            },
            None => None,
        };
        let sender = text::fold(filters.sender.trim());
        // A person the index does not know can match nothing: the filter is not dropped.
        let people: Option<Vec<(u16, &str)>> = (!filters.people.is_empty()).then(|| {
            filters
                .people
                .iter()
                .filter_map(|w| Some((*self.account_ids.get(&w.account)?, w.person.as_str())))
                .collect()
        });
        if people.as_ref().is_some_and(Vec::is_empty)
            || filters
                .from_ms
                .zip(filters.to_ms)
                .is_some_and(|(from, to)| from > to)
        {
            return Found::default();
        }
        let phrases: Vec<&Vec<String>> = terms
            .iter()
            .filter_map(|t| {
                if let QTerm::Phrase(w) = t {
                    Some(w)
                } else {
                    None
                }
            })
            .collect();
        let mut scored: Vec<(f32, i64, u32)> = Vec::new();
        let mut total = 0usize;
        for &did in first.iter() {
            if !rest.iter().all(|l| l.binary_search(&did).is_ok()) {
                continue;
            }
            let Some(doc) = self.doc(did) else { continue };
            let m = &doc.msg;
            if let Some(a) = &accounts
                && !a.contains(&self.convs[doc.conv as usize].0)
            {
                continue;
            }
            if conv.is_some_and(|c| c != doc.conv)
                || filters.from_ms.is_some_and(|f| m.time() < f)
                || filters.to_ms.is_some_and(|t| m.time() > t)
                || ((filters.has_attachment || filters.attachment.is_some())
                    && m.attachments.is_empty())
                || filters
                    .attachment
                    .is_some_and(|k| !m.attachments.iter().any(|n| AttachKind::of_file(n) == k))
                || (!sender.is_empty() && !text::fold(&m.sender).contains(&sender))
            {
                continue;
            }
            if let Some(p) = &people {
                let a = self.convs[doc.conv as usize].0;
                if !p.iter().any(|(pa, key)| {
                    *pa == a && filters::key_matches(key, m.sender_id.as_deref(), &m.sender)
                }) {
                    continue;
                }
            }
            let mut phrase_bonus = 0.0;
            if !phrases.is_empty() {
                let toks = text::tokens(&plain(&m.text));
                if !phrases.iter().all(|p| has_phrase(&toks, p)) {
                    continue;
                }
                phrase_bonus = 0.15;
            }
            total += 1;
            let mut exact_sum = 0.0;
            let mut n = 0.0;
            for lists in &per_term {
                for (_, exact) in lists {
                    n += 1.0;
                    exact_sum += if exact.binary_search(&did).is_ok() {
                        1.0
                    } else {
                        0.6
                    };
                }
            }
            let age_days = ((now_ms - m.time()).max(0) as f64) / 86_400_000.0;
            let recency = 0.5f64.powf(age_days / 60.0) as f32;
            let score = 0.65 * (exact_sum / n) + 0.35 * recency + phrase_bonus;
            scored.push((score, m.time(), did));
        }
        let by_rank = |a: &(f32, i64, u32), b: &(f32, i64, u32)| {
            b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2))
        };
        if scored.len() > limit {
            scored.select_nth_unstable_by(limit - 1, by_rank);
            scored.truncate(limit);
        }
        scored.sort_by(by_rank);
        let words: Vec<&str> = terms
            .iter()
            .flat_map(|t| match t {
                QTerm::Word(w) => std::slice::from_ref(w).iter(),
                QTerm::Phrase(ws) => ws.iter(),
            })
            .map(String::as_str)
            .collect();
        let hits = scored
            .into_iter()
            .filter_map(|(score, _, did)| {
                let d = self.doc(did)?;
                let shown = plain(&d.msg.text);
                let toks = text::tokens(&shown);
                let mut snip = snippet(&shown, &toks, &words);
                if shown.is_empty() {
                    snip = String::new();
                    escape_into(&mut snip, &d.msg.attachments.join(", "));
                }
                Some(Hit {
                    account: self.accounts[self.convs[d.conv as usize].0 as usize].clone(),
                    conversation: self.convs[d.conv as usize].1.clone(),
                    message: d.msg.id.clone(),
                    sender: d.msg.sender.clone(),
                    sent_ms: d.msg.sent_ms,
                    from_me: d.msg.from_me,
                    snippet: snip,
                    score,
                })
            })
            .collect();
        Found { hits, total }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn m(id: &str, conv: &str, text: &str, time: i64) -> CachedMsg {
        CachedMsg {
            id: id.into(),
            conv: conv.into(),
            sender: "Ada Lovelace".into(),
            sender_id: None,
            text: text.into(),
            sent_ms: time,
            seen_ms: time,
            attachments: vec![],
            from_me: false,
            edited: false,
            mentions_me: false,
        }
    }

    const DAY: i64 = 86_400_000;
    const NOW: i64 = 1_000 * DAY;

    fn ids(f: &Found) -> Vec<String> {
        f.hits.iter().map(|h| h.message.clone()).collect()
    }

    fn count(i: &Index, q: &str) -> usize {
        i.search(q, &Filters::default(), 10, NOW).hits.len()
    }

    fn corpus() -> Index {
        let mut i = Index::new(1000);
        i.upsert(
            "a",
            &m("1", "c1", "Meeting about the budget tomorrow", NOW - DAY),
        );
        i.upsert(
            "a",
            &m("2", "c1", "Lunch? The budget can wait", NOW - 2 * DAY),
        );
        i.upsert(
            "a",
            &m("3", "c2", "Der Müller kommt zur Besprechung", NOW - 3 * DAY),
        );
        i.upsert(
            "b",
            &m("4", "c9", "Réunion à l'école, très tôt", NOW - 4 * DAY),
        );
        i.upsert("b", &m("5", "c9", "budget budget budget", NOW - 400 * DAY));
        i
    }

    #[test]
    fn all_words_must_match_and_prefixes_count() {
        let i = corpus();
        let f = |q: &str| i.search(q, &Filters::default(), 10, NOW);
        assert_eq!(ids(&f("budget meeting")), ["1"]);
        assert_eq!(ids(&f("budg")).len(), 3);
        assert!(f("budget zebra").hits.is_empty());
        assert!(f("   ").hits.is_empty());
        assert_eq!(f("budget").total, 3);
    }

    #[test]
    fn phrases_need_the_words_in_a_row() {
        let i = corpus();
        let f = |q: &str| ids(&i.search(q, &Filters::default(), 10, NOW)).len();
        assert_eq!(f("\"the budget\""), 2);
        assert_eq!(f("\"budget the\""), 0);
        assert_eq!(
            f("\"budget can wa\""),
            1,
            "the last word of a phrase is a prefix"
        );
        assert_eq!(f("\"budget\" meeting"), 1);
    }

    #[test]
    fn diacritics_fold_in_both_directions() {
        let i = corpus();
        let f = |q: &str| ids(&i.search(q, &Filters::default(), 10, NOW));
        assert_eq!(f("muller"), ["3"]);
        assert_eq!(f("MÜLLER"), ["3"]);
        assert_eq!(f("reunion ecole"), ["4"]);
        assert_eq!(f("réunion école"), ["4"]);
        assert_eq!(f("tres tot"), ["4"]);
    }

    #[test]
    fn a_recent_message_ranks_above_an_old_one_with_the_same_match() {
        let i = corpus();
        let r = ids(&i.search("budget", &Filters::default(), 10, NOW));
        assert_eq!(r.first().map(String::as_str), Some("1"));
        assert_eq!(r.last().map(String::as_str), Some("5"));
    }

    #[test]
    fn an_exact_word_ranks_above_a_prefix_of_the_same_age() {
        let mut i = Index::new(100);
        i.upsert("a", &m("p", "c", "budgetary matters", NOW));
        i.upsert("a", &m("e", "c", "the budget", NOW));
        assert_eq!(
            ids(&i.search("budget", &Filters::default(), 10, NOW)),
            ["e", "p"]
        );
    }

    #[test]
    fn filters_narrow_the_result() {
        let mut i = corpus();
        let mut with_file = m("6", "c1", "report budget", NOW - DAY);
        with_file.attachments = vec!["budget.pdf".into()];
        with_file.sender = "Grace Hopper".into();
        i.upsert("a", &with_file);
        let f = |fl: Filters| ids(&i.search("budget", &fl, 10, NOW));
        assert_eq!(
            f(Filters {
                accounts: vec!["b".into()],
                ..Filters::default()
            }),
            ["5"]
        );
        assert_eq!(
            f(Filters {
                conversation: Some(("a".into(), "c2".into())),
                ..Filters::default()
            })
            .len(),
            0
        );
        assert_eq!(
            f(Filters {
                conversation: Some(("a".into(), "c1".into())),
                ..Filters::default()
            })
            .len(),
            3
        );
        assert_eq!(
            f(Filters {
                sender: "hopper".into(),
                ..Filters::default()
            }),
            ["6"]
        );
        assert_eq!(
            f(Filters {
                has_attachment: true,
                ..Filters::default()
            }),
            ["6"]
        );
        assert_eq!(
            f(Filters {
                from_ms: Some(NOW - 3 * DAY),
                to_ms: Some(NOW - 2 * DAY),
                ..Filters::default()
            }),
            ["2"]
        );
        assert!(
            f(Filters {
                accounts: vec!["nobody".into()],
                ..Filters::default()
            })
            .is_empty()
        );
        // The attachment's name is searchable.
        assert_eq!(ids(&i.search("pdf", &Filters::default(), 10, NOW)), ["6"]);
    }

    #[test]
    fn snippets_mark_the_words_and_escape_the_text() {
        let mut i = Index::new(100);
        i.upsert("a", &m("1", "c", "a <b>bold</b> & Budget plan", NOW));
        let h = &i.search("budget", &Filters::default(), 10, NOW).hits[0];
        assert_eq!(
            h.snippet,
            "a &lt;b&gt;bold&lt;/b&gt; &amp; <b>Budget</b> plan"
        );
        let long = format!("{} budget {}", "word ".repeat(60), "tail ".repeat(60));
        i.upsert("a", &m("2", "c", &long, NOW - DAY));
        let h = i
            .search("budget", &Filters::default(), 10, NOW)
            .hits
            .into_iter()
            .find(|h| h.message == "2")
            .unwrap();
        assert!(
            h.snippet.starts_with('…') && h.snippet.ends_with('…'),
            "{}",
            h.snippet
        );
        assert!(h.snippet.contains("<b>budget</b>"));
        assert!(h.snippet.chars().count() < 200);
    }

    #[test]
    fn edits_and_deletes_update_the_index_at_once() {
        let mut i = corpus();
        assert_eq!(
            i.upsert(
                "a",
                &m("1", "c1", "Meeting about the budget tomorrow", NOW - DAY)
            ),
            Change::Unchanged
        );
        let mut edited = m("1", "c1", "Meeting moved to friday", NOW - DAY);
        edited.edited = true;
        assert_eq!(i.upsert("a", &edited), Change::Replaced);
        assert_eq!(count(&i, "tomorrow"), 0);
        assert_eq!(count(&i, "friday"), 1);
        assert_eq!(i.live(), 5);
        assert!(i.remove("a", "c1", "1"));
        assert!(!i.remove("a", "c1", "1"));
        assert_eq!(count(&i, "friday"), 0);
        assert_eq!(i.live(), 4);
        assert_eq!(i.remove_conversation("a", "c1"), 1);
        assert_eq!(i.remove_account("b"), 2);
        assert_eq!(i.live(), 1);
        i.vacuum();
        assert_eq!(count(&i, "budget"), 0);
    }

    #[test]
    fn prune_removes_old_messages_only() {
        let mut i = corpus();
        assert_eq!(i.prune_before("b", NOW - 100 * DAY), 1);
        assert_eq!(i.count("b"), 1);
        assert_eq!(i.count("a"), 3);
    }

    #[test]
    fn the_memory_bound_drops_the_oldest_and_reports_cutoffs() {
        let mut i = Index::new(100);
        for n in 0..150 {
            i.upsert("a", &m(&n.to_string(), "c", "word", n));
        }
        for n in 0..10 {
            i.upsert("b", &m(&n.to_string(), "c", "word", 1000 + n));
        }
        let cut = i.enforce_bound();
        assert!(i.live() <= 90, "{}", i.live());
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0].0, "a");
        // Everything that stayed is newer than the cutoff.
        assert!(
            i.conversation("a", "c", 1000)
                .iter()
                .all(|x| x.sent_ms >= cut[0].1)
        );
        assert_eq!(i.count("b"), 10);
        assert!(i.enforce_bound().is_empty());
    }

    #[test]
    fn the_bound_reports_how_many_messages_went_so_the_log_can_be_compacted() {
        let mut i = Index::new(100);
        for n in 0..150 {
            i.upsert("a", &m(&n.to_string(), "c", "word", n));
        }
        let before = i.live();
        let cut = i.enforce_bound();
        assert_eq!(cut[0].2, before - i.live());
    }

    #[test]
    fn a_byte_bound_drops_the_oldest_when_messages_are_big_though_few() {
        let big = "word ".repeat(2_000);
        let mut i = Index::new(1_000_000).with_max_bytes(1_000_000);
        for n in 0..200 {
            i.upsert("a", &m(&n.to_string(), "c", &big, n));
        }
        assert!(i.bytes() > 1_000_000, "{}", i.bytes());
        let cut = i.enforce_bound();
        assert!(i.bytes() <= 900_000 + 200 * 100, "{}", i.bytes());
        assert!(i.live() < 200 && i.live() > 20, "{}", i.live());
        assert_eq!(cut.len(), 1);
        // The newest stay, the oldest went.
        let kept = i.conversation("a", "c", 1000);
        assert_eq!(kept.last().map(|x| x.id.as_str()), Some("199"));
        assert!(kept.iter().all(|x| x.sent_ms >= cut[0].1));
        // Removing and replacing keep the count of bytes right.
        let held = i.bytes();
        i.upsert("a", &m("199", "c", "short", 199));
        assert!(i.bytes() < held);
        for x in kept {
            i.remove("a", "c", &x.id);
        }
        assert_eq!(i.bytes(), 0);
        assert_eq!(i.live(), 0);
    }

    #[test]
    fn a_conversation_comes_back_oldest_first_and_around_a_message() {
        let mut i = Index::new(100);
        for n in 0..20 {
            i.upsert("a", &m(&format!("m{n}"), "c", "x", n * 10));
        }
        let last = i.conversation("a", "c", 3);
        assert_eq!(
            last.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["m17", "m18", "m19"]
        );
        let mid = i.around("a", "c", "m10", 2, 1);
        assert_eq!(
            mid.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["m8", "m9", "m10", "m11"]
        );
        assert!(i.around("a", "c", "nope", 2, 1).is_empty());
        assert_eq!(i.all_of("a").len(), 20);
    }

    #[test]
    fn many_replacements_trigger_a_vacuum_and_keep_the_results_right() {
        let mut i = Index::new(100_000);
        for n in 0..3000 {
            i.upsert("a", &m("same", "c", &format!("version{n} stable"), n));
        }
        assert_eq!(i.live(), 1);
        assert_eq!(
            ids(&i.search("version2999", &Filters::default(), 5, 3000)),
            ["same"]
        );
        assert!(
            i.search("version5", &Filters::default(), 5, 3000)
                .hits
                .is_empty()
        );
        assert!(i.postings.values().map(Vec::len).sum::<usize>() < 3000 * 2);
    }

    #[test]
    fn the_limit_applies_after_the_total_is_counted() {
        let mut i = Index::new(1000);
        for n in 0..50 {
            i.upsert("a", &m(&n.to_string(), "c", "common", NOW - n));
        }
        let f = i.search("common", &Filters::default(), 5, NOW);
        assert_eq!((f.hits.len(), f.total), (5, 50));
        assert_eq!(f.hits[0].message, "0", "the newest first");
    }
}
