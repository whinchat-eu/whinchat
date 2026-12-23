use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use super::*;

fn me() -> Trust {
    Trust {
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        owners: vec![unsafe { libc::geteuid() }],
    }
}

fn put(dir: &Path, name: &str, text: &str) {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
}

fn folder() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    d
}

fn view(dir: &Path) -> PolicyView {
    load_dirs(&[(dir.to_path_buf(), me())])
}

#[test]
fn no_folder_means_no_policy() {
    let v = load_dirs(&[("/nonexistent/whinchat/policy.d".into(), Trust::root())]);
    assert!(!v.active());
    assert!(v.policy().files.is_empty());
    assert!(
        v.check_account("talk", Some("x.example.invalid"), true)
            .is_ok()
    );
    assert!(v.plugins_allowed() && v.ai_allowed() && v.crash_reports_allowed());
    assert!(v.calls_allowed() && v.call_video_allowed() && v.screen_share_allowed());
}

#[test]
fn hide_ip_can_only_be_forced_on() {
    let view = |text: &str| {
        let (l, w) = parse(&format!("policy_version = 1\n{text}")).unwrap();
        assert!(w.is_empty(), "{w:?}");
        PolicyView::from(Policy::merge(
            &[("10-x.toml".into(), l)],
            Vec::new(),
            Vec::new(),
        ))
    };
    let none = view("");
    assert!(!none.hide_ip_required());
    // Without the key the person's choice stands.
    assert!(!none.effective("calls_hide_ip", false) && none.effective("calls_hide_ip", true));
    let forced = view("calls_hide_ip = true");
    assert!(forced.hide_ip_required());
    assert_eq!(forced.forced("calls_hide_ip"), Some(true));
    assert!(forced.effective("calls_hide_ip", false));
    assert_eq!(forced.source("calls_hide_ip"), Some("10-x.toml"));
    // `false` forces nothing (a policy cannot widen), and a wrong type invalidates the file.
    assert!(!view("calls_hide_ip = false").hide_ip_required());
    assert!(parse("policy_version = 1\ncalls_hide_ip = \"yes\"").is_err());
    // The same through `[locked]`: only the safer value is taken.
    let locked = view("[locked]\ncalls_hide_ip = true");
    assert_eq!(locked.forced("calls_hide_ip"), Some(true));
}

#[test]
fn calls_video_and_screen_share_can_be_forbidden_one_by_one() {
    let view = |text: &str| {
        let (l, w) = parse(&format!("policy_version = 1\n{text}")).unwrap();
        assert!(w.is_empty(), "{w:?}");
        let p = Policy::merge(&[("10-x.toml".into(), l)], Vec::new(), Vec::new());
        PolicyView::from(p)
    };
    let none = view("");
    assert!(none.calls_allowed() && none.call_video_allowed() && none.screen_share_allowed());
    let screen = view("screen_share = \"forbidden\"");
    assert!(screen.call_video_allowed() && !screen.screen_share_allowed());
    // Video off also takes the screen with it: it is a video track.
    let video = view("call_video = \"forbidden\"");
    assert!(video.calls_allowed() && !video.call_video_allowed() && !video.screen_share_allowed());
    let calls = view("calls = \"forbidden\"");
    assert!(!calls.calls_allowed() && !calls.call_video_allowed() && !calls.screen_share_allowed());
    assert_eq!(calls.source("calls"), Some("10-x.toml"));
    // "allowed" is the default and widens nothing; other values make the file invalid.
    assert!(view("calls = \"allowed\"").calls_allowed());
    assert!(parse("policy_version = 1\ncalls = true").is_err());
    assert!(parse("policy_version = 1\ncall_video = \"off\"").is_err());
    // Two files: one forbidding is enough.
    let (a, _) = parse("policy_version = 1\ncalls = \"allowed\"").unwrap();
    let (b, _) = parse("policy_version = 1\ncalls = \"forbidden\"").unwrap();
    let p = Policy::merge(
        &[("10-a.toml".into(), a), ("20-b.toml".into(), b)],
        Vec::new(),
        Vec::new(),
    );
    assert!(!PolicyView::from(p).calls_allowed());
}

