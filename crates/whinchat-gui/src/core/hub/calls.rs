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
    Command as MediaCommand, Event as MediaEvent, MediaError, MediaPolicy, MediaState, NetFailure,
    SdpKind, SessionConfig, SessionId,
};
use whinchat_protocol::{
    AccountId, Block, CallDirection, CallError, CallEvent, CallId, CallInput, CallKind, CallSignal,
    CallState, ConversationId, ErrorKind, IceServer,
};

use super::{Inner, lock};
use crate::core::calls::{
    self, ApplyError, CallBook, CallCommand, CallsConfig, CallsView, LogEntry, LogOutcome,
    MAX_BUFFERED_SIGNALS, MediaMode, Refusal,
};
use crate::core::devices::{ActiveCall, DeviceError, DeviceHost, Failure, Slot};
use crate::core::state::now_ms;

/// How long the actor waits for one answer of a backend.
const BACKEND_WAIT: Duration = Duration::from_secs(20);

/// What the hub keeps for calls; the rest lives in the actor.
pub(super) struct CallsHub {
    cfg: CallsConfig,
    /// The only place that opens a microphone, a speaker, a camera or a screen.
    pub(super) devices: Arc<DeviceHost>,
    /// The calls that exist and the log; read by the interface.
    book: Mutex<CallBook>,
    revision: AtomicI32,
    tx: mpsc::UnboundedSender<Work>,
    rx: Mutex<Option<mpsc::UnboundedReceiver<Work>>>,
}

