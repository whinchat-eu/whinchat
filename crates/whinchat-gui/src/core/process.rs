//! Supervision of the backend processes, as the interface shows it.
//!
//! In process mode every account runs in its own `whinchat-host` process
//! (`docs/ipc.md`). The supervisor of `whinchat-ipc` publishes a state per
//! process; the core turns it into a [`ProcView`] per account, which the
//! account list, the account settings, the conversation list and the composer
//! show. In-process and demo runs have no process: [`ProcView`] is absent.

use std::sync::Arc;
use std::time::Duration;

use whinchat_ipc::{ProcessControl, ProcessState};

/// What the hub needs of the supervisor of one backend (the factory implements it).
pub type Control = Arc<dyn ProcessControl + Send + Sync>;

/// Where a process stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Running,
    /// The process died; it starts again in `next_in_secs` (attempt `attempt` of
    /// the run of restarts since the last stable run).
    Restarting {
        attempt: u32,
        next_in_secs: u32,
    },
    /// The supervisor gave up. The person can restart the process.
    Failed {
        reason: String,
    },
    Stopped,
}

impl Phase {
    /// The name QML and the contract use.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Restarting { .. } => "restarting",
            Self::Failed { .. } => "failed",
            Self::Stopped => "stopped",
        }
    }

    /// The supervisor's state as a phase.
    pub fn of(state: &ProcessState) -> Self {
        match state {
            ProcessState::Running => Self::Running,
            ProcessState::Restarting { attempt, next_in } => Self::Restarting {
                attempt: *attempt,
                next_in_secs: whole_seconds(*next_in),
            },
            ProcessState::Failed { reason } => Self::Failed {
                reason: reason.clone(),
            },
            ProcessState::Stopped => Self::Stopped,
            // Starting, and a state a later version of the supervisor adds.
            _ => Self::Starting,
        }
    }
}

fn whole_seconds(d: Duration) -> u32 {
    u32::try_from(d.as_secs() + u64::from(d.subsec_nanos() > 0)).unwrap_or(u32::MAX)
}

/// The process of one account, as shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcView {
    pub phase: Phase,
    /// How often the process was started again since the interface started.
    pub restarts: u32,
    /// What the host reported about its sandbox, one line; empty for nothing
    /// known (the sandbox stage wires it, see `docs/gui-contract.md`).
    pub sandbox: String,
}

impl ProcView {
    pub fn new(phase: Phase) -> Self {
        Self {
            phase,
            restarts: 0,
            sandbox: String::new(),
        }
    }

    /// The process answers: calls go through.
    pub fn is_running(&self) -> bool {
        self.phase == Phase::Running
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_supervisors_states_map_to_phases() {
        assert_eq!(Phase::of(&ProcessState::Starting).name(), "starting");
        assert_eq!(Phase::of(&ProcessState::Running).name(), "running");
        assert_eq!(Phase::of(&ProcessState::Stopped).name(), "stopped");
        let r = Phase::of(&ProcessState::Restarting {
            attempt: 2,
            next_in: Duration::from_millis(1500),
        });
        assert_eq!(
            r,
            Phase::Restarting {
                attempt: 2,
                next_in_secs: 2
            }
        );
        let f = Phase::of(&ProcessState::Failed { reason: "x".into() });
        assert_eq!(f.name(), "failed");
    }
}
