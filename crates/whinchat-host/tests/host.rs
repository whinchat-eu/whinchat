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

/// Whether this machine can enforce the sandbox. When it cannot, the host
/// refuses to start (fail closed); the tests then run it with the developer
/// switch and say so, so a missing sandbox is never silent.
fn sandbox_possible() -> bool {
    let ok = whinchat_sandbox::landlock_abi() >= 1 && whinchat_sandbox::seccomp_available();
    if !ok {
        eprintln!("NOTE: no Landlock or seccomp here: the host tests run WITHOUT the sandbox");
        assert!(
            std::env::var_os("WHINCHAT_REQUIRE_SANDBOX").is_none(),
            "WHINCHAT_REQUIRE_SANDBOX is set, but the sandbox is not available"
        );
    }
    ok
}

fn isolated(id: &'static str, scratch: &Scratch) -> ProcessBackendFactory {
    let mut f = ProcessBackendFactory::new(id, HOST);
    // BENCH_NO_SANDBOX (with the feature `whinchat-sandbox/developer` in a
    // release build) measures the start without the sandbox.
    if !sandbox_possible() || std::env::var_os("BENCH_NO_SANDBOX").is_some() {
        f = f.with_env("WHINCHAT_SANDBOX", "off");
    }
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
    for id in ["corp", "talk", "matrix", "telegram"] {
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
        // Listing starts no account process. The host made the folders of its
        // own profile before it sandboxed itself (Landlock needs them to
        // exist), so corp lists that profile; no other profile exists.
        let listed = f.profiles();
        assert!(listed.iter().all(|p| p == "ipc-test"), "{id}: {listed:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_host_sandboxes_itself_and_says_so() {
    if !sandbox_possible() {
        return;
    }
    for id in ["corp", "talk", "matrix", "telegram"] {
        let scratch = Scratch::new(&format!("sbx-{id}"));
        let f = isolated(id, &scratch);
        let _b = f.create("ipc-test").unwrap();
        running(&f, "ipc-test").await;
        let r = f.sandbox_report("ipc-test").unwrap();
        assert_eq!(r.profile, id);
        assert!(r.fs_rules && r.hardened && !r.developer_override, "{r:?}");
        assert_eq!(r.seccomp, whinchat_sandbox::SeccompState::Kill, "{r:?}");
        assert!(r.net_ports.contains(&443), "{r:?}");
        // The kernel agrees with what the host said.
        let pid = f.process_id("ipc-test").unwrap();
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        for want in ["NoNewPrivs:\t1", "Seccomp:\t2"] {
            assert!(status.contains(want), "{id}: {want} in\n{status}");
        }
        let log = f.recent_log("ipc-test").join("\n");
        assert!(log.contains("seccomp Kill"), "{log}");
    }
}

/// A descriptor the interface leaked (no close-on-exec) must not reach the
/// host: the sandbox leaves open descriptors usable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_host_gets_no_descriptor_of_the_interface_but_its_socket() {
    let scratch = Scratch::new("fds");
    // A file of its own, found by its path: the number of a descriptor says nothing
    // about the host, whose runtime opens descriptors with the same numbers.
    let marker = scratch.0.join("leaked-descriptor");
    std::fs::write(&marker, b"").unwrap();
    let c_marker = std::ffi::CString::new(marker.to_str().unwrap()).unwrap();
    // SAFETY: opens the marker without close-on-exec; the descriptor lives as long as this test process.
    let leaked = unsafe { libc::open(c_marker.as_ptr(), libc::O_RDONLY) };
    assert!(leaked >= 3);
    // No sandbox: the process stays dumpable, so its descriptors can be listed.
    let f = isolated("corp", &scratch).with_env("WHINCHAT_SANDBOX", "off");
    let _b = f.create("ipc-test").unwrap();
    running(&f, "ipc-test").await;
    let pid = f.process_id("ipc-test").unwrap();
    let mut open: Vec<i32> = Vec::new();
    for e in std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .flatten()
    {
        let Some(fd) = e.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        assert!(
            std::fs::read_link(e.path()).is_ok_and(|t| t != marker),
            "leaked descriptor {leaked} reached the host as {fd}"
        );
        open.push(fd);
    }
    // 0 to 2 and the socket, plus what the runtime itself opened since.
    assert!(open.len() < 16, "{open:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_dir_moves_the_storage_of_the_host() {
    let scratch = Scratch::new("datadir");
    let dir = scratch.0.join("host-data");
    let f = ProcessBackendFactory::new("talk", HOST).with_data_dir(&dir);
    let _b = f.create("acc").unwrap();
    running(&f, "acc").await;
    let pid = f.process_id("acc").unwrap();
    // The host is not dumpable: nobody else can read its environment.
    assert!(
        std::fs::read(format!("/proc/{pid}/environ")).is_err(),
        "the environment of a sandboxed host is private"
    );
    // The host started again with the storage below `dir` and made its own
    // folders there (the sandbox grants exactly these).
    for sub in ["config", "data", "cache", "state"] {
        assert!(dir.join(sub).join("whinchat").is_dir(), "{sub}");
    }
    assert!(dir.join("data").is_dir());
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o077,
        0,
        "private directory"
    );
}

/// A secret store that only writes down what it was asked.
#[derive(Default)]
struct Spy(std::sync::Mutex<Vec<String>>);

impl Spy {
    fn log(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    fn note(&self, what: String) {
        self.0.lock().unwrap().push(what);
    }
}

type SecretResult<T> = std::result::Result<T, whinchat_protocol::secrets::SecretError>;

impl whinchat_protocol::secrets::SecretStore for Spy {
    fn get(&self, key: &str) -> SecretResult<Option<whinchat_protocol::secrets::SecretValue>> {
        self.note(format!("get {key}"));
        Ok(None)
    }
    fn set(&self, key: &str, _: &whinchat_protocol::secrets::SecretValue) -> SecretResult<()> {
        self.note(format!("set {key}"));
        Ok(())
    }
    fn delete(&self, key: &str) -> SecretResult<()> {
        self.note(format!("delete {key}"));
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_asks_the_interface_for_its_keyring() {
    let scratch = Scratch::new("secret-channel");
    let spy = std::sync::Arc::new(Spy::default());
    let f = isolated("talk", &scratch).with_secret_store(spy.clone());
    let _b = f.create("acc").unwrap();
    running(&f, "acc").await;
    let f = std::sync::Arc::new(f);
    let g = f.clone();
    tokio::task::spawn_blocking(move || g.remove_profile("acc").unwrap())
        .await
        .unwrap();
    // The one-shot host deleted its own entry through the broker, and only that.
    assert_eq!(spy.log(), ["delete talk:acc"]);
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
