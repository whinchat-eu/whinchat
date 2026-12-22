//! Voice and video calls: the types a backend and an interface share, and the state machine of
//! one call (`docs/calls-architecture.md`).
//!
//! A backend carries the *signalling* of a call (who rings whom, offers, answers, candidates)
//! over its own channel and never sees media. The media (capture, codecs, ICE, DTLS-SRTP) lives
//! in a separate sandboxed process, `whinchat-media`; the interface moves the SDP and candidate
//! strings between the two. Nothing in this module holds a device, a socket or a secret.
//!
//! The abilities are fields of `Capabilities` (`call_audio`, `call_video`, `call_screen_share`,
//! `call_group`, `call_security`); `Capabilities::calls` is something else (meetings in the
//! calendar) and keeps its meaning.

use std::fmt;

use crate::model::ConversationId;

/// Opaque identifier of a call, unique within one backend.
#[derive(
    serde::Serialize,
    serde::Deserialize,
    Clone,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
)]
pub struct CallId(pub String);

impl fmt::Display for CallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for CallId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// The longest SDP or candidate string a signal carries, in bytes. Larger is hostile or broken
/// and is refused at the wire, before any parser sees it.
pub const MAX_SIGNAL_BYTES: usize = 64 * 1024;
/// The most STUN and TURN servers a backend hands out.
pub const MAX_ICE_SERVERS: usize = 8;
/// The most addresses one ICE server entry lists.
pub const MAX_ICE_URLS: usize = 8;
/// The longest peer id, name or user name in the call types, in bytes.
pub const MAX_CALL_TEXT: usize = 512;
/// The most participants one `CallEvent::PeerJoined` list or a group call may announce at once
/// (a bound for the interface's own tables).
pub const MAX_CALL_PEERS: usize = 256;

/// Which way a call went at its start.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallDirection {
    /// Somebody rings this account.
    Incoming,
    /// This account rings.
    Outgoing,
}

/// What the call carries at its start. Screen sharing is a video track added during the call
/// (`Capabilities::call_screen_share`), not a kind.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallKind {
    Audio,
    Video,
}

/// How well the media of a call is protected. Ordered: a higher level is a stronger one. The
/// interface shows the level that was *negotiated*, never the one a backend could offer.
#[derive(
    serde::Serialize,
    serde::Deserialize,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
)]
#[non_exhaustive]
pub enum CallSecurity {
    /// Not (yet) protected or not known. The default.
    #[default]
    None,
    /// DTLS-SRTP between this device and the server or peer that terminates it: an eavesdropper
    /// on the network sees nothing, but the server (a media relay or a selective forwarding
    /// unit) may. Not end-to-end.
    TransportOnly,
    /// Only the people in the call hold the keys. Shown only when the backend really negotiated
    /// it (Matrix with verified keys, a peer-to-peer DTLS session whose fingerprint came over an
    /// end-to-end encrypted signalling channel).
    EndToEnd,
}

/// Why the media of a call failed, coarse on purpose (no text of the network or a peer).
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallError {
    /// The signalling channel of the backend failed.
    Signaling,
    /// The media process failed or broke its protocol.
    Media,
    /// No network path was found (ICE failed).
    Ice,
    /// The DTLS handshake failed or the peer's fingerprint did not match.
    Dtls,
    /// A capture or playback device failed.
    Device,
    /// Anything else on this side.
    Internal,
}

/// Why a call ended.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EndReason {
    /// Either side hung up.
    Hangup,
    /// The callee declined.
    Declined,
    /// The callee was in another call.
    Busy,
    /// Nobody answered, or the connection was not made in time.
    Timeout,
    /// See [`CallError`].
    Failed(CallError),
    /// The organisation's policy does not allow this call.
    PolicyBlocked,
    /// A privacy setting or the proxy and host rules do not allow this call's media route
    /// (for example "hide my address" without a relay).
    PrivacyBlocked,
    /// No allowed network route exists (`require_proxy`, `deny_hosts`).
    NetworkBlocked,
}

/// Where a call is in its life.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallState {
    /// Incoming, rings, nobody has answered.
    Ringing,
    /// Outgoing, rings at the other end.
    Calling,
    /// Answered; the media route is being made.
    Connecting,
    /// Media flows.
    Active,
    /// The route broke; the call tries to come back.
    Reconnecting,
    /// Over. Terminal.
    Ended(EndReason),
    /// An incoming call nobody answered (the caller gave up, or the ring ran out). Terminal.
    Missed,
}

