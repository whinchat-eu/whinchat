//! The server loop: runs in the backend process, dispatches requests to the
//! local [`Backend`] and pushes events with flow control.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::StreamExt;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::AbortHandle;
use tokio::time::Instant;
use whinchat_protocol::{
    Account, AccountId, Backend, BackendFactory, BoxStream, CHUNK_BYTES, ConversationPage, Error,
    ErrorKind, Event, Result, SignInOutcome, Space,
};
use whinchat_sandbox::SandboxReport;

use crate::wire::{
    ATTACHMENT_WINDOW, CHUNK_ITEMS, Data, EVENT_WINDOW, Frame, Hello, ListItem, MAX_FRAME_BYTES,
    MAX_LIST_ITEMS, MAX_NESTED_ITEMS, Request, Response, WIRE_VERSION, Welcome, WireError,
    WireEvent, encode_checked, encode_frame, encoded_size, read_frame, write_encoded,
};

/// Settings of [`serve_with`]. The defaults are the production values; tests
/// shorten the times.
#[derive(Clone)]
pub struct ServeOptions {
    /// The profile this process was started for; a client that names another
    /// one is refused. `None` accepts any (tests).
    pub profile: Option<String>,
    /// The factory that made the backend, for the factory requests.
    pub factory: Option<Arc<dyn BackendFactory>>,
    /// Items per chunk of a list.
    pub chunk_items: usize,
    /// Events held for a consumer that has no credit. Traffic records and
    /// typing events are dropped oldest first when it is full; messages never.
    pub event_queue: usize,
    /// A consumer that holds up a full queue of messages this long gets a
    /// `Resync` instead of back pressure.
    pub resync_after: Duration,
    /// How long the client may take to say hello.
    pub hello_timeout: Duration,
    /// The most requests in flight at once.
    pub max_in_flight: usize,
    /// What this process's sandbox enforces; sent in `Welcome`.
    pub sandbox: SandboxReport,
}

impl Default for ServeOptions {
    fn default() -> Self {
        Self {
            profile: None,
            factory: None,
            chunk_items: CHUNK_ITEMS,
            event_queue: 1024,
            resync_after: Duration::from_secs(30),
            hello_timeout: Duration::from_secs(10),
            max_in_flight: 256,
            sandbox: SandboxReport::default(),
        }
    }
}

/// Serves `backend` on `stream` until the client says goodbye or the stream
/// ends. Same as [`serve_with`] with the default options.
///
/// # Errors
/// A [`WireError`] when the connection broke the protocol.
pub async fn serve<S>(backend: Arc<dyn Backend>, stream: S) -> std::result::Result<(), WireError>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    serve_with(backend, stream, ServeOptions::default()).await
}

/// Serves `backend` on `stream`.
///
/// One process is one account: the account is bound by the handshake
/// (`Hello::account`) or, without one, to the first account the backend
/// reports (`accounts`, `complete_sign_in`). A call that names another
/// account fails with `ErrorKind::NotFound` before it reaches the backend.
/// A completed `sign_out` of the bound account frees the binding.
///
/// # Errors
/// A [`WireError`] when the handshake failed or the client broke the
/// protocol (bad frame, oversized frame); the connection is closed then.
pub async fn serve_with<S>(
    backend: Arc<dyn Backend>,
    stream: S,
    opts: ServeOptions,
) -> std::result::Result<(), WireError>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mut rd, mut wr) = tokio::io::split(stream);
    let binding = Binding::default();

    // Handshake.
    let hello = match tokio::time::timeout(opts.hello_timeout, read_frame(&mut rd)).await {
        Ok(Ok(Some(Frame::Hello(h)))) => h,
        Ok(Ok(_)) => {
            return Err(WireError::Handshake(
                "the first frame is not a hello".into(),
            ));
        }
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err(WireError::Handshake("no hello in time".into())),
    };
    let verdict = check_hello(&*backend, &opts, &hello);
    let welcome = match &verdict {
        Ok(()) => Welcome::Accepted {
            wire_version: WIRE_VERSION,
            backend: backend.id().to_string(),
            profile: hello.profile.clone(),
            capabilities: backend.capabilities(),
            data_sheet: backend.data_sheet(),
            sandbox: opts.sandbox.clone(),
        },
        Err(reason) => Welcome::Rejected {
            wire_version: WIRE_VERSION,
            reason: reason.clone(),
        },
    };
    write_encoded(&mut wr, &encode_frame(&Frame::Welcome(welcome))?).await?;
    verdict.map_err(WireError::Handshake)?;
    binding.set(hello.account);

    let (out, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
    let writer = tokio::spawn(async move {
        while let Some(bytes) = out_rx.recv().await {
            if write_encoded(&mut wr, &bytes).await.is_err() {
                break;
            }
        }
    });
    // If this future is dropped, nothing keeps running (and the stream
    // closes), as when the process dies.
    let inflight = Arc::new(Mutex::new(HashMap::new()));
    let _cleanup = Cleanup {
        inflight: inflight.clone(),
        writer: writer.abort_handle(),
    };
    let ctx = Arc::new(Ctx {
        backend,
        out,
        binding,
        inflight,
        credits: Mutex::new(HashMap::new()),
        opts,
    });

    let result = loop {
        match read_frame(&mut rd).await {
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
            Ok(Some(frame)) => match frame {
                Frame::Request { id, request } => ctx.start(id, request).await,
                Frame::Cancel { id } => ctx.cancel(id),
                Frame::Credit { id, items } => ctx.credit(id, items),
                Frame::Ping { nonce } => ctx.send(&Frame::Pong { nonce }).await,
                Frame::Shutdown => {
                    ctx.send(&Frame::Shutdown).await;
                    break Ok(());
                }
                // Nothing else is valid from a client after the handshake.
                other => {
                    break Err(WireError::Malformed(format!(
                        "unexpected frame from the client: {}",
                        frame_name(&other)
                    )));
                }
            },
        }
    };

    for (_, handle) in lock(&ctx.inflight).drain() {
        handle.abort();
    }
    // The writer ends when every sender is gone: ours and the aborted
    // tasks' clones. It gets a second to flush what is queued.
    drop(ctx);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
    result
}

