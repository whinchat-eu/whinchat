use serde::{Deserialize, Serialize};

/// What the seccomp filter of a process does with a call that is not on its
/// list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SeccompState {
    /// No filter.
    #[default]
    Off,
    /// Developer mode: it only logs.
    Log,
    /// The process is killed.
    Kill,
}

/// What a process could enforce on itself. The host sends it in `Welcome` so
/// that the interface can show it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxReport {
    /// The profile name (`corp`, `talk`, `decoder`).
    pub profile: String,
    /// The Landlock ABI version of the kernel, 0 when there is none.
    pub landlock_abi: u32,
    /// File access is restricted to the profile's paths.
    pub fs_rules: bool,
    /// TCP connect is restricted to `net_ports` (needs Landlock ABI 4).
    pub net_rules: bool,
    /// The ports TCP may connect to; empty with `net_rules`: none at all.
    pub net_ports: Vec<u16>,
    /// Connecting to other processes' unix sockets is restricted to the
    /// profile's sockets (Landlock ABI 9), abstract sockets and signals to
    /// other processes are cut off (ABI 6).
    pub scoped: bool,
    /// The system call filter.
    pub seccomp: SeccompState,
    /// `PR_SET_NO_NEW_PRIVS`, no core dumps, limits and the death signal.
    pub hardened: bool,
    /// A developer switch (`WHINCHAT_SANDBOX`) weakened this sandbox.
    pub developer_override: bool,
}

impl SandboxReport {
    /// A process without any sandbox (platforms that have none).
    #[must_use]
    pub fn none(profile: &str) -> Self {
        Self {
            profile: profile.to_string(),
            ..Self::default()
        }
    }

    /// One line of fixed words and numbers, for the host's log.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "sandbox {}: landlock abi {}, files {}, tcp {}{}, scope {}, seccomp {:?}, hardened {}{}",
            self.profile,
            self.landlock_abi,
            on(self.fs_rules),
            on(self.net_rules),
            if self.net_rules {
                format!(" ports {:?}", self.net_ports)
            } else {
                String::new()
            },
            on(self.scoped),
            self.seccomp,
            on(self.hardened),
            if self.developer_override {
                " DEVELOPER OVERRIDE ACTIVE"
            } else {
                ""
            },
        )
    }
}

fn on(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}
