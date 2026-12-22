// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Voice and video calls for Nextcloud Talk (`docs/talk.md`, `docs/calls-architecture.md`).
//!
//! The backend carries the *signaling* of a call and nothing else: the media is made by the
//! media process, which the interface starts (the backend never sees a frame, a device or a
//! media socket). What the backend does:
//!
//! * **Ring** (`ring_events`): the room list says `hasCall` and the account's own in-call flags;
//!   a call that starts while the stream runs is announced as `CallEvent::Incoming`, one that
//!   ends before it was answered as `Remote { Hangup }` (a missed call).
//! * **Join** (`start_call`, `accept_call`): joins the conversation as a session, then the call
//!   with the flags *in call*, *audio*, and *video* when it is a video call.
//! * **Signaling**: through the server's *internal* signaling (long poll of
//!   `signaling/{token}`; offers, answers and candidates go from session to session) or, when the
//!   server has a high-performance backend, through its WebSocket (`crate::hpb`).
//! * **Leave** (`hangup`): leaves the call and the conversation's session.
//!
//! Talk has no way to refuse a call: `decline_call` only stops the ring here (the caller sees
//! nothing, as with any other Talk client that dismisses the notification). The call id is the
//! room token: a room has one call.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use whinchat_protocol::calls::ice_servers_are_sane;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    CallDirection, CallEvent, CallId, CallInfo, CallKind, CallSecurity, CallSignal, ConversationId,
    DataCategory, Error, ErrorKind, Event, IceServer, RemoteEvent, Result,
};

use crate::actions::TalkCaps;
use crate::callwire::{
    self, CallMessage, CallSettings, MsgKind, Participant, Pulled, flags, others_in_call,
};
use crate::client::{Inner, Req, Session, lock};
use crate::ops::token;
use crate::talk::{Room, ocs_data};

/// Whether the media engine in this build can send video: VP8 in `whinchat-media`
/// (`docs/video-codec.md`). Video is negotiated at the start of a call (a video call); the camera
/// is switched off and on in the call by stopping the track, not by a new offer.
pub const ENGINE_VIDEO: bool = true;
/// Whether the media engine can share a screen: the shared screen replaces the camera's picture
/// on the call's one video track, so it needs a video call but no new offer. Talk's web client
/// shows it where the camera was (it has a separate "screen" connection of its own, which is
/// not built here).
pub const ENGINE_SCREEN_SHARE: bool = true;

const CALL: &str = "/ocs/v2.php/apps/spreed/api/v4/call";
const ROOM: &str = "/ocs/v2.php/apps/spreed/api/v4/room";
const SIGNALING: &str = "/ocs/v2.php/apps/spreed/api/v3/signaling";
/// The most signals held back until the other side has joined.
const MAX_QUEUED: usize = 128;
/// The longest a leave request may take.
const LEAVE_TIMEOUT: Duration = Duration::from_secs(8);
/// The most cookies and the most bytes of them kept.
const MAX_COOKIES: usize = 16;
const MAX_COOKIE_BYTES: usize = 4096;

/// What the server and the build allow, as capabilities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallAbilities {
    pub audio: bool,
    pub video: bool,
    pub screen_share: bool,
    pub group: bool,
}

/// What calls this server's Talk can do: its capability document (`audio`, `video`,
/// `signaling-v3` and `in-call-flags` features, `config.call.enabled`), the engine of the build
/// and whether a signaling server was seen (a group call needs one).
#[must_use]
pub fn abilities(talk: Option<&TalkCaps>, hpb: bool) -> CallAbilities {
    let Some(t) = talk else {
        return CallAbilities::default();
    };
    let audio = !t.calls_disabled
        && t.has("audio")
        && t.has("signaling-v3")
        && t.has("in-call-flags")
        && t.has("conversation-call-flags");
    CallAbilities {
        audio,
        video: audio && t.has("video") && ENGINE_VIDEO,
        screen_share: audio && t.has("video") && ENGINE_SCREEN_SHARE,
        group: audio && (hpb || t.external_signaling) && crate::hpb::GROUP_CALLS,
    }
}

/// A command for the task of the running call.
pub(crate) enum Cmd {
    Signal(String, CallSignal),
}

