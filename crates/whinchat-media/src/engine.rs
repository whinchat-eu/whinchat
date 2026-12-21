//! The engine behind the process: the one place that speaks WebRTC. The process around it
//! (`MediaServer`) validates everything and routes it; an engine only ever sees checked input.
//!
//! An engine is sans-I/O: it owns no socket, no thread and no clock. Time comes in as `now`,
//! packets come in as [`NetInput`] and go out as `Event::NetSend`, and the answers are read with
//! [`MediaEngine::poll`]. That is what lets the interface hold every socket and enforce its
//! network policy on each of them, and what lets the process run with no network system call.

use std::net::SocketAddr;
use std::time::Instant;

use crate::proto::{
    Event, MediaError, MediaFrame, NetFailure, SdpKind, SessionConfig, SessionId, SocketId,
};
use crate::sdp::Candidate;

/// What the interface reports about a socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetInput {
    Opened {
        socket: SocketId,
        local: Option<SocketAddr>,
    },
    Failed {
        socket: SocketId,
        failure: NetFailure,
    },
    Recv {
        socket: SocketId,
        from: Option<SocketAddr>,
        data: Vec<u8>,
    },
    Closed {
        socket: SocketId,
    },
}

/// A checked input for one session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    CreateOffer,
    CreateAnswer,
    /// The *sanitized* SDP (`sdp::validate_sdp`).
    SetRemote {
        kind: SdpKind,
        sdp: String,
    },
    /// A candidate that passed `sdp::validate_candidate`.
    AddCandidate(Candidate),
    EndOfCandidates,
    SetMute(bool),
    SetVideoEnabled(bool),
    /// A frame that passed `MediaFrame::validate` and the rate limit.
    Frame(MediaFrame),
    Net(NetInput),
    GetStats,
    /// A candidate the interface gathered itself (`Command::AddLocalCandidate`), validated.
    AddLocalCandidate {
        socket: SocketId,
        candidate: Candidate,
    },
    RestartIce,
    /// `Command::LocalGatheringDone`.
    LocalGatheringDone,
}

/// A WebRTC engine, driven from outside.
pub trait MediaEngine {
    /// Creates the session `session`.
    ///
    /// # Errors
    /// [`MediaError::PolicyViolation`] when the configuration cannot be met, [`MediaError::Engine`].
    fn open(
        &mut self,
        session: SessionId,
        config: &SessionConfig,
        now: Instant,
    ) -> Result<(), MediaError>;

    /// Feeds one input to a session that exists.
    ///
    /// # Errors
    /// [`MediaError::BadState`] when the input does not fit, [`MediaError::PolicyViolation`],
    /// [`MediaError::Engine`].
    fn input(&mut self, session: SessionId, input: Input, now: Instant) -> Result<(), MediaError>;

    /// Drops a session and everything it holds.
    fn close(&mut self, session: SessionId);

    /// Lets time pass: timers fire, frames are produced.
    fn tick(&mut self, now: Instant);

    /// When the engine wants to be ticked next; `None` when it has nothing timed to do.
    fn next_deadline(&self) -> Option<Instant>;

    /// The next event, if any. Call until `None` after every input and tick.
    fn poll(&mut self) -> Option<Event>;
}
