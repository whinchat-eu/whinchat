//! The hub's side of voice and video calls: one task (the actor) that owns every call's
//! signalling and media wiring, so nothing races (`docs/calls-architecture.md`).
//!
//! Everything that happens to a call reaches the actor in order through one queue: the person's
//! commands, the backend's call events, the media process's events and the timers. The actor
//! moves the call's state machine (`CallBook`), talks to the backend (`start_call`, `hangup`,
//! `send_call_signal`, ...) and to the media process, and tells the interface through a revision.
//!
//! What it does not do (yet): open sockets for the media process (every `NetOpen` is refused with
//! `Blocked`, the network pump comes with the first real engine), capture or play (the
//! interface does, after the person accepted), or end calls by itself on lock and panic (the hook
//! is [`Inner::calls_end_all`]). Nothing here logs a name, a text, an address or a credential.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::mpsc;
use whinchat_media::client::{self, MediaClient};
use whinchat_media::proto::{
    Command as MediaCommand, Event as MediaEvent, FrameData, MediaError, MediaPolicy, MediaState,
    NetFailure, SdpKind, SessionConfig, SessionId, Track,
};
use whinchat_protocol::{
    AccountId, Block, CallDirection, CallError, CallEvent, CallId, CallInput, CallKind, CallSignal,
    CallState, ConversationId, ErrorKind, IceServer,
};

use super::{Inner, lock};
use crate::core::calls::{
    self, ApplyError, CallBook, CallCommand, CallsConfig, CallsRules, CallsView, LogEntry,
    LogOutcome, MAX_BUFFERED_SIGNALS, MediaMode, Refusal,
};
use crate::core::notify::Notification;
use crate::core::state::now_ms;

/// How often the actor asks the media process for its counters while a call runs.
const STATS_EVERY: Duration = Duration::from_secs(2);

/// The newest decoded picture of a call: planar YUV 4:2:0, `width * height * 3 / 2` bytes.
pub(super) struct Picture {
    pub width: u16,
    pub height: u16,
    pub i420: Vec<u8>,
}

/// How long the actor waits for one answer of a backend.
const BACKEND_WAIT: Duration = Duration::from_secs(20);

/// What the hub keeps for calls; the rest lives in the actor.
pub(super) struct CallsHub {
    cfg: CallsConfig,
    /// The calls that exist and the log; read by the interface.
    book: Mutex<CallBook>,
    revision: AtomicI32,
    /// The newest remote picture of each call (the interface draws it; nothing is kept after the
    /// call).
    frames: Mutex<HashMap<(String, String), Picture>>,
    tx: mpsc::UnboundedSender<Work>,
    rx: Mutex<Option<mpsc::UnboundedReceiver<Work>>>,
}

impl CallsHub {
    pub fn new(cfg: CallsConfig) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            cfg,
            book: Mutex::new(CallBook::default()),
            revision: AtomicI32::new(1),
            frames: Mutex::new(HashMap::new()),
            tx,
            rx: Mutex::new(Some(rx)),
        }
    }

    fn send(&self, work: Work) {
        // The actor ends with the core; a call after that has nobody to tell.
        let _ = self.tx.send(work);
    }
}

/// What the actor is asked to do.
enum Work {
    Command(CallCommand),
    /// A call event of the backend of this account key.
    Backend(String, CallEvent),
    Media(MediaEvent),
    /// The media process or its pipe ended.
    MediaGone,
    /// A timer: only valid while the call still has this epoch.
    Timeout {
        key: String,
        call: CallId,
        epoch: u64,
    },
    /// Ends every call (lock, panic).
    EndAll(Block),
    ForgetAccount(String),
    /// Time to ask the media process for its counters.
    Tick,
}

type CallKey = (String, CallId);

/// The actor's own state.
struct Actor {
    inner: Weak<Inner>,
    tx: mpsc::UnboundedSender<Work>,
    cfg: CallsConfig,
    media: Option<Arc<MediaClient>>,
    routes: HashMap<CallKey, SessionId>,
    back: HashMap<SessionId, CallKey>,
    next_session: u32,
    /// Signals of a call that is still ringing (no media session yet), with their sender.
    pending: HashMap<CallKey, Vec<(String, CallSignal)>>,
    epochs: HashMap<CallKey, u64>,
    next_epoch: u64,
}

