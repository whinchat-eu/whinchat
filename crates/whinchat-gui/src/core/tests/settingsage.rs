//! The encrypted settings file through the hub: export as an age file, the passphrase step of
//! an import, the sections of the preview, and every way a file can be wrong.

use super::*;
use crate::core::agefile;

const PASS: &str = "correct horse battery staple";

fn view(h: &Harness) -> serde_json::Value {
    serde_json::from_str(&h.core.snapshot().backup_json).unwrap()
}

async fn until_state(h: &Harness, state: &str) -> serde_json::Value {
    until_ok(state, || view(h)["state"] == state).await;
    view(h)
}

fn pass(text: &str) -> agefile::Passphrase {
    agefile::Passphrase::new(text.to_string())
}

const PLAIN: &str = r##"{"format":"whinchat-settings","version":1,
  "gui":{"theme":"dark","language":"de","accent":"#112233"},
  "areas":[{"id":"w","name":"Job"}],
  "accounts":[
    {"ref":"corp:p1","backend":"corp","label":"Renamed","color":"#00ff00","area":"w","readReceipts":false},
    {"ref":"talk:other","backend":"talk","server":"cloud.example.invalid","label":"Elsewhere","abbr":"EW","allowUnprotected":true}
  ],"futureThing":{"x":1}}"##;

fn sealed(h: &Harness, name: &str, text: &str) -> String {
    let p = h.dir.join(name);
    std::fs::write(&p, agefile::encrypt(text.as_bytes(), PASS).unwrap()).unwrap();
    p.to_string_lossy().into_owned()
}

#[tokio::test]
async fn an_encrypted_export_is_an_age_file_with_the_settings_and_no_secret() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("age-export", &factory);
    h.ready(&["p1"]).await;
    h.send(Command::SetTheme("dark".into()));
    h.idle().await;
    let path = h.dir.join("out").join("settings.age");
    let go = |p: &std::path::Path, pw: &str| {
        h.send(Command::ExportSettingsEncrypted {
            path: p.to_string_lossy().into_owned(),
            passphrase: pass(pw),
        });
    };
    // Not absolute, and weak passphrases: refused, nothing written.
    h.send(Command::ExportSettingsEncrypted {
        path: "relative.age".into(),
        passphrase: pass(PASS),
    });
    assert_eq!(until_state(&h, "failed").await["error"], "write");
    for weak in ["", "short", "elevenchars"] {
        go(&path, weak);
        until_ok("weak", || view(&h)["error"] == "weak-passphrase").await;
        assert!(!path.exists(), "{weak:?}");
        h.send(Command::ClearError);
        h.send(Command::CancelImport);
        until_state(&h, "idle").await;
    }
    go(&path, PASS);
    let v = until_state(&h, "exported-encrypted").await;
    assert_eq!(v["file"], "settings.age");
    let bytes = std::fs::read(&path).unwrap();
    assert!(agefile::is_age(&bytes));
    let lower = String::from_utf8_lossy(&bytes).to_lowercase();
    for word in ["dark", "theme", "demo", "corp", "token", "password"] {
        assert!(!lower.contains(word), "{word} in the clear");
    }
    let plain = agefile::decrypt(&bytes, PASS, agefile::MAX_LOG_N, 1 << 20).unwrap();
    let j: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    assert_eq!(j["format"], "whinchat-settings");
    assert_eq!(j["gui"]["theme"], "dark");
    assert!(j["gui"].get("focus").is_none() && j["gui"].get("alarm").is_none());
    for word in [
        "token", "password", "secret", "profile", "traffic", "draft", "message",
    ] {
        assert!(
            !String::from_utf8_lossy(&plain)
                .to_lowercase()
                .contains(word),
            "{word}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_ne!(
        agefile::decrypt(
            &bytes,
            "another passphrase here",
            agefile::MAX_LOG_N,
            1 << 20
        )
        .map(|_| ()),
        Ok(())
    );
}

