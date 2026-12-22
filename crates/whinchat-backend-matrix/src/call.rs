// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One-to-one calls (Matrix `VoIP` version 1: `m.call.invite`, `answer`, `candidates`, `hangup`,
//! `reject`, `select_answer`, and `negotiate` for a new offer on a running call, such as an ICE
//! restart), as a pure state machine over JSON events.
//!
//! Nothing here touches the network or the SDK: [`Calls::on_event`] takes an event of a room
//! exactly as the sync delivers it (already decrypted) and says what to emit
//! ([`Action::Emit`], `Event::Call`) and what to send ([`Action::Send`]); the local side
//! ([`Calls::start`], [`Calls::local_signal`], [`Calls::hangup`] and friends) does the same.
//! `call_ops.rs` carries the actions out. Everything a room or a peer sends is untrusted: ids
//! and texts are bounded, a call only moves with events of its own room and its own peer, and
//! an invitation that is old, from somebody who is not in the room, from a room that does not
//! have exactly two members or in plain text inside an encrypted room is ignored.
//!
//! What this is *not*: the media of the call is DTLS-SRTP between the two programs, so the
//! protection is [`CallSecurity::TransportOnly`] even when the room is end-to-end encrypted
//! (that protects the signalling: the offer, the answer and the candidates, not the media).
//! `m.call.encryption_keys` and `MatrixRTC` (`org.matrix.msc3401.call.member`, `LiveKit`) are not
//! implemented; a room call of that kind is only reported as a hint ([`CallNotice`]).

use std::collections::{BTreeSet, HashMap};

use serde_json::{Value, json};
use whinchat_protocol::{
    CallDirection, CallError, CallEvent, CallId, CallInfo, CallKind, CallNotice, CallSecurity,
    CallSignal, ConversationId, Error, ErrorKind, NoticeKind, RemoteEvent, Result,
};

/// The `version` of the events this module speaks and understands. Version 0 (a number) is not.
pub const VERSION: &str = "1";
/// How long an invitation of ours is valid, in milliseconds.
pub const INVITE_LIFETIME_MS: i64 = 60_000;
/// The longest lifetime of somebody else's invitation that is believed.
const MAX_LIFETIME_MS: i64 = 120_000;
/// How long a renegotiation of ours (`m.call.negotiate`) is valid, in milliseconds.
pub const NEGOTIATE_LIFETIME_MS: i64 = 60_000;
/// The most renegotiations the peer may start or answer during one call (each gives the
/// candidates a fresh budget, so this bounds them too).
const MAX_NEGOTIATIONS: usize = 32;
/// How long a call waits for its offer after `start_call` before it is forgotten.
const OFFER_WAIT_MS: i64 = 30_000;
/// The longest Matrix user id (the specification says 255 bytes).
const MAX_USER_ID_BYTES: usize = 255;
/// How many calls exist at once.
pub const MAX_CALLS: usize = 8;
const MAX_ID_BYTES: usize = 128;
const MAX_SDP_BYTES: usize = whinchat_protocol::calls::MAX_SIGNAL_BYTES;
const MAX_CANDIDATE_BYTES: usize = 512;
/// The most candidates one `m.call.candidates` event carries (sent and taken).
const PER_EVENT: usize = 32;
/// The most candidates taken from the peer during one call.
const MAX_REMOTE_CANDIDATES: usize = 128;
/// The most candidates held until their sender is known (before the answer).
const MAX_EARLY: usize = 64;
const MAX_RTC_ROOMS: usize = 256;
const MAX_RTC_USERS: usize = 64;

/// Whether the media engine behind this backend can carry video: VP8 in `whinchat-media`
/// (`docs/video-codec.md`). Only from the start of a call: `m.call.negotiate` carries ICE restarts
/// here, not a new video section, so an audio call cannot become a video call. The camera goes off and on by stopping the track, and a
/// shared screen replaces the camera's picture on the same track (no new offer either).
pub const VIDEO: bool = true;

/// Event types of this module (others are not calls).
#[must_use]
pub fn is_call_type(kind: &str) -> bool {
    kind.starts_with("m.call.") || is_rtc_member(kind)
}

fn is_rtc_member(kind: &str) -> bool {
    matches!(kind, "org.matrix.msc3401.call.member" | "m.call.member")
}