impl Inner {
    /// Starts the actor (once, after the hub exists).
    pub(super) fn calls_start_actor(self: &Arc<Self>) {
        let Some(mut rx) = lock(&self.calls.rx).take() else {
            return;
        };
        let mut actor = Actor {
            inner: Arc::downgrade(self),
            tx: self.calls.tx.clone(),
            cfg: self.calls.cfg.clone(),
            media: None,
            routes: HashMap::new(),
            back: HashMap::new(),
            next_session: 1,
            pending: HashMap::new(),
            epochs: HashMap::new(),
            next_epoch: 1,
        };
        let ticks = self.calls.tx.clone();
        self.spawn(async move {
            loop {
                tokio::time::sleep(STATS_EVERY).await;
                if ticks.send(Work::Tick).is_err() {
                    break;
                }
            }
        });
        self.spawn(async move {
            while let Some(work) = rx.recv().await {
                let Some(inner) = actor.inner.upgrade() else {
                    break;
                };
                actor.handle(&inner, work).await;
            }
        });
    }

    pub(super) fn calls_command(&self, command: CallCommand) {
        self.calls.send(Work::Command(command));
    }

    /// Called for every event of a backend: call events go to the actor.
    pub(super) fn calls_event(&self, key: &str, event: &whinchat_protocol::Event) {
        if let whinchat_protocol::Event::Call(call) = event {
            self.calls
                .send(Work::Backend(key.to_string(), call.clone()));
        }
    }

    /// Ends every call at once: the panic lock and the lock screen call this.
    pub(super) fn calls_end_all(&self, why: Block) {
        self.calls.send(Work::EndAll(why));
    }

    pub(super) fn calls_forget_account(&self, key: &str) {
        self.calls.send(Work::ForgetAccount(key.to_string()));
    }

    /// What the interface shows about calls.
    pub(super) fn calls_view(&self) -> CallsView {
        let locked = self.is_locked();
        let book = lock(&self.calls.book);
        let mut calls: Vec<calls::CallRow> = book.calls().iter().map(Into::into).collect();
        let mut log: Vec<LogEntry> = book.log().iter().cloned().collect();
        let mut keys: Vec<&str> = calls.iter().map(|c| c.account.as_str()).collect();
        keys.extend(log.iter().map(|e| e.account.as_str()));
        keys.sort_unstable();
        keys.dedup();
        let accounts: Vec<(String, (String, String, String))> = keys
            .into_iter()
            .filter_map(|k| Some((k.to_string(), self.read(|s| s.call_account_label(k))?)))
            .collect();
        if locked {
            // Under the lock screen a call has no name and no conversation.
            for c in &mut calls {
                c.peer.clear();
                c.conversation.clear();
                c.peers.clear();
            }
            for e in &mut log {
                e.peer.clear();
                e.conversation.clear();
            }
        }
        CallsView {
            revision: self.calls.revision.load(Ordering::SeqCst),
            calls,
            log,
            rules: CallsRules {
                calls_allowed: self.policy.calls_allowed(),
                video_allowed: self.policy.call_video_allowed(),
                screen_share_allowed: self.policy.screen_share_allowed(),
                prefs: lock(&self.saved).calls.clone(),
            },
            locked,
            accounts: accounts.into_iter().collect(),
        }
    }

    /// The newest remote picture of a call as a `data:image/bmp` URL, at most 640 pixels wide;
    /// `""` when there is none (or while locked).
    pub(super) fn calls_frame_url(&self, key: &str, call: &str) -> String {
        if self.is_locked() {
            return String::new();
        }
        let frames = lock(&self.calls.frames);
        frames
            .get(&(key.to_string(), call.to_string()))
            .map_or_else(String::new, |p| {
                crate::core::callframe::bmp_data_url(p.width, p.height, &p.i420)
            })
    }

    fn calls_changed(&self) {
        self.calls.revision.fetch_add(1, Ordering::SeqCst);
        (self.on_change)();
    }
}

/// An answer of a backend, or why there is none.
async fn wait<T>(f: impl Future<Output = whinchat_protocol::Result<T>>) -> Result<T, ErrorKind> {
    match tokio::time::timeout(BACKEND_WAIT, f).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(e.kind()),
        Err(_) => Err(ErrorKind::Network),
    }
}