#[test]
fn a_full_file_parses() {
    let text = r#"
policy_version = 1
description = "Managed by IT"
require_quantum_safe = true
plugins = "forbidden"
crash_reports = "forbidden"
ai = "forbidden"
pgp_network = "forbidden"
calls = "forbidden"
call_video = "forbidden"
screen_share = "forbidden"
require_proxy = true
[network]
deny_hosts = ["Tracker.example.com", "*.corp.example"]
[backends]
allow = ["talk", "matrix"]
[servers]
talk = ["chat.example.com", "*.corp.example"]
[retention]
max_cache_days = 30
forced_self_delete_days = 7
max_history_days = 90
[locked]
check_updates = false
load_external_on_click = true
"#;
    let (l, warnings) = parse(text).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(l.require_quantum_safe && l.plugins_forbidden && l.ai_forbidden);
    assert!(l.calls_forbidden && l.call_video_forbidden && l.screen_share_forbidden);
    assert_eq!(
        l.backends_allow.as_deref(),
        Some(&["talk".to_string(), "matrix".to_string()][..])
    );
    assert_eq!(l.max_cache_days, Some(30));
    assert!(!l.locked["check_updates"]);
    assert!(l.require_proxy);
    assert_eq!(l.deny_hosts, ["tracker.example.com", "*.corp.example"]);
}

#[test]
fn deny_hosts_holds_for_every_spelling_of_a_typed_server_address() {
    let d = folder();
    put(
        d.path(),
        "10-a.toml",
        "policy_version = 1\n[network]\ndeny_hosts = [\"bad.example.com\", \"*.zone.example.com\", \"198.51.100.7\", \"xn--bcher-kva.example\"]\n",
    );
    let v = view(d.path());
    for typed in [
        "bad.example.com",
        "BAD.Example.COM",
        "bad.example.com.",
        "bad.example.com:8443",
        "https://bad.example.com",
        "https://bad.example.com:8443/nextcloud/",
        "http://user@bad.example.com",
        "https://user:pw@bad.example.com/",
        "  bad.example.com  ",
        "bad%2eexample.com",
        "bad\u{3002}example.com",
        "a.zone.example.com",
        "x.y.zone.example.com/path",
        "198.51.100.7",
        "https://198.51.100.7:8448",
        // Another spelling of the same address.
        "0xc6336407",
        "3325256711",
        "198.51.100.7.",
        "b\u{fc}cher.example",
    ] {
        for backend in ["talk", "matrix", "teamserver"] {
            assert_eq!(
                v.check_server(backend, typed),
                Err(Denied::Server),
                "{backend}: {typed}"
            );
            assert_eq!(
                v.check_account(backend, Some(typed), true),
                Err(Denied::Server),
                "{backend}: {typed}"
            );
        }
    }
    // What the list does not name stays possible: the suffix itself for `*.`, look-alikes.
    for typed in [
        "zone.example.com",
        "xbad.example.com",
        "bad.example.com.evil.example",
        "good.example.com",
        "198.51.100.8",
    ] {
        assert_eq!(v.check_server("talk", typed), Ok(()), "{typed}");
    }
}