/// Stops the tasks of a connection when `serve_with` ends or is dropped.
struct Cleanup {
    inflight: Arc<Mutex<HashMap<u64, AbortHandle>>>,
    writer: AbortHandle,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        for (_, handle) in lock(&self.inflight).drain() {
            handle.abort();
        }
        self.writer.abort();
    }
}

fn frame_name(f: &Frame) -> &'static str {
    match f {
        Frame::Hello(_) => "hello",
        Frame::Welcome(_) => "welcome",
        Frame::Response { .. } => "response",
        Frame::Data { .. } => "data",
        Frame::StreamEnd { .. } => "stream end",
        Frame::Pong { .. } => "pong",
        _ => "frame",
    }
}

fn check_hello(
    backend: &dyn Backend,
    opts: &ServeOptions,
    hello: &Hello,
) -> std::result::Result<(), String> {
    if hello.wire_version != WIRE_VERSION {
        return Err(format!(
            "wire version {} is not {WIRE_VERSION}",
            hello.wire_version
        ));
    }
    if hello.backend != backend.id() {
        return Err(format!("this process runs backend {}", backend.id()));
    }
    if opts.profile.as_ref().is_some_and(|p| *p != hello.profile) {
        return Err("this process serves another profile".into());
    }
    Ok(())
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The account the process serves.
#[derive(Default)]
struct Binding(Mutex<Option<AccountId>>);

impl Binding {
    fn set(&self, account: Option<AccountId>) {
        *lock(&self.0) = account;
    }

    fn check(&self, request: &Request) -> Result<()> {
        match (lock(&self.0).as_ref(), request.account()) {
            (Some(bound), Some(asked)) if bound != asked => Err(Error::new(
                ErrorKind::NotFound,
                "This backend process serves another account",
            )),
            _ => Ok(()),
        }
    }

    fn learn(&self, account: Option<&AccountId>) {
        let mut bound = lock(&self.0);
        if bound.is_none() {
            bound.clone_from(&account.cloned());
        }
    }

    fn forget(&self, account: &AccountId) {
        let mut bound = lock(&self.0);
        if bound.as_ref() == Some(account) {
            *bound = None;
        }
    }
}

struct Ctx {
    backend: Arc<dyn Backend>,
    out: mpsc::Sender<Vec<u8>>,
    binding: Binding,
    inflight: Arc<Mutex<HashMap<u64, AbortHandle>>>,
    /// Credit of the streams in flight.
    credits: Mutex<HashMap<u64, Arc<Semaphore>>>,
    opts: ServeOptions,
}

/// What one hierarchy answer holds at most (a frame is 4 MiB).
const MAX_SPACE_ROOMS: usize = 5_000;

fn lim(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX).min(MAX_LIST_ITEMS)
}