impl Actor {
    async fn handle(&mut self, inner: &Arc<Inner>, work: Work) {
        match work {
            Work::Command(c) => self.command(inner, c).await,
            Work::Backend(key, event) => self.backend_event(inner, &key, event).await,
            Work::Media(event) => self.media_event(inner, event).await,
            Work::MediaGone => {
                self.media = None;
                let open: Vec<CallKey> = self.routes.keys().cloned().collect();
                for (key, call) in open {
                    self.step(
                        inner,
                        &key,
                        &call,
                        CallInput::Failed(CallError::Media),
                        true,
                    )
                    .await;
                }
            }
            Work::Timeout { key, call, epoch } => {
                if self.epochs.get(&(key.clone(), call.clone())) == Some(&epoch) {
                    // A call that rang out is missed and nobody is told: the caller's own timer
                    // ends it, and another device may still answer.
                    let tell = state_of(inner, &key, &call) != Some(CallState::Ringing);
                    self.step(inner, &key, &call, CallInput::TimedOut, tell)
                        .await;
                }
            }
            Work::EndAll(why) => {
                let all: Vec<(String, CallId)> = lock(&inner.calls.book)
                    .calls()
                    .iter()
                    .map(|r| (r.account.clone(), r.info.id.clone()))
                    .collect();
                for (key, call) in all {
                    self.step(inner, &key, &call, CallInput::Blocked(why), true)
                        .await;
                }
            }
            Work::Tick => {
                let sessions: Vec<SessionId> = self.routes.values().copied().collect();
                for session in sessions {
                    self.send_media(MediaCommand::GetStats { session }).await;
                }
            }
            Work::ForgetAccount(key) => {
                let all = lock(&inner.calls.book).of_account(&key);
                for call in all {
                    self.step(inner, &key, &call, CallInput::Hangup, false)
                        .await;
                    // Ringing calls have no hangup: they are gone with the account.
                    self.step(inner, &key, &call, CallInput::Decline, false)
                        .await;
                }
            }
        }
    }

    // ---- the person ----

    async fn command(&mut self, inner: &Arc<Inner>, command: CallCommand) {
        match command {
            CallCommand::Start {
                account,
                conversation,
                kind,
            } => self.start(inner, &account, &conversation, kind).await,
            CallCommand::Accept {
                account,
                call,
                kind,
            } => self.accept(inner, &account, &CallId(call), kind).await,
            CallCommand::Decline { account, call } => {
                let call = CallId(call);
                let state = state_of(inner, &account, &call);
                if state != Some(CallState::Ringing) {
                    return;
                }
                if let (Some(i), Some(a)) = (inner.instance(&account), account_of(inner, &account))
                {
                    let _ = wait(i.decline_call(&a, &call)).await;
                }
                self.step(inner, &account, &call, CallInput::Decline, false)
                    .await;
            }
            CallCommand::Hangup { account, call } => {
                let call = CallId(call);
                match state_of(inner, &account, &call) {
                    None | Some(CallState::Ringing) => {}
                    Some(_) => {
                        if let (Some(i), Some(a)) =
                            (inner.instance(&account), account_of(inner, &account))
                        {
                            let _ = wait(i.hangup(&a, &call)).await;
                        }
                        self.step(inner, &account, &call, CallInput::Hangup, false)
                            .await;
                    }
                }
            }
            CallCommand::SetScreenShare {
                account,
                call,
                enabled,
            } => {
                let call = CallId(call);
                let allowed = inner
                    .read(|s| s.caps_of(&account))
                    .is_some_and(|c| c.call_screen_share && inner.policy.screen_share_allowed());
                if !allowed && enabled {
                    return;
                }
                // shortcut: the flag follows the request; the screen capture (portal consent) is
                // another module's job and will set it only when frames really flow.
                let set = lock(&inner.calls.book).get_mut(&account, &call).map(|r| {
                    r.sharing = enabled && r.state == CallState::Active;
                });
                if set.is_some() {
                    inner.calls_changed();
                }
            }
            CallCommand::MarkSeen { account } => {
                lock(&inner.calls.book).mark_seen(&account);
                inner.calls_changed();
            }
            CallCommand::SetPref { key, value } => {
                let mut ok = false;
                inner.save_settings(|s| ok = s.calls.set(&key, &value));
                if ok {
                    inner.calls_changed();
                }
            }
            CallCommand::SetMute {
                account,
                call,
                muted,
            } => {
                let call = CallId(call);
                let set = lock(&inner.calls.book).get_mut(&account, &call).map(|r| {
                    r.muted = muted;
                });
                if set.is_some() {
                    if let Some(s) = self.routes.get(&(account, call)).copied() {
                        self.send_media(MediaCommand::SetMute { session: s, muted })
                            .await;
                    }
                    inner.calls_changed();
                }
            }
            CallCommand::SetVideo {
                account,
                call,
                enabled,
            } => {
                let call = CallId(call);
                let allowed = inner
                    .read(|s| s.caps_of(&account))
                    .is_some_and(|c| c.call_video && inner.policy.call_video_allowed());
                if !allowed && enabled {
                    return;
                }
                let set = lock(&inner.calls.book).get_mut(&account, &call).map(|r| {
                    r.video_on = enabled;
                });
                if set.is_some() {
                    if let Some(s) = self.routes.get(&(account, call)).copied() {
                        self.send_media(MediaCommand::SetVideoEnabled {
                            session: s,
                            enabled,
                        })
                        .await;
                    }
                    inner.calls_changed();
                }
            }
        }
    }

