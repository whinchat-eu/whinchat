//! The client: [`RemoteBackend`] implements `Backend` over the wire.
//!
//! Many calls share one connection (request ids). A call whose future is
//! dropped sends `Cancel`. Lists arrive in chunks; `conversations_chunked`
//! and `messages_chunked` give them to the caller as a `Stream`, the trait
//! methods collect them. Events survive a restart of the backend process:
//! the client reports `Reconnecting` and attaches to the new process's
//! stream.

use std::any::Any;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures::StreamExt;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use whinchat_protocol::{
    Account, AccountId, AccountKind, AttachmentChunk, AttachmentId, AttachmentUpload, Backend,
    BoxFuture, BoxStream, Calendar, CalendarEvent, CalendarEventId, CalendarId, CallId, CallInfo,
    CallKind, CallSignal, Capabilities, ConnectionState, Conversation, ConversationId, DataSheet,
    Error, ErrorKind, Event, IceServer, KeyBackupState, Member, Mention, Message, MessageId,
    MuteSetting, NewPoll, OutgoingMessage, Person, Presence, PrivacySettings, ReactionAction,
    RecoveryKey, Result, SecurityInfo, SecurityPolicy, SignInMethod, SignInOutcome, SignInPrompt,
    Space, SpaceRoom, SsoOptions, TimeRange, VerificationEmoji, VerificationId,
};
use whinchat_sandbox::SandboxReport;

use crate::wire::{
    ATTACHMENT_WINDOW, Data, EVENT_WINDOW, Frame, Hello, MAX_LIST_ITEMS, Redacted, Request,
    Response, WIRE_VERSION, Welcome, WireError, WireEvent, encode_frame, read_frame, write_encoded,
};

/// A byte stream the client can talk over.
pub trait Duplex: AsyncRead + AsyncWrite + Send + Unpin + 'static {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> Duplex for T {}

/// A boxed [`Duplex`].
pub type BoxedStream = Box<dyn Duplex>;

/// Why a connection ended, as reported to the [`Link`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CloseReason {
    /// The stream ended or failed (the process died or closed it).
    Eof,
    /// Nothing came from the peer for `ping_interval * ping_misses`.
    Heartbeat,
    /// The peer broke the protocol.
    Protocol(String),
    /// The handshake was refused (version, backend or profile mismatch):
    /// starting the process again will not help.
    Rejected(String),
    /// The peer announced a clean shutdown.
    PeerShutdown,
    /// The client side was dropped.
    Stopped,
}

/// Where the client gets its connections from. A supervisor implements it:
/// `next_stream` hands over the stream of the newest process and waits when
/// there is none yet. Returning `None` ends the client for good.
pub trait Link: Send + Sync + 'static {
    /// The next stream, newer than generation `after`; `None` when there will
    /// be none.
    fn next_stream(&self, after: u64) -> BoxFuture<'_, Option<(u64, BoxedStream)>>;

    /// The handshake of `generation` succeeded.
    fn on_connected(&self, _generation: u64) {}

    /// The connection of `generation` ended.
    fn on_closed(&self, _generation: u64, _reason: &CloseReason) {}
}

/// Settings of a [`RemoteBackend`].
#[derive(Clone, Debug)]
pub struct ConnectOptions {
    /// `Backend::id` of the process.
    pub backend: &'static str,
    /// The profile the process serves.
    pub profile: String,
    /// The account the client expects, when known.
    pub account: Option<AccountId>,
    /// A ping every this long ...
    pub ping_interval: Duration,
    /// ... and this many silent intervals mean the process is dead.
    pub ping_misses: u32,
    pub handshake_timeout: Duration,
    /// How long a call waits for a connection while the process (re)starts.
    pub wait_for_connection: Duration,
}

impl ConnectOptions {
    #[must_use]
    pub fn new(backend: &'static str, profile: &str) -> Self {
        Self {
            backend,
            profile: profile.to_string(),
            account: None,
            ping_interval: Duration::from_secs(5),
            ping_misses: 3,
            handshake_timeout: Duration::from_secs(10),
            wait_for_connection: Duration::from_secs(5),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn lost() -> Error {
    Error::new(
        ErrorKind::Network,
        "The backend process stopped or restarted; try again",
    )
}

fn unexpected() -> Error {
    Error::new(
        ErrorKind::Service,
        "The backend process sent an unexpected answer",
    )
}

// ---------------------------------------------------------------------------
// One connection

enum Inbound {
    Response(Response),
    Data(Data),
    End(Option<Error>),
    Lost,
}

enum Kind {
    Call,
    List { limit: usize, got: usize },
    Stream { credit_left: u32 },
}

struct Pend {
    tx: mpsc::UnboundedSender<Inbound>,
    kind: Kind,
}

struct Conn {
    generation: u64,
    out: mpsc::UnboundedSender<Vec<u8>>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Pend>>,
    dead: AtomicBool,
    base: Instant,
    /// Milliseconds since `base` of the last frame from the peer.
    last_rx_ms: AtomicU64,
    pongs: Mutex<HashMap<u64, oneshot::Sender<()>>>,
}

impl Conn {
    fn send(&self, frame: &Frame) -> Result<()> {
        // What the host would refuse fails this call only, not the whole connection.
        frame
            .check()
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "The request is too large"))?;
        let bytes = encode_frame(frame).map_err(|e| match e {
            WireError::TooLarge(_) => {
                Error::new(ErrorKind::InvalidInput, "The request is too large")
            }
            _ => Error::new(ErrorKind::Service, "The request cannot be encoded"),
        })?;
        self.out.send(bytes).map_err(|_| lost())
    }

    fn open(
        self: &Arc<Self>,
        request: Request,
        kind: Kind,
        permit: OwnedSemaphorePermit,
    ) -> Result<Call> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::unbounded_channel();
        {
            let mut pending = lock(&self.pending);
            if self.dead.load(Ordering::Acquire) {
                return Err(lost());
            }
            pending.insert(id, Pend { tx, kind });
        }
        let call = Call {
            conn: self.clone(),
            id,
            rx,
            live: true,
            consumed: 0,
            _permit: permit,
        };
        // On failure `call` is dropped and cancels itself.
        self.send(&Frame::Request { id, request })?;
        Ok(call)
    }

