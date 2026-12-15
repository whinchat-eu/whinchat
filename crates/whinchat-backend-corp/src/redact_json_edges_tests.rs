// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! JSON in log lines that is only partly what it seems: text that looks
//! like JSON but isn't, credentials already taken out or not strings,
//! lists inside credential and personal fields, and the chat addresses
//! that look like e-mail but aren't anyone's.

use super::*;

#[test]
fn json_in_a_string_that_isnt_json_or_has_nothing_to_hide_stays() {
    for line in [
        r#"reply {"note": "{not json"} end"#,
        r#"reply {"note": "{\"count\": 1}"} end"#,
        r#"reply {"note": "[1, 2]"} end"#,
    ] {
        assert_eq!(scrub_secrets(line), line);
    }
}

#[test]
fn a_credential_already_out_or_not_a_string_stays() {
    for line in [
        r#"{"password":"<redacted>"}"#,
        r#"{"accessToken":5,"ok":true}"#,
        r#"{"refreshToken":null}"#,
    ] {
        assert_eq!(scrub_secrets(line), line);
    }
}

#[test]
fn token_shaped_strings_in_a_credentials_list_go() {
    let opaque = "a".repeat(40);
    let line = format!(r#"{{"skypeToken":{{"list":["{opaque}","short"],"expiresIn":86399}}}}"#);
    let out = scrub_secrets(&line);
    // (The output isn't printed on failure: it is what a log would get.)
    assert!(!out.contains(&opaque));
    assert!(out.contains(r#""list":["<redacted>","short"]"#));
    assert!(out.contains(r#""expiresIn":86399"#));
}

#[test]
fn a_decryption_keys_strings_go_wherever_they_are() {
    let out = scrub_secrets(r#"{"decryptionKey":["k1","k2",""],"n":{"decryptionKey":7}}"#);
    assert!(out.contains(r#""decryptionKey":["<redacted>","<redacted>",""]"#));
    assert!(out.contains(r#""decryptionKey":7"#));
}

#[test]
fn a_personal_fields_list_is_hidden_too() {
    let out = mask_personal(r#"{"displayName":["Ann Lee",""],"id":"8:orgid:1"}"#);
    assert!(out.contains(r#""displayName":["<hidden>",""]"#), "{out}");
    assert!(!out.contains("Ann"), "{out}");
    // Only at the personal level.
    let line = r#"{"displayName":["Ann Lee"]}"#;
    assert_eq!(scrub_secrets(line), line);
}

#[test]
fn chat_addresses_are_not_e_mail() {
    let out = mask_personal(
        "posting to 19:abc@thread.v2, 19:uni01_xyz@unq.gbl.spaces for ann.lee@example.com",
    );
    assert_eq!(
        out,
        "posting to 19:abc@thread.v2, 19:uni01_xyz@unq.gbl.spaces for <email>"
    );
}
