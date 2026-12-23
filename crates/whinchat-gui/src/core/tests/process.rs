//! The core with backends in their own processes: the state of the account list while
//! a process restarts, fails and comes back, the history that is loaded in chunks and
//! upwards, and the clean-up of sign-out. The state tests are plain; the others start
//! the real supervisor with the test host of `whinchat-ipc` (`ipc-fake-host`), a real
//! child process that crashes on command. Synthetic data only; files in a temporary
//! folder.

use std::sync::OnceLock;

use whinchat_ipc::{ProcessBackendFactory, ProcessControl, ProcessState, SupervisorConfig};

use super::*;
use crate::core::process::{Control, Phase, SandboxStatus};

// ---- state ----

#[test]
fn the_process_of_an_account_shows_in_its_row_its_conversations_and_the_snapshot() {
    let (mut s, a, b) = two_accounts();
    with_convs(&mut s, &a, vec![conv("c1", "One", Some(5))]);
    // No process (the backend runs in this one): nothing to show.
    let row = s.accounts_rows().remove(0);
    assert_eq!(
        (row.process_state.as_str(), row.process_text.as_str()),
        ("", "")
    );
    assert_eq!(row.sandbox_summary, "");
    assert!(!s.conversation_rows().iter().any(|c| c.stale));

    s.set_process(&a, Some(Phase::Running));
    assert_eq!(s.accounts_rows()[0].process_state, "running");
    assert_eq!(s.accounts_rows()[0].process_text, "");
    // Each run of restarts counts once, however often the countdown is published.
    let restarting = |attempt, next_in_secs| Phase::Restarting {
        attempt,
        next_in_secs,
    };
    s.set_process(&a, Some(restarting(1, 2)));
    s.set_process(&a, Some(restarting(1, 1)));
    s.set_process(&a, Some(Phase::Starting));
    s.set_process(&a, Some(Phase::Running));
    s.set_process(&a, Some(restarting(1, 2)));
    let row = s.accounts_rows().remove(0);
    assert_eq!(row.process_state, "restarting");
    assert_eq!(row.process_restarts, 2);
    assert!(
        row.process_text.contains("again in 2 s") && row.process_text.contains("attempt 1"),
        "{}",
        row.process_text
    );
    assert!(row.process_tip.contains('2'), "{}", row.process_tip);
    // The conversations of the account stay, marked as possibly out of date.
    let of_a = |s: &State| {
        s.conversation_rows()
            .into_iter()
            .filter(|c| c.account_id == a)
            .collect::<Vec<_>>()
    };
    assert_eq!(of_a(&s).len(), 1);
    assert!(of_a(&s)[0].stale);
    s.select(&a, "c1");
    let snap = s.snapshot();
    assert_eq!(snap.current_process_state, "restarting");
    assert!(snap.current_process_text.contains("again in 2 s"));
    // Failed: the reason goes to the tooltip, the message is plain.
    s.set_process(
        &a,
        Some(Phase::Failed {
            reason: "too many restarts".into(),
        }),
    );
    let row = s.accounts_rows().remove(0);
    assert_eq!(row.process_state, "failed");
    assert!(row.process_tip.contains("too many restarts"));
    assert!(!row.process_text.contains("too many restarts"));
    // The other account is not touched.
    assert_eq!(s.accounts_rows()[1].process_state, "");
    // Back to running: nothing is marked.
    s.set_process(&a, Some(Phase::Running));
    assert!(!of_a(&s)[0].stale);
    assert_eq!(s.snapshot().current_process_text, "");
    // The text follows the language.
    s.set_language("de");
    s.set_process(&b, Some(Phase::Stopped));
    assert!(
        s.accounts_rows()[1]
            .process_text
            .contains("Hintergrundprogramm")
    );
    // The sandbox line comes from the host, once it reports one.
    assert_eq!(s.accounts_rows()[0].sandbox_summary, "");
    s.set_sandbox(&a, Some(SandboxStatus::Active));
    // The text follows the language; no raw report line (no ports, no ABI) is shown.
    let line = s.accounts_rows()[0].sandbox_summary.clone();
    assert!(line.starts_with("Sandbox aktiv"), "{line}");
    s.set_language("en");
    let line = s.accounts_rows()[0].sandbox_summary.clone();
    assert!(line.contains("files and system calls restricted"), "{line}");
    s.set_language("fr");
    assert!(
        s.accounts_rows()[0]
            .sandbox_summary
            .starts_with("Bac à sable actif")
    );
}

