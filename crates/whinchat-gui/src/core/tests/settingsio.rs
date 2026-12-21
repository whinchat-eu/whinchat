//! Export and import of the settings through the hub, with fake backends.

use super::*;

fn view(h: &Harness) -> serde_json::Value {
    serde_json::from_str(&h.core.snapshot().backup_json).unwrap()
}

async fn until_state(h: &Harness, state: &str) -> serde_json::Value {
    until_ok(state, || view(h)["state"] == state).await;
    view(h)
}

fn placeholders(h: &Harness) -> serde_json::Value {
    serde_json::from_str(&h.core.snapshot().placeholders_json).unwrap()
}

fn file(dir: &std::path::Path, name: &str, text: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p.to_string_lossy().into_owned()
}

const IMPORT: &str = r##"{"format":"whinchat-settings","version":1,
  "gui":{"theme":"dark","language":"de","accent":"#112233"},
  "areas":[{"id":"w","name":"Job"}],
  "accounts":[
    {"ref":"corp:p1","backend":"corp","label":"Renamed","color":"#00ff00","area":"w","readReceipts":false,"syncOut":true},
    {"ref":"talk:other","backend":"talk","server":"cloud.example.invalid","label":"Elsewhere","abbr":"EW","allowUnprotected":true}
  ]}"##;

#[tokio::test]
async fn an_export_holds_the_settings_and_no_secret() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("io-export", &factory);
    h.ready(&["p1"]).await;
    h.send(Command::SetTheme("dark".into()));
    h.send(Command::SetReadReceipts("corp:p1".into(), false));
    h.idle().await;
    let path = h.dir.join("out").join("export.json");
    // Not absolute: refused, nothing written.
    h.send(Command::ExportSettings("relative.json".into()));
    let v = until_state(&h, "failed").await;
    assert_eq!(v["error"], "write");
    assert!(!path.exists());
    h.send(Command::ExportSettings(path.to_string_lossy().into_owned()));
    let v = until_state(&h, "exported").await;
    assert_eq!(v["file"], "export.json");
    let text = std::fs::read_to_string(&path).unwrap();
    let j: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (j["format"].as_str(), j["version"].as_u64()),
        (Some("whinchat-settings"), Some(1))
    );
    assert_eq!(j["gui"]["theme"], "dark");
    assert_eq!(j["accounts"][0]["backend"], "corp");
    assert_eq!(j["accounts"][0]["readReceipts"], false);
    for word in ["token", "password", "secret", "profile", "traffic"] {
        assert!(!text.to_lowercase().contains(word), "{word}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[tokio::test]
async fn the_preview_changes_nothing_until_it_is_applied() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("io-preview", &factory);
    h.ready(&["p1"]).await;
    let before_rows = h.core.accounts_rows();
    h.send(Command::PreviewImport(file(&h.dir, "in.json", IMPORT)));
    let v = until_state(&h, "preview").await;
    assert_eq!(v["file"], "in.json");
    let items = v["items"].as_array().unwrap();
    let find = |g: &str, n: &str| items.iter().find(|i| i["group"] == g && i["name"] == n);
    assert_eq!(find("settings", "theme").unwrap()["change"], "changed");
    assert_eq!(find("settings", "theme").unwrap()["to"], "dark");
    assert_eq!(find("areas", "Job").unwrap()["change"], "added");
    assert_eq!(find("accounts", "Renamed").unwrap()["change"], "changed");
    assert_eq!(find("accounts", "Elsewhere").unwrap()["change"], "added");
    assert_eq!(v["counts"]["added"], 2);
    assert_eq!(v["policyRefused"], 1);
    // Nothing applied.
    let s = h.core.snapshot();
    assert_eq!((s.theme.as_str(), s.language.as_str()), ("system", "en"));
    assert_eq!(h.core.accounts_rows(), before_rows);
    assert_eq!(placeholders(&h), serde_json::json!([]));
    assert!(!h.dir.join("settings-backup.json").exists());
    // Cancel: still nothing, and Apply then does nothing.
    h.send(Command::CancelImport);
    until_state(&h, "idle").await;
    h.send(Command::ApplyImport);
    h.idle().await;
    assert_eq!(h.core.snapshot().theme, "system");
}

#[tokio::test]
async fn applying_changes_the_settings_adds_placeholders_and_can_be_undone() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("io-apply", &factory);
    h.ready(&["p1"]).await;
    let f1 = factory.fake("p1");
    h.send(Command::PreviewImport(file(&h.dir, "in.json", IMPORT)));
    until_state(&h, "preview").await;
    h.send(Command::ApplyImport);
    let v = until_state(&h, "applied").await;
    assert_eq!(v["canUndo"], true);
    let s = h.core.snapshot();
    assert_eq!(
        (s.theme.as_str(), s.language.as_str(), s.accent.as_str()),
        ("dark", "de", "#112233")
    );
    // The running account follows; the other one is a placeholder, not an account row.
    let rows = h.core.accounts_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            rows[0].label.as_str(),
            rows[0].color.as_str(),
            rows[0].area_id.as_str()
        ),
        ("Renamed", "#00ff00", "w")
    );
    assert!(!rows[0].read_receipts && rows[0].sync_out);
    let ph = placeholders(&h);
    assert_eq!(ph.as_array().unwrap().len(), 1);
    assert_eq!(
        (ph[0]["label"].as_str(), ph[0]["backend"].as_str()),
        (Some("Elsewhere"), Some("talk"))
    );
    // The privacy choice reached the backend.
    until_ok("privacy pushed", || {
        f1.privacy
            .lock()
            .unwrap()
            .last()
            .is_some_and(|p| !p.read_receipts)
    })
    .await;
    // Files: settings, store (with the placeholder), the backup of the state before.
    until_ok("files", || {
        read_json(&h.dir.join("gui.json"))["theme"] == "dark"
            && read_json(&h.dir.join("gui-accounts.json"))["accounts"][1]["placeholder"] == true
            && read_json(&h.dir.join("settings-backup.json"))["format"]
                == "whinchat-settings-backup"
    })
    .await;
    let store = read_json(&h.dir.join("gui-accounts.json"));
    assert_eq!(
        store["accounts"][1]["allowUnprotected"], false,
        "never from a file"
    );
    // A restart keeps the placeholder as a placeholder and starts no instance for it.
    let dir = h.dir.clone();
    let factory2 = FakeFactory::new(&["p1"]);
    let h2 = start_in(dir.clone(), &factory2, |_, _| {});
    h2.ready(&["p1"]).await;
    assert_eq!(placeholders(&h2).as_array().unwrap().len(), 1);
    assert_eq!(factory2.made(), ["p1"]);
    assert_eq!(view(&h2)["canUndo"], true, "the backup file is found again");
    // Undo restores the state before, and drops the placeholder.
    h2.send(Command::UndoImport);
    until_state(&h2, "undone").await;
    let s = h2.core.snapshot();
    assert_eq!((s.theme.as_str(), s.accent.as_str()), ("system", ""));
    assert_eq!(placeholders(&h2), serde_json::json!([]));
    let rows = h2.core.accounts_rows();
    assert_eq!(
        (rows[0].label.as_str(), rows[0].area_id.as_str()),
        ("Demo p1", "")
    );
    assert!(rows[0].read_receipts && !rows[0].sync_out);
    until_ok("backup removed", || {
        !dir.join("settings-backup.json").exists()
    })
    .await;
    assert_eq!(view(&h2)["canUndo"], false);
    h2.send(Command::UndoImport);
    assert_eq!(until_state(&h2, "failed").await["error"], "no-backup");
}

