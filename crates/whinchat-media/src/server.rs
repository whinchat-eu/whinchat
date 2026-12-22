//! The process around an engine: it takes the interface's commands, checks every one, feeds the
//! engine only what passed, and turns the engine's output into events. Sans-I/O as well: the
//! caller supplies the clock and moves the bytes (`main.rs` with `poll(2)`, `client.rs` with
//! tokio, tests directly).
//!
//! What it refuses never reaches the engine: oversized or hostile SDP and candidates
//! (`crate::sdp`), frames that do not fit their track, commands for sessions that do not exist,
//! too many sessions, and frames above the rate limit (dropped and counted, not an error).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::engine::{Input, MediaEngine, NetInput};
use crate::proto::{
    Command, Event, MAX_AUDIO_FPS, MAX_SESSIONS, MAX_VIDEO_FPS, MediaError, SdpKind, SessionId,
    Track,
};
use crate::sdp::{validate_candidate, validate_sdp};

/// A token bucket: `rate` tokens a second, at most `burst` saved up.
struct Bucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    last: Instant,
}

impl Bucket {
    fn new(rate: u32, burst: u32, now: Instant) -> Self {
        Self {
            rate: f64::from(rate),
            burst: f64::from(burst),
            tokens: f64::from(burst),
            last: now,
        }
    }