/// Cuts a spaces answer to one frame: at most `MAX_NESTED_ITEMS` list elements and
/// `MAX_FRAME_BYTES`. The spaces come first, then their parents and children as far as
/// they fit.
fn fit_spaces(mut v: Vec<Space>) -> Vec<Space> {
    v.truncate(MAX_NESTED_ITEMS);
    let mut links: Vec<_> = v
        .iter_mut()
        .map(|s| {
            (
                std::mem::take(&mut s.parents),
                std::mem::take(&mut s.children),
            )
        })
        .collect();
    let mut bytes = 64;
    let keep = v
        .iter()
        .take_while(|s| {
            bytes += encoded_size(*s);
            bytes <= MAX_FRAME_BYTES
        })
        .count();
    v.truncate(keep);
    links.truncate(keep);
    bytes = encoded_size(&v) + 64;
    let mut left = MAX_NESTED_ITEMS - v.len();
    for (s, (parents, children)) in v.iter_mut().zip(links) {
        for (into, from) in [(&mut s.parents, parents), (&mut s.children, children)] {
            for id in from {
                // One byte more per link: the length prefix of the list may grow.
                let size = encoded_size(&id) + 1;
                if left == 0 || bytes + size > MAX_FRAME_BYTES {
                    break;
                }
                left -= 1;
                bytes += size;
                into.push(id);
            }
        }
    }
    v
}

fn answer<T>(r: Result<T>, f: impl FnOnce(T) -> Response) -> Response {
    r.map_or_else(Response::Err, f)
}

/// A page too large for one frame keeps its count, like a list (`send_list`): a
/// conversation too large on its own goes as its stand-in, and if the page still does not
/// fit, every conversation does. `next` stays, so paging goes on.
fn fit_page(mut p: ConversationPage) -> ConversationPage {
    let too_large = |size: usize| size + 64 > MAX_FRAME_BYTES;
    for all in [false, true] {
        if !too_large(encoded_size(&p)) {
            break;
        }
        for c in &mut p.conversations {
            if (all || too_large(encoded_size(&*c)))
                && let Some(small) = c.stand_in()
            {
                *c = small;
            }
        }
    }
    p
}

fn is_droppable(e: &Event) -> bool {
    matches!(e, Event::Traffic(_) | Event::Typing { .. })
}

impl Ctx {
    /// Queues a frame. A frame that cannot be encoded, or that the client
    /// would refuse, is a bug of ours, not of the peer, and is dropped.
    async fn send(&self, frame: &Frame) {
        if let Ok(bytes) = encode_checked(frame) {
            let _ = self.out.send(bytes).await;
        }
    }

    async fn respond(&self, id: u64, response: Response) {
        // An answer that cannot go out becomes an error, so the call does not wait forever.
        let bytes = encode_checked(&Frame::Response { id, response }).or_else(|_| {
            let e = Error::new(ErrorKind::Service, "An item is too large to transfer");
            encode_frame(&Frame::Response {
                id,
                response: Response::Err(e),
            })
        });
        if let Ok(bytes) = bytes {
            let _ = self.out.send(bytes).await;
        }
    }

    async fn fail(&self, id: u64, kind: ErrorKind, text: &str) {
        self.respond(id, Response::Err(Error::new(kind, text)))
            .await;
    }

    async fn start(self: &Arc<Self>, id: u64, request: Request) {
        if lock(&self.inflight).len() >= self.opts.max_in_flight {
            return self
                .fail(id, ErrorKind::RateLimited, "Too many requests")
                .await;
        }
        if lock(&self.inflight).contains_key(&id) {
            return self
                .fail(id, ErrorKind::InvalidInput, "Request id in use")
                .await;
        }
        if let Err(e) = self.binding.check(&request) {
            return self.respond(id, Response::Err(e)).await;
        }
        let window = match request {
            Request::Events { .. } => Some(EVENT_WINDOW),
            Request::FetchAttachment { .. } | Request::FetchThumbnail { .. } => {
                Some(ATTACHMENT_WINDOW)
            }
            _ => None,
        };
        if let Some(w) = window {
            lock(&self.credits).insert(id, Arc::new(Semaphore::new(w as usize)));
        }
        // Spawn and register under one lock, so the task cannot finish and
        // deregister before it is registered.
        let mut inflight = lock(&self.inflight);
        let this = self.clone();
        let task = tokio::spawn(async move {
            this.run(id, request).await;
            lock(&this.inflight).remove(&id);
            lock(&this.credits).remove(&id);
        });
        inflight.insert(id, task.abort_handle());
    }

    fn cancel(&self, id: u64) {
        if let Some(handle) = lock(&self.inflight).remove(&id) {
            handle.abort();
        }
        lock(&self.credits).remove(&id);
    }

