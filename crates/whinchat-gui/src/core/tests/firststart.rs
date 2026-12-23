//! The first start (the setup assistant is for a new profile only) and the plain error texts
//! (`errinfo`): the snapshot's `first_start_done` and `error_info`, and the files they rest on.

use super::*;

fn info(h: &Harness) -> serde_json::Value {
    serde_json::from_str(&h.core.snapshot().error_info).unwrap()
}

#[tokio::test]
async fn a_new_profile_is_a_first_start_and_finishing_it_is_kept_for_the_next_start() {
    let factory = FakeFactory::new(&[]);
    let dir = temp_dir("first-new");
    let h = start_in(dir.clone(), &factory, |_, _| {});
    assert!(!h.core.snapshot().first_start_done, "no file, no account");
    assert!(!dir.join("gui.json").exists(), "looking writes nothing");
    h.send(Command::SetUi("firstStartDone".into(), "true".into()));
    h.until("done", |s| s.first_start_done).await;
    until_ok("saved", || dir.join("gui.json").exists()).await;
    h.core.shutdown();
    // The next start of the same profile does not show it again, and its file says so.
    let again = start_in(dir.clone(), &factory, |_, _| {});
    assert!(again.core.snapshot().first_start_done);
    let text = std::fs::read_to_string(dir.join("gui.json")).unwrap();
    assert!(text.contains("\"firstStartDone\": true"), "{text}");
}

#[tokio::test]
async fn an_existing_settings_file_never_shows_the_wizard_whatever_it_holds() {
    for (name, content) in [
        ("old", r#"{"theme":"dark"}"#),
        ("empty", "{}"),
        ("broken", "not json at all"),
        ("explicit-false", r#"{"firstStartDone":false}"#),
    ] {
        let factory = FakeFactory::new(&[]);
        let dir = temp_dir(&format!("first-file-{name}"));
        std::fs::write(dir.join("gui.json"), content).unwrap();
        let h = start_in(dir, &factory, |_, _| {});
        let done = h.core.snapshot().first_start_done;
        // A file that exists means the first start is over, even one that says "not done": the
        // assistant is never shown twice by surprise (Settings has "Run the setup again").
        assert!(done, "{name}");
    }
}

#[tokio::test]
async fn a_profile_with_an_account_never_shows_the_wizard_and_the_flag_is_saved() {
    let factory = FakeFactory::new(&[]);
    factory.signed_in.lock().unwrap().insert("old".into());
    let dir = temp_dir("first-account");
    let h = start_in(dir.clone(), &factory, |c, _| {
        c.initial_store = Some(StoreData {
            areas: vec![],
            accounts: vec![AccountMeta::new("corp", "old")],
        });
    });
    assert!(h.core.snapshot().first_start_done);
    let text = std::fs::read_to_string(dir.join("gui.json")).unwrap();
    assert!(text.contains("\"firstStartDone\": true"), "{text}");
}

#[tokio::test]
async fn the_flag_is_not_part_of_a_settings_export_and_an_import_does_not_change_it() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("first-export", &factory);
    h.ready(&["p1"]).await;
    h.send(Command::SetUi("firstStartDone".into(), "false".into()));
    h.until("not done", |s| !s.first_start_done).await;
    let path = h.dir.join("export.json");
    h.send(Command::ExportSettings(path.to_string_lossy().into_owned()));
    // The view says "exported" only after the file is there: waiting for the file alone lets that
    // late "exported" overwrite the "preview" below.
    until_ok("exported", || {
        serde_json::from_str::<serde_json::Value>(&h.core.snapshot().backup_json)
            .is_ok_and(|v| v["state"] == "exported")
    })
    .await;
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("firstStart"), "{text}");
    // A file written by hand with the key does not set it either.
    let with_key = r#"{"format":"whinchat-settings","version":1,"gui":{"theme":"dark","firstStartDone":true},"areas":[],"accounts":[]}"#;
    let file = h.dir.join("with-key.json");
    std::fs::write(&file, with_key).unwrap();
    h.send(Command::PreviewImport(file.to_string_lossy().into_owned()));
    until_ok("preview", || {
        serde_json::from_str::<serde_json::Value>(&h.core.snapshot().backup_json)
            .is_ok_and(|v| v["state"] == "preview")
    })
    .await;
    h.send(Command::ApplyImport);
    h.until("applied", |s| s.theme == "dark").await;
    assert!(
        !h.core.snapshot().first_start_done,
        "the import left the flag alone"
    );
}

#[tokio::test]
async fn a_start_error_comes_with_a_next_step_and_plain_details() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        *f.accounts.lock().unwrap() = Err(ErrorKind::Network);
    }));
    let h = start("first-error", &factory);
    h.until("error", |s| !s.error_text.is_empty()).await;
    let v = info(&h);
    assert_eq!(v["title"], "");
    assert_eq!(
        v["next"],
        "Check your internet connection and try again. Whinchat connects again by itself when the network is back. If it never connects, check the server address; a server with a certificate of your organisation needs its authority under Settings > Network."
    );
    let detail = v["detail"].as_str().unwrap();
    assert!(detail.starts_with("error=network; version="), "{detail}");
    h.send(Command::ClearError);
    h.until("cleared", |s| s.error_text.is_empty()).await;
    assert_eq!(h.core.snapshot().error_info, "", "nothing without an error");
}

