//! The demo account's calls: a peer that plays along, so the call interface and the synthetic
//! media engine can be tried without a service, a device or a network.
//!
//! An outgoing call is answered by a scripted peer once the offer has been sent; an incoming
//! call rings when the run asked for it (`script_incoming_call`, or `with_incoming_call` in
//! tests) and brings its offer. Every SDP and candidate comes from the synthetic engine's
//! samples (documentation addresses), so the media process's validator accepts them. The
//! account that shows the post-quantum level reports end-to-end protection for the call: it is
//! a demo and says what a real backend of that level would negotiate.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use whinchat_media::proto::SdpKind;
use whinchat_media::synthetic::{SAMPLE_CANDIDATE, sample_sdp};
use whinchat_protocol::{
    CallDirection, CallEvent, CallId, CallInfo, CallKind, CallSecurity, CallSignal, ConversationId,
    ConversationKind, Error, ErrorKind, Event, IceServer, RemoteEvent, Result,
};

use super::{DemoLevel, Shared, lock};

/// How many calls the demo keeps track of at once (the hub allows fewer).
const MAX_LIVE: usize = 16;

/// What the demo run was asked to play: ring the first account once, after this long.
static INCOMING: OnceLock<(Duration, CallKind)> = OnceLock::new();

/// Makes the first demo account ring once, `after` the start of its event stream. Call it before
/// the accounts start; only the first call counts.
pub fn script_incoming_call(after: Duration, kind: CallKind) {
    let _ = INCOMING.set((after, kind));
}

/// What the run asked for, for the first demo account.
pub(super) fn scripted_ring(first_account: bool) -> Option<(Instant, CallKind)> {
    let (after, kind) = *INCOMING.get()?;
    first_account.then(|| (Instant::now() + after, kind))
}

/// The calls of a demo account.
#[derive(Default)]
pub(super) struct Calls {
    next: u32,
    live: Vec<(CallId, CallDirection)>,
    /// When the account rings and with what.
    ring: Option<(Instant, CallKind)>,
}

impl Calls {
    #[cfg(test)]
    pub fn ring_is_spent(&self) -> bool {
        self.ring.is_none()
    }

    pub fn with_ring(ring: Option<(Instant, CallKind)>) -> Self {
        Self {
            ring,
            ..Self::default()
        }
    }
}

impl Shared {
    pub(super) fn call_security(&self) -> CallSecurity {
        if self.level == DemoLevel::Quantum {
            CallSecurity::EndToEnd
        } else {
            CallSecurity::TransportOnly
        }
    }

    fn signal(call: &CallId, signal: CallSignal) -> Event {
        Event::Call(CallEvent::Signal {
            call: call.clone(),
            peer: "Demo".into(),
            signal,
        })
    }

    /// The scripted peer's first words: an offer and its candidates.
    fn ring_events(
        &self,
        id: &CallId,
        conversation: ConversationId,
        peer: &str,
        kind: CallKind,
    ) -> Vec<Event> {
        let info = CallInfo {
            id: id.clone(),
            conversation,
            direction: CallDirection::Incoming,
            kind,
            peer: peer.to_string(),
            group: false,
            security: self.call_security(),
        };
        vec![
            Event::Call(CallEvent::Incoming(info)),
            Self::signal(
                id,
                CallSignal::Offer(sample_sdp(SdpKind::Offer, kind == CallKind::Video)),
            ),
            Self::signal(id, CallSignal::Candidate(SAMPLE_CANDIDATE.into())),
            Self::signal(id, CallSignal::EndOfCandidates),
        ]
    }

