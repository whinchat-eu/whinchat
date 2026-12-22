use std::time::Duration;

use whinchat_crashreport::upload::FakeUploader;
use whinchat_crashreport::{Environment, LogRing};

use super::*;

struct Fixture {
    service: Arc<CrashService>,
    uploader: Arc<FakeUploader>,
    dir: crate::core::settings::TempDir,
    _rt: tokio::runtime::Runtime,
}

fn fixture(name: &str, fail: Option<UploadError>) -> Fixture {
    let dir = crate::core::settings::temp_dir(&format!("crash-{name}"));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let recorder = Recorder::open(
        dir.join("reports"),
        Some(dir.join("crash-reports.json")),
        Environment {
            version: "0.1.0".into(),
            build_id: "abc".into(),
            build_profile: "debug".into(),
            qt_version: "6.9".into(),
        },
        LogRing::new(),
    );
    let uploader = Arc::new(FakeUploader {
        fail,
        ..FakeUploader::default()
    });
    let service = CrashService::new(recorder, uploader.clone(), rt.handle(), Arc::new(|| {}));
    Fixture {
        service,
        uploader,
        dir,
        _rt: rt,
    }
}

fn wait_phase(s: &CrashService, want: &str) -> Value {
    let end = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let v: Value = serde_json::from_str(&s.review_json()).unwrap();
        if v["phase"] == want {
            return v;
        }
        assert!(
            std::time::Instant::now() < end,
            "phase stays {}",
            v["phase"]
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn crash(f: &Fixture) -> String {
    f.service.recorder().ring().push_text(
        "2026-01-01T00:00:00Z  WARN whinchat::x: talking to chat.example.invalid failed\n",
    );
    f.service.set_context(Context {
        accounts: 1,
        accounts_connected: 1,
        processes: vec![("talk".into(), "restarting".into())],
        sandbox: "active".into(),
        hosts: vec!["chat.example.invalid".into()],
    });
    let mut e = Event::new("gui", EventKind::Panic);
    e.location = Some("crates/whinchat-gui/src/core/hub.rs:5".into());
    f.service.recorder().record(&e).expect("a report")
}

#[test]
fn by_default_nothing_is_kept_and_nothing_can_be_sent() {
    let f = fixture("default", None);
    let s: Value = serde_json::from_str(&f.service.settings_json()).unwrap();
    assert_eq!(
        (s["keepLocal"].as_bool(), s["uploadUrl"].as_str()),
        (Some(false), Some(""))
    );
    assert_eq!(s["allowed"], true);
    f.service
        .process_phase("acct-1", "host:talk", "running", &[]);
    f.service.process_phase(
        "acct-1",
        "host:talk",
        "restarting",
        &["the host ended: signal: 31 (SIGSYS)".into()],
    );
    note_failure("decoder", EventKind::Timeout);
    assert_eq!(f.service.reports_json(), "[]");
    assert!(!f.dir.join("reports").exists());
    assert!(!f.service.open_review("crash-1-gui"));
    f.service.send();
    assert!(lock(&f.uploader.posts).is_empty());
}

#[test]
fn a_crashed_process_becomes_a_report_once_and_only_when_on() {
    let f = fixture("process", None);
    f.service.set_keep_local(true);
    f.service
        .process_phase("acct-1", "host:talk", "starting", &[]);
    f.service
        .process_phase("acct-1", "host:talk", "running", &[]);
    f.service.process_phase(
        "acct-1",
        "host:talk",
        "restarting",
        &["noise".into(), "the host ended: signal: 31 (SIGSYS)".into()],
    );
    // The same crash seen again (restarting, then failed) is not a second report; the next run is.
    f.service
        .process_phase("acct-1", "host:talk", "failed", &[]);
    let list: Value = serde_json::from_str(&f.service.reports_json()).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["component"], "host:talk");
    let id = list[0]["id"].as_str().unwrap();
    assert!(f.service.open_review(id));
    let r: Value = serde_json::from_str(&f.service.review_json()).unwrap();
    let text = r["text"].as_str().unwrap();
    assert!(
        text.contains("SIGSYS (31)") && text.contains("\"signal\""),
        "{text}"
    );
    assert!(!text.contains("noise"));
}

#[test]
fn the_review_shows_exactly_what_is_sent_and_send_needs_a_click_and_an_address() {
    let f = fixture("review", None);
    f.service.set_keep_local(true);
    let id = crash(&f);
    assert!(f.service.open_review(&id));
    let r: Value = serde_json::from_str(&f.service.review_json()).unwrap();
    assert_eq!(r["canSend"], false, "no address, no sending");
    f.service.send();
    assert_eq!(lock(&f.uploader.posts).len(), 0);
    assert_eq!(
        f.service.set_upload_url("http://crash.example.invalid/in"),
        "https"
    );
    assert_eq!(
        f.service
            .set_upload_url("https://u:p@crash.example.invalid/in"),
        "credentials"
    );
    assert_eq!(
        f.service.set_upload_url("https://crash.example.invalid/in"),
        ""
    );
    // Host names are off by default and cannot be in the bytes.
    let r: Value = serde_json::from_str(&f.service.review_json()).unwrap();
    assert_eq!(r["canSend"], true);
    assert_eq!(r["uploadHost"], "crash.example.invalid");
    assert!(!r["text"].as_str().unwrap().contains("chat.example.invalid"));
    // The person ticks hosts and unticks the log: the bytes follow.
    f.service.set_field("hosts", true);
    f.service.set_field("log_tail", false);
    let shown = f.service.review_text();
    assert!(
        shown.contains("chat.example.invalid") && !shown.contains("talking to"),
        "{shown}"
    );
    // Nothing was sent until now; one click sends the shown bytes, once.
    assert!(lock(&f.uploader.posts).is_empty());
    f.service.send();
    wait_phase(&f.service, "sent");
    f.service.send(); // a second click on a finished review sends again only on purpose
    wait_phase(&f.service, "sent");
    let posts = lock(&f.uploader.posts).clone();
    assert!(!posts.is_empty());
    assert_eq!(posts[0].0, "https://crash.example.invalid/in");
    assert_eq!(
        String::from_utf8(posts[0].1.clone()).unwrap(),
        shown,
        "the shown bytes are the sent bytes"
    );
}

#[test]
fn an_upload_is_a_line_of_the_connection_log_and_failures_are_typed() {
    let f = fixture("log", Some(UploadError::Status(500)));
    f.service.set_keep_local(true);
    f.service.set_upload_url("https://crash.example.invalid/in");
    let log: Arc<Mutex<Vec<TrafficRecord>>> = Arc::default();
    let l = log.clone();
    f.service.on_traffic(Arc::new(move |r| lock(&l).push(r)));
    let id = crash(&f);
    f.service.open_review(&id);
    f.service.send();
    let v = wait_phase(&f.service, "failed");
    assert_eq!(v["error"], "status");
    let log = lock(&log).clone();
    assert_eq!(log.len(), 1);
    assert_eq!(
        (log[0].feature.as_str(), log[0].host.as_str()),
        (FEATURE, "crash.example.invalid")
    );
    assert!(!log[0].host.contains('/'));
}

#[test]
fn a_policy_closes_the_review_and_blocks_everything() {
    let f = fixture("policy", None);
    f.service.set_keep_local(true);
    f.service.set_upload_url("https://crash.example.invalid/in");
    let id = crash(&f);
    assert!(f.service.open_review(&id));
    f.service.set_policy_locked(true);
    assert!(!f.service.allowed());
    assert_eq!(f.service.review_json(), r#"{"open":false}"#);
    assert!(!f.service.open_review(&id));
    f.service.send();
    assert!(lock(&f.uploader.posts).is_empty());
    let mut e = Event::new("gui", EventKind::Panic);
    e.location = Some("x.rs:1".into());
    assert!(
        f.service.recorder().record(&e).is_none(),
        "nothing is recorded under a policy"
    );
    let s: Value = serde_json::from_str(&f.service.settings_json()).unwrap();
    assert_eq!(s["allowed"], false);
}

#[test]
fn save_copy_delete_and_wipe() {
    let f = fixture("files", None);
    f.service.set_keep_local(true);
    let id = crash(&f);
    f.service.open_review(&id);
    let out = f.dir.join("saved.json");
    assert!(f.service.save_review(&format!("file://{}", out.display())));
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        f.service.review_text()
    );
    assert!(!f.service.save_review("relative/path.json"));
    f.service.delete_report(&id);
    assert_eq!(f.service.reports_json(), "[]");
    assert_eq!(f.service.review_json(), r#"{"open":false}"#);
    let id = crash(&f);
    assert!(!id.is_empty());
    f.service.reset();
    assert_eq!(f.service.reports_json(), "[]");
    assert!(!f.dir.join("crash-reports.json").exists());
    let s: Value = serde_json::from_str(&f.service.settings_json()).unwrap();
    assert_eq!(s["keepLocal"], false);
}

#[test]
fn delete_all_local_data_covers_the_reports_and_their_settings() {
    let var = |name: &str| match name {
        "HOME" => Some("/home/example".to_string()),
        "XDG_DATA_HOME" => Some("/data".to_string()),
        "XDG_CONFIG_HOME" => Some("/conf".to_string()),
        _ => None,
    };
    let paths = crate::core::LocalPaths::beside("/conf/whinchat/gui.json".into(), Vec::new())
        .with_app_dirs(&var);
    let names: Vec<String> = paths
        .extra
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    assert!(
        names.contains(&"/conf/whinchat/crash-reports.json".to_string()),
        "{names:?}"
    );
    assert!(
        names.contains(&"/data/whinchat/crash-reports".to_string()),
        "{names:?}"
    );
}