    async fn start(&mut self, inner: &Arc<Inner>, key: &str, conversation: &str, kind: CallKind) {
        let (Some(instance), Some(account), Some(caps)) = (
            inner.instance(key),
            account_of(inner, key),
            inner.read(|s| s.caps_of(key)),
        ) else {
            return;
        };
        if let Err(refusal) = calls::gate(&caps, &inner.policy, kind) {
            tracing::info!(target: "whinchat::calls", "a call was refused: {refusal:?}");
            if let Some(reason) = refusal.reason() {
                Self::log_refused(inner, key, conversation, kind, reason);
            }
            return;
        }
        let conv = ConversationId(conversation.to_string());
        let info = match wait(instance.start_call(&account, &conv, kind)).await {
            Ok(i) if i.is_sane() && i.direction == CallDirection::Outgoing => i,
            Ok(_) => {
                tracing::warn!(target: "whinchat::calls", "a backend returned an unusable call");
                return;
            }
            Err(kind) => {
                inner.update(|s| s.set_error(kind));
                return;
            }
        };
        let call = info.id.clone();
        let inserted = lock(&inner.calls.book).insert(key, info, now_ms());
        if inserted.is_err() {
            let _ = wait(instance.hangup(&account, &call)).await;
            return;
        }
        inner.calls_changed();
        self.arm(inner, key, &call, CallState::Calling);
        // The offer is made now: it travels with the invitation.
        if !self.open_media(inner, key, &call, kind).await {
            return;
        }
        if let Some(s) = self.routes.get(&(key.to_string(), call.clone())).copied() {
            self.send_media(MediaCommand::CreateOffer { session: s })
                .await;
        }
    }

    async fn accept(&mut self, inner: &Arc<Inner>, key: &str, call: &CallId, kind: CallKind) {
        if state_of(inner, key, call) != Some(CallState::Ringing) {
            return;
        }
        let (Some(instance), Some(account), Some(caps)) = (
            inner.instance(key),
            account_of(inner, key),
            inner.read(|s| s.caps_of(key)),
        ) else {
            return;
        };
        match calls::gate(&caps, &inner.policy, kind) {
            Ok(()) => {}
            Err(Refusal::Policy) if !inner.policy.calls_allowed() => {
                // Calls are forbidden as a whole (the policy changed while it rang).
                let _ = wait(instance.decline_call(&account, call)).await;
                self.step(inner, key, call, CallInput::Blocked(Block::Policy), false)
                    .await;
                return;
            }
            // Only the video is refused: the person answers with audio instead.
            Err(_) => return,
        }
        if let Err(kind) = wait(instance.accept_call(&account, call, kind)).await {
            inner.update(|s| s.set_error(kind));
            self.step(
                inner,
                key,
                call,
                CallInput::Failed(CallError::Signaling),
                false,
            )
            .await;
            return;
        }
        if self
            .step(inner, key, call, CallInput::Accept, false)
            .await
            .is_none()
        {
            return;
        }
        let video = kind == CallKind::Video;
        if let Some(r) = lock(&inner.calls.book).get_mut(key, call) {
            r.video_on = video;
        }
        if !self.open_media(inner, key, call, kind).await {
            return;
        }
        // What arrived while it rang.
        let buffered = self
            .pending
            .remove(&(key.to_string(), call.clone()))
            .unwrap_or_default();
        for (peer, signal) in buffered {
            self.signal(inner, key, call, &peer, signal).await;
        }
    }

    // ---- the backend ----

    async fn backend_event(&mut self, inner: &Arc<Inner>, key: &str, event: CallEvent) {
        if !event.is_sane() {
            tracing::warn!(target: "whinchat::calls", "a call event was out of bounds");
            return;
        }
        match event {
            CallEvent::Incoming(info) => self.incoming(inner, key, info).await,
            CallEvent::Remote { call, event } => {
                let tell = false;
                self.step(inner, key, &call, CallInput::Remote(event), tell)
                    .await;
            }
            CallEvent::Signal { call, peer, signal } => {
                self.signal(inner, key, &call, &peer, signal).await;
            }
            CallEvent::PeerJoined { call, peer } => {
                if let Some(r) = lock(&inner.calls.book).get_mut(key, &call)
                    && r.peers.len() < whinchat_protocol::calls::MAX_CALL_PEERS
                    && !r.peers.iter().any(|p| p.id == peer.id)
                {
                    r.peers.push(peer);
                    inner.calls_changed();
                }
            }
            CallEvent::PeerLeft { call, peer } => {
                if let Some(r) = lock(&inner.calls.book).get_mut(key, &call) {
                    r.peers.retain(|p| p.id != peer);
                    inner.calls_changed();
                }
            }
            CallEvent::Security { call, security } => {
                if let Some(r) = lock(&inner.calls.book).get_mut(key, &call) {
                    r.backend = security;
                    inner.calls_changed();
                }
            }
            _ => {}
        }
    }

