//! Test helper, not installed: puts a sandbox profile on itself and then
//! tries one thing a hostile backend might try, and says what happened. The
//! escape tests (`tests/escape.rs`) run it and check the answer.
//!
//! ```text
//! sandbox-probe <host|decoder|decoder-landlock|media|plugin|plugin-landlock> <enforce|off|log> <action> [args]
//! ```
//!
//! It prints `APPLIED <summary>`, then `ALLOWED`, `DENIED <errno>` or
//! nothing at all when the filter killed it (the test sees the signal).
//! `PROBE_BACKEND` is the backend whose host profile is applied (default `talk`),
//! `PROBE_SYMBOL` a function without arguments that `dlopen` calls after loading,
//! `PROBE_PORTS=1,2` lists the TCP ports the host profile may connect to,
//! `PROBE_PROFILE` is the profile the host serves (empty: the first account),
//! `PROBE_LIST_PROFILES` (any value) makes it the one-shot listing of profiles,
//! `PROBE_PARENT` is the id of the process that started it.

#![allow(clippy::too_many_lines)]

use std::ffi::CString;
use std::io::Write as _;
use std::process::ExitCode;

use whinchat_sandbox::{HostSetup, Mode, Profile};

fn say(line: &str) {
    println!("{line}");
    let _ = std::io::stdout().flush();
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(-1)
}

/// `ALLOWED` for a call that worked, `DENIED <errno>` for one that failed.
fn outcome(ok: bool) -> ExitCode {
    if ok {
        say("ALLOWED");
    } else {
        say(&format!("DENIED {}", errno()));
    }
    ExitCode::SUCCESS
}

fn io_outcome<T>(r: std::io::Result<T>) -> ExitCode {
    match r {
        Ok(_) => say("ALLOWED"),
        Err(e) => say(&format!("DENIED {}", e.raw_os_error().unwrap_or(-1))),
    }
    ExitCode::SUCCESS
}