#[tokio::test]
async fn files_that_are_not_ours_too_new_or_too_big_change_nothing() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("io-refuse", &factory);
    h.ready(&["p1"]).await;
    for (name, text, error) in [
        ("junk.json", "not json".to_string(), "not-ours"),
        (
            "other.json",
            r#"{"format":"x","version":1}"#.to_string(),
            "not-ours",
        ),
        (
            "new.json",
            r#"{"format":"whinchat-settings","version":2,"gui":{"theme":"dark"}}"#.to_string(),
            "too-new",
        ),
        (
            "big.json",
            format!(
                r#"{{"format":"whinchat-settings","version":1,"x":"{}"}}"#,
                "a".repeat(300_000)
            ),
            "too-big",
        ),
    ] {
        h.send(Command::PreviewImport(file(&h.dir, name, &text)));
        until_ok(error, || {
            let v = view(&h);
            v["state"] == "failed" && v["error"] == error && v["file"] == name
        })
        .await;
        h.send(Command::ApplyImport);
        h.idle().await;
        assert_eq!(h.core.snapshot().theme, "system");
    }
    h.send(Command::PreviewImport(
        h.dir.join("missing.json").to_string_lossy().into_owned(),
    ));
    until_ok("unreadable", || view(&h)["error"] == "unreadable").await;
    assert!(!h.dir.join("settings-backup.json").exists());
}