struct Active {
    token: String,
    generation: u64,
    cmds: mpsc::UnboundedSender<Cmd>,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

#[derive(Clone, Copy)]
struct Ring {
    kind: CallKind,
    group: bool,
}

/// The call state of one backend instance.
#[derive(Default)]
pub struct Calls {
    active: Option<Active>,
    /// A join is under way (between the checks and the running task).
    joining: bool,
    generation: u64,
    /// Rooms announced as incoming that still ring.
    ringing: HashMap<String, Ring>,
    /// Rooms whose ring the person dismissed (until the call there ends).
    dismissed: HashSet<String>,
    /// Whether the room had a call at the last look.
    seen: HashMap<String, bool>,
    cookies: BTreeMap<String, String>,
    /// What the last settings said about the signaling server.
    pub(crate) hpb: Option<bool>,
    /// Hosts the server announced for calls (signaling server, STUN, TURN): for the data sheet.
    pub(crate) hosts: std::collections::BTreeSet<String>,
}

impl Calls {
    pub(crate) fn cookie_header(&self) -> Option<String> {
        (!self.cookies.is_empty()).then(|| {
            self.cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ")
        })
    }

    fn absorb(&mut self, set: &[String]) {
        for c in set {
            let Some((k, v)) = c.split_once('=') else {
                continue;
            };
            let name_ok = !k.is_empty()
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
            let value_ok = v
                .bytes()
                .all(|b| b.is_ascii_graphic() && b != b';' && b != b',');
            if !name_ok || !value_ok {
                continue;
            }
            if v.is_empty() || v == "deleted" {
                self.cookies.remove(k);
                continue;
            }
            let size: usize = self.cookies.iter().map(|(k, v)| k.len() + v.len()).sum();
            if (self.cookies.contains_key(k) || self.cookies.len() < MAX_COOKIES)
                && size + k.len() + v.len() <= MAX_COOKIE_BYTES
            {
                self.cookies.insert(k.to_string(), v.to_string());
            }
        }
    }
}

/// Starts the task of a call and makes it the running one: `spawn` gets the generation, the
/// receiver of the commands and the stop switch.
pub(crate) fn install(
    inner: &Inner,
    token: &str,
    spawn: impl FnOnce(u64, mpsc::UnboundedReceiver<Cmd>, watch::Receiver<bool>) -> JoinHandle<()>,
) {
    let (cmds, cmd_rx) = mpsc::unbounded_channel();
    let (stop, stop_rx) = watch::channel(false);
    let mut st = lock(&inner.calls);
    st.generation += 1;
    let generation = st.generation;
    let task = spawn(generation, cmd_rx, stop_rx);
    st.active = Some(Active {
        token: token.to_string(),
        generation,
        cmds,
        stop,
        task,
    });
}

fn host_of(url: &str) -> Option<String> {
    let rest = url
        .split_once("://")
        .map_or_else(|| url.split_once(':').map(|(_, r)| r), |(_, r)| Some(r))?;
    let authority = rest.split(['/', '?']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = host.strip_prefix('[') {
        v6.split(']').next()?.to_string()
    } else {
        host.rsplit_once(':').map_or(host, |(h, _)| h).to_string()
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Clears the "join under way" mark when the join ends, however it ends.
struct Joining<'a>(&'a Inner);

impl Drop for Joining<'_> {
    fn drop(&mut self) {
        lock(&self.0.calls).joining = false;
    }
}

fn unsupported(what: &str) -> Error {
    Error::new(
        ErrorKind::Unsupported,
        format!("Calls are not available here: {what}"),
    )
}

impl Inner {
    /// What calls the server's Talk offers, and the person's switch.
    pub(crate) fn call_abilities(&self) -> CallAbilities {
        if !self.privacy().feature_enabled(feature::CALLS) {
            return CallAbilities::default();
        }
        let hpb = lock(&self.calls).hpb.unwrap_or(false);
        abilities(self.known_caps().as_ref(), hpb)
    }

    /// The signaling settings (STUN and TURN servers with their time-limited login, the
    /// signaling server). Remembers the hosts for the data sheet.
    pub async fn call_settings(&self) -> Result<CallSettings> {
        let r = self
            .send(
                Req::get(
                    &format!("{SIGNALING}/settings"),
                    feature::CALLS,
                    DataCategory::Metadata,
                )
                .with_cookies(),
            )
            .await?
            .ok()?;
        let s = callwire::parse_settings(&r.body)?;
        let mut st = lock(&self.calls);
        st.hpb = Some(s.external);
        st.hosts = s
            .ice
            .iter()
            .flat_map(|i| i.urls.iter())
            .chain(s.server.iter())
            .filter_map(|u| host_of(u))
            .collect();
        Ok(s)
    }

    /// `Backend::call_ice_servers`.
    pub async fn call_ice(&self) -> Result<Vec<IceServer>> {
        let s = self.call_settings().await?;
        if !ice_servers_are_sane(&s.ice) {
            return Err(Error::new(
                ErrorKind::Service,
                "The server's STUN and TURN list was not usable",
            ));
        }
        Ok(s.ice)
    }

    async fn room_info(&self, token: &str) -> Result<Room> {
        let r = self
            .send(Req::get(
                &format!("{ROOM}/{token}"),
                feature::CALLS,
                DataCategory::Metadata,
            ))
            .await?
            .ok()?;
        ocs_data(&r.body)
    }

    /// Joins the conversation as a session (taking over one the same account has elsewhere, as
    /// the other Talk clients do) and returns its id.
    pub(crate) async fn join_room(&self, token: &str) -> Result<String> {
        let r = self
            .send(
                Req::post(
                    &format!("{ROOM}/{token}/participants/active"),
                    feature::CALLS,
                    DataCategory::Metadata,
                )
                .json(json!({ "force": true }))
                .with_cookies(),
            )
            .await?
            .ok()?;
        lock(&self.calls).absorb(&r.set_cookies);
        callwire::parse_joined_room(&r.body)
    }

    pub(crate) async fn join_call(&self, token: &str, flags: i64) -> Result<()> {
        let r = self
            .send(
                Req::post(
                    &format!("{CALL}/{token}"),
                    feature::CALLS,
                    DataCategory::Metadata,
                )
                .json(json!({ "flags": flags }))
                .with_cookies(),
            )
            .await?
            .ok()?;
        lock(&self.calls).absorb(&r.set_cookies);
        Ok(())
    }

    /// Who is in the call now (best effort: the pull says it too, later).
    pub(crate) async fn call_roster(&self, token: &str) -> Vec<Participant> {
        let r = self
            .send(
                Req::get(
                    &format!("{CALL}/{token}"),
                    feature::CALLS,
                    DataCategory::Metadata,
                )
                .with_cookies(),
            )
            .await
            .and_then(crate::client::Resp::ok);
        r.ok()
            .and_then(|r| callwire::parse_call_list(&r.body).ok())
            .unwrap_or_default()
    }

    /// Leaves the call and the conversation's session; failures do not matter (the server drops
    /// a session that stops pinging).
    pub(crate) async fn leave(&self, token: &str) {
        for path in [
            format!("{CALL}/{token}"),
            format!("{ROOM}/{token}/participants/active"),
        ] {
            let _ = self
                .send(
                    Req::delete(&path, feature::CALLS, DataCategory::Metadata)
                        .with_cookies()
                        .timeout(LEAVE_TIMEOUT),
                )
                .await;
        }
    }

    async fn check_start(&self, kind: CallKind) -> Result<CallAbilities> {
        // (What the server's Talk offers is learnt first; a failure leaves the answer "no".)
        let _ = self.talk_caps().await;
        let a = self.call_abilities();
        let ok = match kind {
            CallKind::Video => a.video,
            _ => a.audio,
        };
        if ok {
            Ok(a)
        } else {
            Err(unsupported(match kind {
                CallKind::Video => "video",
                _ => "audio",
            }))
        }
    }

    /// `Backend::start_call`.
    pub async fn start_call(
        self: &Arc<Self>,
        s: &Session,
        conversation: &ConversationId,
        kind: CallKind,
    ) -> Result<CallInfo> {
        let token = token(conversation)?.to_string();
        let abilities = self.check_start(kind).await?;
        let _joining = self.begin_join()?;
        let room = self.room_info(&token).await?;
        if !matches!(room.kind, 1..=3) {
            return Err(unsupported("this conversation cannot hold a call"));
        }
        if !room.has_call && !room.can_start_call {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "You may not start a call here",
            ));
        }
        let group = room.kind != 1;
        if group && !abilities.group {
            return Err(unsupported("group calls"));
        }
        let info = CallInfo {
            id: CallId(token.clone()),
            conversation: conversation.clone(),
            direction: CallDirection::Outgoing,
            kind,
            peer: room.display_name.chars().take(128).collect(),
            group,
            security: CallSecurity::TransportOnly,
        };
        self.enter(s, &token, kind, group, true).await?;
        Ok(info)
    }

