// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! TLS key-exchange groups as the TLS report and the call media's DTLS log
//! name them.

use super::*;

/// Groups OpenSSL reports by IANA code point (with `TLSEXT_NID_UNKNOWN)`:
/// ML-KEM alone and its hybrids, and the finite-field groups.
#[test]
fn code_point_groups_have_their_rfc_names() {
    for (code, name) in [
        (0x0200, "MLKEM512"),
        (0x0201, "MLKEM768"),
        (0x0202, "MLKEM1024"),
        (0x11EB, "SecP256r1MLKEM768"),
        (0x11EC, HYBRID_GROUP),
        (0x11ED, "SecP384r1MLKEM1024"),
        (0x0100, "ffdhe2048"),
        (0x0101, "ffdhe3072"),
        (0x0102, "ffdhe4096"),
        (0x0103, "ffdhe6144"),
        (0x0104, "ffdhe8192"),
    ] {
        assert_eq!(group_name(TLSEXT_NID_UNKNOWN | code), name, "{code:#x}");
    }
    assert_eq!(group_name(TLSEXT_NID_UNKNOWN | 0x1234), "group 0x1234");
}

/// Groups OpenSSL knows by NID: TLS's name for P-256, OpenSSL's short
/// name for the rest.
#[test]
fn nid_groups_have_tls_names() {
    assert_eq!(group_name(Nid::X9_62_PRIME256V1.as_raw()), "secp256r1");
    assert_eq!(group_name(Nid::SECP384R1.as_raw()), "secp384r1");
}

#[test]
fn a_handshake_says_whether_it_was_post_quantum() {
    let h = |group: &str| Handshake {
        version: "TLSv1.3".into(),
        group: group.into(),
        cipher: "TLS_AES_256_GCM_SHA384".into(),
    };
    assert!(h("X25519MLKEM768").post_quantum());
    assert!(h("mlkem1024").post_quantum());
    assert!(!h("secp384r1").post_quantum());
    assert_eq!(
        h("X25519MLKEM768").to_string(),
        "TLSv1.3 X25519MLKEM768 TLS_AES_256_GCM_SHA384"
    );
    assert_eq!(h("").to_string(), "TLSv1.3 - TLS_AES_256_GCM_SHA384");
}

#[test]
fn a_handshake_has_a_readable_version() {
    let h = |v: &str| Handshake {
        version: v.into(),
        group: String::new(),
        cipher: String::new(),
    };
    assert_eq!(h("TLSv1.3").version_label(), "TLS 1.3");
    assert_eq!(h("TLSv1.2").version_label(), "TLS 1.2");
    assert_eq!(h("DTLSv1.2").version_label(), "DTLSv1.2");
}

/// No code of the crate turns certificate or host name checks off: the
/// switches of reqwest, native-tls and OpenSSL that do it appear nowhere
/// in the sources (the needles are spelled in pieces so this file doesn't
/// match itself).
#[test]
fn no_code_turns_certificate_checks_off() {
    let needles = [
        ["danger", "_accept"].concat(),
        ["accept", "_invalid"].concat(),
        ["SslVerifyMode", "::NONE"].concat(),
        ["set", "_verify("].concat(),
        ["verify_hostname", "(false"].concat(),
        ["No", "Verify"].concat(),
        ["dangerous", "()"].concat(),
    ];
    let mut stack = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut files = 0;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files += 1;
                let text = std::fs::read_to_string(&path).unwrap();
                for n in &needles {
                    assert!(!text.contains(n.as_str()), "{} in {}", n, path.display());
                }
            }
        }
    }
    assert!(files > 50);
}