/// What the caller of a handler has to do.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// Tell the interface.
    Emit(CallEvent),
    /// Send a room event (`m.call.*`). In an encrypted room the SDK encrypts it.
    Send {
        room: String,
        kind: &'static str,
        content: Value,
    },
}

/// What the glue knows about an event's room and sender, read from the SDK.
pub struct Facts<'a> {
    pub room: &'a str,
    /// The signed-in account.
    pub own: &'a str,
    /// Members that have joined the room.
    pub joined: u64,
    /// The sender has joined the room.
    pub sender_joined: bool,
    /// The room is encrypted.
    pub encrypted_room: bool,
    /// The event arrived encrypted (the SDK decrypted it).
    pub event_encrypted: bool,
    /// The name to show for the sender.
    pub sender_name: &'a str,
    /// The local clock, milliseconds since the Unix epoch.
    pub now_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Outgoing: the call exists, the offer is not made yet.
    Pending,
    /// Outgoing: the invitation is sent.
    Invited,
    /// Outgoing: an answer came.
    Connected,
    /// Incoming: rings.
    Ringing,
    /// Incoming: the person accepted, the answer is not made yet.
    Accepted,
    /// Incoming: the answer is sent.
    Answered,
}

struct Call {
    room: String,
    peer_user: String,
    incoming: bool,
    phase: Phase,
    /// Our party id for this call.
    party: String,
    /// The party of the peer that answered (outgoing) or invited (incoming).
    peer_party: Option<String>,
    /// When the invitation ends (local clock) or, for `Pending`, when the wait for the offer ends.
    until_ms: i64,
    /// The `a=mid` of our SDP, for the candidates.
    mid: String,
    /// Candidates to send; the empty string is the end-of-candidates mark.
    queue: Vec<String>,
    flush_armed: bool,
    /// Remote candidates before the answer, with the party that sent them.
    early: Vec<(String, String)>,
    remote_taken: usize,
    /// A renegotiation of ours waits for the peer's answer.
    awaiting_answer: bool,
    /// The peer renegotiated: our next answer goes out as `m.call.negotiate`.
    owe_answer: bool,
    /// Renegotiations taken from the peer.
    negotiations: usize,
}

/// The calls of one account, and the `MatrixRTC` rooms that were reported.
#[derive(Default)]
pub struct Calls {
    calls: HashMap<String, Call>,
    rtc: HashMap<String, BTreeSet<String>>,
    /// What running out of time produced; taken with [`Calls::drain`].
    deferred: Vec<Action>,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_ID_BYTES && !s.chars().any(char::is_control)
}

fn text<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    v.get(key).and_then(Value::as_str)
}

/// A random id (letters and digits).
fn random_id(len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut bytes = vec![0u8; len];
    // A system without randomness cannot make unguessable ids: the call then fails to start
    // (the caller turns the empty id into an error).
    if getrandom::fill(&mut bytes).is_err() {
        return String::new();
    }
    bytes
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(*b) % ALPHABET.len()]))
        .collect()
}

/// How old an event is, in milliseconds: the server's `unsigned.age` when it has one, else the
/// local clock against `origin_server_ts`; never negative.
fn age_ms(ev: &Value, now_ms: i64) -> i64 {
    if let Some(age) = ev.pointer("/unsigned/age").and_then(Value::as_i64) {
        return age.max(0);
    }
    ev.get("origin_server_ts")
        .and_then(Value::as_i64)
        .map_or(0, |ts| (now_ms - ts).max(0))
}

/// The `a=mid` value of the first media section of an SDP, `"0"` when it has none.
fn mid_of(sdp: &str) -> String {
    sdp.lines()
        .find_map(|l| l.trim_end().strip_prefix("a=mid:"))
        .filter(|m| !m.is_empty() && m.len() <= 64 && !m.chars().any(char::is_control))
        .map_or_else(|| "0".to_string(), str::to_string)
}

/// Video when the offer has a media section for it that is not rejected (port 0).
fn kind_of_sdp(sdp: &str) -> CallKind {
    let video = sdp.lines().any(|l| {
        l.strip_prefix("m=video ")
            .and_then(|r| r.split_whitespace().next())
            .is_some_and(|port| port != "0")
    });
    if video {
        CallKind::Video
    } else {
        CallKind::Audio
    }
}