    /// `Backend::accept_call`.
    pub async fn accept_call(
        self: &Arc<Self>,
        s: &Session,
        call: &CallId,
        kind: CallKind,
    ) -> Result<()> {
        if !crate::ops::valid_token(&call.0) {
            return Err(Error::new(ErrorKind::NotFound, "No such call"));
        }
        let ring = lock(&self.calls).ringing.get(&call.0).copied();
        let Some(ring) = ring else {
            return Err(Error::new(ErrorKind::NotFound, "This call is not ringing"));
        };
        // An audio answer to a video call is allowed.
        self.check_start(if ring.kind == CallKind::Video && kind == CallKind::Video {
            CallKind::Video
        } else {
            CallKind::Audio
        })
        .await?;
        let _joining = self.begin_join()?;
        // (Out of the ring first: the room list shows the account in the call as soon as it
        // joined, and that must not read as "answered elsewhere".)
        lock(&self.calls).ringing.remove(&call.0);
        if let Err(e) = self.enter(s, &call.0, kind, ring.group, false).await {
            lock(&self.calls).ringing.insert(call.0.clone(), ring);
            return Err(e);
        }
        Ok(())
    }

    /// `Backend::decline_call`: Talk has no refusal; the ring stops here and does not start again
    /// for this call.
    pub fn decline_call(&self, call: &CallId) {
        let mut st = lock(&self.calls);
        if st.ringing.remove(&call.0).is_some() {
            st.dismissed.insert(call.0.clone());
        }
    }

