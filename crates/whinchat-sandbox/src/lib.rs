//! A sandbox that a process puts on itself, before it touches untrusted data.
//!
//! Used by `whinchat-host` (one profile per backend), by
//! `whinchat-decoder` (no files, no network) and by `whinchat-plugin-host`
//! (no files, no network, a JIT's memory and signal needs). On Linux it combines:
//!
//! - Landlock: file system access only below the listed paths, TCP connect only
//!   to the listed ports, no abstract-socket and no signal contact outside the
//!   process;
//! - seccomp-bpf: an allow-list of system calls per profile, everything else
//!   ends the process (`SECCOMP_RET_KILL_PROCESS`);
//! - `PR_SET_NO_NEW_PRIVS`, `PR_SET_DUMPABLE=0`, no core dumps, resource
//!   limits, and a death signal when the supervisor goes away.
//!
//! It fails closed: when the kernel gives no Landlock enforcement or seccomp
//! cannot be installed, [`Profile::apply`] returns an error and the caller
//! must not start. The one way around it, `WHINCHAT_SANDBOX=off|log`, exists
//! in debug builds (and with the feature `developer`) only; release builds
//! do not read it.
//!
//! On other systems nothing is applied and the report says so.
//!
//! See `docs/sandbox.md`.

#[cfg(target_os = "linux")]
mod linux;
mod profile;
mod report;
#[cfg(target_os = "linux")]
pub mod syscalls;

pub use profile::{HostSetup, NetPolicy, PER_PROFILE_BACKENDS, Profile, SyscallSet, port_of_url};
pub use report::{SandboxReport, SeccompState};

use std::fmt;

