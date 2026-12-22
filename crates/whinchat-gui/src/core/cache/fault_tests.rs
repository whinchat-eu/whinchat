//! Faults of the disk under the cache: a full disk, a folder that cannot be made, damaged
//! files. The cache must start, say what is wrong in plain terms, never blame the keyring for a
//! disk, and lose nothing that the disk can still take. Nothing here touches a real profile or
//! the real keyring.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use whinchat_protocol::{ConversationId, Message, MessageId, Sender};

use super::segment::inject;
use super::*;
use crate::core::settings::temp_dir;

const T0: i64 = 2_000 * 86_400_000;
const ACCT: &str = "a:1";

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

    fn open(&self) -> Cache {
        let clock = self.clock.clone();
        let c = Cache::new(Config {
            dir: self.dir.clone(),
            keys: self.keys.clone(),
            clock: Arc::new(move || clock.load(Ordering::SeqCst)),
            max_indexed: DEFAULT_MAX_INDEXED,
            max_days: None,
        });
        c.load_all();
        c
    }

    fn later(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }

    fn segments(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(self.dir.join(encode_name(ACCT)))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "wcs"))
            .collect();
        v.sort();
        v
    }
}

fn msg(id: &str, text: &str) -> Message {
    Message {
        id: MessageId(id.into()),
        conversation: ConversationId("c".into()),
        sender: Sender {
            id: None,
            name: "Ada Lovelace".into(),
        },
        text: text.into(),
        sent_at_ms: Some(T0 - 1000 + id.bytes().map(i64::from).sum::<i64>()),
        ..Message::default()
    }
}

fn texts(c: &Cache) -> Vec<String> {
    c.messages(ACCT, "c", 100)
        .into_iter()
        .map(|m| m.text)
        .collect()
}

fn state(c: &Cache) -> &'static str {
    c.status(&[ACCT.to_string()])[ACCT].state
}

#[test]
fn a_write_that_stops_half_way_does_not_poison_the_next_ones() {
    let rig = Rig::new("cache-fault-half");
    let c = rig.open();
    c.store_messages(ACCT, &[msg("1", "first")]);
    // The disk fills up in the middle of a frame.
    inject::full_disk_after(Some(17));
    c.store_messages(ACCT, &[msg("2", "second")]);
    assert_eq!(state(&c), "write-failed", "the settings page says so");
    assert_eq!(
        texts(&c),
        ["first", "second"],
        "what is in memory is still shown and searched"
    );
    // Space is back: the next write goes through and the log is written again from memory, so
    // the message the disk missed comes back too.
    inject::full_disk_after(None);
    rig.later(2 * HEAL_RETRY_MS);
    c.store_messages(ACCT, &[msg("3", "third")]);
    assert_eq!(state(&c), "ok");
    drop(c);
    let c = rig.open();
    assert_eq!(texts(&c), ["first", "second", "third"]);
    assert_eq!(state(&c), "ok", "a full disk is not tampering");
}

#[test]
fn a_piece_of_a_frame_is_cut_off_before_the_next_one_is_written() {
    // Without the repair the next frame follows the piece and the reader takes the log for
    // damaged from there on: everything after the failure would be lost at the next start.
    let rig = Rig::new("cache-fault-piece");
    let c = rig.open();
    c.store_messages(ACCT, &[msg("1", "first")]);
    inject::full_disk_after(Some(40));
    c.store_messages(ACCT, &[msg("2", "lost on disk")]);
    inject::full_disk_after(None);
    // No time passes: the whole-log rewrite is not due yet, only the plain append is tried.
    c.store_messages(ACCT, &[msg("3", "third")]);
    drop(c);
    let c = rig.open();
    let all = texts(&c);
    assert!(all.contains(&"first".to_string()), "{all:?}");
    assert!(all.contains(&"third".to_string()), "{all:?}");
    assert_eq!(state(&c), "ok", "{all:?}");
}

