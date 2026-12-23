//! Removing an account takes its data with it: the keyring entries, the cache, the account
//! entry, and what the sealed files held for it (but a scheduled message, which stays until the
//! person deletes it). The profile is the fixture of `upgrade.rs`
//! (two accounts with cache, a draft, a scheduled message and a bookmark of `corp:p1`); the
//! keyring is a store in memory that lists what is left.

use super::upgrade::{copy_dir, keyring, paths_in, source};
use super::*;
use crate::core::cache::{KeyStore, MemoryKeyStore};

fn start_on(dir: &TempDir, factory: &Arc<FakeFactory>, keys: &Arc<MemoryKeyStore>) -> Harness {
    let keys = keys.clone();
    start_in(dir.clone(), factory, move |cfg, d| {
        cfg.paths = paths_in(d);
        cfg.key_store = Some(keys as Arc<dyn KeyStore>);
    })
}

/// Every file below `dir`, with its text when it is one (sealed files are not).
fn files(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else {
            let text = std::fs::read(&p).map_or_else(
                |_| String::new(),
                |b| String::from_utf8_lossy(&b).into_owned(),
            );
            out.push((p.to_string_lossy().into_owned(), text));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_an_account_leaves_nothing_of_it_in_the_keyring_or_the_files() {
    let dir = temp_dir("removal");
    for sub in ["c", "d"] {
        copy_dir(&source("p11").join(sub), &dir.join(sub));
    }
    let keys = keyring("p11");
    assert!(keys.accounts().contains(&"corp:p1".to_string()));
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start_on(&dir, &factory, &keys);
    h.ready(&["p1", "p2"]).await;
    until_ok("draft", || !h.core.draft_of("corp:p1", "c2").is_empty()).await;
    // What there is of corp:p1 before.
    until_ok("bookmark", || {
        h.core.quick_bookmarks("", "", "").contains("corp:p1")
    })
    .await;
    until_ok("scheduled", || {
        h.core.sched_view().items_json.contains("corp:p1")
    })
    .await;
    // An OpenPGP setting and an MLS session of one of its conversations (sealed files).
    let pgp = h.core.pgp();
    pgp.set_enabled(true);
    pgp.set_conv("corp:p1|c2", true, &[], None);
    assert_eq!(pgp.plan("corp:p1|c2"), crate::core::pgp::Plan::Encrypt);
    let mls = h.core.mls();
    mls.set_enabled(true);
    mls.start("corp:p1|c2").unwrap();
    assert_ne!(mls.plan("corp:p1|c2"), crate::core::mls::Plan::Plain);
    let mut before = Vec::new();
    files(&dir, &mut before);
    assert!(before.iter().any(|(p, _)| p.contains("corp%3Ap1")));
    assert!(before.iter().any(|(_, t)| t.contains("corp:p1")));
    h.send(Command::SignOut("corp:p1".into()));
    until_ok("removed", || h.core.accounts_rows().len() == 1).await;
    h.idle().await;
    h.core.shutdown();
    drop(h);

    // The keyring: the entries of the other account and of the shared lists, none of corp:p1.
    let left = keys.accounts();
    assert!(
        left.iter().all(|k| !k.contains("p1")),
        "keyring entries left: {left:?}"
    );
    assert!(left.contains(&"corp:p2".to_string()), "{left:?}");
    // The files: no folder of the account, and no readable file that names it.
    let mut all = Vec::new();
    files(&dir, &mut all);
    let named: Vec<_> = all
        .iter()
        .filter(|(p, t)| p.contains("corp%3Ap1") || t.contains("corp:p1"))
        .map(|(p, _)| p.clone())
        .collect();
    assert!(named.is_empty(), "files that still name corp:p1: {named:?}");

    // The sealed lists, read again: nothing of the account in them.
    let h = start_on(&dir, &FakeFactory::new(&["p2"]), &keys);
    until_ok("one account", || h.core.accounts_rows().len() == 1).await;
    assert_eq!(h.core.draft_of("corp:p1", "c2"), "", "draft");
    assert!(
        !h.core.quick_bookmarks("", "", "").contains("corp:p1"),
        "bookmark"
    );
    assert_eq!(
        h.core.pgp().plan("corp:p1|c2"),
        crate::core::pgp::Plan::Plain,
        "OpenPGP setting"
    );
    assert_eq!(
        h.core.mls().plan("corp:p1|c2"),
        crate::core::mls::Plan::Plain,
        "MLS session"
    );
    // A scheduled message of the account stays on purpose, marked as one that cannot be sent,
    // so its text is not lost without a word; the person deletes it (`docs/scheduling-rules.md`).
    let sched: serde_json::Value = serde_json::from_str(&h.core.sched_view().items_json).unwrap();
    for item in sched.as_array().unwrap() {
        assert_eq!(item["reason"], "account", "{item}");
    }
}

/// The program ends with `exit` right after `shutdown`: a write of the account store that was
/// still on the blocking pool would be lost (an account removed just before quitting came
/// back after the restart, without its keyring entries). `shutdown` writes the store itself.
#[tokio::test]
async fn shutdown_writes_the_latest_account_store() {
    let dir = temp_dir("shutdown-store");
    for sub in ["c", "d"] {
        copy_dir(&source("p11").join(sub), &dir.join(sub));
    }
    let keys = keyring("p11");
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start_on(&dir, &factory, &keys);
    h.ready(&["p1", "p2"]).await;
    h.idle().await;
    // The writes of the start are done.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    // Stands for a write that never ran: what is on the disk is older than the state.
    let path = dir.join("c/whinchat/gui-accounts.json");
    std::fs::write(&path, "{}").unwrap();
    h.core.shutdown();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("p1") && text.contains("p2"),
        "the store on the disk: {text}"
    );
}