    async fn incoming(&mut self, inner: &Arc<Inner>, key: &str, info: whinchat_protocol::CallInfo) {
        if info.direction != CallDirection::Incoming {
            return;
        }
        let (Some(instance), Some(account), Some(caps)) = (
            inner.instance(key),
            account_of(inner, key),
            inner.read(|s| s.caps_of(key)),
        ) else {
            return;
        };
        // The audio gate: a video call may still be answered with audio when video is refused.
        if let Err(refusal) = calls::gate(&caps, &inner.policy, CallKind::Audio) {
            let _ = wait(instance.decline_call(&account, &info.id)).await;
            if let Some(reason) = refusal.reason() {
                Self::log_refused(inner, key, &info.conversation.0, info.kind, reason);
            }
            return;
        }
        let call = info.id.clone();
        let (conversation, peer, kind) =
            (info.conversation.0.clone(), info.peer.clone(), info.kind);
        let inserted = lock(&inner.calls.book).insert(key, info, now_ms());
        match inserted {
            Ok(()) => {
                // The rules for notifications decide whether it rings out loud.
                let ring = inner.calls_ring(key, &conversation, &peer);
                if let Some(r) = lock(&inner.calls.book).get_mut(key, &call) {
                    r.silent = ring.is_none();
                }
                if let Some(hide) = ring {
                    inner.calls_notify(key, &call, &conversation, &peer, kind, hide);
                }
                inner.calls_changed();
                self.arm(inner, key, &call, CallState::Ringing);
            }
            Err(_) => {
                // A second ring for a known call is ignored; a full book answers "no".
                if state_of(inner, key, &call).is_none() {
                    let _ = wait(instance.decline_call(&account, &call)).await;
                }
            }
        }
    }

    /// A signalling message of the peer.
    async fn signal(
        &mut self,
        inner: &Arc<Inner>,
        key: &str,
        call: &CallId,
        peer: &str,
        signal: CallSignal,
    ) {
        let ck = (key.to_string(), call.clone());
        let Some(rec) = lock(&inner.calls.book)
            .get(key, call)
            .map(|r| (r.info.direction, r.state))
        else {
            return;
        };
        let Some(session) = self.routes.get(&ck).copied() else {
            // No media yet: only an incoming call that rings holds on to them.
            if rec == (CallDirection::Incoming, CallState::Ringing) {
                let held = self.pending.entry(ck).or_default();
                if held.len() < MAX_BUFFERED_SIGNALS {
                    held.push((peer.to_string(), signal));
                }
            }
            return;
        };
        match (signal, rec.0) {
            (CallSignal::Offer(sdp), CallDirection::Incoming) => {
                self.send_media(MediaCommand::SetRemote {
                    session,
                    kind: SdpKind::Offer,
                    sdp,
                })
                .await;
                self.send_media(MediaCommand::CreateAnswer { session })
                    .await;
            }
            (CallSignal::Answer(sdp), CallDirection::Outgoing) => {
                self.send_media(MediaCommand::SetRemote {
                    session,
                    kind: SdpKind::Answer,
                    sdp,
                })
                .await;
            }
            (CallSignal::Candidate(candidate), _) => {
                self.send_media(MediaCommand::AddRemoteCandidate { session, candidate })
                    .await;
            }
            (CallSignal::EndOfCandidates, _) => {
                self.send_media(MediaCommand::EndOfRemoteCandidates { session })
                    .await;
            }
            // An offer to a caller, an answer to a callee: not for this call.
            _ => {}
        }
    }

    // ---- the media process ----