#[test]
fn an_event_after_a_lost_connection_asks_for_a_resync_once() {
    let (mut s, a, _) = two_accounts();
    let resync = |s: &mut State, c| s.apply_event(&a, Event::Connection(c)).resync;
    assert!(!resync(&mut s, ConnectionState::Connected), "first connect");
    resync(&mut s, ConnectionState::Reconnecting);
    assert!(resync(&mut s, ConnectionState::Connected), "after a loss");
    assert!(!resync(&mut s, ConnectionState::Connected), "not twice");
}

fn window(from: usize, to: usize) -> Vec<Message> {
    (from..to)
        .map(|i| {
            msg(
                "c1",
                &format!("m{i:05}"),
                &format!("text {i}"),
                false,
                i as i64,
            )
        })
        .collect()
}

fn ids(s: &State) -> Vec<String> {
    s.message_rows().into_iter().map(|m| m.id).collect()
}

/// A state with account `a` and conversation `c1` open, the newest 50 of 1000 messages shown.
fn open_history() -> (State, String, ConversationId) {
    let (mut s, a, _) = two_accounts();
    with_convs(&mut s, &a, vec![conv("c1", "One", Some(5))]);
    let job = s.select(&a, "c1").unwrap();
    assert!(s.set_history(&a, &job.conversation, &window(950, 1000)));
    s.older_loaded(&a, &job.conversation, 50, 50);
    (s, a, job.conversation)
}

#[test]
fn the_upward_scroll_puts_older_messages_in_front_in_order_without_doubles() {
    let (mut s, a, c) = open_history();
    assert!(s.snapshot().current_has_older && !s.snapshot().current_loading_older);
    let job = s.begin_older(&a, "c1").unwrap();
    assert_eq!(
        (job.have, job.limit(), job.anchor.as_str()),
        (50, 150, "m00950")
    );
    assert!(s.snapshot().current_loading_older);
    // One step at a time.
    assert!(s.begin_older(&a, "c1").is_none());
    // The window is the newest 150: its first chunk (the oldest 100) shows at once.
    let all = window(850, 1000);
    s.prepend_older(&job, &all[..100]);
    let shown = ids(&s);
    assert_eq!(shown.len(), 150);
    assert_eq!(
        (shown[0].as_str(), shown[149].as_str()),
        ("m00850", "m00999")
    );
    // The second chunk holds known messages only: nothing is added.
    s.prepend_older(&job, &all[100..]);
    assert_eq!(ids(&s).len(), 150);
    s.finish_older(&job, &all);
    assert_eq!(
        ids(&s),
        all.iter().map(|m| m.id.0.clone()).collect::<Vec<_>>()
    );
    assert!(s.snapshot().current_has_older && !s.snapshot().current_loading_older);
    // A window shorter than asked: the start of the history.
    let job = s.begin_older(&a, "c1").unwrap();
    assert_eq!(job.limit(), 250);
    let all = window(800, 1000);
    s.prepend_older(&job, &all[..100]);
    s.finish_older(&job, &all);
    assert_eq!(ids(&s).len(), 200);
    assert!(!s.snapshot().current_has_older, "nothing older is left");
    assert!(s.begin_older(&a, "c1").is_none());
    // A failure can be tried again.
    let (mut s, a, _) = open_history();
    let job = s.begin_older(&a, "c1").unwrap();
    s.older_failed(&job);
    assert!(s.begin_older(&a, "c1").is_some());
    // A change of the selection forgets the state.
    s.select(&a, "c1");
    assert!(!s.snapshot().current_has_older);
    let _ = c;
}