/// What the other end reports about a call (carried by `CallEvent::Remote`).
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RemoteEvent {
    /// The callee answered an outgoing call.
    Accepted,
    /// The other side hung up (or gave up ringing).
    Hangup,
    /// The callee declined.
    Declined,
    /// The callee is busy.
    Busy,
    /// The service ended the ring or the call for lack of an answer.
    TimedOut,
    /// The service reports the call as failed.
    Failed(CallError),
}

/// Why this side blocks a call.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Block {
    Policy,
    Privacy,
    Network,
}

/// Everything that moves a call from one state to the next.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallInput {
    /// The person accepts the incoming call.
    Accept,
    /// The person declines the incoming call.
    Decline,
    /// The person ends the call (or cancels the outgoing one).
    Hangup,
    /// The other end reported something.
    Remote(RemoteEvent),
    /// The local ring or connection timer ran out.
    TimedOut,
    /// The media route is up (first connection, or back after a loss).
    MediaUp,
    /// The media route is down.
    MediaLost,
    /// Something on this side failed.
    Failed(CallError),
    /// This side refuses the call.
    Blocked(Block),
}

/// A transition the state machine does not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidTransition {
    pub from: CallState,
    pub input: CallInput,
}

impl fmt::Display for InvalidTransition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no transition from {:?} on {:?}", self.from, self.input)
    }
}

impl std::error::Error for InvalidTransition {}

impl CallState {
    /// The state a call starts in.
    #[must_use]
    pub fn initial(direction: CallDirection) -> Self {
        match direction {
            CallDirection::Incoming => Self::Ringing,
            CallDirection::Outgoing => Self::Calling,
        }
    }

    /// Over for good: no input moves it any more.
    #[must_use]
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Ended(_) | Self::Missed)
    }

    /// The call may carry media (the interface may hold devices open only in these states).
    #[must_use]
    pub fn has_media(self) -> bool {
        matches!(self, Self::Connecting | Self::Active | Self::Reconnecting)
    }

    /// The next state, or the reason there is none. The one place that knows the machine.
    ///
    /// # Errors
    /// [`InvalidTransition`] when the input does not apply in this state (every input of a
    /// terminal state).
    pub fn apply(self, input: CallInput) -> Result<Self, InvalidTransition> {
        use CallInput as I;
        use CallState as S;
        use EndReason as E;
        use RemoteEvent as R;
        let next = match (self, input) {
            // The person.
            (S::Ringing, I::Accept) => S::Connecting,
            (S::Ringing, I::Decline) => S::Ended(E::Declined),
            (S::Calling | S::Connecting | S::Active | S::Reconnecting, I::Hangup) => {
                S::Ended(E::Hangup)
            }
            // The other end.
            (S::Calling, I::Remote(R::Accepted)) => S::Connecting,
            (S::Ringing, I::Remote(R::Hangup)) => S::Missed,
            (S::Calling | S::Connecting | S::Active | S::Reconnecting, I::Remote(R::Hangup)) => {
                S::Ended(E::Hangup)
            }
            (S::Calling, I::Remote(R::Declined)) => S::Ended(E::Declined),
            (S::Calling, I::Remote(R::Busy)) => S::Ended(E::Busy),
            (S::Ringing, I::Remote(R::TimedOut)) => S::Missed,
            (S::Calling | S::Connecting | S::Reconnecting, I::Remote(R::TimedOut)) => {
                S::Ended(E::Timeout)
            }
            (s, I::Remote(R::Failed(e))) if !s.is_terminal() => S::Ended(E::Failed(e)),
            // The local timer.
            (S::Ringing, I::TimedOut) => S::Missed,
            (S::Calling | S::Connecting | S::Reconnecting, I::TimedOut) => S::Ended(E::Timeout),
            // The media route.
            (S::Connecting | S::Reconnecting, I::MediaUp) => S::Active,
            (S::Active, I::MediaLost) => S::Reconnecting,
            // Failure and refusal end any call that is not over.
            (s, I::Failed(e)) if !s.is_terminal() => S::Ended(E::Failed(e)),
            (s, I::Blocked(b)) if !s.is_terminal() => S::Ended(match b {
                Block::Policy => E::PolicyBlocked,
                Block::Privacy => E::PrivacyBlocked,
                Block::Network => E::NetworkBlocked,
            }),
            (from, input) => return Err(InvalidTransition { from, input }),
        };
        Ok(next)
    }
}

/// What a signalling message carries for the media process. The strings are SDP and ICE
/// candidate lines (RFC 8866, RFC 8839) exactly as the peer sent them; they are untrusted and
/// are checked by the media process's validator before an engine sees them.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallSignal {
    Offer(String),
    Answer(String),
    /// One candidate (`candidate:...` without the `a=` prefix).
    Candidate(String),
    /// The sender has no more candidates.
    EndOfCandidates,
}