fn reason_event(reason: Option<&str>) -> RemoteEvent {
    match reason {
        Some("user_busy") => RemoteEvent::Busy,
        Some("ice_failed" | "ice_timeout") => RemoteEvent::Failed(CallError::Ice),
        Some("user_media_failed") => RemoteEvent::Failed(CallError::Device),
        Some("invite_timeout") => RemoteEvent::TimedOut,
        _ => RemoteEvent::Hangup,
    }
}

impl Call {
    /// The invitation was answered: from now on either side may renegotiate.
    fn established(&self) -> bool {
        matches!(self.phase, Phase::Connected | Phase::Answered)
    }

    fn negotiate(&self, id: &str, kind: &str, sdp: &str) -> Action {
        self.send(
            id,
            "m.call.negotiate",
            json!({
                "lifetime": NEGOTIATE_LIFETIME_MS,
                "description": {"type": kind, "sdp": sdp},
            }),
        )
    }

    fn content(&self, id: &str, extra: Value) -> Value {
        let mut c = json!({"call_id": id, "party_id": self.party, "version": VERSION});
        if let (Some(m), Some(e)) = (c.as_object_mut(), extra.as_object()) {
            m.extend(e.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        c
    }

    fn send(&self, id: &str, kind: &'static str, extra: Value) -> Action {
        Action::Send {
            room: self.room.clone(),
            kind,
            content: self.content(id, extra),
        }
    }

    /// The candidates events for what is queued, when the phase allows sending.
    fn flush(&mut self, id: &str) -> Vec<Action> {
        self.flush_armed = false;
        if !matches!(
            self.phase,
            Phase::Invited | Phase::Connected | Phase::Answered
        ) {
            return Vec::new();
        }
        let queue = std::mem::take(&mut self.queue);
        queue
            .chunks(PER_EVENT)
            .map(|chunk| {
                let list: Vec<Value> = chunk
                    .iter()
                    .map(|c| {
                        if c.is_empty() {
                            json!({"candidate": ""})
                        } else {
                            json!({"candidate": c, "sdpMid": self.mid, "sdpMLineIndex": 0})
                        }
                    })
                    .collect();
                self.send(id, "m.call.candidates", json!({"candidates": list}))
            })
            .collect()
    }
}

/// What a local signal asks of the glue besides the events to send.
#[derive(Debug, PartialEq)]
pub struct Local {
    pub actions: Vec<Action>,
    /// A candidate waits: the glue sends the queue after a short delay (once per call).
    pub arm_flush: bool,
}

fn gone() -> Error {
    Error::new(ErrorKind::NotFound, "The call is over")
}

impl Calls {
    /// How many calls exist.
    #[cfg(any(test, fuzzing))]
    pub fn len(&self) -> usize {
        self.calls.len()
    }

    // ---- the person ----

    /// Starts an outgoing call to `peer` in `room`. The invitation goes out with the offer
    /// (`local_signal`).
    ///
    /// # Errors
    /// `Unsupported` for video, `InvalidInput` when a call exists in the room or too many
    /// exist, `Service` without randomness.
    pub fn start(
        &mut self,
        room: &str,
        peer: &str,
        peer_name: &str,
        kind: CallKind,
        now_ms: i64,
    ) -> Result<CallInfo> {
        if kind == CallKind::Video && !VIDEO {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "Video calls are not available",
            ));
        }
        self.expire(now_ms);
        if self.calls.len() >= MAX_CALLS || self.calls.values().any(|c| c.room == room) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "There is already a call in this chat",
            ));
        }
        let (id, party) = (random_id(24), random_id(12));
        if id.is_empty() || party.is_empty() {
            return Err(Error::new(ErrorKind::Service, "No random numbers"));
        }
        self.calls.insert(
            id.clone(),
            Call {
                room: room.to_string(),
                peer_user: peer.to_string(),
                incoming: false,
                phase: Phase::Pending,
                party,
                peer_party: None,
                until_ms: now_ms + OFFER_WAIT_MS,
                mid: "0".into(),
                queue: Vec::new(),
                flush_armed: false,
                early: Vec::new(),
                remote_taken: 0,
                awaiting_answer: false,
                owe_answer: false,
                negotiations: 0,
            },
        );
        Ok(CallInfo {
            id: CallId(id),
            conversation: ConversationId(room.to_string()),
            direction: CallDirection::Outgoing,
            kind,
            peer: peer_name.chars().take(128).collect(),
            group: false,
            security: CallSecurity::TransportOnly,
        })
    }

    /// The person accepts a ringing call; the answer follows with `local_signal`.
    ///
    /// # Errors
    /// `NotFound` when the call is over, expired or not ringing.
    pub fn accept(&mut self, id: &str, now_ms: i64) -> Result<()> {
        self.expire(now_ms);
        match self.calls.get_mut(id) {
            Some(c) if c.incoming && c.phase == Phase::Ringing => {
                c.phase = Phase::Accepted;
                Ok(())
            }
            _ => Err(gone()),
        }
    }

    /// The person declines a ringing call (`m.call.reject`). A call that is over is no error.
    pub fn decline(&mut self, id: &str) -> Vec<Action> {
        match self.calls.remove(id) {
            Some(c) if c.incoming && matches!(c.phase, Phase::Ringing | Phase::Accepted) => {
                vec![c.send(id, "m.call.reject", json!({}))]
            }
            Some(c) => c.hangup_event(id),
            None => Vec::new(),
        }
    }

    /// Ends a call (`m.call.hangup`, or `m.call.reject` for a call that was never answered).
    /// A call that is over, or an invitation that was never sent, sends nothing.
    pub fn hangup(&mut self, id: &str) -> Vec<Action> {
        self.decline(id)
    }

    /// The offer, answer or a candidate of our media process.
    ///
    /// # Errors
    /// `NotFound` when the call is over; `InvalidInput` when the signal does not fit the state
    /// of the call or is out of bounds.
    pub fn local_signal(&mut self, id: &str, signal: &CallSignal, now_ms: i64) -> Result<Local> {
        self.expire(now_ms);
        let call = self.calls.get_mut(id).ok_or_else(gone)?;
        let bad = || Error::new(ErrorKind::InvalidInput, "Not what this call is waiting for");
        let mut actions = Vec::new();
        match signal {
            CallSignal::Offer(sdp) if !call.incoming && call.phase == Phase::Pending => {
                if sdp.is_empty() || sdp.len() > MAX_SDP_BYTES {
                    return Err(bad());
                }
                call.mid = mid_of(sdp);
                call.phase = Phase::Invited;
                call.until_ms = now_ms + INVITE_LIFETIME_MS;
                actions.push(call.send(
                    id,
                    "m.call.invite",
                    json!({
                        "lifetime": INVITE_LIFETIME_MS,
                        "offer": {"type": "offer", "sdp": sdp},
                        "invitee": call.peer_user,
                    }),
                ));
                actions.extend(call.flush(id));
            }
            CallSignal::Answer(sdp) if call.incoming && call.phase == Phase::Accepted => {
                if sdp.is_empty() || sdp.len() > MAX_SDP_BYTES {
                    return Err(bad());
                }
                call.mid = mid_of(sdp);
                call.phase = Phase::Answered;
                actions.push(call.send(
                    id,
                    "m.call.answer",
                    json!({"answer": {"type": "answer", "sdp": sdp}}),
                ));
                actions.extend(call.flush(id));
            }
            // A new offer on a running call (an ICE restart) and the answer to the peer's.
            CallSignal::Offer(sdp) if call.established() => {
                if sdp.is_empty() || sdp.len() > MAX_SDP_BYTES {
                    return Err(bad());
                }
                call.awaiting_answer = true;
                actions.push(call.negotiate(id, "offer", sdp));
            }
            CallSignal::Answer(sdp) if call.owe_answer && call.established() => {
                if sdp.is_empty() || sdp.len() > MAX_SDP_BYTES {
                    return Err(bad());
                }
                call.owe_answer = false;
                actions.push(call.negotiate(id, "answer", sdp));
            }
            CallSignal::Candidate(c) => {
                if c.is_empty() || c.len() > MAX_CANDIDATE_BYTES || c.chars().any(char::is_control)
                {
                    return Err(bad());
                }
                if call.queue.len() >= MAX_REMOTE_CANDIDATES {
                    return Err(bad());
                }
                call.queue.push(c.clone());
            }
            CallSignal::EndOfCandidates => call.queue.push(String::new()),
            _ => return Err(bad()),
        }
        // A full batch, or the end mark, goes out now; the rest after a short delay.
        let sendable = matches!(
            call.phase,
            Phase::Invited | Phase::Connected | Phase::Answered
        );
        let end = matches!(signal, CallSignal::EndOfCandidates);
        if sendable && (end || call.queue.len() >= PER_EVENT) {
            actions.extend(call.flush(id));
        }
        let arm_flush = sendable && !call.queue.is_empty() && !call.flush_armed;
        if arm_flush {
            call.flush_armed = true;
        }
        Ok(Local { actions, arm_flush })
    }

    /// Sends what is queued (the timer of the glue).
    pub fn flush(&mut self, id: &str) -> Vec<Action> {
        self.calls
            .get_mut(id)
            .map_or_else(Vec::new, |c| c.flush(id))
    }

    // ---- time ----

    /// What running out of time produced since the last call (see [`Calls::expire`]).
    pub fn drain(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.deferred)
    }

    /// Drops what ran out: a ringing invitation (the interface learns it as a missed call), an
    /// invitation of ours nobody answered (hangup with `invite_timeout`) and an offer that never
    /// came. The actions wait for [`Calls::drain`].
    pub fn expire(&mut self, now_ms: i64) {
        let mut out = Vec::new();
        let due: Vec<String> = self
            .calls
            .iter()
            .filter(|(_, c)| now_ms >= c.until_ms)
            .filter(|(_, c)| {
                matches!(
                    c.phase,
                    Phase::Pending | Phase::Invited | Phase::Ringing | Phase::Accepted
                )
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            let Some(c) = self.calls.remove(&id) else {
                continue;
            };
            match c.phase {
                Phase::Pending => {}
                Phase::Invited => {
                    out.push(c.send(&id, "m.call.hangup", json!({"reason": "invite_timeout"})));
                    out.push(Action::Emit(CallEvent::Remote {
                        call: CallId(id),
                        event: RemoteEvent::TimedOut,
                    }));
                }
                _ => out.push(Action::Emit(CallEvent::Remote {
                    call: CallId(id),
                    event: RemoteEvent::TimedOut,
                })),
            }
        }
        self.deferred.extend(out);
    }

    // ---- the room ----

    /// One event of a room's timeline. Anything that is not a well-formed call event of version
    /// 1 from a member of a two-person room does nothing.
    pub fn on_event(&mut self, ev: &Value, f: &Facts<'_>) -> Vec<Action> {
        self.expire(f.now_ms);
        let mut out = self.drain();
        let Some(kind) = text(ev, "type") else {
            return out;
        };
        if is_rtc_member(kind) {
            out.extend(self.rtc_hint(ev, f));
            return out;
        }
        let Some(kind) = kind.strip_prefix("m.call.") else {
            return out;
        };
        let (Some(sender), Some(content)) = (text(ev, "sender"), ev.get("content")) else {
            return out;
        };
        // A Matrix user id is at most 255 bytes; a longer one would make an event the wire refuses.
        if sender.len() > MAX_USER_ID_BYTES {
            return out;
        }
        let (Some(id), Some(party)) = (text(content, "call_id"), text(content, "party_id")) else {
            return out;
        };
        // Only version 1 (a string); version 0 (a number) is another protocol.
        if text(content, "version") != Some(VERSION) || !valid_id(id) || !valid_id(party) {
            return out;
        }
        // Not a member, or a plain event in an encrypted room (a server could inject it).
        if !f.sender_joined || (f.encrypted_room && !f.event_encrypted) {
            return out;
        }
        if sender == f.own {
            out.extend(self.own_device(kind, id, party));
            return out;
        }
        if kind == "invite" {
            out.extend(self.invite(ev, content, sender, id, party, f));
            return out;
        }
        let Some(call) = self.calls.get(id) else {
            return out;
        };
        // The room and the peer of the call, nothing else, may move it.
        if call.room != f.room || call.peer_user != sender {
            return out;
        }
        match kind {
            "answer" => out.extend(self.answer(content, id, party)),
            "candidates" => out.extend(self.candidates(content, id, party)),
            "negotiate" => out.extend(self.negotiate(ev, content, id, party, f.now_ms)),
            "hangup" | "reject" => {
                out.extend(self.ended(kind, text(content, "reason"), id, party));
            }
            "select_answer" => {
                // Another device of ours was chosen: this one stops ringing.
                if text(content, "selected_party_id").is_some_and(|p| p != call.party) {
                    self.calls.remove(id);
                    out.push(remote(id, RemoteEvent::Hangup));
                }
            }
            // The rest (`sdp_stream_metadata_changed`, ...) is not supported: ignored.
            _ => {}
        }
        out
    }

    /// An event of one of our own other devices: it answered, rejected or ended a call that
    /// rings here, so it stops ringing.
    fn own_device(&mut self, kind: &str, id: &str, party: &str) -> Vec<Action> {
        let ours = self
            .calls
            .get(id)
            .is_some_and(|c| c.incoming && c.phase == Phase::Ringing && c.party != party);
        if ours && matches!(kind, "answer" | "reject" | "hangup") {
            self.calls.remove(id);
            return vec![remote(id, RemoteEvent::Hangup)];
        }
        Vec::new()
    }

    fn invite(
        &mut self,
        ev: &Value,
        content: &Value,
        sender: &str,
        id: &str,
        party: &str,
        f: &Facts<'_>,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        // Exactly two people in the room; for more, this is not a 1:1 call.
        if f.joined != 2 {
            return out;
        }
        // For somebody else: another user, or (a different account of this one).
        if text(content, "invitee").is_some_and(|i| i != f.own) {
            return out;
        }
        let lifetime = content
            .get("lifetime")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .clamp(0, MAX_LIFETIME_MS);
        let age = age_ms(ev, f.now_ms);
        if lifetime == 0 || age >= lifetime {
            return out;
        }
        let Some(sdp) = content
            .get("offer")
            .filter(|o| text(o, "type") == Some("offer"))
            .and_then(|o| text(o, "sdp"))
            .filter(|s| !s.is_empty() && s.len() <= MAX_SDP_BYTES)
        else {
            return out;
        };
        // The same invitation again (a sync that repeats it), or a call id that is taken.
        if self.calls.contains_key(id) || self.calls.len() >= MAX_CALLS {
            return out;
        }
        // Another call in this room: only our own unanswered invitation is a glare, anything
        // else running here is a call too many.
        let mut ours = None;
        for (k, c) in &self.calls {
            if c.room != f.room {
                continue;
            }
            if c.incoming || !matches!(c.phase, Phase::Pending | Phase::Invited) {
                return out;
            }
            ours = Some(k.clone());
        }
        if let Some(ours) = ours {
            // Glare: both rang at once. The smaller user id keeps its call; the other gives up
            // its own and the person is asked about the winner's.
            if f.own < sender {
                return out;
            }
            if let Some(call) = self.calls.remove(&ours) {
                if call.phase == Phase::Invited {
                    out.push(call.send(&ours, "m.call.hangup", json!({"reason": "user_hangup"})));
                }
                out.push(remote(&ours, RemoteEvent::Hangup));
            }
        }
        self.calls.insert(
            id.to_string(),
            Call {
                room: f.room.to_string(),
                peer_user: sender.to_string(),
                incoming: true,
                phase: Phase::Ringing,
                party: random_id(12),
                peer_party: Some(party.to_string()),
                until_ms: f.now_ms + lifetime - age,
                mid: "0".into(),
                queue: Vec::new(),
                flush_armed: false,
                early: Vec::new(),
                remote_taken: 0,
                awaiting_answer: false,
                owe_answer: false,
                negotiations: 0,
            },
        );
        // (An empty own party id means there are no random numbers: the call cannot be answered.)
        if self.calls[id].party.is_empty() {
            self.calls.remove(id);
            return out;
        }
        out.push(Action::Emit(CallEvent::Incoming(CallInfo {
            id: CallId(id.to_string()),
            conversation: ConversationId(f.room.to_string()),
            direction: CallDirection::Incoming,
            kind: kind_of_sdp(sdp),
            peer: f.sender_name.chars().take(128).collect(),
            group: false,
            security: CallSecurity::TransportOnly,
        })));
        out.push(Action::Emit(CallEvent::Signal {
            call: CallId(id.to_string()),
            peer: sender.to_string(),
            signal: CallSignal::Offer(sdp.to_string()),
        }));
        out
    }

    fn answer(&mut self, content: &Value, id: &str, party: &str) -> Vec<Action> {
        let Some(call) = self.calls.get_mut(id) else {
            return Vec::new();
        };
        // Only the first answer to an invitation of ours counts.
        if call.incoming || call.phase != Phase::Invited {
            return Vec::new();
        }
        let Some(sdp) = content
            .get("answer")
            .filter(|a| text(a, "type") == Some("answer"))
            .and_then(|a| text(a, "sdp"))
            .filter(|s| !s.is_empty() && s.len() <= MAX_SDP_BYTES)
        else {
            return Vec::new();
        };
        call.phase = Phase::Connected;
        call.peer_party = Some(party.to_string());
        let mut out = vec![
            call.send(
                id,
                "m.call.select_answer",
                json!({"selected_party_id": party}),
            ),
            remote(id, RemoteEvent::Accepted),
            Action::Emit(CallEvent::Signal {
                call: CallId(id.to_string()),
                peer: call.peer_user.clone(),
                signal: CallSignal::Answer(sdp.to_string()),
            }),
        ];
        let early = std::mem::take(&mut call.early);
        for (p, c) in early {
            if p == party {
                out.push(signal(id, &call.peer_user, candidate_signal(&c)));
            }
        }
        out.extend(call.flush(id));
        out
    }

    /// `m.call.negotiate`: a new offer of the peer on the running call (an ICE restart, for
    /// instance), or its answer to ours. Only the party in the call, only once the invitation
    /// was answered, only within its lifetime, and only an answer we wait for.
    fn negotiate(
        &mut self,
        ev: &Value,
        content: &Value,
        id: &str,
        party: &str,
        now_ms: i64,
    ) -> Vec<Action> {
        let Some(call) = self.calls.get_mut(id) else {
            return Vec::new();
        };
        if call.peer_party.as_deref() != Some(party)
            || !call.established()
            || call.negotiations >= MAX_NEGOTIATIONS
        {
            return Vec::new();
        }
        let lifetime = content
            .get("lifetime")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .clamp(0, MAX_LIFETIME_MS);
        if lifetime == 0 || age_ms(ev, now_ms) >= lifetime {
            return Vec::new();
        }
        let Some(description) = content.get("description") else {
            return Vec::new();
        };
        let Some(sdp) = text(description, "sdp")
            .filter(|s| !s.is_empty() && s.len() <= MAX_SDP_BYTES)
            .map(str::to_string)
        else {
            return Vec::new();
        };
        let new = match text(description, "type") {
            Some("offer") => {
                call.owe_answer = true;
                CallSignal::Offer(sdp)
            }
            Some("answer") if call.awaiting_answer => {
                call.awaiting_answer = false;
                CallSignal::Answer(sdp)
            }
            _ => return Vec::new(),
        };
        call.negotiations += 1;
        // The candidates of the new round get a budget of their own.
        call.remote_taken = 0;
        vec![signal(id, &call.peer_user, new)]
    }

    fn candidates(&mut self, content: &Value, id: &str, party: &str) -> Vec<Action> {
        let Some(call) = self.calls.get_mut(id) else {
            return Vec::new();
        };
        let Some(list) = content.get("candidates").and_then(Value::as_array) else {
            return Vec::new();
        };
        let known = call.peer_party.as_deref();
        let before_answer = known.is_none() && !call.incoming && call.phase == Phase::Invited;
        if known.is_some_and(|k| k != party) || (known.is_none() && !before_answer) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for item in list.iter().take(PER_EVENT) {
            let Some(c) = text(item, "candidate") else {
                continue;
            };
            if c.len() > MAX_CANDIDATE_BYTES || c.chars().any(char::is_control) {
                continue;
            }
            if before_answer {
                if call.early.len() < MAX_EARLY {
                    call.early.push((party.to_string(), c.to_string()));
                }
                continue;
            }
            if call.remote_taken >= MAX_REMOTE_CANDIDATES {
                break;
            }
            call.remote_taken += 1;
            out.push(signal(id, &call.peer_user, candidate_signal(c)));
        }
        out
    }

    fn ended(&mut self, kind: &str, reason: Option<&str>, id: &str, party: &str) -> Vec<Action> {
        let Some(call) = self.calls.get(id) else {
            return Vec::new();
        };
        // A party that is not the one in the call (another device of the peer that never
        // answered) does not end it.
        // (With no party yet, an invitation of ours nobody answered, any device of the peer may
        // decline it.)
        if call.peer_party.as_deref().is_some_and(|p| p != party) {
            return Vec::new();
        }
        let event = if kind == "reject" {
            RemoteEvent::Declined
        } else {
            reason_event(reason)
        };
        self.calls.remove(id);
        vec![remote(id, event)]
    }

    // ---- MatrixRTC (hint only) ----

    /// `org.matrix.msc3401.call.member`: somebody is in (or left) a room call that this program
    /// cannot join. Reported once per change of the room, as a [`CallNotice`].
    fn rtc_hint(&mut self, ev: &Value, f: &Facts<'_>) -> Vec<Action> {
        let (Some(sender), Some(content)) = (text(ev, "sender"), ev.get("content")) else {
            return Vec::new();
        };
        if sender == f.own || !f.sender_joined || (f.encrypted_room && !f.event_encrypted) {
            return Vec::new();
        }
        let left = content.as_object().is_none_or(|o| {
            o.is_empty()
                || o.get("memberships")
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty)
        });
        // A membership that ran out is not news (one without an end is believed for an hour).
        let limit = content
            .get("expires")
            .and_then(Value::as_i64)
            .filter(|e| *e > 0)
            .unwrap_or(3_600_000);
        if !left && age_ms(ev, f.now_ms) > limit {
            return Vec::new();
        }
        if !self.rtc.contains_key(f.room) && self.rtc.len() >= MAX_RTC_ROOMS {
            return Vec::new();
        }
        let users = self.rtc.entry(f.room.to_string()).or_default();
        let was_empty = users.is_empty();
        if left {
            users.remove(sender);
        } else if users.len() < MAX_RTC_USERS {
            users.insert(sender.to_string());
        }
        let what = match (was_empty, users.is_empty()) {
            (true, false) => NoticeKind::InProgress,
            (false, true) => NoticeKind::Ended,
            _ => return Vec::new(),
        };
        if users.is_empty() {
            self.rtc.remove(f.room);
        }
        vec![Action::Emit(CallEvent::Notice(CallNotice {
            conversation: ConversationId(f.room.to_string()),
            // Whether a room call carries video is not known here; audio is the placeholder.
            kind: CallKind::Audio,
            peer: f.sender_name.chars().take(128).collect(),
            what,
        }))]
    }
}