    fn credit(&self, id: u64, items: u32) {
        if let Some(sem) = lock(&self.credits).get(&id) {
            // A client cannot lend itself more than two windows.
            let room = (2 * EVENT_WINDOW as usize).saturating_sub(sem.available_permits());
            sem.add_permits((items as usize).min(room));
        }
    }

    async fn run(&self, id: u64, request: Request) {
        let b = &*self.backend;
        let response = match request {
            Request::Id => Response::Text(b.id().to_string()),
            Request::Capabilities => Response::Capabilities(b.capabilities()),
            Request::DataSheet => Response::DataSheet(b.data_sheet()),
            Request::Accounts => answer(b.accounts().await, |a| {
                self.binding.learn(active(&a));
                Response::Accounts(a)
            }),
            Request::BeginSignIn { method, kind } => {
                answer(b.begin_sign_in(method, kind).await, Response::SignInPrompt)
            }
            Request::CompleteSignIn { prompt, response } => answer(
                b.complete_sign_in(&prompt, response.as_deref()).await,
                |a| {
                    self.binding.learn(Some(&a.id));
                    Response::Account(a)
                },
            ),
            Request::SignInWithPassword {
                user,
                password,
                kind,
            } => answer(
                b.sign_in_with_password(&user, &password.0, kind).await,
                |a| {
                    self.binding.learn(Some(&a.id));
                    Response::Account(a)
                },
            ),
            Request::ContinueSignIn { prompt, input } => {
                answer(b.continue_sign_in(&prompt, &input.0).await, |o| match o {
                    SignInOutcome::Next(p) => Response::SignInPrompt(p),
                    SignInOutcome::Done(a) => {
                        self.binding.learn(Some(&a.id));
                        Response::Account(a)
                    }
                })
            }
            Request::SsoOptions => answer(b.sso_options().await, Response::SsoOptions),
            Request::BeginSsoSignIn { provider, redirect } => answer(
                b.begin_sso_sign_in(provider.as_deref(), &redirect).await,
                Response::SignInPrompt,
            ),
            Request::ListSpaces { account } => answer(b.list_spaces(&account).await, |v| {
                Response::Spaces(fit_spaces(v))
            }),
            Request::SpaceHierarchy {
                account,
                space,
                limit,
            } => answer(
                b.space_hierarchy(&account, &space, lim(limit)).await,
                |mut v| {
                    v.truncate(MAX_SPACE_ROOMS);
                    Response::SpaceRooms(v)
                },
            ),
            Request::JoinSpaceRoom { account, room, via } => {
                unit(b.join_space_room(&account, &room, &via).await)
            }
            Request::StartCall {
                account,
                conversation,
                kind,
            } => answer(
                b.start_call(&account, &conversation, kind).await,
                Response::CallInfo,
            ),
            Request::AcceptCall {
                account,
                call,
                kind,
            } => unit(b.accept_call(&account, &call, kind).await),
            Request::DeclineCall { account, call } => unit(b.decline_call(&account, &call).await),
            Request::Hangup { account, call } => unit(b.hangup(&account, &call).await),
            Request::SendCallSignal {
                account,
                call,
                peer,
                signal,
            } => unit(b.send_call_signal(&account, &call, &peer, &signal).await),
            Request::CallIceServers { account } => {
                answer(b.call_ice_servers(&account).await, |mut v| {
                    v.truncate(whinchat_protocol::calls::MAX_ICE_SERVERS);
                    Response::IceServers(v)
                })
            }
            Request::SignOut { account } => answer(b.sign_out(&account).await, |()| {
                self.binding.forget(&account);
                Response::Unit
            }),
            Request::Conversations { account, limit } => {
                let n = lim(limit);
                match b.conversations(&account, n).await {
                    Ok(v) => return self.send_list(id, v, n, Data::Conversations).await,
                    Err(e) => Response::Err(e),
                }
            }
            Request::Messages {
                account,
                conversation,
                limit,
            } => {
                let n = lim(limit);
                match b.messages(&account, &conversation, n).await {
                    Ok(v) => return self.send_list(id, v, n, Data::Messages).await,
                    Err(e) => Response::Err(e),
                }
            }
            Request::SendMessage {
                account,
                conversation,
                text,
            } => unit(b.send_message(&account, &conversation, &text).await),
            Request::MarkRead {
                account,
                conversation,
            } => unit(b.mark_read(&account, &conversation).await),
            Request::Presence { account } => answer(b.presence(&account).await, Response::Presence),
            Request::SetPresence { account, presence } => {
                unit(b.set_presence(&account, presence).await)
            }
            Request::Events { account } => match b.events(&account).await {
                Ok(source) => {
                    self.respond(id, Response::StreamOpen).await;
                    return self.pump_events(id, source).await;
                }
                Err(e) => Response::Err(e),
            },
            Request::Security {
                account,
                conversation,
            } => answer(
                b.security(&account, conversation.as_ref()).await,
                Response::Security,
            ),
            Request::SetPrivacy { account, settings } => {
                unit(b.set_privacy(&account, &settings).await)
            }
            Request::SetSecurityPolicy { account, policy } => {
                unit(b.set_security_policy(&account, &policy).await)
            }
            Request::SendAttachment {
                account,
                conversation,
                upload,
            } => unit(b.send_attachment(&account, &conversation, &upload).await),
            Request::FetchAttachment {
                account,
                conversation,
                attachment,
                max_bytes,
            } => match b
                .fetch_attachment(&account, &conversation, &attachment, max_bytes)
                .await
            {
                Ok(s) => return self.open_download(id, s).await,
                Err(e) => Response::Err(e),
            },
            Request::FetchThumbnail {
                account,
                conversation,
                attachment,
                max_bytes,
            } => match b
                .fetch_thumbnail(&account, &conversation, &attachment, max_bytes)
                .await
            {
                Ok(s) => return self.open_download(id, s).await,
                Err(e) => Response::Err(e),
            },
            Request::SendMessageWith {
                account,
                conversation,
                message,
            } => unit(b.send_message_with(&account, &conversation, &message).await),
            Request::EditMessage {
                account,
                conversation,
                message,
                text,
                mentions,
            } => unit(
                b.edit_message(&account, &conversation, &message, &text, &mentions)
                    .await,
            ),
            Request::EditMessageWith {
                account,
                conversation,
                message,
                edit,
            } => unit(
                b.edit_message_with(&account, &conversation, &message, &edit)
                    .await,
            ),
            Request::DeleteMessage {
                account,
                conversation,
                message,
            } => unit(b.delete_message(&account, &conversation, &message).await),
            Request::React {
                account,
                conversation,
                message,
                emoji,
                action,
            } => unit(
                b.react(&account, &conversation, &message, &emoji, action)
                    .await,
            ),
            Request::MarkUnread {
                account,
                conversation,
                unread,
            } => unit(b.mark_unread(&account, &conversation, unread).await),
            Request::SetMuted {
                account,
                conversation,
                mute,
            } => unit(b.set_muted(&account, &conversation, mute).await),
            Request::SendInThread {
                account,
                conversation,
                root,
                message,
            } => unit(
                b.send_in_thread(&account, &conversation, &root, &message)
                    .await,
            ),
            Request::PinMessage {
                account,
                conversation,
                message,
            } => unit(b.pin_message(&account, &conversation, &message).await),
            Request::UnpinMessage {
                account,
                conversation,
                message,
            } => unit(b.unpin_message(&account, &conversation, &message).await),
            Request::ListPinned {
                account,
                conversation,
                limit,
            } => {
                let n = lim(limit);
                match b.list_pinned(&account, &conversation).await {
                    Ok(v) => return self.send_list(id, v, n, Data::Messages).await,
                    Err(e) => Response::Err(e),
                }
            }
            Request::CreatePoll {
                account,
                conversation,
                poll,
            } => unit(b.create_poll(&account, &conversation, &poll).await),
            Request::VotePoll {
                account,
                conversation,
                message,
                options,
            } => unit(
                b.vote_poll(&account, &conversation, &message, &options)
                    .await,
            ),
            Request::ClosePoll {
                account,
                conversation,
                message,
            } => unit(b.close_poll(&account, &conversation, &message).await),
            Request::ConversationsPage {
                account,
                cursor,
                limit,
            } => {
                let n = lim(limit).min(whinchat_protocol::MAX_PAGE);
                answer(
                    b.conversations_page(&account, cursor.as_deref(), n).await,
                    |mut p| {
                        p.conversations.truncate(n);
                        Response::ConversationPage(fit_page(p))
                    },
                )
            }
            Request::SearchConversations {
                account,
                query,
                limit,
            } => {
                let n = lim(limit).min(whinchat_protocol::MAX_PAGE);
                match b.search_conversations(&account, &query, n).await {
                    Ok(v) => return self.send_list(id, v, n, Data::Conversations).await,
                    Err(e) => Response::Err(e),
                }
            }
            Request::SearchPeople {
                account,
                query,
                limit,
            } => {
                let n = lim(limit);
                match b.search_people(&account, &query, n).await {
                    Ok(v) => return self.send_list(id, v, n, Data::People).await,
                    Err(e) => Response::Err(e),
                }
            }
            Request::StartVerification { account, with } => {
                answer(b.start_verification(&account, &with).await, |v| {
                    Response::Text(v.0)
                })
            }
            Request::AcceptVerification {
                account,
                verification,
            } => unit(b.accept_verification(&account, &verification).await),
            Request::VerificationEmojis {
                account,
                verification,
            } => answer(
                b.verification_emojis(&account, &verification).await,
                Response::VerificationEmojis,
            ),
            Request::ConfirmVerification {
                account,
                verification,
                matches,
            } => unit(
                b.confirm_verification(&account, &verification, matches)
                    .await,
            ),
            Request::CancelVerification {
                account,
                verification,
            } => unit(b.cancel_verification(&account, &verification).await),
            Request::ListMembers {
                account,
                conversation,
            } => answer(
                b.list_members_cut(&account, &conversation).await,
                |(mut v, cut)| {
                    // One frame holds MAX_NESTED_ITEMS members and MAX_FRAME_BYTES; the rest is
                    // left out, and the answer says so (as when the backend left people out).
                    let mut bytes = 64;
                    let keep = v
                        .iter()
                        .take(MAX_NESTED_ITEMS)
                        .take_while(|m| {
                            bytes += encoded_size(*m);
                            bytes <= MAX_FRAME_BYTES
                        })
                        .count();
                    if cut || keep < v.len() {
                        v.truncate(keep);
                        Response::MembersCut(v)
                    } else {
                        Response::Members(v)
                    }
                },
            ),
            Request::KeyBackupState { account } => {
                answer(b.key_backup_state(&account).await, Response::KeyBackupState)
            }
            Request::EnableKeyBackup { account } => {
                answer(b.enable_key_backup(&account).await, Response::RecoveryKey)
            }
            Request::RestoreKeyBackup {
                account,
                recovery_key,
            } => unit(b.restore_key_backup(&account, &recovery_key).await),
            Request::ListCalendars { account } => {
                answer(b.list_calendars(&account).await, Response::Calendars)
            }
            Request::ListEvents { account, range } => match b.list_events(&account, range).await {
                Ok(v) => {
                    return self
                        .send_list(id, v, MAX_LIST_ITEMS, Data::CalendarEvents)
                        .await;
                }
                Err(e) => Response::Err(e),
            },
            Request::CreateEvent { account, event } => answer(
                b.create_event(&account, &event).await,
                Response::CalendarEvent,
            ),
            Request::UpdateEvent { account, event } => answer(
                b.update_event(&account, &event).await,
                Response::CalendarEvent,
            ),
            Request::DeleteEvent {
                account,
                calendar,
                event,
                etag,
            } => unit(
                b.delete_event(&account, &calendar, &event, etag.as_deref())
                    .await,
            ),
            Request::FactoryId => Response::Text(
                self.opts
                    .factory
                    .as_ref()
                    .map_or_else(|| b.id(), |f| f.id())
                    .to_string(),
            ),
            Request::FactoryCreate { profile, .. } => self
                .own_profile(&profile)
                .map_or(Response::Unit, Response::Err),
            Request::FactoryRemoveProfile { profile } => {
                match (self.own_profile(&profile), self.opts.factory.as_ref()) {
                    (Some(e), _) => Response::Err(e),
                    (None, Some(f)) => unit(f.remove_profile(&profile)),
                    (None, None) => {
                        Response::Err(Error::new(ErrorKind::Unsupported, "No factory here"))
                    }
                }
            }
            // Only the profile this process serves, never the others.
            Request::FactoryProfiles => Response::Strings(
                self.opts
                    .factory
                    .as_ref()
                    .map_or_else(Vec::new, |f| f.profiles())
                    .into_iter()
                    .filter(|p| self.opts.profile.as_ref() == Some(p))
                    .collect(),
            ),
        };
        self.respond(id, response).await;
    }

