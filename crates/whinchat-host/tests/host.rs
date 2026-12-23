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
        ("XDG_STATE_HOME", "state"),
        ("XDG_RUNTIME_DIR", "run"),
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
    for id in ["corp", "talk", "matrix", "telegram", "teamserver"] {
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
    for id in ["corp", "talk", "matrix", "telegram", "teamserver"] {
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
    // Listing the descriptors needs the switch off; a release build always sandboxes
    // (docs/sandbox.md), and a sandboxed process is not dumpable. The debug run checks it.
    if !whinchat_sandbox::developer_switch_compiled_in() {
        eprintln!(
            "SKIPPED the_host_gets_no_descriptor_of_the_interface_but_its_socket: release build, WHINCHAT_SANDBOX is not read"
        );
        return;
    }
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

/// The layout of an earlier version (one shared folder per backend), written into
/// the scratch folders: `profile` of `backend`, with a file in the staging folder.
fn write_old_layout(scratch: &Scratch, backend: &str, profile: &str) {
    let put = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let (c, d) = (
        scratch.0.join("config/whinchat"),
        scratch.0.join("data/whinchat"),
    );
    let server = r#"{"server":"https://cloud.example.invalid"}"#;
    match backend {
        "talk" => {
            put(c.join(format!("talk/{profile}.json")), server);
            put(c.join(format!("talk/staging/{profile}/up.bin")), "upload");
        }
        "matrix" => {
            put(c.join(format!("matrix/{profile}.json")), server);
            put(d.join(format!("matrix/{profile}/state.sqlite3")), "store");
            put(d.join(format!("matrix/staging/{profile}/up.bin")), "upload");
        }
        _ => {
            put(
                d.join(format!("telegram/{profile}.json")),
                r#"{"signed_in":true}"#,
            );
            put(
                d.join(format!("profiles/{profile}/telegram-db/td.binlog")),
                "db",
            );
            put(d.join(format!("staging/{profile}/up.bin")), "upload");
        }
    }
    // Another profile of the same backend, which must stay apart.
    if backend == "talk" {
        put(c.join("talk/other.json"), server);
    }
}

/// The first start with an old layout: the supervisor moves it before any host starts
/// (the one-shot listing included, which is sandboxed to the new layout), keeps a copy,
/// and the account is found again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_layout_is_moved_before_a_host_starts_and_the_account_is_found() {
    for backend in ["talk", "matrix", "telegram"] {
        let scratch = Scratch::new(&format!("old-layout-{backend}"));
        write_old_layout(&scratch, backend, "acc");
        let f = std::sync::Arc::new(isolated(
            match backend {
                "talk" => "talk",
                "matrix" => "matrix",
                _ => "telegram",
            },
            &scratch,
        ));
        let g = f.clone();
        let listed = tokio::task::spawn_blocking(move || g.profiles())
            .await
            .unwrap();
        let want: &[&str] = if backend == "talk" {
            &["acc", "other"]
        } else {
            &["acc"]
        };
        assert_eq!(listed, want, "{backend}");
        let (c, d) = (
            scratch.0.join("config/whinchat"),
            scratch.0.join("data/whinchat"),
        );
        let moved = match backend {
            "talk" => c.join("talk/acc/profile.json"),
            "matrix" => c.join("matrix/acc/profile.json"),
            _ => d.join("telegram/acc/profile.json"),
        };
        assert!(moved.is_file(), "{backend}");
        assert!(!c.join(format!("{backend}/acc.json")).exists());
        assert!(!d.join(format!("{backend}/acc.json")).exists());
        // The copy of the old layout is there and private.
        let copy = if backend == "telegram" {
            d.join("telegram.pre-migration-1")
        } else {
            c.join(format!("{backend}.pre-migration-1"))
        };
        assert!(copy.is_dir(), "{backend}");
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
            0o700
        );
        if backend == "telegram" {
            assert!(!d.join("profiles/acc/telegram-db").exists());
            assert!(d.join("telegram/acc/db/td.binlog").is_file());
            assert!(d.join("telegram/acc/staging/up.bin").is_file());
            assert!(copy.join("profiles/acc/telegram-db/td.binlog").is_file());
        } else {
            assert!(!c.join(format!("{backend}/staging")).exists());
        }
        // A host of that profile starts in the new layout (the Telegram host needs
        // TDLib, which is not part of this test).
        if backend != "telegram" {
            let _b = f.create("acc").unwrap();
            running(&f, "acc").await;
        }
    }
}