    /// An outgoing call to a conversation of this account.
    pub(super) fn start_call(
        &self,
        conversation: &ConversationId,
        kind: CallKind,
    ) -> Result<CallInfo> {
        let mut d = lock(&self.data);
        Self::require_sign_in(&d)?;
        let conv = d
            .convs
            .iter()
            .find(|c| c.info.id == *conversation)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such conversation"))?;
        if conv.info.kind == ConversationKind::Notes {
            return Err(Error::new(ErrorKind::InvalidInput, "nobody to call"));
        }
        let peer = conv.info.title.clone();
        let group = matches!(
            conv.info.kind,
            ConversationKind::Group | ConversationKind::Channel
        );
        if d.calls.live.len() >= MAX_LIVE {
            return Err(Error::new(ErrorKind::RateLimited, "too many calls"));
        }
        d.calls.next += 1;
        let id = CallId(format!("demo-out-{}", d.calls.next));
        d.calls.live.push((id.clone(), CallDirection::Outgoing));
        Ok(CallInfo {
            id,
            conversation: conversation.clone(),
            direction: CallDirection::Outgoing,
            kind,
            peer,
            group,
            // What this account can reach; the call shows it only once it is negotiated.
            security: CallSecurity::None,
        })
    }

    pub(super) fn accept_call(&self, call: &CallId) -> Result<()> {
        let mut d = lock(&self.data);
        Self::require_sign_in(&d)?;
        if !d.calls.live.iter().any(|(c, _)| c == call) {
            return Err(Error::new(ErrorKind::NotFound, "no such call"));
        }
        let level = self.call_security();
        if level == CallSecurity::EndToEnd {
            d.outbox.push(Event::Call(CallEvent::Security {
                call: call.clone(),
                security: level,
            }));
        }
        Ok(())
    }

    /// Ends a call of this side (declined, hung up).
    pub(super) fn end_call(&self, call: &CallId) -> Result<()> {
        let mut d = lock(&self.data);
        Self::require_sign_in(&d)?;
        d.calls.live.retain(|(c, _)| c != call);
        Ok(())
    }

    /// What the local media process sent: the scripted peer answers an offer.
    pub(super) fn call_signal(&self, call: &CallId, signal: &CallSignal) -> Result<()> {
        let mut d = lock(&self.data);
        Self::require_sign_in(&d)?;
        let Some((_, CallDirection::Outgoing)) = d.calls.live.iter().find(|(c, _)| c == call)
        else {
            return Ok(());
        };
        if let CallSignal::Offer(sdp) = signal {
            let video = sdp.contains("m=video");
            let security = self.call_security();
            d.outbox.extend([
                Event::Call(CallEvent::Remote {
                    call: call.clone(),
                    event: RemoteEvent::Accepted,
                }),
                Self::signal(call, CallSignal::Answer(sample_sdp(SdpKind::Answer, video))),
                Self::signal(call, CallSignal::Candidate(SAMPLE_CANDIDATE.into())),
                Self::signal(call, CallSignal::EndOfCandidates),
            ]);
            if security == CallSecurity::EndToEnd {
                d.outbox.push(Event::Call(CallEvent::Security {
                    call: call.clone(),
                    security,
                }));
            }
        }
        Ok(())
    }

    pub(super) fn ice_servers() -> Vec<IceServer> {
        vec![IceServer {
            urls: vec!["stun:stun.example.invalid:3478".into()],
            username: None,
            credential: None,
        }]
    }

    /// The scripted incoming call, when its time has come (once).
    pub(super) fn due_ring(&self) -> Vec<Event> {
        let mut d = lock(&self.data);
        let Some((at, kind)) = d.calls.ring else {
            return Vec::new();
        };
        if Instant::now() < at {
            return Vec::new();
        }
        d.calls.ring = None;
        let Some(conv) = d
            .convs
            .iter()
            .find(|c| c.info.kind == ConversationKind::Direct)
        else {
            return Vec::new();
        };
        let (conversation, peer) = (conv.info.id.clone(), conv.info.title.clone());
        d.calls.next += 1;
        let id = CallId(format!("demo-in-{}", d.calls.next));
        d.calls.live.push((id.clone(), CallDirection::Incoming));
        drop(d);
        self.ring_events(&id, conversation, &peer, kind)
    }
}