    fn cancel(&self, id: u64) {
        if lock(&self.pending).remove(&id).is_some() {
            let _ = self.send(&Frame::Cancel { id });
        }
    }

    fn grant(&self, id: u64, items: u32) {
        if let Some(Pend {
            kind: Kind::Stream { credit_left },
            ..
        }) = lock(&self.pending).get_mut(&id)
        {
            *credit_left += items;
            let _ = self.send(&Frame::Credit { id, items });
        }
    }

    /// Everything still waiting learns that the connection is gone.
    fn fail_all(&self) {
        let mut pending = lock(&self.pending);
        self.dead.store(true, Ordering::Release);
        for (_, p) in pending.drain() {
            let _ = p.tx.send(Inbound::Lost);
        }
        lock(&self.pongs).clear();
    }

    fn touch(&self) {
        let ms = u64::try_from(self.base.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last_rx_ms.store(ms, Ordering::Relaxed);
    }

    fn silence(&self) -> Duration {
        let now = u64::try_from(self.base.elapsed().as_millis()).unwrap_or(u64::MAX);
        Duration::from_millis(now.saturating_sub(self.last_rx_ms.load(Ordering::Relaxed)))
    }

    /// Handles one frame from the peer. `Err` ends the connection.
    fn dispatch(&self, frame: Frame) -> std::result::Result<(), CloseReason> {
        match frame {
            Frame::Response { id, response } => {
                let mut pending = lock(&self.pending);
                let stays = matches!(
                    (pending.get(&id).map(|p| &p.kind), &response),
                    (Some(Kind::Stream { .. }), Response::StreamOpen)
                );
                if stays {
                    if let Some(p) = pending.get(&id) {
                        let _ = p.tx.send(Inbound::Response(response));
                    }
                } else if let Some(p) = pending.remove(&id) {
                    let _ = p.tx.send(Inbound::Response(response));
                }
            }
            Frame::Data { id, data } => {
                let mut pending = lock(&self.pending);
                let Some(p) = pending.get_mut(&id) else {
                    return Ok(()); // cancelled meanwhile
                };
                let violation = match &mut p.kind {
                    Kind::List { limit, got } => {
                        *got += data_len(&data);
                        (*got > *limit).then_some("more items than asked for")
                    }
                    Kind::Stream { credit_left } => {
                        if *credit_left == 0 {
                            Some("data without credit")
                        } else {
                            *credit_left -= 1;
                            None
                        }
                    }
                    Kind::Call => Some("data for a call"),
                };
                if let Some(why) = violation {
                    if let Some(p) = pending.remove(&id) {
                        let e =
                            Error::new(ErrorKind::Service, format!("Protocol violation: {why}"));
                        let _ = p.tx.send(Inbound::End(Some(e)));
                    }
                    let _ = self.send(&Frame::Cancel { id });
                } else {
                    let _ = p.tx.send(Inbound::Data(data));
                }
            }
            Frame::StreamEnd { id, error } => {
                if let Some(p) = lock(&self.pending).remove(&id) {
                    let _ = p.tx.send(Inbound::End(error));
                }
            }
            Frame::Pong { nonce } => {
                if let Some(tx) = lock(&self.pongs).remove(&nonce) {
                    let _ = tx.send(());
                }
            }
            // The host never pings (the heartbeat is the client's). Answering
            // would let a hostile host grow our unbounded write queue by
            // pinging without reading.
            Frame::Shutdown => return Err(CloseReason::PeerShutdown),
            _ => {
                return Err(CloseReason::Protocol(
                    "unexpected frame from the server".into(),
                ));
            }
        }
        Ok(())
    }
}

fn data_len(d: &Data) -> usize {
    match d {
        Data::Conversations(v) => v.len(),
        Data::Messages(v) => v.len(),
        Data::CalendarEvents(v) => v.len(),
        Data::People(v) => v.len(),
        Data::Attachment(_) | Data::Event(_) => 1,
    }
}

/// An outstanding request. Dropping it before its end cancels the request.
struct Call {
    conn: Arc<Conn>,
    id: u64,
    rx: mpsc::UnboundedReceiver<Inbound>,
    live: bool,
    consumed: u32,
    _permit: OwnedSemaphorePermit,
}

#[allow(clippy::large_enum_variant)] // moved once, never stored in bulk
enum Item {
    Data(Data),
    End(Option<Error>),
    Lost,
}

impl Call {
    async fn recv(&mut self) -> Inbound {
        let inbound = self.rx.recv().await.unwrap_or(Inbound::Lost);
        if !matches!(
            inbound,
            Inbound::Data(_) | Inbound::Response(Response::StreamOpen)
        ) {
            self.live = false; // the request is over; nothing to cancel
        }
        inbound
    }

