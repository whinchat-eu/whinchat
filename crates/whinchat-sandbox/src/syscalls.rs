//! The system call allow-lists.
//!
//! Derived with `examples/syscall-trace.rs` (a ptrace tracer, because `strace`
//! is not on every machine) from: the real `whinchat-host` for both backends
//! (start, serve, stop), the mock-server tests of both backends (TLS, HTTP,
//! WebSocket, files, retries), the secret broker's round trip against a private Secret Service
//! (`crates/whinchat-host/tests/keyring.rs`; the traced version still asked D-Bus itself) and a name lookup. The traces list
//! what is needed; the lists below add the sibling calls that another libc or
//! kernel picks for the same job (`open` and `openat`, `stat` and `statx`), so
//! a different distribution does not kill the host. What the host never needs
//! is not on a list and ends the process: `execve`, `fork`, `ptrace`, `mount`,
//! `bpf`, `io_uring_*`, `keyctl`, `personality`, `process_vm_*`,
//! `userfaultfd`, `unshare`, `setns`, `kexec_*`, module and swap calls,
//! `listen`, `accept`, signals to other processes, `setrlimit`, `chroot`,
//! the `set*id` family.

use std::collections::BTreeMap;

use seccompiler::{SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompRule, TargetArch};

use crate::SyscallSet;

type Rules = BTreeMap<i64, Vec<SeccompRule>>;

/// The decoder: it reads one pipe, writes another and computes. Measured with
/// the trace tool on every request type (the list the tracer printed, plus
/// `mremap`, `mprotect` and `madvise`, which the allocator uses for large
/// buffers, and `exit`).
const DECODER: &[i64] = &[
    libc::SYS_read,
    libc::SYS_write,
    libc::SYS_mmap,
    libc::SYS_munmap,
    libc::SYS_mremap,
    libc::SYS_mprotect,
    libc::SYS_madvise,
    libc::SYS_brk,
    libc::SYS_rt_sigprocmask,
    // The Rust runtime removes its alternate signal stack on exit (seen in the Flatpak).
    libc::SYS_sigaltstack,
    libc::SYS_getrandom,
    libc::SYS_exit,
    libc::SYS_exit_group,
];

/// The media process: the decoder's calls plus waiting for its input with a timeout (the
/// engine's timers drive it), reading the clock, and the thread id (the engine's lock and
/// thread-local code ask for it; traced with the real engine in a whole call, which needs no
/// more). Still no socket, no file, no new process.
const MEDIA_EXTRA: &[i64] = &[libc::SYS_ppoll, libc::SYS_clock_gettime, libc::SYS_gettid];

/// `poll` exists on x86-64 only (the C library uses it there instead of `ppoll`).
#[cfg(target_arch = "x86_64")]
const MEDIA_EXTRA_X86: &[i64] = &[libc::SYS_poll];
#[cfg(not(target_arch = "x86_64"))]
const MEDIA_EXTRA_X86: &[i64] = &[];

/// Calls a host needs: memory, threads, time, signals, exit.
const CORE: &[i64] = &[
    libc::SYS_brk,
    libc::SYS_mmap,
    libc::SYS_mprotect,
    libc::SYS_munmap,
    libc::SYS_mremap,
    libc::SYS_madvise,
    libc::SYS_futex,
    libc::SYS_set_robust_list,
    libc::SYS_rseq,
    libc::SYS_set_tid_address,
    libc::SYS_sched_yield,
    libc::SYS_sched_getaffinity,
    libc::SYS_exit,
    libc::SYS_exit_group,
    libc::SYS_gettid,
    libc::SYS_getpid,
    libc::SYS_rt_sigaction,
    libc::SYS_rt_sigprocmask,
    libc::SYS_rt_sigreturn,
    libc::SYS_sigaltstack,
    libc::SYS_clock_gettime,
    libc::SYS_clock_getres,
    libc::SYS_gettimeofday,
    libc::SYS_nanosleep,
    libc::SYS_clock_nanosleep,
    libc::SYS_getrandom,
    libc::SYS_getrlimit,
    libc::SYS_uname,
    libc::SYS_getuid,
    libc::SYS_geteuid,
    libc::SYS_getgid,
    libc::SYS_getegid,
    libc::SYS_read,
    libc::SYS_write,
    libc::SYS_readv,
    libc::SYS_writev,
    libc::SYS_close,
    libc::SYS_fstat,
    libc::SYS_lseek,
    libc::SYS_fcntl,
];

