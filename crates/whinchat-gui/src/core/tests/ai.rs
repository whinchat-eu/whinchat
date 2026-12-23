//! The local AI features through the hub (EXPERIMENTAL): off by default, the policy switch, the
//! checked model download, translation of a message of the open conversation, the summary
//! against a mock on this machine, and what is kept on disk. Fakes and a loopback mock only; no
//! real engine, model or service is involved.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex as StdMutex;

use serde_json::Value;
use sha2::{Digest, Sha256};
use whinchat_ai::fetch::{BoxFuture as FetchFuture, Sink};
use whinchat_ai::registry::{Model, ModelFile, Registry, Role};
use whinchat_ai::{Fetch, FetchError};
use whinchat_translate::client::BoxFuture;
use whinchat_translate::{Translate, TranslateError};

use super::*;
use crate::core::{AiCommand, AiConfig};

const ACCT: &str = "corp:p1";
const MODEL: &str = "test-en-de";
const FIRST: &str = "Please send the quarterly figures";
const SECOND: &str = "Thanks, lunch tomorrow?";

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// A tiny model whose files the fake fetcher serves.
fn files() -> Vec<(&'static str, Role, &'static [u8])> {
    vec![
        ("model.bin", Role::Model, b"synthetic model bytes"),
        ("vocab.spm", Role::Vocab, b"synthetic vocabulary"),
    ]
}

fn registry() -> Registry {
    Registry {
        models: vec![Model {
            id: MODEL.into(),
            from: "en".into(),
            to: "de".into(),
            version: "1".into(),
            licence: "CC0-1.0".into(),
            base_url: "https://models.example.invalid/test/".into(),
            files: files()
                .into_iter()
                .map(|(name, role, bytes)| ModelFile {
                    name: name.into(),
                    role,
                    sha256: hex(&Sha256::digest(bytes)),
                    size: bytes.len() as u64,
                })
                .collect(),
        }],
    }
}

/// Serves the model files from memory; `broken` serves other bytes of the same length.
struct Files {
    broken: bool,
    asked: StdMutex<Vec<String>>,
}

impl Fetch for Files {
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        _max: u64,
        sink: Sink<'a>,
    ) -> FetchFuture<'a, std::result::Result<u64, FetchError>> {
        Box::pin(async move {
            self.asked.lock().unwrap().push(url.to_string());
            let name = url.rsplit('/').next().unwrap_or("");
            let Some((_, _, bytes)) = files().into_iter().find(|f| f.0 == name) else {
                return Err(FetchError::Status(404));
            };
            let mut body = bytes.to_vec();
            if self.broken {
                body[0] ^= 0xff;
            }
            sink(&body).map_err(|_| FetchError::Io)?;
            Ok(body.len() as u64)
        })
    }
}

/// Answers `T:` and the text; records what it was asked.
#[derive(Default)]
struct Echo {
    calls: StdMutex<Vec<(String, String)>>,
}

impl Translate for Echo {
    fn translate<'a>(
        &'a self,
        model: &'a str,
        text: &'a str,
    ) -> BoxFuture<'a, std::result::Result<String, TranslateError>> {
        Box::pin(async move {
            self.calls
                .lock()
                .unwrap()
                .push((model.to_string(), text.to_string()));
            Ok(format!("T:{text}"))
        })
    }
}

fn factory() -> Arc<FakeFactory> {
    let f = FakeFactory::new(&["p1"]);
    *f.setup.lock().unwrap() = Some(Box::new(|fake: &Fake| {
        fake.history.lock().unwrap().insert(
            "c1".into(),
            vec![
                msg("c1", "m1", FIRST, false, 10),
                msg("c1", "m2", SECOND, true, 20),
            ],
        );
    }));
    f
}

struct Rig {
    h: Harness,
    echo: Arc<Echo>,
    files: Arc<Files>,
}

