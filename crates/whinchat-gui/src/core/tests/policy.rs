//! The organisation's policy in the core: what it fixes cannot be changed by a
//! command, accounts it does not allow are refused (and not started), and a
//! policy only restricts. Policy files go to temporary folders.

use std::os::unix::fs::PermissionsExt;

use whinchat_policy::{PolicyView, Trust};

use super::*;

/// The policy of the files `(name, text)`, owned by the running user.
pub(super) fn policy_of(dir: &std::path::Path, files: &[(&str, &str)]) -> PolicyView {
    let d = dir.join("policy.d");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (name, text) in files {
        let p = d.join(name);
        std::fs::write(&p, text).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    use std::os::unix::fs::MetadataExt;
    let me = std::fs::metadata(&d).unwrap().uid();
    whinchat_policy::load_dirs(&[(d, Trust { owners: vec![me] })])
}

fn with_policy(name: &str, files: &[(&str, &str)]) -> Harness {
    let dir = temp_dir(name);
    let policy = policy_of(&dir, files);
    start_in(dir, &FakeFactory::new(&[]), move |c, _| c.policy = policy)
}

#[tokio::test]
async fn a_fixed_switch_stays_and_says_why() {
    let h = with_policy(
        "pol-quantum",
        &[(
            "a.toml",
            "policy_version = 1\nrequire_quantum_safe = true\n[locked]\nnotification_hide_content = true\n",
        )],
    );
    h.idle().await;
    let s = h.core.snapshot();
    assert!(s.require_quantum_safe && s.notification_hide_content);
    assert!(s.policy_json.contains("require_quantum_safe") && s.policy_json.contains("a.toml"));
    h.send(Command::SetRequireQuantumSafe(false));
    h.send(Command::SetNotificationHideContent(false));
    let s = h.core.snapshot();
    assert!(s.require_quantum_safe && s.notification_hide_content);
    assert!(
        s.error_text.contains("managed by your organisation"),
        "{}",
        s.error_text
    );
    // What the policy leaves open still works.
    h.send(Command::SetLoadExternalOnClick(false));
    assert!(!h.core.snapshot().load_external_on_click);
    // Setting the value the policy fixes anyway is no refusal.
    h.send(Command::ClearError);
    h.send(Command::SetRequireQuantumSafe(true));
    assert!(h.core.snapshot().error_text.is_empty());
}

#[tokio::test]
async fn the_saved_choice_is_kept_in_the_file_under_a_fixed_value() {
    let dir = temp_dir("pol-file");
    std::fs::write(
        dir.join("gui.json"),
        r#"{"requireQuantumSafe": false, "loadExternalOnClick": true}"#,
    )
    .unwrap();
    let policy = policy_of(
        &dir,
        &[(
            "a.toml",
            "policy_version = 1\nrequire_quantum_safe = true\n",
        )],
    );
    let h = start_in(dir.clone(), &FakeFactory::new(&[]), move |c, _| {
        c.policy = policy;
    });
    assert!(
        h.core.snapshot().require_quantum_safe,
        "the policy wins at start"
    );
    h.send(Command::SetLoadExternalOnClick(false));
    h.idle().await;
    until_ok("file", || {
        read_json(&dir.join("gui.json"))["loadExternalOnClick"] == false
    })
    .await;
    // The fixed one was not written over the person's own choice.
    assert_eq!(
        read_json(&dir.join("gui.json"))["requireQuantumSafe"],
        false
    );
}

#[tokio::test]
async fn kinds_of_account_and_servers_outside_the_allowlist_are_refused() {
    let h = with_policy(
        "pol-accounts",
        &[(
            "a.toml",
            "policy_version = 1\n[backends]\nallow = [\"talk\", \"matrix\"]\n[servers]\nmatrix = [\"*.corp.example.invalid\"]\n",
        )],
    );
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: true,
        server: String::new(),
    });
    let s = h.core.snapshot();
    assert!(
        s.error_text.contains("does not allow this kind of account"),
        "{}",
        s.error_text
    );
    assert_eq!(s.sign_in_state, "idle");
    h.send(Command::ClearError);
    h.send(Command::BeginPasswordSignIn {
        backend: "matrix".into(),
        server: "https://evil.example.invalid".into(),
        user: "alice".into(),
        password: Password("pw".into()),
    });
    assert!(
        h.core
            .snapshot()
            .error_text
            .contains("does not allow this server"),
        "{}",
        h.core.snapshot().error_text
    );
    h.send(Command::ClearError);
    // An allowed server is not refused by the policy (the fake factory is not Matrix, so
    // the sign-in itself ends some other way).
    h.send(Command::BeginPasswordSignIn {
        backend: "matrix".into(),
        server: "https://m.corp.example.invalid".into(),
        user: "alice".into(),
        password: Password("pw".into()),
    });
    assert!(!h.core.snapshot().error_text.contains("organisation"));
}