impl CallSignal {
    /// The text it carries, for the length bound.
    #[must_use]
    pub fn text_len(&self) -> usize {
        match self {
            Self::Offer(s) | Self::Answer(s) | Self::Candidate(s) => s.len(),
            Self::EndOfCandidates => 0,
        }
    }
}

/// A STUN or TURN server the backend's service hands out for a call. The credential is secret
/// for the length of the call: `Debug` does not show it.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Eq)]
pub struct IceServer {
    /// `stun:host:port`, `turn:host:port?transport=udp|tcp`, `turns:host:port?transport=tcp`.
    pub urls: Vec<String>,
    pub username: Option<String>,
    pub credential: Option<String>,
}

impl fmt::Debug for IceServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IceServer")
            .field("urls", &self.urls)
            .field("username", &self.username.as_ref().map(|_| "<set>"))
            .field("credential", &self.credential.as_ref().map(|_| "<set>"))
            .finish()
    }
}

/// A participant of a call other than this account (a Talk session, a Matrix device).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CallPeer {
    /// The backend's id of this participant's session; names the media session and addresses a
    /// signal.
    pub id: String,
    pub name: String,
}

/// A call as the interface lists it.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CallInfo {
    pub id: CallId,
    pub conversation: ConversationId,
    pub direction: CallDirection,
    pub kind: CallKind,
    /// The caller of an incoming call, the callee of an outgoing one; the conversation's title
    /// for a group call. Plain text.
    pub peer: String,
    /// More than two people can be in it.
    pub group: bool,
    /// What the backend expects to reach; the real level arrives with `CallEvent::Security`.
    pub security: CallSecurity,
}

impl CallInfo {
    /// Whether every text is within [`MAX_CALL_TEXT`].
    #[must_use]
    pub fn is_sane(&self) -> bool {
        self.id.0.len() <= MAX_CALL_TEXT
            && self.conversation.0.len() <= MAX_CALL_TEXT
            && self.peer.len() <= MAX_CALL_TEXT
    }
}

/// What a hint about a call on a service says (see [`CallNotice`]).
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoticeKind {
    /// Somebody rings, and the person answers in the service's own program.
    Ringing,
    /// A call is running in the conversation (a group call, a Matrix room call); joining is not
    /// supported here.
    InProgress,
    /// A call in the conversation ended.
    Ended,
    /// A call nobody here answered.
    Missed,
}

/// A hint about a call on a service where this program cannot take part (Teams, Telegram, a Matrix
/// room call). It is only information: it has no `CallId`, the interface offers neither accept nor
/// decline for it ("incoming call on <service>, answer in the service's own program"), and it
/// never opens a device or a media session.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CallNotice {
    pub conversation: ConversationId,
    pub kind: CallKind,
    /// Who rings or started the call; plain text, may be empty when the service does not say.
    pub peer: String,
    pub what: NoticeKind,
}

impl CallNotice {
    /// Whether every text is within [`MAX_CALL_TEXT`].
    #[must_use]
    pub fn is_sane(&self) -> bool {
        self.conversation.0.len() <= MAX_CALL_TEXT && self.peer.len() <= MAX_CALL_TEXT
    }
}

/// What a backend tells about calls on its own (`Event::Call`).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallEvent {
    /// Somebody rings. The interface decides whether it rings here (focus, do not disturb,
    /// policy) and answers with `accept_call` or `decline_call`.
    Incoming(CallInfo),
    /// The other end changed the call.
    Remote { call: CallId, event: RemoteEvent },
    /// A signalling message from participant `peer` for the media process.
    Signal {
        call: CallId,
        peer: String,
        signal: CallSignal,
    },
    /// Somebody joined a group call.
    PeerJoined { call: CallId, peer: CallPeer },
    /// Somebody left a group call.
    PeerLeft { call: CallId, peer: String },
    /// The backend negotiated a protection level for the call (for example end-to-end keys).
    Security {
        call: CallId,
        security: CallSecurity,
    },
    /// The call's media goes through a media server (a selective forwarding unit): this side
    /// publishes in one media session of its own and *makes the offer* (also for an incoming
    /// call), and every participant announced by `PeerJoined` is received in one more media
    /// session whose offer comes from the server (`CallEvent::Signal` with that participant's
    /// `peer` id; an empty `peer` stays the published session). `PeerLeft` ends that session.
    MediaServer { call: CallId },
    /// A call this program cannot take part in; information only, never answerable. Appended
    /// last: the number of the variants before it is part of the wire format.
    Notice(CallNotice),
}

