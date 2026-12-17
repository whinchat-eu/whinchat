//! The secret path of a sandboxed host, for real: a private D-Bus session with
//! `gnome-keyring-daemon` as Secret Service (never the user's own) on the
//! interface's side, and a child process that puts the talk host's sandbox on
//! itself and then stores, reads and deletes a throw-away secret through the
//! secret broker (`whinchat_ipc::secrets`), the only way a host gets at the
//! keyring. The child has no session bus: before the sandbox it can connect to
//! the bus socket (control), inside it cannot. It also asks for keys of other
//! accounts and gets refused. Skips with a message when `dbus-daemon`,
//! `gnome-keyring-daemon` or the sandbox is missing.
//!
//! `harness = false`: the child must be a plain process with no test threads.

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("SKIPPED keyring test: Linux only");
}

#[cfg(target_os = "linux")]
fn main() {
    if std::env::args().any(|a| a == "--child") {
        std::process::exit(linux::child());
    }
    linux::parent();
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::Write as _;
    use std::os::fd::AsRawFd as _;
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use whinchat_ipc::secrets::{Broker, BrokerClient};
    use whinchat_keyring::DirectStore;
    use whinchat_protocol::secrets::{SecretErrorKind, SecretStore as _, SecretValue};

    /// The key of the host's own account (`talk` backend, profile `sbx`).
    const MY_KEY: &str = "talk:sbx";
    /// The key of another account of the same backend.
    const OTHER_KEY: &str = "talk:sbx-other";

    fn have(tool: &str) -> bool {
        std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()))
    }

    struct Kill(Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub fn parent() {
        if whinchat_sandbox::landlock_abi() < 1 || !whinchat_sandbox::seccomp_available() {
            assert!(
                std::env::var_os("WHINCHAT_REQUIRE_SANDBOX").is_none(),
                "no sandbox here, but WHINCHAT_REQUIRE_SANDBOX is set"
            );
            println!("SKIPPED keyring test: no Landlock or seccomp on this system");
            return;
        }
        for tool in ["dbus-daemon", "gnome-keyring-daemon"] {
            if !have(tool) {
                println!("SKIPPED keyring test: {tool} is not installed");
                return;
            }
        }
        // A short path: unix socket paths are limited to about 100 bytes.
        let root: PathBuf =
            std::env::temp_dir().join(format!("whinchat-kr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let run = root.join("run");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let bus = run.join("bus");
        let conf = root.join("bus.conf");
        std::fs::write(
            &conf,
            format!(
                "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \
                 \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\
                 <busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>\
                 <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
                 <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
                bus.display()
            ),
        )
        .unwrap();
        let address = format!("unix:path={}", bus.display());
        let daemon = Kill(
            Command::new("dbus-daemon")
                .arg(format!("--config-file={}", conf.display()))
                .arg("--nofork")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        wait_for(&bus);
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        // An empty password creates and unlocks the default keyring.
        let mut gk = Command::new("gnome-keyring-daemon")
            .args(["--unlock", "--components=secrets", "--foreground"])
            .env("DBUS_SESSION_BUS_ADDRESS", &address)
            .env("XDG_DATA_HOME", &data)
            .env("XDG_RUNTIME_DIR", &run)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        gk.stdin.take().unwrap().write_all(b"\n").unwrap();
        let _gk = Kill(gk);

        // The interface's side: the direct keyring on the private bus, behind the
        // broker for the account `sbx` of the talk backend.
        // SAFETY: the only thread so far; the process has not started another.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &address) };
        let store = wait_for_keyring();
        // Another account's secret, planted directly: the host must not reach it.
        store
            .set(OTHER_KEY, &SecretValue::new("synthetic-other-account"))
            .unwrap();
        let (mine, theirs) = UnixStream::pair().unwrap();
        let broker = Broker::new(store.clone(), "talk", "sbx");
        let served = whinchat_ipc::secrets::spawn(mine, broker).unwrap();

        // The child: its own folders are the only paths it has, and the bus
        // address is not in its environment (the path is only for the control).
        let own = |d: &str| {
            let p = root.join("xdg").join(d);
            std::fs::create_dir_all(&p).unwrap();
            p
        };
        let mode = std::env::var("KEYRING_MODE").unwrap_or_else(|_| "enforce".into());
        let fd = theirs.as_raw_fd();
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.arg("--child")
            .arg(format!("--secret-fd={fd}"))
            .env_clear()
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", own("config"))
            .env("XDG_DATA_HOME", own("data"))
            .env("XDG_CACHE_HOME", own("cache"))
            .env("XDG_STATE_HOME", own("state"))
            .env("XDG_RUNTIME_DIR", &run)
            .env("KEYRING_TEST_BUS", &bus)
            .env("KEYRING_MODE", mode);
        // SAFETY: only `fcntl` runs in the child between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let out = cmd.output().unwrap();
        drop(theirs);
        let _ = served.join();
        // What the child did not touch is still there; what it made is gone.
        let still = store.get(OTHER_KEY).unwrap();
        let gone = store.get(MY_KEY).unwrap();
        let _ = store.delete(OTHER_KEY);
        drop(daemon);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            out.status.success() && stdout.contains("KEYRING-OK"),
            "status {:?}\nstdout: {stdout}\nstderr: {stderr}",
            out.status
        );
        assert!(stdout.contains("seccomp Kill"), "{stdout}");
        assert_eq!(
            still.as_ref().map(SecretValue::expose),
            Some("synthetic-other-account"),
            "the other account's secret changed"
        );
        assert!(
            gone.is_none(),
            "the host's throw-away secret is still there"
        );
        println!(
            "secret round trip through the broker inside the sandbox: ok ({})",
            stdout.lines().next().unwrap_or("")
        );
    }

    /// The direct keyring on the private bus, once the daemon owns its name.
    fn wait_for_keyring() -> Arc<DirectStore> {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            // A store that failed to open stays closed: a new one each time.
            let store = Arc::new(DirectStore::new());
            if store.available()
                && store
                    .set("sbx-probe", &SecretValue::new("synthetic-probe"))
                    .is_ok()
            {
                let _ = store.delete("sbx-probe");
                return store;
            }
            assert!(Instant::now() < end, "the private keyring did not start");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn wait_for(path: &Path) {
        let end = Instant::now() + Duration::from_secs(10);
        while !path.exists() {
            assert!(Instant::now() < end, "{} did not appear", path.display());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Runs inside the sandbox. The secret is made up and goes to the private
    /// keyring only; the entry is removed at the end.
    pub fn child() -> i32 {
        let fd: i32 = std::env::args()
            .find_map(|a| a.strip_prefix("--secret-fd=").and_then(|n| n.parse().ok()))
            .expect("--secret-fd");
        // SAFETY: first thing in the process; no thread exists yet.
        unsafe { whinchat_sandbox::close_inherited_fds_except(&[fd]) };
        let bus = std::env::var("KEYRING_TEST_BUS").expect("KEYRING_TEST_BUS");
        // Control: without the sandbox the bus socket can be reached.
        if UnixStream::connect(&bus).is_err() {
            println!("CONTROL-FAILED the bus is not reachable even without the sandbox");
            return 2;
        }
        let setup = whinchat_sandbox::HostSetup {
            backend: "talk".into(),
            profile: "sbx".into(),
            ..whinchat_sandbox::HostSetup::default()
        };
        let profile =
            whinchat_sandbox::Profile::for_host(&setup, &|n| std::env::var_os(n)).unwrap();
        let mode = match std::env::var("KEYRING_MODE").as_deref() {
            Ok("log") => whinchat_sandbox::Mode::Log,
            _ => whinchat_sandbox::Mode::Enforce,
        };
        match profile.apply_in(mode) {
            Ok(r) => println!("{}", r.summary()),
            Err(e) => {
                println!("APPLY-FAILED {e}");
                return 3;
            }
        }
        // Inside: no connection to the session bus (Landlock, or, before ABI 9,
        // no unix socket at all).
        if mode == whinchat_sandbox::Mode::Enforce {
            match UnixStream::connect(&bus) {
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {}
                other => {
                    println!("BUS-REACHABLE {:?}", other.map(|_| ()));
                    return 4;
                }
            }
        }
        // SAFETY: the parent gave this process the descriptor for this purpose.
        let stream = unsafe { whinchat_ipc::fd::stream_from_inherited_fd(fd) }.unwrap();
        let client = BrokerClient::new(stream);
        if !client.available() {
            println!("NO-KEYRING");
            return 5;
        }
        let secret = format!("throwaway-secret-{}", std::process::id());
        if let Err(e) = client.set(MY_KEY, &SecretValue::new(&secret)) {
            println!("SET-FAILED {e}");
            return 6;
        }
        match client.get(MY_KEY) {
            Ok(Some(v)) if v.expose() == secret => {}
            other => {
                println!("GET-FAILED {}", other.is_ok());
                return 7;
            }
        }
        // Other accounts' and other apps' keys are refused, and not changed.
        for key in [OTHER_KEY, "matrix:sbx", "cache:x", "teams-tokens", "talk:"] {
            let denied = |e: Result<_, whinchat_protocol::secrets::SecretError>| matches!(e, Err(e) if e.kind == SecretErrorKind::Denied);
            if !denied(client.get(key).map(|_| ()))
                || !denied(client.set(key, &SecretValue::new("x")))
                || !denied(client.delete(key))
            {
                println!("NOT-DENIED {key}");
                return 8;
            }
        }
        if let Err(e) = client.delete(MY_KEY) {
            println!("DELETE-FAILED {e}");
            return 9;
        }
        if !matches!(client.get(MY_KEY), Ok(None)) {
            println!("STILL-THERE");
            return 10;
        }
        println!("KEYRING-OK");
        0
    }
}