#[tokio::test]
async fn stored_accounts_the_policy_forbids_are_not_started_but_kept() {
    let dir = temp_dir("pol-restore");
    let policy = policy_of(
        &dir,
        &[(
            "a.toml",
            "policy_version = 1\n[backends]\nallow = [\"talk\"]\n",
        )],
    );
    let factory = FakeFactory::new(&["p1"]);
    let h = start_in(dir, &factory, move |c, _| c.policy = policy);
    until_ok("error", || {
        h.core.snapshot().error_text.contains("organisation")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        factory.made().is_empty(),
        "no process for a forbidden account"
    );
}

#[tokio::test]
async fn a_broken_file_with_strict_on_error_stops_new_accounts_only() {
    let h = with_policy(
        "pol-strict",
        &[
            ("a.toml", "policy_version = 1\nstrict_on_error = true\n"),
            ("b.toml", "policy_version = 1\nplugins = 7\n"),
        ],
    );
    h.send(Command::BeginSignIn {
        backend: "corp".into(),
        kind: AccountKind::Work,
        browser: true,
        server: String::new(),
    });
    assert!(
        h.core.snapshot().error_text.contains("policy has an error"),
        "{}",
        h.core.snapshot().error_text
    );
    assert!(h.core.snapshot().policy_json.contains("b.toml"));
}

#[tokio::test]
async fn the_update_check_follows_the_policy() {
    let mock = updates::Mock::new(vec![Ok("[]".into())]);
    let dir = temp_dir("pol-updates-off");
    let policy = policy_of(
        &dir,
        &[(
            "a.toml",
            "policy_version = 1\n[locked]\ncheck_updates = false\n",
        )],
    );
    let m = mock.clone();
    let h = start_in(dir, &FakeFactory::new(&[]), move |c, _| {
        c.policy = policy;
        c.release_provider = Some(m as Arc<dyn crate::core::update::ReleaseProvider>);
    });
    h.send(Command::SetCheckUpdates(true));
    h.idle().await;
    assert!(!h.core.snapshot().check_updates);
    assert_eq!(mock.calls(), 0);
    assert!(
        h.core
            .snapshot()
            .error_text
            .contains("managed by your organisation")
    );
    // Also through the data sheet's switch.
    h.send(Command::SetFeatureEnabled {
        account: "app".into(),
        feature: "updates".into(),
        enabled: true,
    });
    h.idle().await;
    assert!(!h.core.snapshot().check_updates && mock.calls() == 0);

    // A policy can only restrict: forcing the check on is ignored with a warning, and the
    // check stays off until the person switches it on.
    let mock = updates::Mock::new(vec![Ok("[]".into())]);
    let dir = temp_dir("pol-updates-on");
    let policy = policy_of(
        &dir,
        &[(
            "a.toml",
            "policy_version = 1\n[locked]\ncheck_updates = true\n",
        )],
    );
    let m = mock.clone();
    let h = start_in(dir, &FakeFactory::new(&[]), move |c, _| {
        c.policy = policy;
        c.release_provider = Some(m as Arc<dyn crate::core::update::ReleaseProvider>);
    });
    h.idle().await;
    assert!(!h.core.snapshot().check_updates);
    assert_eq!(mock.calls(), 0);
    h.send(Command::SetCheckUpdates(true));
    h.until("on", |s| s.check_updates).await;
}

#[tokio::test]
async fn no_policy_changes_nothing() {
    let h = start("pol-none", &FakeFactory::new(&[]));
    h.send(Command::SetRequireQuantumSafe(true));
    assert!(h.core.snapshot().require_quantum_safe && h.core.snapshot().error_text.is_empty());
    let v: serde_json::Value = serde_json::from_str(&h.core.snapshot().policy_json).unwrap();
    assert_eq!(v["present"], false);
}