/// `sealed` with the work factor in the header changed to `n` (the MAC no longer fits, but no
/// import gets that far: the factor is checked first).
fn sealed_asking(h: &Harness, name: &str, n: u8) -> String {
    let bytes = agefile::encrypt(PLAIN.as_bytes(), PASS).unwrap();
    let hd = agefile::parse_header(&bytes).unwrap();
    let head = String::from_utf8_lossy(&bytes[..hd.body]).replacen(
        &format!(" {}\n", hd.log_n),
        &format!(" {n}\n"),
        1,
    );
    let mut out = head.into_bytes();
    out.extend_from_slice(&bytes[hd.body..]);
    let p = h.dir.join(name);
    std::fs::write(&p, out).unwrap();
    p.to_string_lossy().into_owned()
}

#[tokio::test]
async fn a_file_that_asks_for_much_memory_is_asked_about_or_refused_before_the_work() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("age-cost", &factory);
    h.ready(&["p1"]).await;
    // 2^19: 512 MiB, the dialog asks; without the agreement the core refuses it unopened.
    h.send(Command::PreviewImport(sealed_asking(&h, "heavy.age", 19)));
    let v = until_state(&h, "passphrase").await;
    assert_eq!(v["costMib"], 512);
    let started = std::time::Instant::now();
    h.send(Command::ImportPassphrase(pass(PASS), false));
    assert_eq!(until_state(&h, "failed").await["error"], "work-factor");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    // 2^21: 2 GiB, refused at once: no passphrase is asked.
    h.send(Command::PreviewImport(sealed_asking(&h, "huge.age", 21)));
    until_ok("refused", || view(&h)["file"] == "huge.age").await;
    let v = view(&h);
    assert_eq!(
        (v["state"].as_str(), v["error"].as_str()),
        (Some("failed"), Some("work-factor"))
    );
    // Not even with the agreement (a passphrase now finds no waiting file).
    h.send(Command::ImportPassphrase(pass(PASS), true));
    h.idle().await;
    assert_eq!(view(&h)["state"], "failed");
}

#[tokio::test]
async fn an_encrypted_import_asks_for_the_passphrase_then_previews_and_applies_by_section() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("age-import", &factory);
    h.ready(&["p1"]).await;
    // The saved language follows the locale of the machine; make it the shown one.
    h.send(Command::SetLanguage("en".into()));
    h.idle().await;
    let path = sealed(&h, "in.age", PLAIN);
    h.send(Command::PreviewImport(path));
    let v = until_state(&h, "passphrase").await;
    assert_eq!(v["file"], "in.age");
    assert_eq!(
        v["costMib"], 0,
        "an ordinary file asks nothing about memory"
    );
    assert_eq!(
        v["items"],
        serde_json::json!([]),
        "nothing is shown before it is opened"
    );
    // A passphrase before there is a file does nothing; a wrong one asks again.
    h.send(Command::ImportPassphrase(pass("not the passphrase"), false));
    until_ok("wrong", || view(&h)["error"] == "wrong-passphrase").await;
    assert_eq!(view(&h)["state"], "passphrase");
    h.send(Command::ImportPassphrase(pass(PASS), false));
    let v = until_state(&h, "preview").await;
    assert_eq!(v["facts"]["encrypted"], true);
    assert_eq!(
        (
            v["facts"]["fileVersion"].as_u64(),
            v["facts"]["currentVersion"].as_u64()
        ),
        (Some(1), Some(1))
    );
    assert_eq!(v["facts"]["unknown"], 1);
    assert_eq!(
        v["facts"]["unknownNames"],
        serde_json::json!(["file.futureThing"])
    );
    let sections = v["facts"]["sections"].as_array().unwrap();
    assert_eq!(sections.len(), 3);
    assert!(
        sections
            .iter()
            .all(|s| s["on"] == true && s["changes"].as_u64().unwrap() > 0),
        "{sections:?}"
    );
    assert_eq!(h.core.snapshot().theme, "system", "nothing applied yet");
    // Switch settings off: the list loses them, the counts of the sections stay.
    h.send(Command::ImportSection {
        name: "settings".into(),
        on: false,
    });
    until_ok("section off", || {
        let v = view(&h);
        v["facts"]["sections"][0]["on"] == false
    })
    .await;
    let v = view(&h);
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["group"] != "settings")
    );
    assert!(v["facts"]["sections"][0]["changes"].as_u64().unwrap() > 0);
    // An unknown section name changes nothing.
    h.send(Command::ImportSection {
        name: "everything".into(),
        on: false,
    });
    h.idle().await;
    assert_eq!(
        view(&h)["facts"]["sections"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["on"] == true)
            .count(),
        2
    );
    h.send(Command::ApplyImport);
    until_state(&h, "applied").await;
    let s = h.core.snapshot();
    assert_eq!(
        (s.theme.as_str(), s.language.as_str()),
        ("system", "en"),
        "the settings section was off"
    );
    let rows = h.core.accounts_rows();
    assert_eq!(
        (rows[0].label.as_str(), rows[0].area_id.as_str()),
        ("Renamed", "w")
    );
    // Undo gives the state before back.
    h.send(Command::UndoImport);
    until_state(&h, "undone").await;
    assert_eq!(h.core.accounts_rows()[0].area_id, "");
}