    fn begin_join(&self) -> Result<Joining<'_>> {
        let mut st = lock(&self.calls);
        if st.active.is_some() || st.joining {
            return Err(Error::new(ErrorKind::Conflict, "You are already in a call"));
        }
        st.joining = true;
        drop(st);
        Ok(Joining(self))
    }

    /// The part start and accept share: sessions, joining the call, the task.
    async fn enter(
        self: &Arc<Self>,
        s: &Session,
        token: &str,
        kind: CallKind,
        group: bool,
        outgoing: bool,
    ) -> Result<()> {
        let settings = self.call_settings().await?;
        if settings.external {
            return crate::hpb::enter(self, s, token, kind, group, outgoing, settings).await;
        }
        if group {
            return Err(unsupported("group calls without a signaling server"));
        }
        let session = self.join_room(token).await?;
        let mut flag = flags::IN_CALL | flags::WITH_AUDIO;
        if kind == CallKind::Video {
            flag |= flags::WITH_VIDEO;
        }
        if let Err(e) = self.join_call(token, flag).await {
            self.leave(token).await;
            return Err(e);
        }
        let roster = self.call_roster(token).await;
        let (own_user, call) = (s.user.clone(), CallId(token.to_string()));
        let (inner, token_owned) = (self.clone(), token.to_string());
        install(self, token, move |generation, cmd_rx, stop_rx| {
            let driver = Driver {
                inner,
                call,
                token: token_owned,
                own: session,
                user: own_user,
                outgoing,
                generation,
                remote: None,
                sid: None,
                mid: "0".into(),
                queued: Vec::new(),
                roster,
                accepted: false,
            };
            tokio::spawn(driver.run(cmd_rx, stop_rx))
        });
        Ok(())
    }

    /// `Backend::hangup`: leaves the call of `call` (or stops the ring of one that rings).
    pub async fn hangup(&self, call: &CallId) {
        let active = {
            let mut st = lock(&self.calls);
            if st.active.as_ref().is_some_and(|a| a.token == call.0) {
                st.active.take()
            } else {
                if st.ringing.remove(&call.0).is_some() {
                    st.dismissed.insert(call.0.clone());
                }
                None
            }
        };
        if let Some(a) = active {
            let _ = a.stop.send(true);
            a.task.abort();
            self.leave(&a.token).await;
        }
    }

    /// `Backend::send_call_signal`.
    pub fn send_call_signal(&self, call: &CallId, peer: &str, signal: &CallSignal) -> Result<()> {
        if signal.text_len() > whinchat_protocol::calls::MAX_SIGNAL_BYTES {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "The signal is too large",
            ));
        }
        let st = lock(&self.calls);
        let a = st
            .active
            .as_ref()
            .filter(|a| a.token == call.0)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "No such call"))?;
        a.cmds
            .send(Cmd::Signal(peer.to_string(), signal.clone()))
            .map_err(|_| Error::new(ErrorKind::NotFound, "The call is over"))
    }

    /// The running call of `generation` ends by itself: frees the slot (`false` when the call
    /// was already taken away, for example by a hangup) and leaves the call.
    pub(crate) async fn end_by_itself(&self, generation: u64) -> bool {
        let taken = {
            let mut st = lock(&self.calls);
            if st
                .active
                .as_ref()
                .is_some_and(|a| a.generation == generation)
            {
                st.active.take()
            } else {
                None
            }
        };
        match taken {
            Some(a) => {
                self.leave(&a.token).await;
                true
            }
            None => false,
        }
    }

    /// Ends a running call at once, for the end of the stream: nobody can hear it any more.
    pub(crate) fn drop_calls(&self) {
        let mut st = lock(&self.calls);
        if let Some(a) = st.active.take() {
            let _ = a.stop.send(true);
            a.task.abort();
        }
    }

    /// The call events for what the room list says now (`events::hub` calls this after every
    /// refresh). A call that began since the last look rings, one that ended while it rang is
    /// over for the ringing side.
    pub fn ring_events(&self, rooms: &[Room]) -> Vec<Event> {
        let a = self.call_abilities();
        let mut out = Vec::new();
        let mut st = lock(&self.calls);
        let busy = st.active.is_some() || st.joining;
        for r in rooms {
            let before = st.seen.insert(r.token.clone(), r.has_call);
            let call = CallId(r.token.clone());
            let mine = r.participant_flags & flags::IN_CALL != 0;
            if !r.has_call || mine {
                st.dismissed.remove(&r.token);
                if st.ringing.remove(&r.token).is_some() {
                    out.push(Event::Call(CallEvent::Remote {
                        call,
                        event: RemoteEvent::Hangup,
                    }));
                }
                continue;
            }
            // A call that already ran when the stream started does not ring: it may be hours
            // old, and the person would be asked to join a call nobody is waiting in.
            if before != Some(false)
                || busy
                || st.ringing.contains_key(&r.token)
                || st.dismissed.contains(&r.token)
                || r.notification_calls == 0
            {
                continue;
            }
            let group = !matches!(r.kind, 1 | 5);
            if !matches!(r.kind, 1..=3) || !a.audio || (group && !a.group) {
                continue;
            }
            let kind = if r.call_flag & flags::WITH_VIDEO != 0 {
                CallKind::Video
            } else {
                CallKind::Audio
            };
            st.ringing.insert(r.token.clone(), Ring { kind, group });
            let name = if r.display_name.is_empty() {
                &r.name
            } else {
                &r.display_name
            };
            out.push(Event::Call(CallEvent::Incoming(CallInfo {
                id: call,
                conversation: ConversationId(r.token.clone()),
                direction: CallDirection::Incoming,
                kind,
                peer: name.chars().take(128).collect(),
                group,
                security: CallSecurity::TransportOnly,
            })));
        }
        out
    }
}