    /// The next data item of a list or stream. A consumed item of a stream
    /// gives credit back in batches.
    async fn next_item(&mut self, window: u32) -> Item {
        match self.recv().await {
            Inbound::Data(d) => {
                self.consumed += 1;
                if self.consumed >= (window / 2).max(1) {
                    self.conn.grant(self.id, std::mem::take(&mut self.consumed));
                }
                Item::Data(d)
            }
            Inbound::End(e) => Item::End(e),
            Inbound::Response(Response::Done { .. }) => Item::End(None),
            Inbound::Response(Response::Err(e)) => Item::End(Some(e)),
            Inbound::Response(_) => Item::End(Some(unexpected())),
            Inbound::Lost => Item::Lost,
        }
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        if self.live {
            self.conn.cancel(self.id);
        }
    }
}

// ---------------------------------------------------------------------------
// The shared state of a RemoteBackend

#[derive(Clone)]
enum ConnState {
    Down,
    Up(Arc<Conn>),
    Closed,
}

#[derive(Default, Clone)]
struct Session {
    privacy: Option<PrivacySettings>,
    policy: Option<SecurityPolicy>,
}

struct Shared {
    opts: ConnectOptions,
    link: Arc<dyn Link>,
    state: watch::Sender<ConnState>,
    statics: Mutex<(Capabilities, DataSheet)>,
    /// What the host said about its sandbox in the last handshake.
    sandbox: Arc<Mutex<SandboxReport>>,
    /// What the interface set per account; replayed after a restart so the
    /// new process does not run with weaker settings.
    session: Mutex<HashMap<AccountId, Session>>,
    permits: Arc<Semaphore>,
    stop: watch::Sender<bool>,
    next_nonce: AtomicU64,
}

impl Shared {
    /// The connection, waiting up to `wait_for_connection` for a restart.
    async fn conn(&self) -> Result<Arc<Conn>> {
        let mut rx = self.state.subscribe();
        let wait = async {
            loop {
                match &*rx.borrow_and_update() {
                    ConnState::Up(c) => return Ok(c.clone()),
                    ConnState::Closed => {
                        return Err(Error::new(
                            ErrorKind::Network,
                            "The backend process has stopped",
                        ));
                    }
                    ConnState::Down => {}
                }
                if rx.changed().await.is_err() {
                    return Err(lost());
                }
            }
        };
        tokio::time::timeout(self.opts.wait_for_connection, wait)
            .await
            .unwrap_or_else(|_| {
                Err(Error::new(
                    ErrorKind::Network,
                    "The backend process is not running (restarting)",
                ))
            })
    }

    async fn start(&self, request: Request, kind: Kind) -> Result<Call> {
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| lost())?;
        self.conn().await?.open(request, kind, permit)
    }

    async fn unary(&self, request: Request) -> Result<Response> {
        let mut call = self.start(request, Kind::Call).await?;
        match call.recv().await {
            Inbound::Response(Response::Err(e)) => Err(e),
            Inbound::Response(r) => Ok(r),
            Inbound::Lost => Err(lost()),
            _ => Err(unexpected()),
        }
    }

    async fn unary_as<T>(
        &self,
        request: Request,
        f: impl FnOnce(Response) -> Option<T>,
    ) -> Result<T> {
        f(self.unary(request).await?).ok_or_else(unexpected)
    }

    async fn unit(&self, request: Request) -> Result<()> {
        self.unary_as(request, |r| matches!(r, Response::Unit).then_some(()))
            .await
    }

    /// A stream request: waits for the answer that opens it.
    async fn open_stream(&self, request: Request, window: u32) -> Result<Call> {
        let mut call = self
            .start(
                request,
                Kind::Stream {
                    credit_left: window,
                },
            )
            .await?;
        match call.recv().await {
            Inbound::Response(Response::StreamOpen) => Ok(call),
            Inbound::Response(Response::Err(e)) => Err(e),
            Inbound::Lost => Err(lost()),
            _ => Err(unexpected()),
        }
    }

    async fn list<T: Send + 'static>(
        self: &Arc<Self>,
        request: Request,
        limit: usize,
        extract: fn(Data) -> Option<Vec<T>>,
    ) -> Result<Vec<T>> {
        let mut chunks = self.chunked(request, limit, extract);
        let mut all = Vec::new();
        while let Some(chunk) = chunks.next().await {
            all.extend(chunk?);
        }
        Ok(all)
    }

    fn chunked<T: Send + 'static>(
        self: &Arc<Self>,
        request: Request,
        limit: usize,
        extract: fn(Data) -> Option<Vec<T>>,
    ) -> BoxStream<'static, Result<Vec<T>>> {
        struct St {
            shared: Arc<Shared>,
            request: Option<Request>,
            call: Option<Call>,
        }
        let limit = limit.min(MAX_LIST_ITEMS);
        let st = St {
            shared: self.clone(),
            request: Some(request),
            call: None,
        };
        futures::stream::unfold(Some(st), move |st| async move {
            let mut st = st?;
            if let Some(request) = st.request.take() {
                match st.shared.start(request, Kind::List { limit, got: 0 }).await {
                    Ok(call) => st.call = Some(call),
                    Err(e) => return Some((Err(e), None)),
                }
            }
            match st.call.as_mut()?.next_item(1).await {
                Item::Data(d) => match extract(d) {
                    Some(v) => Some((Ok(v), Some(st))),
                    None => Some((Err(unexpected()), None)),
                },
                Item::End(None) => None,
                Item::End(Some(e)) => Some((Err(e), None)),
                Item::Lost => Some((Err(lost()), None)),
            }
        })
        .boxed()
    }

    async fn download(
        self: &Arc<Self>,
        request: Request,
    ) -> Result<BoxStream<'static, Result<AttachmentChunk>>> {
        let call = self.open_stream(request, ATTACHMENT_WINDOW).await?;
        Ok(futures::stream::unfold(Some(call), |call| async move {
            let mut call = call?;
            match call.next_item(ATTACHMENT_WINDOW).await {
                Item::Data(Data::Attachment(c)) => Some((Ok(c), Some(call))),
                Item::Data(_) => Some((Err(unexpected()), None)),
                Item::End(None) => None,
                Item::End(Some(e)) => Some((Err(e), None)),
                Item::Lost => Some((Err(lost()), None)),
            }
        })
        .boxed())
    }

    fn remember(&self, account: &AccountId, f: impl FnOnce(&mut Session)) {
        f(lock(&self.session).entry(account.clone()).or_default());
    }
}

// ---------------------------------------------------------------------------
// The connection manager

async fn manage(shared: Arc<Shared>) {
    let mut generation = 0;
    let mut stop = shared.stop.subscribe();
    loop {
        let next = tokio::select! {
            n = shared.link.next_stream(generation) => n,
            _ = stop.wait_for(|s| *s) => None,
        };
        let Some((gen_no, stream)) = next else { break };
        generation = gen_no;
        let reason = run_connection(&shared, gen_no, stream, &mut stop).await;
        shared.state.send_replace(ConnState::Down);
        shared.link.on_closed(gen_no, &reason);
        if reason == CloseReason::Stopped {
            break;
        }
    }
    shared.state.send_replace(ConnState::Closed);
}