    /// `Some(error)` unless `profile` is the one this process serves.
    fn own_profile(&self, profile: &str) -> Option<Error> {
        match &self.opts.profile {
            Some(own) if own != profile => Some(Error::new(
                ErrorKind::InvalidInput,
                "This process serves another profile",
            )),
            _ => None,
        }
    }

    /// Sends a list as chunks, then `Done`. Chunks hold at most
    /// `chunk_items` items and stay below the frame limit and the element
    /// limit the client checks. An item above a limit on its own does not
    /// cost the rest of the list: a message or conversation goes as its
    /// stand-in (`ListItem::stand_in`), so the count stays; a person or
    /// calendar event, or a stand-in still too large, is left out.
    async fn send_list<T: serde::Serialize + ListItem>(
        &self,
        id: u64,
        mut items: Vec<T>,
        limit: usize,
        wrap: fn(Vec<T>) -> Data,
    ) {
        items.truncate(limit);
        let mut total = 0u64;
        let mut chunk = Vec::new();
        let mut bytes = 0;
        let mut nested = 0;
        let too_large = |size: usize, n: usize| size + 64 > MAX_FRAME_BYTES || n > MAX_NESTED_ITEMS;
        for mut item in items {
            let mut size = encoded_size(&item);
            let mut n = item.nested();
            if too_large(size, n) {
                let Some(small) = item.stand_in() else {
                    continue;
                };
                item = small;
                size = encoded_size(&item);
                n = item.nested();
                if too_large(size, n) {
                    continue;
                }
            }
            if !chunk.is_empty()
                && (chunk.len() >= self.opts.chunk_items
                    || bytes + size + 64 > MAX_FRAME_BYTES
                    || nested + n > MAX_NESTED_ITEMS)
            {
                self.send(&Frame::Data {
                    id,
                    data: wrap(std::mem::take(&mut chunk)),
                })
                .await;
                bytes = 0;
                nested = 0;
            }
            bytes += size;
            nested += n;
            total += 1;
            chunk.push(item);
        }
        if !chunk.is_empty() {
            self.send(&Frame::Data {
                id,
                data: wrap(chunk),
            })
            .await;
        }
        self.respond(id, Response::Done { total }).await;
    }