// ---------------------------------------------------------------- the task of a running call

enum Pull {
    Items(Vec<Pulled>),
    /// The session is gone or the server refuses it; waiting does not help.
    Fatal,
}

/// The long poll of the internal signaling, as a task of its own: a pull that is dropped
/// half-way may have taken messages out of the server's queue.
fn spawn_pull(inner: Arc<Inner>, token: String, tx: mpsc::UnboundedSender<Pull>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let t = inner.env.timing.clone();
        let mut backoff = t.backoff_min;
        let mut fails = 0;
        loop {
            let started = std::time::Instant::now();
            let got = inner
                .send(
                    Req::get(
                        &format!("{SIGNALING}/{token}"),
                        feature::CALLS,
                        DataCategory::Metadata,
                    )
                    .with_cookies()
                    .timeout(t.call_wait),
                )
                .await
                .and_then(crate::client::Resp::ok)
                .and_then(|r| callwire::parse_pull(&r.body));
            match got {
                Ok(items) => {
                    fails = 0;
                    backoff = t.backoff_min;
                    if tx.send(Pull::Items(items)).is_err() {
                        return;
                    }
                    // A server that answers at once must not be polled in a tight loop.
                    if let Some(rest) = t.min_cycle.checked_sub(started.elapsed()) {
                        tokio::time::sleep(rest).await;
                    }
                }
                Err(e) => {
                    fails += 1;
                    let fatal = e.needs_sign_in()
                        || matches!(
                            e.kind(),
                            ErrorKind::NotFound
                                | ErrorKind::PermissionDenied
                                | ErrorKind::Conflict
                                | ErrorKind::InsecureConnection
                        );
                    if fatal || fails >= t.call_pull_fails {
                        let _ = tx.send(Pull::Fatal);
                        return;
                    }
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(t.backoff_max);
                }
            }
        }
    })
}