async fn run_connection(
    shared: &Arc<Shared>,
    generation: u64,
    mut stream: BoxedStream,
    stop: &mut watch::Receiver<bool>,
) -> CloseReason {
    // Handshake.
    let hello = Frame::Hello(Hello {
        wire_version: WIRE_VERSION,
        backend: shared.opts.backend.to_string(),
        profile: shared.opts.profile.clone(),
        account: shared.opts.account.clone(),
    });
    let handshake = async {
        let bytes = encode_frame(&hello).map_err(|e| e.to_string())?;
        write_encoded(&mut stream, &bytes)
            .await
            .map_err(|e| e.to_string())?;
        match read_frame(&mut stream).await {
            Ok(Some(Frame::Welcome(w))) => Ok(w),
            Ok(_) => Err("no welcome".to_string()),
            Err(e) => Err(e.to_string()),
        }
    };
    let welcome = match tokio::time::timeout(shared.opts.handshake_timeout, handshake).await {
        Ok(Ok(w)) => w,
        Ok(Err(why)) => return CloseReason::Protocol(why),
        Err(_) => return CloseReason::Protocol("handshake timed out".into()),
    };
    match welcome {
        Welcome::Accepted {
            wire_version,
            backend,
            capabilities,
            data_sheet,
            sandbox,
            ..
        } if wire_version == WIRE_VERSION && backend == shared.opts.backend => {
            *lock(&shared.statics) = (capabilities, data_sheet);
            *lock(&shared.sandbox) = sandbox;
        }
        Welcome::Rejected { reason, .. } => return CloseReason::Rejected(reason),
        Welcome::Accepted { .. } => {
            return CloseReason::Rejected(
                "the process answered with another version or backend".into(),
            );
        }
    }

    let (mut rd, mut wr) = tokio::io::split(stream);
    let (out, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let conn = Arc::new(Conn {
        generation,
        out,
        next_id: AtomicU64::new(0),
        pending: Mutex::new(HashMap::new()),
        dead: AtomicBool::new(false),
        base: Instant::now(),
        last_rx_ms: AtomicU64::new(0),
        pongs: Mutex::new(HashMap::new()),
    });
    let writer = tokio::spawn(async move {
        while let Some(bytes) = out_rx.recv().await {
            if write_encoded(&mut wr, &bytes).await.is_err() {
                break;
            }
        }
    });
    let reader = {
        let conn = conn.clone();
        tokio::spawn(async move {
            let reason = loop {
                match read_frame(&mut rd).await {
                    Ok(Some(frame)) => {
                        conn.touch();
                        if let Err(reason) = conn.dispatch(frame) {
                            break reason;
                        }
                    }
                    Ok(None) | Err(WireError::Io(_)) => break CloseReason::Eof,
                    Err(e) => break CloseReason::Protocol(e.to_string()),
                }
            };
            conn.fail_all();
            reason
        })
    };

    // Hand the settings the interface made to the new process before anyone
    // else can call it.
    let session: Vec<_> = lock(&shared.session).clone().into_iter().collect();
    for (account, s) in session {
        let mut replays = Vec::new();
        if let Some(settings) = s.privacy {
            replays.push(Request::SetPrivacy {
                account: account.clone(),
                settings,
            });
        }
        if let Some(policy) = s.policy {
            replays.push(Request::SetSecurityPolicy {
                account: account.clone(),
                policy,
            });
        }
        for request in replays {
            let Ok(p) = shared.permits.clone().acquire_owned().await else {
                break;
            };
            if let Ok(mut call) = conn.open(request, Kind::Call, p) {
                // The answer does not matter: a process without a sign-in
                // refuses, and the interface sets it again at sign-in.
                let _ = tokio::time::timeout(shared.opts.handshake_timeout, call.recv()).await;
            }
        }
    }

    shared.state.send_replace(ConnState::Up(conn.clone()));
    shared.link.on_connected(generation);

    let mut tick = tokio::time::interval(shared.opts.ping_interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    let mut reader = reader;
    let reason = loop {
        tokio::select! {
            r = &mut reader => break r.unwrap_or(CloseReason::Eof),
            _ = tick.tick() => {
                if conn.silence() > shared.opts.ping_interval * shared.opts.ping_misses {
                    break CloseReason::Heartbeat;
                }
                let nonce = shared.next_nonce.fetch_add(1, Ordering::Relaxed);
                let _ = conn.send(&Frame::Ping { nonce });
            }
            _ = stop.wait_for(|s| *s) => {
                let _ = conn.send(&Frame::Shutdown);
                break CloseReason::Stopped;
            }
        }
    };
    conn.fail_all();
    if reason == CloseReason::Stopped {
        // Let the goodbye out before the stream closes.
        let _ = tokio::time::timeout(Duration::from_millis(500), writer).await;
    } else {
        writer.abort();
    }
    reader.abort();
    reason
}

// ---------------------------------------------------------------------------
// The backend

/// A [`Backend`] that lives in another process.
///
/// The synchronous trait methods (`id`, `capabilities`, `data_sheet`) answer
/// from what the handshake delivered; before the first connection that is
/// nothing (`Capabilities::default`). `set_privacy` and
/// `set_security_policy` are remembered per account and sent again after
/// every restart of the process.
pub struct RemoteBackend {
    shared: Arc<Shared>,
    _keepalive: Option<Box<dyn Any + Send + Sync>>,
}

struct OnceLink(Mutex<Option<BoxedStream>>);

impl Link for OnceLink {
    fn next_stream(&self, after: u64) -> BoxFuture<'_, Option<(u64, BoxedStream)>> {
        let stream = lock(&self.0).take();
        Box::pin(async move { stream.map(|s| (after + 1, s)) })
    }
}

impl RemoteBackend {
    /// A client that takes its connections from `link`. Needs a running
    /// tokio runtime. `keepalive` is dropped with the client (a supervisor
    /// uses it to stop its process then).
    ///
    /// # Panics
    /// Without a tokio runtime.
    pub fn new(
        opts: ConnectOptions,
        link: Arc<dyn Link>,
        keepalive: Option<Box<dyn Any + Send + Sync>>,
    ) -> Self {
        let (state, _) = watch::channel(ConnState::Down);
        let (stop, _) = watch::channel(false);
        let shared = Arc::new(Shared {
            opts,
            link,
            state,
            statics: Mutex::new((
                Capabilities::default(),
                DataSheet {
                    backend: String::new(),
                    flows: Vec::new(),
                },
            )),
            sandbox: Arc::new(Mutex::new(SandboxReport::default())),
            session: Mutex::new(HashMap::new()),
            permits: Arc::new(Semaphore::new(128)),
            stop,
            next_nonce: AtomicU64::new(1),
        });
        tokio::spawn(manage(shared.clone()));
        Self {
            shared,
            _keepalive: keepalive,
        }
    }

    /// A client for one stream (no reconnect), connected when this returns.
    ///
    /// # Errors
    /// `ErrorKind::Network` when the handshake fails; the reason is in the
    /// message.
    pub async fn connect(stream: impl Duplex, opts: ConnectOptions) -> Result<Self> {
        let link = Arc::new(OnceLink(Mutex::new(Some(Box::new(stream)))));
        let remote = Self::new(opts, link, None);
        remote.ready().await?;
        Ok(remote)
    }

    /// Waits until the process is connected (or fails for good).
    ///
    /// # Errors
    /// `ErrorKind::Network` when no connection can be made.
    pub async fn ready(&self) -> Result<()> {
        self.shared.conn().await.map(|_| ())
    }

    /// Round-trip time of a ping.
    ///
    /// # Errors
    /// `ErrorKind::Network` when there is no connection or no answer.
    pub async fn ping(&self) -> Result<Duration> {
        let conn = self.shared.conn().await?;
        let nonce = self.shared.next_nonce.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&conn.pongs).insert(nonce, tx);
        let t = Instant::now();
        conn.send(&Frame::Ping { nonce })?;
        tokio::time::timeout(
            self.shared.opts.ping_interval * self.shared.opts.ping_misses,
            rx,
        )
        .await
        .map_err(|_| lost())?
        .map_err(|_| lost())?;
        Ok(t.elapsed())
    }

    /// Fetches capabilities and data sheet again (they are cached from the
    /// handshake).
    ///
    /// # Errors
    /// As any call.
    pub async fn refresh_static(&self) -> Result<()> {
        let caps = self
            .shared
            .unary_as(Request::Capabilities, |r| match r {
                Response::Capabilities(c) => Some(c),
                _ => None,
            })
            .await?;
        let sheet = self
            .shared
            .unary_as(Request::DataSheet, |r| match r {
                Response::DataSheet(s) => Some(s),
                _ => None,
            })
            .await?;
        *lock(&self.shared.statics) = (caps, sheet);
        Ok(())
    }

    /// What the host's sandbox enforced, as it said in the last handshake
    /// (all off before the first one). The interface can show it.
    #[must_use]
    pub fn sandbox_report(&self) -> SandboxReport {
        lock(&self.shared.sandbox).clone()
    }

    /// The cell `sandbox_report` reads (for the supervisor, which keeps it for
    /// its `ProcessControl`).
    pub(crate) fn sandbox_cell(&self) -> Arc<Mutex<SandboxReport>> {
        self.shared.sandbox.clone()
    }

    /// The generation of the current connection, `None` while there is none.
    #[must_use]
    pub fn generation(&self) -> Option<u64> {
        match &*self.shared.state.borrow() {
            ConnState::Up(c) => Some(c.generation),
            _ => None,
        }
    }

    /// The conversations as a stream of chunks (of at most
    /// `wire::CHUNK_ITEMS` items), so the first chunk can be shown before the
    /// rest arrived. Dropping the stream cancels the call.
    pub fn conversations_chunked(
        &self,
        account: &AccountId,
        limit: usize,
    ) -> BoxStream<'static, Result<Vec<Conversation>>> {
        let request = Request::Conversations {
            account: account.clone(),
            limit: limit as u64,
        };
        self.shared.chunked(request, limit, |d| match d {
            Data::Conversations(v) => Some(v),
            _ => None,
        })
    }

    /// Like [`conversations_chunked`](Self::conversations_chunked), for the
    /// messages of a conversation.
    pub fn messages_chunked(
        &self,
        account: &AccountId,
        conversation: &ConversationId,
        limit: usize,
    ) -> BoxStream<'static, Result<Vec<Message>>> {
        let request = Request::Messages {
            account: account.clone(),
            conversation: conversation.clone(),
            limit: limit as u64,
        };
        self.shared.chunked(request, limit, |d| match d {
            Data::Messages(v) => Some(v),
            _ => None,
        })
    }
}

