//! Markers through a run of the interface's core: a password, a token, a message text, a file
//! name, a contact name and the path of a server address go in the way a real run takes them
//! (sign-in, history, events, drafts, a library that logs a failed request). Then the scrubbed
//! log, every file the run wrote (settings, account list, connection log, message cache,
//! drafts, a crash report, the support bundle) and the temporary folder are searched for them.
//!
//! What may appear where:
//! - password, token: nowhere (a token belongs in the keyring only, which is not a file here);
//! - message text, file name, contact name: in no log, report, bundle or connection log, and
//!   on disk only sealed (the cache and the drafts are encrypted, so not as plain bytes either);
//! - server path: in the account list (the address the person typed), the live log (standard
//!   error only) and, as the first segment of an address, the log tail of a crash report;
//! - server host: in the account list, the connection log and the live log; not in a report
//!   or a bundle made without the host box.

use std::io::Read as _;

use whinchat_crashreport::upload::FakeUploader;
use whinchat_crashreport::{Environment, Event as CrashEvent, EventKind, LogRing, Recorder};
use whinchat_protocol::{Attachment, AttachmentId, AttachmentKind};

use super::*;
use crate::core::MessageCommand;
use crate::core::cache::MemoryKeyStore;
use crate::core::crashreport::CrashService;

const PASSWORD: &str = "wcmk-pass-Q7v2Kd";
const TOKEN: &str = "syt_d2NtaztoaW_wcmkTokenR4z8Lq0Vb3Nw6";
const TEXT: &str = "wcmk-text-Hv5Jw2";
const FILE: &str = "wcmk-file-Pq8Zs4.pdf";
const CONTACT: &str = "Wcmk Contact Rd3Fq";
const PATH: &str = "wcmk-path-Tb6Yn1";
const HOST: &str = "wcmk-host.example.invalid";

/// The log as the program writes it: scrubbed, then into the ring of the crash reports and
/// out (here into memory instead of the standard error).
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Self;
    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

/// Every file below `dir` with its bytes (a support bundle unpacked).
fn files_below(dir: &std::path::Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            files_below(&p, out);
        } else if let Ok(mut bytes) = std::fs::read(&p) {
            if p.extension().is_some_and(|x| x == "gz") {
                let mut plain = Vec::new();
                flate2::read::GzDecoder::new(&bytes[..])
                    .read_to_end(&mut plain)
                    .unwrap();
                bytes = plain;
            }
            out.push((p, bytes));
        }
    }
}

fn find(bytes: &[u8], marker: &str) -> Option<usize> {
    bytes
        .windows(marker.len())
        .position(|w| w == marker.as_bytes())
}