#[test]
fn a_reloaded_window_keeps_older_messages_in_front_and_new_ones_behind() {
    let (mut s, a, c) = open_history();
    let job = s.begin_older(&a, "c1").unwrap();
    s.finish_older(&job, &window(850, 1000));
    // A local message and an event while the window of 50 is fetched again (a resync).
    s.apply_event(
        &a,
        Event::Message(msg("c1", "new1", "arrived", false, 5000)),
    );
    let local = s.begin_send(&a, "c1", "mine").unwrap();
    assert!(s.set_history(&a, &c, &window(951, 1001)));
    let shown = ids(&s);
    assert_eq!(shown.len(), 150 + 1 + 1 + 1, "{shown:?}");
    assert_eq!(shown[0], "m00850", "older messages stay in front");
    assert_eq!(
        shown[100], "m00950",
        "the held one the window does not know stays in front"
    );
    assert_eq!(shown[101], "m00951", "the window follows");
    assert_eq!(shown.iter().filter(|i| i.as_str() == "m00951").count(), 1);
    assert_eq!(
        (
            shown[shown.len() - 2].as_str(),
            shown[shown.len() - 1].as_str()
        ),
        ("new1", local.local_id.as_str())
    );
}

#[test]
fn merging_a_large_history_is_not_quadratic() {
    let (mut s, a, c) = open_history();
    let big = window(0, 10_000);
    let t = std::time::Instant::now();
    assert!(s.set_history(&a, &c, &big));
    assert!(s.set_history(&a, &c, &big));
    assert_eq!(s.message_rows().len(), 10_000);
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "took {:?}",
        t.elapsed()
    );
}

// ---- with the supervisor and a real child process ----