impl Drop for RemoteBackend {
    fn drop(&mut self) {
        self.shared.stop.send_replace(true);
    }
}

impl Backend for RemoteBackend {
    fn id(&self) -> &'static str {
        self.shared.opts.backend
    }

    fn capabilities(&self) -> Capabilities {
        lock(&self.shared.statics).0
    }

    fn refresh_capabilities(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.refresh_static())
    }

    fn data_sheet(&self) -> DataSheet {
        lock(&self.shared.statics).1.clone()
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
        Box::pin(self.shared.unary_as(Request::Accounts, |r| match r {
            Response::Accounts(a) => Some(a),
            _ => None,
        }))
    }

    fn begin_sign_in(
        &self,
        method: SignInMethod,
        kind: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>> {
        Box::pin(
            self.shared
                .unary_as(Request::BeginSignIn { method, kind }, |r| match r {
                    Response::SignInPrompt(p) => Some(p),
                    _ => None,
                }),
        )
    }

    fn complete_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>> {
        let request = Request::CompleteSignIn {
            prompt: prompt.clone(),
            response: response.map(str::to_string),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::Account(a) => Some(a),
            _ => None,
        }))
    }

    fn sign_in_with_password<'a>(
        &'a self,
        user: &'a str,
        password: &'a str,
        kind: AccountKind,
    ) -> BoxFuture<'a, Result<Account>> {
        let request = Request::SignInWithPassword {
            user: user.to_string(),
            password: Redacted(password.to_string()),
            kind,
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::Account(a) => Some(a),
            _ => None,
        }))
    }

    fn continue_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        input: &'a str,
    ) -> BoxFuture<'a, Result<SignInOutcome>> {
        let request = Request::ContinueSignIn {
            prompt: prompt.clone(),
            input: Redacted(input.to_string()),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::SignInPrompt(p) => Some(SignInOutcome::Next(p)),
            Response::Account(a) => Some(SignInOutcome::Done(a)),
            _ => None,
        }))
    }

    fn sign_out<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<()>> {
        let request = Request::SignOut {
            account: account.clone(),
        };
        Box::pin(async move {
            self.shared.unit(request).await?;
            lock(&self.shared.session).remove(account);
            Ok(())
        })
    }

    fn conversations<'a>(
        &'a self,
        account: &'a AccountId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        let request = Request::Conversations {
            account: account.clone(),
            limit: limit as u64,
        };
        Box::pin(self.shared.list(request, limit, |d| match d {
            Data::Conversations(v) => Some(v),
            _ => None,
        }))
    }

    fn conversations_stream<'a>(
        &'a self,
        account: &'a AccountId,
        limit: usize,
    ) -> BoxStream<'a, Result<Vec<Conversation>>> {
        self.conversations_chunked(account, limit)
    }

    fn conversations_page<'a>(
        &'a self,
        account: &'a AccountId,
        cursor: Option<&'a str>,
        limit: usize,
    ) -> BoxFuture<'a, Result<whinchat_protocol::ConversationPage>> {
        let request = Request::ConversationsPage {
            account: account.clone(),
            cursor: cursor.map(str::to_string),
            limit: limit as u64,
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::ConversationPage(p) => Some(p),
            _ => None,
        }))
    }

    fn search_conversations<'a>(
        &'a self,
        account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        let request = Request::SearchConversations {
            account: account.clone(),
            query: query.to_string(),
            limit: limit as u64,
        };
        Box::pin(self.shared.list(request, limit, |d| match d {
            Data::Conversations(v) => Some(v),
            _ => None,
        }))
    }

    fn messages_stream<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxStream<'a, Result<Vec<Message>>> {
        self.messages_chunked(account, conversation, limit)
    }

    fn messages<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        let request = Request::Messages {
            account: account.clone(),
            conversation: conversation.clone(),
            limit: limit as u64,
        };
        Box::pin(self.shared.list(request, limit, |d| match d {
            Data::Messages(v) => Some(v),
            _ => None,
        }))
    }

    fn send_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::SendMessage {
            account: account.clone(),
            conversation: conversation.clone(),
            text: text.to_string(),
        }))
    }

    fn mark_read<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::MarkRead {
            account: account.clone(),
            conversation: conversation.clone(),
        }))
    }

    fn presence<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        Box::pin(self.shared.unary_as(
            Request::Presence {
                account: account.clone(),
            },
            |r| match r {
                Response::Presence(p) => Some(p),
                _ => None,
            },
        ))
    }

    fn set_presence<'a>(
        &'a self,
        account: &'a AccountId,
        presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::SetPresence {
            account: account.clone(),
            presence,
        }))
    }

    fn events<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
        Box::pin(async move {
            let call = self
                .shared
                .open_stream(
                    Request::Events {
                        account: account.clone(),
                    },
                    EVENT_WINDOW,
                )
                .await?;
            let (tx, rx) = mpsc::channel(EVENT_WINDOW as usize);
            tokio::spawn(event_session(
                self.shared.clone(),
                account.clone(),
                call,
                tx,
            ));
            Ok(futures::stream::unfold(
                rx,
                |mut rx| async move { rx.recv().await.map(|e| (e, rx)) },
            )
            .boxed())
        })
    }

    fn security<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>> {
        let request = Request::Security {
            account: account.clone(),
            conversation: conversation.cloned(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::Security(s) => Some(s),
            _ => None,
        }))
    }

    fn set_privacy<'a>(
        &'a self,
        account: &'a AccountId,
        settings: &'a PrivacySettings,
    ) -> BoxFuture<'a, Result<()>> {
        self.shared
            .remember(account, |s| s.privacy = Some(settings.clone()));
        Box::pin(self.shared.unit(Request::SetPrivacy {
            account: account.clone(),
            settings: settings.clone(),
        }))
    }

    fn set_security_policy<'a>(
        &'a self,
        account: &'a AccountId,
        policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>> {
        self.shared.remember(account, |s| s.policy = Some(*policy));
        Box::pin(self.shared.unit(Request::SetSecurityPolicy {
            account: account.clone(),
            policy: *policy,
        }))
    }

    fn send_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        upload: &'a AttachmentUpload,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::SendAttachment {
            account: account.clone(),
            conversation: conversation.clone(),
            upload: upload.clone(),
        }))
    }

    fn fetch_attachment<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        Box::pin(self.shared.download(Request::FetchAttachment {
            account: account.clone(),
            conversation: conversation.clone(),
            attachment: attachment.clone(),
            max_bytes,
        }))
    }

    fn fetch_thumbnail<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        Box::pin(self.shared.download(Request::FetchThumbnail {
            account: account.clone(),
            conversation: conversation.clone(),
            attachment: attachment.clone(),
            max_bytes,
        }))
    }

    fn send_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::SendMessageWith {
            account: account.clone(),
            conversation: conversation.clone(),
            message: message.clone(),
        }))
    }

    fn edit_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        text: &'a str,
        mentions: &'a [Mention],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::EditMessage {
            account: account.clone(),
            conversation: conversation.clone(),
            message: message.clone(),
            text: text.to_string(),
            mentions: mentions.to_vec(),
        }))
    }

    fn edit_message_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        edit: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::EditMessageWith {
            account: account.clone(),
            conversation: conversation.clone(),
            message: message.clone(),
            edit: edit.clone(),
        }))
    }

    fn delete_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::DeleteMessage {
            account: account.clone(),
            conversation: conversation.clone(),
            message: message.clone(),
        }))
    }

    fn react<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        emoji: &'a str,
        action: ReactionAction,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::React {
            account: account.clone(),
            conversation: conversation.clone(),
            message: message.clone(),
            emoji: emoji.to_string(),
            action,
        }))
    }

    fn mark_unread<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        unread: bool,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::MarkUnread {
            account: account.clone(),
            conversation: conversation.clone(),
            unread,
        }))
    }

    fn set_muted<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        mute: MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::SetMuted {
            account: account.clone(),
            conversation: conversation.clone(),
            mute,
        }))
    }

    fn send_in_thread<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        root: &'a MessageId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::SendInThread {
            account: account.clone(),
            conversation: conversation.clone(),
            root: root.clone(),
            message: message.clone(),
        }))
    }

    fn pin_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::PinMessage {
            account: account.clone(),
            conversation: conversation.clone(),
            message: message.clone(),
        }))
    }

    fn unpin_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::UnpinMessage {
            account: account.clone(),
            conversation: conversation.clone(),
            message: message.clone(),
        }))
    }

    fn list_pinned<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        let limit = 100;
        let request = Request::ListPinned {
            account: account.clone(),
            conversation: conversation.clone(),
            limit: limit as u64,
        };
        Box::pin(self.shared.list(request, limit, |d| match d {
            Data::Messages(v) => Some(v),
            _ => None,
        }))
    }

    fn create_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        poll: &'a NewPoll,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::CreatePoll {
            account: account.clone(),
            conversation: conversation.clone(),
            poll: poll.clone(),
        }))
    }

    fn vote_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        options: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::VotePoll {
            account: account.clone(),
            conversation: conversation.clone(),
            message: message.clone(),
            options: options.to_vec(),
        }))
    }

    fn close_poll<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::ClosePoll {
            account: account.clone(),
            conversation: conversation.clone(),
            message: message.clone(),
        }))
    }

    fn start_verification<'a>(
        &'a self,
        account: &'a AccountId,
        with: &'a AccountId,
    ) -> BoxFuture<'a, Result<VerificationId>> {
        let request = Request::StartVerification {
            account: account.clone(),
            with: with.clone(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::Text(id) => Some(VerificationId(id)),
            _ => None,
        }))
    }

    fn accept_verification<'a>(
        &'a self,
        account: &'a AccountId,
        verification: &'a VerificationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::AcceptVerification {
            account: account.clone(),
            verification: verification.clone(),
        }))
    }

    fn verification_emojis<'a>(
        &'a self,
        account: &'a AccountId,
        verification: &'a VerificationId,
    ) -> BoxFuture<'a, Result<Vec<VerificationEmoji>>> {
        let request = Request::VerificationEmojis {
            account: account.clone(),
            verification: verification.clone(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::VerificationEmojis(v) => Some(v),
            _ => None,
        }))
    }

    fn confirm_verification<'a>(
        &'a self,
        account: &'a AccountId,
        verification: &'a VerificationId,
        matches: bool,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::ConfirmVerification {
            account: account.clone(),
            verification: verification.clone(),
            matches,
        }))
    }

    fn cancel_verification<'a>(
        &'a self,
        account: &'a AccountId,
        verification: &'a VerificationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::CancelVerification {
            account: account.clone(),
            verification: verification.clone(),
        }))
    }

    fn search_people<'a>(
        &'a self,
        account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Person>>> {
        let request = Request::SearchPeople {
            account: account.clone(),
            query: query.to_string(),
            limit: limit as u64,
        };
        Box::pin(self.shared.list(request, limit, |d| match d {
            Data::People(v) => Some(v),
            _ => None,
        }))
    }

    fn list_members<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Member>>> {
        Box::pin(async move {
            let (v, _) = self.list_members_cut(account, conversation).await?;
            Ok(v)
        })
    }

    fn list_members_cut<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<(Vec<Member>, bool)>> {
        let request = Request::ListMembers {
            account: account.clone(),
            conversation: conversation.clone(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::Members(v) => Some((v, false)),
            Response::MembersCut(v) => Some((v, true)),
            _ => None,
        }))
    }

    fn sso_options(&self) -> BoxFuture<'_, Result<SsoOptions>> {
        Box::pin(self.shared.unary_as(Request::SsoOptions, |r| match r {
            Response::SsoOptions(o) => Some(o),
            _ => None,
        }))
    }

    fn begin_sso_sign_in<'a>(
        &'a self,
        provider: Option<&'a str>,
        redirect: &'a str,
    ) -> BoxFuture<'a, Result<SignInPrompt>> {
        let request = Request::BeginSsoSignIn {
            provider: provider.map(str::to_string),
            redirect: redirect.to_string(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::SignInPrompt(p) => Some(p),
            _ => None,
        }))
    }

    fn list_spaces<'a>(&'a self, account: &'a AccountId) -> BoxFuture<'a, Result<Vec<Space>>> {
        let request = Request::ListSpaces {
            account: account.clone(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::Spaces(v) => Some(v),
            _ => None,
        }))
    }

    fn space_hierarchy<'a>(
        &'a self,
        account: &'a AccountId,
        space: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<SpaceRoom>>> {
        let request = Request::SpaceHierarchy {
            account: account.clone(),
            space: space.clone(),
            limit: limit as u64,
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::SpaceRooms(v) => Some(v),
            _ => None,
        }))
    }

    fn join_space_room<'a>(
        &'a self,
        account: &'a AccountId,
        room: &'a ConversationId,
        via: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::JoinSpaceRoom {
            account: account.clone(),
            room: room.clone(),
            via: via.to_vec(),
        }))
    }

    fn start_call<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        kind: CallKind,
    ) -> BoxFuture<'a, Result<CallInfo>> {
        let request = Request::StartCall {
            account: account.clone(),
            conversation: conversation.clone(),
            kind,
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::CallInfo(i) => Some(i),
            _ => None,
        }))
    }

    fn accept_call<'a>(
        &'a self,
        account: &'a AccountId,
        call: &'a CallId,
        kind: CallKind,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::AcceptCall {
            account: account.clone(),
            call: call.clone(),
            kind,
        }))
    }

    fn decline_call<'a>(
        &'a self,
        account: &'a AccountId,
        call: &'a CallId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::DeclineCall {
            account: account.clone(),
            call: call.clone(),
        }))
    }

    fn hangup<'a>(&'a self, account: &'a AccountId, call: &'a CallId) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::Hangup {
            account: account.clone(),
            call: call.clone(),
        }))
    }

    fn send_call_signal<'a>(
        &'a self,
        account: &'a AccountId,
        call: &'a CallId,
        peer: &'a str,
        signal: &'a CallSignal,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::SendCallSignal {
            account: account.clone(),
            call: call.clone(),
            peer: peer.to_string(),
            signal: signal.clone(),
        }))
    }

    fn call_ice_servers<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<IceServer>>> {
        let request = Request::CallIceServers {
            account: account.clone(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::IceServers(v) => Some(v),
            _ => None,
        }))
    }

    fn key_backup_state<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<KeyBackupState>> {
        let request = Request::KeyBackupState {
            account: account.clone(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::KeyBackupState(s) => Some(s),
            _ => None,
        }))
    }

    fn enable_key_backup<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<RecoveryKey>> {
        let request = Request::EnableKeyBackup {
            account: account.clone(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::RecoveryKey(k) => Some(k),
            _ => None,
        }))
    }

    fn restore_key_backup<'a>(
        &'a self,
        account: &'a AccountId,
        recovery_key: &'a RecoveryKey,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::RestoreKeyBackup {
            account: account.clone(),
            recovery_key: recovery_key.clone(),
        }))
    }

    fn list_calendars<'a>(
        &'a self,
        account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<Calendar>>> {
        Box::pin(self.shared.unary_as(
            Request::ListCalendars {
                account: account.clone(),
            },
            |r| match r {
                Response::Calendars(c) => Some(c),
                _ => None,
            },
        ))
    }

    fn list_events<'a>(
        &'a self,
        account: &'a AccountId,
        range: TimeRange,
    ) -> BoxFuture<'a, Result<Vec<CalendarEvent>>> {
        let request = Request::ListEvents {
            account: account.clone(),
            range,
        };
        Box::pin(self.shared.list(request, MAX_LIST_ITEMS, |d| match d {
            Data::CalendarEvents(v) => Some(v),
            _ => None,
        }))
    }

    fn create_event<'a>(
        &'a self,
        account: &'a AccountId,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        let request = Request::CreateEvent {
            account: account.clone(),
            event: event.clone(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::CalendarEvent(e) => Some(e),
            _ => None,
        }))
    }

    fn update_event<'a>(
        &'a self,
        account: &'a AccountId,
        event: &'a CalendarEvent,
    ) -> BoxFuture<'a, Result<CalendarEvent>> {
        let request = Request::UpdateEvent {
            account: account.clone(),
            event: event.clone(),
        };
        Box::pin(self.shared.unary_as(request, |r| match r {
            Response::CalendarEvent(e) => Some(e),
            _ => None,
        }))
    }

    fn delete_event<'a>(
        &'a self,
        account: &'a AccountId,
        calendar: &'a CalendarId,
        event: &'a CalendarEventId,
        etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.shared.unit(Request::DeleteEvent {
            account: account.clone(),
            calendar: calendar.clone(),
            event: event.clone(),
            etag: etag.map(str::to_string),
        }))
    }
}

