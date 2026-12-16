//! The real `whinchat-host` binary, with isolated storage (no real profile,
//! no keyring, no network).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use whinchat_ipc::supervisor::rss_kib;
use whinchat_ipc::{ProcessBackendFactory, ProcessControl, ProcessState};
use whinchat_protocol::*;

const HOST: &str = env!("CARGO_BIN_EXE_whinchat-host");

/// A scratch directory below the target directory, removed at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn isolated(id: &'static str, scratch: &Scratch) -> ProcessBackendFactory {
    let mut f = ProcessBackendFactory::new(id, HOST)
        .with_env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
    for (var, sub) in [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CACHE_HOME", "cache"),
    ] {
        f = f.with_env(var, scratch.0.join(sub).to_str().unwrap());
    }
    f
}

async fn running(f: &ProcessBackendFactory, profile: &str) {
    let mut state: watch::Receiver<ProcessState> = f.process_state(profile).unwrap();
    let ok = matches!(
        tokio::time::timeout(
            Duration::from_secs(30),
            state.wait_for(|s| *s == ProcessState::Running)
        )
        .await,
        Ok(Ok(_))
    );
    assert!(ok, "not running: {:?}", *state.borrow());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_registered_backend_runs_in_its_own_process() {
    for id in ["corp", "talk"] {
        let scratch = Scratch::new(id);
        let f = isolated(id, &scratch);
        let b = f.create("ipc-test").unwrap();
        running(&f, "ipc-test").await;
        assert_eq!(b.id(), id);
        assert!(
            !b.data_sheet().flows.is_empty(),
            "{id}: the data sheet came over the wire"
        );
        // Nobody is signed in: the answer is empty or says so, and the
        // process is still fine.
        match b.accounts().await {
            Ok(accounts) => assert!(accounts.is_empty(), "{id}"),
            Err(e) => assert!(
                e.needs_sign_in() || e.kind() == ErrorKind::NotFound,
                "{id}: {e:?}"
            ),
        }
        assert_eq!(
            *f.process_state("ipc-test").unwrap().borrow(),
            ProcessState::Running
        );
        // No profile exists, and listing starts no account process.
        assert!(f.profiles().is_empty(), "{id}: {:?}", f.profiles());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_dir_moves_the_storage_of_the_host() {
    let scratch = Scratch::new("datadir");
    let dir = scratch.0.join("host-data");
    let f = ProcessBackendFactory::new("talk", HOST)
        .with_env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .with_data_dir(&dir);
    let _b = f.create("acc").unwrap();
    running(&f, "acc").await;
    let pid = f.process_id("acc").unwrap();
    let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
    let env: Vec<String> = environ
        .split(|b| *b == 0)
        .map(|kv| String::from_utf8_lossy(kv).into_owned())
        .collect();
    assert!(
        env.contains(&format!("XDG_CONFIG_HOME={}", dir.join("config").display())),
        "{env:?}"
    );
    assert!(dir.join("data").is_dir());
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o077,
        0,
        "private directory"
    );
}

#[test]
fn bad_arguments_are_refused_without_output_of_data() {
    for args in [
        vec!["--backend", "nope", "--profile", "p", "--fd", "9"],
        vec!["--backend", "corp"],
        vec!["--backend", "corp", "--profile", "../x", "--fd", "9"],
        vec!["--backend", "corp", "--profile", "p", "--fd", "1"],
    ] {
        let out = std::process::Command::new(HOST)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stdout.is_empty());
    }
}

/// Numbers for docs/ipc.md.
/// cargo test -p whinchat-host --release --test host -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "benchmark: run by hand with --release"]
async fn host_start_time_and_memory() {
    for id in ["corp", "talk"] {
        let mut starts = Vec::new();
        let mut rss = 0;
        for i in 0..10 {
            let scratch = Scratch::new(&format!("bench-{id}-{i}"));
            let f = isolated(id, &scratch);
            let profile = format!("bench{i}");
            let t = Instant::now();
            let b = f.create(&profile).unwrap();
            let _ = b.accounts().await;
            starts.push(t.elapsed());
            rss = rss_kib(f.process_id(&profile).unwrap()).unwrap_or(0);
        }
        starts.sort();
        println!(
            "whinchat-host {id}: spawn to first response median {:?}, max {:?}; RSS {rss} KiB",
            starts[starts.len() / 2],
            starts[starts.len() - 1]
        );
    }
}
