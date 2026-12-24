//! Tests of the cache as a whole: the files on disk, the keyring fake, the clock.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use whinchat_protocol::{
    Conversation, ConversationId, ConversationKind, Event, Message, MessageId, Sender,
};

use super::*;
use crate::core::settings::temp_dir;

const DAY: i64 = 86_400_000;
const T0: i64 = 2_000 * DAY;

struct Rig {
    dir: PathBuf,
    /// Holds the folder of `dir`: removed when the rig goes.
    _root: crate::core::settings::TempDir,
    keys: Arc<MemoryKeyStore>,
    clock: Arc<AtomicI64>,
}

impl Rig {
    fn new(name: &str) -> Self {
        let root = temp_dir(name);
        Self {
            dir: root.join("cache"),
            _root: root,
            keys: Arc::new(MemoryKeyStore::default()),
            clock: Arc::new(AtomicI64::new(T0)),
        }
    }

    /// A cache over the same directory, keys and clock: a new start of the program.
    fn open(&self) -> Cache {
        self.open_with(DEFAULT_MAX_INDEXED)
    }

    /// A cache under an organisation's limit (days).
    fn open_limited(&self, max_days: u32) -> Cache {
        let clock = self.clock.clone();
        let c = Cache::new(Config {
            dir: self.dir.clone(),
            keys: self.keys.clone(),
            clock: Arc::new(move || clock.load(Ordering::SeqCst)),
            max_indexed: DEFAULT_MAX_INDEXED,
            max_days: Some(max_days),
        });
        c.load_all();
        c
    }

    fn open_with(&self, max: usize) -> Cache {
        let clock = self.clock.clone();
        let c = Cache::new(Config {
            dir: self.dir.clone(),
            keys: self.keys.clone(),
            clock: Arc::new(move || clock.load(Ordering::SeqCst)),
            max_indexed: max,
            max_days: None,
        });
        c.load_all();
        c
    }

    fn set_time(&self, ms: i64) {
        self.clock.store(ms, Ordering::SeqCst);
    }

    fn segments(&self, account: &str) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(self.dir.join(encode_name(account)))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "wcs"))
            .collect();
        v.sort();
        v
    }

    fn size(&self, account: &str) -> u64 {
        self.segments(account)
            .iter()
            .map(|p| std::fs::metadata(p).unwrap().len())
            .sum()
    }
}

fn msg(id: &str, conv: &str, text: &str, sent: i64) -> Message {
    Message {
        id: MessageId(id.into()),
        conversation: ConversationId(conv.into()),
        sender: Sender {
            id: None,
            name: "Ada Lovelace".into(),
        },
        text: text.into(),
        sent_at_ms: Some(sent),
        ..Message::default()
    }
}

fn conv(id: &str, title: &str) -> Conversation {
    Conversation {
        id: ConversationId(id.into()),
        title: title.into(),
        kind: ConversationKind::Group,
        last_activity_ms: Some(T0),
        preview: Some("p".into()),
        muted: false,
        unread: 3,
    }
}

fn texts(c: &Cache, account: &str, conv: &str) -> Vec<String> {
    c.messages(account, conv, 1000)
        .into_iter()
        .map(|m| m.text)
        .collect()
}

#[test]
fn messages_and_conversations_survive_a_restart() {
    let rig = Rig::new("cache-roundtrip");
    let c = rig.open();
    assert_eq!(
        c.store_messages(
            "a:1",
            &[
                msg("1", "c", "first", T0 - 2000),
                msg("2", "c", "second ä", T0 - 1000)
            ]
        ),
        2
    );
    c.store_conversations("a:1", &[conv("c", "Team")]);
    drop(c);
    let again = rig.open();
    assert_eq!(texts(&again, "a:1", "c"), ["first", "second ä"]);
    let convs = again.conversations("a:1");
    assert_eq!((convs[0].title.as_str(), convs[0].unread), ("Team", 0));
    assert_eq!(again.indexed(), 2);
}

