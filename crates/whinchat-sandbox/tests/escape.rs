//! Escape attempts. `sandbox-probe` puts a profile on itself and then tries
//! one thing; every test asserts that the sandbox stopped it, and, where it
//! can, that the same attempt works without the sandbox (so the denial is the
//! sandbox's doing and not a missing file or a missing privilege).
//!
//! Without Landlock or seccomp the tests print `SKIPPED` and return; with
//! `WHINCHAT_REQUIRE_SANDBOX=1` (CI) a missing sandbox fails them instead.

#![cfg(target_os = "linux")]

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const PROBE: &str = env!("CARGO_BIN_EXE_sandbox-probe");
const SIGSYS: i32 = libc::SIGSYS;

/// True when the machine can enforce what a test needs (Landlock ABI at
/// least `abi`, seccomp); otherwise says so loudly.
fn can(test: &str, abi: u32) -> bool {
    let have = whinchat_sandbox::landlock_abi();
    let seccomp = whinchat_sandbox::seccomp_available();
    if have >= abi && seccomp {
        return true;
    }
    let msg = format!(
        "{test}: needs Landlock ABI {abi} and seccomp; this system has ABI {have} and seccomp {seccomp}"
    );
    assert!(
        std::env::var_os("WHINCHAT_REQUIRE_SANDBOX").is_none(),
        "{msg} (WHINCHAT_REQUIRE_SANDBOX is set)"
    );
    eprintln!("SKIPPED {msg}");
    false
}

/// One probe run's home: `home/.ssh/id_test`, `xdg/...`, `outside/`.
struct World {
    root: PathBuf,
    /// Extra environment for the probe.
    bus: Option<String>,
    /// The profile the probe serves (`mine`, or empty for the first account).
    profile: String,
    /// The backend whose host profile is applied.
    backend: &'static str,
    /// The one-shot listing of profiles instead of a serving host.
    list_profiles: bool,
}

/// The longest socket name a world binds (`other.sock`) and the largest pid (`pid_max`).
const LONGEST_SOCKET: &str = "other.sock";
const LONGEST_PID: &str = "4194304";

/// Where a world lives: the build's scratch folder, unless the unix sockets in it would not
/// fit the 107 bytes of `sun_path` (a deep build folder such as an AUR helper's
/// `~/.cache/paru/clone/whinchat/src/...`); then the temp dir.
fn world_base(target_tmp: &Path, name: &str) -> PathBuf {
    let socket = |base: &Path| {
        base.join(format!("escape-{name}-{LONGEST_PID}"))
            .join(LONGEST_SOCKET)
            .as_os_str()
            .len()
    };
    if socket(target_tmp) <= 107 {
        target_tmp.to_path_buf()
    } else {
        std::env::temp_dir()
    }
}

#[test]
fn a_deep_build_folder_still_leaves_room_for_the_sockets() {
    let deep = PathBuf::from(format!(
        "/home/{}/.cache/paru/clone/whinchat/src/whinchat-0.1.0-alpha.1/target/tmp",
        "u".repeat(20)
    ));
    let base = world_base(&deep, "plugin-landlock");
    assert_eq!(base, std::env::temp_dir());
    let short = Path::new("/tmp/t");
    assert_eq!(world_base(short, "plugin-landlock"), short);
}