    async fn end(&self, id: u64, error: Option<Error>) {
        self.send(&Frame::StreamEnd { id, error }).await;
    }

    fn credit_of(&self, id: u64) -> Arc<Semaphore> {
        lock(&self.credits)
            .get(&id)
            .cloned()
            .unwrap_or_else(|| Arc::new(Semaphore::new(0)))
    }

    /// Streams an attachment, one chunk per credit.
    async fn open_download(
        &self,
        id: u64,
        mut stream: BoxStream<'static, Result<whinchat_protocol::AttachmentChunk>>,
    ) {
        let credit = self.credit_of(id);
        self.respond(id, Response::StreamOpen).await;
        loop {
            // Take credit before reading on, so the backend is not read ahead.
            match credit.acquire().await {
                Ok(permit) => permit.forget(),
                Err(_) => return,
            }
            match stream.next().await {
                None => return self.end(id, None).await,
                Some(Err(e)) => return self.end(id, Some(e)).await,
                Some(Ok(chunk)) if chunk.data.len() > CHUNK_BYTES => {
                    let e = Error::new(ErrorKind::Service, "The backend sent an oversized chunk");
                    return self.end(id, Some(e)).await;
                }
                Some(Ok(chunk)) => {
                    self.send(&Frame::Data {
                        id,
                        data: Data::Attachment(chunk),
                    })
                    .await;
                }
            }
        }
    }