/// One 1:1 call over the internal signaling.
struct Driver {
    inner: Arc<Inner>,
    call: CallId,
    token: String,
    /// This session's id (what `from` and `to` of a message name).
    own: String,
    user: String,
    outgoing: bool,
    generation: u64,
    /// The other side's session, once it is in the call.
    remote: Option<String>,
    sid: Option<String>,
    /// The first media section of our last SDP, which our candidates name.
    mid: String,
    /// Signals held back until `remote` is known.
    queued: Vec<CallSignal>,
    roster: Vec<Participant>,
    accepted: bool,
}

impl Driver {
    fn emit(&self, event: CallEvent) {
        self.inner.emit(Event::Call(event));
    }

    async fn run(
        mut self,
        mut cmds: mpsc::UnboundedReceiver<Cmd>,
        mut stop: watch::Receiver<bool>,
    ) {
        let (tx, mut pulls) = mpsc::unbounded_channel();
        let puller = spawn_pull(self.inner.clone(), self.token.clone(), tx);
        let deadline = tokio::time::sleep(self.inner.env.timing.call_ring);
        tokio::pin!(deadline);
        let mut waiting = true;
        // What the call list said at the start counts as the first roster.
        let seed = std::mem::take(&mut self.roster);
        let mut over = self.on_roster(seed).await;
        while !over {
            waiting = waiting && self.remote.is_none();
            tokio::select! {
                () = async { while !*stop.borrow() && stop.changed().await.is_ok() {} } => {
                    // `hangup` took the slot and leaves the call itself.
                    puller.abort();
                    return;
                }
                Some(cmd) = cmds.recv() => over = self.on_cmd(cmd).await,
                Some(pull) = pulls.recv() => over = match pull {
                    Pull::Items(items) => self.on_items(items).await,
                    Pull::Fatal => {
                        self.emit(CallEvent::Remote {
                            call: self.call.clone(),
                            event: RemoteEvent::Failed(whinchat_protocol::CallError::Signaling),
                        });
                        true
                    }
                },
                () = &mut deadline, if waiting => {
                    self.emit(CallEvent::Remote {
                        call: self.call.clone(),
                        event: RemoteEvent::TimedOut,
                    });
                    over = true;
                }
            }
        }
        puller.abort();
        self.inner.end_by_itself(self.generation).await;
    }

    async fn on_items(&mut self, items: Vec<Pulled>) -> bool {
        // The server lists the room last; what it says about who is in the call applies to the
        // messages of the same answer.
        let (rosters, rest): (Vec<_>, Vec<_>) = items
            .into_iter()
            .partition(|i| matches!(i, Pulled::Roster(_)));
        for item in rosters.into_iter().chain(rest) {
            let over = match item {
                Pulled::Roster(r) => self.on_roster(r).await,
                Pulled::Message(m) => self.on_message(m),
                Pulled::Disinvite => {
                    self.emit(CallEvent::Remote {
                        call: self.call.clone(),
                        event: RemoteEvent::Hangup,
                    });
                    true
                }
            };
            if over {
                return true;
            }
        }
        false
    }

    async fn on_roster(&mut self, roster: Vec<Participant>) -> bool {
        let others: Vec<&Participant> = others_in_call(&roster, &self.own, &self.user);
        match self.remote.clone() {
            None => {
                let Some(first) = others.first() else {
                    self.roster = roster;
                    return false;
                };
                self.remote = Some(first.session_id.clone());
                if self.outgoing && !self.accepted {
                    self.accepted = true;
                    self.emit(CallEvent::Remote {
                        call: self.call.clone(),
                        event: RemoteEvent::Accepted,
                    });
                }
                self.roster = roster;
                self.flush().await
            }
            Some(r) => {
                let gone = !others.iter().any(|p| p.session_id == r);
                self.roster = roster;
                if gone {
                    self.emit(CallEvent::Remote {
                        call: self.call.clone(),
                        event: RemoteEvent::Hangup,
                    });
                }
                gone
            }
        }
    }