/// Drives the user-facing event stream of one `events` call: forwards the
/// events, and when the process restarts, reports `Reconnecting` and
/// attaches to the new process's stream.
async fn event_session(
    shared: Arc<Shared>,
    account: AccountId,
    mut call: Call,
    tx: mpsc::Sender<Event>,
) {
    loop {
        loop {
            let item = tokio::select! {
                i = call.next_item(EVENT_WINDOW) => i,
                () = tx.closed() => return,
            };
            let sent = match item {
                Item::Data(Data::Event(WireEvent::Event(e))) => tx.send(e).await,
                // Events were discarded: the interface fetches its state
                // again, as it does after a reconnect.
                Item::Data(Data::Event(WireEvent::Resync { .. })) => {
                    let r = tx
                        .send(Event::Connection(ConnectionState::Reconnecting))
                        .await;
                    match r {
                        Ok(()) => tx.send(Event::Connection(ConnectionState::Connected)).await,
                        e => e,
                    }
                }
                Item::Data(_) => Ok(()),
                Item::End(_) => return,
                Item::Lost => break,
            };
            if sent.is_err() {
                return;
            }
        }
        drop(call);
        if tx
            .send(Event::Connection(ConnectionState::Reconnecting))
            .await
            .is_err()
        {
            return;
        }
        let reattach = async {
            loop {
                let mut rx = shared.state.subscribe();
                let conn = loop {
                    match &*rx.borrow_and_update() {
                        ConnState::Up(c) => break c.clone(),
                        ConnState::Closed => return None,
                        ConnState::Down => {}
                    }
                    rx.changed().await.ok()?;
                };
                let Ok(permit) = shared.permits.clone().acquire_owned().await else {
                    return None;
                };
                let attached = match conn.open(
                    Request::Events {
                        account: account.clone(),
                    },
                    Kind::Stream {
                        credit_left: EVENT_WINDOW,
                    },
                    permit,
                ) {
                    Ok(mut c) => match c.recv().await {
                        Inbound::Response(Response::StreamOpen) => Ok(c),
                        Inbound::Response(Response::Err(e)) => Err(Some(e)),
                        _ => Err(None),
                    },
                    Err(e) => Err(Some(e)),
                };
                match attached {
                    Ok(c) => return Some(c),
                    // The stream is over for good (signed out, not found).
                    Err(Some(e)) if !e.is_retryable() => return None,
                    Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
                }
            }
        };
        let next = tokio::select! {
            c = reattach => c,
            () = tx.closed() => return,
        };
        match next {
            Some(c) => call = c,
            None => return,
        }
    }
}