impl Call {
    /// The event that ends a call we were in.
    fn hangup_event(&self, id: &str) -> Vec<Action> {
        // An invitation that was never sent, or an incoming call nobody answered: nothing to say.
        match self.phase {
            Phase::Invited | Phase::Connected | Phase::Answered => {
                vec![self.send(id, "m.call.hangup", json!({"reason": "user_hangup"}))]
            }
            _ => Vec::new(),
        }
    }
}

fn remote(id: &str, event: RemoteEvent) -> Action {
    Action::Emit(CallEvent::Remote {
        call: CallId(id.to_string()),
        event,
    })
}

fn signal(id: &str, peer: &str, signal: CallSignal) -> Action {
    Action::Emit(CallEvent::Signal {
        call: CallId(id.to_string()),
        peer: peer.to_string(),
        signal,
    })
}

/// The empty candidate is the end mark.
fn candidate_signal(c: &str) -> CallSignal {
    if c.is_empty() {
        CallSignal::EndOfCandidates
    } else {
        CallSignal::Candidate(c.trim_start_matches("a=").to_string())
    }
}

/// The STUN and TURN servers of a `/voip/turnServer` answer, and how long they are good for.
/// Only `stun:`, `stuns:`, `turn:` and `turns:` addresses are taken; the rest is dropped. An
/// answer without addresses (a server with no TURN) gives no servers and is not an error.
#[must_use]
pub fn turn_servers(body: &[u8]) -> Option<(Vec<whinchat_protocol::IceServer>, u64)> {
    use whinchat_protocol::calls::{MAX_CALL_TEXT, MAX_ICE_URLS};
    let v: Value = serde_json::from_slice(body).ok()?;
    let ttl = v
        .get("ttl")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(86_400);
    let urls: Vec<String> = v
        .get("uris")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|u| {
            ["stun:", "stuns:", "turn:", "turns:"]
                .iter()
                .any(|p| u.starts_with(p))
                && u.len() <= MAX_CALL_TEXT
                && !u.chars().any(|c| c.is_control() || c.is_whitespace())
        })
        .take(MAX_ICE_URLS)
        .map(str::to_string)
        .collect();
    if urls.is_empty() {
        return Some((Vec::new(), ttl));
    }
    let short = |k: &str| {
        text(&v, k)
            .filter(|s| s.len() <= MAX_CALL_TEXT)
            .map(str::to_string)
    };
    Some((
        vec![whinchat_protocol::IceServer {
            urls,
            username: short("username"),
            credential: short("password"),
        }],
        ttl,
    ))
}

#[cfg(test)]
mod tests;
