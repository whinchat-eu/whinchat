//! The hub's side of voice and video calls: one task (the actor) that owns every call's
//! signalling and media wiring, so nothing races (`docs/calls-architecture.md`).
//!
//! Everything that happens to a call reaches the actor in order through one queue: the person's
//! commands, the backend's call events, the media process's events and the timers. The actor
//! moves the call's state machine (`CallBook`), talks to the backend (`start_call`, `hangup`,
//! `send_call_signal`, ...) and to the media process, and tells the interface through a revision.
//!
//! Every socket of a call is the network pump's ([`super::calls_net`]): the media process has none.
//! The pump applies the network rules (`deny_hosts`, `require_proxy`, "hide my IP address") to each
//! socket and each datagram; a call for which no allowed route exists ends as
//! `EndReason::NetworkBlocked` with the reason in the log.
//!
//! What it does not do (yet): capture or play (the interface does, after the person accepted), or
//! end calls by itself on lock and panic (the hook is [`Inner::calls_end_all`]). Nothing here logs
//! a name, a text, an address or a credential.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::mpsc;
use whinchat_media::client::{self, MediaClient};
use whinchat_media::proto::{
    Command as MediaCommand, Event as MediaEvent, FrameData, MAX_NET_BYTES, MediaError,
    MediaPolicy, MediaState, PathKind, SdpKind, SessionConfig, SessionId, SocketId, Track,
};
use whinchat_protocol::{
    AccountId, Block, CallDirection, CallError, CallEvent, CallId, CallInput, CallKind, CallSignal,
    CallState, ConversationId, ErrorKind, IceServer,
};

use super::calls_net::{NetMsg, Pump};

mod mix;
mod share;
use super::{Inner, lock};
use crate::core::calls::{
    self, ApplyError, CallBook, CallCommand, CallsConfig, CallsRules, CallsView, LogEntry,
    LogOutcome, MAX_BUFFERED_SIGNALS, MediaMode, NetBlock, Refusal,
};
use crate::core::devices::ring::{Ring, Tone};
use crate::core::devices::{ActiveCall, DeviceError, DeviceHost, Failure, Slot};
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
    /// The only place that opens a microphone, a speaker, a camera or a screen.
    pub(super) devices: Arc<DeviceHost>,
    /// The calls that exist and the log; read by the interface.
    book: Mutex<CallBook>,
    revision: AtomicI32,
    /// The newest remote picture of each call (the interface draws it; nothing is kept after the
    /// call).
    frames: Mutex<HashMap<(String, String), Arc<Picture>>>,
    /// The media process the actor uses, for the lock to stop it without waiting for the actor.
    media: Mutex<Option<Arc<MediaClient>>>,
    /// Hang-ups and refusals on their way to a backend (the actor does not wait for them).
    telling: Arc<AtomicUsize>,
    /// Grows with every end of all calls (lock, panic lock), at once and from any thread: no call
    /// gets a device until the actor ended them (also after an unlock that came first).
    ended: AtomicU64,
    tx: mpsc::UnboundedSender<Work>,
    rx: Mutex<Option<mpsc::UnboundedReceiver<Work>>>,
}

impl CallsHub {
    /// Whether a call can be carried at all (see `MediaMode::has_engine`).
    pub(super) fn has_engine(&self) -> bool {
        self.cfg.media.has_engine()
    }

    pub fn new(cfg: CallsConfig, devices: Arc<DeviceHost>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            cfg,
            devices,
            book: Mutex::new(CallBook::default()),
            revision: AtomicI32::new(1),
            frames: Mutex::new(HashMap::new()),
            media: Mutex::new(None),
            telling: Arc::new(AtomicUsize::new(0)),
            ended: AtomicU64::new(0),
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
    /// An event of the media process; a frame holds its slot of [`forward_media`] until the
    /// actor has handled it.
    Media(MediaEvent, Option<tokio::sync::OwnedSemaphorePermit>),
    /// The media process (of this start) or its pipe ended.
    MediaGone(u64),
    /// A timer: only valid while the call still has this epoch.
    Timeout {
        key: String,
        call: CallId,
        epoch: u64,
    },
    /// A tick of 20 ms while devices are open: the devices are read.
    Tick,
    /// A media session has been without a route for the ICE timeout: only valid while the
    /// outage `token` of that session still lasts.
    IceTimer {
        session: SessionId,
        token: u64,
    },
    /// Ends every call (lock, panic).
    EndAll(Block),
    ForgetAccount(String),
    /// The program ends: running calls are hung up so that the other side hears it.
    Exit,
    /// "Delete all local data": no call, no log line, no hint is left.
    Wipe,
    /// Time to ask the media process for its counters.
    StatsTick,
    /// The local network changed or the device woke up (`core::netwatch`).
    NetChanged(crate::core::netwatch::Change),
    /// A burst of network changes is over: only valid while it is still burst `token`.
    NetSettled {
        token: u64,
    },
    /// Test hook: a message as the network pump would send it.
    #[cfg(test)]
    Net(NetMsg),
}

/// What the actor loop picked up.
enum Next {
    Work(Work),
    Net(NetMsg),
}

type CallKey = (String, CallId);

/// The media session of a call's own media (the offer of this side in a call through a media
/// server, or the one session of a one-to-one call).
const MAIN: &str = "";
/// The most media sessions that receive other participants of one call through a media server
/// (the pipe holds 32 sessions for all calls).
const MAX_PEER_SESSIONS: usize = 24;

/// The actor's own state.
struct Actor {
    inner: Weak<Inner>,
    tx: mpsc::UnboundedSender<Work>,
    cfg: CallsConfig,
    media: Option<Arc<MediaClient>>,
    /// The media session of a call and one of its participants (`MAIN`: the call's own).
    routes: HashMap<(CallKey, String), SessionId>,
    back: HashMap<SessionId, (CallKey, String)>,
    /// Calls whose media goes through a media server (`CallEvent::MediaServer`): this side makes
    /// the offer of its own session and receives each participant in a session of its own.
    media_servers: std::collections::HashSet<CallKey>,
    /// Sessions that already made an offer.
    offered: std::collections::HashSet<SessionId>,
    /// The ICE servers a call was opened with (its participants' sessions use them too).
    ice: HashMap<CallKey, Vec<IceServer>>,
    /// Calls that accept candidates of the other side in a private network (the account's
    /// server is in one, or the person allowed it for the account).
    private_peers: std::collections::HashSet<CallKey>,
    /// Calls whose STUN and TURN servers may be in a private network (only because the
    /// account's server is in one).
    private_servers: std::collections::HashSet<CallKey>,
    next_session: u32,
    /// Sessions whose route is lost: the token of the outage and whether the restart was
    /// already asked for (once per outage; the outage ends when the route is back).
    ice_down: HashMap<SessionId, (u64, bool)>,
    /// Sessions that asked for an ICE restart and wait for its new offer.
    restarting: std::collections::HashSet<SessionId>,
    /// Every socket of every call.
    pump: Pump,
    /// Signals of a call that is still ringing (no media session yet), with their sender.
    pending: HashMap<CallKey, Vec<(String, CallSignal)>>,
    epochs: HashMap<CallKey, u64>,
    next_epoch: u64,
    /// Set while a ticker task runs for the devices; cleared to stop it.
    ticker: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Counts the starts of the media process: the end of an older one changes nothing.
    media_gen: u64,
    /// Set while a call has media: only then does the network watcher look.
    net_live: Arc<std::sync::atomic::AtomicBool>,
    /// The burst of network changes that waits to settle, and when it began.
    net_burst: Option<(u64, std::time::Instant)>,
    /// The voices of each call, mixed for the one speaker.
    mixers: HashMap<CallKey, mix::Mixer>,
    /// [`CallsHub::ended`] when the actor last ended all calls.
    ended_seen: u64,
}

impl Inner {
    /// Starts the actor (once, after the hub exists).
    pub(super) fn calls_start_actor(self: &Arc<Self>) {
        let Some(mut rx) = lock(&self.calls.rx).take() else {
            return;
        };
        let (net_tx, mut net_rx) = mpsc::channel(512);
        let mut actor = Actor {
            inner: Arc::downgrade(self),
            tx: self.calls.tx.clone(),
            cfg: self.calls.cfg.clone(),
            media: None,
            routes: HashMap::new(),
            back: HashMap::new(),
            media_servers: std::collections::HashSet::new(),
            offered: std::collections::HashSet::new(),
            ice: HashMap::new(),
            private_peers: std::collections::HashSet::new(),
            private_servers: std::collections::HashSet::new(),
            next_session: 1,
            ice_down: HashMap::new(),
            restarting: std::collections::HashSet::new(),
            pump: self.calls.cfg.net.pump(net_tx),
            pending: HashMap::new(),
            epochs: HashMap::new(),
            next_epoch: 1,
            ticker: None,
            media_gen: 0,
            net_live: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            net_burst: None,
            mixers: HashMap::new(),
            ended_seen: 0,
        };
        if let Some(watch) = &self.calls.cfg.net_watch {
            let tx = self.calls.tx.clone();
            watch.start(
                actor.net_live.clone(),
                Box::new(move |change| tx.send(Work::NetChanged(change)).is_ok()),
            );
        }
        let ticks = self.calls.tx.clone();
        self.spawn(async move {
            loop {
                tokio::time::sleep(STATS_EVERY).await;
                if ticks.send(Work::StatsTick).is_err() {
                    break;
                }
            }
        });
        self.spawn(async move {
            loop {
                let work = tokio::select! {
                    w = rx.recv() => match w {
                        Some(w) => Next::Work(w),
                        None => break,
                    },
                    Some(n) = net_rx.recv() => Next::Net(n),
                };
                let Some(inner) = actor.inner.upgrade() else {
                    break;
                };
                match work {
                    Next::Work(w) => actor.handle(&inner, w).await,
                    Next::Net(n) => actor.net_msg(&inner, n).await,
                }
            }
        });
    }

