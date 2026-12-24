//! The rows of the list models and the diff between two versions of a list.
//! Qt-free: the bridge turns the operations into begin/end calls.

use std::collections::{HashMap, HashSet};

/// One value of a row, as the model hands it to QML.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Str(String),
    Int(i64),
    Bool(bool),
}

fn s(v: &str) -> Cell {
    Cell::Str(v.to_string())
}

/// A row of a list model. Role `i` of the model is `256 + i` and is named
/// `ROLES[i]`; role 0 is the row's identity.
pub trait Row: Clone + PartialEq {
    const ROLES: &'static [&'static str];
    fn cell(&self, role: usize) -> Cell;

    fn id(&self) -> String {
        match self.cell(0) {
            Cell::Str(v) => v,
            Cell::Int(v) => v.to_string(),
            Cell::Bool(v) => v.to_string(),
        }
    }
}

/// A change of a list, in the order it has to be applied. Indices are valid at
/// the moment the operation is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Reset,
    Remove { first: usize, last: usize },
    Insert { first: usize, last: usize },
    Changed { first: usize, last: usize },
}

/// The rows a model holds right now.
#[derive(Debug, Clone)]
pub struct RowStore<R> {
    pub rows: Vec<R>,
}

impl<R> Default for RowStore<R> {
    fn default() -> Self {
        Self { rows: Vec::new() }
    }
}

/// Ranges of consecutive numbers from an ascending list.
fn ranges(sorted: &[usize]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &i in sorted {
        match out.last_mut() {
            Some((_, last)) if *last + 1 == i => *last = i,
            _ => out.push((i, i)),
        }
    }
    out
}