    async fn media_event(&mut self, inner: &Arc<Inner>, event: MediaEvent) {
        let Some(session) = session_of(&event) else {
            return;
        };
        let Some((key, call)) = self.back.get(&session).cloned() else {
            return;
        };
        match event {
            MediaEvent::Sdp { kind, sdp, .. } => {
                let signal = match kind {
                    SdpKind::Offer => CallSignal::Offer(sdp),
                    SdpKind::Answer => CallSignal::Answer(sdp),
                };
                self.send_signal(inner, &key, &call, signal).await;
            }
            MediaEvent::LocalCandidate { candidate, .. } => {
                self.send_signal(inner, &key, &call, CallSignal::Candidate(candidate))
                    .await;
            }
            MediaEvent::EndOfLocalCandidates { .. } => {
                self.send_signal(inner, &key, &call, CallSignal::EndOfCandidates)
                    .await;
            }
            MediaEvent::State { state, .. } => {
                let input = match state {
                    MediaState::Connected => Some(CallInput::MediaUp),
                    MediaState::Disconnected => Some(CallInput::MediaLost),
                    MediaState::Failed => Some(CallInput::Failed(CallError::Ice)),
                    _ => None,
                };
                if let Some(input) = input {
                    self.step(inner, &key, &call, input, true).await;
                }
            }
            MediaEvent::Security { security, .. } => {
                if let Some(r) = lock(&inner.calls.book).get_mut(&key, &call) {
                    r.transport = security;
                    inner.calls_changed();
                }
            }
            MediaEvent::Stats { stats, .. } => {
                let changed = lock(&inner.calls.book)
                    .get_mut(&key, &call)
                    .is_some_and(|r| {
                        let before = (r.path, r.quality, r.rtt_ms);
                        r.path = stats.path;
                        r.quality = calls::quality_of(&stats);
                        r.rtt_ms = stats.rtt_ms;
                        before != (r.path, r.quality, r.rtt_ms)
                    });
                if changed {
                    inner.calls_changed();
                }
            }
            MediaEvent::NetOpen { socket, .. } => {
                // No socket is opened for the media process until the network pump exists, which
                // checks every one against the proxy and deny rules first.
                self.send_media(MediaCommand::NetFailed {
                    session,
                    socket,
                    failure: NetFailure::Blocked,
                })
                .await;
            }
            MediaEvent::Error { error, .. } => {
                let input = match error {
                    MediaError::NetworkBlocked => Some(CallInput::Blocked(Block::Network)),
                    MediaError::PolicyViolation => Some(CallInput::Blocked(Block::Policy)),
                    MediaError::BadSdp => Some(CallInput::Failed(CallError::Signaling)),
                    // One bad candidate of a peer does not end a call.
                    MediaError::BadCandidate => None,
                    _ => Some(CallInput::Failed(CallError::Media)),
                };
                if let Some(input) = input {
                    self.step(inner, &key, &call, input, true).await;
                }
            }
            MediaEvent::Frame { frame, .. } => {
                // Only the newest picture is kept, for the call view; sound is the player's job.
                if let (
                    Track::Camera | Track::Screen,
                    FrameData::Video {
                        width,
                        height,
                        i420,
                    },
                ) = (frame.track, frame.data)
                {
                    lock(&inner.calls.frames).insert(
                        (key, call.0),
                        Picture {
                            width,
                            height,
                            i420,
                        },
                    );
                }
            }
            _ => {}
        }
    }

    async fn send_signal(
        &mut self,
        inner: &Arc<Inner>,
        key: &str,
        call: &CallId,
        signal: CallSignal,
    ) {
        let (Some(instance), Some(account)) = (inner.instance(key), account_of(inner, key)) else {
            return;
        };
        // An empty peer is the one other side of a 1:1 call; a group call's media goes to the
        // service and needs no peer either.
        if wait(instance.send_call_signal(&account, call, "", &signal))
            .await
            .is_err()
        {
            self.step(
                inner,
                key,
                call,
                CallInput::Failed(CallError::Signaling),
                false,
            )
            .await;
        }
    }

    // ---- the media process: start and talk ----

