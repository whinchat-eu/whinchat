//! The real `whinchat-plugin-host` process behind the interface's `PluginProcess`: the
//! sandbox is on, `http_get` goes through the broker, and a crashing or hostile process
//! costs one failed call. Without a sandbox the process refuses to run, so on a system
//! without Landlock or seccomp these tests say `SKIPPED` (with
//! `WHINCHAT_REQUIRE_SANDBOX=1` they fail instead).

#![cfg(unix)]

use std::sync::Mutex;
use std::time::{Duration, Instant};

use whinchat_ipc::plugin::{
    Broker, CallOutput, LoadSpec, PluginConfig, PluginError, PluginProcess, PluginState,
};
use whinchat_protocol::BoxFuture;

const EXE: &str = env!("CARGO_BIN_EXE_whinchat-plugin-host");
const HOST: &str = "gifs.example.invalid";

fn can(test: &str) -> bool {
    if whinchat_sandbox::landlock_abi() >= 1 && whinchat_sandbox::seccomp_available() {
        return true;
    }
    assert!(
        std::env::var_os("WHINCHAT_REQUIRE_SANDBOX").is_none(),
        "{test}: no sandbox here and WHINCHAT_REQUIRE_SANDBOX is set"
    );
    eprintln!("SKIPPED {test}: Landlock or seccomp is not available");
    false
}

fn spec(wat_src: &str, perms: &[&str], hosts: &[&str]) -> LoadSpec {
    let module = wat::parse_str(wat_src).unwrap();
    LoadSpec {
        name: "probe".into(),
        version: "1".into(),
        sha256: whinchat_plugins::registry::sha256_bytes(&module),
        permissions: perms.iter().map(ToString::to_string).collect(),
        hosts: hosts.iter().map(ToString::to_string).collect(),
        module,
    }
}