async fn rig(name: &str, broken: bool) -> Rig {
    let echo = Arc::new(Echo::default());
    let files = Arc::new(Files {
        broken,
        asked: StdMutex::default(),
    });
    let ai = AiConfig {
        translator: Some(echo.clone()),
        fetcher: Some(files.clone()),
        engine_present: Some(true),
        registry: Some(registry()),
        ..AiConfig::default()
    };
    let f = factory();
    let h = start_with(name, &f, move |c, dir| {
        c.ai = Some(ai);
        c.paths.ai_models = Some(dir.join("models"));
    });
    h.ready(&["p1"]).await;
    h.select(ACCT, "c1");
    until_ok("history", || h.core.message_rows().len() == 2).await;
    Rig { h, echo, files }
}

fn cmd(h: &Harness, c: AiCommand) {
    h.send(Command::Ai(c));
}

fn state(h: &Harness) -> Value {
    serde_json::from_str(&h.core.ai_view().state_json).unwrap()
}

fn translations(h: &Harness) -> Value {
    serde_json::from_str(&h.core.ai_view().translations_json).unwrap()
}

fn summary(h: &Harness) -> Value {
    serde_json::from_str(&h.core.ai_view().summary_json).unwrap()
}

fn key(message: &str) -> String {
    format!("{ACCT}\u{1f}c1\u{1f}{message}")
}

fn translate(h: &Harness, message: &str, auto: bool) {
    cmd(
        h,
        AiCommand::Translate {
            account: ACCT.into(),
            conversation: "c1".into(),
            message: message.into(),
            source: "en".into(),
            auto,
        },
    );
}

/// Switches translation on, targets German and installs the test model.
async fn with_model(r: &Rig) {
    cmd(&r.h, AiCommand::SetTranslationEnabled(true));
    cmd(&r.h, AiCommand::SetTarget("de".into()));
    cmd(&r.h, AiCommand::DownloadModel(MODEL.into()));
    until_ok("installed", || {
        state(&r.h)["translation"]["models"][0]["installed"] == true
    })
    .await;
}

/// The rows of the application's data sheet without the update check's own row.
async fn app_sheet(h: &Harness) -> Vec<crate::core::rows::SheetRow> {
    h.send(Command::LoadDataSheet("app".into()));
    h.until("sheet", |s| s.data_sheet_account == "app").await;
    let mut rows = h.core.sheet_rows();
    // Only the rows of the AI flows (the other features add their own).
    rows.retain(|r| {
        matches!(
            r.feature.as_str(),
            "translation-models-download" | "summary-local-server"
        )
    });
    rows
}

