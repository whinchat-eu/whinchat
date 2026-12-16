//! The keyring path of a sandboxed host, for real: a private D-Bus session
//! with `gnome-keyring-daemon` as Secret Service (never the user's own), and
//! a child process that puts the talk host's sandbox on itself and then stores,
//! reads and deletes a throw-away secret through the same client the backends
//! use. Skips with a message when `dbus-daemon`, `gnome-keyring-daemon` or the
//! sandbox is missing.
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
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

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

        // The child: its own folders and the bus are the only paths it has.
        let own = |d: &str| {
            let p = root.join("xdg").join(d);
            std::fs::create_dir_all(&p).unwrap();
            p
        };
        let mode = std::env::var("KEYRING_MODE").unwrap_or_else(|_| "enforce".into());
        let out = Command::new(std::env::current_exe().unwrap())
            .arg("--child")
            .env_clear()
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", own("config"))
            .env("XDG_DATA_HOME", own("data"))
            .env("XDG_CACHE_HOME", own("cache"))
            .env("XDG_STATE_HOME", own("state"))
            .env("XDG_RUNTIME_DIR", &run)
            .env("DBUS_SESSION_BUS_ADDRESS", &address)
            .env("KEYRING_MODE", mode)
            .output()
            .unwrap();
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
        println!(
            "keyring round trip inside the sandbox: ok ({})",
            stdout.lines().next().unwrap_or("")
        );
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
        let setup = whinchat_sandbox::HostSetup {
            backend: "talk".into(),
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
        // The daemon needs a moment to own its name on the bus.
        let end = Instant::now() + Duration::from_secs(15);
        let store = loop {
            match dbus_secret_service_keyring_store::Store::new() {
                Ok(s) => break s,
                Err(_) if Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => {
                    println!("NO-STORE {e}");
                    return 4;
                }
            }
        };
        keyring_core::set_default_store(store);
        let name = format!("talk:sbx-throwaway-{}", std::process::id());
        let secret = format!("throwaway-secret-{}", std::process::id());
        let entry = keyring_core::Entry::new("whinchat-sandbox-test", &name).unwrap();
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            match entry.set_password(&secret) {
                Ok(()) => break,
                Err(e) if Instant::now() < end => {
                    let _ = e;
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => {
                    println!("SET-FAILED {e}");
                    return 5;
                }
            }
        }
        match entry.get_password() {
            Ok(p) if p == secret => {}
            other => {
                println!("GET-FAILED {}", other.is_ok());
                return 6;
            }
        }
        if let Err(e) = entry.delete_credential() {
            println!("DELETE-FAILED {e}");
            return 7;
        }
        if !matches!(entry.get_password(), Err(keyring_core::Error::NoEntry)) {
            println!("STILL-THERE");
            return 8;
        }
        println!("KEYRING-OK");
        0
    }
}