/// `handle` stores the result of one `http_get` of `https://gifs.example.invalid/x` and
/// answers with those 4 bytes (little endian).
const HTTP: &str = r#"(module
  (import "whinchat" "http_get" (func $http (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 2048) "https://gifs.example.invalid/x")
  (func (export "alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "handle") (param i32 i32) (result i64)
    (i32.store (i32.const 512)
      (call $http (i32.const 2048) (i32.const 30) (i32.const 4096) (i32.const 1000)))
    (i64.const 0x0000020000000004)))"#;

const ECHO: &str = r#"(module (memory (export "memory") 1)
  (data (i32.const 2048) "{\"results\":[]}")
  (func (export "alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "handle") (param i32 i32) (result i64) (i64.const 0x000008000000000e)))"#;

const LOOP: &str = r#"(module (memory (export "memory") 1)
  (func (export "alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "handle") (param i32 i32) (result i64) (loop $l (br $l)) (i64.const 0)))"#;

/// Answers `http_get` from a closure and records the URLs.
struct Mock {
    seen: Mutex<Vec<String>>,
    answer: Box<dyn Fn() -> Result<Vec<u8>, i32> + Send + Sync>,
    delay: Duration,
}

impl Mock {
    fn ok(body: &'static [u8]) -> Self {
        Mock {
            seen: Mutex::default(),
            answer: Box::new(move || Ok(body.to_vec())),
            delay: Duration::ZERO,
        }
    }
}

impl Broker for Mock {
    fn http_get<'a>(&'a self, url: &'a [u8], _max: usize) -> BoxFuture<'a, Result<Vec<u8>, i32>> {
        Box::pin(async move {
            self.seen
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(url).into_owned());
            tokio::time::sleep(self.delay).await;
            (self.answer)()
        })
    }
}

fn rc(out: &CallOutput) -> i32 {
    i32::from_le_bytes(out.response[..4].try_into().unwrap())
}

fn fast() -> PluginConfig {
    PluginConfig {
        backoff_initial: Duration::from_millis(200),
        backoff_max: Duration::from_millis(400),
        ..PluginConfig::default()
    }
}

async fn wait_until_retry(p: &PluginProcess) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match p.state() {
            PluginState::Failed {
                retry_in: Some(d), ..
            } if d.is_zero() => return,
            PluginState::Failed {
                retry_in: Some(_), ..
            } => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            _ => return,
        }
    }
    panic!("the backoff did not end");
}

#[tokio::test]
async fn a_plugin_runs_in_its_own_sandboxed_process() {
    if !can("a_plugin_runs_in_its_own_sandboxed_process") {
        return;
    }
    let p = PluginProcess::new(EXE);
    assert_eq!(p.state(), PluginState::Idle);
    let s = spec(ECHO, &[], &[]);
    let out = p.call(&s, &[], b"{}", &Mock::ok(b"")).await.unwrap();
    assert_eq!(out.response, br#"{"results":[]}"#);
    assert_eq!(p.state(), PluginState::Running);
    let pid = p.process_id().await.unwrap();
    assert_ne!(pid, std::process::id());
    // The sandbox is on, in this process's own report.
    let r = p.sandbox_report().unwrap();
    assert!(r.fs_rules && r.hardened, "{r:?}");
    assert!(r.net_ports.is_empty(), "{r:?}");
    // Landlock and the filter, as the kernel reports them for the process.
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    assert!(status.contains("Seccomp:\t2"), "{status}");
    assert!(status.contains("NoNewPrivs:\t1"), "{status}");
    // Many calls reuse the process.
    for _ in 0..5 {
        p.call(&s, &[], b"{}", &Mock::ok(b"")).await.unwrap();
    }
    assert_eq!(p.process_id().await, Some(pid));
    p.stop().await;
}

#[tokio::test]
async fn http_get_goes_through_the_broker_and_the_process_has_no_socket() {
    if !can("http_get_goes_through_the_broker_and_the_process_has_no_socket") {
        return;
    }
    let p = PluginProcess::new(EXE);
    let s = spec(HTTP, &["net.http_get"], &[HOST]);
    let g = vec!["net.http_get".to_string()];
    let m = Mock::ok(b"hello");
    let out = p.call(&s, &g, b"{}", &m).await.unwrap();
    assert_eq!(rc(&out), 5);
    assert_eq!(
        m.seen.lock().unwrap().as_slice(),
        ["https://gifs.example.invalid/x"]
    );
    // Not granted: the process denies it itself and never asks the broker.
    let m = Mock::ok(b"hello");
    let out = p.call(&s, &[], b"{}", &m).await.unwrap();
    assert_eq!(rc(&out), whinchat_plugins::host::ERR_DENIED);
    assert!(m.seen.lock().unwrap().is_empty());
    // The broker's refusal reaches the plugin as a failure of the provider.
    let m = Mock {
        answer: Box::new(|| Err(-5)),
        ..Mock::ok(b"")
    };
    let out = p.call(&s, &g, b"{}", &m).await.unwrap();
    assert_eq!(rc(&out), whinchat_plugins::host::ERR_PROVIDER);
    // A host that is not in the manifest never reaches the broker.
    let other = spec(HTTP, &["net.http_get"], &["other.example.invalid"]);
    let m = Mock::ok(b"hello");
    let out = p.call(&other, &g, b"{}", &m).await.unwrap();
    assert_eq!(rc(&out), whinchat_plugins::host::ERR_URL);
    assert!(m.seen.lock().unwrap().is_empty());
    p.stop().await;
}

#[tokio::test]
async fn a_plugin_that_fails_on_its_own_is_an_error_and_the_process_lives() {
    if !can("a_plugin_that_fails_on_its_own_is_an_error_and_the_process_lives") {
        return;
    }
    let p = PluginProcess::new(EXE);
    let bad = spec(LOOP, &[], &[]);
    let started = Instant::now();
    let e = p.call(&bad, &[], b"{}", &Mock::ok(b"")).await.unwrap_err();
    assert!(matches!(e, PluginError::Plugin(_)), "{e:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
    // Not a crash: no backoff, the next call works (same process).
    assert_eq!(p.state(), PluginState::Running);
    let pid = p.process_id().await;
    let good = spec(ECHO, &[], &[]);
    let out = p.call(&bad, &[], b"{}", &Mock::ok(b"")).await;
    assert!(out.is_err());
    assert_eq!(p.process_id().await, pid);
    // Another module replaces the process.
    p.call(&good, &[], b"{}", &Mock::ok(b"")).await.unwrap();
    assert_ne!(p.process_id().await, pid);
    // A module that does not compile is rejected at load and counted as a failure.
    let mut junk = spec(ECHO, &[], &[]);
    junk.module = b"not wasm".to_vec();
    junk.sha256 = whinchat_plugins::registry::sha256_bytes(&junk.module);
    let e = p.call(&junk, &[], b"{}", &Mock::ok(b"")).await.unwrap_err();
    assert!(matches!(e, PluginError::Rejected(_)), "{e:?}");
    p.stop().await;
}

#[tokio::test]
async fn a_hash_that_does_not_match_the_module_is_refused_inside_the_process() {
    if !can("a_hash_that_does_not_match_the_module_is_refused_inside_the_process") {
        return;
    }
    let p = PluginProcess::new(EXE);
    let mut s = spec(ECHO, &[], &[]);
    s.sha256[0] ^= 1;
    let e = p.call(&s, &[], b"{}", &Mock::ok(b"")).await.unwrap_err();
    assert!(
        matches!(e, PluginError::Rejected(ref w) if w.contains("hash")),
        "{e:?}"
    );
}

#[tokio::test]
async fn a_killed_process_costs_one_call_then_backs_off_and_restarts() {
    if !can("a_killed_process_costs_one_call_then_backs_off_and_restarts") {
        return;
    }
    let p = PluginProcess::with_config(EXE, fast());
    let s = spec(ECHO, &[], &[]);
    let m = Mock::ok(b"");
    p.call(&s, &[], b"{}", &m).await.unwrap();
    let pid = p.process_id().await.unwrap();
    // SAFETY: SIGKILL to the plugin process this test started.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    let e = p.call(&s, &[], b"{}", &m).await.unwrap_err();
    assert_eq!(e, PluginError::Crashed);
    assert!(matches!(
        p.state(),
        PluginState::Failed {
            retry_in: Some(_),
            ..
        }
    ));
    // At once after: no new process before the backoff is over.
    assert!(matches!(
        p.call(&s, &[], b"{}", &m).await.unwrap_err(),
        PluginError::Backoff(_)
    ));
    assert_eq!(p.process_id().await, None);
    wait_until_retry(&p).await;
    p.call(&s, &[], b"{}", &m).await.unwrap();
    assert_eq!(p.state(), PluginState::Running);
    assert_ne!(p.process_id().await, Some(pid));
    p.stop().await;
}

#[tokio::test]
async fn a_call_that_takes_too_long_kills_the_process_and_fails_the_plugin() {
    if !can("a_call_that_takes_too_long_kills_the_process_and_fails_the_plugin") {
        return;
    }
    let cfg = PluginConfig {
        call_timeout: Duration::from_millis(400),
        max_failures: 2,
        ..fast()
    };
    let p = PluginProcess::with_config(EXE, cfg);
    let s = spec(HTTP, &["net.http_get"], &[HOST]);
    let g = vec!["net.http_get".to_string()];
    // A broker that never answers in time.
    let slow = Mock {
        delay: Duration::from_secs(30),
        ..Mock::ok(b"x")
    };
    let e = p.call(&s, &g, b"{}", &slow).await.unwrap_err();
    assert_eq!(e, PluginError::Timeout);
    assert_eq!(p.process_id().await, None);
    wait_until_retry(&p).await;
    assert_eq!(
        p.call(&s, &g, b"{}", &slow).await.unwrap_err(),
        PluginError::Timeout
    );
    // Two failures in a row: given up until the user resets.
    assert_eq!(
        p.call(&s, &g, b"{}", &slow).await.unwrap_err(),
        PluginError::GaveUp
    );
    assert!(matches!(
        p.state(),
        PluginState::Failed { retry_in: None, .. }
    ));
    p.reset().await;
    let out = p.call(&s, &g, b"{}", &Mock::ok(b"hi")).await.unwrap();
    assert_eq!(rc(&out), 2);
    p.stop().await;
}

#[tokio::test]
async fn a_program_that_is_no_plugin_host_is_unavailable_and_costs_nothing() {
    // No sandbox needed: these are not the plugin host.
    for exe in ["/nonexistent/whinchat-plugin-host", "/bin/true", "/bin/cat"] {
        if !std::path::Path::new(exe).exists() && exe != "/nonexistent/whinchat-plugin-host" {
            continue;
        }
        let cfg = PluginConfig {
            load_timeout: Duration::from_secs(1),
            ..PluginConfig::default()
        };
        let p = PluginProcess::with_config(exe, cfg);
        let e = p
            .call(&spec(ECHO, &[], &[]), &[], b"{}", &Mock::ok(b""))
            .await
            .unwrap_err();
        assert_eq!(e, PluginError::Unavailable, "{exe}");
        assert!(matches!(p.state(), PluginState::Failed { .. }));
    }
}