/// A move that cannot be done is an error of the backend, not a start in the old
/// layout, and the old data stays as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_fails_stops_the_start_and_changes_nothing() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new("old-layout-fails");
    write_old_layout(&scratch, "talk", "acc");
    let talk = scratch.0.join("config/whinchat/talk");
    let unreadable = talk.join("staging/acc/up.bin");
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&unreadable).is_ok() {
        eprintln!("SKIPPED: this user can read a mode 000 file");
        return;
    }
    let f = isolated("talk", &scratch);
    let e = f.create("acc").err().expect("the start is refused");
    assert_eq!(e.kind(), ErrorKind::Service);
    assert!(e.message().contains("Nothing was changed"), "{e:?}");
    assert!(talk.join("acc.json").is_file() && unreadable.exists());
    assert!(!talk.join("acc").exists());
    assert!(
        !scratch
            .0
            .join("config/whinchat/talk.pre-migration-1")
            .exists()
    );
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o600)).unwrap();
}

/// The Mattermost host in its real sandbox against the local test instance
/// (`scripts/teamserver-instance.sh`; run with `sh scripts/teamserver-integration.sh`): the
/// sign-in, the REST calls and the WebSocket all work with Landlock and seccomp on. Skips,
/// loudly, without the instance's env file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the local Mattermost (scripts/teamserver-integration.sh)"]
async fn the_mattermost_host_works_in_its_sandbox_against_the_local_instance() {
    use futures::StreamExt;
    let Some(path) = std::env::var_os("WHINCHAT_TEAMSERVER_ENV") else {
        eprintln!("SKIPPED: no Mattermost test instance (WHINCHAT_TEAMSERVER_ENV is not set)");
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let var = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .unwrap_or_else(|| panic!("{k} in the env file"))
            .to_string()
    };
    let ca = whinchat_tls::pem_to_der(&std::fs::read(var("WHINCHAT_TEAMSERVER_CA")).unwrap())
        .expect("the instance's CA");
    let mut options = std::collections::BTreeMap::new();
    options.insert(option::SERVER.to_string(), var("WHINCHAT_TEAMSERVER_URL"));
    whinchat_tls::netconf::NetConf {
        extra_roots: vec![ca],
        ..Default::default()
    }
    .to_options(&mut options);

    let scratch = Scratch::new("sbx-teamserver-real");
    let f = isolated("teamserver", &scratch);
    let b = f.create_with("real", &options).unwrap();
    running(&f, "real").await;
    let report = f.sandbox_report("real").unwrap();
    if sandbox_possible() {
        assert!(report.fs_rules && report.hardened, "{report:?}");
    }
    let acc = b
        .sign_in_with_password(
            &var("WHINCHAT_TEAMSERVER_ALICE_USER"),
            &var("WHINCHAT_TEAMSERVER_ALICE_PASSWORD"),
            AccountKind::Personal,
        )
        .await
        .unwrap();
    let list = b.conversations(&acc.id, 50).await.unwrap();
    assert!(list.iter().any(|c| c.title == "General Talk"), "{list:?}");
    let mut events = b.events(&acc.id).await.unwrap();
    let up = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(e) = events.next().await {
            if matches!(e, Event::Connection(ConnectionState::Connected)) {
                return true;
            }
        }
        false
    })
    .await;
    assert_eq!(up, Ok(true), "the WebSocket did not connect in the sandbox");
}