#[test]
fn a_disk_that_takes_nothing_says_write_failed_not_no_keyring() {
    let rig = Rig::new("cache-fault-nofolder");
    // A file where the cache folder should be: no folder can be made below it.
    std::fs::create_dir_all(rig.dir.parent().unwrap()).unwrap();
    std::fs::write(&rig.dir, b"not a folder").unwrap();
    let c = rig.open();
    assert_eq!(c.store_messages(ACCT, &[msg("1", "hello")]), 0);
    assert_eq!(state(&c), "write-failed");
    assert!(c.messages(ACCT, "c", 10).is_empty());
    // The disk is fine again; after the retry time the account opens and stores.
    std::fs::remove_file(&rig.dir).unwrap();
    rig.later(2 * DISK_RETRY_MS);
    assert_eq!(c.store_messages(ACCT, &[msg("2", "again")]), 1);
    assert_eq!(state(&c), "ok");
    drop(c);
    assert_eq!(texts(&rig.open()), ["again"]);
}

#[test]
fn a_keyring_that_is_down_is_still_called_a_keyring_problem() {
    let rig = Rig::new("cache-fault-keyring");
    rig.keys.down.store(true, Ordering::SeqCst);
    let c = rig.open();
    assert_eq!(c.store_messages(ACCT, &[msg("1", "hello")]), 0);
    assert_eq!(state(&c), "no-keyring");
}

#[test]
fn a_segment_of_garbage_is_dropped_and_new_messages_are_kept() {
    let rig = Rig::new("cache-fault-garbage");
    let c = rig.open();
    c.store_messages(ACCT, &[msg("1", "before")]);
    drop(c);
    let seg = rig.segments().remove(0);
    let len = std::fs::metadata(&seg).unwrap().len() as usize;
    // Deterministic noise of the same length.
    let noise: Vec<u8> = (0..len).map(|i| (i * 31 + 7) as u8).collect();
    std::fs::write(&seg, noise).unwrap();
    let c = rig.open();
    assert!(texts(&c).is_empty());
    assert_eq!(state(&c), "altered", "the person is told");
    c.store_messages(ACCT, &[msg("2", "after")]);
    drop(c);
    assert_eq!(texts(&rig.open()), ["after"]);
}

#[test]
fn empty_and_stray_files_in_the_account_folder_are_harmless() {
    let rig = Rig::new("cache-fault-stray");
    let c = rig.open();
    c.store_messages(ACCT, &[msg("1", "kept")]);
    drop(c);
    let dir = rig.dir.join(encode_name(ACCT));
    std::fs::write(dir.join("seg-00000007.wcs"), b"").unwrap();
    std::fs::write(dir.join("notes.txt"), b"stray").unwrap();
    std::fs::write(dir.join("seg-00000009.wcs.tmp"), b"half").unwrap();
    std::fs::create_dir(dir.join("seg-00000008.wcs")).unwrap();
    let c = rig.open();
    assert_eq!(texts(&c), ["kept"]);
    c.store_messages(ACCT, &[msg("2", "more")]);
    drop(c);
    assert_eq!(texts(&rig.open()), ["kept", "more"]);
}

#[test]
fn damaged_settings_and_journal_files_do_not_stop_the_start() {
    let rig = Rig::new("cache-fault-settings");
    std::fs::create_dir_all(&rig.dir).unwrap();
    for junk in [
        &b"{\"retention\": {\"a:1\": "[..],
        &[0xff, 0xfe, 0x00][..],
        &b""[..],
    ] {
        std::fs::write(rig.dir.join("settings.json"), junk).unwrap();
        std::fs::write(rig.dir.join("rotation.journal"), junk).unwrap();
        let c = rig.open();
        assert_eq!(c.store_messages(ACCT, &[msg("1", "x")]), 1);
        assert_eq!(c.retention(ACCT), Retention::DEFAULT);
        c.clear_all();
    }
}

#[test]
fn a_log_with_a_cut_off_end_and_a_full_disk_together_keeps_what_is_whole() {
    let rig = Rig::new("cache-fault-both");
    let c = rig.open();
    for i in 0..4 {
        c.store_messages(ACCT, &[msg(&i.to_string(), &format!("m{i}"))]);
    }
    drop(c);
    let seg = rig.segments().remove(0);
    let raw = std::fs::read(&seg).unwrap();
    std::fs::write(&seg, &raw[..raw.len() - 9]).unwrap();
    let c = rig.open();
    inject::full_disk_after(Some(5));
    c.store_messages(ACCT, &[msg("9", "new")]);
    inject::full_disk_after(None);
    drop(c);
    let c = rig.open();
    let all = texts(&c);
    assert_eq!(&all[..3], ["m0", "m1", "m2"], "{all:?}");
}