impl CallsHub {
    pub fn new(cfg: CallsConfig, devices: Arc<DeviceHost>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            cfg,
            devices,
            book: Mutex::new(CallBook::default()),
            revision: AtomicI32::new(1),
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
    /// A tick of 20 ms while devices are open: the devices are read.
    Tick,
    /// Ends every call (lock, panic).
    EndAll(Block),
    ForgetAccount(String),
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
    /// Set while a ticker task runs for the devices; cleared to stop it.
    ticker: Option<Arc<std::sync::atomic::AtomicBool>>,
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
            ticker: None,
        };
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
        let book = lock(&self.calls.book);
        CallsView {
            revision: self.calls.revision.load(Ordering::SeqCst),
            calls: book.calls().iter().map(Into::into).collect(),
            log: book.log().iter().cloned().collect(),
        }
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
        self.dispatch(inner, work).await;
        self.sync_devices(inner).await;
    }

    async fn dispatch(&mut self, inner: &Arc<Inner>, work: Work) {
        match work {
            Work::Tick => {
                let pumped = inner.calls.devices.pump();
                self.deliver(pumped.targets, pumped.audio, pumped.camera, pumped.screen)
                    .await;
                self.device_failures(inner, &pumped.failures).await;
            }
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

    // ---- the devices ----

    /// Tells the device host which calls are past answering (the one place that decides what is
    /// open) and runs the ticker while something is. A device that cannot open ends the calls
    /// that need it; a camera that cannot open only turns the video off.
    async fn sync_devices(&mut self, inner: &Arc<Inner>) {
        for _ in 0..3 {
            let active: Vec<ActiveCall> = lock(&inner.calls.book)
                .calls()
                .iter()
                .filter(|r| {
                    matches!(
                        r.state,
                        CallState::Connecting | CallState::Active | CallState::Reconnecting
                    )
                })
                .map(|r| ActiveCall {
                    id: device_id(&r.account, &r.info.id),
                    video: r.video_on,
                    screen: false,
                    muted: r.muted,
                })
                .collect();
            let failures = inner.calls.devices.sync_calls(&active);
            if failures.is_empty() {
                self.run_ticker(inner, !active.is_empty());
                return;
            }
            self.device_failures(inner, &failures).await;
        }
    }

    /// Starts the ticker that reads the devices every 20 ms, or stops it.
    fn run_ticker(&mut self, _inner: &Arc<Inner>, on: bool) {
        match (on, &self.ticker) {
            (true, None) => {
                let flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
                self.ticker = Some(flag.clone());
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let mut every = tokio::time::interval(Duration::from_millis(20));
                    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    while flag.load(Ordering::SeqCst) {
                        every.tick().await;
                        if tx.send(Work::Tick).is_err() {
                            break;
                        }
                    }
                });
            }
            (false, Some(flag)) => {
                flag.store(false, Ordering::SeqCst);
                self.ticker = None;
            }
            _ => {}
        }
    }

    /// What a device that failed means for the calls.
    async fn device_failures(&mut self, inner: &Arc<Inner>, failures: &[Failure]) {
        for f in failures {
            tracing::info!(target: "whinchat::calls", "a device failed: {:?} {:?}", f.slot, f.error);
        }
        if failures.iter().any(Failure::is_fatal_for_calls) {
            let all: Vec<CallKey> = lock(&inner.calls.book)
                .calls()
                .iter()
                .filter(|r| {
                    matches!(
                        r.state,
                        CallState::Connecting | CallState::Active | CallState::Reconnecting
                    )
                })
                .map(|r| (r.account.clone(), r.info.id.clone()))
                .collect();
            // "Locked" is the lock's doing, not the device's: the call ends as blocked for privacy.
            let input = if failures.iter().any(|f| f.error == DeviceError::Locked) {
                CallInput::Blocked(Block::Privacy)
            } else {
                CallInput::Failed(CallError::Device)
            };
            for (key, call) in all {
                self.step(inner, &key, &call, input, true).await;
            }
            return;
        }
        if failures.iter().any(|f| f.slot == Slot::Camera) {
            // The call goes on without picture.
            let changed: Vec<CallKey> = {
                let mut book = lock(&inner.calls.book);
                let rows: Vec<CallKey> = book
                    .calls()
                    .iter()
                    .filter(|r| r.video_on)
                    .map(|r| (r.account.clone(), r.info.id.clone()))
                    .collect();
                for (k, c) in &rows {
                    if let Some(r) = book.get_mut(k, c) {
                        r.video_on = false;
                    }
                }
                rows
            };
            for (k, c) in changed {
                if let Some(s) = self.routes.get(&(k, c)).copied() {
                    self.send_media(MediaCommand::SetVideoEnabled {
                        session: s,
                        enabled: false,
                    })
                    .await;
                }
            }
            inner.calls_changed();
        }
    }

    /// Hands what a tick made to the media sessions of the calls it is for.
    async fn deliver(
        &mut self,
        targets: Vec<crate::core::devices::Target>,
        audio: Vec<whinchat_media::proto::MediaFrame>,
        camera: Option<whinchat_media::proto::MediaFrame>,
        screen: Option<whinchat_media::proto::MediaFrame>,
    ) {
        for t in targets {
            let Some(session) =
                parse_device_id(&t.id).and_then(|(k, c)| self.routes.get(&(k, c)).copied())
            else {
                continue;
            };
            if t.audio {
                for f in &audio {
                    self.send_media(MediaCommand::Frame {
                        session,
                        frame: f.clone(),
                    })
                    .await;
                }
            }
            if t.camera
                && let Some(f) = &camera
            {
                self.send_media(MediaCommand::Frame {
                    session,
                    frame: f.clone(),
                })
                .await;
            }
            if t.screen
                && let Some(f) = &screen
            {
                self.send_media(MediaCommand::Frame {
                    session,
                    frame: f.clone(),
                })
                .await;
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
        let inserted = lock(&inner.calls.book).insert(key, info, now_ms());
        match inserted {
            Ok(()) => {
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
                if let Some(r) = lock(&inner.calls.book).get_mut(&key, &call) {
                    r.path = stats.path;
                }
                inner.calls_changed();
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
                // The sound of the other side goes to the speaker, its picture to the call window.
                match frame.data {
                    whinchat_media::proto::FrameData::Audio { pcm } => {
                        inner.calls.devices.play(&pcm);
                    }
                    whinchat_media::proto::FrameData::Video {
                        width,
                        height,
                        i420,
                    } => inner
                        .calls
                        .devices
                        .set_remote_video(crate::core::devices::VideoFrame {
                            width,
                            height,
                            i420,
                        }),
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
            relay_only: false,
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
        });
        inner.calls_changed();
    }
}

/// The name the device host knows a call by.
fn device_id(account: &str, call: &CallId) -> String {
    format!("{account}\n{}", call.0)
}

fn parse_device_id(id: &str) -> Option<CallKey> {
    id.split_once('\n')
        .map(|(a, c)| (a.to_string(), CallId(c.to_string())))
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