    fn on_message(&mut self, m: CallMessage) -> bool {
        // Only messages for this session, from the one other session of the call.
        let from_ok = match &self.remote {
            Some(r) => *r == m.from,
            None => others_in_call(&self.roster, &self.own, &self.user)
                .iter()
                .any(|p| p.session_id == m.from),
        };
        if m.to != self.own || !from_ok {
            return false;
        }
        if self.remote.is_none() {
            self.remote = Some(m.from.clone());
        }
        // The caller offers, so its sid stays: an offer under another one is a connection the
        // other side opened at the same time (the Talk web UI offers when it joins a call), and
        // that side answers ours under our sid.
        if matches!(m.kind, MsgKind::Offer(_)) && !self.outgoing {
            self.sid = (!m.sid.is_empty()).then(|| m.sid.clone());
        } else {
            if self
                .sid
                .as_ref()
                .is_some_and(|s| !m.sid.is_empty() && *s != m.sid)
            {
                return false;
            }
            if self.sid.is_none() && !m.sid.is_empty() {
                self.sid = Some(m.sid.clone());
            }
        }
        let signal = match m.kind {
            MsgKind::Offer(s) => CallSignal::Offer(s),
            MsgKind::Answer(s) => CallSignal::Answer(s),
            MsgKind::Candidate(s) => CallSignal::Candidate(s),
            MsgKind::EndOfCandidates => CallSignal::EndOfCandidates,
            MsgKind::RequestOffer => return false,
        };
        self.emit(CallEvent::Signal {
            call: self.call.clone(),
            peer: String::new(),
            signal,
        });
        false
    }

    async fn on_cmd(&mut self, cmd: Cmd) -> bool {
        let Cmd::Signal(_peer, signal) = cmd;
        if self.remote.is_none() {
            if self.queued.len() < MAX_QUEUED {
                self.queued.push(signal);
            }
            return false;
        }
        self.send(&signal).await
    }

    async fn flush(&mut self) -> bool {
        for signal in std::mem::take(&mut self.queued) {
            if self.send(&signal).await {
                return true;
            }
        }
        false
    }

    /// Sends one signal to the other session; `true` when it could not be sent (the call ends).
    async fn send(&mut self, signal: &CallSignal) -> bool {
        let Some(to) = self.remote.clone() else {
            return false;
        };
        if matches!(signal, CallSignal::Offer(_)) && self.sid.is_none() {
            self.sid = Some(callwire::new_sid(Inner::next_nonce()));
        }
        let sid = self
            .sid
            .get_or_insert_with(|| callwire::new_sid(Inner::next_nonce()))
            .clone();
        if let CallSignal::Offer(sdp) | CallSignal::Answer(sdp) = signal {
            self.mid = callwire::mid_of(sdp);
        }
        let Some(data) = callwire::message_data(&to, &sid, signal, &self.mid) else {
            return false;
        };
        let body = callwire::internal_body(&self.own, &data);
        for attempt in 0..2 {
            let sent = self
                .inner
                .send(
                    Req::post(
                        &format!("{SIGNALING}/{}", self.token),
                        feature::CALLS,
                        DataCategory::Metadata,
                    )
                    .json(body.clone())
                    .with_cookies(),
                )
                .await
                .and_then(crate::client::Resp::ok);
            match sent {
                Ok(_) => return false,
                Err(e) if attempt == 0 && !e.needs_sign_in() => {
                    tokio::time::sleep(self.inner.env.timing.backoff_min).await;
                }
                Err(_) => break,
            }
        }
        self.emit(CallEvent::Remote {
            call: self.call.clone(),
            event: RemoteEvent::Failed(whinchat_protocol::CallError::Signaling),
        });
        true
    }
}

impl Inner {
    /// A number that differs from call to call (for `sid`s; not a secret).
    pub(crate) fn next_nonce() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(1);
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        t ^ N
            .fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed)
            .rotate_left(17)
    }
}