#[test]
fn the_proxy_rules_merge_as_restrictions() {
    let d = folder();
    put(
        d.path(),
        "10-a.toml",
        "policy_version = 1\n[network]\ndeny_hosts = [\"a.example.com\"]\n",
    );
    put(
        d.path(),
        "20-b.toml",
        "policy_version = 1\nrequire_proxy = true\n[network]\ndeny_hosts = [\"*.b.example.com\", \"a.example.com\"]\n",
    );
    let v = view(d.path());
    assert!(v.proxy_required());
    assert_eq!(v.deny_hosts(), ["a.example.com", "*.b.example.com"]);
    // Without a file: nothing is demanded or denied.
    let v = load_dirs(&[("/nonexistent/whinchat/policy.d".into(), Trust::root())]);
    assert!(!v.proxy_required() && v.deny_hosts().is_empty());
    for bad in [
        "policy_version = 1\nrequire_proxy = \"yes\"",
        "policy_version = 1\nnetwork = 3",
        "policy_version = 1\n[network]\ndeny_hosts = [\"bad host\"]",
        "policy_version = 1\n[network]\ndeny_hosts = \"a.example.com\"",
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn bad_files_are_invalid_and_odd_keys_only_warn() {
    for bad in [
        "",
        "policy_version = 2",
        "policy_version = \"1\"",
        "policy_version = 1\nplugins = true",
        "policy_version = 1\nplugins = \"maybe\"",
        "policy_version = 1\nrequire_quantum_safe = \"yes\"",
        "policy_version = 1\n[retention]\nmax_cache_days = -1",
        "policy_version = 1\n[retention]\nmax_cache_days = 99999",
        "policy_version = 1\n[retention]\nmax_cache_days = 1.5",
        "policy_version = 1\n[servers]\ntalk = [\"bad host\"]",
        "policy_version = 1\n[servers]\ntalk = \"x.example\"",
        "policy_version = 1\n[locked]\ncheck_updates = \"no\"",
        "policy_version = 1\nbackends = 3",
        "policy_version = 1\nplugins = \"forbidden\"\nplugins = \"allowed\"",
        "\u{0}\u{1}\u{2} binary",
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    let (l, w) =
        parse("policy_version = 1\nfuture_key = 1\n[locked]\nnope = true\n[retention]\nx = 1")
            .unwrap();
    assert_eq!(w.len(), 3, "{w:?}");
    assert!(l.locked.is_empty());
    // Only talk and matrix have a server to restrict.
    let (l, w) = parse("policy_version = 1\n[servers]\ncorp = [\"x.example\"]").unwrap();
    assert!(l.servers.is_empty() && w.len() == 1);
}

#[test]
fn hostile_text_never_panics() {
    let deep = format!(
        "policy_version = 1\nx = {}{}",
        "[".repeat(5000),
        "]".repeat(5000)
    );
    let _ = parse(&deep);
    let _ = parse(&"a = 1\n".repeat(30_000));
    let _ = parse(&format!(
        "policy_version = 1\n[servers]\ntalk = [{}]",
        "\"a.example\",".repeat(10_000)
    ));
    let big = "#".repeat(70_000);
    assert!(parse(&big).is_err());
    let keys: String = (0..2000).map(|i| format!("k{i} = {i}\n")).collect();
    assert!(parse(&format!("policy_version = 1\n{keys}")).is_ok());
    let _ = parse("policy_version = 1\n[a.b.c.d]\n[[x]]\n[[x]]\n");
    let _ = parse("policy_version = 1\ndescription = \"\\u0000\\u202e\"");
}

#[test]
fn files_merge_in_order_and_only_restrict() {
    let d = folder();
    put(
        d.path(),
        "10-base.toml",
        "policy_version = 1\nrequire_quantum_safe = true\n[backends]\nallow = [\"talk\", \"matrix\", \"telegram\"]\n[retention]\nmax_cache_days = 90\n[locked]\ncheck_updates = true\nplugins_enabled = true\n",
    );
    put(
        d.path(),
        "20-more.toml",
        "policy_version = 1\nrequire_quantum_safe = false\n[backends]\nallow = [\"talk\", \"corp\"]\n[retention]\nmax_cache_days = 30\n[locked]\ncheck_updates = false\n",
    );
    put(
        d.path(),
        "30-plugins.toml",
        "policy_version = 1\nplugins = \"forbidden\"\n",
    );
    put(d.path(), "notes.txt", "not a policy");
    put(
        d.path(),
        ".hidden.toml",
        "policy_version = 1\nai = \"forbidden\"",
    );
    let v = view(d.path());
    // `false` in a later file does not undo `true` in an earlier one.
    assert!(v.quantum_required());
    assert_eq!(
        v.policy().backends_allow.as_deref(),
        Some(&["talk".to_string()][..])
    );
    assert!(v.check_backend("talk").is_ok());
    assert_eq!(v.check_backend("matrix"), Err(Denied::Backend));
    assert_eq!(v.max_cache_days(), Some(30));
    assert_eq!(v.source("max_cache_days"), Some("20-more.toml"));
    // Two files fix `check_updates`: the later one counts.
    assert_eq!(v.forced("check_updates"), Some(false));
    // `[locked] plugins_enabled = true` cannot undo `plugins = "forbidden"`.
    assert_eq!(v.forced("plugins_enabled"), Some(false));
    assert_eq!(v.check_plugins(), Err(Denied::Plugins));
    assert_eq!(
        v.check_setting("require_quantum_safe", false),
        Err(Denied::Locked("require_quantum_safe".into()))
    );
    assert!(v.check_setting("require_quantum_safe", true).is_ok());
    assert!(
        v.ai_allowed(),
        "dot files and other extensions are not read"
    );
    assert_eq!(v.policy().files.len(), 3);
    // Quantum-only and Telegram cannot go together.
    assert_eq!(
        v.check_account("talk", Some("x.example.invalid"), true),
        Ok(())
    );
}

#[test]
fn server_allowlists_match_hosts_not_text() {
    let d = folder();
    put(
        d.path(),
        "a.toml",
        "policy_version = 1\n[servers]\ntalk = [\"chat.example.com\", \"*.corp.example\"]\n",
    );
    put(
        d.path(),
        "b.toml",
        "policy_version = 1\n[servers]\ntalk = [\"chat.example.com\", \"a.corp.example\", \"*.other.example\"]\n",
    );
    let v = view(d.path());
    let ok = |s: &str| v.check_server("talk", s).is_ok();
    assert!(ok("chat.example.com"));
    assert!(ok("https://CHAT.example.com:8443/nextcloud"));
    assert!(ok("a.corp.example"));
    // A server must be on every file's list.
    assert!(!ok("b.corp.example"));
    assert!(!ok("x.other.example"));
    // Text tricks.
    assert!(!ok("https://chat.example.com@evil.example/"));
    assert!(!ok("chat.example.com.evil.example"));
    assert!(!ok("evilchat.example.com"));
    assert!(!ok("https://[::1]/"));
    assert!(!ok(""));
    // Matrix is not restricted here.
    assert!(v.check_server("matrix", "anything.example").is_ok());
    // A restricted backend needs a server when one is added.
    assert_eq!(v.check_account("talk", None, true), Err(Denied::Server));
    // The apex is not covered by `*.suffix`.
    let d2 = folder();
    put(
        d2.path(),
        "a.toml",
        "policy_version = 1\n[servers]\nmatrix = [\"*.corp.example\"]\n",
    );
    let v2 = view(d2.path());
    assert!(v2.check_server("matrix", "corp.example").is_err());
    assert!(v2.check_server("matrix", "m.corp.example").is_ok());
}

#[test]
fn untrusted_files_are_ignored_with_a_reason() {
    let d = folder();
    put(
        d.path(),
        "10-good.toml",
        "policy_version = 1\nai = \"forbidden\"\n",
    );
    put(
        d.path(),
        "20-writable.toml",
        "policy_version = 1\nplugins = \"forbidden\"\n",
    );
    std::fs::set_permissions(
        d.path().join("20-writable.toml"),
        std::fs::Permissions::from_mode(0o664),
    )
    .unwrap();
    put(
        d.path(),
        "30-world.toml",
        "policy_version = 1\nplugins = \"forbidden\"\n",
    );
    std::fs::set_permissions(
        d.path().join("30-world.toml"),
        std::fs::Permissions::from_mode(0o646),
    )
    .unwrap();
    put(
        d.path(),
        "40-big.toml",
        &format!("policy_version = 1\n#{}", "x".repeat(70_000)),
    );
    put(d.path(), "50-binary.toml", "\u{0}\u{1}");
    std::fs::write(d.path().join("60-bytes.toml"), [0xff, 0xfe, 0x00]).unwrap();
    put(
        d.path(),
        "target.txt",
        "policy_version = 1\nplugins = \"forbidden\"\n",
    );
    symlink(d.path().join("target.txt"), d.path().join("70-link.toml")).unwrap();
    let fifo = std::ffi::CString::new(d.path().join("80-fifo.toml").to_str().unwrap()).unwrap();
    // SAFETY: a valid C string.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
    let v = view(d.path());
    assert!(v.plugins_allowed(), "no ignored file may apply");
    assert!(!v.ai_allowed());
    let ignored: Vec<_> = v
        .policy()
        .files
        .iter()
        .filter(|f| f.ignored.is_some())
        .map(|f| f.name.as_str())
        .collect();
    assert_eq!(
        ignored,
        [
            "20-writable.toml",
            "30-world.toml",
            "40-big.toml",
            "50-binary.toml",
            "60-bytes.toml",
            "70-link.toml",
            "80-fifo.toml"
        ]
    );
    assert!(
        v.policy()
            .warnings
            .iter()
            .any(|w| w.contains("70-link.toml") && w.contains("link"))
    );
}

#[test]
fn a_foreign_owner_or_open_folder_is_ignored() {
    let d = folder();
    put(
        d.path(),
        "a.toml",
        "policy_version = 1\nai = \"forbidden\"\n",
    );
    // Not owned by a trusted id.
    let v = load_dirs(&[(
        d.path().to_path_buf(),
        Trust {
            owners: vec![u32::MAX - 1],
        },
    )]);
    assert!(v.policy().files.is_empty() && v.ai_allowed());
    assert!(!v.policy().warnings.is_empty());
    // Writable by others.
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let v = view(d.path());
    assert!(v.ai_allowed() && v.policy().files.is_empty());
    // A link to a folder is not followed.
    let d2 = folder();
    put(
        d2.path(),
        "a.toml",
        "policy_version = 1\nai = \"forbidden\"\n",
    );
    let l = d.path().join("policy.d");
    symlink(d2.path(), &l).unwrap();
    assert!(load_dirs(&[(l, me())]).policy().files.is_empty());
}

#[test]
fn a_broken_file_blocks_new_accounts_only_when_a_valid_file_says_so() {
    let d = folder();
    put(
        d.path(),
        "10-strict.toml",
        "policy_version = 1\nstrict_on_error = true\n",
    );
    put(d.path(), "20-bad.toml", "policy_version = 1\nplugins = 5\n");
    let v = view(d.path());
    assert_eq!(
        v.check_account("talk", Some("x.example.invalid"), true),
        Err(Denied::Strict)
    );
    // Existing accounts keep running.
    assert!(
        v.check_account("talk", Some("x.example.invalid"), false)
            .is_ok()
    );
    let d2 = folder();
    put(
        d2.path(),
        "20-bad.toml",
        "policy_version = 1\nplugins = 5\n",
    );
    put(
        d2.path(),
        "30-strict-but-bad.toml",
        "policy_version = 1\nstrict_on_error = \"yes\"\n",
    );
    let v2 = view(d2.path());
    assert!(
        v2.check_account("talk", Some("x.example.invalid"), true)
            .is_ok()
    );
    assert!(v2.policy().present() && !v2.active());
}

#[test]
fn quantum_only_refuses_telegram_up_front() {
    let d = folder();
    put(
        d.path(),
        "a.toml",
        "policy_version = 1\nrequire_quantum_safe = true\n",
    );
    let v = view(d.path());
    assert_eq!(
        v.check_account("telegram", None, true),
        Err(Denied::Quantum)
    );
    assert!(
        v.check_account("matrix", Some("m.example.invalid"), true)
            .is_ok()
    );
}

#[test]
fn history_cap_is_the_smaller_limit() {
    let d = folder();
    put(
        d.path(),
        "a.toml",
        "policy_version = 1\n[retention]\nmax_cache_days = 30\nmax_history_days = 7\n",
    );
    let v = view(d.path());
    assert_eq!(v.history_cap_days(), Some(7));
    assert_eq!(v.max_cache_days(), Some(30));
}

#[test]
fn the_text_keys_are_distinct() {
    let all = [
        Denied::Backend,
        Denied::Server,
        Denied::Locked(String::new()),
        Denied::Plugins,
        Denied::Strict,
        Denied::Quantum,
    ];
    let mut keys: Vec<_> = all.iter().map(Denied::text_key).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), all.len());
}

/// The fuzz seeds are also regression inputs: what they were written to show must hold.
#[test]
fn the_fuzz_seeds_read_as_intended() {
    let seed = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fuzz/seeds/policy_parse")
            .join(name);
        let text = std::fs::read_to_string(path).unwrap();
        // The seeds end with the address that the fuzz target checks, after a blank line.
        text.rsplit_once("\n\n")
            .map_or(text.clone(), |(policy, _)| policy.to_string())
    };
    let (full, _) = parse(&seed("full.toml")).unwrap();
    assert!(full.require_quantum_safe && full.plugins_forbidden && full.ai_forbidden);
    assert_eq!(full.max_cache_days, Some(30));
    let (strict, _) = parse(&seed("strict.toml")).unwrap();
    assert!(strict.strict_on_error);
    assert!(parse(&seed("future.toml")).is_err());
    assert!(parse(&seed("wrong_types.toml")).is_err());
}

#[test]
fn mls_can_be_forbidden_or_required_and_forbidden_wins() {
    let d = folder();
    assert!(view(d.path()).mls_allowed() && !view(d.path()).mls_required());
    put(
        d.path(),
        "10.toml",
        "policy_version = 1\nmls = \"required\"\n",
    );
    let v = view(d.path());
    assert!(v.mls_allowed() && v.mls_required());
    put(
        d.path(),
        "20.toml",
        "policy_version = 1\nmls = \"forbidden\"\n",
    );
    let v = view(d.path());
    assert!(!v.mls_allowed() && !v.mls_required());
    // A wrong value makes the file invalid as a whole.
    let e = folder();
    put(e.path(), "10.toml", "policy_version = 1\nmls = \"on\"\n");
    assert!(view(e.path()).mls_allowed() && !view(e.path()).mls_required());
    assert!(crate::parse::parse("policy_version = 1\nmls = true\n").is_err());
}
