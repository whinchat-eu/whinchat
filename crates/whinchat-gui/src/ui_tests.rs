//! The real `Main.qml` with the demo backend, started offscreen (`--demo --ui-report`): what the
//! window shows is read back as JSON, so a feature that is only wired in a mock (a singleton that
//! is never started, a button that is never shown) fails here. See `docs/gui-contract.md`.
//!
//! These are unit tests of the program, not integration tests: the test executable of a separate
//! `tests/` file cannot link the Qt bridge of this crate. They run the program that `cargo build`
//! made next to the test executables (`target/<profile>/whinchat`), and do not use a program that is
//! older than the sources (a loud skip, an error when `CI` is set), so they never test an old build.
//!
//! Each run starts the program once, in an empty scratch environment (never a real profile),
//! with the demo's synthetic accounts and no sound, camera or screen. A machine without the
//! Qt `offscreen` platform or a QML module skips them with a message (or set
//! `WHINCHAT_SKIP_UI_TESTS=1`).

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

const MARKER: &str = "WHINCHAT-UI-REPORT ";
/// A run that takes longer than this is stuck.
const LIMIT: Duration = Duration::from_secs(90);

static SKIP_SAID: AtomicBool = AtomicBool::new(false);

/// A line on the real standard error: `eprintln!` is captured by the test harness and a skip would
/// stay invisible when the test passes.
fn say(text: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{text}");
}

/// The newest change of a file below `dir`.
fn newest(dir: &std::path::Path) -> std::time::SystemTime {
    let mut at = std::time::SystemTime::UNIX_EPOCH;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        // Test code does not change the program.
        let name = e.file_name();
        if name == "tests" || name == "tests.rs" || name == "ui_tests.rs" {
            continue;
        }
        let t = if p.is_dir() {
            newest(&p)
        } else {
            e.metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
        };
        at = at.max(t);
    }
    at
}