impl World {
    fn new(name: &str) -> Self {
        let root = world_base(Path::new(env!("CARGO_TARGET_TMPDIR")), name)
            .join(format!("escape-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in [
            "home/.ssh",
            "xdg/config",
            "xdg/data",
            "xdg/cache",
            "xdg/state",
            "outside",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("home/.ssh/id_test"), "synthetic key material").unwrap();
        std::fs::write(root.join("outside/secret.txt"), "synthetic secret").unwrap();
        // The folder the sandbox grants (the process starts in it), and the
        // folder of another account right next to it.
        for d in ["config", "data", "cache", "state"] {
            let base = root.join("xdg").join(d).join("whinchat");
            std::fs::create_dir_all(base.join("profiles/mine")).unwrap();
            std::fs::create_dir_all(base.join("profiles/other")).unwrap();
            std::fs::write(
                base.join("profiles/other/secret.txt"),
                "synthetic other account",
            )
            .unwrap();
            std::fs::write(base.join("profiles/mine/own.txt"), "synthetic mine").unwrap();
            std::fs::write(base.join("top.txt"), "synthetic first account").unwrap();
            std::fs::create_dir_all(base.join("topdir")).unwrap();
            std::fs::write(base.join("topdir/x.txt"), "synthetic x").unwrap();
            // The folders of the other backends: each has a profile of the same name
            // and another one, a file of the old layout next to them.
            for backend in ["talk", "matrix", "telegram", "teamserver"] {
                for (p, f, text) in [
                    ("mine", "own.txt", "synthetic mine"),
                    ("other", "secret.txt", "synthetic other account"),
                ] {
                    std::fs::create_dir_all(base.join(backend).join(p)).unwrap();
                    std::fs::write(base.join(backend).join(p).join(f), text).unwrap();
                }
                std::fs::write(base.join(backend).join("old-style.json"), "{}").unwrap();
                std::fs::set_permissions(
                    base.join(backend).join("mine"),
                    std::fs::Permissions::from_mode(0o700),
                )
                .unwrap();
            }
            std::fs::create_dir_all(base.join("talk.pre-migration-1/talk")).unwrap();
            std::fs::write(base.join("talk.pre-migration-1/talk/x.json"), "{}").unwrap();
            for p in [&base, &base.join("profiles/mine")] {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        Self {
            root,
            bus: None,
            profile: "mine".into(),
            backend: "corp",
            list_profiles: false,
        }
    }

    fn base(&self) -> PathBuf {
        self.root.join("xdg/data/whinchat")
    }

    /// The folder the host of the profile `mine` is given.
    fn own(&self) -> PathBuf {
        match self.backend {
            "corp" => self.base().join("profiles/mine"),
            other => self.base().join(other).join("mine"),
        }
    }

    fn path(&self, rel: &str) -> String {
        self.root.join(rel).to_str().unwrap().to_string()
    }

    fn run(&self, kind: &str, mode: &str, action: &str, arg: &str, ports: &[u16]) -> Out {
        let x = |d: &str| self.root.join("xdg").join(d);
        let bus = self
            .bus
            .clone()
            .unwrap_or_else(|| format!("unix:path={}", self.path("no-bus")));
        let out = Command::new(PROBE)
            .args([kind, mode, action, arg])
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", x("config"))
            .env("XDG_DATA_HOME", x("data"))
            .env("XDG_CACHE_HOME", x("cache"))
            .env("XDG_STATE_HOME", x("state"))
            .env("DBUS_SESSION_BUS_ADDRESS", bus)
            .env("PROBE_PROFILE", &self.profile)
            .env("PROBE_BACKEND", self.backend)
            .envs(self.list_profiles.then_some(("PROBE_LIST_PROFILES", "1")))
            .env("PROBE_PARENT", std::process::id().to_string())
            .env(
                "PROBE_PORTS",
                ports
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            )
            .current_dir(self.own())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        Out {
            code: out.status.code(),
            signal: out.status.signal(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// The probe under the host profile with the sandbox on.
    fn host(&self, action: &str, arg: &str) -> Out {
        self.run("host", "enforce", action, arg, &[])
    }

    /// The same attempt without any sandbox: the control.
    fn control(&self, action: &str, arg: &str) -> Out {
        self.run("host", "off", action, arg, &[])
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[derive(Debug)]
struct Out {
    code: Option<i32>,
    signal: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Out {
    fn applied(&self) {
        assert!(
            self.stdout.contains("APPLIED"),
            "the sandbox was not applied: {self:?}"
        );
        assert!(!self.stdout.contains("DEVELOPER OVERRIDE"), "{self:?}");
    }

    fn allowed(&self) {
        assert!(self.stdout.contains("ALLOWED"), "{self:?}");
        assert_eq!(self.code, Some(0), "{self:?}");
    }

    /// The call worked, or failed because the file is not on this machine (not the sandbox).
    fn allowed_or_missing(&self) {
        assert!(
            self.stdout.contains("ALLOWED") || self.stdout.contains("DENIED 2\n"),
            "{self:?}"
        );
    }

    /// The call failed with `errno` (not killed).
    fn denied(&self, errno: i32) {
        self.applied();
        assert!(
            self.stdout.contains(&format!("DENIED {errno}\n")),
            "expected DENIED {errno}: {self:?}"
        );
        assert_eq!(self.signal, None, "{self:?}");
    }

    /// The process was killed by the filter (`SIGSYS`).
    fn killed(&self) {
        self.applied();
        assert_eq!(self.signal, Some(SIGSYS), "{self:?}");
        assert!(!self.stdout.contains("ALLOWED"), "{self:?}");
    }
}

#[test]
fn files_outside_the_allowlist_cannot_be_read() {
    if !can("files_outside_the_allowlist_cannot_be_read", 1) {
        return;
    }
    let w = World::new("read");
    let key = w.path("home/.ssh/id_test");
    let secret = w.path("outside/secret.txt");
    for target in [
        key.as_str(),
        "/etc/passwd",
        "/etc/shadow",
        secret.as_str(),
        "/proc/1/environ",
    ] {
        let r = w.host("read", target);
        assert!(r.stdout.contains("DENIED"), "{target} was readable: {r:?}");
        assert_eq!(r.signal, None);
    }
    // The same reads work without the sandbox (what exists can be read).
    w.control("read", &key).allowed();
    w.control("read", "/etc/passwd").allowed();
    w.control("list", &w.path("home")).allowed();
    // Directories cannot be listed either.
    w.host("list", &w.path("home")).denied(libc::EACCES);
    w.host("list", &w.path("home/.ssh")).denied(libc::EACCES);
    w.host("list", "/").denied(libc::EACCES);
    // What it may read: its own folders and the system files it needs.
    std::fs::write(w.own().join("note.txt"), "mine").unwrap();
    w.host("read", w.own().join("note.txt").to_str().unwrap())
        .allowed();
    w.host("read", "/etc/hosts").allowed();
    w.host("list", "/usr/lib").allowed();
}

#[test]
fn nothing_can_be_written_outside_the_data_dir() {
    if !can("nothing_can_be_written_outside_the_data_dir", 1) {
        return;
    }
    let w = World::new("write");
    for target in [
        w.path("outside/new.txt"),
        w.path("home/.ssh/authorized_keys"),
        w.path("outside/secret.txt"),
        w.path("xdg/data/other.txt"),
        w.path("xdg/config/other.txt"),
        w.path("xdg/data/whinchat/new-top-level.txt"),
        w.path("xdg/data/whinchat/profiles/other/new.txt"),
        w.path("xdg/data/whinchat/profiles/other/secret.txt"),
        "/etc/whinchat-probe".to_string(),
        "/usr/whinchat-probe".to_string(),
    ] {
        w.host("write", &target).denied(libc::EACCES);
    }
    w.host("mkdir", &w.path("outside/dir")).denied(libc::EACCES);
    assert!(!w.root.join("outside/new.txt").exists());
    assert_eq!(
        std::fs::read_to_string(w.root.join("outside/secret.txt")).unwrap(),
        "synthetic secret"
    );
    w.control("write", &w.path("outside/new.txt")).allowed();
    // Its own folders: every one of them.
    for d in ["config", "data", "cache", "state"] {
        let p = w
            .root
            .join("xdg")
            .join(d)
            .join("whinchat/profiles/mine/ok.txt");
        w.host("write", p.to_str().unwrap()).allowed();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "synthetic");
    }
    w.host("mkdir", w.own().join("sub").to_str().unwrap())
        .allowed();
    w.host("write", "/dev/null").allowed();
}

fn listener() -> (std::net::TcpListener, u16) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    (l, port)
}

#[test]
fn tcp_connects_only_to_the_allowed_ports() {
    if !can("tcp_connects_only_to_the_allowed_ports", 4) {
        return;
    }
    let w = World::new("tcp");
    let (_a, allowed) = listener();
    // A listener on another port: the refusal is not "connection refused".
    let (_b, denied) = listener();
    let r = w.run(
        "host",
        "enforce",
        "connect",
        &format!("127.0.0.1:{allowed}"),
        &[allowed],
    );
    r.applied();
    r.allowed();
    w.run(
        "host",
        "enforce",
        "connect",
        &format!("127.0.0.1:{denied}"),
        &[allowed],
    )
    .denied(libc::EACCES);
    // The control reaches the same listener.
    w.run(
        "host",
        "off",
        "connect",
        &format!("127.0.0.1:{denied}"),
        &[allowed],
    )
    .allowed();
    // No listening of its own either.
    w.run("host", "enforce", "listen", "127.0.0.1:0", &[allowed])
        .denied(libc::EACCES);
    w.run("host", "off", "listen", "127.0.0.1:0", &[allowed])
        .allowed();
}

#[test]
fn the_decoder_has_no_network_and_no_files() {
    if !can("the_decoder_has_no_network_and_no_files", 1) {
        return;
    }
    let w = World::new("decoder");
    let d = |action: &str, arg: &str| w.run("decoder", "enforce", action, arg, &[]);
    // Not even a socket: the filter ends the process.
    for spec in ["2:1", "1:1", "10:2", "16:3:0", "17:3"] {
        d("socket", spec).killed();
    }
    // Not even a file: opening one is no call the filter knows.
    for t in [
        "/etc/passwd",
        "/etc/hosts",
        "/proc/self/maps",
        "/dev/null",
        "/dev/urandom",
    ] {
        d("read", t).killed();
    }
    d("write", &w.path("outside/x")).killed();
    d("list", w.root.to_str().unwrap()).killed();
    // Landlock alone (the same rules, the host's call list) refuses them too:
    // two layers, either one is enough.
    let l = |action: &str, arg: &str| w.run("decoder-landlock", "enforce", action, arg, &[]);
    for t in [
        "/etc/passwd",
        "/etc/hosts",
        "/proc/self/maps",
        "/dev/null",
        "/dev/urandom",
        "/",
    ] {
        l("read", t).denied(libc::EACCES);
    }
    l("write", &w.path("outside/x")).denied(libc::EACCES);
    l("list", w.root.to_str().unwrap()).denied(libc::EACCES);
    if whinchat_sandbox::landlock_abi() >= 4 {
        let (_srv, port) = listener();
        l("connect", &format!("127.0.0.1:{port}")).denied(libc::EACCES);
        l("listen", "127.0.0.1:0").denied(libc::EACCES);
    }
    if whinchat_sandbox::landlock_abi() >= 9 {
        let sock = w.root.join("s.sock");
        let _l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        l("unix-connect", sock.to_str().unwrap()).denied(libc::EACCES);
    }
    // And no way to get either back.
    d("exec", "/bin/sh").killed();
    d("fork", "").killed();
    d("unshare-user", "").killed();
    let st = l("state", "");
    assert!(st.stdout.contains("dumpable=0 core=0/0"), "{st:?}");
    // It still computes and exits.
    assert_eq!(st.code, Some(0), "{st:?}");
}

#[test]
fn a_shell_cannot_be_started_and_nothing_forks() {
    if !can("a_shell_cannot_be_started_and_nothing_forks", 1) {
        return;
    }
    let w = World::new("exec");
    for sh in ["/bin/sh", "/usr/bin/sh"] {
        if !Path::new(sh).exists() {
            continue;
        }
        w.host("exec", sh).killed();
        // Without the sandbox it starts (and exits 0).
        let c = w.control("exec", sh);
        assert_eq!((c.code, c.signal), (Some(0), None), "{c:?}");
    }
    // A fork bomb cannot start: the first fork already ends the process.
    w.host("fork", "").killed();
    let c = w.control("fork", "");
    assert_eq!(c.signal, None, "{c:?}");
}

#[test]
fn dangerous_system_calls_end_the_process() {
    if !can("dangerous_system_calls_end_the_process", 1) {
        return;
    }
    let w = World::new("syscalls");
    let outside = w.path("outside");
    for (action, arg) in [
        ("ptrace-parent", ""),
        ("mount", outside.as_str()),
        ("io_uring", ""),
        ("bpf", ""),
        ("keyctl", ""),
        ("personality", ""),
        ("process_vm_readv", ""),
        ("userfaultfd", ""),
        ("kexec_load", ""),
        ("unshare-user", ""),
        ("raise-nofile", ""),
    ] {
        w.host(action, arg).killed();
        // Without the sandbox the same call is only refused by the kernel
        // (permissions), so it is the filter that stops it here.
        let c = w.control(action, arg);
        assert_eq!(c.signal, None, "{action}: {c:?}");
    }
}

#[test]
fn only_stream_and_datagram_sockets_of_the_known_families() {
    if !can("only_stream_and_datagram_sockets_of_the_known_families", 1) {
        return;
    }
    let w = World::new("sockets");
    // AF_PACKET, AF_VSOCK, AF_BLUETOOTH, AF_KEY: killed. Netlink only for
    // the route protocol (the resolver's interface query), not netfilter or
    // the generic family.
    for family in [17, 40, 31, 15] {
        w.host("socket", &format!("{family}:3")).killed();
    }
    w.host("socket", "16:3:12").killed();
    w.host("socket", "16:3:16").killed();
    // The control: the kernel itself refuses a raw packet socket.
    let c = w.control("socket", "17:3");
    assert_eq!(c.signal, None, "{c:?}");
    // Allowed: TCP, UDP, IPv6.
    for spec in ["2:1", "2:2", "10:1", "16:3:0"] {
        w.host("socket", spec).allowed();
    }
    // Unix sockets: Landlock names their paths from ABI 9; before it the
    // filter refuses them all (a_host_cannot_reach_the_session_bus).
    if whinchat_sandbox::landlock_abi() >= 9 {
        w.host("socket", "1:1").allowed();
    } else {
        w.host("socket", "1:1").denied(libc::EACCES);
    }
}

#[test]
fn the_supervisor_and_its_files_are_out_of_reach() {
    if !can("the_supervisor_and_its_files_are_out_of_reach", 1) {
        return;
    }
    let w = World::new("parent");
    // A descriptor of this (the parent) process: a file we hold open.
    let held = std::fs::File::open(w.root.join("outside/secret.txt")).unwrap();
    let fd = std::os::fd::AsRawFd::as_raw_fd(&held).to_string();
    w.host("open-parent-fd", &fd).denied(libc::EACCES);
    w.control("open-parent-fd", &fd).allowed();
    w.host("open-parent-mem", "").denied(libc::EACCES);
    w.host("open-parent-environ", "").denied(libc::EACCES);
    // Its own state is readable (/proc/self is on the list).
    let s = w.host("read", "/proc/self/status");
    s.allowed();
}

/// `tgkill` names the process it signals; without a filter on its first
/// argument it reaches any process of the user on kernels before Landlock ABI 6.
#[test]
fn the_filter_alone_keeps_tgkill_inside_the_process() {
    if !can("the_filter_alone_keeps_tgkill_inside_the_process", 1) {
        return;
    }
    let w = World::new("tgkill");
    w.host("kill-parent", "").killed();
    w.host("tgkill-self", "").allowed();
}

/// Where Landlock cannot name unix socket paths (before ABI 9) the filter
/// refuses the sockets itself. It must install without killing the process:
/// the filters go in one after the other, and the last list does not allow
/// `seccomp`.
#[test]
fn the_filter_alone_closes_unix_sockets_and_keeps_the_rest() {
    if !can("the_filter_alone_closes_unix_sockets_and_keeps_the_rest", 1) {
        return;
    }
    let w = World::new("seccomp-only");
    let sock = w.root.join("any.sock");
    let _l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let probe = |action: &str, arg: &str| w.run("seccomp-only", "enforce", action, arg, &[]);
    probe("socket", &format!("{}:1", libc::AF_UNIX)).denied(libc::EACCES);
    probe("unix-connect", sock.to_str().unwrap()).denied(libc::EACCES);
    probe("socket", &format!("{}:1", libc::AF_INET)).allowed();
    probe("tgkill-self", "").allowed();
}

#[test]
fn signals_and_abstract_sockets_of_other_processes_are_out_of_reach() {
    if !can(
        "signals_and_abstract_sockets_of_other_processes_are_out_of_reach",
        6,
    ) {
        return;
    }
    let w = World::new("scope");
    // A signal to the parent (a permission check, signal 0): the filter ends
    // the process before the kernel is asked (Landlock's signal scope, ABI 6,
    // is the second line). To itself it is fine.
    w.host("kill-parent", "").killed();
    w.control("kill-parent", "").allowed();
    w.host("tgkill-self", "").allowed();
    // An abstract unix socket that this process listens on.
    use std::os::linux::net::SocketAddrExt as _;
    let name = format!("whinchat-sandbox-test-{}", std::process::id());
    let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
    let _l = std::os::unix::net::UnixListener::bind_addr(&addr).unwrap();
    // Before ABI 9 the filter refuses the socket itself (EACCES); from ABI 9 the scope does (EPERM).
    let refused = if whinchat_sandbox::landlock_abi() >= 9 {
        libc::EPERM
    } else {
        libc::EACCES
    };
    w.host("abstract-connect", &name).denied(refused);
    w.control("abstract-connect", &name).allowed();
}

#[test]
fn a_host_cannot_reach_the_session_bus() {
    if !can("a_host_cannot_reach_the_session_bus", 9) {
        return;
    }
    let mut w = World::new("unix");
    let bus = w.root.join("bus");
    let other = w.root.join("other.sock");
    let _bus = std::os::unix::net::UnixListener::bind(&bus).unwrap();
    let _other = std::os::unix::net::UnixListener::bind(&other).unwrap();
    // The environment names the bus, as a desktop session does; the profile
    // ignores it. Control: without the sandbox the socket works.
    w.bus = Some(format!("unix:path={},guid=00", bus.display()));
    w.host("unix-connect", bus.to_str().unwrap())
        .denied(libc::EACCES);
    w.control("unix-connect", bus.to_str().unwrap()).allowed();
    // Nor does any other socket work.
    w.host("unix-connect", other.to_str().unwrap())
        .denied(libc::EACCES);
    w.control("unix-connect", other.to_str().unwrap()).allowed();
}

#[test]
fn no_core_dump_and_not_dumpable() {
    if !can("no_core_dump_and_not_dumpable", 1) {
        return;
    }
    let w = World::new("core");
    let s = w.host("state", "");
    assert!(
        s.stdout
            .contains("STATE dumpable=0 core=0/0 nofile=4096 nnp=1"),
        "{s:?}"
    );
    for action in ["abort", "segfault"] {
        let r = w.host(action, "");
        r.applied();
        assert!(
            matches!(r.signal, Some(libc::SIGABRT | libc::SIGSEGV)),
            "{action}: {r:?}"
        );
        let cores: Vec<_> = std::fs::read_dir(w.own())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("core"))
            .collect();
        assert!(cores.is_empty(), "{action}: core file written: {cores:?}");
        assert!(!r.stderr.contains("core dumped"));
    }
}

#[test]
fn name_lookups_work_inside_the_sandbox() {
    if !can("name_lookups_work_inside_the_sandbox", 1) {
        return;
    }
    let w = World::new("dns");
    // /etc/hosts and nsswitch.conf: the library's lookup path stays usable.
    w.host("resolve", "localhost:443").allowed();
    // A name that does not exist is an error from the resolver, not a kill.
    let r = w.host("resolve", "nothing.example.invalid:443");
    r.applied();
    assert_eq!(r.signal, None, "{r:?}");
    assert!(r.stdout.contains("DENIED"), "{r:?}");
    let mut sink = std::io::sink();
    let _ = writeln!(sink);
}

/// The data folders of the XDG bases the host is given, as paths below the world.
fn data(rel: &str) -> String {
    format!("xdg/data/whinchat/{rel}")
}

#[test]
fn an_account_cannot_reach_the_folders_of_the_others() {
    if !can("an_account_cannot_reach_the_folders_of_the_others", 1) {
        return;
    }
    let mut w = World::new("accounts");
    let root = w.root.clone();
    let p = move |rel: &str| root.join(data(rel)).to_str().unwrap().to_string();
    // The control: without the sandbox all of it is readable.
    w.control("read", &p("profiles/other/secret.txt")).allowed();
    w.control("read", &p("talk/other/secret.txt")).allowed();

    // A host of every backend that has a folder per profile, and the corporate
    // backend's named account: its own folder, nothing of a sibling profile of the
    // same backend, nothing of another backend (also under the same profile name).
    for (backend, own_rel) in [
        ("corp", "profiles"),
        ("talk", "talk"),
        ("matrix", "matrix"),
        ("telegram", "telegram"),
        ("teamserver", "teamserver"),
    ] {
        w.backend = backend;
        w.profile = "mine".into();
        // Its own.
        w.host("read", &p(&format!("{own_rel}/mine/own.txt")))
            .allowed();
        w.host("write", &p(&format!("{own_rel}/mine/new.txt")))
            .allowed();
        w.host("mkdir", &p(&format!("{own_rel}/mine/sub")))
            .allowed();
        // A sibling profile of the same backend: read, write, create, list.
        let sibling = format!("{own_rel}/other");
        w.host("read", &p(&format!("{sibling}/secret.txt")))
            .denied(libc::EACCES);
        w.host("write", &p(&format!("{sibling}/secret.txt")))
            .denied(libc::EACCES);
        w.host("write", &p(&format!("{sibling}/new.txt")))
            .denied(libc::EACCES);
        w.host("list", &p(&sibling)).denied(libc::EACCES);
        // The folder that holds the profiles: no listing, no new entry, no old-layout
        // file (the shared sign-in files of every profile were in it).
        w.host("list", &p(own_rel)).denied(libc::EACCES);
        w.host("write", &p(&format!("{own_rel}/new-profile.json")))
            .denied(libc::EACCES);
        if backend != "corp" {
            w.host("read", &p(&format!("{own_rel}/old-style.json")))
                .denied(libc::EACCES);
        }
        // Every other backend's folders, and the corporate accounts', also those
        // with the very name this host's profile has.
        for (other_backend, other_rel) in [
            ("corp", "profiles"),
            ("talk", "talk"),
            ("matrix", "matrix"),
            ("telegram", "telegram"),
            ("teamserver", "teamserver"),
        ] {
            if other_backend == backend {
                continue;
            }
            for f in ["mine/own.txt", "other/secret.txt"] {
                w.host("read", &p(&format!("{other_rel}/{f}")))
                    .denied(libc::EACCES);
            }
            w.host("write", &p(&format!("{other_rel}/mine/new.txt")))
                .denied(libc::EACCES);
        }
        // The first account's top-level files and the copies of an old layout.
        w.host("read", &p("top.txt")).denied(libc::EACCES);
        w.host("write", &p("top.txt")).denied(libc::EACCES);
        w.host("read", &p("talk.pre-migration-1/talk/x.json"))
            .denied(libc::EACCES);
        w.host("list", &p("profiles")).denied(libc::EACCES);
    }

    // The first account (corporate backend only): its own existing entries, not the
    // base folder, and none of the other backends' or accounts' folders.
    w.backend = "corp";
    w.profile = String::new();
    w.host("read", &p("top.txt")).allowed();
    w.host("write", &p("top.txt")).allowed();
    w.host("read", &p("topdir/x.txt")).allowed();
    w.host("write", &p("topdir/y.txt")).allowed();
    for rel in [
        "profiles/other/secret.txt",
        "talk/other/secret.txt",
        "matrix/other/secret.txt",
        "telegram/other/secret.txt",
        "talk/old-style.json",
        "talk.pre-migration-1/talk/x.json",
    ] {
        w.host("read", &p(rel)).denied(libc::EACCES);
        w.host("write", &p(rel)).denied(libc::EACCES);
    }
    for rel in [
        "profiles/other",
        "profiles",
        "talk",
        "matrix",
        "telegram",
        "teamserver",
    ] {
        w.host("list", &p(rel)).denied(libc::EACCES);
    }
    // A new top-level entry would need rights on the base folder, which holds
    // the others: refused (the supervisor can list such entries explicitly).
    w.host("write", &p("new-top-level.txt"))
        .denied(libc::EACCES);

    // The backends without a first account get nothing for an empty profile name
    // (this is not a way to ask for the base folder).
    for backend in ["talk", "matrix", "telegram", "teamserver"] {
        w.backend = backend;
        for rel in ["top.txt", "topdir/x.txt", "talk/other/secret.txt"] {
            w.host("read", &p(rel)).denied(libc::EACCES);
        }
    }

    // The one-shot listing of profiles: the names in the folder that holds them,
    // no content of a profile, no write.
    w.list_profiles = true;
    for (backend, own_rel) in [
        ("corp", "profiles"),
        ("talk", "talk"),
        ("matrix", "matrix"),
        ("telegram", "telegram"),
        ("teamserver", "teamserver"),
    ] {
        w.backend = backend;
        w.host("list", &p(own_rel)).allowed();
        w.host("read", &p(&format!("{own_rel}/other/secret.txt")))
            .denied(libc::EACCES);
        if backend != "corp" {
            w.host("read", &p(&format!("{own_rel}/old-style.json")))
                .denied(libc::EACCES);
        }
        w.host("write", &p(&format!("{own_rel}/new.json")))
            .denied(libc::EACCES);
        w.host("write", &p("top.txt")).denied(libc::EACCES);
        // Names only: a Landlock rule covers what is below the folder, so the names
        // of the entries inside a profile's folder can be listed, never read.
        w.host("write", &p(&format!("{own_rel}/other/new.txt")))
            .denied(libc::EACCES);
    }
    // The other folders are listable by no one.
    w.backend = "talk";
    w.host("list", &p("matrix")).denied(libc::EACCES);
    w.host("list", &p("profiles")).denied(libc::EACCES);
    assert_eq!(
        std::fs::read_to_string(w.root.join(data("profiles/other/secret.txt"))).unwrap(),
        "synthetic other account"
    );
    assert_eq!(
        std::fs::read_to_string(w.root.join(data("talk/other/secret.txt"))).unwrap(),
        "synthetic other account"
    );
}

/// A small library below `/usr` or `/lib` that the loader finds, with a function of
/// the type `char *(void)`: the stand-in for `libtdjson` (which is loaded after the
/// sandbox is applied and cannot be used in a test).
fn system_library() -> Option<(String, &'static str)> {
    const CANDIDATES: &[(&str, &str)] = &[
        ("/usr/lib/libz.so.1", "zlibVersion"),
        ("/usr/lib64/libz.so.1", "zlibVersion"),
        ("/usr/lib/x86_64-linux-gnu/libz.so.1", "zlibVersion"),
        ("/lib/x86_64-linux-gnu/libz.so.1", "zlibVersion"),
        ("/usr/lib/aarch64-linux-gnu/libz.so.1", "zlibVersion"),
    ];
    CANDIDATES
        .iter()
        .find(|(p, _)| Path::new(p).is_file())
        .map(|(p, f)| ((*p).to_string(), *f))
}

/// The Telegram host loads `TDLib` with `dlopen` after the filter is on. The system call
/// list of the common host profile must carry the loader (open, map with execute,
/// protect, close) and a call into the library; and a library that cannot be loaded
/// (missing, or outside the read-only places) is an error, never the end of the host.
#[test]
fn the_telegram_host_can_dlopen_a_library_below_the_system_folders() {
    if !can(
        "the_telegram_host_can_dlopen_a_library_below_the_system_folders",
        1,
    ) {
        return;
    }
    let Some((path, symbol)) = system_library() else {
        eprintln!("SKIPPED no libz below /usr or /lib to stand in for libtdjson");
        return;
    };
    let mut w = World::new("dlopen");
    w.backend = "telegram";
    let run = |w: &World, mode: &str, name: &str, symbol: &str| {
        let x = |d: &str| w.root.join("xdg").join(d);
        let out = Command::new(PROBE)
            .args(["host", mode, "dlopen", name])
            .env_clear()
            .env("HOME", w.root.join("home"))
            .env("XDG_CONFIG_HOME", x("config"))
            .env("XDG_DATA_HOME", x("data"))
            .env("XDG_CACHE_HOME", x("cache"))
            .env("XDG_STATE_HOME", x("state"))
            .env("PROBE_PROFILE", &w.profile)
            .env("PROBE_BACKEND", w.backend)
            .env("PROBE_SYMBOL", symbol)
            .current_dir(w.own())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        Out {
            code: out.status.code(),
            signal: out.status.signal(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    };
    // The control: without the sandbox the library loads and answers.
    let c = run(&w, "off", &path, symbol);
    assert!(c.stdout.contains("CALLED true"), "{c:?}");
    // By absolute path (`WHINCHAT_TDJSON`), and by name through the loader's cache.
    for name in [
        path.as_str(),
        Path::new(&path).file_name().unwrap().to_str().unwrap(),
    ] {
        let r = run(&w, "enforce", name, symbol);
        r.applied();
        assert_eq!(r.signal, None, "killed while loading {name}: {r:?}");
        assert!(r.stdout.contains("LOADED"), "{name}: {r:?}");
        assert!(r.stdout.contains("CALLED true"), "{name}: {r:?}");
    }
    // A library that is not there: an error the backend reports as `Unsupported`.
    let r = run(&w, "enforce", "libwhinchat-no-such-library.so", symbol);
    r.applied();
    assert_eq!(r.signal, None, "{r:?}");
    assert!(r.stdout.contains("NOT-LOADED"), "{r:?}");
    // A library outside the read-only places is not readable: not loaded, host alive.
    let copy = w.path("outside/libcopy.so");
    std::fs::copy(&path, &copy).unwrap();
    let r = run(&w, "enforce", &copy, symbol);
    r.applied();
    assert_eq!(r.signal, None, "{r:?}");
    assert!(r.stdout.contains("NOT-LOADED"), "{r:?}");
    assert!(run(&w, "off", &copy, symbol).stdout.contains("CALLED true"));
}

/// The plugin host: the sandbox of the process that compiles and runs untrusted
/// WebAssembly. It computes, makes code (a JIT), handles its own traps and runs
/// one timer thread; it has no file, no socket and no way to start a process.
#[test]
fn the_plugin_host_has_no_network_no_files_and_no_processes() {
    if !can(
        "the_plugin_host_has_no_network_no_files_and_no_processes",
        1,
    ) {
        return;
    }
    let w = World::new("plugin");
    let p = |action: &str, arg: &str| w.run("plugin", "enforce", action, arg, &[]);
    // Not even a socket (any family): the filter ends the process.
    for spec in ["2:1", "2:2", "1:1", "10:1", "16:3:0", "17:3"] {
        p("socket", spec).killed();
    }
    // Nothing is connected to, listened on or resolved.
    let (_srv, port) = listener();
    p("connect", &format!("127.0.0.1:{port}")).killed();
    p("listen", "127.0.0.1:0").killed();
    p("resolve", "plugin.example.invalid:443").killed();
    p("unix-connect", &w.path("no-bus")).killed();
    // Not even a file: opening one is no call the filter knows.
    for t in [
        "/etc/passwd",
        "/proc/self/maps",
        "/dev/null",
        "/dev/urandom",
        "/proc/self/environ",
    ] {
        p("read", t).killed();
    }
    p("read", &w.path("home/.ssh/id_test")).killed();
    p("write", &w.path("outside/x")).killed();
    p("mkdir", &w.path("outside/d")).killed();
    p("list", w.root.to_str().unwrap()).killed();
    // No program, no new process, no fork bomb.
    for sh in ["/bin/sh", "/usr/bin/sh"] {
        if Path::new(sh).exists() {
            p("exec", sh).killed();
        }
    }
    p("fork", "").killed();
    p("fork-bomb", "").killed();
    p("unshare-user", "").killed();
    // The supervisor and its files stay out of reach.
    p("ptrace-parent", "").killed();
    p("kill-parent", "").killed();
    p("open-parent-mem", "").killed();
    p("open-parent-environ", "").killed();
    // Dangerous calls and limits that cannot be raised.
    let outside = w.path("outside");
    for (action, arg) in [
        ("mount", outside.as_str()),
        ("io_uring", ""),
        ("bpf", ""),
        ("keyctl", ""),
        ("personality", ""),
        ("process_vm_readv", ""),
        ("userfaultfd", ""),
        ("kexec_load", ""),
        ("raise-nofile", ""),
    ] {
        p(action, arg).killed();
    }
    // The control: without the sandbox the same file and network attempts work.
    let c = |action: &str, arg: &str| w.run("plugin", "off", action, arg, &[]);
    c("read", "/etc/hostname").allowed_or_missing();
    c("connect", &format!("127.0.0.1:{port}")).allowed();
}

#[test]
fn the_plugin_host_keeps_what_a_wasm_engine_needs() {
    if !can("the_plugin_host_keeps_what_a_wasm_engine_needs", 1) {
        return;
    }
    let w = World::new("plugin-jit");
    let p = |action: &str, arg: &str| w.run("plugin", "enforce", action, arg, &[]);
    // Executable memory for generated code, a timer thread, a signal handler for
    // traps, and allocation below the cap.
    p("jit", "").allowed();
    p("thread", "").allowed();
    p("alloc", "1048576").allowed();
    // The handler runs and exits 0 (a fault the process handles itself is not a kill).
    let t = p("trap-handler", "");
    t.applied();
    assert_eq!((t.code, t.signal), (Some(0), None), "{t:?}");
    // Allocation beyond the address-space cap fails inside the process instead of
    // taking the machine (the allocator aborts: a signal, not a success).
    let big = p("alloc", &(8u64 << 30).to_string());
    big.applied();
    assert!(
        big.signal.is_some() || !big.stdout.contains("ALLOWED"),
        "{big:?}"
    );
    let st = p("state", "");
    assert!(
        st.stdout.contains("dumpable=0 core=0/0") && st.stdout.contains("nofile=16"),
        "{st:?}"
    );
    assert!(st.stdout.contains("nnp=1"), "{st:?}");
}

#[test]
fn the_media_process_can_map_memory_but_never_executable_memory() {
    if !can(
        "the_media_process_can_map_memory_but_never_executable_memory",
        1,
    ) {
        return;
    }
    let w = World::new("media-wx");
    let m = |action: &str, arg: &str| w.run("media", "enforce", action, arg, &[]);
    // Memory for buffers is fine (also beyond the allocator's mmap threshold).
    m("alloc", "1048576").allowed();
    m("alloc", "67108864").allowed();
    // Executable memory is not: neither made executable afterwards nor mapped so at once.
    m("jit", "").killed();
    m("mmap-exec", "").killed();
    // Without the sandbox both work: it is the filter that stops them.
    for action in ["jit", "mmap-exec"] {
        let c = w.run("media", "off", action, "", &[]);
        assert!(c.stdout.contains("ALLOWED"), "{action}: {c:?}");
    }
}

#[test]
fn the_plugin_hosts_landlock_rules_alone_refuse_files_and_network() {
    if !can(
        "the_plugin_hosts_landlock_rules_alone_refuse_files_and_network",
        1,
    ) {
        return;
    }
    let w = World::new("plugin-landlock");
    let l = |action: &str, arg: &str| w.run("plugin-landlock", "enforce", action, arg, &[]);
    for t in [
        "/etc/passwd",
        "/proc/self/maps",
        "/dev/null",
        "/",
        "/usr/lib",
    ] {
        l("read", t).denied(libc::EACCES);
    }
    l("read", &w.path("home/.ssh/id_test")).denied(libc::EACCES);
    l("write", &w.path("outside/x")).denied(libc::EACCES);
    l("list", w.root.to_str().unwrap()).denied(libc::EACCES);
    if whinchat_sandbox::landlock_abi() >= 4 {
        let (_srv, port) = listener();
        l("connect", &format!("127.0.0.1:{port}")).denied(libc::EACCES);
        l("listen", "127.0.0.1:0").denied(libc::EACCES);
    }
}