/// Why a sandbox could not be applied.
#[derive(Debug)]
pub enum SandboxError {
    /// The system gives no enforcement (no Landlock, no seccomp, unknown CPU).
    Unavailable(String),
    /// A step failed.
    Failed(String),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(s) => write!(f, "the sandbox is not available: {s}"),
            Self::Failed(s) => write!(f, "the sandbox failed: {s}"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// How strictly a profile is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Production: everything enforced, a missing piece is an error.
    Enforce,
    /// Developer only: seccomp allows everything but logs the system calls
    /// that are not on the list (`SECCOMP_RET_LOG`); the rest is enforced.
    /// Used to derive the allow-lists.
    Log,
    /// Developer only: nothing is applied.
    Off,
}

/// The mode the environment asks for. Release builds always answer
/// [`Mode::Enforce`]: `WHINCHAT_SANDBOX` is read in debug builds and with the
/// feature `developer` only.
#[must_use]
pub fn mode_from_env() -> Mode {
    mode_from(std::env::var("WHINCHAT_SANDBOX").ok().as_deref())
}

fn mode_from(value: Option<&str>) -> Mode {
    if developer_switch_compiled_in() {
        match value {
            Some("off") => return Mode::Off,
            Some("log") => return Mode::Log,
            _ => {}
        }
    }
    Mode::Enforce
}

/// Whether the developer switch is compiled into this build.
#[must_use]
pub const fn developer_switch_compiled_in() -> bool {
    cfg!(any(debug_assertions, feature = "developer"))
}

/// The Landlock ABI version of the running kernel (0: none). The tests use
/// it to skip when the system cannot enforce.
#[must_use]
pub fn landlock_abi() -> u32 {
    #[cfg(target_os = "linux")]
    {
        linux::landlock_abi()
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

/// Whether seccomp filters can be installed here (this builds a throw-away
/// process that tries it, so the caller's own state stays as it is).
#[must_use]
pub fn seccomp_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::seccomp_available()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Installs only the system call filter of `set` (kill mode) on this process
/// and its threads. For measurements (`docs/sandbox.md`), where the cost of
/// the filter is compared with and without it; production code applies a
/// whole [`Profile`].
///
/// # Errors
/// [`SandboxError`] when the filter cannot be installed.
#[doc(hidden)]
pub fn apply_seccomp_only(set: &SyscallSet) -> Result<(), SandboxError> {
    #[cfg(target_os = "linux")]
    {
        linux::seccomp_only(set)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = set;
        Err(SandboxError::Unavailable("Linux only".into()))
    }
}

/// Removes every environment variable that is not on `keep` (exact names) or
/// starts with one of `prefixes`.
///
/// # Safety
/// Changing the environment is not thread-safe: call it before the process
/// starts a second thread (the hosts call it first thing in `main`).
pub unsafe fn scrub_env(keep: &[&str], prefixes: &[&str]) {
    let names: Vec<std::ffi::OsString> = std::env::vars_os().map(|(k, _)| k).collect();
    for k in names {
        let s = k.to_string_lossy();
        if !keep.contains(&&*s) && !prefixes.iter().any(|p| s.starts_with(p)) {
            // SAFETY: the caller guarantees a single thread.
            unsafe { std::env::remove_var(&k) };
        }
    }
}

/// Closes every inherited descriptor above 2 except `keep` (one descriptor). A parent that
/// leaks a descriptor (a library that forgot `O_CLOEXEC`: an X11 or session
/// bus socket, an open file) would otherwise hand it to the host or decoder,
/// and the sandbox does not take open descriptors away: `read`/`write`/`send`
/// on them stay allowed. The one descriptor the process was given on purpose is
/// `keep`.
///
/// # Safety
/// Call it first thing in `main`, before the process opened a descriptor of its
/// own or started a thread: every other descriptor above 2 is gone afterwards.
pub unsafe fn close_inherited_fds(keep: Option<i32>) {
    // SAFETY: the same contract.
    unsafe { close_inherited_fds_except(keep.as_slice()) }
}

/// Like [`close_inherited_fds`] for several descriptors the process was given
/// on purpose (the host's connection and its secret channel).
///
/// # Safety
/// As [`close_inherited_fds`].
pub unsafe fn close_inherited_fds_except(keep: &[i32]) {
    #[cfg(target_os = "linux")]
    {
        let close_range = |first: u32, last: u32| {
            // SAFETY: closes descriptors; the caller guarantees nothing else owns them.
            unsafe { libc::syscall(libc::SYS_close_range, first, last, 0u32) }
        };
        let mut keep: Vec<u32> = keep
            .iter()
            .filter_map(|k| u32::try_from(*k).ok())
            .filter(|k| *k >= 3)
            .collect();
        keep.sort_unstable();
        keep.dedup();
        // The gaps between the descriptors to keep.
        let mut ok = true;
        let mut next = 3u32;
        for k in &keep {
            if *k > next {
                ok &= close_range(next, k - 1) == 0;
            }
            next = k + 1;
        }
        ok &= close_range(next, u32::MAX) == 0;
        if !ok {
            // A kernel before 5.9: walk `/proc/self/fd`.
            let open: Vec<i32> = std::fs::read_dir("/proc/self/fd")
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().to_str()?.parse().ok())
                .collect();
            for fd in open {
                if fd >= 3 && !keep.contains(&(fd as u32)) {
                    // SAFETY: as above; the directory's own descriptor fails with EBADF.
                    unsafe { libc::close(fd) };
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = keep;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_developer_switch_exists_only_where_it_is_compiled_in() {
        assert_eq!(mode_from(None), Mode::Enforce);
        assert_eq!(mode_from(Some("on")), Mode::Enforce);
        let dev = developer_switch_compiled_in();
        assert_eq!(dev, cfg!(any(debug_assertions, feature = "developer")));
        // A release build without the feature ignores the variable.
        assert_eq!(
            mode_from(Some("off")),
            if dev { Mode::Off } else { Mode::Enforce }
        );
        assert_eq!(
            mode_from(Some("log")),
            if dev { Mode::Log } else { Mode::Enforce }
        );
    }
}
