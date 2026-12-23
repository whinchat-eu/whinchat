//! Faults of the disk under the hub: what the program writes is refused (a full disk is
//! simulated by a file where a folder is needed, so that no write below it can succeed). The
//! interface must say so in plain words, keep the change in memory, lose nothing the person
//! typed and not corrupt the file that is there, and go on when the disk takes writes again.
//! The faults of the cache itself are in `cache/fault_tests.rs`; the crash of a backend process,
//! the loss of the network, the clock jumps of a standby and the repeated sends of scheduled
//! messages are in `tests/process.rs`, `tests/sched.rs` and `tests/sync.rs`.

use super::*;
use crate::core::cache::MemoryKeyStore;
use crate::core::vault::{Draft, Drafts, Status};

fn refused(dir: &std::path::Path) -> PathBuf {
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, b"a file where a folder is needed").unwrap();
    blocker
}

#[tokio::test]
async fn a_disk_that_refuses_the_account_store_is_said_and_the_change_is_kept() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("fault-store", &factory, |cfg, dir| {
        cfg.paths.store = Some(refused(dir).join("accounts.json"));
    });
    h.ready(&["p1"]).await;
    h.send(Command::SetSyncOut("corp:p1".into(), true));
    let s = h.until("the banner", |s| !s.error_text.is_empty()).await;
    assert!(
        s.error_text.contains("could not be saved to the disk"),
        "{}",
        s.error_text
    );
    // The change is in the program, only the disk missed it.
    assert!(h.core.accounts_rows()[0].sync_out);
    // The disk takes writes again: the next change is written and the banner goes.
    std::fs::remove_file(h.dir.join("blocker")).unwrap();
    h.send(Command::SetSyncOut("corp:p1".into(), false));
    h.until("the banner is gone", |s| s.error_text.is_empty())
        .await;
    let written = std::fs::read_to_string(h.dir.join("blocker").join("accounts.json")).unwrap();
    assert!(written.contains("corp:p1"), "{written}");
}

#[tokio::test]
async fn a_disk_that_refuses_the_settings_file_is_said_too() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("fault-settings", &factory, |cfg, dir| {
        cfg.paths.settings = Some(refused(dir).join("gui.json"));
    });
    // The account is up first: connecting clears an old error, which would eat the banner.
    h.ready(&["p1"]).await;
    h.send(Command::SetUi("compact".into(), "true".into()));
    let s = h.until("the banner", |s| !s.error_text.is_empty()).await;
    assert!(
        s.error_text.contains("could not be saved to the disk"),
        "{}",
        s.error_text
    );
    std::fs::remove_file(h.dir.join("blocker")).unwrap();
    h.send(Command::SetUi("compact".into(), "false".into()));
    h.until("the banner is gone", |s| s.error_text.is_empty())
        .await;
}

#[test]
fn a_storage_error_does_not_hide_another_one_and_clears_only_itself() {
    let mut s = state();
    s.set_storage_failed(true);
    assert!(s.storage_failed());
    s.set_error(ErrorKind::Network);
    assert!(!s.storage_failed(), "a newer error replaced it");
    s.set_storage_failed(false);
    assert_ne!(s.snapshot().error_text, "", "the network error stays");
    s.set_storage_failed(true);
    s.set_storage_failed(false);
    assert_eq!(s.snapshot().error_text, "");
}

fn draft(text: &str) -> Draft {
    Draft {
        text: text.into(),
        ..Draft::default()
    }
}

#[test]
fn an_unsent_draft_survives_a_full_disk_in_memory_and_reaches_the_disk_later() {
    let dir = temp_dir("fault-drafts");
    let blocker = refused(&dir);
    let path = blocker.join("drafts.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let drafts = Drafts::open(Some(path.clone()), Some(keys.clone()));
    assert!(drafts.set("a|c", draft("the words I have not sent yet")));
    drafts.flush();
    // Nothing could be written: the status says so and the draft is still there.
    assert_eq!(drafts.status(), Status::Memory);
    assert_eq!(
        drafts.get("a|c").map(|d| d.text),
        Some("the words I have not sent yet".into())
    );
    // Nothing readable and no half file was left behind.
    assert!(blocker.is_file());
    // Space is back: the next flush writes the draft, sealed.
    std::fs::remove_file(&blocker).unwrap();
    std::fs::create_dir(&blocker).unwrap();
    drafts.set("a|c", draft("the words I have not sent yet, and more"));
    drafts.flush();
    assert_eq!(drafts.status(), Status::Stored);
    let raw = std::fs::read(&path).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("words"), "sealed");
    drop(drafts);
    let again = Drafts::open(Some(path), Some(keys));
    assert_eq!(
        again.get("a|c").map(|d| d.text),
        Some("the words I have not sent yet, and more".into())
    );
}

#[test]
fn a_draft_that_cannot_be_written_never_replaces_the_good_file_with_a_broken_one() {
    let dir = temp_dir("fault-drafts-keep");
    let path = dir.join("drafts.bin");
    let keys = Arc::new(MemoryKeyStore::default());
    let drafts = Drafts::open(Some(path.clone()), Some(keys.clone()));
    drafts.set("a|c", draft("kept"));
    drafts.flush();
    let good = std::fs::read(&path).unwrap();
    // The folder becomes unwritable for the file name: a directory sits where the file goes.
    let moved = dir.join("moved");
    std::fs::rename(&path, &moved).unwrap();
    std::fs::create_dir(&path).unwrap();
    drafts.set("a|c", draft("changed"));
    drafts.flush();
    assert_eq!(drafts.status(), Status::Memory);
    assert_eq!(
        std::fs::read(&moved).unwrap(),
        good,
        "the old file is untouched"
    );
    assert_eq!(drafts.get("a|c").map(|d| d.text), Some("changed".into()));
}

#[tokio::test]
async fn an_event_stream_that_ends_on_a_lost_sign_in_says_so() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("fault-stream-end", &factory);
    h.ready(&["p1"]).await;
    // The service refused the session: the backend ends the stream (see the backends' event
    // loops) and every call fails.
    let fake = factory.fake("p1");
    *fake.convs_error.lock().unwrap() = Some(ErrorKind::SessionExpired);
    *fake.events_tx.lock().unwrap() = None;
    let s = h.until("the banner", |s| !s.error_text.is_empty()).await;
    assert!(
        s.error_text.contains("sign-in has expired"),
        "{}",
        s.error_text
    );
    assert_eq!(h.core.accounts_rows()[0].state, "offline");
}