/// Polls the data sheet until `done` holds (the settings change reaches it a moment later).
async fn sheet_until(
    h: &Harness,
    done: impl Fn(&[crate::core::rows::SheetRow]) -> bool,
) -> Vec<crate::core::rows::SheetRow> {
    let end = std::time::Instant::now() + WAIT;
    loop {
        let rows = app_sheet(h).await;
        if done(&rows) {
            return rows;
        }
        assert!(
            std::time::Instant::now() < end,
            "timeout waiting for the data sheet"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn everything_is_off_by_default_and_nothing_runs() {
    let r = rig("ai-off", false).await;
    let st = state(&r.h);
    assert_eq!(st["translation"]["enabled"], false);
    assert_eq!(st["summary"]["enabled"], false);
    assert_eq!(st["summary"]["url"], "");
    assert_eq!(st["allowed"], true);
    translate(&r.h, "m1", false);
    cmd(&r.h, AiCommand::DownloadModel(MODEL.into()));
    cmd(
        &r.h,
        AiCommand::PrepareSummary {
            account: ACCT.into(),
            conversation: "c1".into(),
            mode: "last".into(),
            count: 5,
            since_ms: 0,
        },
    );
    cmd(&r.h, AiCommand::Refresh);
    r.h.idle().await;
    assert_eq!(translations(&r.h), serde_json::json!({}));
    assert_eq!(summary(&r.h)["stage"], "idle");
    assert!(r.echo.calls.lock().unwrap().is_empty());
    assert!(r.files.asked.lock().unwrap().is_empty(), "no download");
    assert!(!r.h.dir.join("models").exists());
    // Nothing is listed in the data sheet while both switches are off; a flow appears with its switch.
    assert!(app_sheet(&r.h).await.is_empty());
    cmd(&r.h, AiCommand::SetSummaryEnabled(true));
    let rows = sheet_until(&r.h, |rows| {
        rows.iter().any(|x| x.feature == "summary-local-server")
    })
    .await;
    let summary_row = rows
        .iter()
        .find(|x| x.feature == "summary-local-server")
        .unwrap();
    assert_eq!(summary_row.hosts, "localhost");
    assert!(summary_row.enabled && summary_row.optional && !summary_row.third_party);
    assert!(
        !rows
            .iter()
            .any(|x| x.feature == "translation-models-download")
    );
}

#[tokio::test]
async fn a_model_is_downloaded_only_on_command_and_checked_before_it_counts() {
    let r = rig("ai-download", false).await;
    cmd(&r.h, AiCommand::SetTranslationEnabled(true));
    r.h.idle().await;
    assert!(
        r.files.asked.lock().unwrap().is_empty(),
        "switching on downloads nothing"
    );
    cmd(&r.h, AiCommand::DownloadModel(MODEL.into()));
    until_ok("installed", || {
        state(&r.h)["translation"]["models"][0]["installed"] == true
    })
    .await;
    assert_eq!(r.files.asked.lock().unwrap().len(), 2);
    let m = &state(&r.h)["translation"]["models"][0];
    assert!(m["bytes"].as_u64().unwrap() > 0);
    assert_eq!(m["host"], "models.example.invalid");
    assert_eq!(m["files"].as_array().unwrap().len(), 2);
    // An id the registry does not know is ignored.
    cmd(&r.h, AiCommand::DownloadModel("../escape".into()));
    cmd(&r.h, AiCommand::DeleteModel("../escape".into()));
    cmd(&r.h, AiCommand::DeleteModel(MODEL.into()));
    until_ok("deleted", || {
        state(&r.h)["translation"]["models"][0]["installed"] == false
    })
    .await;
    assert!(!r.h.dir.join("models").join(MODEL).exists());
    // The download is a row of the data sheet while translation is on.
    let rows = sheet_until(&r.h, |rows| {
        rows.iter()
            .any(|x| x.feature == "translation-models-download")
    })
    .await;
    let row = rows
        .iter()
        .find(|x| x.feature == "translation-models-download")
        .unwrap();
    assert!(row.enabled);
    assert_eq!(row.hosts, "models.example.invalid");
}

#[tokio::test]
async fn a_wrong_checksum_installs_nothing() {
    let r = rig("ai-checksum", true).await;
    cmd(&r.h, AiCommand::SetTranslationEnabled(true));
    cmd(&r.h, AiCommand::DownloadModel(MODEL.into()));
    until_ok("error shown", || {
        state(&r.h)["translation"]["models"][0]["error"] == "checksum"
    })
    .await;
    assert_eq!(state(&r.h)["translation"]["models"][0]["installed"], false);
    assert!(!r.h.dir.join("models").join(MODEL).exists());
    let left: Vec<_> = std::fs::read_dir(r.h.dir.join("models"))
        .map_or_default(|d| d.flatten().map(|e| e.file_name()).collect());
    assert!(left.is_empty(), "no staging folder is left: {left:?}");
}

#[tokio::test]
async fn translation_reads_the_text_itself_and_needs_an_open_conversation() {
    let r = rig("ai-translate", false).await;
    cmd(&r.h, AiCommand::SetTranslationEnabled(true));
    cmd(&r.h, AiCommand::SetTarget("de".into()));
    // No model yet.
    translate(&r.h, "m1", false);
    until_ok("not installed", || {
        translations(&r.h)[key("m1")]["error"] == "not-installed"
    })
    .await;
    cmd(&r.h, AiCommand::DownloadModel(MODEL.into()));
    until_ok("installed", || {
        state(&r.h)["translation"]["models"][0]["installed"] == true
    })
    .await;
    translate(&r.h, "m1", false);
    until_ok("done", || translations(&r.h)[key("m1")]["state"] == "done").await;
    let t = &translations(&r.h)[key("m1")];
    assert_eq!(t["text"], format!("T:{FIRST}"));
    assert_eq!(
        (t["from"].as_str(), t["to"].as_str()),
        (Some("en"), Some("de"))
    );
    // A message that is not in the open conversation, or another conversation: no call.
    translate(&r.h, "no-such-message", false);
    cmd(
        &r.h,
        AiCommand::Translate {
            account: ACCT.into(),
            conversation: "c2".into(),
            message: "m1".into(),
            source: "en".into(),
            auto: false,
        },
    );
    r.h.idle().await;
    assert_eq!(
        r.echo.calls.lock().unwrap().as_slice(),
        [(MODEL.to_string(), FIRST.to_string())]
    );
    assert_eq!(translations(&r.h).as_object().unwrap().len(), 1);
    // The same language is refused before the engine is asked.
    cmd(&r.h, AiCommand::SetTarget("en".into()));
    translate(&r.h, "m2", false);
    until_ok("same language", || {
        translations(&r.h)[key("m2")]["error"] == "same-language"
    })
    .await;
    assert_eq!(r.echo.calls.lock().unwrap().len(), 1);
    // Clearing one forgets it.
    cmd(&r.h, AiCommand::ClearTranslation(key("m2")));
    until_ok("cleared", || translations(&r.h).get(key("m2")).is_none()).await;
}

#[tokio::test]
async fn automatic_translation_needs_the_toggle_of_that_conversation() {
    let r = rig("ai-auto", false).await;
    with_model(&r).await;
    translate(&r.h, "m1", true);
    r.h.idle().await;
    assert_eq!(translations(&r.h), serde_json::json!({}), "toggle is off");
    cmd(
        &r.h,
        AiCommand::SetAuto {
            account: ACCT.into(),
            conversation: "c1".into(),
            on: true,
        },
    );
    translate(&r.h, "m1", true);
    until_ok("done", || translations(&r.h)[key("m1")]["state"] == "done").await;
    assert_eq!(
        state(&r.h)["translation"]["auto"].as_array().unwrap().len(),
        1
    );
}

#[tokio::test]
async fn forget_and_the_policy_clear_the_memory_and_refuse_new_work() {
    let r = rig("ai-policy", false).await;
    with_model(&r).await;
    translate(&r.h, "m1", false);
    until_ok("done", || translations(&r.h)[key("m1")]["state"] == "done").await;
    cmd(&r.h, AiCommand::Forget);
    until_ok("forgotten", || translations(&r.h) == serde_json::json!({})).await;
    translate(&r.h, "m1", false);
    until_ok("done again", || {
        translations(&r.h)[key("m1")]["state"] == "done"
    })
    .await;
    r.h.core.set_ai_policy_forbidden(true);
    assert!(!r.h.core.ai_allowed());
    until_ok("cleared by policy", || {
        translations(&r.h) == serde_json::json!({})
    })
    .await;
    assert_eq!(state(&r.h)["allowed"], false);
    let calls = r.echo.calls.lock().unwrap().len();
    translate(&r.h, "m2", false);
    cmd(&r.h, AiCommand::DownloadModel(MODEL.into()));
    cmd(&r.h, AiCommand::SetSummaryEnabled(true));
    r.h.idle().await;
    assert_eq!(translations(&r.h), serde_json::json!({}));
    assert_eq!(r.echo.calls.lock().unwrap().len(), calls);
    assert_eq!(state(&r.h)["summary"]["enabled"], false);
    // The data sheet lists none of the flows while the policy forbids them.
    sheet_until(&r.h, <[_]>::is_empty).await;
    r.h.core.set_ai_policy_forbidden(false);
    assert!(r.h.core.ai_allowed());
}

/// A mock of a model server on this machine; keeps every request.
struct Server {
    port: u16,
    got: Arc<StdMutex<Vec<(String, String)>>>,
}

fn mock(answer: &'static str) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let got = Arc::new(StdMutex::new(Vec::new()));
    let seen = got.clone();
    std::thread::spawn(move || {
        while let Ok((mut tcp, _)) = listener.accept() {
            let mut head = Vec::new();
            let mut b = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                if !tcp.read(&mut b).is_ok_and(|n| n == 1) {
                    break;
                }
                head.push(b[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let len: usize = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse().unwrap_or(0))
                })
                .unwrap_or(0);
            let mut body = vec![0u8; len];
            let _ = tcp.read_exact(&mut body);
            seen.lock()
                .unwrap()
                .push((head, String::from_utf8_lossy(&body).into_owned()));
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
            let _ = tcp.write_all(resp.as_bytes());
        }
    });
    Server { port, got }
}

fn prepare(h: &Harness, count: u32) {
    cmd(
        h,
        AiCommand::PrepareSummary {
            account: ACCT.into(),
            conversation: "c1".into(),
            mode: "last".into(),
            count,
            since_ms: 0,
        },
    );
}

#[tokio::test]
async fn the_summary_sends_only_the_chosen_messages_after_the_person_saw_them() {
    let r = rig("ai-summary", false).await;
    let server = mock(r#"{"choices":[{"message":{"content":"Short summary\u0007 text"}}]}"#);
    cmd(&r.h, AiCommand::SetSummaryEnabled(true));
    cmd(
        &r.h,
        AiCommand::SetSummaryServer {
            url: format!("http://127.0.0.1:{}", server.port),
            allow_lan: false,
            model: "local-model".into(),
        },
    );
    cmd(
        &r.h,
        AiCommand::SetSummaryToken(Password("synthetic-token".into())),
    );
    until_ok("token flag", || state(&r.h)["summary"]["tokenSet"] == true).await;
    prepare(&r.h, 1);
    until_ok("ready", || summary(&r.h)["stage"] == "ready").await;
    let p = &summary(&r.h)["prepared"];
    assert_eq!(p["messages"], 1);
    assert!(p["chars"].as_u64().unwrap() >= SECOND.len() as u64);
    assert_eq!(p["host"], "127.0.0.1");
    assert!(
        server.got.lock().unwrap().is_empty(),
        "nothing is sent before the click"
    );
    cmd(&r.h, AiCommand::RunSummary);
    until_ok("done", || summary(&r.h)["stage"] == "done").await;
    // Plain text, control characters gone.
    assert_eq!(summary(&r.h)["text"], "Short summary  text");
    let got = server.got.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    let (head, body) = &got[0];
    assert!(head.starts_with("POST /v1/chat/completions"), "{head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("authorization: bearer synthetic-token")
    );
    assert!(body.contains("lunch tomorrow"));
    assert!(
        !body.contains("quarterly figures"),
        "only the chosen message"
    );
    assert!(body.contains("local-model"));
    // The traffic log names the flow and the host, not the content.
    let rows = r.h.core.traffic_rows();
    assert!(
        rows.iter()
            .any(|t| t.feature == "summary-local-server" && t.host == "127.0.0.1")
    );
    // Nothing of it, and not the token, is on disk.
    let on_disk = std::fs::read_to_string(r.h.dir.join("ai.json")).unwrap();
    assert!(!on_disk.contains("synthetic-token") && !on_disk.contains("lunch"));
    // Closing forgets the result.
    cmd(&r.h, AiCommand::CloseSummary);
    until_ok("closed", || summary(&r.h)["stage"] == "idle").await;
    assert_eq!(summary(&r.h)["text"], "");
    // The flag goes with the token.
    cmd(&r.h, AiCommand::ClearSummaryToken);
    until_ok("token gone", || state(&r.h)["summary"]["tokenSet"] == false).await;
}

#[tokio::test]
async fn the_summary_refuses_addresses_that_are_not_this_machine() {
    let r = rig("ai-endpoint", false).await;
    cmd(&r.h, AiCommand::SetSummaryEnabled(true));
    for url in [
        "https://example.com",
        "http://203.0.113.9:8080",
        "http://0.0.0.0:80",
        "ftp://127.0.0.1",
    ] {
        cmd(
            &r.h,
            AiCommand::SetSummaryServer {
                url: url.into(),
                allow_lan: false,
                model: String::new(),
            },
        );
        prepare(&r.h, 2);
        until_ok("refused", || summary(&r.h)["stage"] == "error").await;
        assert!(
            summary(&r.h)["error"]
                .as_str()
                .unwrap()
                .starts_with("endpoint"),
            "{url}"
        );
        cmd(&r.h, AiCommand::CloseSummary);
        until_ok("closed", || summary(&r.h)["stage"] == "idle").await;
    }
    // A machine of the local network needs the confirmation; a public address never works.
    cmd(
        &r.h,
        AiCommand::SetSummaryServer {
            url: "http://192.168.1.20:8080".into(),
            allow_lan: false,
            model: String::new(),
        },
    );
    assert_eq!(state(&r.h)["summary"]["endpointError"], "not-local");
    cmd(
        &r.h,
        AiCommand::SetSummaryServer {
            url: "http://192.168.1.20:8080".into(),
            allow_lan: true,
            model: String::new(),
        },
    );
    assert_eq!(state(&r.h)["summary"]["endpointError"], "");
    cmd(
        &r.h,
        AiCommand::SetSummaryServer {
            url: "http://203.0.113.9:8080".into(),
            allow_lan: true,
            model: String::new(),
        },
    );
    assert_eq!(state(&r.h)["summary"]["endpointError"], "not-local");
}

/// What `ai.json` gives at the next start.
fn on_disk(h: &Harness) -> whinchat_ai::settings::Settings {
    whinchat_ai::settings::parse(&std::fs::read(h.dir.join("ai.json")).unwrap())
}

#[tokio::test]
async fn a_pasted_server_address_with_a_tab_survives_a_restart() {
    let r = rig("ai-url-tab", false).await;
    cmd(
        &r.h,
        AiCommand::SetSummaryServer {
            url: " http://127.0.0.1:\t8080\n".into(),
            allow_lan: false,
            model: String::new(),
        },
    );
    assert_eq!(state(&r.h)["summary"]["url"], "http://127.0.0.1:8080");
    assert_eq!(on_disk(&r.h).summary_url, "http://127.0.0.1:8080");
}

#[tokio::test]
async fn an_auto_toggle_the_file_cannot_keep_is_refused() {
    let r = rig("ai-auto-long", false).await;
    cmd(&r.h, AiCommand::SetTranslationEnabled(true));
    for conversation in ["c1".to_string(), "c".repeat(600)] {
        cmd(
            &r.h,
            AiCommand::SetAuto {
                account: ACCT.into(),
                conversation,
                on: true,
            },
        );
    }
    let ok = format!("{ACCT}|c1");
    assert_eq!(state(&r.h)["translation"]["auto"], serde_json::json!([ok]));
    assert_eq!(on_disk(&r.h).auto, [ok].into());
}

#[cfg(unix)]
#[tokio::test]
async fn settings_are_private_survive_a_restart_and_go_with_delete_all() {
    use std::os::unix::fs::PermissionsExt;
    let r = rig("ai-files", false).await;
    with_model(&r).await;
    let file = r.h.dir.join("ai.json");
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(r.h.dir.join("models").join(MODEL))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    r.h.core.shutdown();
    let dir = r.h.dir.clone();
    // A new run on the same files keeps the choice (and still downloads nothing by itself).
    let f = factory();
    let ai = AiConfig {
        translator: Some(Arc::new(Echo::default())),
        engine_present: Some(true),
        registry: Some(registry()),
        ..AiConfig::default()
    };
    let h = start_in(dir.clone(), &f, move |c, d| {
        c.ai = Some(ai);
        c.paths.ai_models = Some(d.join("models"));
    });
    h.ready(&["p1"]).await;
    let st = state(&h);
    assert_eq!(st["translation"]["enabled"], true);
    assert_eq!(st["translation"]["target"], "de");
    assert_eq!(st["translation"]["models"][0]["installed"], true);
    h.send(Command::DeleteAllLocalData);
    until_ok("wiped", || {
        !dir.join("ai.json").exists() && !dir.join("models").exists()
    })
    .await;
}
