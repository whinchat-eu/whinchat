//! The Linux implementation: Landlock, seccomp and the process hardening.

use std::collections::BTreeMap;
use std::path::Path;

use landlock::{
    ABI, Access, AccessFs, AccessNet, CompatLevel, Compatible, LandlockStatus, NetPort,
    PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope,
};
use seccompiler::{
    BpfProgram, SeccompAction, SeccompFilter, SeccompRule, TargetArch, apply_filter_all_threads,
};

use crate::{Mode, NetPolicy, Profile, SandboxError, SandboxReport, SeccompState};

fn failed(what: &str, e: impl std::fmt::Display) -> SandboxError {
    SandboxError::Failed(format!("{what}: {e}"))
}

/// The kernel's Landlock ABI version, 0 without Landlock.
pub(crate) fn landlock_abi() -> u32 {
    // SAFETY: a version query: null attribute, size 0, the VERSION flag.
    let v = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0usize,
            1u32, // LANDLOCK_CREATE_RULESET_VERSION
        )
    };
    u32::try_from(v).unwrap_or(0)
}

pub(crate) fn seccomp_available() -> bool {
    // SAFETY: both calls only query.
    unsafe {
        let ret = libc::prctl(libc::PR_GET_SECCOMP);
        let kill: u32 = 0x8000_0000; // SECCOMP_RET_KILL_PROCESS
        let avail = libc::syscall(
            libc::SYS_seccomp,
            2u32, // SECCOMP_GET_ACTION_AVAIL
            0u32,
            &raw const kill,
        );
        ret >= 0 && avail == 0
    }
}

/// The descriptor number whose `write` tells the tracer that the filter is on.
pub const TRACE_MARK: libc::c_long = 0x5748_4348;

pub(crate) fn apply(p: &Profile, mode: Mode) -> Result<SandboxReport, SandboxError> {
    let mut rep = SandboxReport {
        profile: p.name.clone(),
        landlock_abi: landlock_abi(),
        ..SandboxReport::default()
    };
    if mode == Mode::Off {
        rep.developer_override = true;
        return Ok(rep);
    }
    harden(p)?;
    rep.hardened = true;
    landlock(p, &mut rep)?;
    seccomp(p, mode, &mut rep)?;
    rep.developer_override = mode != Mode::Enforce;
    if mode == Mode::Log {
        // A mark for `examples/syscall-trace.rs`: it records from here on.
        // SAFETY: a write to an invalid descriptor; it fails with EBADF.
        unsafe { libc::syscall(libc::SYS_write, TRACE_MARK, std::ptr::null::<u8>(), 0usize) };
    }
    Ok(rep)
}

