//! A profile with a damaged or unreadable file (cut, random bytes, of another kind, no
//! permission) still opens: the damaged file is never read as something else and never lost
//! without a word, and the other files are used as before. The profile is the fixture of the
//! current version (`testdata/profiles/p11`, see `upgrade.rs`).

use serde_json::Value;

use super::upgrade::{copy_dir, keyring, open, source};
use super::*;
use crate::core::cache::MemoryKeyStore;

fn fixture(name: &str) -> (TempDir, Arc<MemoryKeyStore>) {
    let dir = temp_dir(name);
    for sub in ["c", "d"] {
        copy_dir(&source("p11").join(sub), &dir.join(sub));
    }
    (dir, keyring("p11"))
}

/// The ways a file is damaged; `None`: the file is made unreadable (mode 000) instead.
fn damages(bytes: &[u8]) -> Vec<(&'static str, Option<Vec<u8>>)> {
    let mut noise = Vec::with_capacity(bytes.len());
    let mut x: u32 = 0x1234_5678;
    for _ in 0..bytes.len().max(64) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        noise.push(x.to_le_bytes()[0]);
    }
    let mut other_kind = b"WCOTHER1".to_vec();
    other_kind.extend_from_slice(&bytes[8.min(bytes.len())..]);
    vec![
        ("cut", Some(bytes[..bytes.len() / 2].to_vec())),
        ("noise", Some(noise)),
        ("empty", Some(Vec::new())),
        ("other kind", Some(other_kind)),
        ("a JSON list", Some(b"[1, 2, 3]".to_vec())),
        ("no permission", None),
    ]
}

#[cfg(unix)]
fn set_mode(p: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode));
}

/// Damages `file` as `how` says; `false` when this user can read a mode 000 file anyway (root).
fn damage(file: &std::path::Path, how: &Option<Vec<u8>>) -> bool {
    if let Some(bytes) = how {
        std::fs::write(file, bytes).unwrap();
        true
    } else {
        set_mode(file, 0o000);
        std::fs::File::open(file).is_err()
    }
}

/// The bytes of `p`, also of a file without permission.
fn bytes_of(p: &std::path::Path) -> Option<Vec<u8>> {
    set_mode(p, 0o600);
    std::fs::read(p).ok()
}

fn open_online(dir: &TempDir, keys: &Arc<MemoryKeyStore>) -> Harness {
    let keys = keys.clone();
    start_in(
        dir.clone(),
        &FakeFactory::new(&["p1", "p2"]),
        move |cfg, d| {
            cfg.paths = super::upgrade::paths_in(d);
            cfg.key_store = Some(keys as Arc<dyn crate::core::cache::KeyStore>);
        },
    )
}

fn draft_text(h: &Harness) -> String {
    serde_json::from_str::<Value>(&h.core.draft_of("corp:p1", "c2"))
        .ok()
        .and_then(|v| v["text"].as_str().map(str::to_string))
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_store_or_settings_file_that_does_not_read_is_moved_aside_and_kept() {
    for file in ["gui-accounts.json", "gui.json"] {
        let original = std::fs::read(source("p11").join("c/whinchat").join(file)).unwrap();
        for (how, bytes) in damages(&original) {
            let at = format!("{file}, {how}");
            let (dir, keys) = fixture("damaged-json");
            let path = dir.join("c/whinchat").join(file);
            if !damage(&path, &bytes) {
                continue;
            }
            let damaged = bytes.clone().unwrap_or_else(|| original.clone());
            // The service answers: its errors do not take the place of the notice.
            let h = open_online(&dir, &keys);
            let s = h
                .until(&at, |s| s.error_info.contains("error=profile-aside"))
                .await;
            assert!(!s.error_text.is_empty(), "{at}");
            // The rest of the profile is there.
            until_ok(&format!("{at}: draft"), || {
                draft_text(&h) == "draft for the fixture"
            })
            .await;
            until_ok(&format!("{at}: accounts"), || {
                h.core.accounts_rows().len() == 2
            })
            .await;
            assert!(
                h.core.snapshot().first_start_done,
                "{at}: no first-start wizard"
            );
            // A change is written to a new file; the one set aside stays as it was.
            h.send(Command::SetTheme("light".into()));
            until_ok(&format!("{at}: written"), || {
                read_json(&dir.join("c/whinchat/gui.json"))["theme"] == "light"
            })
            .await;
            h.core.shutdown();
            drop(h);
            let aside = dir.join("c/whinchat").join(format!("{file}.unreadable"));
            assert_eq!(bytes_of(&aside), Some(damaged), "{at}");
        }
    }
}

#[tokio::test]
async fn privacy_and_network_settings_that_do_not_read_are_moved_aside_and_kept() {
    for file in ["privacy.json", "netconf.json"] {
        let dir = temp_dir("damaged-prefs");
        std::fs::write(dir.join(file), b"{\"passphrase\": \"cut").unwrap();
        let h = start_in(dir.clone(), &FakeFactory::new(&["p1"]), |_, _| {});
        h.until(file, |s| s.error_info.contains("error=profile-aside"))
            .await;
        h.core.shutdown();
        drop(h);
        assert_eq!(
            std::fs::read(dir.join(format!("{file}.unreadable"))).unwrap(),
            b"{\"passphrase\": \"cut",
            "{file}"
        );
    }
}

/// A sealed file and how its state shows: `(file, status of the current core)`.
type StatusOf = fn(&Harness) -> String;

fn sealed() -> Vec<(&'static str, StatusOf)> {
    vec![
        ("drafts.bin", |h| h.core.messaging_view().drafts_status),
        ("pgp-keys.bin", |h| {
            serde_json::from_str::<Value>(&h.core.pgp_view_json()).unwrap()["status"]
                .as_str()
                .unwrap()
                .to_string()
        }),
        ("mls-state.bin", |h| {
            serde_json::from_str::<Value>(&h.core.mls_view_json()).unwrap()["status"]
                .as_str()
                .unwrap()
                .to_string()
        }),
        ("quick.bin", |h| h.core.quick_view().status),
        ("scheduled.bin", |h| h.core.sched_view().status),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sealed_file_that_does_not_open_is_never_read_and_never_lost_without_a_change() {
    for (file, status) in sealed() {
        let original = std::fs::read(source("p11").join("d/whinchat").join(file)).unwrap();
        for (how, bytes) in damages(&original) {
            let at = format!("{file}, {how}");
            let (dir, keys) = fixture("damaged-sealed");
            let path = dir.join("d/whinchat").join(file);
            if !damage(&path, &bytes) {
                continue;
            }
            let damaged = bytes.clone().unwrap_or_else(|| original.clone());
            let h = open(&dir, &keys);
            until_ok(&format!("{at}: accounts"), || {
                h.core.accounts_rows().len() == 2
            })
            .await;
            assert_eq!(status(&h), "unreadable", "{at}");
            // The other sealed files are read as before.
            if file != "drafts.bin" {
                until_ok(&format!("{at}: draft"), || {
                    draft_text(&h) == "draft for the fixture"
                })
                .await;
            }
            if file != "quick.bin" {
                assert_eq!(h.core.quick_view().status, "stored", "{at}");
            }
            h.core.shutdown();
            drop(h);
            // Without a change of that store the damaged bytes are still there (in place or
            // set aside).
            let aside = dir.join("d/whinchat").join(format!("{file}.unreadable"));
            let kept = bytes_of(&path)
                .filter(|b| *b == damaged)
                .or_else(|| bytes_of(&aside).filter(|b| *b == damaged));
            assert!(kept.is_some(), "{at}: the damaged file is gone");
        }
    }
}