/// The program `cargo build` made for this profile. `None` (said once) when there is none; a
/// program older than the sources is a skip (an error in CI): build first.
fn program() -> Option<std::path::PathBuf> {
    // `target/<profile>/build/whinchat-gui/<hash>/out` is five levels below the folder of the program.
    let beside = Path::new(env!("OUT_DIR"))
        .ancestors()
        .nth(4)?
        .join("whinchat");
    let built = beside.metadata().and_then(|m| m.modified());
    let Ok(built) = built else {
        if !SKIP_SAID.swap(true, Ordering::SeqCst) {
            say(&format!(
                "SKIPPED: {} is missing: run `cargo build -p whinchat-gui` before `cargo test`",
                beside.display()
            ));
        }
        return None;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = ["src", "qml", "locales", "cpp"]
        .iter()
        .map(|d| newest(&root.join(d)))
        .max()
        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
    if built < sources {
        let text = format!(
            "{} is older than the sources of the window: run `cargo build -p whinchat-gui` first",
            beside.display()
        );
        // On a machine of a person this is a loud skip; in CI (which builds first) it is an error.
        assert!(std::env::var_os("CI").is_none(), "{text}");
        if !SKIP_SAID.swap(true, Ordering::SeqCst) {
            say(&format!("SKIPPED: {text}"));
        }
        return None;
    }
    Some(beside)
}

/// Starts the program offscreen in the demo, with every folder in `scratch`: nothing of the real
/// profile, keyring or session bus.
fn launch(program: &Path, args: &[&str], scratch: &Path) -> std::process::Child {
    let dir = |name: &str| {
        let p = scratch.join(name);
        std::fs::create_dir_all(&p).expect("a scratch folder");
        p
    };
    Command::new(program)
        .args(["--demo", "--ui-report", "--delay", "900"])
        .args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        // Nothing of the real profile, keyring or session bus.
        .env("XDG_CONFIG_HOME", dir("config"))
        .env("XDG_DATA_HOME", dir("data"))
        .env("XDG_CACHE_HOME", dir("cache"))
        .env("XDG_STATE_HOME", dir("state"))
        .env("XDG_RUNTIME_DIR", dir("run"))
        .env("HOME", dir("home"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("WHINCHAT_NO_KEYRING", "1")
        .env("QT_QPA_PLATFORM", "offscreen")
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .env("LANG", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the program starts")
}

/// The report of one run, or `None` when the machine cannot run a Qt window (said once).
fn report(args: &[&str]) -> Option<Value> {
    if std::env::var_os("WHINCHAT_SKIP_UI_TESTS").is_some() {
        if !SKIP_SAID.swap(true, Ordering::SeqCst) {
            say("SKIPPED: WHINCHAT_SKIP_UI_TESTS is set");
        }
        return None;
    }
    let qt = crate::core::support::qt_version();
    if older_than_6_5(&qt) {
        if !SKIP_SAID.swap(true, Ordering::SeqCst) {
            say(&format!(
                "SKIPPED: Qt {qt} is older than 6.5, which the window needs (docs/ci.md)"
            ));
        }
        return None;
    }
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let program = program()?;
    let mut child = launch(&program, args, scratch.path());
    let mut stderr = child.stderr.take().expect("a pipe");
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let start = Instant::now();
    loop {
        match child.try_wait().expect("the program can be waited for") {
            Some(_) => break,
            None if start.elapsed() > LIMIT => {
                let _ = child.kill();
                let _ = child.wait();
                let text = reader.join().unwrap_or_default();
                panic!("{args:?}: no report within {LIMIT:?}:\n{text}");
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let text = reader.join().expect("the reader ends");
    // Qt's threads outlived the teardown: `exit` can crash in them (see `main`).
    if let Some(line) = text.lines().find(|l| l.contains(super::QT_THREADS_AT_EXIT)) {
        panic!("{args:?}: {line}");
    }
    if let Some(at) = text.find(MARKER) {
        let line = text[at + MARKER.len()..].lines().next().unwrap_or_default();
        return Some(serde_json::from_str(line).expect("the report is JSON"));
    }
    // A machine without the offscreen platform or a QML module of Qt: not a fault of the program.
    if text.contains("platform plugin")
        || text.contains("could not connect to display")
        || text.contains("is not installed")
    {
        if !SKIP_SAID.swap(true, Ordering::SeqCst) {
            say(&format!(
                "SKIPPED: this machine cannot run the window offscreen:\n{text}"
            ));
        }
        return None;
    }
    panic!("{args:?}: no report in the output:\n{text}");
}

/// Whether a Qt version (`6.4.2`) is older than the 6.5 the window needs; `unknown` is not.
fn older_than_6_5(version: &str) -> bool {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    match (parts.next(), parts.next()) {
        (Some(Some(major)), Some(Some(minor))) => (major, minor) < (6, 5),
        _ => false,
    }
}

/// With a Qt older than 6.5 the window cannot be built: the program says so and ends (status 1)
/// instead of running on without a window. Only such a Qt shows it; elsewhere this ends at once.
#[test]
fn a_window_that_cannot_be_built_ends_the_program_with_a_message() {
    if !older_than_6_5(&crate::core::support::qt_version())
        || std::env::var_os("WHINCHAT_SKIP_UI_TESTS").is_some()
    {
        return;
    }
    let Some(program) = program() else { return };
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut child = launch(&program, &[], scratch.path());
    let mut stderr = child.stderr.take().expect("a pipe");
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("the program can be waited for") {
            break status;
        }
        if start.elapsed() > LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the program runs on without a window");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let text = reader.join().expect("the reader ends");
    assert_eq!(status.code(), Some(1), "{text}");
    assert!(text.contains("the window could not be built"), "{text}");
}

#[test]
fn qt_versions_below_6_5_are_told_apart() {
    assert!(older_than_6_5("6.4.2"));
    assert!(older_than_6_5("5.15.13"));
    assert!(!older_than_6_5("6.5.0"));
    assert!(!older_than_6_5("6.12.1"));
    assert!(!older_than_6_5("7.0"));
    assert!(!older_than_6_5("unknown"));
}

fn names(v: &Value) -> HashSet<&str> {
    v.as_object()
        .map_or_else(HashSet::new, |o| o.keys().map(String::as_str).collect())
}

fn list(v: &Value) -> HashSet<&str> {
    v.as_array().map_or_else(HashSet::new, |a| {
        a.iter().filter_map(Value::as_str).collect()
    })
}

#[track_caller]
fn has(set: &HashSet<&str>, wanted: &[&str], what: &str) {
    let missing: Vec<_> = wanted.iter().filter(|n| !set.contains(**n)).collect();
    assert!(missing.is_empty(), "{what}: not visible: {missing:?}");
}

#[track_caller]
fn has_not(set: &HashSet<&str>, unwanted: &[&str], what: &str) {
    let shown: Vec<_> = unwanted.iter().filter(|n| set.contains(**n)).collect();
    assert!(shown.is_empty(), "{what}: must not be visible: {shown:?}");
}

/// The three demo levels: end-to-end (Demo Alpha; the demo shows only tiers a real backend reaches,
/// so never quantum-safe), Encrypted (Demo Beta), Unprotected (Demo Gamma).
/// Conversation `c1` has pins, files, a voice message; the first row of the list has a menu.
#[test]
fn every_feature_is_shown_and_has_state_at_each_of_the_three_levels() {
    // (account, level, richText toolbar offered, mute and unread are the service's)
    for (account, level, formatting, service_side) in [
        ("0", "e2e", true, true),
        ("1", "encrypted", true, true),
        ("2", "unprotected", false, false),
    ] {
        let chat = format!("{account}:c1");
        let Some(r) = report(&["--chat", &chat]) else {
            return;
        };
        let what = format!("level {level}");
        let main = names(&r["main"]["names"]);
        assert_eq!(r["state"]["level"], level, "{what}");
        has(
            &main,
            &[
                "attachButton",
                "recordButton",
                "pollButton",
                "pinLine",
                "galleryButton",
                "mentionsButton",
            ],
            &what,
        );
        // Messaging.init() and Convo.init() ran: the capabilities arrived, the core has state.
        let caps = &r["state"]["caps"];
        for cap in [
            "attachments",
            "voiceMessages",
            "polls",
            "pins",
            "threads",
            "mentions",
        ] {
            assert_eq!(caps[cap], true, "{what}: capability {cap}");
        }
        assert_eq!(caps["muteChats"], service_side, "{what}");
        assert_eq!(caps["markUnread"], service_side, "{what}");
        assert!(
            r["state"]["mentionsCount"].as_i64() > Some(0),
            "{what}: '@ me' count"
        );
        assert!(r["state"]["pinned"].as_i64() >= Some(2), "{what}: pins");
        has(&main, &["mentionsBadge", "pinList"], &what);
        if formatting {
            has(&main, &["formatToggle", "formatBar", "fmt-bold"], &what);
        } else {
            has_not(&main, &["formatToggle", "formatBar", "fmt-bold"], &what);
        }
        // The message menu offers the thread and the pin, the list menu mute, unread and "mark all as
        // read" of the account.
        has(
            &list(&r["menus"]["message"]),
            &["threadItem", "pinItem"],
            &what,
        );
        has(
            &list(&r["menus"]["conversation"]),
            &["markUnreadItem", "markAllReadItem", "muteMenu"],
            &what,
        );
    }
}

/// Polls and threads of the demo data, and the dialog that creates a poll.
#[test]
fn polls_threads_and_the_poll_dialog_show_in_the_real_window() {
    let Some(polls) = report(&["--view", "pollCard"]) else {
        return;
    };
    has(
        &names(&polls["main"]["names"]),
        &["pollOption", "pollButton"],
        "poll chat",
    );
    let Some(thread) = report(&["--view", "threadCard"]) else {
        return;
    };
    has(
        &names(&thread["main"]["names"]),
        &["threadChip"],
        "thread chat",
    );
    let Some(dialog) = report(&["--view", "pollCreate"]) else {
        return;
    };
    has(
        &names(&dialog["main"]["names"]),
        &["pollQuestion"],
        "poll dialog",
    );
    assert_eq!(dialog["main"]["modalOpen"], true);
    let Some(panel) = report(&["--view", "thread"]) else {
        return;
    };
    has(
        &names(&panel["main"]["names"]),
        &["threadList", "threadInput", "threadSend"],
        "thread panel",
    );
    let Some(pins) = report(&["--view", "pinned"]) else {
        return;
    };
    has(
        &names(&pins["main"]["names"]),
        &["pinLine", "pinEntry"],
        "pin list",
    );
}

/// The setup assistant shows only when asked (never for the plain demo), steps have their own
/// controls, and the help dialog and a plain error show in the real window.
#[test]
fn the_setup_assistant_the_help_and_a_plain_error_show_in_the_real_window() {
    let Some(plain) = report(&[]) else {
        return;
    };
    has_not(
        &names(&plain["main"]["names"]),
        &["setupWizard", "wizardNext", "wizardSkipAll"],
        "the plain demo has an account",
    );
    assert_eq!(plain["main"]["modalOpen"], false);
    let Some(first) = report(&["--view", "wizard"]) else {
        return;
    };
    has(
        &names(&first["main"]["names"]),
        &["wizardHeading", "wizardNext", "wizardSkipAll"],
        "the first step",
    );
    assert_eq!(first["main"]["modalOpen"], true);
    let Some(privacy) = report(&["--view", "wizard:privacy"]) else {
        return;
    };
    has(
        &names(&privacy["main"]["names"]),
        &[
            "wizardBack",
            "wizardNext",
            "wizardExternal",
            "wizardUpdates",
        ],
        "the privacy step",
    );
    let Some(help) = report(&["--view", "help"]) else {
        return;
    };
    has(
        &names(&help["main"]["names"]),
        &["helpShortcuts", "helpSetup"],
        "the help dialog",
    );
    assert_eq!(help["main"]["modalOpen"], true);
    let Some(error) = report(&["--view", "errorDemo"]) else {
        return;
    };
    has(
        &names(&error["main"]["names"]),
        &[
            "errorBar",
            "problemMessage",
            "problemNext",
            "problemDetailsButton",
        ],
        "the plain error",
    );
}

/// The detached window has the same features: thread entry and panel, pin bar, poll button.
/// The plain demo holds every conversation: its list makes no promise of more. (At scale,
/// `WHINCHAT_DEMO_SCALE`, the end of the list says it goes on: checked by hand, the test runs
/// without the variable.)
#[test]
fn the_list_of_the_plain_demo_promises_no_more_than_there_is() {
    let Some(r) = report(&[]) else {
        return;
    };
    let main = names(&r["main"]["names"]);
    has_not(&main, &["conversationsMore"], "plain demo");
}

#[test]
fn the_second_window_has_threads_pins_and_polls() {
    let Some(r) = report(&["--view", "chatWindow", "--chat", "0:c1"]) else {
        return;
    };
    let w = &r["chatWindows"][0];
    let shown = names(&w["snapshot"]["names"]);
    has(
        &shown,
        &[
            "attachButton",
            "recordButton",
            "pollButton",
            "pinLine",
            "formatToggle",
        ],
        "chat window",
    );
    has(
        &list(&w["menu"]),
        &["threadItem", "pinItem"],
        "chat window message menu",
    );
    // The main window does not show the thread panel of a chat that has a window.
    let Some(t) = report(&["--view", "chatThread"]) else {
        return;
    };
    let w = names(&t["chatWindows"][0]["snapshot"]["names"]);
    has(
        &w,
        &["threadList", "threadInput", "threadChip"],
        "thread in the chat window",
    );
    has_not(&names(&t["main"]["names"]), &["threadList"], "main window");
}

/// A dialog or menu is open: the shortcuts of the window rest, every popup closes with Esc, and no
/// popup is open that `modalOpen` does not know about.
#[test]
fn shortcuts_rest_and_esc_closes_under_every_dialog_of_the_real_window() {
    let views: &[&[&str]] = &[
        &["--view", "settings"],
        &["--view", "accounts"],
        &["--view", "security", "--chat", "0:c1"],
        &["--view", "shortcutHelp"],
        &["--view", "quickSwitcher"],
        &["--view", "mentions"],
        &["--view", "gallery"],
        &["--view", "viewer"],
        &["--view", "pollCreate"],
        &["--view", "voiceRecord"],
        &["--view", "searchFilters"],
        &["--view", "addAccount"],
        &["--view", "calendar"],
        &["--view", "contacts"],
        &["--view", "bookmarks"],
        &["--view", "replyLater"],
        &["--view", "keys"],
        &["--view", "keysVerify"],
        &["--view", "conversationMenu"],
        &["--view", "dataSheet"],
        &["--view", "help"],
        &["--view", "wizard"],
        &["--view", "wizard:privacy"],
    ];
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::<String>::new());
    let skipped = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(args) = views.get(i) else { return };
                    let Some(r) = report(args) else {
                        skipped.store(true, Ordering::SeqCst);
                        return;
                    };
                    let problems = dialog_problems(&r);
                    if !problems.is_empty() {
                        failures
                            .lock()
                            .unwrap()
                            .push(format!("{args:?}: {}", problems.join("; ")));
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let _ = skipped;
}

fn dialog_problems(r: &Value) -> Vec<String> {
    let main = &r["main"];
    let popups = main["popups"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    if main["modalOpen"] != true && !popups.is_empty() {
        out.push(format!(
            "a popup is open but modalOpen is false: {popups:?}"
        ));
    }
    for p in &popups {
        if p["escapes"] != true {
            out.push(format!("a popup does not close with Esc: {p}"));
        }
    }
    if main["modalOpen"] == true {
        // The help key stays alive on purpose (it has its own rule), and so does the panic lock
        // (its default key); everything else rests.
        let live: Vec<_> = list(&main["shortcuts"])
            .into_iter()
            .filter(|s| !["Ctrl+/|?", "Ctrl+Alt+L"].contains(s))
            .collect();
        if !live.is_empty() {
            out.push(format!("shortcuts still enabled: {live:?}"));
        }
    }
    out
}