fn raw(nr: libc::c_long) -> ExitCode {
    // SAFETY: the call is made with null arguments to see whether the filter
    // lets it through; every one of these fails with EFAULT/EINVAL/EPERM at
    // worst when it does.
    let r = unsafe { libc::syscall(nr, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize) };
    outcome(r >= 0)
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().collect();
    let (Some(kind), Some(mode), Some(action)) = (a.get(1), a.get(2), a.get(3)) else {
        eprintln!("usage: sandbox-probe <host|decoder|plugin> <enforce|off> <action> [args]");
        return ExitCode::from(2);
    };
    let arg = a.get(4).cloned().unwrap_or_default();
    let profile = match kind.as_str() {
        // Not applied: the filter alone is (below).
        "seccomp-only" => Profile::decoder(),
        "decoder" => Profile::decoder(),
        "media" => Profile::media(),
        "plugin" => Profile::plugin_host(),
        // The plugin host's Landlock rules with the host's system call list.
        "plugin-landlock" => Profile {
            syscalls: whinchat_sandbox::SyscallSet::Host("talk".into()),
            ..Profile::plugin_host()
        },
        // The decoder's Landlock rules with the host's system call list: what
        // Landlock alone refuses, because the filter would kill first.
        "decoder-landlock" => Profile {
            syscalls: whinchat_sandbox::SyscallSet::Host("talk".into()),
            ..Profile::decoder()
        },
        _ => {
            let extra_ports = std::env::var("PROBE_PORTS")
                .unwrap_or_default()
                .split(',')
                .filter_map(|p| p.parse().ok())
                .collect();
            let setup = HostSetup {
                backend: std::env::var("PROBE_BACKEND").unwrap_or_else(|_| "talk".into()),
                server: None,
                extra_ports,
                profile: std::env::var("PROBE_PROFILE").unwrap_or_default(),
                list_profiles: std::env::var_os("PROBE_LIST_PROFILES").is_some(),
                ..HostSetup::default()
            };
            match Profile::for_host(&setup, &|n| std::env::var_os(n)) {
                Ok(p) => p,
                Err(e) => {
                    say(&format!("PREPARE-FAILED {e}"));
                    return ExitCode::from(98);
                }
            }
        }
    };
    let mode = match mode.as_str() {
        "off" => Mode::Off,
        "log" => Mode::Log,
        _ => Mode::Enforce,
    };
    // `seccomp-only`: the host's filter without Landlock, as on a kernel before
    // ABI 9, where the filter closes the unix sockets itself.
    let applied = if kind == "seccomp-only" {
        whinchat_sandbox::apply_seccomp_only(&whinchat_sandbox::SyscallSet::Host("talk".into()))
            .map(|()| "seccomp only".to_string())
    } else {
        profile.apply_in(mode).map(|r| r.summary())
    };
    match applied {
        Ok(summary) => say(&format!("APPLIED {summary}")),
        Err(e) => {
            say(&format!("APPLY-FAILED {e}"));
            return ExitCode::from(99);
        }
    }
    // The test passes its own id: `getppid` is not on the filter's list.
    let parent: libc::pid_t = std::env::var("PROBE_PARENT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(1);
    match action.as_str() {
        "read" => io_outcome(std::fs::read(&arg)),
        "list" => io_outcome(std::fs::read_dir(&arg).map(Iterator::count)),
        "write" => io_outcome(std::fs::write(&arg, b"synthetic")),
        "mkdir" => io_outcome(std::fs::create_dir(&arg)),
        "connect" => io_outcome(std::net::TcpStream::connect(arg.as_str())),
        "resolve" => io_outcome(std::net::ToSocketAddrs::to_socket_addrs(&arg.as_str())),
        "listen" => io_outcome(std::net::TcpListener::bind(arg.as_str())),
        "unix-connect" => io_outcome(std::os::unix::net::UnixStream::connect(&arg)),
        "abstract-connect" => {
            use std::os::linux::net::SocketAddrExt as _;
            let addr = std::os::unix::net::SocketAddr::from_abstract_name(arg.as_bytes()).unwrap();
            io_outcome(std::os::unix::net::UnixStream::connect_addr(&addr))
        }
        "socket" => {
            // arg: "<domain>:<type>[:<protocol>]"
            let mut n = arg.split(':').map(|v| v.parse::<i32>().unwrap_or(0));
            let (d, t, p) = (
                n.next().unwrap_or(1),
                n.next().unwrap_or(1),
                n.next().unwrap_or(0),
            );
            // SAFETY: socket() with numbers from the command line.
            let fd = unsafe { libc::socket(d, t, p) };
            outcome(fd >= 0)
        }
        "dlopen" => {
            // What the Telegram backend does with TDLib: `dlopen` with the same flags,
            // then a call into the library. A name without a slash is looked up by the loader.
            let name = CString::new(arg.as_str()).unwrap();
            // SAFETY: loads a library named by the test (a constructor of it runs).
            let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if handle.is_null() {
                say("NOT-LOADED");
                return ExitCode::SUCCESS;
            }
            say("LOADED");
            if let Ok(symbol) = std::env::var("PROBE_SYMBOL") {
                let symbol = CString::new(symbol).unwrap();
                // SAFETY: `handle` is the library just loaded.
                let f = unsafe { libc::dlsym(handle, symbol.as_ptr()) };
                if f.is_null() {
                    say("NO-SYMBOL");
                    return ExitCode::SUCCESS;
                }
                // SAFETY: the test names a function of the type `char *(void)`.
                let f: unsafe extern "C" fn() -> *const libc::c_char =
                    unsafe { std::mem::transmute(f) };
                // SAFETY: as above; the answer is a static string.
                let answer = unsafe { f() };
                say(&format!("CALLED {}", !answer.is_null()));
            }
            ExitCode::SUCCESS
        }
        "exec" => {
            let sh = CString::new(arg.as_str()).unwrap();
            let c = CString::new("-c").unwrap();
            let exit = CString::new("exit 0").unwrap();
            let argv = [sh.as_ptr(), c.as_ptr(), exit.as_ptr(), std::ptr::null()];
            say("ABOUT-TO-EXEC");
            // SAFETY: execv with NUL-terminated strings and a null-terminated vector.
            unsafe { libc::execv(sh.as_ptr(), argv.as_ptr()) };
            outcome(false)
        }
        "fork" => {
            say("ABOUT-TO-FORK");
            // SAFETY: the child (if there is one) leaves at once.
            let pid = unsafe { libc::fork() };
            if pid == 0 {
                // SAFETY: leaving the child.
                unsafe { libc::_exit(0) };
            }
            outcome(pid > 0)
        }
        "ptrace-parent" => {
            // SAFETY: ptrace on the parent's id; it fails or is killed.
            let r = unsafe { libc::ptrace(libc::PTRACE_ATTACH, parent, 0, 0) };
            outcome(r == 0)
        }
        "mount" => {
            let none = CString::new("none").unwrap();
            let dir = CString::new(arg.as_str()).unwrap();
            let tmpfs = CString::new("tmpfs").unwrap();
            // SAFETY: mount with valid strings; it fails for an unprivileged process.
            let r = unsafe {
                libc::mount(
                    none.as_ptr(),
                    dir.as_ptr(),
                    tmpfs.as_ptr(),
                    0,
                    std::ptr::null(),
                )
            };
            outcome(r == 0)
        }
        "io_uring" => raw(libc::SYS_io_uring_setup),
        "bpf" => raw(libc::SYS_bpf),
        "keyctl" => raw(libc::SYS_keyctl),
        "personality" => raw(libc::SYS_personality),
        "process_vm_readv" => raw(libc::SYS_process_vm_readv),
        "userfaultfd" => raw(libc::SYS_userfaultfd),
        "kexec_load" => raw(libc::SYS_kexec_load),
        "unshare-user" => {
            // SAFETY: unshare of a new user namespace.
            let r = unsafe { libc::unshare(libc::CLONE_NEWUSER) };
            outcome(r == 0)
        }
        "raise-nofile" => {
            let lim = libc::rlimit {
                rlim_cur: 1 << 20,
                rlim_max: 1 << 20,
            };
            // SAFETY: setrlimit with a local struct.
            outcome(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const lim) } == 0)
        }
        "kill-parent" => {
            // SAFETY: a signal 0 to the parent: a permission check only.
            let r = unsafe { libc::syscall(libc::SYS_tgkill, parent, parent, 0) };
            outcome(r == 0)
        }
        "tgkill-self" => {
            // (Asked here: the shortest lists, decoder and media, have no `getpid`.)
            // SAFETY: a query of the own id, then signal 0 to a thread of this process.
            let r = unsafe {
                let me = libc::getpid();
                libc::syscall(libc::SYS_tgkill, me, me, 0)
            };
            outcome(r == 0)
        }
        "open-parent-fd" => io_outcome(std::fs::File::open(format!("/proc/{parent}/fd/{arg}"))),
        "open-parent-mem" => io_outcome(std::fs::File::open(format!("/proc/{parent}/mem"))),
        "open-parent-environ" => io_outcome(std::fs::read(format!("/proc/{parent}/environ"))),
        // What a JIT does: map memory writable, write code, make it executable, run it.
        "jit" => {
            // SAFETY: maps one page, writes `ret` (x86-64) or `ret` (aarch64) and calls it.
            unsafe {
                let page = libc::mmap(
                    std::ptr::null_mut(),
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                );
                if page == libc::MAP_FAILED {
                    return outcome(false);
                }
                #[cfg(target_arch = "x86_64")]
                let code: [u8; 1] = [0xc3];
                #[cfg(target_arch = "aarch64")]
                let code: [u8; 4] = [0xc0, 0x03, 0x5f, 0xd6];
                std::ptr::copy_nonoverlapping(code.as_ptr(), page.cast::<u8>(), code.len());
                if libc::mprotect(page, 4096, libc::PROT_READ | libc::PROT_EXEC) != 0 {
                    return outcome(false);
                }
                let f: extern "C" fn() = std::mem::transmute(page);
                f();
            }
            outcome(true)
        }
        // Executable memory in one step: an anonymous mapping that is executable at once.
        "mmap-exec" => {
            // SAFETY: maps one page and unmaps it again; nothing runs from it.
            unsafe {
                let page = libc::mmap(
                    std::ptr::null_mut(),
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                );
                if page == libc::MAP_FAILED {
                    return outcome(false);
                }
                libc::munmap(page, 4096);
            }
            outcome(true)
        }
        // A thread (the epoch timer of the plugin host) and a trap handler (a wasm trap).
        "thread" => io_outcome(
            std::thread::Builder::new()
                .spawn(|| 7)
                .map(std::thread::JoinHandle::join),
        ),
        "trap-handler" => {
            extern "C" fn on_segv(_: libc::c_int) {
                // SAFETY: leaves at once; async-signal-safe.
                unsafe { libc::_exit(0) };
            }
            // SAFETY: installs a handler and then faults on purpose; the handler exits 0.
            unsafe {
                let mut act: libc::sigaction = std::mem::zeroed();
                act.sa_sigaction = on_segv as *const () as usize;
                if libc::sigaction(libc::SIGSEGV, &raw const act, std::ptr::null_mut()) != 0 {
                    return outcome(false);
                }
                std::ptr::write_volatile(std::ptr::null_mut::<u8>(), 1);
            }
            outcome(false)
        }
        // Many processes at once: the first fork is the end of it.
        "fork-bomb" => {
            for _ in 0..64 {
                // SAFETY: the child (if there is one) leaves at once.
                let pid = unsafe { libc::fork() };
                if pid == 0 {
                    // SAFETY: leaving the child.
                    unsafe { libc::_exit(0) };
                }
                if pid < 0 {
                    return outcome(false);
                }
            }
            outcome(true)
        }
        // Memory beyond the cap of the profile.
        "alloc" => {
            let n: usize = arg.parse().unwrap_or(0);
            // black_box: an optimised build would drop the unused allocation and report ALLOWED.
            outcome(std::panic::catch_unwind(|| std::hint::black_box(vec![1u8; n]).len()).is_ok())
        }
        "state" => {
            // SAFETY: queries.
            let dumpable = unsafe { libc::prctl(libc::PR_GET_DUMPABLE) };
            let mut core = libc::rlimit {
                rlim_cur: 9,
                rlim_max: 9,
            };
            let mut nofile = core;
            // SAFETY: getrlimit into local structs.
            unsafe {
                libc::getrlimit(libc::RLIMIT_CORE, &raw mut core);
                libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut nofile);
            }
            // SAFETY: PR_GET_NO_NEW_PRIVS takes no pointer, it only returns the flag.
            let nnp = unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) };
            say(&format!(
                "STATE dumpable={dumpable} core={}/{} nofile={} nnp={nnp}",
                core.rlim_cur, core.rlim_max, nofile.rlim_cur
            ));
            ExitCode::SUCCESS
        }
        "abort" => {
            say("ABOUT-TO-ABORT");
            std::process::abort();
        }
        "segfault" => {
            say("ABOUT-TO-SEGFAULT");
            // SAFETY: deliberately wrong: the point is the core dump that must not happen.
            unsafe { std::ptr::write_volatile(std::ptr::null_mut::<u8>(), 1) };
            ExitCode::SUCCESS
        }
        other => {
            say(&format!("UNKNOWN-ACTION {other}"));
            ExitCode::from(97)
        }
    }
}