    fn take(&mut self, now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = self.last.max(now);
        self.tokens = (self.tokens + dt * self.rate).min(self.burst);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

struct Limits {
    audio: Bucket,
    video: Bucket,
    screen: Bucket,
    dropped: u64,
    /// Data-channel sections of the peer's offer: back into the engine's answer.
    rejected: Vec<crate::sdp::Rejected>,
}

/// The command loop around an engine.
pub struct MediaServer<E: MediaEngine> {
    engine: E,
    sessions: BTreeMap<SessionId, Limits>,
    shutdown: bool,
}

impl<E: MediaEngine> MediaServer<E> {
    pub fn new(engine: E) -> Self {
        Self {
            engine,
            sessions: BTreeMap::new(),
            shutdown: false,
        }
    }

    /// The engine, for tests and hooks.
    pub fn engine(&self) -> &E {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut E {
        &mut self.engine
    }

    /// `Shutdown` came in: the caller ends the loop after it has written the events.
    pub fn is_shutdown(&self) -> bool {
        self.shutdown
    }

    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// When the engine wants the next [`Self::tick`].
    pub fn next_deadline(&self) -> Option<Instant> {
        self.engine.next_deadline()
    }

    /// Lets time pass.
    pub fn tick(&mut self, now: Instant) -> Vec<Event> {
        self.engine.tick(now);
        self.drain()
    }

    fn drain(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        while let Some(mut e) = self.engine.poll() {
            // The rate limiter's drops belong to the session's counters.
            if let Event::Stats { session, stats } = &mut e
                && let Some(l) = self.sessions.get(session)
            {
                stats.frames_dropped += l.dropped;
            }
            if let Event::Sdp {
                session,
                kind: SdpKind::Answer,
                sdp,
            } = &mut e
                && let Some(l) = self.sessions.get_mut(session)
                && !l.rejected.is_empty()
            {
                *sdp = crate::sdp::reinsert_rejected(sdp, &std::mem::take(&mut l.rejected));
            }
            if let Event::State {
                session,
                state: crate::proto::MediaState::Closed,
            } = &e
            {
                self.sessions.remove(session);
            }
            out.push(e);
        }
        out
    }

    fn error(session: Option<SessionId>, error: MediaError) -> Event {
        Event::Error { session, error }
    }

    /// Handles one command from the interface.
    pub fn handle(&mut self, command: Command, now: Instant) -> Vec<Event> {
        if let Err(e) = command.validate() {
            let mut out = vec![Self::error(command.session(), e)];
            out.extend(self.drain());
            return out;
        }
        let result = self.route(command, now);
        let mut out = self.drain();
        if let Err((session, e)) = result {
            out.push(Self::error(session, e));
        }
        out
    }

    #[allow(clippy::result_large_err)]
    fn route(
        &mut self,
        command: Command,
        now: Instant,
    ) -> Result<(), (Option<SessionId>, MediaError)> {
        let fail = |s: SessionId, e: MediaError| (Some(s), e);
        match command {
            Command::Shutdown => {
                self.shutdown = true;
                Ok(())
            }
            Command::Open { session, config } => {
                if self.sessions.contains_key(&session) {
                    return Err(fail(session, MediaError::SessionExists));
                }
                if self.sessions.len() >= MAX_SESSIONS {
                    return Err(fail(session, MediaError::TooManySessions));
                }
                self.engine
                    .open(session, &config, now)
                    .map_err(|e| fail(session, e))?;
                self.sessions.insert(
                    session,
                    Limits {
                        audio: Bucket::new(MAX_AUDIO_FPS, 10, now),
                        video: Bucket::new(MAX_VIDEO_FPS, 10, now),
                        screen: Bucket::new(MAX_VIDEO_FPS, 10, now),
                        dropped: 0,
                        rejected: Vec::new(),
                    },
                );
                Ok(())
            }
            Command::Close { session } => {
                if self.sessions.remove(&session).is_none() {
                    return Err(fail(session, MediaError::UnknownSession));
                }
                self.engine.close(session);
                Ok(())
            }
            other => {
                let Some(session) = other.session() else {
                    return Ok(());
                };
                if !self.sessions.contains_key(&session) {
                    return Err(fail(session, MediaError::UnknownSession));
                }
                let input = self.input_of(session, other, now)?;
                match input {
                    Some(i) => self
                        .engine
                        .input(session, i, now)
                        .map_err(|e| fail(session, e)),
                    None => Ok(()),
                }
            }
        }
    }

    /// The engine input for a command on an existing session, after its checks; `None` for a
    /// frame the rate limit dropped.
    fn input_of(
        &mut self,
        session: SessionId,
        command: Command,
        now: Instant,
    ) -> Result<Option<Input>, (Option<SessionId>, MediaError)> {
        let fail = |e: MediaError| (Some(session), e);
        Ok(Some(match command {
            Command::CreateOffer { .. } => Input::CreateOffer,
            Command::CreateAnswer { .. } => Input::CreateAnswer,
            Command::SetRemote { kind, sdp, .. } => {
                let info = validate_sdp(&sdp).map_err(|_| fail(MediaError::BadSdp))?;
                // The engine never sees a data channel; the answer gets it back as rejected.
                let (sdp, rejected) = crate::sdp::split_rejected(&info.sanitized);
                if kind == SdpKind::Offer
                    && let Some(l) = self.sessions.get_mut(&session)
                {
                    l.rejected = rejected;
                }
                Input::SetRemote { kind, sdp }
            }
            Command::AddRemoteCandidate { candidate, .. } => Input::AddCandidate(
                validate_candidate(&candidate).map_err(|_| fail(MediaError::BadCandidate))?,
            ),
            Command::EndOfRemoteCandidates { .. } => Input::EndOfCandidates,
            Command::SetMute { muted, .. } => Input::SetMute(muted),
            Command::SetVideoEnabled { enabled, .. } => Input::SetVideoEnabled(enabled),
            Command::Frame { frame, .. } => {
                let limits = self
                    .sessions
                    .get_mut(&session)
                    .ok_or_else(|| fail(MediaError::UnknownSession))?;
                let bucket = match frame.track {
                    Track::Audio => &mut limits.audio,
                    Track::Camera => &mut limits.video,
                    Track::Screen => &mut limits.screen,
                };
                if !bucket.take(now) {
                    limits.dropped += 1;
                    return Ok(None);
                }
                Input::Frame(frame)
            }
            Command::NetOpened { socket, local, .. } => {
                Input::Net(NetInput::Opened { socket, local })
            }
            Command::NetFailed {
                socket, failure, ..
            } => Input::Net(NetInput::Failed { socket, failure }),
            Command::NetRecv {
                socket, from, data, ..
            } => Input::Net(NetInput::Recv { socket, from, data }),
            Command::NetClosed { socket, .. } => Input::Net(NetInput::Closed { socket }),
            Command::GetStats { .. } => Input::GetStats,
            Command::AddLocalCandidate {
                socket, candidate, ..
            } => Input::AddLocalCandidate {
                socket,
                candidate: validate_candidate(&candidate)
                    .map_err(|_| fail(MediaError::BadCandidate))?,
            },
            Command::RestartIce { .. } => Input::RestartIce,
            Command::LocalGatheringDone { .. } => Input::LocalGatheringDone,
            Command::Open { .. } | Command::Close { .. } | Command::Shutdown => return Ok(None),
        }))
    }
}

/// The time a loop may sleep until the engine's next deadline, capped.
#[must_use]
pub fn sleep_until(deadline: Option<Instant>, now: Instant, cap: Duration) -> Duration {
    deadline.map_or(cap, |d| d.saturating_duration_since(now).min(cap))
}
