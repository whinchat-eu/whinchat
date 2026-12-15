// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Sealed files that aren't, and a store whose file can't be read,
//! written or removed.

use super::*;

/// `n` random bytes (a test secret or IV, never a fixed one).
fn random(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).unwrap();
    b
}

fn store(name: &str) -> (PathBuf, PortalStore) {
    let d = std::env::temp_dir().join(format!("ost-sealed-edge-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let s = PortalStore::with_secret(&d, "teams-tokens@app", &random(64));
    (d, s)
}

#[test]
fn files_that_are_not_sealed_sign_ins_are_refused() {
    let (d, s) = store("shape");
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join(FILE_NAME);
    let refused = |text: &str| {
        std::fs::write(&path, text).unwrap();
        s.get().unwrap_err()
    };
    assert_eq!(refused("not json"), "the sealed sign-in isn't valid");
    assert_eq!(
        refused(r#"{"v":2,"iv":"","ct":"","mac":""}"#),
        "the sealed sign-in has an unknown format"
    );
    assert_eq!(
        refused(r#"{"v":1,"ct":"AA==","mac":"AA=="}"#),
        "the sealed sign-in isn't valid"
    );
    assert_eq!(
        refused(r#"{"v":1,"iv":"!!","ct":"AA==","mac":"AA=="}"#),
        "the sealed sign-in isn't valid"
    );
    assert_eq!(
        refused(r#"{"v":1,"iv":"AA==","ct":"AA==","mac":"AA=="}"#),
        "the sealed sign-in doesn't match this app's secret"
    );
    // Sealed right, but not text inside.
    let iv = random(16);
    let mut ct = vec![0xff, 0xfe, 0xfd];
    Aes256Ctr::new_from_slices(&s.enc, &iv)
        .unwrap()
        .apply_keystream(&mut ct);
    let tag = s.tag(&iv, &ct).finalize().into_bytes();
    let sealed = serde_json::json!({
        "v": 1, "iv": STANDARD.encode(iv), "ct": STANDARD.encode(&ct), "mac": STANDARD.encode(tag),
    });
    assert_eq!(
        refused(&sealed.to_string()),
        "the sealed sign-in isn't valid"
    );
    // A wrong-length IV is refused by the cipher, after the MAC matched.
    let short_iv = random(4);
    let tag = s.tag(&short_iv, b"x").finalize().into_bytes();
    let sealed = serde_json::json!({
        "v": 1, "iv": STANDARD.encode(short_iv), "ct": STANDARD.encode(b"x"), "mac": STANDARD.encode(tag),
    });
    assert!(!refused(&sealed.to_string()).is_empty());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_store_whose_file_is_a_folder_reports_errors() {
    let (d, s) = store("folder");
    std::fs::create_dir_all(d.join(FILE_NAME).join("inside")).unwrap();
    assert!(s.get().is_err(), "reading a folder fails");
    assert!(s.delete().is_err(), "removing a folder as a file fails");
    assert!(s.set("tokens").is_err(), "replacing a folder fails");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_store_under_a_file_cannot_be_written() {
    let (d, _) = store("under");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("plain"), b"").unwrap();
    let s = PortalStore::with_secret(&d.join("plain"), "a", &random(32));
    assert!(s.set("tokens").is_err());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn outside_the_flatpak_there_is_no_portal_store() {
    if std::path::Path::new("/.flatpak-info").exists() {
        return;
    }
    assert!(!in_flatpak());
}