/// The positions of one longest strictly increasing run of `seq` (patience sorting, O(n log n)).
fn longest_increasing(seq: &[usize]) -> Vec<bool> {
    let mut tails: Vec<usize> = Vec::new(); // index into seq of the smallest tail of each length
    let mut prev = vec![usize::MAX; seq.len()];
    for (i, &v) in seq.iter().enumerate() {
        let at = tails.partition_point(|&t| seq[t] < v);
        if at > 0 {
            prev[i] = tails[at - 1];
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut keep = vec![false; seq.len()];
    let mut cur = tails.last().copied();
    while let Some(i) = cur {
        keep[i] = true;
        cur = (prev[i] != usize::MAX).then_some(prev[i]);
    }
    keep
}

impl<R: Row> RowStore<R> {
    /// The operations that turn the held rows into `new`: removals (last
    /// first), insertions and changes (first first). A row that moved is
    /// removed and inserted again (the list keeps its place and its selection,
    /// as when a conversation jumps to the top); a repeated id, or a new order
    /// of most of the rows, gives a single `Reset`.
    pub fn plan(&self, new: &[R]) -> Vec<Op> {
        let old = &self.rows;
        let old_ids: Vec<String> = old.iter().map(Row::id).collect();
        let new_ids: Vec<String> = new.iter().map(Row::id).collect();
        let old_set: HashSet<&str> = old_ids.iter().map(String::as_str).collect();
        let new_set: HashSet<&str> = new_ids.iter().map(String::as_str).collect();
        if old_set.len() != old_ids.len() || new_set.len() != new_ids.len() {
            return vec![Op::Reset];
        }
        let kept_old: Vec<&str> = old_ids
            .iter()
            .map(String::as_str)
            .filter(|i| new_set.contains(i))
            .collect();
        let kept_new: Vec<&str> = new_ids
            .iter()
            .map(String::as_str)
            .filter(|i| old_set.contains(i))
            .collect();
        // The rows that stay put are the longest run that is in the same order in both lists.
        let mut moved: HashSet<&str> = HashSet::new();
        if kept_old != kept_new {
            let rank: HashMap<&str, usize> = kept_old
                .iter()
                .enumerate()
                .map(|(i, id)| (*id, i))
                .collect();
            let seq: Vec<usize> = kept_new.iter().map(|id| rank[id]).collect();
            let stay = longest_increasing(&seq);
            if stay.iter().filter(|s| !**s).count() > kept_new.len() / 2 {
                return vec![Op::Reset];
            }
            moved = kept_new
                .iter()
                .zip(&stay)
                .filter(|(_, stay)| !**stay)
                .map(|(id, _)| *id)
                .collect();
        }
        let mut ops = Vec::new();
        let gone: Vec<usize> = (0..old.len())
            .filter(|&i| {
                !new_set.contains(old_ids[i].as_str()) || moved.contains(old_ids[i].as_str())
            })
            .collect();
        for (first, last) in ranges(&gone).into_iter().rev() {
            ops.push(Op::Remove { first, last });
        }
        let added: Vec<usize> = (0..new.len())
            .filter(|&j| {
                !old_set.contains(new_ids[j].as_str()) || moved.contains(new_ids[j].as_str())
            })
            .collect();
        for (first, last) in ranges(&added) {
            ops.push(Op::Insert { first, last });
        }
        let old_by_id: HashMap<&str, &R> = old_ids.iter().map(String::as_str).zip(old).collect();
        let changed: Vec<usize> = (0..new.len())
            .filter(|&j| {
                !moved.contains(new_ids[j].as_str())
                    && old_by_id
                        .get(new_ids[j].as_str())
                        .is_some_and(|o| **o != new[j])
            })
            .collect();
        for (first, last) in ranges(&changed) {
            ops.push(Op::Changed { first, last });
        }
        ops
    }

    /// Does what `op` says, taking new rows from `new`.
    pub fn apply(&mut self, op: &Op, new: &[R]) {
        match *op {
            Op::Reset => self.rows = new.to_vec(),
            Op::Remove { first, last } => {
                self.rows.drain(first..=last);
            }
            Op::Insert { first, last } => {
                self.rows
                    .splice(first..first, new[first..=last].iter().cloned());
            }
            Op::Changed { first, last } => {
                self.rows[first..=last].clone_from_slice(&new[first..=last]);
            }
        }
    }
}

// ---- the rows ----

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccountRow {
    pub account_id: String,
    pub backend: String,
    pub name: String,
    pub label: String,
    pub color: String,
    pub abbr: String,
    pub area_id: String,
    pub kind: String,
    pub state: String,
    pub error_text: String,
    pub presence: String,
    pub level: String,
    pub unread: u32,
    pub allow_unprotected: bool,
    pub read_receipts: bool,
    pub typing_indicator: bool,
    /// Share this account's status with the accounts that follow.
    pub sync_out: bool,
    /// Follow the status set on accounts that share.
    pub sync_in: bool,
    /// calendar, calls, reactions, attachments, readReceipts, typingIndicator,
    /// presence, linkPreviews
    pub caps: [bool; 8],
    /// `starting`, `running`, `restarting`, `failed`, `stopped`; `""` when the
    /// backend runs in this process.
    pub process_state: String,
    /// The plain-language message about the process; `""` while it runs.
    pub process_text: String,
    /// The tooltip: the number of restarts (and the reason of a failure).
    pub process_tip: String,
    pub process_restarts: u32,
    /// What the host reported about its sandbox; `""` for nothing known.
    pub sandbox_summary: String,
    /// The backend can verify devices by comparing emoji.
    pub cap_verification: bool,
    /// The backend offers the opt-in backup of the encryption keys.
    pub cap_key_backup: bool,
    /// Calls accept peers in a private network (the person's switch).
    pub calls_private_peers: bool,
}

impl Row for AccountRow {
    const ROLES: &'static [&'static str] = &[
        "accountId",
        "backend",
        "name",
        "label",
        "color",
        "abbr",
        "areaId",
        "kind",
        "state",
        "errorText",
        "presence",
        "level",
        "unread",
        "allowUnprotected",
        "readReceipts",
        "typingIndicator",
        "capCalendar",
        "capCalls",
        "capReactions",
        "capAttachments",
        "capReadReceipts",
        "capTypingIndicator",
        "capPresence",
        "capLinkPreviews",
        "syncOut",
        "syncIn",
        "processState",
        "processText",
        "processTip",
        "processRestarts",
        "sandboxSummary",
        "capVerification",
        "capKeyBackup",
        "callsPrivatePeers",
    ];
    fn cell(&self, role: usize) -> Cell {
        match role {
            0 => s(&self.account_id),
            1 => s(&self.backend),
            2 => s(&self.name),
            3 => s(&self.label),
            4 => s(&self.color),
            5 => s(&self.abbr),
            6 => s(&self.area_id),
            7 => s(&self.kind),
            8 => s(&self.state),
            9 => s(&self.error_text),
            10 => s(&self.presence),
            11 => s(&self.level),
            12 => Cell::Int(i64::from(self.unread)),
            13 => Cell::Bool(self.allow_unprotected),
            14 => Cell::Bool(self.read_receipts),
            15 => Cell::Bool(self.typing_indicator),
            r @ 16..=23 => Cell::Bool(self.caps[r - 16]),
            24 => Cell::Bool(self.sync_out),
            25 => Cell::Bool(self.sync_in),
            26 => s(&self.process_state),
            27 => s(&self.process_text),
            28 => s(&self.process_tip),
            29 => Cell::Int(i64::from(self.process_restarts)),
            30 => s(&self.sandbox_summary),
            31 => Cell::Bool(self.cap_verification),
            32 => Cell::Bool(self.cap_key_backup),
            33 => Cell::Bool(self.calls_private_peers),
            _ => Cell::Str(String::new()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AreaRow {
    pub area_id: String,
    pub name: String,
    pub unread: u32,
    pub account_count: u32,
}

impl Row for AreaRow {
    const ROLES: &'static [&'static str] = &["areaId", "name", "unread", "accountCount"];
    fn cell(&self, role: usize) -> Cell {
        match role {
            0 => s(&self.area_id),
            1 => s(&self.name),
            2 => Cell::Int(i64::from(self.unread)),
            3 => Cell::Int(i64::from(self.account_count)),
            _ => Cell::Str(String::new()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConvRow {
    pub key: String,
    pub account_id: String,
    pub conv_id: String,
    pub title: String,
    pub kind: String,
    pub preview: String,
    pub last_activity_ms: i64,
    pub unread: u32,
    pub muted: bool,
    pub account_color: String,
    pub account_abbr: String,
    pub account_name: String,
    pub level: String,
    /// What the row shows may be out of date: the account's process does not run.
    pub stale: bool,
    /// The person marked the conversation as unread: a dot until it is opened.
    pub marked_unread: bool,
}

impl Row for ConvRow {
    const ROLES: &'static [&'static str] = &[
        "key",
        "accountId",
        "convId",
        "title",
        "kind",
        "preview",
        "lastActivityMs",
        "unread",
        "muted",
        "accountColor",
        "accountAbbr",
        "accountName",
        "level",
        "stale",
        "markedUnread",
    ];
    fn cell(&self, role: usize) -> Cell {
        match role {
            0 => s(&self.key),
            1 => s(&self.account_id),
            2 => s(&self.conv_id),
            3 => s(&self.title),
            4 => s(&self.kind),
            5 => s(&self.preview),
            6 => Cell::Int(self.last_activity_ms),
            7 => Cell::Int(i64::from(self.unread)),
            8 => Cell::Bool(self.muted),
            9 => s(&self.account_color),
            10 => s(&self.account_abbr),
            11 => s(&self.account_name),
            12 => s(&self.level),
            13 => Cell::Bool(self.stale),
            14 => Cell::Bool(self.marked_unread),
            _ => Cell::Str(String::new()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MsgRow {
    pub id: String,
    pub sender: String,
    pub text: String,
    pub sent_at_ms: i64,
    pub from_me: bool,
    pub pending: bool,
    pub failed: bool,
    pub external_unlocked: bool,
    /// Shown from the cache while the account is not connected.
    pub cached: bool,
    /// `text` as safe rich text, see `markdown.rs`.
    pub html: String,
    /// `text` without markup, for screen readers and copying.
    pub plain: String,
    pub edited: bool,
    pub deleted: bool,
    /// `{"id","sender","preview"}` of the quoted message, `""` for none.
    pub reply_json: String,
    /// `[{"emoji","count","mine"}]`.
    pub reactions_json: String,
    /// `[{"id","name","size","mime","kind","thumb"}]`.
    pub attachments_json: String,
    /// `[{"label","id"}]`: the people mentioned, as the composer keeps them for an edit.
    pub mentions_json: String,
    /// `{"state","hash","outside","signature",...}` of an `OpenPGP` message, `""` for none.
    pub pgp_json: String,
    /// `{"mentionsMe","threadRoot","replies","poll"}` of a message with conversation features,
    /// `""` for a plain one.
    pub convo_json: String,
    /// The line "New" goes above this message (`state/catchup.rs`).
    pub first_new: bool,
}

impl Row for MsgRow {
    const ROLES: &'static [&'static str] = &[
        "id",
        "sender",
        "text",
        "sentAtMs",
        "fromMe",
        "pending",
        "failed",
        "externalUnlocked",
        "cached",
        "html",
        "plain",
        "edited",
        "deleted",
        "replyJson",
        "reactionsJson",
        "attachmentsJson",
        "mentionsJson",
        "pgpJson",
        "convoJson",
        "firstNew",
    ];
    fn cell(&self, role: usize) -> Cell {
        match role {
            0 => s(&self.id),
            1 => s(&self.sender),
            2 => s(&self.text),
            3 => Cell::Int(self.sent_at_ms),
            4 => Cell::Bool(self.from_me),
            5 => Cell::Bool(self.pending),
            6 => Cell::Bool(self.failed),
            7 => Cell::Bool(self.external_unlocked),
            8 => Cell::Bool(self.cached),
            9 => s(&self.html),
            10 => s(&self.plain),
            11 => Cell::Bool(self.edited),
            12 => Cell::Bool(self.deleted),
            13 => s(&self.reply_json),
            14 => s(&self.reactions_json),
            15 => s(&self.attachments_json),
            16 => s(&self.mentions_json),
            17 => s(&self.pgp_json),
            18 => s(&self.convo_json),
            19 => Cell::Bool(self.first_new),
            _ => Cell::Str(String::new()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrafficRow {
    pub seq: i64,
    pub time_ms: i64,
    pub host: String,
    pub feature: String,
    pub category: String,
    pub bytes_out: i64,
    pub bytes_in: i64,
    pub account_id: String,
    pub account_label: String,
    pub account_color: String,
}

impl Row for TrafficRow {
    const ROLES: &'static [&'static str] = &[
        "seq",
        "timeMs",
        "host",
        "feature",
        "category",
        "bytesOut",
        "bytesIn",
        "accountId",
        "accountLabel",
        "accountColor",
    ];
    fn cell(&self, role: usize) -> Cell {
        match role {
            0 => Cell::Int(self.seq),
            1 => Cell::Int(self.time_ms),
            2 => s(&self.host),
            3 => s(&self.feature),
            4 => s(&self.category),
            5 => Cell::Int(self.bytes_out),
            6 => Cell::Int(self.bytes_in),
            7 => s(&self.account_id),
            8 => s(&self.account_label),
            9 => s(&self.account_color),
            _ => Cell::Str(String::new()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SheetRow {
    pub feature: String,
    pub hosts: String,
    pub categories: String,
    pub third_party: bool,
    pub optional: bool,
    pub enabled: bool,
    /// A text key that replaces the general hint of an optional row ("" for none).
    pub note: &'static str,
}

impl Row for SheetRow {
    const ROLES: &'static [&'static str] = &[
        "feature",
        "hosts",
        "categories",
        "thirdParty",
        "optional",
        "enabled",
        "note",
    ];
    fn cell(&self, role: usize) -> Cell {
        match role {
            0 => s(&self.feature),
            1 => s(&self.hosts),
            2 => s(&self.categories),
            3 => Cell::Bool(self.third_party),
            4 => Cell::Bool(self.optional),
            5 => Cell::Bool(self.enabled),
            6 => s(self.note),
            _ => Cell::Str(String::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, name: &str) -> AreaRow {
        AreaRow {
            area_id: id.into(),
            name: name.into(),
            ..AreaRow::default()
        }
    }

    fn rows(spec: &[(&str, &str)]) -> Vec<AreaRow> {
        spec.iter().map(|(i, n)| r(i, n)).collect()
    }

    fn converge(old: &[AreaRow], new: &[AreaRow]) -> Vec<Op> {
        let mut store = RowStore { rows: old.to_vec() };
        let ops = store.plan(new);
        for op in &ops {
            store.apply(op, new);
        }
        assert_eq!(store.rows, new, "ops {ops:?}");
        ops
    }

    #[test]
    fn identical_lists_need_no_operation() {
        let a = rows(&[("a", "1"), ("b", "2")]);
        assert!(converge(&a, &a).is_empty());
    }

    #[test]
    fn appends_removals_and_changes_are_row_operations() {
        let old = rows(&[("a", "1"), ("b", "2"), ("c", "3")]);
        assert_eq!(
            converge(
                &old,
                &rows(&[("a", "1"), ("b", "2"), ("c", "3"), ("d", "4")])
            ),
            [Op::Insert { first: 3, last: 3 }]
        );
        assert_eq!(
            converge(&old, &rows(&[("a", "1"), ("c", "3")])),
            [Op::Remove { first: 1, last: 1 }]
        );
        assert_eq!(
            converge(&old, &rows(&[("a", "1"), ("b", "X"), ("c", "Y")])),
            [Op::Changed { first: 1, last: 2 }]
        );
        assert_eq!(
            converge(&old, &rows(&[("x", "0"), ("a", "1"), ("c", "3")])),
            [
                Op::Remove { first: 1, last: 1 },
                Op::Insert { first: 0, last: 0 }
            ]
        );
        assert_eq!(converge(&[], &old), [Op::Insert { first: 0, last: 2 }]);
        assert_eq!(converge(&old, &[]), [Op::Remove { first: 0, last: 2 }]);
    }

    #[test]
    fn a_row_that_moves_is_removed_and_inserted_not_a_reset() {
        let old = rows(&[("a", "1"), ("b", "2"), ("c", "3"), ("d", "4"), ("e", "5")]);
        // One row jumps to the top (a conversation with a new message).
        assert_eq!(
            converge(
                &old,
                &rows(&[("d", "4"), ("a", "1"), ("b", "2"), ("c", "3"), ("e", "5")])
            ),
            [
                Op::Remove { first: 3, last: 3 },
                Op::Insert { first: 0, last: 0 }
            ]
        );
        // Moved and changed at once: the inserted row carries the new data.
        assert_eq!(
            converge(
                &old,
                &rows(&[("d", "X"), ("a", "1"), ("b", "2"), ("c", "3"), ("e", "5")])
            ),
            [
                Op::Remove { first: 3, last: 3 },
                Op::Insert { first: 0, last: 0 }
            ]
        );
        // One row moves down, another is new and a third changes.
        let ops = converge(
            &old,
            &rows(&[
                ("b", "2"),
                ("c", "3"),
                ("n", "0"),
                ("d", "4"),
                ("a", "1"),
                ("e", "Y"),
            ]),
        );
        assert!(!ops.contains(&Op::Reset), "{ops:?}");
    }

    #[test]
    fn a_new_order_of_most_rows_or_a_repeated_id_is_a_reset() {
        let old = rows(&[("a", "1"), ("b", "2"), ("c", "3"), ("d", "4")]);
        assert_eq!(
            converge(
                &old,
                &rows(&[("d", "4"), ("c", "3"), ("b", "2"), ("a", "1")])
            ),
            [Op::Reset]
        );
        assert_eq!(
            converge(&old, &rows(&[("a", "1"), ("a", "1")])),
            [Op::Reset]
        );
    }

    #[test]
    fn a_long_list_with_one_jump_stays_cheap_and_converges() {
        let ids: Vec<String> = (0..2_000).map(|i| i.to_string()).collect();
        let old: Vec<AreaRow> = ids.iter().map(|i| r(i, "x")).collect();
        let mut new = old.clone();
        let jumped = new.remove(1_500);
        new.insert(0, jumped);
        assert_eq!(
            converge(&old, &new),
            [
                Op::Remove {
                    first: 1_500,
                    last: 1_500
                },
                Op::Insert { first: 0, last: 0 }
            ]
        );
    }

    #[test]
    fn the_longest_increasing_run_is_found() {
        let keep = |s: &[usize]| longest_increasing(s).iter().filter(|k| **k).count();
        assert_eq!(keep(&[]), 0);
        assert_eq!(keep(&[3, 2, 1]), 1);
        assert_eq!(keep(&[0, 1, 2, 3]), 4);
        assert_eq!(keep(&[3, 0, 1, 2]), 3);
        assert_eq!(keep(&[1, 2, 3, 0, 4]), 4);
    }

    #[test]
    fn any_two_lists_converge() {
        // A small deterministic generator, no dependency needed.
        let mut seed = 12345u64;
        let mut next = move |n: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        let list = |next: &mut dyn FnMut(u64) -> u64| -> Vec<AreaRow> {
            let mut ids: Vec<u64> = (0..8).filter(|_| next(2) == 0).collect();
            if next(5) == 0 {
                ids.reverse();
            } else if ids.len() > 1 && next(2) == 0 {
                // A few rows move: one jumps to the front, two swap.
                let (i, j) = (
                    next(ids.len() as u64) as usize,
                    next(ids.len() as u64) as usize,
                );
                let moved = ids.remove(i);
                ids.insert(0, moved);
                let last = ids.len() - 1;
                ids.swap(j, last - j.min(last));
            }
            ids.iter()
                .map(|i| r(&i.to_string(), &next(3).to_string()))
                .collect()
        };
        for _ in 0..3000 {
            let (a, b) = (list(&mut next), list(&mut next));
            converge(&a, &b);
        }
    }

    #[test]
    fn rows_expose_roles_in_order() {
        let c = ConvRow {
            key: "k".into(),
            unread: 3,
            muted: true,
            marked_unread: true,
            ..ConvRow::default()
        };
        assert_eq!(ConvRow::ROLES[0], "key");
        assert_eq!(c.cell(0), Cell::Str("k".into()));
        assert_eq!(c.cell(7), Cell::Int(3));
        assert_eq!(c.cell(8), Cell::Bool(true));
        assert_eq!(
            (ConvRow::ROLES[14], c.cell(14)),
            ("markedUnread", Cell::Bool(true))
        );
        assert_eq!(c.id(), "k");
        assert_eq!(
            TrafficRow {
                seq: 9,
                ..TrafficRow::default()
            }
            .id(),
            "9"
        );
        for (roles, cells) in [
            (AccountRow::ROLES.len(), 34),
            (ConvRow::ROLES.len(), 15),
            (MsgRow::ROLES.len(), 20),
            (TrafficRow::ROLES.len(), 10),
            (SheetRow::ROLES.len(), 7),
            (AreaRow::ROLES.len(), 4),
        ] {
            assert_eq!(roles, cells);
        }
    }
}