impl CallEvent {
    /// Whether the lengths are within the limits (the wire checks this on every frame).
    #[must_use]
    pub fn is_sane(&self) -> bool {
        let short = |s: &str| s.len() <= MAX_CALL_TEXT;
        match self {
            Self::Incoming(i) => i.is_sane(),
            Self::Remote { call, .. } => short(&call.0),
            Self::Signal { call, peer, signal } => {
                short(&call.0) && short(peer) && signal.text_len() <= MAX_SIGNAL_BYTES
            }
            Self::PeerJoined { call, peer } => {
                short(&call.0) && short(&peer.id) && short(&peer.name)
            }
            Self::PeerLeft { call, peer } => short(&call.0) && short(peer),
            Self::Security { call, .. } | Self::MediaServer { call } => short(&call.0),
            Self::Notice(n) => n.is_sane(),
        }
    }
}

/// Whether a list of ICE servers is within the limits.
#[must_use]
pub fn ice_servers_are_sane(servers: &[IceServer]) -> bool {
    let short = |s: &str| s.len() <= MAX_CALL_TEXT;
    servers.len() <= MAX_ICE_SERVERS
        && servers.iter().all(|s| {
            s.urls.len() <= MAX_ICE_URLS
                && s.urls.iter().all(|u| short(u))
                && s.username.as_deref().is_none_or(short)
                && s.credential.as_deref().is_none_or(short)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: [CallState; 11] = [
        CallState::Ringing,
        CallState::Calling,
        CallState::Connecting,
        CallState::Active,
        CallState::Reconnecting,
        CallState::Missed,
        CallState::Ended(EndReason::Hangup),
        CallState::Ended(EndReason::Declined),
        CallState::Ended(EndReason::Busy),
        CallState::Ended(EndReason::Timeout),
        CallState::Ended(EndReason::Failed(CallError::Ice)),
    ];

    fn inputs() -> Vec<CallInput> {
        let mut v = vec![
            CallInput::Accept,
            CallInput::Decline,
            CallInput::Hangup,
            CallInput::TimedOut,
            CallInput::MediaUp,
            CallInput::MediaLost,
            CallInput::Failed(CallError::Media),
            CallInput::Blocked(Block::Policy),
            CallInput::Blocked(Block::Privacy),
            CallInput::Blocked(Block::Network),
        ];
        for r in [
            RemoteEvent::Accepted,
            RemoteEvent::Hangup,
            RemoteEvent::Declined,
            RemoteEvent::Busy,
            RemoteEvent::TimedOut,
            RemoteEvent::Failed(CallError::Signaling),
        ] {
            v.push(CallInput::Remote(r));
        }
        v
    }

    /// The machine, written out a second time as a plain list, state by state.
    fn expected(from: CallState, input: CallInput) -> Option<CallState> {
        use CallInput as I;
        use CallState as S;
        use EndReason as E;
        use RemoteEvent as R;
        let live = !from.is_terminal();
        let blocked = |b| {
            S::Ended(match b {
                Block::Policy => E::PolicyBlocked,
                Block::Privacy => E::PrivacyBlocked,
                Block::Network => E::NetworkBlocked,
            })
        };
        match input {
            I::Failed(e) | I::Remote(R::Failed(e)) => live.then_some(S::Ended(E::Failed(e))),
            I::Blocked(b) => live.then(|| blocked(b)),
            I::Accept => (from == S::Ringing).then_some(S::Connecting),
            I::Decline => (from == S::Ringing).then_some(S::Ended(E::Declined)),
            I::Hangup => matches!(
                from,
                S::Calling | S::Connecting | S::Active | S::Reconnecting
            )
            .then_some(S::Ended(E::Hangup)),
            I::Remote(R::Accepted) => (from == S::Calling).then_some(S::Connecting),
            I::Remote(R::Hangup) => match from {
                S::Ringing => Some(S::Missed),
                S::Calling | S::Connecting | S::Active | S::Reconnecting => {
                    Some(S::Ended(E::Hangup))
                }
                _ => None,
            },
            I::Remote(R::Declined) => (from == S::Calling).then_some(S::Ended(E::Declined)),
            I::Remote(R::Busy) => (from == S::Calling).then_some(S::Ended(E::Busy)),
            I::Remote(R::TimedOut) | I::TimedOut => match from {
                S::Ringing => Some(S::Missed),
                S::Calling | S::Connecting | S::Reconnecting => Some(S::Ended(E::Timeout)),
                _ => None,
            },
            I::MediaUp => matches!(from, S::Connecting | S::Reconnecting).then_some(S::Active),
            I::MediaLost => (from == S::Active).then_some(S::Reconnecting),
        }
    }

    #[test]
    fn every_pair_of_state_and_input_matches_the_table() {
        let mut valid = 0;
        for from in STATES {
            for input in inputs() {
                let got = from.apply(input);
                match expected(from, input) {
                    Some(to) => {
                        assert_eq!(got, Ok(to), "{from:?} on {input:?}");
                        valid += 1;
                    }
                    None => assert_eq!(
                        got,
                        Err(InvalidTransition { from, input }),
                        "{from:?} on {input:?}"
                    ),
                }
            }
        }
        // Counted by hand, input by input: the number catches a silently added or lost
        // transition that both tables got wrong in the same way.
        assert_eq!(valid, 50);
    }

    #[test]
    fn terminal_states_take_no_input() {
        for from in STATES.into_iter().filter(|s| s.is_terminal()) {
            for input in inputs() {
                assert!(from.apply(input).is_err(), "{from:?} on {input:?}");
            }
        }
    }

    #[test]
    fn a_call_runs_from_the_ring_to_the_end() {
        let mut s = CallState::initial(CallDirection::Incoming);
        assert_eq!(s, CallState::Ringing);
        for (input, to) in [
            (CallInput::Accept, CallState::Connecting),
            (CallInput::MediaUp, CallState::Active),
            (CallInput::MediaLost, CallState::Reconnecting),
            (CallInput::MediaUp, CallState::Active),
            (CallInput::Hangup, CallState::Ended(EndReason::Hangup)),
        ] {
            s = s.apply(input).unwrap();
            assert_eq!(s, to);
        }
        let out = CallState::initial(CallDirection::Outgoing);
        assert_eq!(out, CallState::Calling);
        assert_eq!(
            out.apply(CallInput::Remote(RemoteEvent::Busy)),
            Ok(CallState::Ended(EndReason::Busy))
        );
    }

    #[test]
    fn media_is_open_only_while_the_call_has_media() {
        let with: Vec<_> = STATES.into_iter().filter(|s| s.has_media()).collect();
        assert_eq!(
            with,
            [
                CallState::Connecting,
                CallState::Active,
                CallState::Reconnecting
            ]
        );
    }

    #[test]
    fn security_levels_are_ordered_and_default_to_none() {
        assert_eq!(CallSecurity::default(), CallSecurity::None);
        assert!(CallSecurity::None < CallSecurity::TransportOnly);
        assert!(CallSecurity::TransportOnly < CallSecurity::EndToEnd);
    }

    #[test]
    fn the_credential_of_an_ice_server_is_not_in_its_debug_text() {
        let s = IceServer {
            urls: vec!["turn:turn.example.invalid:3478".into()],
            username: Some("user-secret-name".into()),
            credential: Some("hunter2-secret".into()),
        };
        let text = format!("{s:?}");
        assert!(!text.contains("hunter2") && !text.contains("user-secret"));
        assert!(text.contains("turn.example.invalid"));
    }

    #[test]
    fn oversized_texts_are_not_sane() {
        let big = "x".repeat(MAX_SIGNAL_BYTES + 1);
        let ev = |signal| CallEvent::Signal {
            call: CallId("c".into()),
            peer: "p".into(),
            signal,
        };
        assert!(ev(CallSignal::Offer("v=0".into())).is_sane());
        assert!(!ev(CallSignal::Offer(big)).is_sane());
        assert!(
            !CallEvent::PeerLeft {
                call: CallId("c".into()),
                peer: "p".repeat(MAX_CALL_TEXT + 1)
            }
            .is_sane()
        );
        let many: Vec<IceServer> = (0..=MAX_ICE_SERVERS)
            .map(|_| IceServer {
                urls: vec![],
                username: None,
                credential: None,
            })
            .collect();
        assert!(!ice_servers_are_sane(&many));
        assert!(ice_servers_are_sane(&many[..MAX_ICE_SERVERS]));
    }

    #[test]
    fn a_notice_is_bounded_and_has_no_call_id() {
        let notice = |peer: String| {
            CallEvent::Notice(CallNotice {
                conversation: ConversationId("c".into()),
                kind: CallKind::Audio,
                peer,
                what: NoticeKind::Ringing,
            })
        };
        assert!(notice("A".into()).is_sane());
        assert!(!notice("A".repeat(MAX_CALL_TEXT + 1)).is_sane());
    }
}