#[tokio::test]
async fn an_import_without_a_place_for_the_backup_is_refused() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("io-nobackup", &factory, |c, dir| {
        // A directory where the backup file should be: it cannot be written.
        std::fs::create_dir_all(dir.join("settings-backup.json")).unwrap();
        c.paths.backup = Some(dir.join("settings-backup.json"));
    });
    h.ready(&["p1"]).await;
    h.send(Command::PreviewImport(file(&h.dir, "in.json", IMPORT)));
    until_state(&h, "preview").await;
    h.send(Command::ApplyImport);
    assert_eq!(until_state(&h, "failed").await["error"], "write");
    assert_eq!(h.core.snapshot().theme, "system", "nothing was applied");
    assert_eq!(placeholders(&h), serde_json::json!([]));
}

/// A write that fails (a directory sits where the file should be) is an error, not "applied".
async fn a_failing_write_is_reported_and_changes_nothing(which: &str) {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with(&format!("io-wfail-{which}"), &factory, |c, dir| {
        std::fs::create_dir_all(dir.join("blocked")).unwrap();
        if which == "store" {
            c.paths.store = Some(dir.join("blocked"));
        } else {
            c.paths.settings = Some(dir.join("blocked"));
        }
    });
    h.ready(&["p1"]).await;
    h.send(Command::PreviewImport(file(&h.dir, "in.json", IMPORT)));
    until_state(&h, "preview").await;
    h.send(Command::ApplyImport);
    assert_eq!(until_state(&h, "failed").await["error"], "write");
    assert_eq!(h.core.snapshot().theme, "system", "nothing was applied");
    assert_eq!(placeholders(&h), serde_json::json!([]));
    assert!(
        h.dir.join("settings-backup.json").exists(),
        "the way back is kept"
    );
    // Whatever store file there is holds no placeholder of the import.
    let stored = h.dir.join("gui-accounts.json");
    if which == "settings" && stored.exists() {
        assert_eq!(
            read_json(&stored)["accounts"].as_array().map(Vec::len),
            Some(1)
        );
    }
}

#[tokio::test]
async fn a_store_that_cannot_be_written_fails_the_import() {
    a_failing_write_is_reported_and_changes_nothing("store").await;
}

#[tokio::test]
async fn settings_that_cannot_be_written_fail_the_import_and_the_store_goes_back() {
    a_failing_write_is_reported_and_changes_nothing("settings").await;
}

#[tokio::test]
async fn a_sign_in_fills_the_placeholder_it_was_started_for() {
    let factory = FakeFactory::new(&[]);
    let h = start("io-adopt", &factory);
    h.idle().await;
    let text = r##"{"format":"whinchat-settings","version":1,
      "accounts":[{"backend":"corp","label":"My work","color":"#123456","abbr":"MW","syncIn":true}]}"##;
    h.send(Command::PreviewImport(file(&h.dir, "in.json", text)));
    until_state(&h, "preview").await;
    h.send(Command::ApplyImport);
    until_state(&h, "applied").await;
    let id = placeholders(&h)[0]["id"].as_str().unwrap().to_string();
    h.send(Command::SignInAs(id.clone()));
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: false,
        server: String::new(),
    });
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    factory.finish_sign_in(Ok(account("a1", "Demo Gamma <g@fabrikam.example.invalid>")));
    h.until("done", |s| s.sign_in_state == "done").await;
    let row = h.core.accounts_rows().remove(0);
    assert_eq!(
        (row.label.as_str(), row.color.as_str(), row.abbr.as_str()),
        ("My work", "#123456", "MW")
    );
    assert!(row.sync_in);
    assert_eq!(placeholders(&h), serde_json::json!([]));
    until_ok("stored", || {
        let v = read_json(&h.dir.join("gui-accounts.json"));
        v["accounts"]
            .as_array()
            .is_some_and(|a| a.len() == 1 && a[0]["placeholder"] == false)
    })
    .await;
}

#[tokio::test]
async fn a_placeholder_can_be_removed_and_no_account_is_ever_removed_by_an_import() {
    let factory = FakeFactory::new(&["p1", "p2"]);
    let h = start("io-remove", &factory);
    h.ready(&["p1", "p2"]).await;
    let text = r#"{"format":"whinchat-settings","version":1,"areas":[],"accounts":[{"backend":"talk","label":"T"}]}"#;
    h.send(Command::PreviewImport(file(&h.dir, "in.json", text)));
    until_state(&h, "preview").await;
    h.send(Command::ApplyImport);
    until_state(&h, "applied").await;
    assert_eq!(
        h.core.accounts_rows().len(),
        2,
        "both accounts stay, signed in"
    );
    let id = placeholders(&h)[0]["id"].as_str().unwrap().to_string();
    h.send(Command::RemovePlaceholder("corp:p1".into()));
    h.send(Command::RemovePlaceholder(id));
    until_ok("gone", || h.core.snapshot().placeholders_json == "[]").await;
    assert_eq!(
        h.core.accounts_rows().len(),
        2,
        "a running account is no placeholder"
    );
}