#[tokio::test]
async fn with_every_section_off_nothing_is_applied() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("age-nothing", &factory);
    h.ready(&["p1"]).await;
    h.send(Command::PreviewImport(sealed(&h, "in.age", PLAIN)));
    until_state(&h, "passphrase").await;
    h.send(Command::ImportPassphrase(pass(PASS), false));
    until_state(&h, "preview").await;
    for name in ["settings", "areas", "accounts"] {
        h.send(Command::ImportSection {
            name: name.into(),
            on: false,
        });
    }
    until_ok("all off", || {
        view(&h)["facts"]["sections"]
            .as_array()
            .is_some_and(|s| s.iter().all(|x| x["on"] == false))
    })
    .await;
    assert_eq!(view(&h)["items"], serde_json::json!([]));
    h.send(Command::ApplyImport);
    assert_eq!(until_state(&h, "failed").await["error"], "nothing-selected");
    assert_eq!(h.core.snapshot().theme, "system");
    // The file is still there: switching one on and applying works.
    h.send(Command::ImportSection {
        name: "settings".into(),
        on: true,
    });
    h.send(Command::ApplyImport);
    until_state(&h, "applied").await;
    assert_eq!(h.core.snapshot().theme, "dark");
}

#[tokio::test]
async fn damaged_hostile_and_foreign_encrypted_files_change_nothing() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("age-bad", &factory);
    h.ready(&["p1"]).await;
    let good = agefile::encrypt(PLAIN.as_bytes(), PASS).unwrap();
    let flip = |at: usize| {
        let mut t = good.clone();
        t[at] ^= 1;
        t
    };
    let header = agefile::parse_header(&good).unwrap();
    // A header that asks for far more work than the limit, with the right MAC for nothing.
    let huge = String::from_utf8_lossy(&good[..header.body]).replacen(" 8\n", " 23\n", 1);
    let mut huge = huge.into_bytes();
    huge.extend_from_slice(&good[header.body..]);
    let foreign = agefile::encrypt(br#"{"format":"x","version":1}"#, PASS).unwrap();
    let not_utf8 = agefile::encrypt(&[0xff, 0xfe, 0x00], PASS).unwrap();
    let too_new = agefile::encrypt(br#"{"format":"whinchat-settings","version":2}"#, PASS).unwrap();
    for (name, bytes, error) in [
        ("flip-payload.age", flip(good.len() - 5), "corrupt"),
        ("flip-nonce.age", flip(header.body + 1), "corrupt"),
        // A bit in the header: the random salt and key decide whether the text is still
        // well formed, so more than one refusal is right; none may open.
        ("flip-mac.age", flip(header.signed + 6), "any-header"),
        ("flip-wrap.age", flip(header.signed - 20), "any-header"),
        ("cut.age", good[..good.len() - 1].to_vec(), "corrupt"),
        (
            "cut-header.age",
            good[..header.body - 10].to_vec(),
            "age-format",
        ),
        ("huge.age", huge, "work-factor"),
        ("foreign.age", foreign, "not-ours"),
        ("binary.age", not_utf8, "not-ours"),
        ("new.age", too_new, "too-new"),
        (
            "x25519.age",
            b"age-encryption.org/v1\n-> X25519 abcd\nAAAA\n--- AAAA\nxx".to_vec(),
            "age-format",
        ),
    ] {
        let p = h.dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        h.send(Command::PreviewImport(p.to_string_lossy().into_owned()));
        // A damaged header is told at once; the others after the passphrase.
        // (The view of the file before may still show: wait for this file's own.)
        until_ok(name, || {
            let v = view(&h);
            v["file"] == name
                && ["passphrase", "failed"].contains(&v["state"].as_str().unwrap_or(""))
        })
        .await;
        if view(&h)["state"] == "passphrase" {
            h.send(Command::ImportPassphrase(pass(PASS), false));
            until_ok(name, || {
                view(&h)["state"] == "failed" || view(&h)["error"] == "wrong-passphrase"
            })
            .await;
        }
        let v = view(&h);
        let got = (
            v["state"].as_str().unwrap_or(""),
            v["error"].as_str().unwrap_or(""),
        );
        if error == "any-header" {
            assert!(
                matches!(
                    got,
                    ("failed", "age-format" | "corrupt") | ("passphrase", "wrong-passphrase")
                ),
                "{name}: {v}"
            );
        } else {
            let state = if error == "wrong-passphrase" {
                "passphrase"
            } else {
                "failed"
            };
            assert_eq!(got, (state, error), "{name}: {v}");
        }
        h.send(Command::ApplyImport);
        h.idle().await;
        assert_eq!(h.core.snapshot().theme, "system", "{name}");
    }
    // Too big: more than the limit of a file is refused before it is read in full.
    let p = h.dir.join("big.age");
    std::fs::write(&p, vec![b'a'; 300_000]).unwrap();
    h.send(Command::PreviewImport(p.to_string_lossy().into_owned()));
    until_ok("too big", || view(&h)["error"] == "too-big").await;
    assert!(!h.dir.join("settings-backup.json").exists());
}

#[tokio::test]
async fn an_encrypted_import_without_a_place_for_the_backup_is_refused() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start_with("age-nobackup", &factory, |c, dir| {
        std::fs::create_dir_all(dir.join("settings-backup.json")).unwrap();
        c.paths.backup = Some(dir.join("settings-backup.json"));
    });
    h.ready(&["p1"]).await;
    h.send(Command::PreviewImport(sealed(&h, "in.age", PLAIN)));
    until_state(&h, "passphrase").await;
    h.send(Command::ImportPassphrase(pass(PASS), false));
    until_state(&h, "preview").await;
    h.send(Command::ApplyImport);
    assert_eq!(until_state(&h, "failed").await["error"], "write");
    assert_eq!(
        h.core.snapshot().theme,
        "system",
        "the rollback copy comes first: nothing was applied"
    );
}

#[tokio::test]
async fn a_plain_file_still_imports_and_cancel_forgets_a_file_that_waits() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("age-plain", &factory);
    h.ready(&["p1"]).await;
    let p = h.dir.join("plain.json");
    std::fs::write(&p, PLAIN).unwrap();
    h.send(Command::PreviewImport(p.to_string_lossy().into_owned()));
    let v = until_state(&h, "preview").await;
    assert_eq!(v["facts"]["encrypted"], false);
    h.send(Command::CancelImport);
    until_state(&h, "idle").await;
    // An encrypted file waits for its passphrase; cancel drops it, and a late passphrase does nothing.
    h.send(Command::PreviewImport(sealed(&h, "in.age", PLAIN)));
    until_state(&h, "passphrase").await;
    h.send(Command::CancelImport);
    until_state(&h, "idle").await;
    h.send(Command::ImportPassphrase(pass(PASS), false));
    h.idle().await;
    assert_eq!(view(&h)["state"], "idle");
    assert_eq!(h.core.snapshot().theme, "system");
}