#[tokio::test]
async fn planted_markers_reach_no_log_report_bundle_or_plain_file() {
    let captured = Captured::default();
    let ring = LogRing::new();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(whinchat_redact::Scrubbed(ring.tee(captured.clone())))
        .finish();
    // The test runs on one thread, and so does every task of the core it starts.
    let _log = tracing::subscriber::set_default(subscriber);

    let corp = FakeFactory::new(&["p1"]);
    *corp.setup.lock().unwrap() = Some(Box::new(|f: &Fake| {
        let now = crate::core::state::now_ms();
        *f.convs.lock().unwrap() = vec![conv("c1", CONTACT, Some(now - 20_000))];
        let mut m = msg("c1", "m1", TEXT, false, now - 30_000);
        m.sender.name = CONTACT.into();
        m.attachments = vec![FILE.into()];
        m.attachment_info = vec![Attachment {
            id: AttachmentId("a1".into()),
            name: FILE.into(),
            mime: "application/pdf".into(),
            size: Some(10),
            kind: AttachmentKind::Other,
            thumbnail_available: false,
        }];
        *f.history.lock().unwrap() = HashMap::from([("c1".to_string(), vec![m])]);
    }));
    let matrix = FakeFactory::with_id(&[], "matrix");
    let keys = Arc::new(MemoryKeyStore::default());
    let reports = temp_dir("markers-reports");
    let recorder = Recorder::open(
        reports.join("reports"),
        None,
        Environment {
            version: "0.1.0".into(),
            build_id: "abc1234".into(),
            build_profile: "debug".into(),
            qt_version: "6.9".into(),
        },
        ring.clone(),
    );
    recorder.update_settings(|s| s.keep_local = true);
    let crash = CrashService::new(
        recorder.clone(),
        Arc::new(FakeUploader::default()),
        &tokio::runtime::Handle::current(),
        Arc::new(|| {}),
    );
    let h = start_with("markers", &corp, {
        let (matrix, keys, crash) = (matrix.clone(), keys.clone(), crash.clone());
        move |cfg, dir| {
            cfg.factories.push(matrix);
            cfg.paths.cache_dir = Some(dir.join("data").join("cache"));
            cfg.paths.drafts = Some(dir.join("drafts.bin"));
            cfg.key_store = Some(keys);
            cfg.crash_reports = Some(crash);
        }
    });
    h.ready(&["p1"]).await;

    // Sign-in with a password at an address with a path.
    h.send(Command::BeginPasswordSignIn {
        backend: "matrix".into(),
        server: format!("https://{HOST}/{PATH}/"),
        user: "demo".into(),
        password: Password(PASSWORD.into()),
    });
    until_ok("the sign-in", || !matrix.made().is_empty()).await;
    let m = matrix.newest();
    until_ok("the password", || !m.passwords.lock().unwrap().is_empty()).await;
    matrix.finish_sign_in(Ok(account("a1", "Demo Delta")));
    h.until("signed in", |s| s.sign_in_state == "done").await;

    // The history with the contact, the text and the file; a draft; a message as an event.
    h.select("corp:p1", "c1");
    until_ok("history", || h.core.message_rows().len() == 1).await;
    let f = h.factory.fake("p1");
    let mut live = msg("c1", "m2", &format!("{TEXT} again"), false, 40_000);
    live.sender.name = CONTACT.into();
    f.emit(Event::Message(live));
    f.emit(Event::Traffic(record(crate::core::state::now_ms(), HOST)));
    until_ok("event", || h.core.message_rows().len() == 2).await;
    h.send(Command::Message(MessageCommand::SaveDraft {
        account: "corp:p1".into(),
        conversation: "c1".into(),
        text: format!("{TEXT} draft {FILE}"),
        picked_json: String::new(),
        reply_to: String::new(),
    }));
    h.send(Command::Message(MessageCommand::FlushDrafts));

    // A library that logs a failed request the way HTTP clients do, and an error that
    // carries what the person typed: what reaches the log is scrubbed.
    tracing::warn!(
        "request to https://{HOST}/{PATH}/_matrix/client/v3/sync?access_token={TOKEN} failed: \
         Authorization: Bearer {TOKEN}"
    );
    tracing::error!("sign-in failed: password=\"{PASSWORD}\" token={TOKEN}");

    // A crash report with the log tail, and the support bundle without host names.
    let mut panic = CrashEvent::new("gui", EventKind::Panic);
    panic.location = Some(format!(
        "/home/{PATH}/crates/whinchat-gui/src/core/hub.rs:1:1"
    ));
    panic.backtrace = Some(format!(
        "0: whinchat::core::hub::send\n  at /home/{PATH}/src/hub.rs:1\n  at {HOST}/{PATH}"
    ));
    assert!(recorder.record(&panic).is_some(), "a report is written");
    let bundle = h.dir.join("support");
    std::fs::create_dir_all(&bundle).unwrap();
    h.send(Command::WriteSupportBundle {
        folder: bundle.display().to_string(),
        include_hosts: false,
    });
    until_ok("bundle", || {
        std::fs::read_dir(&bundle).is_ok_and(|mut d| d.next().is_some())
    })
    .await;
    until_ok("drafts", || h.dir.join("drafts.bin").exists()).await;
    h.idle().await;
    h.core.shutdown();

    let mut files = Vec::new();
    files_below(&h.dir, &mut files);
    files_below(recorder.store().dir(), &mut files);
    let log = captured.0.lock().unwrap().clone();
    assert!(!log.is_empty(), "the log was captured");
    let mut found = Vec::new();
    let mut check = |what: &str, bytes: &[u8], allowed: &[&str]| {
        for (name, marker) in [
            ("password", PASSWORD),
            ("token", TOKEN),
            ("message text", TEXT),
            ("file name", FILE),
            ("contact name", CONTACT),
            ("server path", PATH),
            ("server host", HOST),
        ] {
            if let Some(at) = find(bytes, marker)
                && !allowed.contains(&name)
            {
                // The line around it, to see which part of the program let it through.
                let start = bytes[..at]
                    .iter()
                    .rposition(|b| *b == b'\n')
                    .map_or(0, |i| i + 1);
                let end = bytes[at..]
                    .iter()
                    .position(|b| *b == b'\n')
                    .map_or(bytes.len(), |i| at + i);
                let line =
                    String::from_utf8_lossy(&bytes[start..end.min(start + 300)]).into_owned();
                found.push(format!("{name} in {what}: {line}"));
            }
        }
    };
    // The live log goes to the standard error only; the address of a request may be in it.
    check("the log", &log, &["server path", "server host"]);
    for (path, bytes) in &files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let allowed: &[&str] = match name.as_str() {
            // The address the person typed, and the host of each connection.
            "gui-accounts.json" => &["server path", "server host"],
            "traffic.jsonl" => &["server host"],
            // The log tail of a report keeps the first segment of an address's path
            // (docs/crash-reports.md: host, query and deeper path go).
            _ if path.starts_with(recorder.store().dir()) => &["server path"],
            _ => &[],
        };
        check(&path.display().to_string(), bytes, allowed);
    }
    // Something was written of each kind that is searched.
    for part in ["drafts.bin", "gui-accounts.json", "whinchat-support-"] {
        assert!(
            files
                .iter()
                .any(|(p, _)| p.to_string_lossy().contains(part)),
            "no {part} in {files:?}",
            files = files.iter().map(|(p, _)| p).collect::<Vec<_>>()
        );
    }
    assert!(
        files
            .iter()
            .any(|(p, _)| p.starts_with(recorder.store().dir())),
        "no crash report"
    );
    // The temporary folder: nothing of this run but the test's own folders.
    let mut temp = Vec::new();
    for e in std::fs::read_dir(std::env::temp_dir()).unwrap().flatten() {
        let p = e.path();
        if !p
            .to_string_lossy()
            .contains(&format!("{}-markers", std::process::id()))
            && p.is_file()
            && e.metadata().is_ok_and(|m| m.len() < 1 << 20)
        {
            temp.push((p.clone(), std::fs::read(&p).unwrap_or_default()));
        }
    }
    for (path, bytes) in &temp {
        check(&path.display().to_string(), bytes, &[]);
    }
    assert!(found.is_empty(), "markers found: {found:#?}");
}
