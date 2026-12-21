//! The panic hook is global to the process, so its test has a process of its own.

use whinchat_crashreport::recorder::install_panic_hook;
use whinchat_crashreport::{Environment, LogRing, Recorder};

#[test]
fn a_panic_is_recorded_without_its_message_and_only_when_reports_are_on() {
    let d = std::env::temp_dir().join(format!("wc-crash-hook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let r = Recorder::open(
        d.join("reports"),
        Some(d.join("crash-reports.json")),
        Environment {
            version: "0.1.0".into(),
            build_id: "abc".into(),
            build_profile: "debug".into(),
            qt_version: String::new(),
        },
        LogRing::new(),
    );
    install_panic_hook(r.clone(), "gui");
    // Off: a panic leaves nothing.
    assert!(std::thread::spawn(|| panic!("secret one")).join().is_err());
    assert!(r.store().list().is_empty());
    assert!(!d.join("reports").exists());
    // On: one report, with the place and without the message.
    r.update_settings(|s| s.keep_local = true);
    let t = std::thread::spawn(|| {
        let secret = "the message hunter2 alice@example.invalid";
        panic!("{secret}");
    });
    assert!(t.join().is_err());
    let metas = r.store().list();
    assert_eq!(metas.len(), 1);
    let text =
        std::fs::read_to_string(d.join("reports").join(format!("{}.json", metas[0].id))).unwrap();
    assert!(
        !text.contains("hunter2") && !text.contains("alice"),
        "{text}"
    );
    assert!(text.contains("panic_hook.rs"), "{text}");
    assert!(text.contains("\"panic\""), "{text}");
    let _ = std::fs::remove_dir_all(d);
}