/// What a host needs besides [`CORE`]: files below its folders, descriptors
/// for events and pipes, sockets.
const HOST: &[i64] = &[
    // files
    libc::SYS_openat,
    libc::SYS_newfstatat,
    libc::SYS_statx,
    libc::SYS_getdents64,
    libc::SYS_readlinkat,
    libc::SYS_faccessat,
    libc::SYS_faccessat2,
    libc::SYS_mkdirat,
    libc::SYS_unlinkat,
    libc::SYS_renameat,
    libc::SYS_renameat2,
    libc::SYS_fsync,
    libc::SYS_fdatasync,
    libc::SYS_ftruncate,
    libc::SYS_fchmod,
    libc::SYS_fchmodat,
    libc::SYS_flock,
    libc::SYS_fallocate,
    libc::SYS_utimensat,
    libc::SYS_pread64,
    libc::SYS_pwrite64,
    libc::SYS_getcwd,
    libc::SYS_fstatfs,
    libc::SYS_statfs,
    libc::SYS_umask,
    libc::SYS_dup,
    libc::SYS_dup3,
    libc::SYS_pipe2,
    libc::SYS_close_range,
    // events
    libc::SYS_epoll_create1,
    libc::SYS_epoll_ctl,
    libc::SYS_epoll_pwait,
    libc::SYS_epoll_pwait2,
    libc::SYS_eventfd2,
    libc::SYS_ppoll,
    libc::SYS_pselect6,
    // sockets (the domains are restricted below)
    libc::SYS_connect,
    libc::SYS_getsockname,
    libc::SYS_getpeername,
    libc::SYS_sendto,
    libc::SYS_recvfrom,
    libc::SYS_sendmsg,
    libc::SYS_recvmsg,
    libc::SYS_sendmmsg,
    libc::SYS_recvmmsg,
    libc::SYS_setsockopt,
    libc::SYS_getsockopt,
    libc::SYS_shutdown,
    libc::SYS_getrusage,
    libc::SYS_getgroups,
    // `bind` is for the local ends of datagram and netlink sockets (the
    // resolver); a TCP bind is refused by Landlock, and `listen` and `accept`
    // are not on the list at all.
    libc::SYS_bind,
    // systemd's resolver plugin (nss-resolve) probes extended attributes on
    // its socket; harmless on the files the host may write.
    libc::SYS_fgetxattr,
    libc::SYS_fsetxattr,
];

/// The older call numbers that only x86-64 has (aarch64 has none of them).
#[cfg(target_arch = "x86_64")]
const HOST_LEGACY: &[i64] = &[
    libc::SYS_open,
    libc::SYS_stat,
    libc::SYS_lstat,
    libc::SYS_access,
    libc::SYS_readlink,
    libc::SYS_rename,
    libc::SYS_mkdir,
    libc::SYS_rmdir,
    libc::SYS_unlink,
    libc::SYS_chmod,
    libc::SYS_poll,
    libc::SYS_select,
    libc::SYS_epoll_wait,
    libc::SYS_pipe,
    libc::SYS_dup2,
    libc::SYS_getdents,
    libc::SYS_time,
];

#[cfg(target_arch = "x86_64")]
const ARCH_ONLY: &[i64] = &[libc::SYS_arch_prctl];
#[cfg(not(target_arch = "x86_64"))]
const ARCH_ONLY: &[i64] = &[];
#[cfg(not(target_arch = "x86_64"))]
const HOST_LEGACY: &[i64] = &[];

