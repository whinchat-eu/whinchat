//! Developer tool: runs a command under ptrace and lists the system calls (and
//! the arguments that matter for a filter) that it and its threads make after
//! the sandbox announced itself (`WHINCHAT_SANDBOX=log`, see `TRACE_MARK`).
//! The output derives the allow-lists in `src/syscalls.rs`.
//!
//! ```text
//! WHINCHAT_SANDBOX=log cargo run -p whinchat-sandbox --example syscall-trace -- <command> [args]
//! ```
//!
//! Lines on stdout: `<number> <arg0> <arg1>` (distinct), numbers as in
//! `asm/unistd_64.h`. x86-64 only; it is no part of any build of the app.

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn main() {
    use std::collections::{BTreeSet, HashMap};
    use std::ffi::CString;

    let args: Vec<CString> = std::env::args()
        .skip(1)
        .map(|a| CString::new(a).unwrap())
        .collect();
    assert!(!args.is_empty(), "usage: syscall-trace <command> [args]");
    // `TRACE_ALL=1`: record every process (for code that does not call apply).
    let trace_all = std::env::var_os("TRACE_ALL").is_some();
    const MARK: u64 = 0x5748_4348;
    // SAFETY: fork/exec/ptrace plumbing; the child only calls async-signal-safe functions.
    unsafe {
        let child = libc::fork();
        if child == 0 {
            libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0);
            libc::raise(libc::SIGSTOP);
            let mut argv: Vec<*const libc::c_char> = args.iter().map(|a| a.as_ptr()).collect();
            argv.push(std::ptr::null());
            libc::execvp(argv[0], argv.as_ptr());
            libc::_exit(127);
        }
        let mut status = 0;
        libc::waitpid(child, &raw mut status, 0);
        let opts = libc::PTRACE_O_TRACESYSGOOD
            | libc::PTRACE_O_TRACECLONE
            | libc::PTRACE_O_TRACEFORK
            | libc::PTRACE_O_TRACEVFORK
            | libc::PTRACE_O_TRACEEXEC
            | libc::PTRACE_O_EXITKILL;
        libc::ptrace(libc::PTRACE_SETOPTIONS, child, 0, opts);
        libc::ptrace(libc::PTRACE_SYSCALL, child, 0, 0);
        let mut in_call: HashMap<i32, bool> = HashMap::new();
        // Only processes that announced their filter are recorded (a test
        // binary that starts hosts is traced as well, and it does not announce).
        let mut recording: std::collections::HashSet<i32> = std::collections::HashSet::new();
        let mut tgids: HashMap<i32, i32> = HashMap::new();
        let tgid_of = |tid: i32, cache: &mut HashMap<i32, i32>| -> i32 {
            *cache.entry(tid).or_insert_with(|| {
                std::fs::read_to_string(format!("/proc/{tid}/status"))
                    .ok()
                    .and_then(|t| {
                        t.lines()
                            .find_map(|l| l.strip_prefix("Tgid:")?.trim().parse().ok())
                    })
                    .unwrap_or(tid)
            })
        };
        let mut seen: BTreeSet<(u64, u64, u64)> = BTreeSet::new();
        let mut alive = 1;
        while alive > 0 {
            let tid = libc::waitpid(-1, &raw mut status, libc::__WALL);
            if tid < 0 {
                break;
            }
            if libc::WIFEXITED(status) || libc::WIFSIGNALED(status) {
                alive -= 1;
                in_call.remove(&tid);
                tgids.remove(&tid);
                continue;
            }
            let sig = libc::WSTOPSIG(status);
            let event = status >> 16;
            let mut inject = 0;
            if sig == (libc::SIGTRAP | 0x80) {
                let entering = !in_call.get(&tid).copied().unwrap_or(false);
                in_call.insert(tid, entering);
                if entering {
                    let mut r: libc::user_regs_struct = std::mem::zeroed();
                    libc::ptrace(libc::PTRACE_GETREGS, tid, 0, &raw mut r);
                    let nr = r.orig_rax;
                    let tgid = tgid_of(tid, &mut tgids);
                    if nr == libc::SYS_write as u64 && r.rdi == MARK {
                        recording.insert(tgid);
                    } else if trace_all || recording.contains(&tgid) {
                        // Arguments that a filter can restrict.
                        let key = match nr as i64 {
                            libc::SYS_socket => (nr, r.rdi, r.rsi & 0xf),
                            libc::SYS_clone => (nr, r.rdi, 0),
                            libc::SYS_prctl => (nr, r.rdi, 0),
                            libc::SYS_ioctl | libc::SYS_fcntl => (nr, r.rsi, 0),
                            libc::SYS_setsockopt | libc::SYS_getsockopt => (nr, r.rsi, r.rdx),
                            libc::SYS_madvise => (nr, r.rdx, 0),
                            _ => (nr, 0, 0),
                        };
                        seen.insert(key);
                    }
                }
            } else if event != 0 {
                // fork/clone/exec events: the new task is attached by itself.
                if event == libc::PTRACE_EVENT_CLONE
                    || event == libc::PTRACE_EVENT_FORK
                    || event == libc::PTRACE_EVENT_VFORK
                {
                    alive += 1;
                }
            } else if sig != libc::SIGTRAP && sig != libc::SIGSTOP {
                inject = sig;
            }
            libc::ptrace(libc::PTRACE_SYSCALL, tid, 0, inject);
        }
        // `*` marks a call that the profile (`TRACE_BACKEND`: a backend id or
        // `decoder` or `plugin`) does not allow.
        let which = std::env::var("TRACE_BACKEND").unwrap_or_else(|_| "talk".into());
        let set = if which == "decoder" {
            whinchat_sandbox::SyscallSet::Decoder
        } else if which == "plugin" {
            whinchat_sandbox::SyscallSet::PluginHost
        } else {
            whinchat_sandbox::SyscallSet::Host(which)
        };
        let host = whinchat_sandbox::syscalls::allowed(&set);
        for (nr, a, b) in seen {
            let mark = if host.contains(&(nr as i64)) {
                ""
            } else {
                " *"
            };
            println!("{nr} {a} {b}{mark}");
        }
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn main() {
    eprintln!("syscall-trace: x86-64 Linux only");
}