    /// Whether the address is hidden in calls now: the person's switch (the state holds it with
    /// the organisation's fixed value already applied), or the organisation's requirement.
    pub(super) fn calls_hide_ip(&self) -> bool {
        self.policy.hide_ip_required() || self.read(|s| s.calls_hide_ip)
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

    /// Test hook: an event as the media process would send it.
    #[cfg(test)]
    pub(super) fn calls_inject_media(&self, event: MediaEvent) {
        self.calls.send(Work::Media(event, None));
    }

    /// Test hook: a message as the network pump would send it.
    #[cfg(test)]
    pub(super) fn calls_inject_net(&self, msg: NetMsg) {
        self.calls.send(Work::Net(msg));
    }

    /// Ends every call at once: the panic lock and the lock screen call this. The media process
    /// stops here, without waiting for the actor (which may wait for a slow backend); the calls
    /// end and the backends are told through the actor, and it does not wait for their answers.
    pub(super) fn calls_end_all(&self, why: Block) {
        // No device for these calls again, although the actor may be busy for a while.
        self.calls.ended.fetch_add(1, Ordering::SeqCst);
        // First in the queue: the end of the stopped process must not end the calls as failed.
        self.calls.send(Work::EndAll(why));
        // (The handle stays: the actor's next start replaces it.)
        if let Some(media) = lock(&self.calls.media).as_ref() {
            media.stop();
        }
    }

    /// Test hook: the media process runs and its pipe is open.
    #[cfg(test)]
    pub(super) fn calls_media_running(&self) -> bool {
        lock(&self.calls.media)
            .as_ref()
            .is_some_and(|m| !m.is_closed())
    }

    /// Hangs up what runs and waits a moment (3 seconds at most) until the backends were told:
    /// the program ends right after. A call that only rings is left alone.
    pub(super) fn calls_hang_up_for_exit(&self) {
        let running = |inner: &Self| {
            lock(&inner.calls.book)
                .calls()
                .iter()
                .any(|r| r.state != CallState::Ringing)
                || inner.calls.telling.load(Ordering::SeqCst) > 0
        };
        if !running(self) {
            return;
        }
        self.calls.send(Work::Exit);
        let end = std::time::Instant::now() + Duration::from_secs(3);
        while running(self) && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Forgets every call, the log and the hints (after "delete all local data").
    pub(super) fn calls_wipe(&self) {
        self.calls.send(Work::Wipe);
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
        let mut notices: Vec<calls::NoticeRow> = book.notices().iter().cloned().collect();
        let mut keys: Vec<&str> = calls.iter().map(|c| c.account.as_str()).collect();
        keys.extend(log.iter().map(|e| e.account.as_str()));
        keys.extend(notices.iter().map(|n| n.account.as_str()));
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
            for n in &mut notices {
                n.peer.clear();
                n.conversation.clear();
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
            notices,
        }
    }

    /// The newest remote picture of a call as a `data:image/bmp` URL, at most 640 pixels wide;
    /// `""` when there is none (or while locked).
    pub(super) fn calls_frame_url(&self, key: &str, call: &str) -> String {
        if self.is_locked() {
            return String::new();
        }
        // The picture is taken out of the lock first: the media events that bring the next one
        // never wait for the conversion.
        let picture = lock(&self.calls.frames)
            .get(&(key.to_string(), call.to_string()))
            .cloned();
        picture.map_or_else(String::new, |p| {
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
        self.dispatch(inner, work).await;
        self.sync_devices(inner).await;
        self.net_live
            .store(!self.routes.is_empty(), Ordering::SeqCst);
    }

    async fn dispatch(&mut self, inner: &Arc<Inner>, work: Work) {
        match work {
            Work::Tick => {
                let pumped = inner.calls.devices.pump();
                self.deliver(pumped.targets, pumped.audio, pumped.camera, pumped.screen)
                    .await;
                self.device_failures(inner, &pumped.failures).await;
                inner.refresh_sharing();
            }
            Work::Command(c) => self.command(inner, c).await,
            Work::Backend(key, event) => self.backend_event(inner, &key, event).await,
            Work::Media(event, _slot) => self.media_event(inner, event).await,
            #[cfg(test)]
            Work::Net(msg) => self.net_msg(inner, msg).await,
            Work::IceTimer { session, token } => self.ice_timer(inner, session, token).await,
            Work::NetChanged(change) => self.net_changed(change),
            Work::NetSettled { token } => {
                if self.net_burst.is_some_and(|(t, _)| t == token) {
                    self.net_burst = None;
                    self.restart_all(inner).await;
                }
            }
            Work::MediaGone(generation) => {
                if generation != self.media_gen {
                    return;
                }
                self.media = None;
                self.pump.close_all();
                self.ice_down.clear();
                self.restarting.clear();
                let open: std::collections::BTreeSet<(String, CallId)> =
                    self.routes.keys().map(|(ck, _)| ck.clone()).collect();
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
                self.ended_seen = inner.calls.ended.load(Ordering::SeqCst);
                let all: Vec<(String, CallId)> = lock(&inner.calls.book)
                    .calls()
                    .iter()
                    .map(|r| (r.account.clone(), r.info.id.clone()))
                    .collect();
                for (key, call) in all {
                    self.step(inner, &key, &call, CallInput::Blocked(why), true)
                        .await;
                }
                // Also a process that a call started while the lock came (`calls_end_all`
                // stopped the one before).
                if let Some(media) = self.media.take() {
                    media.stop();
                }
            }
            Work::StatsTick => {
                let sessions: Vec<SessionId> = self.routes.values().copied().collect();
                for session in sessions {
                    self.send_media(MediaCommand::GetStats { session }).await;
                }
            }
            Work::Exit => {
                let running: Vec<CallKey> = lock(&inner.calls.book)
                    .calls()
                    .iter()
                    .filter(|r| r.state != CallState::Ringing)
                    .map(|r| (r.account.clone(), r.info.id.clone()))
                    .collect();
                for (key, call) in running {
                    self.step(inner, &key, &call, CallInput::Hangup, true).await;
                }
            }
            Work::Wipe => {
                let all: Vec<CallKey> = lock(&inner.calls.book)
                    .calls()
                    .iter()
                    .map(|r| (r.account.clone(), r.info.id.clone()))
                    .collect();
                // The accounts are signed out already: nobody is told.
                for (key, call) in all {
                    self.step(
                        inner,
                        &key,
                        &call,
                        CallInput::Blocked(Block::Privacy),
                        false,
                    )
                    .await;
                }
                lock(&inner.calls.book).clear_log();
                lock(&inner.calls.frames).clear();
                inner.calls.devices.forget_prefs();
                inner.calls_changed();
            }
            Work::ForgetAccount(key) => {
                lock(&inner.calls.book).drop_notices(&key);
                let all = lock(&inner.calls.book).of_account(&key);
                for call in all {
                    self.step(inner, &key, &call, CallInput::Hangup, false)
                        .await;
                    // Ringing calls have no hangup: they are gone with the account.
                    self.step(inner, &key, &call, CallInput::Decline, false)
                        .await;
                }
                // The names of the account's calls go with it (the lines of the calls just ended too).
                lock(&inner.calls.book).drop_log(&key);
                inner.calls_changed();
            }
        }
    }

    // ---- the devices ----

    /// Tells the device host which calls are past answering (the one place that decides what is
    /// open) and runs the ticker while something is. A device that cannot open ends the calls
    /// that need it; a camera that cannot open only turns the video off.
    async fn sync_devices(&mut self, inner: &Arc<Inner>) {
        // The ring first: a call that was just answered stops it before its own speaker opens.
        let prefs = lock(&inner.saved).calls.clone();
        let ring = ring_of(&lock(&inner.calls.book), &prefs);
        for f in inner.calls.devices.set_ring(ring) {
            tracing::info!(target: "whinchat::calls", "the ring has no speaker: {:?}", f.error);
        }
        for _ in 0..3 {
            // A lock whose end of the calls is still in the queue (the person may have unlocked
            // meanwhile): no call gets a device back, not even one answered after the lock.
            let lock_pending = inner.calls.ended.load(Ordering::SeqCst) != self.ended_seen;
            let active: Vec<ActiveCall> = lock(&inner.calls.book)
                .calls()
                .iter()
                .filter(|r| {
                    !lock_pending
                        && matches!(
                            r.state,
                            CallState::Connecting | CallState::Active | CallState::Reconnecting
                        )
                })
                .map(|r| ActiveCall {
                    id: device_id(&r.account, &r.info.id),
                    video: r.video_on,
                    screen: r.wants_screen(),
                    muted: r.muted,
                })
                .collect();
            let failures = inner.calls.devices.sync_calls(&active);
            if failures.is_empty() {
                self.run_ticker(inner, !active.is_empty() || ring.is_some());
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
        inner.screen_failed(failures);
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
                if let Some(s) = self.routes.get(&((k, c), MAIN.to_string())).copied() {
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
            let Some(session) = parse_device_id(&t.id)
                .and_then(|(k, c)| self.routes.get(&((k, c), MAIN.to_string())).copied())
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
                // The backend is told after the call ended here (`end`).
                self.step(inner, &account, &call, CallInput::Decline, true)
                    .await;
            }
            CallCommand::Hangup { account, call } => {
                let call = CallId(call);
                match state_of(inner, &account, &call) {
                    None | Some(CallState::Ringing) => {}
                    Some(_) => {
                        self.step(inner, &account, &call, CallInput::Hangup, true)
                            .await;
                    }
                }
            }
            CallCommand::SetScreenShare {
                account,
                call,
                enabled,
            } => {
                // The screen goes out on the video track: a voice call has none (no new offer).
                let allowed = inner
                    .read(|s| s.caps_of(&account))
                    .is_some_and(|c| c.call_screen_share && inner.policy.screen_share_allowed())
                    && is_video_call(inner, &account, &CallId(call.clone()));
                if !allowed && enabled {
                    return;
                }
                self.set_screen_share(inner, &account, &CallId(call), enabled)
                    .await;
            }
            CallCommand::Silence { account, call } => {
                if let Some(r) = lock(&inner.calls.book).get_mut(&account, &CallId(call)) {
                    r.hushed = true;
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
                    if let Some(s) = self.main_session(&(account, call)) {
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
                    .is_some_and(|c| c.call_video && inner.policy.call_video_allowed())
                    && is_video_call(inner, &account, &call);
                if !allowed && enabled {
                    return;
                }
                let set = lock(&inner.calls.book).get_mut(&account, &call).map(|r| {
                    r.video_on = enabled;
                });
                if set.is_some() {
                    if let Some(s) = self.main_session(&(account, call)) {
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
        // A blocked account (an insecure connection, a policy) does nothing, as for a message.
        if !inner.read(|s| s.account_usable(key)) {
            return;
        }
        if let Err(refusal) = calls::gate(&caps, &inner.policy, &inner.calls.cfg.media, kind) {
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
        self.make_offer(&(key.to_string(), call.clone())).await;
    }

    /// The media session of the call's own media.
    fn main_session(&self, ck: &CallKey) -> Option<SessionId> {
        self.routes.get(&(ck.clone(), MAIN.to_string())).copied()
    }

    /// Makes the offer of the call's own session, once.
    async fn make_offer(&mut self, ck: &CallKey) {
        if let Some(s) = self.main_session(ck)
            && self.offered.insert(s)
        {
            self.send_media(MediaCommand::CreateOffer { session: s })
                .await;
        }
    }

    async fn accept(&mut self, inner: &Arc<Inner>, key: &str, call: &CallId, kind: CallKind) {
        if state_of(inner, key, call) != Some(CallState::Ringing)
            || !inner.read(|s| s.account_usable(key))
        {
            return;
        }
        let (Some(instance), Some(account), Some(caps)) = (
            inner.instance(key),
            account_of(inner, key),
            inner.read(|s| s.caps_of(key)),
        ) else {
            return;
        };
        match calls::gate(&caps, &inner.policy, &inner.calls.cfg.media, kind) {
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
            // Answered as a voice call: the session has no video section, so the call is one.
            r.info.kind = kind;
        }
        if !self.open_media(inner, key, call, kind).await {
            return;
        }
        // A call through a media server: this side makes the offer, whoever rang.
        if self
            .media_servers
            .contains(&(key.to_string(), call.clone()))
        {
            self.make_offer(&(key.to_string(), call.clone())).await;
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
                // The callee of a one-to-one call is announced before its joining answers it.
                self.open_known_peers(inner, key, &call).await;
            }
            CallEvent::Signal { call, peer, signal } => {
                self.signal(inner, key, &call, &peer, signal).await;
            }
            CallEvent::PeerJoined { call, peer } => {
                let id = peer.id.clone();
                let added = lock(&inner.calls.book)
                    .get_mut(key, &call)
                    .is_some_and(|r| {
                        let fresh = r.peers.len() < whinchat_protocol::calls::MAX_CALL_PEERS
                            && !r.peers.iter().any(|p| p.id == peer.id);
                        if fresh {
                            r.peers.push(peer);
                        }
                        fresh
                    });
                if added {
                    inner.calls_changed();
                }
                // Through a media server every participant is received in a session of its own.
                if state_of(inner, key, &call).is_some_and(CallState::has_media) {
                    self.open_peer(inner, key, &call, &id).await;
                }
            }
            CallEvent::PeerLeft { call, peer } => {
                if let Some(r) = lock(&inner.calls.book).get_mut(key, &call) {
                    r.peers.retain(|p| p.id != peer);
                    inner.calls_changed();
                }
                self.close_peer(&(key.to_string(), call), &peer).await;
            }
            CallEvent::MediaServer { call } => {
                let ck = (key.to_string(), call.clone());
                if state_of(inner, key, &call).is_none() {
                    return;
                }
                self.media_servers.insert(ck.clone());
                // An answered call has its session by now; a ringing one makes the offer when it
                // is answered (`accept`).
                if state_of(inner, key, &call).is_some_and(CallState::has_media) {
                    self.make_offer(&ck).await;
                }
                self.open_known_peers(inner, key, &call).await;
            }
            CallEvent::Security { call, security } => {
                if let Some(r) = lock(&inner.calls.book).get_mut(key, &call) {
                    r.backend = security;
                    inner.calls_changed();
                }
            }
            // A hint only: no call, no media, nothing to answer.
            CallEvent::Notice(notice) => {
                lock(&inner.calls.book).add_notice(key, &notice, now_ms());
                inner.calls_changed();
            }
            _ => {}
        }
    }

    async fn incoming(&mut self, inner: &Arc<Inner>, key: &str, info: whinchat_protocol::CallInfo) {
        if info.direction != CallDirection::Incoming || !inner.read(|s| s.account_usable(key)) {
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
        if let Err(refusal) = calls::gate(
            &caps,
            &inner.policy,
            &inner.calls.cfg.media,
            CallKind::Audio,
        ) {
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

    /// A signalling message of the peer; `peer` names the session it is for (empty: the call's
    /// own, or the one other side of a one-to-one call).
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
        // (A call without a media server has one session: the peer's name is only a label.)
        let slot = if self.media_servers.contains(&ck) {
            peer
        } else {
            MAIN
        };
        let Some(session) = self.routes.get(&(ck.clone(), slot.to_string())).copied() else {
            // No media yet: only an incoming call that rings holds on to them.
            if rec == (CallDirection::Incoming, CallState::Ringing) {
                let held = self.pending.entry(ck).or_default();
                if held.len() < MAX_BUFFERED_SIGNALS {
                    held.push((peer.to_string(), signal));
                }
            }
            return;
        };
        // Who makes the offer of this session: the participants of a call through a media server
        // are received (the server offers); the call's own session is ours in such a call;
        // otherwise the caller offers.
        let we_offer = self.we_offer(&ck, slot, rec.0);
        // Only the candidates the interface accepts reach the engine, and only their addresses
        // receive datagrams of the session.
        let private_ok = self.private_peers.contains(&ck);
        let signal = match (signal, we_offer) {
            // Only an SDP that goes to the engine makes peers or starts an ICE round.
            (CallSignal::Offer(sdp), false) => {
                CallSignal::Offer(self.admit_sdp(session, &sdp, private_ok))
            }
            (CallSignal::Answer(sdp), true) => {
                CallSignal::Answer(self.admit_sdp(session, &sdp, private_ok))
            }
            // An offer to the one who offers, an answer to the one who answers: not for this call.
            (CallSignal::Offer(_) | CallSignal::Answer(_), _) => return,
            (CallSignal::Candidate(c), _) => {
                let Some(addr) = super::calls_net::peers::admit(&c, private_ok) else {
                    tracing::debug!(target: "whinchat::calls", "a candidate of the other side was refused");
                    return;
                };
                let _ = self.pump.allow_peer(session, addr);
                CallSignal::Candidate(c)
            }
            (other, _) => other,
        };
        match (signal, we_offer) {
            (CallSignal::Offer(sdp), false) => {
                self.send_media(MediaCommand::SetRemote {
                    session,
                    kind: SdpKind::Offer,
                    sdp,
                })
                .await;
                self.send_media(MediaCommand::CreateAnswer { session })
                    .await;
            }
            (CallSignal::Answer(sdp), true) => {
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
            // An offer to the one who offers, an answer to the one who answers: not for this call.
            _ => {}
        }
    }

    /// The SDP of the other side without the candidates the interface refuses; the addresses of
    /// the others become peers of the session in the pump.
    fn admit_sdp(&mut self, session: SessionId, sdp: &str, private_ok: bool) -> String {
        self.pump.peer_round(session, sdp);
        let (sdp, peers) = super::calls_net::peers::admit_sdp(sdp, private_ok);
        for addr in peers {
            let _ = self.pump.allow_peer(session, addr);
        }
        sdp
    }

    /// Who makes the offer of a media session: the participants of a call through a media server
    /// are received (the server offers); the call's own session is ours in such a call;
    /// otherwise the caller offers. Only the side that offers restarts ICE (no glare).
    fn we_offer(&self, ck: &CallKey, slot: &str, direction: CallDirection) -> bool {
        if !slot.is_empty() {
            false
        } else if self.media_servers.contains(ck) {
            true
        } else {
            direction == CallDirection::Outgoing
        }
    }

    // ---- the media process ----

    /// Follows the route of a session: a loss that lasts starts a timer, a route that is back
    /// ends the outage.
    fn note_route(&mut self, session: SessionId, state: MediaState) {
        match state {
            MediaState::Disconnected => {
                if !self.ice_down.contains_key(&session) {
                    self.arm_ice_timer(session);
                }
            }
            MediaState::Connected | MediaState::Failed | MediaState::Closed => {
                self.ice_down.remove(&session);
            }
            _ => {}
        }
    }

    /// Starts (or starts again) the outage clock of a session that has no route.
    fn arm_ice_timer(&mut self, session: SessionId) {
        let token = self.next_epoch;
        self.next_epoch += 1;
        self.ice_down.insert(session, (token, false));
        let (tx, after) = (self.tx.clone(), self.cfg.timeouts.ice_restart);
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(Work::IceTimer { session, token });
        });
    }

    /// A change of the local network: the restart waits until a burst of them is over.
    fn net_changed(&mut self, change: crate::core::netwatch::Change) {
        let Some(watch) = self.cfg.net_watch.clone() else {
            return;
        };
        tracing::debug!(target: "whinchat::calls", ?change, "local network changed");
        let token = self.next_epoch;
        self.next_epoch += 1;
        let now = std::time::Instant::now();
        let first = self.net_burst.map_or(now, |(_, first)| first);
        self.net_burst = Some((token, first));
        let wait = crate::core::netwatch::settle_wait(first, now, watch.settle());
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let _ = tx.send(Work::NetSettled { token });
        });
    }

    /// After a change of the local network every session whose side offers restarts ICE now:
    /// its old routes may be gone, and waiting for the outage timer would cost seconds of
    /// silence. A session that still has no route gets a fresh outage clock, so a restart on a
    /// network that was not ready yet is tried once more after the ICE timeout.
    async fn restart_all(&mut self, inner: &Arc<Inner>) {
        let mut sessions: Vec<SessionId> = self.back.keys().copied().collect();
        sessions.sort_unstable_by_key(|s| s.0);
        for session in sessions {
            if self.restart(inner, session).await {
                tracing::info!(target: "whinchat::calls", "ICE restart after a change of the local network");
                if self.ice_down.contains_key(&session) {
                    self.arm_ice_timer(session);
                }
            }
        }
    }

    /// The route of a session stayed lost for the ICE timeout: the side that offers asks the
    /// engine for a restart, once per outage.
    async fn ice_timer(&mut self, inner: &Arc<Inner>, session: SessionId, token: u64) {
        match self.ice_down.get_mut(&session) {
            Some((t, done)) if *t == token && !*done => *done = true,
            _ => return,
        }
        self.restart(inner, session).await;
    }

    /// Asks the engine for an ICE restart of a session, if this side offers, the call lives,
    /// no restart waits for its offer yet and the backend can carry a new offer. The pump closes
    /// its old allocations first and gathers again under the rules of the session. When the
    /// backend cannot carry a new offer nothing is asked: the reconnect timer of the call ends
    /// it. Whether the restart was asked for.
    async fn restart(&mut self, inner: &Arc<Inner>, session: SessionId) -> bool {
        if self.restarting.contains(&session) {
            return false;
        }
        let Some(((key, call), slot)) = self.back.get(&session).cloned() else {
            return false;
        };
        let ck = (key.clone(), call.clone());
        let Some((direction, state)) = lock(&inner.calls.book)
            .get(&key, &call)
            .map(|r| (r.info.direction, r.state))
        else {
            return false;
        };
        if !matches!(state, CallState::Active | CallState::Reconnecting)
            || !self.we_offer(&ck, &slot, direction)
        {
            return false;
        }
        if !inner
            .read(|s| s.caps_of(&key))
            .is_some_and(|c| c.call_reoffer)
        {
            tracing::info!(target: "whinchat::calls", "no ICE restart: the backend cannot carry a new offer");
            return false;
        }
        for socket in self.pump.regather(session) {
            self.send_media(MediaCommand::NetClosed { session, socket })
                .await;
        }
        self.restarting.insert(session);
        self.send_media(MediaCommand::RestartIce { session }).await;
        true
    }

    async fn media_event(&mut self, inner: &Arc<Inner>, event: MediaEvent) {
        let Some(session) = session_of(&event) else {
            return;
        };
        let Some(((key, call), peer)) = self.back.get(&session).cloned() else {
            return;
        };
        // What a participant's session reports is that participant's: only the call's own
        // session moves the call (a lost voice of one of many does not end the call).
        let own = peer == MAIN;
        if let MediaEvent::State { state, .. } = &event {
            self.note_route(session, *state);
        }
        match event {
            // (The setting as it is now counts too: switched on during a call, a new address of
            // this device, such as one an ICE restart gathers on another network, stays hidden.)
            MediaEvent::Sdp { .. } | MediaEvent::LocalCandidate { .. }
                if (lock(&inner.calls.book)
                    .get(&key, &call)
                    .is_some_and(|r| r.hide_ip)
                    || inner.calls_hide_ip())
                    && match &event {
                        MediaEvent::Sdp { sdp, .. } => names_a_local_address(sdp),
                        MediaEvent::LocalCandidate { candidate, .. } => {
                            names_a_local_address(candidate)
                        }
                        _ => false,
                    } =>
            {
                // The media process would tell the peer an address of this device although the
                // person asked to hide it: nothing is sent, the call ends (never silently).
                tracing::warn!(target: "whinchat::calls", "a call ended: the media process offered a direct candidate while the address is hidden");
                self.step(inner, &key, &call, CallInput::Blocked(Block::Privacy), true)
                    .await;
            }
            MediaEvent::LocalCandidate { candidate, .. }
                if !super::calls_net::peers::local_ok(&candidate) =>
            {
                tracing::warn!(target: "whinchat::calls", "the media process offered a candidate that must not be announced: dropped");
            }
            MediaEvent::Sdp { kind, sdp, .. } => {
                let sdp = super::calls_net::peers::local_sdp(&sdp);
                let signal = match kind {
                    SdpKind::Offer => CallSignal::Offer(sdp),
                    SdpKind::Answer => CallSignal::Answer(sdp),
                };
                if kind == SdpKind::Offer && self.restarting.remove(&session) {
                    // The offer of an ICE restart: a backend that fails to carry it does not end
                    // the call (the outage is why it was made); the reconnect timer decides.
                    if !push_signal(inner, &key, &call, &peer, &signal).await {
                        tracing::info!(target: "whinchat::calls", "the offer of an ICE restart was not sent");
                    }
                } else {
                    self.send_signal(inner, &key, &call, &peer, signal).await;
                }
            }
            MediaEvent::LocalCandidate { candidate, .. } => {
                self.send_signal(inner, &key, &call, &peer, CallSignal::Candidate(candidate))
                    .await;
            }
            MediaEvent::EndOfLocalCandidates { .. } => {
                self.send_signal(inner, &key, &call, &peer, CallSignal::EndOfCandidates)
                    .await;
            }
            MediaEvent::State { .. } if !own => {}
            MediaEvent::Security { .. } | MediaEvent::Stats { .. } if !own => {}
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
                let (changed, direct_while_hidden) = {
                    let mut book = lock(&inner.calls.book);
                    book.get_mut(&key, &call).map_or((false, false), |r| {
                        let before = (r.path, r.quality, r.rtt_ms);
                        r.path = stats.path;
                        r.quality = calls::quality_of(&stats);
                        r.rtt_ms = stats.rtt_ms;
                        (
                            before != (r.path, r.quality, r.rtt_ms),
                            r.relayed_only && stats.path == Some(PathKind::Direct),
                        )
                    })
                };
                if changed {
                    inner.calls_changed();
                }
                if direct_while_hidden {
                    // The address would be visible to the peer: this was never allowed to happen
                    // (no direct socket is opened). The call ends rather than leaks.
                    self.step(inner, &key, &call, CallInput::Blocked(Block::Privacy), true)
                        .await;
                }
            }
            MediaEvent::NetOpen {
                socket,
                transport,
                target,
                ..
            } => {
                self.pump.net_open(session, socket, transport, target);
            }
            MediaEvent::NetSend {
                socket, to, data, ..
            } => {
                if let Err(block) = self.pump.net_send(session, socket, to, data) {
                    self.note_block(inner, session, block);
                }
            }
            MediaEvent::NetClose { socket, .. } => self.pump.net_close(session, socket),
            MediaEvent::Error { error, .. } => {
                // What goes wrong in the session of one participant (an offer the engine will
                // not take) is that participant's: the session is closed and the call goes on.
                // Any participant of a group call can send such an offer.
                if !own
                    && !matches!(
                        error,
                        MediaError::NetworkBlocked
                            | MediaError::PolicyViolation
                            | MediaError::BadSdp
                            | MediaError::BadCandidate
                    )
                {
                    self.close_peer(&(key, call), &peer).await;
                    return;
                }
                let input = match error {
                    // The engine could not restart now (an offer is still open): the outage
                    // goes on and the reconnect timer decides.
                    MediaError::BadState if self.restarting.remove(&session) => None,
                    MediaError::NetworkBlocked => Some(CallInput::Blocked(Block::Network)),
                    MediaError::PolicyViolation => Some(CallInput::Blocked(Block::Policy)),
                    MediaError::BadSdp if !own => None,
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
                // The sound of the other side goes to the speaker; only the newest picture is
                // kept, for the call view.
                match frame.data {
                    FrameData::Audio { pcm } => {
                        let ready = self
                            .mixers
                            .entry((key.clone(), call.clone()))
                            .or_default()
                            .push(session, &pcm, frame.pts_us);
                        if !ready.is_empty() {
                            inner.calls.devices.play(&ready);
                        }
                    }
                    FrameData::Video {
                        width,
                        height,
                        i420,
                    } if matches!(frame.track, Track::Camera | Track::Screen) => {
                        lock(&inner.calls.frames).insert(
                            (key, call.0),
                            Arc::new(Picture {
                                width,
                                height,
                                i420,
                            }),
                        );
                    }
                    FrameData::Video { .. } => {}
                }
            }
            MediaEvent::Ready { .. } => {}
        }
    }

    async fn send_signal(
        &mut self,
        inner: &Arc<Inner>,
        key: &str,
        call: &CallId,
        peer: &str,
        signal: CallSignal,
    ) {
        // An empty peer is the call's own session (or the one other side of a 1:1 call).
        if !push_signal(inner, key, call, peer, &signal).await {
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
        // A process the lock stopped is not used again.
        if let Some(c) = self.media.as_ref().filter(|c| !c.is_closed()) {
            return Some(c.clone());
        }
        let started = match &self.cfg.media {
            MediaMode::Off => return None,
            MediaMode::Synthetic => Ok(client::spawn_synthetic().await),
            MediaMode::Process(exe) => client::spawn_process(exe.clone(), &[]).await,
        };
        let Ok((client, events)) = started else {
            tracing::warn!(target: "whinchat::calls", "the media process did not start");
            return None;
        };
        self.media_gen += 1;
        let generation = self.media_gen;
        tokio::spawn(forward_media(events, self.tx.clone(), generation));
        let client = Arc::new(client);
        self.media = Some(client.clone());
        if let Some(inner) = self.inner.upgrade() {
            *lock(&inner.calls.media) = Some(client.clone());
        }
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
        let mut ice: Vec<IceServer> = match (inner.instance(key), account_of(inner, key)) {
            (Some(i), Some(a)) => wait(i.call_ice_servers(&a)).await.unwrap_or_default(),
            _ => Vec::new(),
        };
        // The media process refuses an Open with one address it cannot read, the pump only skips
        // such an address: the readable ones go on, and the call keeps the other servers.
        for s in &mut ice {
            s.urls
                .retain(|u| whinchat_media::proto::ice_url_is_valid(u));
        }
        ice.retain(|s| !s.urls.is_empty());
        let Some(client) = self.client().await else {
            self.step(inner, key, call, CallInput::Failed(CallError::Media), true)
                .await;
            return false;
        };
        self.ice
            .insert((key.to_string(), call.clone()), ice.clone());
        let (allowed, server) = inner
            .read(|s| {
                s.slot(key)
                    .map(|x| (x.meta.calls_private_peers, x.meta.server.clone()))
            })
            .unwrap_or_default();
        let egress = self
            .cfg
            .net
            .egress
            .clone()
            .unwrap_or_else(whinchat_plugin_net::Egress::current);
        let dialer = self
            .cfg
            .net
            .dialer
            .clone()
            .unwrap_or_else(|| Arc::new(super::calls_net::SystemDialer));
        let server_private =
            super::calls_net::peers::server_is_private(server.as_deref(), &egress, &*dialer).await;
        if allowed || server_private {
            self.private_peers.insert((key.to_string(), call.clone()));
        }
        if server_private {
            self.private_servers.insert((key.to_string(), call.clone()));
        }
        let session = SessionId(self.next_session);
        self.next_session = self.next_session.wrapping_add(1).max(1);
        // "Hide my IP address": only relays, and no call without one.
        let relay_only = inner.calls_hide_ip();
        match self
            .pump
            .open_session_with(session, &ice, relay_only, server_private)
        {
            Ok(plan) => {
                if let Some(r) = lock(&inner.calls.book).get_mut(key, call) {
                    r.hide_ip = relay_only;
                    r.relayed_only = relay_only || !plan.direct_possible;
                    r.net_block = r.net_block.or(plan.note);
                }
                inner.calls_changed();
            }
            Err(block) => {
                // No allowed route: the call ends here, with the reason, and nothing was opened.
                tracing::info!(target: "whinchat::calls", "a call was blocked by the network rules");
                if let Some(r) = lock(&inner.calls.book).get_mut(key, call) {
                    r.net_block = Some(block);
                    r.hide_ip = relay_only;
                }
                self.step(inner, key, call, CallInput::Blocked(Block::Network), true)
                    .await;
                return false;
            }
        }
        let policy = MediaPolicy {
            relay_only,
            allow_video: inner.policy.call_video_allowed(),
            allow_screen: inner.policy.screen_share_allowed(),
        };
        let config = SessionConfig {
            kind,
            ice_servers: ice,
            policy,
        };
        let ck = (key.to_string(), call.clone());
        self.routes.insert((ck.clone(), MAIN.to_string()), session);
        self.back.insert(session, (ck, MAIN.to_string()));
        if client
            .send(MediaCommand::Open { session, config })
            .await
            .is_err()
        {
            self.pump.close_session(session);
            self.step(inner, key, call, CallInput::Failed(CallError::Media), true)
                .await;
            return false;
        }
        true
    }

    /// Participants announced before the call had media get their session now (`open_peer`
    /// skips the ones that have one).
    async fn open_known_peers(&mut self, inner: &Arc<Inner>, key: &str, call: &CallId) {
        if !state_of(inner, key, call).is_some_and(CallState::has_media) {
            return;
        }
        let known: Vec<String> = lock(&inner.calls.book)
            .get(key, call)
            .map_or_else(Vec::new, |r| r.peers.iter().map(|p| p.id.clone()).collect());
        for id in known {
            self.open_peer(inner, key, call, &id).await;
        }
    }

    /// Opens the session that receives one participant of a call through a media server (the
    /// server's offer for it arrives as a signal with this `peer`).
    async fn open_peer(&mut self, inner: &Arc<Inner>, key: &str, call: &CallId, peer: &str) {
        let ck = (key.to_string(), call.clone());
        if peer.is_empty()
            || !self.media_servers.contains(&ck)
            || self.routes.contains_key(&(ck.clone(), peer.to_string()))
            || self.routes.keys().filter(|(c, _)| *c == ck).count() > MAX_PEER_SESSIONS
        {
            return;
        }
        let Some(client) = self.client().await else {
            return;
        };
        let kind = lock(&inner.calls.book)
            .get(key, call)
            .map_or(CallKind::Audio, |r| r.info.kind);
        let ice = self.ice.get(&ck).cloned().unwrap_or_default();
        let session = SessionId(self.next_session);
        self.next_session = self.next_session.wrapping_add(1).max(1);
        // The same rules as for the call's own session: the pump opens every socket of it.
        let relay_only = inner.calls_hide_ip();
        let private_servers = self.private_servers.contains(&ck);
        if self
            .pump
            .open_session_with(session, &ice, relay_only, private_servers)
            .is_err()
        {
            tracing::info!(target: "whinchat::calls", "a participant is not received: the network rules allow no route");
            return;
        }
        // One send budget for the whole call.
        if let Some(main) = self.routes.get(&(ck.clone(), MAIN.to_string())).copied() {
            self.pump.share_limit(session, main);
        }
        let policy = MediaPolicy {
            relay_only,
            allow_video: inner.policy.call_video_allowed(),
            allow_screen: inner.policy.screen_share_allowed(),
        };
        let config = SessionConfig {
            kind,
            ice_servers: ice,
            policy,
        };
        self.routes.insert((ck.clone(), peer.to_string()), session);
        self.back.insert(session, (ck, peer.to_string()));
        if client
            .send(MediaCommand::Open { session, config })
            .await
            .is_err()
        {
            tracing::warn!(target: "whinchat::calls", "the media process does not answer");
            self.pump.close_session(session);
        }
    }

    /// Closes the session of a participant that left.
    async fn close_peer(&mut self, ck: &CallKey, peer: &str) {
        if peer.is_empty() {
            return;
        }
        if let Some(session) = self.routes.remove(&(ck.clone(), peer.to_string())) {
            if let Some(m) = self.mixers.get_mut(ck) {
                m.forget(session);
            }
            self.back.remove(&session);
            self.offered.remove(&session);
            self.ice_down.remove(&session);
            self.restarting.remove(&session);
            self.pump.close_session(session);
            self.send_media(MediaCommand::Close { session }).await;
        }
    }

    // ---- the network pump ----

    /// What the pump reports: answers for the media process, and candidates it gathered.
    async fn net_msg(&mut self, inner: &Arc<Inner>, msg: NetMsg) {
        match msg {
            NetMsg::Opened {
                session,
                socket,
                local,
            } => {
                self.send_media(MediaCommand::NetOpened {
                    session,
                    socket,
                    local,
                })
                .await;
            }
            NetMsg::Failed {
                session,
                socket,
                failure,
                block,
            } => {
                if let Some(b) = block {
                    self.note_block(inner, session, b);
                }
                self.send_media(MediaCommand::NetFailed {
                    session,
                    socket,
                    failure,
                })
                .await;
            }
            NetMsg::Recv {
                session,
                socket,
                from,
                data,
            } => {
                // A datagram larger than the process takes (up to 64 KiB arrive): the engine
                // would drop it anyway, and handing it over would end the call.
                if data.len() > MAX_NET_BYTES {
                    return;
                }
                let private_ok = self
                    .back
                    .get(&session)
                    .is_some_and(|(ck, _)| self.private_peers.contains(ck));
                self.pump.note_recv(session, from, &data, private_ok);
                self.send_media(MediaCommand::NetRecv {
                    session,
                    socket,
                    from,
                    data,
                })
                .await;
            }
            NetMsg::Closed { session, socket } => {
                if self.back.contains_key(&session) && socket.0 < super::calls_net::OWN_SOCKET_BASE
                {
                    self.send_media(MediaCommand::NetClosed { session, socket })
                        .await;
                }
            }
            NetMsg::Candidate {
                session,
                socket,
                line,
            } => {
                // (A candidate of an allocation that an ICE restart released is stale.)
                if let Some(command) = local_candidate_command(session, socket, &line)
                    && self.back.contains_key(&session)
                    && self.pump.has_socket(session, socket)
                {
                    self.send_media(command).await;
                }
            }
            NetMsg::GatherDone { session } => {
                if self.back.contains_key(&session) {
                    self.send_media(MediaCommand::LocalGatheringDone { session })
                        .await;
                }
            }
        }
    }

    /// Remembers the first thing the rules refused on a call (for the log and the message).
    fn note_block(&self, inner: &Arc<Inner>, session: SessionId, block: NetBlock) {
        let Some(((key, call), _)) = self.back.get(&session) else {
            return;
        };
        if let Some(r) = lock(&inner.calls.book).get_mut(key, call)
            && r.net_block.is_none()
        {
            r.net_block = Some(block);
        }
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
        self.mixers.remove(&ck);
        lock(&inner.calls.frames).remove(&(key.to_string(), call.0.clone()));
        inner.notify_withdraw(&format!("call-{}", call.0));
        self.media_servers.remove(&ck);
        self.ice.remove(&ck);
        self.private_peers.remove(&ck);
        self.private_servers.remove(&ck);
        let sessions: Vec<(String, SessionId)> = self
            .routes
            .iter()
            .filter(|((c, _), _)| *c == ck)
            .map(|((_, peer), s)| (peer.clone(), *s))
            .collect();
        for (peer, session) in sessions {
            self.routes.remove(&(ck.clone(), peer));
            self.back.remove(&session);
            self.offered.remove(&session);
            self.ice_down.remove(&session);
            self.restarting.remove(&session);
            // Every socket of the call goes first: nothing is left open when the call is over.
            self.pump.close_session(session);
            self.send_media(MediaCommand::Close { session }).await;
        }
        // The backend is told without waiting for its answer (a slow or hostile server must not
        // hold up the next call, the lock or the next event); `wait` bounds the task.
        if tell_backend
            && let Some(before) = before
            && let (Some(i), Some(a)) = (inner.instance(key), account_of(inner, key))
        {
            let telling = inner.calls.telling.clone();
            telling.fetch_add(1, Ordering::SeqCst);
            let call = call.clone();
            tokio::spawn(async move {
                // It never rang out loud: the timer of a missed call tells nobody.
                let _ = if before == CallState::Ringing {
                    wait(i.decline_call(&a, &call)).await
                } else {
                    wait(i.hangup(&a, &call)).await
                };
                telling.fetch_sub(1, Ordering::SeqCst);
            });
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
            net_block: None,
            started_ms: now_ms(),
            duration_ms: 0,
            seen: true,
        });
        inner.calls_changed();
    }
}

/// The name the device host knows a call by.
/// Hands a signal of a call to its backend; `false` when the backend refused it.
async fn push_signal(
    inner: &Arc<Inner>,
    key: &str,
    call: &CallId,
    peer: &str,
    signal: &CallSignal,
) -> bool {
    let (Some(instance), Some(account)) = (inner.instance(key), account_of(inner, key)) else {
        return true;
    };
    wait(instance.send_call_signal(&account, call, peer, signal))
        .await
        .is_ok()
}

/// Which tone plays: the ring while an incoming call rings out loud (the rules for notifications
/// let it, and nobody silenced it), else the ringback while an outgoing call rings at the other
/// end. One tone for all calls of all accounts and windows. Off with the person's choice.
fn ring_of(book: &CallBook, prefs: &crate::core::callprefs::CallPrefs) -> Option<Ring> {
    if !prefs.ring_sound || prefs.ring_volume == 0 {
        return None;
    }
    let tone = if book
        .calls()
        .iter()
        .any(|r| r.state == CallState::Ringing && !r.silent && !r.hushed)
    {
        Tone::Ring
    } else if book.calls().iter().any(|r| r.state == CallState::Calling) {
        Tone::Ringback
    } else {
        return None;
    };
    Some(Ring {
        tone,
        volume: prefs.ring_volume,
    })
}

fn device_id(account: &str, call: &CallId) -> String {
    format!("{account}\n{}", call.0)
}

fn parse_device_id(id: &str) -> Option<CallKey> {
    id.split_once('\n')
        .map(|(a, c)| (a.to_string(), CallId(c.to_string())))
}

/// Whether a text for the peer (an SDP, or one candidate line) holds a candidate that is not a
/// relayed one, or one that cannot be read: under "hide my IP address" that would tell the peer
/// an address of this device (the host or the reflexive address, or the base of a relay).
fn names_a_local_address(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .filter(|l| l.starts_with("a=candidate:") || l.starts_with("candidate:"))
        .any(|l| {
            !matches!(
                whinchat_media::sdp::validate_candidate(l),
                Ok(c) if c.typ == whinchat_media::sdp::CandidateType::Relay
            )
        })
}

fn state_of(inner: &Arc<Inner>, key: &str, call: &CallId) -> Option<CallState> {
    lock(&inner.calls.book).get(key, call).map(|r| r.state)
}

/// Whether the call's media session carries video (a video call, not answered as a voice call).
fn is_video_call(inner: &Arc<Inner>, key: &str, call: &CallId) -> bool {
    lock(&inner.calls.book)
        .get(key, call)
        .is_some_and(|r| r.info.kind == CallKind::Video)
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

/// The media command that hands a candidate the pump gathered (a relayed address, a reflexive one)
/// to the engine, bound to the pump's socket that carries it.
fn local_candidate_command(
    session: SessionId,
    socket: SocketId,
    line: &str,
) -> Option<MediaCommand> {
    Some(MediaCommand::AddLocalCandidate {
        session,
        socket,
        candidate: line.to_string(),
    })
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
        for ((conversation, peer), (direction, mut kind, how, duration_ms, ago)) in
            targets.into_iter().zip(lines)
        {
            // An audio-only demo (`WHINCHAT_DEMO_AUDIO_ONLY=1`) has no video lines either.
            if crate::core::demo::audio_only_demo() {
                kind = CallKind::Audio;
            }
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
                net_block: None,
            });
        }
        drop(book);
        self.calls_changed();
    }
}

/// Frames of the media process that may wait in the actor's queue, pictures and sound apart.
/// Only the newest picture is shown and older sound is stale; a stalled actor (a backend that
/// takes seconds) or a process that floods must not fill the memory with them.
const PICTURES_IN_FLIGHT: usize = 4;
const SOUNDS_IN_FLIGHT: usize = 256;

/// Hands the events of one start of the media process to the actor. The channel from the pipe
/// is bounded, the actor's queue is not: frames beyond [`PICTURES_IN_FLIGHT`] and
/// [`SOUNDS_IN_FLIGHT`] are dropped here. Other events always go on (none may be lost).
async fn forward_media(
    mut events: mpsc::Receiver<MediaEvent>,
    tx: mpsc::UnboundedSender<Work>,
    generation: u64,
) {
    let pictures = Arc::new(tokio::sync::Semaphore::new(PICTURES_IN_FLIGHT));
    let sounds = Arc::new(tokio::sync::Semaphore::new(SOUNDS_IN_FLIGHT));
    while let Some(event) = events.recv().await {
        let slot = match &event {
            MediaEvent::Frame { frame, .. } => {
                let slots = match frame.data {
                    FrameData::Video { .. } => &pictures,
                    FrameData::Audio { .. } => &sounds,
                };
                let Ok(slot) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                Some(slot)
            }
            _ => None,
        };
        if tx.send(Work::Media(event, slot)).is_err() {
            return;
        }
    }
    let _ = tx.send(Work::MediaGone(generation));
}

#[derive(Clone, Copy)]
enum EndReasonOrMissed {
    Missed,
    Ended(whinchat_protocol::EndReason),
}

#[cfg(test)]
mod forward_tests {
    use whinchat_media::proto::MediaFrame;

    use super::*;

    fn picture() -> MediaEvent {
        MediaEvent::Frame {
            session: SessionId(1),
            frame: MediaFrame {
                track: Track::Camera,
                pts_us: 0,
                data: FrameData::Video {
                    width: 1920,
                    height: 1080,
                    i420: vec![0; 1920 * 1080 * 3 / 2],
                },
            },
        }
    }

    /// A media process that floods pictures while the actor is busy: the actor's queue holds a
    /// few, the rest is dropped, and the events that are not frames still go through.
    #[tokio::test]
    async fn a_flood_of_frames_does_not_fill_the_actor_queue() {
        let (events, rx) = mpsc::channel(client::CHANNEL_DEPTH);
        let (tx, mut work) = mpsc::unbounded_channel();
        tokio::spawn(forward_media(rx, tx, 7));
        for _ in 0..1000 {
            let _ = events.try_send(picture());
            tokio::task::yield_now().await;
        }
        assert!(work.len() <= PICTURES_IN_FLIGHT, "{} queued", work.len());
        // The actor takes them: the slots come free, the next pictures pass.
        while work.try_recv().is_ok() {}
        events.send(picture()).await.unwrap();
        events
            .send(MediaEvent::Error {
                session: None,
                error: MediaError::Engine,
            })
            .await
            .unwrap();
        drop(events);
        let mut got = Vec::new();
        while let Some(w) = work.recv().await {
            got.push(match w {
                Work::Media(MediaEvent::Frame { .. }, Some(_)) => "frame",
                Work::Media(MediaEvent::Error { .. }, None) => "error",
                Work::MediaGone(7) => "gone",
                _ => "other",
            });
        }
        assert_eq!(got, ["frame", "error", "gone"]);
    }
}

#[cfg(test)]
mod guard_tests {
    use super::names_a_local_address;

    const RELAY: &str =
        "candidate:7 1 udp 16777215 203.0.113.5 50002 typ relay raddr 0.0.0.0 rport 0";

    #[test]
    fn only_relayed_candidates_may_go_to_the_peer_when_the_address_is_hidden() {
        assert!(!names_a_local_address(RELAY));
        assert!(!names_a_local_address(&format!("a={RELAY}")));
        assert!(!names_a_local_address(
            "v=0\r\ns=-\r\nt=0 0\r\na=ice-ufrag:x\r\n"
        ));
        // An SDP with a relay and a host line leaks through the host line.
        let sdp = format!(
            "v=0\r\ns=-\r\na={RELAY}\r\na=candidate:1 1 udp 2130706431 192.0.2.10 50000 typ host\r\n"
        );
        assert!(names_a_local_address(&sdp));
        for line in [
            "candidate:1 1 udp 2130706431 192.0.2.10 50000 typ host",
            "candidate:2 1 udp 1694498815 198.51.100.7 50001 typ srflx raddr 192.0.2.10 rport 50000",
            "candidate:3 1 udp 1 198.51.100.7 50001 typ prflx",
            // A line that cannot be read is not trusted either.
            "candidate:4 garbage",
            "a=candidate:",
        ] {
            assert!(names_a_local_address(line), "{line}");
        }
    }
}