#[test]
fn nothing_readable_is_on_disk_and_the_key_is_only_in_the_keyring() {
    let rig = Rig::new("cache-ciphertext");
    let c = rig.open();
    c.store_messages("a:1", &[msg("1", "c", "very secret words", T0)]);
    c.store_conversations("a:1", &[conv("c", "Secret Title")]);
    for path in std::fs::read_dir(rig.dir.join(encode_name("a:1")))
        .unwrap()
        .flatten()
    {
        let raw = std::fs::read(path.path()).unwrap();
        let hay = String::from_utf8_lossy(&raw);
        assert!(
            !hay.contains("secret") && !hay.contains("Secret Title") && !hay.contains("Ada"),
            "{:?}",
            path.path()
        );
    }
    assert_eq!(rig.keys.accounts(), ["a:1"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for d in [rig.dir.clone(), rig.dir.join(encode_name("a:1"))] {
            assert_eq!(
                std::fs::metadata(d).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        for p in rig.segments("a:1") {
            assert_eq!(
                std::fs::metadata(p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}

#[test]
fn storing_the_same_page_again_writes_nothing() {
    let rig = Rig::new("cache-dedupe");
    let c = rig.open();
    let page = [msg("1", "c", "one", T0), msg("2", "c", "two", T0)];
    assert_eq!(c.store_messages("a:1", &page), 2);
    let size = rig.size("a:1");
    assert_eq!(c.store_messages("a:1", &page), 0);
    c.store_conversations("a:1", &[conv("c", "T")]);
    let with_conv = rig.size("a:1");
    c.store_conversations("a:1", &[conv("c", "T")]);
    assert_eq!(rig.size("a:1"), with_conv);
    assert!(with_conv > size);
}

#[test]
fn edits_and_deletes_are_mirrored_and_stay_so_after_a_restart() {
    let rig = Rig::new("cache-events");
    let c = rig.open();
    c.store_messages(
        "a:1",
        &[
            msg("1", "c", "original", T0),
            msg("2", "c", "to delete", T0 + 1),
            msg("3", "c", "stays", T0 + 2),
        ],
    );
    let mut edited = msg("1", "c", "changed text", T0);
    edited.edited = true;
    c.apply_event("a:1", &Event::MessageEdited(edited));
    c.apply_event(
        "a:1",
        &Event::MessageDeleted {
            conversation: ConversationId("c".into()),
            message: MessageId("2".into()),
        },
    );
    c.apply_event("a:1", &Event::Message(msg("4", "c", "new one", T0 + 3)));
    let check = |c: &Cache| {
        assert_eq!(texts(c, "a:1", "c"), ["changed text", "stays", "new one"]);
        let (f, _) = c.search("original", &Filters::default(), 10);
        assert!(f.hits.is_empty());
        let (f, _) = c.search("changed", &Filters::default(), 10);
        assert_eq!(f.hits.len(), 1);
        assert!(c.messages("a:1", "c", 10)[0].edited);
    };
    check(&c);
    drop(c);
    check(&rig.open());
    // A tombstone message (the backend keeps a deleted message) removes it too.
    let c = rig.open();
    let mut gone = msg("3", "c", "", T0 + 2);
    gone.deleted = true;
    c.store_messages("a:1", &[gone]);
    drop(c);
    assert_eq!(texts(&rig.open(), "a:1", "c"), ["changed text", "new one"]);
}

#[test]
fn mentions_of_the_account_are_kept_and_listed_newest_first() {
    let rig = Rig::new("cache-mentions");
    let c = rig.open();
    let mut a = msg("1", "c1", "hi @me", T0);
    a.mentions_me = true;
    let mut b = msg("2", "c2", "again @me", T0 + 5);
    b.mentions_me = true;
    let mut own = msg("3", "c1", "my own @me", T0 + 7);
    own.mentions_me = true;
    own.from_me = true;
    c.store_messages("a:1", &[a, msg("4", "c1", "no mention", T0 + 6), b, own]);
    c.store_messages("b:2", &[msg("5", "c1", "other account", T0)]);
    let ids = |c: &Cache, acct: &str| -> Vec<String> {
        c.mentions(acct, 10).into_iter().map(|m| m.id.0).collect()
    };
    assert_eq!(
        ids(&c, "a:1"),
        ["2", "1"],
        "newest first, own messages never"
    );
    assert!(ids(&c, "b:2").is_empty());
    assert_eq!(c.mentions("a:1", 1).len(), 1);
    // The flag survives a restart and an edit that drops it.
    drop(c);
    let c = rig.open();
    assert_eq!(ids(&c, "a:1"), ["2", "1"]);
    let mut edited = msg("1", "c1", "hi", T0);
    edited.edited = true;
    c.apply_event("a:1", &Event::MessageEdited(edited));
    assert_eq!(ids(&c, "a:1"), ["2"]);
    // A deleted message leaves the list.
    c.delete_message("a:1", "c2", "2");
    assert!(ids(&c, "a:1").is_empty());
}

#[test]
fn the_search_reads_the_text_not_the_source_syntax() {
    let rig = Rig::new("cache-plain-search");
    let c = rig.open();
    c.store_messages(
        "a:1",
        &[msg(
            "1",
            "c1",
            r"**server\_down** \[URGENT\] please **confirm**",
            T0,
        )],
    );
    let first = |q: &str| {
        let (found, _) = c.search(q, &Filters::default(), 10);
        found
            .hits
            .into_iter()
            .map(|h| h.snippet)
            .collect::<Vec<_>>()
    };
    assert_eq!(first("server_down").len(), 1);
    assert_eq!(first("\"please confirm\"").len(), 1);
    let hit = &first("urgent")[0];
    assert!(!hit.contains('*') && !hit.contains('\\'), "{hit}");
}

#[test]
fn polls_and_pins_are_not_kept_so_no_old_vote_is_shown_offline() {
    let rig = Rig::new("cache-no-polls");
    let c = rig.open();
    let poll = whinchat_protocol::Poll {
        question: "Lunch?".into(),
        ..whinchat_protocol::Poll::default()
    };
    let mut m = msg("1", "c1", "Lunch?", T0);
    m.poll = Some(poll.clone());
    c.store_messages("a:1", &[m]);
    let changed = Event::PollChanged {
        conversation: ConversationId("c1".into()),
        message: MessageId("1".into()),
        poll,
    };
    c.apply_event("a:1", &changed);
    c.apply_event(
        "a:1",
        &Event::PinsChanged {
            conversation: ConversationId("c1".into()),
            pinned: vec![MessageId("1".into())],
        },
    );
    drop(c);
    let shown = rig.open().messages("a:1", "c1", 10);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].text, "Lunch?");
    assert!(
        shown[0].poll.is_none(),
        "a cached poll shows as its question"
    );
}

#[test]
fn a_flipped_byte_is_reported_and_the_rest_stays_readable() {
    let rig = Rig::new("cache-tamper");
    let c = rig.open();
    for i in 0..5 {
        c.store_messages(
            "a:1",
            &[msg(&i.to_string(), "c", &format!("message {i}"), T0 + i)],
        );
    }
    drop(c);
    let seg = rig.segments("a:1").remove(0);
    let mut raw = std::fs::read(&seg).unwrap();
    let flen = (raw.len() - segment::HEADER_LEN) / 5;
    raw[segment::HEADER_LEN + 2 * flen + 60] ^= 1;
    std::fs::write(&seg, raw).unwrap();
    let c = rig.open();
    assert_eq!(texts(&c, "a:1", "c").len(), 4);
    assert_eq!(c.status(&["a:1".into()])["a:1"].state, "altered");
}

#[test]
fn a_directory_copied_to_another_account_gives_nothing() {
    let rig = Rig::new("cache-swap");
    let c = rig.open();
    c.store_messages("a:1", &[msg("1", "c", "alice only", T0)]);
    c.store_messages("b:2", &[msg("1", "c", "bob only", T0)]);
    drop(c);
    let (a, b) = (
        rig.dir.join(encode_name("a:1")),
        rig.dir.join(encode_name("b:2")),
    );
    std::fs::remove_dir_all(&b).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    for e in std::fs::read_dir(&a).unwrap().flatten() {
        std::fs::copy(e.path(), b.join(e.file_name())).unwrap();
    }
    let c = rig.open();
    assert!(
        texts(&c, "b:2", "c").is_empty(),
        "alice's records do not open as bob's"
    );
    assert_eq!(texts(&c, "a:1", "c"), ["alice only"]);
}

#[test]
fn an_old_copy_of_the_directory_is_noticed_through_the_keyring_counter() {
    let rig = Rig::new("cache-rollback");
    let c = rig.open();
    c.store_messages("a:1", &[msg("1", "c", "one", T0)]);
    c.checkpoint();
    let old: Vec<(PathBuf, Vec<u8>)> = rig
        .segments("a:1")
        .into_iter()
        .map(|p| (p.clone(), std::fs::read(p).unwrap()))
        .collect();
    c.store_messages(
        "a:1",
        &[msg("2", "c", "two", T0 + 1), msg("3", "c", "three", T0 + 2)],
    );
    c.store_messages("a:1", &[msg("4", "c", "four", T0 + 3)]);
    c.checkpoint();
    drop(c);
    for (p, bytes) in old {
        std::fs::write(p, bytes).unwrap();
    }
    let counter = rig.keys.counter("a:1").unwrap();
    let c = rig.open();
    assert!(
        texts(&c, "a:1", "c").is_empty(),
        "an older copy is not used (docs/cache.md)"
    );
    assert_eq!(c.status(&["a:1".into()])["a:1"].state, "rolled-back");
    // Neither a checkpoint nor new records lower the keyring's counter, and what is stored
    // after the rollback is kept at the next start instead of being taken for another one.
    c.checkpoint();
    c.tick();
    assert_eq!(rig.keys.counter("a:1"), Some(counter));
    c.store_messages("a:1", &[msg("5", "c", "five", T0 + 4)]);
    c.checkpoint();
    assert!(rig.keys.counter("a:1").unwrap() > counter);
    drop(c);
    let c = rig.open();
    assert_eq!(texts(&c, "a:1", "c"), ["five"]);
    assert_eq!(c.status(&["a:1".into()])["a:1"].state, "ok");
}

#[test]
fn a_frame_cut_out_of_the_middle_of_the_log_is_reported() {
    let rig = Rig::new("cache-gap");
    let c = rig.open();
    for i in 0..5 {
        c.store_messages(
            "a:1",
            &[msg(&i.to_string(), "c", &format!("message {i}"), T0 + i)],
        );
    }
    c.checkpoint();
    drop(c);
    let seg = rig.segments("a:1").remove(0);
    let mut raw = std::fs::read(&seg).unwrap();
    let flen = (raw.len() - segment::HEADER_LEN) / 5;
    // Remove the third frame whole: every other frame still opens.
    let from = segment::HEADER_LEN + 2 * flen;
    raw.drain(from..from + flen);
    std::fs::write(&seg, raw).unwrap();
    let c = rig.open();
    assert_eq!(texts(&c, "a:1", "c").len(), 4);
    assert_eq!(c.status(&["a:1".into()])["a:1"].state, "altered");
}

#[test]
fn a_whole_segment_removed_from_the_middle_is_reported() {
    let rig = Rig::new("cache-gap-segment");
    let c = rig.open();
    let big = "x".repeat(1 << 20);
    for i in 0..30 {
        c.store_messages("a:1", &[msg(&i.to_string(), "c", &big, T0 + i)]);
    }
    c.checkpoint();
    drop(c);
    let segs = rig.segments("a:1");
    assert!(segs.len() >= 3, "{}", segs.len());
    std::fs::remove_file(&segs[1]).unwrap();
    let c = rig.open();
    assert_eq!(c.status(&["a:1".into()])["a:1"].state, "altered");
}

#[test]
fn a_truncated_log_keeps_what_is_whole_and_continues() {
    let rig = Rig::new("cache-truncated");
    let c = rig.open();
    for i in 0..3 {
        c.store_messages("a:1", &[msg(&i.to_string(), "c", &format!("m{i}"), T0 + i)]);
    }
    drop(c);
    let seg = rig.segments("a:1").remove(0);
    let raw = std::fs::read(&seg).unwrap();
    std::fs::write(&seg, &raw[..raw.len() - 20]).unwrap();
    let c = rig.open();
    assert_eq!(texts(&c, "a:1", "c"), ["m0", "m1"]);
    assert_eq!(
        c.status(&["a:1".into()])["a:1"].state,
        "ok",
        "a crash is no tampering"
    );
    c.store_messages("a:1", &[msg("9", "c", "after", T0 + 9)]);
    drop(c);
    assert_eq!(texts(&rig.open(), "a:1", "c"), ["m0", "m1", "after"]);
}

#[test]
fn a_wrong_key_starts_over_with_a_fresh_one() {
    let rig = Rig::new("cache-wrongkey");
    let c = rig.open();
    c.store_messages("a:1", &[msg("1", "c", "old data", T0)]);
    drop(c);
    rig.keys
        .store(
            "a:1",
            &KeyRecord {
                key: DataKey::generate().unwrap(),
                counter: 0,
            },
        )
        .unwrap();
    let c = rig.open();
    assert!(texts(&c, "a:1", "c").is_empty());
    c.store_messages("a:1", &[msg("2", "c", "new data", T0)]);
    drop(c);
    assert_eq!(texts(&rig.open(), "a:1", "c"), ["new data"]);
}

#[test]
fn a_missing_key_means_the_old_data_is_dropped() {
    let rig = Rig::new("cache-nokey");
    let c = rig.open();
    c.store_messages("a:1", &[msg("1", "c", "old data", T0)]);
    drop(c);
    rig.keys.delete("a:1").unwrap();
    let c = rig.open();
    assert!(texts(&c, "a:1", "c").is_empty());
    assert!(rig.segments("a:1").is_empty() || rig.size("a:1") <= 16);
}

#[test]
fn without_a_keyring_nothing_is_stored_and_the_state_says_so() {
    let rig = Rig::new("cache-nokeyring");
    rig.keys.down.store(true, Ordering::SeqCst);
    let c = rig.open();
    assert_eq!(c.store_messages("a:1", &[msg("1", "c", "plain", T0)]), 0);
    assert!(
        !rig.dir.join(encode_name("a:1")).exists(),
        "no file, no unencrypted fallback"
    );
    assert_eq!(c.status(&["a:1".into()])["a:1"].state, "no-keyring");
    // Asked again only after a while.
    rig.keys.down.store(false, Ordering::SeqCst);
    assert_eq!(c.store_messages("a:1", &[msg("1", "c", "plain", T0)]), 0);
    rig.set_time(T0 + KEYRING_RETRY_MS + 1);
    assert_eq!(c.store_messages("a:1", &[msg("1", "c", "plain", T0)]), 1);
    assert_eq!(c.status(&["a:1".into()])["a:1"].state, "ok");
}

#[test]
fn existing_data_is_kept_when_the_keyring_is_down_at_start() {
    let rig = Rig::new("cache-keyring-late");
    let c = rig.open();
    c.store_messages("a:1", &[msg("1", "c", "kept", T0)]);
    drop(c);
    let size = rig.size("a:1");
    rig.keys.down.store(true, Ordering::SeqCst);
    let c = rig.open();
    assert_eq!(c.status(&["a:1".into()])["a:1"].state, "no-keyring");
    assert_eq!(rig.size("a:1"), size);
    rig.keys.down.store(false, Ordering::SeqCst);
    rig.set_time(T0 + KEYRING_RETRY_MS + 1);
    assert_eq!(texts(&c, "a:1", "c"), ["kept"]);
}

#[test]
fn retention_prunes_with_the_injected_clock_and_stays_pruned() {
    let rig = Rig::new("cache-retention");
    let c = rig.open();
    c.set_retention("a:1", Retention::Days7);
    c.store_messages(
        "a:1",
        &[
            msg("old", "c", "old news", T0 - 6 * DAY),
            msg("new", "c", "fresh", T0 - DAY),
        ],
    );
    // A message that is already too old is not stored at all.
    assert_eq!(
        c.store_messages("a:1", &[msg("ancient", "c", "ancient", T0 - 20 * DAY)]),
        0
    );
    assert_eq!(texts(&c, "a:1", "c"), ["old news", "fresh"]);
    rig.set_time(T0 + 2 * DAY);
    c.tick();
    assert_eq!(texts(&c, "a:1", "c"), ["fresh"]);
    drop(c);
    assert_eq!(
        texts(&rig.open(), "a:1", "c"),
        ["fresh"],
        "the prune is in the log"
    );
    // Pruning at the start, too.
    rig.set_time(T0 + 30 * DAY);
    assert!(texts(&rig.open(), "a:1", "c").is_empty());
}

const HOUR: i64 = 3_600_000;

#[test]
fn the_short_periods_remove_messages_when_the_clock_passes_them() {
    for (retention, period) in [
        (Retention::Hour1, HOUR),
        (Retention::Day1, DAY),
        (Retention::Days90, 90 * DAY),
    ] {
        let rig = Rig::new(&format!("cache-period-{period}"));
        let c = rig.open();
        c.set_retention("a:1", retention);
        c.store_messages(
            "a:1",
            &[
                msg("m1", "c", "first", T0 - period / 2),
                msg("m2", "c", "second", T0 - period / 4),
            ],
        );
        assert_eq!(texts(&c, "a:1", "c"), ["first", "second"]);
        // Just before the first one is due: still there. The sweep runs on every tick.
        rig.set_time(T0 + period / 2 - 1);
        c.tick();
        assert_eq!(texts(&c, "a:1", "c"), ["first", "second"], "{retention:?}");
        rig.set_time(T0 + period / 2 + 1);
        c.tick();
        assert_eq!(texts(&c, "a:1", "c"), ["second"], "{retention:?}");
        // The search index is purged with it.
        let found = c.search("first", &Filters::default(), 10).0;
        assert!(found.hits.is_empty(), "{retention:?}: still found");
        rig.set_time(T0 + 2 * period);
        c.tick();
        assert!(texts(&c, "a:1", "c").is_empty());
        assert_eq!(c.indexed(), 0);
    }
}

#[test]
fn expired_messages_leave_the_disk_and_the_old_files_are_gone() {
    let rig = Rig::new("cache-expire-disk");
    let c = rig.open();
    c.set_retention("a:1", Retention::Day1);
    let marker = "needle-text-that-must-not-stay";
    c.store_messages("a:1", &[msg("m1", "c", marker, T0 - HOUR)]);
    c.store_messages("a:1", &[msg("m2", "c", "later", T0)]);
    let before = rig.segments("a:1");
    assert!(!before.is_empty());
    rig.set_time(T0 + DAY);
    c.tick();
    assert_eq!(texts(&c, "a:1", "c"), ["later"]);
    // The files were rewritten: none of the old file names is left.
    for old in &before {
        assert!(!old.exists(), "{old:?} was not removed");
    }
    assert!(!rig.segments("a:1").is_empty());
    drop(c);
    assert_eq!(texts(&rig.open(), "a:1", "c"), ["later"]);
}

#[test]
fn locking_drops_the_keys_and_the_index_and_unlocking_brings_them_back() {
    let rig = Rig::new("cache-lock");
    let c = rig.open();
    c.set_retention("a:1", Retention::Forever);
    c.store_messages("a:1", &[msg("m1", "c", "kept apart", T0)]);
    assert_eq!(c.indexed(), 1);
    c.set_locked(true);
    // Nothing is served and nothing is stored while the lock is on.
    assert!(texts(&c, "a:1", "c").is_empty());
    assert_eq!(
        c.store_messages("a:1", &[msg("m2", "c", "while locked", T0)]),
        0
    );
    c.lock_keys();
    assert!(c.is_locked());
    assert_eq!(c.indexed(), 0);
    assert!(c.search("kept", &Filters::default(), 10).0.hits.is_empty());
    let loads = rig.keys.loads();
    // Unlock: the key is read from the keyring again and the index is rebuilt.
    let (tx, rx) = std::sync::mpsc::channel();
    c.unlock(move || {
        let _ = tx.send(());
    });
    rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
    assert!(!c.is_locked());
    assert!(rig.keys.loads() > loads, "the key was not read again");
    assert_eq!(texts(&c, "a:1", "c"), ["kept apart"]);
    assert_eq!(c.indexed(), 1);
}

#[test]
fn the_default_is_30_days_and_forever_keeps_everything() {
    let rig = Rig::new("cache-default");
    let c = rig.open();
    assert_eq!(c.retention("a:1"), Retention::Days30);
    assert_eq!(
        c.store_messages("a:1", &[msg("1", "c", "old", T0 - 40 * DAY)]),
        0
    );
    c.set_retention("a:1", Retention::Forever);
    assert_eq!(
        c.store_messages("a:1", &[msg("1", "c", "old", T0 - 4000 * DAY)]),
        1
    );
    rig.set_time(T0 + 5000 * DAY);
    c.tick();
    assert_eq!(texts(&c, "a:1", "c"), ["old"]);
    // The setting is remembered.
    drop(c);
    assert_eq!(rig.open().retention("a:1"), Retention::Forever);
}

#[test]
fn off_stores_nothing_and_wipes_what_exists_at_once() {
    let rig = Rig::new("cache-off");
    let c = rig.open();
    c.store_messages("a:1", &[msg("1", "c", "stored", T0)]);
    assert!(rig.dir.join(encode_name("a:1")).exists());
    c.set_retention("a:1", Retention::Off);
    assert!(!rig.dir.join(encode_name("a:1")).exists());
    assert!(rig.keys.accounts().is_empty(), "the key goes too");
    assert_eq!(c.indexed(), 0);
    assert_eq!(c.store_messages("a:1", &[msg("2", "c", "more", T0)]), 0);
    assert!(!rig.dir.join(encode_name("a:1")).exists());
    assert_eq!(c.status(&["a:1".into()])["a:1"].state, "off");
}

#[test]
fn a_shorter_retention_prunes_at_once() {
    let rig = Rig::new("cache-shorter");
    let c = rig.open();
    c.set_retention("a:1", Retention::Year);
    c.store_messages(
        "a:1",
        &[
            msg("1", "c", "ten days", T0 - 10 * DAY),
            msg("2", "c", "one day", T0 - DAY),
        ],
    );
    c.set_retention("a:1", Retention::Days7);
    assert_eq!(texts(&c, "a:1", "c"), ["one day"]);
}

#[test]
fn clearing_one_account_leaves_the_others() {
    let rig = Rig::new("cache-clear");
    let c = rig.open();
    c.set_retention("a:1", Retention::Days7);
    c.store_messages("a:1", &[msg("1", "c", "alpha", T0)]);
    c.store_messages("b:2", &[msg("1", "c", "beta", T0)]);
    c.wipe_account("a:1");
    assert!(texts(&c, "a:1", "c").is_empty());
    assert_eq!(texts(&c, "b:2", "c"), ["beta"]);
    assert_eq!(rig.keys.accounts(), ["b:2"]);
    assert_eq!(c.retention("a:1"), Retention::Days7, "the setting stays");
    c.clear_all();
    assert!(rig.keys.accounts().is_empty());
    assert_eq!(c.indexed(), 0);
}

#[test]
fn removing_an_account_forgets_its_setting_and_wiping_everything_leaves_no_trace() {
    let rig = Rig::new("cache-wipe");
    let c = rig.open();
    c.set_retention("gone:1", Retention::Year);
    c.store_messages("a:1", &[msg("1", "c", "alpha", T0)]);
    c.store_messages("b:2", &[msg("1", "c", "beta", T0)]);
    c.remove_account("a:1");
    assert!(!rig.dir.join(encode_name("a:1")).exists());
    assert_eq!(c.retention("a:1"), Retention::DEFAULT);
    // An account with a key but no directory (and one the cache never saw).
    rig.keys
        .store(
            "x:3",
            &KeyRecord {
                key: DataKey::generate().unwrap(),
                counter: 0,
            },
        )
        .unwrap();
    c.wipe_everything(&["x:3".into(), "unknown:4".into()]);
    assert!(rig.keys.accounts().is_empty());
    assert!(!rig.dir.exists());
    assert_eq!(c.indexed(), 0);
    assert!(c.search("beta", &Filters::default(), 10).0.hits.is_empty());
}

#[test]
fn account_names_cannot_escape_the_directory() {
    for name in ["../x", "a/b", "a:1", "..", ".hidden", "ä", "settings.json"] {
        let enc = encode_name(name);
        assert!(!enc.contains(['/', '.', ':']), "{enc}");
        assert_eq!(decode_name(&enc).as_deref(), Some(name));
    }
    assert_eq!(decode_name("%zz"), None);
    assert_eq!(decode_name(""), None);
}

#[test]
fn the_memory_bound_holds_across_restarts() {
    let rig = Rig::new("cache-bound");
    let c = rig.open_with(100);
    c.set_retention("a:1", Retention::Forever);
    let page: Vec<Message> = (0..150)
        .map(|i| msg(&i.to_string(), "c", &format!("word{i}"), T0 - 1000 + i))
        .collect();
    c.store_messages("a:1", &page);
    assert!(c.indexed() <= 100, "{}", c.indexed());
    let newest = texts(&c, "a:1", "c").last().cloned();
    assert_eq!(newest.as_deref(), Some("word149"));
    drop(c);
    let c = rig.open_with(100);
    assert!(c.indexed() <= 100);
    assert_eq!(
        texts(&c, "a:1", "c").last().map(String::as_str),
        Some("word149")
    );
    assert!(
        c.search("word0", &Filters::default(), 5).0.hits.is_empty(),
        "the oldest are gone for good"
    );
}

#[test]
fn compaction_shrinks_the_log_and_keeps_the_state() {
    let rig = Rig::new("cache-compact");
    let c = rig.open();
    let big = "x".repeat(200);
    let mut one_round = 0;
    for round in 0..40 {
        let page: Vec<Message> = (0..50)
            .map(|i| msg(&i.to_string(), "c", &format!("{big} round{round}"), T0 + i))
            .collect();
        c.store_messages("a:1", &page);
        if round == 0 {
            one_round = rig.size("a:1");
        }
    }
    let after = rig.size("a:1");
    assert!(
        after < 30 * one_round,
        "compacted: {after} of {one_round} per round"
    );
    assert_eq!(c.messages("a:1", "c", 100).len(), 50);
    assert!(texts(&c, "a:1", "c")[0].ends_with("round39"));
    drop(c);
    let c = rig.open();
    assert_eq!(c.messages("a:1", "c", 100).len(), 50);
    assert!(texts(&c, "a:1", "c")[7].ends_with("round39"));
    assert_eq!(c.status(&["a:1".into()])["a:1"].state, "ok");
}

#[test]
fn the_keyring_counter_follows_the_log() {
    let rig = Rig::new("cache-counter");
    let c = rig.open();
    c.store_messages("a:1", &[msg("1", "c", "one", T0)]);
    let at_start = rig.keys.counter("a:1").unwrap();
    c.store_messages("a:1", &[msg("2", "c", "two", T0 + 1)]);
    c.tick();
    assert!(rig.keys.counter("a:1").unwrap() > at_start);
}

#[test]
fn search_spans_accounts_and_honours_the_account_filter() {
    let rig = Rig::new("cache-search");
    let c = rig.open();
    c.store_messages(
        "a:1",
        &[msg("1", "c", "Quarterly budget review", T0 - 1000)],
    );
    c.store_messages("b:2", &[msg("7", "k", "Budget für das Büro", T0 - 2000)]);
    let (all, building) = c.search("budget", &Filters::default(), 10);
    assert!(!building);
    assert_eq!(all.hits.len(), 2);
    assert_eq!(all.hits[0].account, "a:1");
    let only_b = Filters {
        accounts: vec!["b:2".into()],
        ..Filters::default()
    };
    let (f, _) = c.search("buro", &only_b, 10);
    assert_eq!((f.hits.len(), f.hits[0].conversation.as_str()), (1, "k"));
}

#[test]
fn around_gives_the_neighbours_of_a_message() {
    let rig = Rig::new("cache-around");
    let c = rig.open();
    let page: Vec<Message> = (0..30)
        .map(|i| msg(&format!("m{i:02}"), "c", "x", T0 + i))
        .collect();
    c.store_messages("a:1", &page);
    let ids: Vec<String> = c
        .around("a:1", "c", "m10", 3, 2)
        .into_iter()
        .map(|m| m.id.0)
        .collect();
    assert_eq!(ids, ["m07", "m08", "m09", "m10", "m11", "m12"]);
}

/// 100k synthetic messages: how long the index takes and how fast a query is.
/// Run with `cargo test -p whinchat-gui --release -- cache::tests::large --nocapture`.
#[test]
fn a_large_corpus_builds_and_answers_fast_enough() {
    const N: usize = 100_000;
    let words: Vec<String> = (0..4000)
        .map(|i| {
            format!(
                "{}{}",
                ["alpha", "beta", "gamma", "delta", "omega", "süd", "école"][i % 7],
                i
            )
        })
        .collect();
    let mut seed = 12345u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut ix = index::Index::new(DEFAULT_MAX_INDEXED);
    let t = thread_cpu();
    for n in 0..N {
        let len = 6 + (next() % 12) as usize;
        let text: Vec<&str> = (0..len)
            .map(|_| {
                // A skewed choice: few words are common.
                let r = (next() % 1000) as usize;
                &words[(r * r / 250) % words.len()][..]
            })
            .collect();
        let acct = ["a:1", "b:2", "c:3"][n % 3];
        ix.upsert(
            acct,
            &record::CachedMsg {
                id: n.to_string(),
                conv: format!("conv{}", n % 40),
                sender: format!("Person {}", n % 25),
                sender_id: None,
                text: text.join(" "),
                sent_ms: T0 - (n as i64) * 60_000,
                seen_ms: T0,
                attachments: vec![],
                from_me: false,
                edited: false,
                mentions_me: false,
            },
        );
    }
    let build = thread_cpu() - t;
    assert_eq!(ix.live(), N);
    let queries = [
        "alpha0",
        "alpha0 beta1",
        "\"alpha0 beta\"",
        "gam",
        "süd5 école6",
        "omega",
        "zzzz",
    ];
    let mut worst = std::time::Duration::ZERO;
    for q in queries {
        let t = thread_cpu();
        let f = ix.search(q, &Filters::default(), 50, T0);
        let took = thread_cpu() - t;
        worst = worst.max(took);
        println!(
            "cache perf: query {q:?}: {} of {} hits in {:?}",
            f.hits.len(),
            f.total,
            took
        );
    }
    println!("cache perf: {N} messages indexed in {build:?}, worst query {worst:?} (CPU time)");
    // Generous bounds for a debug build. CPU time of this thread, not the wall clock: other
    // processes on a busy machine do not count against it, a slower algorithm still does.
    assert!(build.as_secs() < 120, "{build:?}");
    assert!(worst.as_millis() < 2000, "{worst:?}");
}

/// The CPU time this thread has used.
fn thread_cpu() -> std::time::Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid, writable `timespec`; the clock id is a constant.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut ts) };
    assert_eq!(rc, 0, "the thread's CPU clock");
    std::time::Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

// ---- key rotation ----

fn key_of(rig: &Rig, account: &str) -> KeyRecord {
    rig.keys.load(account).unwrap().unwrap()
}

/// Reads the log of an account under `key`: how many frames open.
fn frames_under(rig: &Rig, account: &str, key: &DataKey) -> usize {
    let (_, report) = segment::AccountStore::open(
        &rig.dir.join(encode_name(account)),
        account,
        key.clone(),
        &mut |_| {},
    )
    .unwrap();
    report.good
}

fn filled(rig: &Rig) -> Cache {
    let c = rig.open();
    c.store_messages(
        "a:1",
        &[
            msg("1", "c", "alpha rotation word", T0 - 2000),
            msg("2", "c", "beta", T0 - 1000),
        ],
    );
    c.store_conversations("a:1", &[conv("c", "Team")]);
    c.store_messages("b:2", &[msg("9", "d", "gamma other account", T0)]);
    c.checkpoint();
    c
}

fn no_leftovers(rig: &Rig) {
    assert!(!rig.dir.join(JOURNAL_FOR_TESTS).exists(), "journal");
    assert!(!rig.dir.join(".rotation").exists(), "work folder");
    assert_eq!(
        rig.keys.accounts(),
        ["a:1", "b:2"],
        "only the account keys are left"
    );
}

const JOURNAL_FOR_TESTS: &str = "rotation.journal";

#[test]
fn rotation_gives_new_keys_and_the_old_ones_open_nothing() {
    let rig = Rig::new("cache-rotate");
    let c = filled(&rig);
    let (old_a, old_b) = (key_of(&rig, "a:1"), key_of(&rig, "b:2"));
    assert!(frames_under(&rig, "a:1", &old_a.key) > 0);
    let report = c.rotate_keys().unwrap();
    assert_eq!((report.rotated, report.skipped), (2, 0));
    no_leftovers(&rig);
    let (new_a, new_b) = (key_of(&rig, "a:1"), key_of(&rig, "b:2"));
    assert_ne!(old_a.key.to_hex().as_str(), new_a.key.to_hex().as_str());
    assert_ne!(old_b.key.to_hex().as_str(), new_b.key.to_hex().as_str());
    // The old key opens nothing any more; the new one opens everything.
    assert_eq!(frames_under(&rig, "a:1", &old_a.key), 0);
    assert!(frames_under(&rig, "a:1", &new_a.key) >= 2);
    // A wrong key (the other account's) does not open it either.
    assert_eq!(frames_under(&rig, "a:1", &new_b.key), 0);
    // The counter never went down.
    assert!(new_a.counter >= old_a.counter);
    // Search works at once and after a restart; new records go in under the new key.
    let found = |c: &Cache, q: &str| c.search(q, &Filters::default(), 10).0.hits.len();
    assert_eq!(found(&c, "rotation"), 1);
    c.store_messages("a:1", &[msg("3", "c", "delta after rotation", T0 + 1)]);
    c.checkpoint();
    drop(c);
    let again = rig.open();
    assert_eq!(
        texts(&again, "a:1", "c"),
        ["alpha rotation word", "beta", "delta after rotation"]
    );
    assert_eq!(texts(&again, "b:2", "d"), ["gamma other account"]);
    assert_eq!(found(&again, "rotation"), 2);
    assert_eq!(
        again.status(&["a:1".into(), "b:2".into()])["a:1"].state,
        "ok"
    );
    assert_eq!(again.conversations("a:1")[0].title, "Team");
    // The files hold no plain text.
    for p in rig.segments("a:1") {
        let raw = std::fs::read(p).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("alpha"));
    }
}

#[test]
fn a_crash_at_any_step_of_a_rotation_loses_nothing_and_leaves_no_litter() {
    let mut finished = false;
    for steps in 0..40 {
        let rig = Rig::new(&format!("cache-rotate-crash-{steps}"));
        let c = filled(&rig);
        let before = (key_of(&rig, "a:1"), key_of(&rig, "b:2"));
        let result = c.rotate_keys_crashing_after(steps);
        drop(c); // the program ends here
        // The next start finishes or takes back the rotation.
        let again = rig.open();
        let who = format!("crash after {steps} steps");
        assert_eq!(
            texts(&again, "a:1", "c"),
            ["alpha rotation word", "beta"],
            "{who}"
        );
        assert_eq!(texts(&again, "b:2", "d"), ["gamma other account"], "{who}");
        assert_eq!(again.status(&["a:1".into()])["a:1"].state, "ok", "{who}");
        no_leftovers(&rig);
        // Whatever happened, the key in the keyring opens the files (and the other way round).
        let now = key_of(&rig, "a:1");
        assert!(frames_under(&rig, "a:1", &now.key) >= 2, "{who}");
        if result.is_ok() {
            finished = true;
            assert_ne!(before.0.key.to_hex().as_str(), now.key.to_hex().as_str());
            break;
        }
        // And it can be rotated again.
        again.rotate_keys().unwrap();
        no_leftovers(&rig);
    }
    assert!(finished, "the loop covers every step of a rotation");
}

#[test]
fn a_commit_that_fails_keeps_the_cache_closed_until_the_journal_is_finished() {
    let mut checked = 0;
    for steps in 0..40 {
        let rig = Rig::new(&format!("cache-rotate-commit-fails-{steps}"));
        let c = filled(&rig);
        if c.rotate_keys_crashing_after(steps).is_ok() {
            break;
        }
        let journal = std::fs::read_to_string(rig.dir.join("rotation.journal")).unwrap_or_default();
        // Cut off inside the commit: a next key is still waiting.
        let unfinished = rig
            .keys
            .accounts()
            .iter()
            .any(|a| a.starts_with("rot-next:"));
        if journal.contains("\"commit\"") && unfinished {
            checked += 1;
            assert!(
                c.0.rotation_pending.load(Ordering::SeqCst),
                "a commit cut off after {steps} steps"
            );
        }
    }
    assert!(checked > 0);
}

#[test]
fn an_unreachable_keyring_stops_a_rotation_and_changes_nothing() {
    let rig = Rig::new("cache-rotate-nokeyring");
    let c = filled(&rig);
    let before = key_of(&rig, "a:1");
    rig.keys.down.store(true, Ordering::SeqCst);
    assert_eq!(c.rotate_keys(), Err(RotateError::Failed));
    rig.keys.down.store(false, Ordering::SeqCst);
    assert_eq!(
        key_of(&rig, "a:1").key.to_hex().as_str(),
        before.key.to_hex().as_str()
    );
    assert_eq!(texts(&c, "a:1", "c").len(), 2);
    no_leftovers(&rig);
}

#[test]
fn forgetting_the_memory_empties_the_index_and_the_next_load_brings_it_back() {
    let rig = Rig::new("cache-forget");
    let c = filled(&rig);
    let found = |c: &Cache| c.search("rotation", &Filters::default(), 10).0.hits.len();
    assert_eq!(found(&c), 1);
    c.forget_memory();
    assert_eq!((found(&c), c.indexed()), (0, 0));
    // The files and the keys are untouched; the keyring opens them again.
    c.load_all();
    assert_eq!(found(&c), 1);
    assert_eq!(texts(&c, "b:2", "d"), ["gamma other account"]);
}

#[test]
fn an_organisations_limit_caps_the_choice_and_what_was_chosen_before() {
    let rig = Rig::new("cache-limit");
    let c = rig.open();
    c.set_retention("a:1", Retention::Forever);
    assert_eq!(c.retention("a:1"), Retention::Forever);
    drop(c);
    // The limit applies to a choice that was made before it...
    let c = rig.open_limited(30);
    assert_eq!(c.retention("a:1"), Retention::Days30);
    // ...and to the next choice.
    c.set_retention("a:1", Retention::Year);
    assert_eq!(c.retention("a:1"), Retention::Days30);
    c.set_retention("a:1", Retention::Days7);
    assert_eq!(c.retention("a:1"), Retention::Days7);
    drop(c);
    // Below 7 days the shorter steps are left; at 0 days the cache is off.
    assert_eq!(rig.open_limited(3).retention("a:1"), Retention::Day1);
    assert_eq!(rig.open_limited(0).retention("a:1"), Retention::Off);
    // Without the limit the person's own setting is back.
    assert_eq!(rig.open().retention("a:1"), Retention::Days7);
}

#[test]
fn a_run_of_large_messages_is_written_whole_and_compacts_and_rotates() {
    let rig = Rig::new("cache-large-run");
    let c = rig.open();
    // 100 messages whose stored form (control characters as \u00XX) is far over 4 MiB together.
    let text = "\u{1}".repeat(20_000);
    let list: Vec<Message> = (0..100)
        .map(|i| msg(&format!("m{i:03}"), "c", &text, T0 - 1000 + i))
        .collect();
    assert_eq!(c.store_messages("a:1", &list), 100);
    let accounts = vec!["a:1".to_string()];
    assert_eq!(c.status(&accounts)["a:1"].state, "ok");
    assert!(c.rotate_keys().is_ok());
    drop(c);
    let again = rig.open();
    assert_eq!(texts(&again, "a:1", "c").len(), 100);
    assert_eq!(again.status(&accounts)["a:1"].state, "ok");
}