    /// Starts the process (or the synthetic engine) on first use.
    async fn client(&mut self) -> Option<Arc<MediaClient>> {
        if let Some(c) = &self.media {
            return Some(c.clone());
        }
        let started = match &self.cfg.media {
            MediaMode::Off => return None,
            MediaMode::Synthetic => Ok(client::spawn_synthetic().await),
            MediaMode::Process(exe) => client::spawn_process(exe.clone(), &[]).await,
        };
        let Ok((client, mut events)) = started else {
            tracing::warn!(target: "whinchat::calls", "the media process did not start");
            return None;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if tx.send(Work::Media(event)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Work::MediaGone);
        });
        let client = Arc::new(client);
        self.media = Some(client.clone());
        Some(client)
    }

    async fn send_media(&mut self, command: MediaCommand) {
        if let Some(c) = &self.media
            && c.send(command).await.is_err()
        {
            // The pipe is gone: the forwarder reports it as `MediaGone`.
            tracing::warn!(target: "whinchat::calls", "the media process does not answer");
        }
    }

    /// Opens the media session of a call. A call without media ends as failed.
    async fn open_media(
        &mut self,
        inner: &Arc<Inner>,
        key: &str,
        call: &CallId,
        kind: CallKind,
    ) -> bool {
        let ice: Vec<IceServer> = match (inner.instance(key), account_of(inner, key)) {
            (Some(i), Some(a)) => wait(i.call_ice_servers(&a)).await.unwrap_or_default(),
            _ => Vec::new(),
        };
        let Some(client) = self.client().await else {
            self.step(inner, key, call, CallInput::Failed(CallError::Media), true)
                .await;
            return false;
        };
        let session = SessionId(self.next_session);
        self.next_session = self.next_session.wrapping_add(1).max(1);
        let policy = MediaPolicy {
            relay_only: lock(&inner.saved).calls.hide_ip,
            allow_video: inner.policy.call_video_allowed(),
            allow_screen: inner.policy.screen_share_allowed(),
        };
        let config = SessionConfig {
            kind,
            ice_servers: ice,
            policy,
        };
        let ck = (key.to_string(), call.clone());
        self.routes.insert(ck.clone(), session);
        self.back.insert(session, ck);
        if client
            .send(MediaCommand::Open { session, config })
            .await
            .is_err()
        {
            self.step(inner, key, call, CallInput::Failed(CallError::Media), true)
                .await;
            return false;
        }
        true
    }

    // ---- the state machine ----

    /// Moves a call by one input. `tell_backend`: the backend does not know yet that this end of
    /// the call is over (a failure, a block, a timer), so it is told when the call ends.
    async fn step(
        &mut self,
        inner: &Arc<Inner>,
        key: &str,
        call: &CallId,
        input: CallInput,
        tell_backend: bool,
    ) -> Option<CallState> {
        let before = state_of(inner, key, call);
        let applied = lock(&inner.calls.book).apply(key, call, input, now_ms());
        let applied = match applied {
            Ok(a) => a,
            Err(ApplyError::Unknown) => return None,
            Err(ApplyError::Invalid(_)) => {
                tracing::debug!(target: "whinchat::calls", "an input did not fit the call's state");
                return None;
            }
        };
        inner.calls_changed();
        if !applied.state.is_terminal() {
            self.arm(inner, key, call, applied.state);
            return Some(applied.state);
        }
        self.end(inner, key, call, before, tell_backend).await;
        Some(applied.state)
    }

    /// Frees what an ended call held: media first, then the backend.
    async fn end(
        &mut self,
        inner: &Arc<Inner>,
        key: &str,
        call: &CallId,
        before: Option<CallState>,
        tell_backend: bool,
    ) {
        let ck = (key.to_string(), call.clone());
        self.epochs.remove(&ck);
        self.pending.remove(&ck);
        lock(&inner.calls.frames).remove(&(key.to_string(), call.0.clone()));
        inner.notify_withdraw(&format!("call-{}", call.0));
        if let Some(session) = self.routes.remove(&ck) {
            self.back.remove(&session);
            self.send_media(MediaCommand::Close { session }).await;
        }
        if tell_backend && let (Some(i), Some(a)) = (inner.instance(key), account_of(inner, key)) {
            match before {
                // It never rang out loud: the timer of a missed call tells nobody.
                Some(CallState::Ringing) => {
                    let _ = wait(i.decline_call(&a, call)).await;
                }
                Some(_) => {
                    let _ = wait(i.hangup(&a, call)).await;
                }
                None => {}
            }
        }
    }

    /// Sets the timer of the state a call entered.
    fn arm(&mut self, inner: &Arc<Inner>, key: &str, call: &CallId, state: CallState) {
        let t = self.cfg.timeouts;
        let after = match state {
            CallState::Ringing => t.ring,
            CallState::Calling => t.calling,
            CallState::Connecting => t.connecting,
            CallState::Reconnecting => t.reconnecting,
            _ => {
                self.epochs.remove(&(key.to_string(), call.clone()));
                return;
            }
        };
        let epoch = self.next_epoch;
        self.next_epoch += 1;
        self.epochs.insert((key.to_string(), call.clone()), epoch);
        let (tx, key, call) = (self.tx.clone(), key.to_string(), call.clone());
        let _ = inner; // the timer holds nothing of the hub
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(Work::Timeout { key, call, epoch });
        });
    }

    fn log_refused(
        inner: &Arc<Inner>,
        key: &str,
        conversation: &str,
        kind: CallKind,
        reason: whinchat_protocol::EndReason,
    ) {
        lock(&inner.calls.book).log_refused(LogEntry {
            account: key.to_string(),
            call: CallId(String::new()),
            conversation: conversation.to_string(),
            peer: String::new(),
            direction: CallDirection::Outgoing,
            kind,
            outcome: LogOutcome::Ended(reason),
            started_ms: now_ms(),
            duration_ms: 0,
            seen: true,
        });
        inner.calls_changed();
    }
}

fn state_of(inner: &Arc<Inner>, key: &str, call: &CallId) -> Option<CallState> {
    lock(&inner.calls.book).get(key, call).map(|r| r.state)
}

fn account_of(inner: &Arc<Inner>, key: &str) -> Option<AccountId> {
    inner.read(|s| s.account_of(key))
}