fn setrlimit(
    resource: libc::__rlimit_resource_t,
    soft: u64,
    hard: Option<u64>,
) -> Result<(), SandboxError> {
    let mut cur = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: plain getrlimit/setrlimit calls on a local struct.
    unsafe {
        if libc::getrlimit(resource, &raw mut cur) != 0 {
            return Err(failed("getrlimit", std::io::Error::last_os_error()));
        }
        let hard = hard.map_or(cur.rlim_max, |h| h.min(cur.rlim_max));
        let new = libc::rlimit {
            rlim_cur: soft.min(hard),
            rlim_max: hard,
        };
        if libc::setrlimit(resource, &raw const new) != 0 {
            return Err(failed("setrlimit", std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

/// No new privileges, not dumpable, no core files, bounded descriptors and
/// memory, and the process dies with its supervisor.
fn harden(p: &Profile) -> Result<(), SandboxError> {
    // SAFETY: prctl calls with constant arguments.
    let ok = unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
            && libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) == 0
            && libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) == 0
    };
    if !ok {
        return Err(failed("prctl", std::io::Error::last_os_error()));
    }
    setrlimit(libc::RLIMIT_CORE, 0, Some(0))?;
    setrlimit(
        libc::RLIMIT_NOFILE,
        p.max_open_files,
        Some(p.max_open_files),
    )?;
    // Soft and hard: a process that may call `prlimit64` (the translator's engine) cannot raise it.
    setrlimit(libc::RLIMIT_AS, p.address_space, Some(p.address_space))?;
    Ok(())
}

fn landlock(p: &Profile, rep: &mut SandboxReport) -> Result<(), SandboxError> {
    let abi = ABI::V10;
    let file_read = AccessFs::ReadFile;
    let dir_read = AccessFs::ReadFile | AccessFs::ReadDir;
    let all_rw = AccessFs::from_all(abi) & !AccessFs::Execute;

    let mut ruleset = Ruleset::default()
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(AccessFs::from_all(abi))
        .map_err(|e| failed("landlock", e))?
        .handle_access(AccessNet::from_all(abi))
        .map_err(|e| failed("landlock net", e))?
        .scope(Scope::Signal)
        .map_err(|e| failed("landlock scope", e))?;
    if p.scope_abstract_unix {
        ruleset = ruleset
            .scope(Scope::AbstractUnixSocket)
            .map_err(|e| failed("landlock scope", e))?;
    }
    let mut ruleset = ruleset.create().map_err(|e| failed("landlock", e))?;

    let open = |path: &Path| PathFd::new(path).ok();
    for dir in &p.rw_dirs {
        let fd =
            open(dir).ok_or_else(|| failed("landlock", format!("{} is missing", dir.display())))?;
        ruleset = ruleset
            .add_rule(PathBeneath::new(fd, all_rw))
            .map_err(|e| failed("landlock rule", e))?;
    }
    // System files differ between distributions: what is not there is skipped.
    for path in &p.ro_paths {
        let Some(fd) = open(path) else { continue };
        let access = if path.is_dir() {
            dir_read
        } else {
            file_read.into()
        };
        ruleset = ruleset
            .add_rule(PathBeneath::new(fd, access))
            .map_err(|e| failed("landlock rule", e))?;
    }
    for path in &p.exec_paths {
        let Some(fd) = open(path) else { continue };
        ruleset = ruleset
            .add_rule(PathBeneath::new(fd, AccessFs::Execute | AccessFs::ReadFile))
            .map_err(|e| failed("landlock rule", e))?;
    }
    for dir in &p.list_dirs {
        let Some(fd) = open(dir) else { continue };
        ruleset = ruleset
            .add_rule(PathBeneath::new(fd, AccessFs::ReadDir))
            .map_err(|e| failed("landlock rule", e))?;
    }
    for path in &p.rw_files {
        let Some(fd) = open(path) else { continue };
        ruleset = ruleset
            .add_rule(PathBeneath::new(
                fd,
                AccessFs::from_file(abi) & !AccessFs::Execute,
            ))
            .map_err(|e| failed("landlock rule", e))?;
    }
    for path in &p.unix_sockets {
        let Some(fd) = open(path) else { continue };
        ruleset = ruleset
            .add_rule(PathBeneath::new(
                fd,
                AccessFs::ResolveUnix | AccessFs::WriteFile,
            ))
            .map_err(|e| failed("landlock rule", e))?;
    }
    if let NetPolicy::ConnectPorts(ports) = &p.net {
        for port in ports {
            ruleset = ruleset
                .add_rule(NetPort::new(*port, AccessNet::ConnectTcp))
                .map_err(|e| failed("landlock net rule", e))?;
        }
    }

    let status = ruleset.restrict_self().map_err(|e| failed("landlock", e))?;
    let LandlockStatus::Available {
        effective_abi,
        kernel_abi,
    } = status.landlock
    else {
        return Err(SandboxError::Unavailable(
            "the kernel has no Landlock (or it is not enabled): file access cannot be restricted"
                .into(),
        ));
    };
    if status.ruleset == RulesetStatus::NotEnforced {
        return Err(SandboxError::Unavailable(
            "Landlock enforced nothing".into(),
        ));
    }
    let abi_no = kernel_abi.unwrap_or(effective_abi as i32);
    rep.landlock_abi = u32::try_from(abi_no).unwrap_or(0);
    rep.fs_rules = true;
    rep.net_rules = abi_no >= 4;
    rep.net_ports = match &p.net {
        NetPolicy::ConnectPorts(v) => v.clone(),
        NetPolicy::None => Vec::new(),
    };
    rep.scoped = abi_no >= 9;
    Ok(())
}

fn arch() -> Result<TargetArch, SandboxError> {
    std::env::consts::ARCH.try_into().map_err(|_| {
        SandboxError::Unavailable(format!("no seccomp support for {}", std::env::consts::ARCH))
    })
}

pub(crate) fn seccomp_only(set: &crate::SyscallSet) -> Result<(), SandboxError> {
    // SAFETY: a prctl call with constant arguments.
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(failed("prctl", std::io::Error::last_os_error()));
    }
    let p = Profile {
        syscalls: set.clone(),
        ..Profile::decoder()
    };
    seccomp(&p, Mode::Enforce, &mut SandboxReport::default())
}

fn seccomp(p: &Profile, mode: Mode, rep: &mut SandboxReport) -> Result<(), SandboxError> {
    let arch = arch()?;
    let (miss, state) = if mode == Mode::Log {
        (SeccompAction::Log, SeccompState::Log)
    } else {
        (SeccompAction::KillProcess, SeccompState::Kill)
    };
    let rules: BTreeMap<i64, Vec<SeccompRule>> = crate::syscalls::rules(&p.syscalls, arch);
    // An allow-list kills on a call that is not listed; a deny-list (the translation worker)
    // answers "not permitted" to the listed calls and lets the rest through.
    let main: BpfProgram = if crate::syscalls::is_deny_list(&p.syscalls) {
        let deny = if mode == Mode::Log {
            SeccompAction::Log
        } else {
            SeccompAction::Errno(libc::EPERM as u32)
        };
        SeccompFilter::new(rules, SeccompAction::Allow, deny, arch)
    } else {
        SeccompFilter::new(rules, miss, SeccompAction::Allow, arch)
    }
    .and_then(TryInto::try_into)
    .map_err(|e| failed("seccomp", e))?;
    // clone3 takes its flags from a struct the filter cannot read: answer
    // "not implemented" and glibc falls back to clone, whose flags it can.
    let enosys: BpfProgram = SeccompFilter::new(
        BTreeMap::from([(libc::SYS_clone3, Vec::new())]),
        SeccompAction::Allow,
        SeccompAction::Errno(libc::ENOSYS as u32),
        arch,
    )
    .and_then(TryInto::try_into)
    .map_err(|e| failed("seccomp", e))?;
    // Before Landlock ABI 9 a unix socket's path cannot be restricted, so a
    // host would still reach the session bus at its usual place. Without that
    // rule it gets no unix socket at all; the C library's resolver plugin for a
    // local resolver then falls back to the other name services. It goes in
    // first: once `main` is active, `seccomp` itself is no longer allowed.
    if mode == Mode::Enforce
        && matches!(p.syscalls, crate::SyscallSet::Host(_))
        && rep.landlock_abi < 9
    {
        apply_filter_all_threads(&no_unix_sockets(arch)?).map_err(|e| failed("seccomp", e))?;
    }
    apply_filter_all_threads(&enosys).map_err(|e| failed("seccomp", e))?;
    apply_filter_all_threads(&main).map_err(|e| failed("seccomp", e))?;
    rep.seccomp = state;
    Ok(())
}

/// A second filter: `socket(AF_UNIX, ..)` fails with `EACCES`. The strictest
/// answer of all filters wins, so it overrides the allow of the main list.
fn no_unix_sockets(arch: TargetArch) -> Result<BpfProgram, SandboxError> {
    let rule = SeccompRule::new(vec![
        seccompiler::SeccompCondition::new(
            0,
            seccompiler::SeccompCmpArgLen::Dword,
            seccompiler::SeccompCmpOp::Eq,
            libc::AF_UNIX as u64,
        )
        .map_err(|e| failed("seccomp", e))?,
    ])
    .map_err(|e| failed("seccomp", e))?;
    SeccompFilter::new(
        BTreeMap::from([(libc::SYS_socket, vec![rule])]),
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EACCES as u32),
        arch,
    )
    .and_then(TryInto::try_into)
    .map_err(|e| failed("seccomp", e))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_unix_socket_filter_builds() {
        assert!(super::no_unix_sockets(super::arch().unwrap()).is_ok());
    }
}