#[tokio::test]
async fn a_failed_sign_in_says_what_was_being_done() {
    let factory = FakeFactory::new(&["p1"]);
    let h = start("first-signin", &factory);
    h.ready(&["p1"]).await;
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: false,
        server: String::new(),
    });
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    factory.finish_sign_in(Err(ErrorKind::SignInDeclined));
    h.until("failed", |s| s.sign_in_state == "failed").await;
    let v = info(&h);
    assert_eq!(v["title"], "The sign-in did not work.");
    assert_eq!(
        v["next"],
        "Start the sign-in again and allow it on the page of the service."
    );
    assert!(v["detail"].as_str().unwrap().contains("during=sign-in"));
}

#[test]
fn a_send_failure_names_the_message_and_a_later_error_forgets_it() {
    let (mut s, a, _) = two_accounts();
    s.select(&a, "c1").unwrap();
    let job = s.begin_send(&a, "c1", "hello").unwrap();
    s.finish_send(&job.local_id, Err(ErrorKind::Network));
    let v: serde_json::Value = serde_json::from_str(&s.snapshot().error_info).unwrap();
    assert_eq!(v["title"], "Your message was not sent.");
    assert!(
        v["next"]
            .as_str()
            .unwrap()
            .starts_with("Check your internet"),
        "{v}"
    );
    assert!(
        v["detail"]
            .as_str()
            .unwrap()
            .starts_with("error=network; during=send; version="),
        "{v}"
    );
    // No message text and no name in what the window shows besides the reason.
    assert!(!v.to_string().contains("hello"), "{v}");
    // Another error that is not a send failure has no title.
    s.set_error(ErrorKind::RateLimited);
    let v: serde_json::Value = serde_json::from_str(&s.snapshot().error_info).unwrap();
    assert_eq!(v["title"], "");
    assert_eq!(v["next"], "Wait a minute, then try again.");
    // A storage error from the program itself has its own text.
    s.set_error_key("error-storage");
    let snap = s.snapshot();
    assert_eq!(
        snap.error_text,
        "Your changes could not be saved to the disk. They stay until you close Whinchat."
    );
    let v: serde_json::Value = serde_json::from_str(&snap.error_info).unwrap();
    assert!(
        v["next"].as_str().unwrap().contains("Free some space"),
        "{v}"
    );
    s.clear_error();
    assert_eq!(s.snapshot().error_info, "");
}

#[test]
fn every_text_of_the_error_pieces_exists_in_all_languages_and_speaks_to_one_person() {
    use crate::core::errinfo::{CONTEXTS, context_key, next_key};
    let mut keys: Vec<&str> = vec!["error-storage"];
    for c in CONTEXTS {
        keys.push(context_key(c).expect("a title for each situation"));
    }
    for k in [
        "error-generic",
        "error-not-signed-in",
        "error-session-expired",
        "error-sign-in-declined",
        "error-sign-in-expired",
        "error-sign-in-blocked",
        "error-network",
        "error-rate-limited",
        "error-not-found",
        "error-permission-denied",
        "error-invalid-input",
        "error-unsupported",
        "error-insecure-connection",
        "error-account-exists",
        "error-storage",
        "error-policy-server",
    ] {
        keys.push(next_key(k).unwrap_or_else(|| panic!("a next step for {k}")));
    }
    let en = crate::core::i18n::localizer("en");
    for lang in ["de", "fr"] {
        let loc = crate::core::i18n::localizer(lang);
        for k in &keys {
            assert!(en.lookup(k, None).is_some(), "en {k}");
            assert!(loc.lookup(k, None).is_some(), "{lang} {k}");
            assert_ne!(en.tr(k), loc.tr(k), "{lang} {k} is translated");
        }
    }
    let (de, fr) = (
        crate::core::i18n::localizer("de"),
        crate::core::i18n::localizer("fr"),
    );
    for k in &keys {
        let t = de.tr(k);
        assert!(!t.contains("Sie ") && !t.contains("Ihr "), "{t}");
        let t = fr.tr(k).to_lowercase();
        assert!(!t.contains("vous") && !t.contains("votre"), "{t}");
    }
}

#[tokio::test]
async fn a_file_that_cannot_be_written_is_told_in_words_with_a_next_step() {
    let factory = FakeFactory::new(&[]);
    let dir = temp_dir("first-storage");
    // A folder where the settings file belongs: the write fails like on a full disk.
    std::fs::create_dir_all(dir.join("gui.json")).unwrap();
    let h = start_in(dir, &factory, |_, _| {});
    h.send(Command::SetTheme("dark".into()));
    let s = h.until("told", |s| !s.error_text.is_empty()).await;
    assert_eq!(
        s.error_text,
        "Your changes could not be saved to the disk. They stay until you close Whinchat."
    );
    let v = info(&h);
    assert!(
        v["next"].as_str().unwrap().contains("Free some space"),
        "{v}"
    );
    assert_eq!(s.theme, "dark", "the choice itself is kept for this run");
}