fn session_of(event: &MediaEvent) -> Option<SessionId> {
    match event {
        MediaEvent::Sdp { session, .. }
        | MediaEvent::LocalCandidate { session, .. }
        | MediaEvent::EndOfLocalCandidates { session }
        | MediaEvent::State { session, .. }
        | MediaEvent::Security { session, .. }
        | MediaEvent::Frame { session, .. }
        | MediaEvent::Stats { session, .. }
        | MediaEvent::NetOpen { session, .. }
        | MediaEvent::NetSend { session, .. }
        | MediaEvent::NetClose { session, .. } => Some(*session),
        MediaEvent::Error { session, .. } => *session,
        MediaEvent::Ready { .. } => None,
    }
}

impl Inner {
    /// Whether an incoming call rings out loud: the rules of the notifications decide as for a
    /// message of that conversation (mute, block, do not disturb, pause, quiet hours, area, a
    /// focus profile; an alarm contact breaks through). `Some(hide)` rings, and `hide` says that
    /// the notification must not name the caller; `None` is silent: no window, no sound, no
    /// notification, but the call stays in the list and is logged as missed if nobody answers.
    /// The text rules of messages do not apply: a call has no text.
    fn calls_ring(&self, key: &str, conversation: &str, peer: &str) -> Option<bool> {
        let mut incoming = self.read(|s| s.call_incoming_of(key, conversation, peer))?;
        incoming.alarm = self.alarm_check(&incoming);
        self.notify_decide(&incoming)
            .ok()
            .map(|hide| hide || self.is_locked())
    }

    /// The desktop notification of a ringing call, when the person chose it.
    fn calls_notify(
        &self,
        key: &str,
        call: &CallId,
        conversation: &str,
        peer: &str,
        kind: CallKind,
        hide: bool,
    ) {
        if !lock(&self.saved).calls.notify {
            return;
        }
        let (title, body) = self.read(|s| {
            let name = if hide || peer.is_empty() {
                String::new()
            } else {
                peer.to_string()
            };
            let args = serde_json::json!({ "name": name }).to_string();
            let text = match (name.is_empty(), kind) {
                (true, _) => s.tr("call-notify-neutral", None),
                (false, CallKind::Video) => s.tr("call-notify-video", Some(&args)),
                (false, _) => s.tr("call-notify-audio", Some(&args)),
            };
            (s.tr("call-notify-title", None), text)
        });
        self.notify_send(&Notification {
            id: format!("call-{}", call.0),
            title,
            body,
            account: key.to_string(),
            conversation: conversation.to_string(),
            urgent: false,
            sound: false,
        });
    }
}

impl Inner {
    /// The demo's call history: a few synthetic lines in the log (`--demo --view callList`).
    /// Never used outside the demo; the names are those of the demo's conversations.
    pub(super) fn calls_seed_demo_log(&self) {
        let Some(key) = self
            .read(super::super::state::State::keys)
            .into_iter()
            .next()
        else {
            return;
        };
        let targets = self.read(|s| s.call_demo_targets(&key, 5));
        let now = now_ms();
        let minute = 60_000;
        let lines = [
            (CallDirection::Incoming, CallKind::Audio, None, 0, 6),
            (
                CallDirection::Incoming,
                CallKind::Video,
                Some(EndReasonOrMissed::Missed),
                0,
                35,
            ),
            (CallDirection::Incoming, CallKind::Video, None, 252_000, 190),
            (CallDirection::Outgoing, CallKind::Audio, None, 63_000, 420),
            (
                CallDirection::Outgoing,
                CallKind::Video,
                Some(EndReasonOrMissed::Ended(
                    whinchat_protocol::EndReason::NetworkBlocked,
                )),
                0,
                1500,
            ),
        ];
        let mut book = lock(&self.calls.book);
        for ((conversation, peer), (direction, kind, how, duration_ms, ago)) in
            targets.into_iter().zip(lines)
        {
            let outcome = match how {
                Some(EndReasonOrMissed::Ended(r)) => LogOutcome::Ended(r),
                Some(EndReasonOrMissed::Missed) => LogOutcome::Missed,
                None if direction == CallDirection::Incoming && duration_ms == 0 => {
                    LogOutcome::Missed
                }
                None => LogOutcome::Ended(whinchat_protocol::EndReason::Hangup),
            };
            book.log_refused(LogEntry {
                account: key.clone(),
                call: CallId(format!("demo-{ago}")),
                conversation,
                peer,
                direction,
                kind,
                outcome,
                started_ms: now - ago * minute,
                duration_ms,
                seen: outcome != LogOutcome::Missed || ago > 30,
            });
        }
        drop(book);
        self.calls_changed();
    }
}

#[derive(Clone, Copy)]
enum EndReasonOrMissed {
    Missed,
    Ended(whinchat_protocol::EndReason),
}