/// What a backend needs beyond the common host list. Matrix (traced against a
/// local Synapse) takes the common list; Telegram too. The host start and the
/// `dlopen` mechanics are tested under it, but it has not been traced with a
/// real `TDLib` (the library is loaded at run time): see `docs/telegram.md`.
fn host_extras(backend: &str) -> &'static [i64] {
    match backend {
        // Seen only with the Teams backend: its cache handling.
        "corp" => &[
            libc::SYS_readlinkat,
            libc::SYS_utimensat,
            libc::SYS_ftruncate,
        ],
        _ => &[],
    }
}

fn cond(arg: u8, len: SeccompCmpArgLen, op: SeccompCmpOp, value: u64) -> SeccompCondition {
    SeccompCondition::new(arg, len, op, value).expect("a valid argument index")
}

fn when_eq(arg: u8, value: u64) -> SeccompRule {
    SeccompRule::new(vec![cond(
        arg,
        SeccompCmpArgLen::Dword,
        SeccompCmpOp::Eq,
        value,
    )])
    .expect("one condition")
}

/// The allowed values of one argument, as one rule each.
fn any_of(arg: u8, values: &[u64]) -> Vec<SeccompRule> {
    values.iter().map(|v| when_eq(arg, *v)).collect()
}

/// The numbers of the calls a profile lets through (some of them only with
/// the right arguments). For the tracer and the documentation.
#[must_use]
pub fn allowed(set: &SyscallSet) -> Vec<i64> {
    #[cfg(target_arch = "x86_64")]
    let arch = TargetArch::x86_64;
    #[cfg(target_arch = "aarch64")]
    let arch = TargetArch::aarch64;
    rules(set, arch).into_keys().collect()
}

/// Whether the list of `set` names the calls to refuse (the rest is allowed).
pub(crate) fn is_deny_list(set: &SyscallSet) -> bool {
    matches!(set, SyscallSet::Translator | SyscallSet::TranslatorEngine)
}

/// What the translation worker and its engine may not do: reach other processes, other
/// machines, the kernel's extra interfaces, or more privilege. Everything else is allowed
/// (the engine is third-party code); the files and programs it can reach are Landlock's.
fn translator_denied(engine: bool) -> Rules {
    let mut r = Rules::new();
    for nr in [
        libc::SYS_socket,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_listen,
        libc::SYS_accept,
        libc::SYS_accept4,
        libc::SYS_sendto,
        libc::SYS_sendmsg,
        libc::SYS_sendmmsg,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_bpf,
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_personality,
        libc::SYS_userfaultfd,
        libc::SYS_perf_event_open,
        libc::SYS_kexec_load,
        libc::SYS_kexec_file_load,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
        libc::SYS_swapon,
        libc::SYS_swapoff,
        libc::SYS_reboot,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_memfd_create,
        libc::SYS_open_by_handle_at,
        libc::SYS_setuid,
        libc::SYS_setgid,
        libc::SYS_setreuid,
        libc::SYS_setregid,
        libc::SYS_setresuid,
        libc::SYS_setresgid,
        libc::SYS_setgroups,
        libc::SYS_capset,
        libc::SYS_setrlimit,
    ] {
        r.insert(nr, Vec::new());
    }
    if engine {
        for nr in [
            // (The worker's own process start uses a socket pair of the standard library.)
            libc::SYS_socketpair,
            libc::SYS_kill,
            libc::SYS_tkill,
            libc::SYS_tgkill,
            libc::SYS_rt_sigqueueinfo,
            libc::SYS_rt_tgsigqueueinfo,
            libc::SYS_pidfd_open,
            libc::SYS_pidfd_send_signal,
            libc::SYS_pidfd_getfd,
        ] {
            r.insert(nr, Vec::new());
        }
    }
    r
}

