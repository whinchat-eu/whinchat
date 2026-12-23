//! The settings export of a whole profile (the fixture of `upgrade.rs`) comes back: into the
//! same profile after changes, and into an empty profile on another computer, plain and
//! encrypted. What the export never holds (`docs/backup.md`) is not expected back.

use super::upgrade::{copy_dir, keyring, paths_in, source};
use super::*;
use crate::core::agefile;
use crate::core::cache::{KeyStore, MemoryKeyStore};

fn backup_view(h: &Harness) -> serde_json::Value {
    serde_json::from_str(&h.core.snapshot().backup_json).unwrap()
}

async fn until_backup(h: &Harness, state: &str) {
    until_ok(state, || backup_view(h)["state"] == state).await;
}

fn start_on(dir: &TempDir, profiles: &[&str], keys: &Arc<MemoryKeyStore>) -> Harness {
    let keys = keys.clone();
    start_in(dir.clone(), &FakeFactory::new(profiles), move |cfg, d| {
        cfg.paths = paths_in(d);
        cfg.language_override = None;
        cfg.key_store = Some(keys as Arc<dyn KeyStore>);
    })
}

const PASS: &str = "a long enough test passphrase";

/// Imports `file` (asking for the passphrase of an encrypted one) and applies it.
async fn import(h: &Harness, file: &std::path::Path) {
    h.send(Command::PreviewImport(file.to_string_lossy().into_owned()));
    if file.extension().is_some_and(|e| e == "age") {
        until_backup(h, "passphrase").await;
        h.send(Command::ImportPassphrase(
            agefile::Passphrase::new(PASS.to_string()),
            false,
        ));
    }
    until_backup(h, "preview").await;
    h.send(Command::ApplyImport);
    until_backup(h, "applied").await;
}

/// The settings and account choices of the fixture.
fn as_exported(h: &Harness, at: &str) {
    let s = h.core.snapshot();
    assert_eq!(
        (
            s.language.as_str(),
            s.theme.as_str(),
            s.notification_hide_content
        ),
        ("de", "dark", true),
        "{at}: settings"
    );
    let areas = h.core.areas_rows();
    let office = areas
        .iter()
        .find(|a| a.name == "Office")
        .unwrap_or_else(|| panic!("{at}: area"));
    let rows = h.core.accounts_rows();
    let p1 = rows
        .iter()
        .find(|r| r.account_id == "corp:p1")
        .unwrap_or_else(|| panic!("{at}: corp:p1"));
    assert_eq!(
        (
            p1.label.as_str(),
            p1.color.as_str(),
            p1.abbr.as_str(),
            p1.area_id.as_str()
        ),
        ("Work Demo", "#3366cc", "WD", office.area_id.as_str()),
        "{at}: account"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_settings_export_comes_back_into_the_same_and_into_an_empty_profile() {
    let dir = temp_dir("restore-source");
    for sub in ["c", "d"] {
        copy_dir(&source("p11").join(sub), &dir.join(sub));
    }
    let keys = keyring("p11");
    let h = start_on(&dir, &["p1", "p2"], &keys);
    until_ok("accounts", || h.core.accounts_rows().len() == 2).await;
    as_exported(&h, "before");
    let out = temp_dir("restore-files");
    let (plain, sealed) = (out.join("settings.json"), out.join("settings.age"));
    h.send(Command::ExportSettings(
        plain.to_string_lossy().into_owned(),
    ));
    until_backup(&h, "exported").await;
    h.send(Command::ExportSettingsEncrypted {
        path: sealed.to_string_lossy().into_owned(),
        passphrase: agefile::Passphrase::new(PASS.to_string()),
    });
    until_backup(&h, "exported").await;
    until_ok("both files", || plain.is_file() && sealed.is_file()).await;

    // The same profile, changed after the export, gets the exported state back.
    h.send(Command::SetTheme("light".into()));
    h.send(Command::SetNotificationHideContent(false));
    h.send(Command::RenameAccount("corp:p1".into(), "Changed".into()));
    h.send(Command::SetAccountColor("corp:p1".into(), "#aa0000".into()));
    until_ok("changed", || {
        h.core.accounts_rows().iter().any(|r| r.label == "Changed")
            && h.core.snapshot().theme == "light"
    })
    .await;
    import(&h, &plain).await;
    as_exported(&h, "same profile");
    // Nothing else of the profile was touched.
    until_ok("draft", || !h.core.draft_of("corp:p1", "c2").is_empty()).await;
    h.core.shutdown();
    drop(h);

    // An empty profile on another computer: the settings, the area and the two accounts, which
    // are placeholders (signed out) until signed in, from the encrypted file.
    let fresh = temp_dir("restore-empty");
    let fresh_keys = Arc::new(MemoryKeyStore::default());
    let h = start_on(&fresh, &[], &fresh_keys);
    h.idle().await;
    import(&h, &sealed).await;
    let s = h.core.snapshot();
    assert_eq!(
        (
            s.language.as_str(),
            s.theme.as_str(),
            s.notification_hide_content
        ),
        ("de", "dark", true),
        "empty profile: settings"
    );
    let ph: serde_json::Value = serde_json::from_str(&s.placeholders_json).unwrap();
    let labels: Vec<_> = ph
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["label"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(labels.len(), 2, "{ph}");
    assert!(labels.contains(&"Work Demo".to_string()) && labels.contains(&"Club Demo".to_string()));
    assert!(h.core.areas_rows().iter().any(|a| a.name == "Office"));
    // No secret came with it: the new profile has no keyring entry and no sealed file.
    assert!(
        fresh_keys.accounts().is_empty(),
        "{:?}",
        fresh_keys.accounts()
    );
    assert!(!fresh.join("d/whinchat/drafts.bin").exists());
    h.core.shutdown();
    drop(h);
    // It is kept: a restart shows the same.
    let h = start_on(&fresh, &[], &fresh_keys);
    until_ok("kept", || {
        h.core.snapshot().theme == "dark"
            && serde_json::from_str::<serde_json::Value>(&h.core.snapshot().placeholders_json)
                .unwrap()
                .as_array()
                .is_some_and(|a| a.len() == 2)
    })
    .await;
}