    /// Pushes events as far as the client has granted credit. Without
    /// credit they wait in a bounded queue. When it is full, the oldest
    /// traffic record or typing event makes room; when only messages and
    /// other state changes are in it, the backend stream is not read (back
    /// pressure), and a consumer that stays stalled for `resync_after` gets
    /// the queue replaced by one `Resync`.
    async fn pump_events(&self, id: u64, mut source: BoxStream<'static, Event>) {
        let credit = self.credit_of(id);
        let cap = self.opts.event_queue.max(1);
        let mut queue: VecDeque<Event> = VecDeque::new();
        let mut droppable = 0usize;
        let mut lost = 0u64;
        let mut resync = false;
        let mut source_done = false;
        let mut stalled: Option<Instant> = None;
        loop {
            let can_pull = !source_done && (queue.len() < cap || droppable > 0);
            stalled = if !source_done && !can_pull {
                stalled.or_else(|| Some(Instant::now()))
            } else {
                None
            };
            let have_output = resync || !queue.is_empty();
            if source_done && !have_output {
                break;
            }
            let deadline = stalled.map_or_else(
                || Instant::now() + Duration::from_secs(3600),
                |s| s + self.opts.resync_after,
            );
            tokio::select! {
                biased;
                permit = credit.acquire(), if have_output => {
                    let Ok(permit) = permit else { return };
                    let event = if resync {
                        resync = false;
                        WireEvent::Resync { dropped: std::mem::take(&mut lost) }
                    } else if let Some(e) = queue.pop_front() {
                        if is_droppable(&e) { droppable -= 1; }
                        WireEvent::Event(e)
                    } else {
                        continue;
                    };
                    let mut frame = Frame::Data { id, data: Data::Event(event) };
                    // A message too large to send goes as its stand-in, like in a list.
                    if encode_checked(&frame).is_err()
                        && let Frame::Data {
                            data: Data::Event(WireEvent::Event(Event::Message(m) | Event::MessageEdited(m))),
                            ..
                        } = &mut frame
                        && let Some(small) = m.stand_in()
                    {
                        *m = small;
                    }
                    if encode_checked(&frame).is_err() {
                        // An event too large to send, or one the client would refuse:
                        // tell the client to fetch. Nothing went out, so the permit
                        // goes back (the client returns credit only for frames it got).
                        resync = true;
                        lost += 1;
                    } else {
                        permit.forget();
                        self.send(&frame).await;
                    }
                }
                item = source.next(), if can_pull => match item {
                    None => source_done = true,
                    Some(e) => {
                        if queue.len() >= cap
                            && let Some(i) = queue.iter().position(is_droppable)
                        {
                            queue.remove(i);
                            droppable -= 1;
                        }
                        if is_droppable(&e) { droppable += 1; }
                        queue.push_back(e);
                    }
                },
                () = tokio::time::sleep_until(deadline), if stalled.is_some() => {
                    lost += queue.len() as u64;
                    queue.clear();
                    droppable = 0;
                    resync = true;
                }
            }
        }
        self.end(id, None).await;
    }
}