/// Polls for up to 30 s: a process takes longer than the in-process fakes.
async fn until_ok(what: &str, mut done: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(
            std::time::Instant::now() < end,
            "timeout waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// `ipc-fake-host`, built next to the test binary when it is not there yet.
fn fake_host() -> PathBuf {
    static HOST: OnceLock<PathBuf> = OnceLock::new();
    HOST.get_or_init(|| {
        let exe = std::env::current_exe().expect("test binary");
        // The profile folder of the target directory (`debug`, `release`) above the test binary.
        let dir = exe
            .ancestors()
            .find(|d| {
                d.file_name()
                    .is_some_and(|n| n == "debug" || n == "release")
            })
            .expect("target dir");
        let mut cargo = Process::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
        cargo.args([
            "build",
            "--locked",
            "-p",
            "whinchat-ipc",
            "--bin",
            "ipc-fake-host",
        ]);
        if !cfg!(debug_assertions) {
            cargo.arg("--release");
        }
        let ok = cargo.status().is_ok_and(|s| s.success());
        let host = dir.join("ipc-fake-host");
        assert!(ok && host.is_file(), "ipc-fake-host is not built: {host:?}");
        host
    })
    .clone()
}

use std::process::Command as Process;

fn fast(backoff_ms: u64, max_restarts: u32) -> SupervisorConfig {
    SupervisorConfig {
        ping_interval: Duration::from_millis(200),
        ping_misses: 3,
        backoff_initial: Duration::from_millis(backoff_ms),
        backoff_max: Duration::from_millis(backoff_ms),
        stable_after: Duration::from_secs(300),
        max_restarts,
        restart_window: Duration::from_secs(600),
        start_timeout: Duration::from_secs(20),
        stop_grace: Duration::from_secs(2),
        call_wait: Duration::from_secs(10),
    }
}

struct Pro {
    core: Arc<Core>,
    factory: Arc<ProcessBackendFactory>,
    dir: crate::core::settings::TempDir,
}

impl Pro {
    /// A core whose only backend, `fake`, runs in `ipc-fake-host` processes with
    /// `list` conversations and messages.
    fn start(name: &str, list: usize, config: SupervisorConfig) -> Self {
        let dir = temp_dir(name);
        let factory = Arc::new(
            ProcessBackendFactory::new("fake", fake_host())
                .with_config(config)
                .with_env("FAKE_LIST_SIZE", &list.to_string())
                .with_env(
                    "FAKE_REMOVED_MARKER",
                    &dir.join("removed").display().to_string(),
                ),
        );
        let core = Core::start(
            &tokio::runtime::Handle::current(),
            CoreConfig {
                factories: vec![factory.clone() as Arc<dyn BackendFactory>],
                controls: vec![("fake".into(), factory.clone() as Control)],
                paths: LocalPaths::beside(dir.join("gui.json"), Vec::new()),
                language_override: Some("en".into()),
                ..CoreConfig::default()
            },
            Arc::new(|| {}),
        );
        Self { core, factory, dir }
    }

    /// Signs in (device code) and waits until the account is connected with its conversations.
    async fn sign_in(&self) -> String {
        self.core.dispatch(Command::BeginSignIn {
            backend: "fake".into(),
            kind: AccountKind::Personal,
            browser: false,
            server: String::new(),
        });
        until_ok("the account", || {
            self.rows().is_some_and(|r| {
                r.state == "connected" && r.process_state == "running" && !self.convs().is_empty()
            })
        })
        .await;
        self.rows().unwrap().account_id
    }

    fn rows(&self) -> Option<crate::core::rows::AccountRow> {
        self.core.accounts_rows().into_iter().next()
    }

    fn convs(&self) -> Vec<crate::core::rows::ConvRow> {
        self.core.conversation_rows()
    }

    fn proc_state(&self) -> String {
        self.rows().map_or_else(String::new, |r| r.process_state)
    }

    fn unread(&self, conv: &str) -> u32 {
        self.convs()
            .iter()
            .find(|c| c.conv_id == conv)
            .map_or(0, |c| c.unread)
    }

    fn msg_ids(&self) -> Vec<String> {
        self.core.message_rows().into_iter().map(|m| m.id).collect()
    }

    async fn open(&self, account: &str, conv: &str) {
        self.core.dispatch(Command::Select {
            account: account.into(),
            conversation: conv.into(),
        });
        until_ok("the history", || !self.core.message_rows().is_empty()).await;
    }

    fn say(&self, account: &str, conv: &str, text: &str) {
        self.core.dispatch(send_cmd(account, conv, text));
    }
}

impl Drop for Pro {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crashing_backend_process_is_shown_restarts_and_nothing_is_doubled_or_lost() {
    let p = Pro::start("proc-crash", 250, fast(600, 100));
    let key = p.sign_in().await;
    // The account and its list came through the wire: 50 conversations, unread from the backend.
    assert_eq!(p.convs().len(), 50);
    p.open(&key, "c1").await;
    let history = p.msg_ids();
    assert_eq!(history.len(), 50);
    let expected_unread: u32 = (0..50u32).map(|i| i % 5).sum::<u32>() - 1;
    assert_eq!(p.core.snapshot().all_unread, expected_unread);
    // An event of the peer in another conversation counts; one in the open conversation shows.
    p.say(&key, "c1", "peer:c3:hello");
    p.say(&key, "c1", "peer:c1:inline");
    until_ok("both events", || {
        p.unread("c3") == 4 && p.msg_ids().iter().any(|i| i == "ev-inline")
    })
    .await;
    assert_eq!(p.core.snapshot().all_unread, expected_unread + 1);

    // The process dies on a message.
    p.say(&key, "c1", "crash");
    until_ok("restarting is shown", || p.proc_state() == "restarting").await;
    let row = p.rows().unwrap();
    assert!(
        row.process_text.contains("Whinchat starts it again"),
        "{}",
        row.process_text
    );
    assert!(row.process_restarts >= 1 && row.process_tip.contains('1'));
    // The conversations stay, marked; the composer's hint is in the snapshot.
    assert_eq!(p.convs().len(), 50);
    assert!(p.convs().iter().all(|c| c.stale));
    let snap = p.core.snapshot();
    assert_eq!(snap.current_process_state, "restarting");
    assert!(!snap.current_process_text.is_empty());
    // A message written meanwhile waits: shown as pending, not dropped, not failed.
    p.say(&key, "c1", "written while it was down");
    let waiting = p
        .core
        .message_rows()
        .into_iter()
        .find(|m| m.text == "written while it was down")
        .expect("the message is shown at once");
    assert!(waiting.pending && !waiting.failed);

    // It comes back: running, conversations unmarked, the message went out.
    until_ok("running again", || p.proc_state() == "running").await;
    until_ok("the waiting message is sent", || {
        p.core
            .message_rows()
            .iter()
            .find(|m| m.text == "written while it was down")
            .is_some_and(|m| !m.pending && !m.failed)
    })
    .await;
    assert!(p.convs().iter().all(|c| !c.stale));
    assert_eq!(p.core.snapshot().current_process_text, "");
    // Resync: the history was fetched again, every message of it once.
    until_ok("the resync", || {
        p.core.accounts_rows()[0].state == "connected"
            && p.core.snapshot().all_unread == expected_unread
    })
    .await;
    let after = p.msg_ids();
    for id in &history {
        assert_eq!(after.iter().filter(|i| *i == id).count(), 1, "{id}");
    }
    let unique: HashSet<_> = after.iter().collect();
    assert_eq!(unique.len(), after.len(), "no message twice: {after:?}");
    // The unread counters are what the backend reports, nothing added twice.
    assert_eq!(p.unread("c1"), 0, "the open conversation is read");
    assert_eq!(p.unread("c3"), 3);
    // The events resume on the new process.
    p.say(&key, "c1", "peer:c4:again");
    until_ok("an event after the restart", || p.unread("c4") == 5).await;
    assert_eq!(p.core.snapshot().all_unread, expected_unread + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_process_that_keeps_failing_is_failed_until_the_person_restarts_it() {
    let p = Pro::start("proc-failed", 250, fast(50, 1));
    let key = p.sign_in().await;
    p.open(&key, "c1").await;
    for round in 0..2 {
        p.say(&key, "c1", "crash");
        if round == 0 {
            until_ok("restarted", || p.proc_state() == "restarting").await;
            until_ok("running again", || p.proc_state() == "running").await;
        }
    }
    until_ok("failed", || p.proc_state() == "failed").await;
    let row = p.rows().unwrap();
    assert!(
        row.process_text.contains("keeps stopping"),
        "{}",
        row.process_text
    );
    assert!(!row.process_tip.is_empty());
    // A message cannot go out: it is marked as failed, not lost.
    p.say(&key, "c1", "while failed");
    until_ok("marked as failed", || {
        p.core
            .message_rows()
            .iter()
            .any(|m| m.text == "while failed" && m.failed)
    })
    .await;
    // The person restarts it.
    p.core.dispatch(Command::RestartProcess(key.clone()));
    until_ok("running", || p.proc_state() == "running").await;
    until_ok("connected", || {
        p.rows().is_some_and(|r| r.state == "connected")
    })
    .await;
    p.say(&key, "c1", "after the restart");
    until_ok("sent", || {
        p.core
            .message_rows()
            .iter()
            .any(|m| m.text == "after the restart" && !m.pending && !m.failed)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_history_opens_with_its_newest_page_and_scrolling_up_loads_the_rest_in_chunks() {
    let p = Pro::start("proc-5000", 5000, fast(100, 100));
    let t0 = std::time::Instant::now();
    let key = p.sign_in().await;
    let signed_in = t0.elapsed();
    let t1 = std::time::Instant::now();
    p.core.dispatch(Command::Select {
        account: key.clone(),
        conversation: "c1".into(),
    });
    until_ok("the first rows", || !p.core.message_rows().is_empty()).await;
    let first_rows = t1.elapsed();
    assert_eq!(p.msg_ids().len(), 50);
    let ids = p.msg_ids();
    assert_eq!((ids[0].as_str(), ids[49].as_str()), ("m4950", "m4999"));
    assert!(p.core.snapshot().current_has_older);
    // Scroll up until nothing older is left; every step shows its first rows early.
    let t2 = std::time::Instant::now();
    let mut steps = 0;
    let mut first_older = Duration::ZERO;
    while p.core.snapshot().current_has_older {
        let before = p.msg_ids().len();
        p.core.dispatch(Command::LoadOlder {
            account: key.clone(),
            conversation: "c1".into(),
        });
        let step = std::time::Instant::now();
        until_ok("older rows", || {
            let s = p.core.snapshot();
            p.msg_ids().len() > before || !s.current_has_older
        })
        .await;
        if steps == 0 {
            first_older = step.elapsed();
        }
        until_ok("the step ends", || !p.core.snapshot().current_loading_older).await;
        steps += 1;
        assert!(steps < 200, "does not end");
    }
    let all = t2.elapsed();
    let shown = p.msg_ids();
    assert_eq!(shown.len(), 5000);
    let unique: HashSet<_> = shown.iter().collect();
    assert_eq!(unique.len(), 5000, "no message twice");
    assert_eq!(
        (shown[0].as_str(), shown[4999].as_str()),
        ("m0", "m4999"),
        "in order"
    );
    assert!(shown.windows(2).all(|w| {
        let n = |s: &String| s[1..].parse::<u32>().unwrap();
        n(&w[0]) + 1 == n(&w[1])
    }));
    eprintln!(
        "TIMING 5000 messages over the process path: sign-in to first conversations {signed_in:?}, \
         select to first 50 rows {first_rows:?}, first older chunk {first_older:?}, \
         all 5000 rows after {steps} steps {all:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sign_out_stops_the_process_and_has_the_host_remove_the_profile() {
    let p = Pro::start("proc-signout", 10, fast(50, 100));
    let key = p.sign_in().await;
    let profile = key.strip_prefix("fake:").unwrap().to_string();
    let pid = p.factory.process_id(&profile).expect("a running process");
    p.core.dispatch(Command::SignOut(key.clone()));
    until_ok("the account is gone", || p.rows().is_none()).await;
    until_ok("the host removed the profile", || {
        std::fs::read_to_string(p.dir.join("removed")).is_ok_and(|t| t == profile)
    })
    .await;
    let state = p.factory.process_state(&profile).expect("state");
    until_ok("stopped", || *state.borrow() == ProcessState::Stopped).await;
    until_ok("the process is gone", || {
        !std::path::Path::new(&format!("/proc/{pid}")).exists()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delete_all_local_data_stops_every_process_and_has_the_hosts_remove_their_profiles() {
    let p = Pro::start("proc-wipe", 10, fast(50, 100));
    let key = p.sign_in().await;
    let profile = key.strip_prefix("fake:").unwrap().to_string();
    let pid = p.factory.process_id(&profile).expect("a running process");
    p.core.dispatch(Command::DeleteAllLocalData);
    until_ok("no accounts", || p.rows().is_none()).await;
    until_ok("the host removed the profile", || {
        std::fs::read_to_string(p.dir.join("removed")).is_ok_and(|t| t == profile)
    })
    .await;
    until_ok("the process is gone", || {
        !std::path::Path::new(&format!("/proc/{pid}")).exists()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_sign_in_relays_the_prompt_and_the_address_through_the_wire() {
    let p = Pro::start("proc-browser", 10, fast(50, 100));
    p.core.dispatch(Command::BeginSignIn {
        backend: "fake".into(),
        kind: AccountKind::Work,
        browser: true,
        server: String::new(),
    });
    // The host's prompt (address to show, an answer is needed) reaches the interface ...
    let s = p.core.snapshot();
    let s = if s.sign_in_state == "browser" {
        s
    } else {
        until_ok("the prompt", || {
            p.core.snapshot().sign_in_state == "browser"
        })
        .await;
        p.core.snapshot()
    };
    assert_eq!(s.sign_in_url, "https://login.example.invalid/");
    // ... and the address the browser ended on goes back to the host, which finishes the sign-in.
    p.core.dispatch(Command::CompleteSignIn(Some(
        "https://return.example.invalid/?code=x".into(),
    )));
    until_ok("the account", || {
        p.rows().is_some_and(|r| r.process_state == "running")
    })
    .await;
    assert_eq!(p.core.snapshot().sign_in_state, "done");
}

// ---- isolation: one account's process hangs or dies, the other account and the interface go on

/// Two accounts of the backend `fake` (on two servers), each in its own `ipc-fake-host`
/// process.
struct Pair {
    core: Arc<Core>,
    factory: Arc<ProcessBackendFactory>,
    dir: crate::core::settings::TempDir,
}

impl Pair {
    fn start(name: &str, config: SupervisorConfig) -> Self {
        let dir = temp_dir(name);
        let factory = Arc::new(
            ProcessBackendFactory::new("fake", fake_host())
                .with_config(config)
                .with_env("FAKE_LIST_SIZE", "60"),
        );
        let core = Core::start(
            &tokio::runtime::Handle::current(),
            CoreConfig {
                factories: vec![factory.clone() as Arc<dyn BackendFactory>],
                controls: vec![("fake".into(), factory.clone() as Control)],
                paths: LocalPaths::beside(dir.join("gui.json"), Vec::new()),
                language_override: Some("en".into()),
                ..CoreConfig::default()
            },
            Arc::new(|| {}),
        );
        Self { core, factory, dir }
    }

    fn row(&self, key: &str) -> Option<crate::core::rows::AccountRow> {
        self.core
            .accounts_rows()
            .into_iter()
            .find(|r| r.account_id == key)
    }

    /// Signs in on `server` and waits until the new account is connected with its list.
    async fn sign_in(&self, server: &str) -> String {
        let known: Vec<String> = self
            .core
            .accounts_rows()
            .into_iter()
            .map(|r| r.account_id)
            .collect();
        self.core.dispatch(Command::BeginSignIn {
            backend: "fake".into(),
            kind: AccountKind::Personal,
            browser: false,
            server: server.into(),
        });
        let new = || {
            self.core
                .accounts_rows()
                .into_iter()
                .find(|r| !known.contains(&r.account_id))
        };
        until_ok("the account", || {
            new().is_some_and(|r| r.state == "connected" && r.process_state == "running")
        })
        .await;
        let key = new().unwrap().account_id;
        until_ok("its conversations", || {
            self.core
                .conversation_rows()
                .iter()
                .any(|c| c.account_id == key)
        })
        .await;
        key
    }

    fn pid(&self, key: &str) -> Option<u32> {
        self.factory.process_id(key.strip_prefix("fake:").unwrap())
    }

    /// The account's message `text` in the open conversation, once it is neither pending
    /// nor failed.
    fn sent(&self, text: &str) -> bool {
        self.core
            .message_rows()
            .iter()
            .any(|m| m.text == text && !m.pending && !m.failed)
    }

    /// Requests of every kind to account `a` (sending, history, older history, presence, the
    /// people search, a reaction, the server's title search), which its process will not answer.
    fn ask_everything(&self, a: &str) {
        let c = |conversation: &str| conversation.to_string();
        let cmds = [
            send_cmd(a, "c1", "to the stuck one"),
            Command::Select {
                account: a.into(),
                conversation: c("c2"),
            },
            Command::LoadOlder {
                account: a.into(),
                conversation: c("c2"),
            },
            Command::SetPresence {
                account: a.into(),
                name: Some("busy".into()),
            },
            Command::Message(crate::core::MessageCommand::SearchPeople {
                account: a.into(),
                query: "demo".into(),
            }),
            Command::Message(crate::core::MessageCommand::React {
                account: a.into(),
                conversation: c("c1"),
                message: "m1".into(),
                emoji: "👍".into(),
                add: true,
            }),
            Command::SearchConversationsOnServer("conv 5".into()),
        ];
        for cmd in cmds {
            self.core.dispatch(cmd);
        }
    }

    /// The other account `b` works as usual while `a` is stuck: its history opens, a message
    /// goes out. Returns the longest time one step took and the longest time the interface
    /// waited for a snapshot meanwhile.
    async fn other_account_works(&self, b: &str, round: usize) -> (Duration, Duration) {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let core = self.core.clone();
        let stop2 = stop.clone();
        // The interface's side: it reads a snapshot every few milliseconds.
        let ui = tokio::task::spawn_blocking(move || {
            let mut worst = Duration::ZERO;
            while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
                let t = std::time::Instant::now();
                let _ = core.snapshot();
                let _ = core.conversation_rows();
                worst = worst.max(t.elapsed());
                std::thread::sleep(Duration::from_millis(5));
            }
            worst
        });
        let mut step = Duration::ZERO;
        for i in 0..3 {
            let conv = format!("c{}", 3 + i);
            let t = std::time::Instant::now();
            self.core.dispatch(Command::Select {
                account: b.into(),
                conversation: conv.clone(),
            });
            until_ok("the other history", || {
                let s = self.core.snapshot();
                s.current_account_id == b
                    && s.current_conv_id == conv
                    && !self.core.message_rows().is_empty()
            })
            .await;
            let text = format!("from the other account {round}.{i}");
            self.core.dispatch(send_cmd(b, &conv, &text));
            until_ok("the other message is sent", || self.sent(&text)).await;
            step = step.max(t.elapsed());
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        (step, ui.await.unwrap())
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn signal(pid: u32, sig: libc::c_int) {
    // SAFETY: a plain kill(2) on the child process this test started.
    let r = unsafe { libc::kill(i32::try_from(pid).unwrap(), sig) };
    assert_eq!(r, 0, "kill {pid} {sig}");
}

/// A watchdog that takes a few seconds, so that the stuck process stays stuck while the other
/// account is measured.
fn slow_watchdog() -> SupervisorConfig {
    SupervisorConfig {
        ping_interval: Duration::from_secs(2),
        ..fast(300, 100)
    }
}

/// The bound for one step of the other account (select, history, send) and for one snapshot:
/// far above what they take (milliseconds), far below the stuck process's watchdog (6 s).
const OTHER_STEP: Duration = Duration::from_secs(2);
const UI_WAIT: Duration = Duration::from_millis(500);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_process_slows_neither_the_other_account_nor_the_interface() {
    let p = Pair::start("iso-stop", slow_watchdog());
    let a = p.sign_in("a.example.invalid").await;
    let b = p.sign_in("b.example.invalid").await;
    let pid = p.pid(&a).expect("a running process");
    signal(pid, libc::SIGSTOP);
    p.ask_everything(&a);
    let (step, ui) = p.other_account_works(&b, 0).await;
    eprintln!("stopped process: other account step {step:?}, interface wait {ui:?}");
    assert!(step < OTHER_STEP && ui < UI_WAIT, "{step:?} {ui:?}");
    // The watchdog ends the stopped process; a new one takes over and works.
    until_ok("restarted", || p.pid(&a).is_some_and(|n| n != pid)).await;
    until_ok("running again", || {
        p.row(&a).is_some_and(|r| r.process_state == "running")
    })
    .await;
    p.core.dispatch(Command::Select {
        account: a.clone(),
        conversation: "c1".into(),
    });
    until_ok("the history after the restart", || {
        p.core.snapshot().current_conv_id == "c1" && !p.core.message_rows().is_empty()
    })
    .await;
    // The message to the stopped process failed when the watchdog ended the process; it is not
    // sent again behind the person's back, so it is never doubled.
    let n = p
        .core
        .message_rows()
        .iter()
        .filter(|m| m.text == "to the stuck one")
        .count();
    assert!(n <= 1, "{n}");
    p.core.dispatch(send_cmd(&a, "c1", "after the restart"));
    until_ok("sent after the restart", || p.sent("after the restart")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_killed_process_slows_neither_the_other_account_nor_the_interface() {
    let p = Pair::start("iso-kill", fast(1500, 100));
    let a = p.sign_in("a.example.invalid").await;
    let b = p.sign_in("b.example.invalid").await;
    let pid = p.pid(&a).expect("a running process");
    signal(pid, libc::SIGKILL);
    p.ask_everything(&a);
    let (step, ui) = p.other_account_works(&b, 0).await;
    eprintln!("killed process: other account step {step:?}, interface wait {ui:?}");
    assert!(step < OTHER_STEP && ui < UI_WAIT, "{step:?} {ui:?}");
    until_ok("running again", || {
        p.row(&a).is_some_and(|r| r.process_state == "running")
    })
    .await;
    p.core.dispatch(Command::Select {
        account: a.clone(),
        conversation: "c1".into(),
    });
    p.core.dispatch(send_cmd(&a, "c1", "after the restart"));
    until_ok("sent after the restart", || p.sent("after the restart")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_that_never_returns_slows_neither_the_other_account_nor_the_interface() {
    let p = Pair::start("iso-hang", fast(300, 100));
    let a = p.sign_in("a.example.invalid").await;
    let b = p.sign_in("b.example.invalid").await;
    // The process answers pings but this call never returns.
    for _ in 0..3 {
        p.core.dispatch(send_cmd(&a, "c1", "hang"));
    }
    p.ask_everything(&a);
    let (step, ui) = p.other_account_works(&b, 0).await;
    eprintln!("hanging call: other account step {step:?}, interface wait {ui:?}");
    assert!(step < OTHER_STEP && ui < UI_WAIT, "{step:?} {ui:?}");
    // The account with the hanging call still does its other work.
    p.core.dispatch(Command::Select {
        account: a.clone(),
        conversation: "c1".into(),
    });
    p.core
        .dispatch(send_cmd(&a, "c1", "beside the hanging one"));
    until_ok("sent beside the hanging call", || {
        p.sent("beside the hanging one")
    })
    .await;
}
