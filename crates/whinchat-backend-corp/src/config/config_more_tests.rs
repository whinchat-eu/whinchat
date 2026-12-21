// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The config's own accessors, its debug print, profile names and folders,
//! and failed writes.

use super::*;

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ost-config-more-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn stored_values_round_trip_and_bad_json_reads_as_none() {
    let mut c = Config::default();
    assert!(c.get_region_gtms().is_none());
    assert!(c.get_license_details().is_none());
    c.set_license_details(serde_json::json!({"isFreemium": true}));
    assert_eq!(c.get_license_details().unwrap()["isFreemium"], true);
    c.license_details = Some("{not json".into());
    assert!(c.get_license_details().is_none());
    c.region_gtms = Some("[unterminated".into());
    assert!(c.get_region_gtms().is_none());
    c.set_ic3_token("ic3".into(), Some(60));
    c.set_recorder_token("rec".into(), None);
    c.set_graph_token("graph".into(), Some(60));
    c.set_skype_token("skype".into(), Some(60));
    assert_eq!(c.get_ic3_token().unwrap().token, "ic3");
    assert_eq!(c.get_recorder_token().unwrap().token, "rec");
    assert_eq!(c.get_graph_token().unwrap().token, "graph");
    assert_eq!(c.get_skype_token().unwrap().token, "skype");
    assert!(c.secrets().any());
    // Settings without the tokens.
    c.auth_flow = Some("teams-web".into());
    c.allow_token_file = true;
    let settings = c.clone_settings();
    assert!(!settings.secrets().any());
    assert_eq!(settings.auth_flow.as_deref(), Some("teams-web"));
    assert!(settings.allow_token_file);
    assert_eq!(settings.license_details, c.license_details);
}

#[test]
fn each_kind_of_token_counts_as_a_secret() {
    assert!(!Secrets::default().any());
    let t = || Some(StoredToken::new("t".into(), None));
    let all = [
        Secrets {
            access_token: t(),
            ..Default::default()
        },
        Secrets {
            refresh_token: Some("r".into()),
            ..Default::default()
        },
        Secrets {
            skype_token: t(),
            ..Default::default()
        },
        Secrets {
            graph_token: t(),
            ..Default::default()
        },
        Secrets {
            ic3_token: t(),
            ..Default::default()
        },
        Secrets {
            recorder_token: t(),
            ..Default::default()
        },
    ];
    for s in all {
        assert!(s.any());
        let back: Secrets = serde_json::from_str(&s.to_json()).unwrap();
        assert!(back.any());
    }
}

#[test]
fn the_debug_print_hides_every_token_and_the_service_details() {
    let mut c = crate::test_support::signed_in_config();
    c.set_license_details(serde_json::json!({"sku": "E5-licence-detail"}));
    let d = format!("{c:?}");
    for secret in [
        "test-access",
        "test-refresh",
        "test-skype",
        "test-graph",
        "test-ic3",
        "test-recorder",
        "amer.ng.msg",
        "E5-licence-detail",
    ] {
        assert!(
            !d.contains(secret),
            "a token or service detail is in the debug print"
        );
    }
    assert!(d.contains("Test User"), "{d}");
    assert!(d.contains("tenant_id"), "{d}");
}

#[test]
fn profile_names_are_plain_words() {
    for ok in ["test2", "spa-test", "room_1", "console", "com10", "com0"] {
        assert!(valid_profile_name(ok), "{ok}");
        assert!(profile_dir(ok).unwrap().ends_with(format!("profiles/{ok}")));
    }
    for bad in [
        "", "..", "a/b", "a b", "ü", "x.y", "Foo", "ROOM_1", "con", "nul", "aux", "prn", "com1",
        "com9", "lpt1", "lpt9",
    ] {
        assert!(!valid_profile_name(bad), "{bad:?}");
    }
    assert!(profile_dir("../escape").is_err());
    assert!(profile_dir("a/b").is_err());
    // "" is the first account's own folder, the profiles' parent.
    let first = profile_dir("").unwrap();
    assert_eq!(profile_dir("p").unwrap(), first.join("profiles").join("p"));
    // A profile that has never written a summary has none.
    assert!(hub_summary("ost-coverage-no-such-profile").is_none());
    assert!(hub_summary("../escape").is_none());
}

#[test]
fn a_config_naming_the_keyring_is_read_as_such() {
    let d = scratch("flag");
    let p = d.join("config.toml");
    assert!(!on_disk_in_keyring(&p), "no file");
    fs::write(&p, "tokens_in_keyring = true\n").unwrap();
    assert!(on_disk_in_keyring(&p));
    fs::write(&p, "tenant_id = \"t\"\n").unwrap();
    assert!(!on_disk_in_keyring(&p));
    fs::write(&p, "not = [toml").unwrap();
    assert!(!on_disk_in_keyring(&p));
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_failed_write_leaves_neither_file_nor_temporary_copy() {
    let d = scratch("write");
    // A folder with something in it where the file goes: the rename fails.
    fs::create_dir_all(d.join("config.toml").join("inside")).unwrap();
    let err = write_private(&d.join("config.toml"), b"x").unwrap_err();
    assert_eq!(err.to_string(), "Failed to replace config file");
    let names: Vec<String> = fs::read_dir(&d)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["config.toml"]);
    // A folder that isn't there: the temporary file can't be made.
    let err = write_private(&d.join("missing").join("config.toml"), b"x").unwrap_err();
    assert_eq!(err.to_string(), "Failed to write config file");
    // Nor can a folder be made under a file.
    fs::write(d.join("plain"), b"").unwrap();
    assert!(create_private_dir(&d.join("plain").join("sub")).is_err());
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_config_file_that_is_not_toml_is_an_error() {
    let d = scratch("parse");
    let p = d.join("config.toml");
    fs::write(&p, "access_token = [").unwrap();
    let err = Config::load_from(&p, None, true, "teams-tokens:coverage-parse").unwrap_err();
    assert_eq!(err.to_string(), "Failed to parse config file");
    fs::remove_dir_all(&d).unwrap();
}