fn unit(r: Result<()>) -> Response {
    answer(r, |()| Response::Unit)
}

/// The account of a list that the process binds to: the active one, else the
/// first.
fn active(accounts: &[Account]) -> Option<&AccountId> {
    accounts
        .iter()
        .find(|a| a.active)
        .or(accounts.first())
        .map(|a| &a.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::{Conversation, ConversationId, ConversationKind};

    #[test]
    fn a_conversation_too_large_for_a_frame_has_a_small_stand_in() {
        let big = Conversation {
            id: ConversationId("c1".into()),
            title: "é".repeat(3 * 1024 * 1024),
            kind: ConversationKind::Group,
            last_activity_ms: Some(5),
            preview: Some("p".repeat(1024 * 1024)),
            muted: true,
            unread: 3,
        };
        let small = big.stand_in().unwrap();
        assert!(small.title.len() <= 1024 && big.title.starts_with(&small.title));
        assert_eq!(small.preview, None);
        assert_eq!(
            (
                &small.id,
                small.kind,
                small.last_activity_ms,
                small.muted,
                small.unread
            ),
            (
                &big.id,
                big.kind,
                big.last_activity_ms,
                big.muted,
                big.unread
            )
        );
    }

    #[test]
    fn a_message_stand_in_cuts_the_sender_name_and_keeps_mentions_me() {
        let big = whinchat_protocol::Message {
            sender: whinchat_protocol::Sender {
                id: Some(AccountId("a".into())),
                name: "é".repeat(3 * 1024 * 1024),
            },
            mentions_me: true,
            ..whinchat_protocol::Message::default()
        };
        let small = big.stand_in().unwrap();
        assert!(encoded_size(&small) < 4096);
        assert!(big.sender.name.starts_with(&small.sender.name));
        assert_eq!(small.sender.id, big.sender.id);
        assert!(small.mentions_me);
    }

    #[test]
    fn a_spaces_answer_is_cut_to_the_bytes_of_one_frame() {
        let long = || ConversationId(format!("!{}", "a".repeat(254)));
        let spaces: Vec<Space> = (0..20)
            .map(|i| Space {
                id: ConversationId(format!("!s{i}")),
                name: "s".into(),
                parents: vec![long(); 2],
                children: vec![long(); 1000],
                invited: false,
            })
            .collect();
        let v = fit_spaces(spaces);
        assert_eq!(v.len(), 20);
        assert!(v[0].children.len() == 1000 && v[19].children.len() < 1000);
        let frame = Frame::Response {
            id: u64::MAX,
            response: Response::Spaces(v),
        };
        assert!(encode_checked(&frame).is_ok());
    }

    #[test]
    fn spaces_too_large_for_one_frame_by_themselves_are_cut() {
        let spaces: Vec<Space> = (0..20)
            .map(|i| Space {
                id: ConversationId(format!("!s{i}")),
                name: "n".repeat(300 * 1024),
                parents: Vec::new(),
                children: vec![ConversationId("!c".into())],
                invited: false,
            })
            .collect();
        let v = fit_spaces(spaces);
        assert!(!v.is_empty() && v.len() < 20);
        let frame = Frame::Response {
            id: u64::MAX,
            response: Response::Spaces(v),
        };
        assert!(encode_checked(&frame).is_ok());
    }
}
