// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! More of the organization policy: a policy file read from disk with its
//! warnings (a file others can change, one root doesn't own, one that
//! can't be read), Settings' view of what's managed, and the log ceiling.

use super::*;
use std::os::unix::fs::PermissionsExt;

/// A folder of its own under the temporary directory.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ost-policy-more-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A valid policy is read with its keys and its own warnings, and one
/// others may change is flagged (it still applies, as Teams' would).
#[test]
fn a_policy_file_is_read_and_its_permissions_checked() {
    let dir = scratch("perm");
    let f = dir.join("policy.json");
    std::fs::write(
        &f,
        r#"{"schemaVersion": 1, "teamsRooms": false, "maxLogLevel": "info", "frobnicate": 1}"#,
    )
    .unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o666)).unwrap();
    let l = load_from(&f);
    assert_eq!(l.source.as_deref(), Some(f.as_path()));
    assert_eq!(l.schema_version, Some(1));
    assert_eq!(l.policy.teams_rooms, Some(false));
    assert!(!l.policy.teams_rooms_allowed());
    assert!(
        l.warnings
            .iter()
            .any(|w| w == "the policy file is writable by others than its owner"),
        "{:?}",
        l.warnings
    );
    assert!(l.warnings.iter().any(|w| w.contains("frobnicate")));
    // Owned by whoever runs the tests: flagged unless that's root.
    let root_owned = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&f).unwrap()) == 0;
    assert_eq!(
        l.warnings
            .iter()
            .any(|w| w == "the policy file isn't owned by root"),
        !root_owned && !in_flatpak()
    );

    // Only its owner may change it: no permission warning.
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
    let l = load_from(&f);
    assert!(!l.warnings.iter().any(|w| w.contains("writable")));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A policy path that can't be read (a folder) is no policy, with a
/// warning naming why.
#[test]
fn an_unreadable_policy_is_no_policy_with_a_warning() {
    let dir = scratch("unreadable");
    let l = load_from(&dir);
    assert_eq!(l.source.as_deref(), Some(dir.as_path()));
    assert!(l.policy.is_empty());
    assert_eq!(l.warnings.len(), 1);
    assert!(l.warnings[0].starts_with("couldn't read the policy: "));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Settings' view: whether anything is managed, the locked settings and
/// account settings, and each feature's switch.
#[test]
fn settings_see_what_the_policy_manages() {
    let none = Policy::default().ui_json();
    assert_eq!(none["managed"], false);
    assert_eq!(none["locked"], serde_json::json!({}));
    assert_eq!(none["account"], serde_json::json!([]));
    for feature in [
        "updateCheck",
        "betterTogether",
        "teamsRooms",
        "copilot",
        "connectedExperiences",
        "feedback",
    ] {
        assert_eq!(none[feature], true, "{feature} is allowed by default");
    }
    assert_eq!(none["cameras"], false);
    assert_eq!(none["microphones"], false);

    let (p, _, w) = parse(
        r#"{"schemaVersion": 1, "teamsRooms": false, "copilot": false, "connectedExperiences": false,
            "allowedCameras": ["Test camera"], "updateCheck": false}"#,
    )
    .unwrap();
    assert!(w.is_empty(), "{w:?}");
    let v = p.ui_json();
    assert_eq!(v["managed"], true);
    assert_eq!(v["teamsRooms"], false);
    assert_eq!(v["copilot"], false);
    assert_eq!(v["connectedExperiences"], false);
    assert_eq!(v["updateCheck"], false);
    assert_eq!(v["betterTogether"], true);
    assert_eq!(v["cameras"], true);
    assert_eq!(v["microphones"], false);
    assert_eq!(
        v["account"],
        serde_json::json!([
            {"name": "controllerConnectedServicesEnabled", "path": "", "value": "false"},
            {"name": "userPersonalSettings", "path": "messagingSettings.shouldShowMetaOSCopilotApp", "value": false},
        ])
    );
}

/// maxLogLevel caps the log at its level.
#[test]
fn the_log_ceiling_follows_max_log_level() {
    use tracing::level_filters::LevelFilter;
    let with = |level: &str| Policy {
        max_log_level: Some(level.into()),
        ..Default::default()
    };
    assert_eq!(Policy::default().log_ceiling(), None);
    assert_eq!(with("error").log_ceiling(), Some(LevelFilter::ERROR));
    assert_eq!(with("warn").log_ceiling(), Some(LevelFilter::WARN));
    assert_eq!(with("info").log_ceiling(), Some(LevelFilter::INFO));
    assert_eq!(with("debug").log_ceiling(), Some(LevelFilter::DEBUG));
    assert_eq!(with("trace").log_ceiling(), Some(LevelFilter::TRACE));
}