pub(crate) fn rules(set: &SyscallSet, _arch: TargetArch) -> Rules {
    match set {
        SyscallSet::Translator => return translator_denied(false),
        SyscallSet::TranslatorEngine => return translator_denied(true),
        _ => {}
    }
    let mut r = Rules::new();
    let mut allow = |list: &[i64]| {
        for nr in list {
            r.insert(*nr, Vec::new());
        }
    };
    if *set == SyscallSet::Decoder {
        allow(DECODER);
        return r;
    }
    if *set == SyscallSet::Media {
        allow(DECODER);
        allow(MEDIA_EXTRA);
        allow(MEDIA_EXTRA_X86);
        // W^X: once the filter is on, no memory becomes executable. The program and its libraries
        // are mapped before; no part of the engine (Opus, DTLS, SRTP) generates code. A library
        // that needs executable memory later must be documented in `docs/sandbox.md`, not let
        // through here. (`pkey_mprotect` is not on the list; `mremap` keeps the protection.)
        let no_exec = || {
            vec![
                SeccompRule::new(vec![cond(
                    2,
                    SeccompCmpArgLen::Dword,
                    SeccompCmpOp::MaskedEq(libc::PROT_EXEC as u64),
                    0,
                )])
                .expect("one condition"),
            ]
        };
        r.insert(libc::SYS_mmap, no_exec());
        r.insert(libc::SYS_mprotect, no_exec());
        return r;
    }
    // The plugin host is CORE without the host's file and socket calls: its
    // pipes are standard input and output, which it holds already.
    allow(CORE);
    allow(ARCH_ONLY);
    if let SyscallSet::Host(backend) = set {
        allow(HOST);
        allow(HOST_LEGACY);
        allow(host_extras(backend));
    }
    // Calls with arguments that matter.
    // tgkill: only to a thread of this process. `kill` is not on the list, but
    // `tgkill(pid, tid, sig)` signals any process of the user; Landlock's
    // signal scope (ABI 6) closes that only on newer kernels.
    r.insert(
        libc::SYS_tgkill,
        vec![when_eq(0, u64::from(std::process::id()))],
    );
    // prctl: the thread name, the name of an anonymous mapping (glibc), and a
    // read of the dumpable flag. Nothing that changes the process.
    r.insert(libc::SYS_prctl, any_of(0, &[15, 16, 3, 39, 0x5356_4d41]));
    // New threads only: `clone` needs CLONE_THREAD, so no fork, no new
    // namespaces. (`clone3` is answered with ENOSYS by a second filter and the
    // C library falls back to `clone`.)
    r.insert(
        libc::SYS_clone,
        vec![
            SeccompRule::new(vec![cond(
                0,
                SeccompCmpArgLen::Qword,
                SeccompCmpOp::MaskedEq(libc::CLONE_THREAD as u64),
                libc::CLONE_THREAD as u64,
            )])
            .expect("one condition"),
        ],
    );
    r.insert(libc::SYS_clone3, Vec::new());
    // Reading limits is fine; setting them is not (the soft address-space cap
    // must stay): `prlimit64` with no new limit (`arg2 == 0`) for this process.
    r.insert(
        libc::SYS_prlimit64,
        vec![
            SeccompRule::new(vec![
                cond(0, SeccompCmpArgLen::Dword, SeccompCmpOp::Eq, 0),
                cond(2, SeccompCmpArgLen::Qword, SeccompCmpOp::Eq, 0),
            ])
            .expect("two conditions"),
        ],
    );
    // ioctl: non-blocking and close-on-exec switches, bytes pending, and the
    // terminal query of the C library.
    r.insert(
        libc::SYS_ioctl,
        any_of(1, &[0x5421, 0x5450, 0x5451, 0x541b, 0x5401]),
    );
    if let SyscallSet::Host(_) = set {
        // Unix sockets (a local resolver; Landlock names the paths) and IP; no raw,
        // packet, bluetooth, vsock or key sockets.
        let mut sockets = any_of(
            0,
            &[
                libc::AF_UNIX as u64,
                libc::AF_INET as u64,
                libc::AF_INET6 as u64,
            ],
        );
        // The C library asks the routing table for the interface list while it
        // resolves names: a netlink socket of the route protocol, nothing else.
        sockets.push(
            SeccompRule::new(vec![
                cond(
                    0,
                    SeccompCmpArgLen::Dword,
                    SeccompCmpOp::Eq,
                    libc::AF_NETLINK as u64,
                ),
                cond(2, SeccompCmpArgLen::Dword, SeccompCmpOp::Eq, 0),
            ])
            .expect("two conditions"),
        );
        r.insert(libc::SYS_socket, sockets);
        r.insert(libc::SYS_socketpair, any_of(0, &[libc::AF_UNIX as u64]));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_decoder_list_has_no_socket_file_or_process_call() {
        let r = rules(&SyscallSet::Decoder, TargetArch::x86_64);
        for nr in [
            libc::SYS_socket,
            libc::SYS_connect,
            libc::SYS_openat,
            libc::SYS_execve,
            libc::SYS_ptrace,
            libc::SYS_mount,
            libc::SYS_unshare,
        ] {
            assert!(!r.contains_key(&nr), "{nr}");
        }
        assert!(r.contains_key(&libc::SYS_read) && r.contains_key(&libc::SYS_write));
    }

    #[test]
    fn the_media_list_is_the_decoders_plus_poll_and_the_clock_and_no_socket() {
        let media = rules(&SyscallSet::Media, TargetArch::x86_64);
        let decoder = rules(&SyscallSet::Decoder, TargetArch::x86_64);
        assert!(decoder.keys().all(|k| media.contains_key(k)));
        assert!(media.contains_key(&libc::SYS_ppoll));
        assert!(media.contains_key(&libc::SYS_clock_gettime));
        assert!(media.len() <= decoder.len() + 4, "{}", media.len());
        for nr in [
            libc::SYS_socket,
            libc::SYS_socketpair,
            libc::SYS_connect,
            libc::SYS_bind,
            libc::SYS_sendto,
            libc::SYS_recvfrom,
            libc::SYS_openat,
            libc::SYS_execve,
            libc::SYS_clone,
            libc::SYS_clone3,
            libc::SYS_ptrace,
        ] {
            assert!(!media.contains_key(&nr), "{nr}");
        }
        // Memory, but never executable memory.
        for nr in [libc::SYS_mmap, libc::SYS_mprotect] {
            assert_eq!(media[&nr].len(), 1, "{nr}");
        }
        assert!(!media.contains_key(&libc::SYS_pkey_mprotect));
    }

    #[test]
    fn the_plugin_host_list_has_no_file_socket_or_process_call_but_what_a_jit_needs() {
        let r = rules(&SyscallSet::PluginHost, TargetArch::x86_64);
        for nr in [
            libc::SYS_socket,
            libc::SYS_socketpair,
            libc::SYS_connect,
            libc::SYS_bind,
            libc::SYS_sendto,
            libc::SYS_openat,
            libc::SYS_open,
            libc::SYS_unlinkat,
            libc::SYS_mkdirat,
            libc::SYS_getdents64,
            libc::SYS_memfd_create,
            libc::SYS_pipe2,
            libc::SYS_dup3,
            libc::SYS_execve,
            libc::SYS_fork,
            libc::SYS_epoll_create1,
        ] {
            assert!(!r.contains_key(&nr), "{nr}");
        }
        for nr in [
            libc::SYS_mmap,
            libc::SYS_mprotect,
            libc::SYS_rt_sigaction,
            libc::SYS_sigaltstack,
            libc::SYS_futex,
            libc::SYS_clone,
            libc::SYS_read,
            libc::SYS_write,
        ] {
            assert!(r.contains_key(&nr), "{nr}");
        }
        // New processes are impossible: `clone` needs CLONE_THREAD.
        assert_eq!(r[&libc::SYS_clone].len(), 1);
        // No more than the common core and its argument-bound calls.
        let host = rules(&SyscallSet::Host("talk".into()), TargetArch::x86_64);
        assert!(r.len() + 40 < host.len(), "{} vs {}", r.len(), host.len());
    }

    #[test]
    fn no_list_has_a_dangerous_call() {
        for set in [
            SyscallSet::Decoder,
            SyscallSet::Media,
            SyscallSet::PluginHost,
            SyscallSet::Host("corp".into()),
            SyscallSet::Host("talk".into()),
            SyscallSet::Host("matrix".into()),
        ] {
            let r = rules(&set, TargetArch::x86_64);
            for nr in [
                libc::SYS_execve,
                libc::SYS_execveat,
                libc::SYS_ptrace,
                libc::SYS_mount,
                libc::SYS_bpf,
                libc::SYS_io_uring_setup,
                libc::SYS_io_uring_enter,
                libc::SYS_keyctl,
                libc::SYS_personality,
                libc::SYS_process_vm_readv,
                libc::SYS_process_vm_writev,
                libc::SYS_userfaultfd,
                libc::SYS_kexec_load,
                libc::SYS_unshare,
                libc::SYS_setns,
                libc::SYS_listen,
                libc::SYS_accept,
                libc::SYS_accept4,
                libc::SYS_setrlimit,
                libc::SYS_kill,
                libc::SYS_chroot,
                libc::SYS_fork,
                libc::SYS_vfork,
                libc::SYS_perf_event_open,
            ] {
                assert!(!r.contains_key(&nr), "{set:?}: {nr}");
            }
        }
    }

    /// The translation worker's list is a deny-list: what it names is refused, the rest runs.
    #[test]
    fn the_translator_lists_refuse_sockets_tracing_and_signals() {
        assert!(
            is_deny_list(&SyscallSet::Translator) && is_deny_list(&SyscallSet::TranslatorEngine)
        );
        assert!(!is_deny_list(&SyscallSet::Decoder));
        let worker = rules(&SyscallSet::Translator, TargetArch::x86_64);
        let engine = rules(&SyscallSet::TranslatorEngine, TargetArch::x86_64);
        for nr in [
            libc::SYS_socket,
            libc::SYS_connect,
            libc::SYS_bind,
            libc::SYS_ptrace,
            libc::SYS_mount,
            libc::SYS_bpf,
            libc::SYS_io_uring_setup,
            libc::SYS_unshare,
            libc::SYS_memfd_create,
            libc::SYS_setuid,
            libc::SYS_setrlimit,
        ] {
            assert!(worker.contains_key(&nr), "{nr}");
            assert!(engine.contains_key(&nr), "{nr}");
        }
        // The worker ends its own child; the engine may signal nobody.
        assert!(!worker.contains_key(&libc::SYS_kill));
        for nr in [
            libc::SYS_kill,
            libc::SYS_tkill,
            libc::SYS_tgkill,
            libc::SYS_rt_sigqueueinfo,
            libc::SYS_rt_tgsigqueueinfo,
            libc::SYS_pidfd_open,
            libc::SYS_socketpair,
        ] {
            assert!(engine.contains_key(&nr), "{nr}");
        }
        // Programs and files are not the filter's business (Landlock decides).
        for nr in [
            libc::SYS_execve,
            libc::SYS_openat,
            libc::SYS_read,
            libc::SYS_clone,
        ] {
            assert!(
                !worker.contains_key(&nr) && !engine.contains_key(&nr),
                "{nr}"
            );
        }
    }

    #[test]
    fn tgkill_is_bound_to_the_own_process() {
        let r = rules(&SyscallSet::Host("talk".into()), TargetArch::x86_64);
        assert_eq!(
            r[&libc::SYS_tgkill].len(),
            1,
            "tgkill needs its argument rule"
        );
    }

    #[test]
    fn corp_has_its_extras_and_matrix_takes_the_common_list() {
        let corp = rules(&SyscallSet::Host("corp".into()), TargetArch::x86_64);
        let talk = rules(&SyscallSet::Host("talk".into()), TargetArch::x86_64);
        let matrix = rules(&SyscallSet::Host("matrix".into()), TargetArch::x86_64);
        assert!(corp.len() >= talk.len());
        assert_eq!(
            talk.keys().collect::<Vec<_>>(),
            matrix.keys().collect::<Vec<_>>()
        );
    }
}
