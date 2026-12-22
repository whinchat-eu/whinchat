//! The interface's side of the media process: starts it (or, for the demo and the tests, the
//! synthetic engine in this process, over the same framing), sends commands, and reads events.
//!
//! What the process says is untrusted: a frame that does not decode, an event outside its
//! limits, a first frame that is not `Ready` of the right protocol version, or a process that
//! ends, closes the event channel after one `Event::Error`, and the process is killed.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use whinchat_ipc::supervisor::{HostSandbox, Sandbox};
use whinchat_sandbox::SandboxReport;

use crate::frame::{FrameReader, encode};
use crate::proto::{Command, Event, MediaError, PROTOCOL_VERSION};
use crate::server::{MediaServer, sleep_until};
use crate::synthetic::SyntheticEngine;

/// How many commands and events may wait in a channel. Media is real-time: when the interface
/// cannot keep up, `try_send` of a frame fails and the frame is dropped, never queued.
pub const CHANNEL_DEPTH: usize = 256;

/// Why the process could not be started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartError {
    /// The program is missing, or the sandbox is not available and it refuses to run without.
    Unavailable,
    /// It spoke another protocol version, or did not say `Ready` first.
    Protocol,
}

/// The handle on a running media process (or the in-process synthetic engine).
pub struct MediaClient {
    commands: mpsc::Sender<Command>,
    /// What the process said about its sandbox.
    pub sandbox: SandboxReport,
    /// Dropped with the handle: the task that owns the child process then ends the process
    /// (set for a real process only).
    reaper: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    /// Taken by [`MediaClient::stop`]: the pipe to the process closes at once.
    stop: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

impl MediaClient {
    /// Sends a command, waiting for room.
    ///
    /// # Errors
    /// The process is gone.
    pub async fn send(&self, command: Command) -> Result<(), MediaError> {
        self.commands
            .send(command)
            .await
            .map_err(|_| MediaError::Engine)
    }

    /// Sends a command without waiting: a full channel drops it. For media frames.
    ///
    /// # Errors
    /// The channel is full or the process is gone.
    pub fn try_send(&self, command: Command) -> Result<(), MediaError> {
        self.commands
            .try_send(command)
            .map_err(|_| MediaError::Engine)
    }

    /// Asks the process to end. Dropping the handle ends it as well.
    pub async fn shutdown(self) {
        let _ = self.commands.send(Command::Shutdown).await;
    }

    /// Ends the process now, from any thread and without waiting (the lock): the pipe closes,
    /// commands still queued are dropped, and a process that does not end on the closed pipe is
    /// killed after [`KILL_AFTER`].
    pub fn stop(&self) {
        let take = |m: &std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>| {
            m.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        };
        drop(take(&self.stop));
        drop(take(&self.reaper));
    }

    /// The pipe to the process is closed: stopped, or the process is gone.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.commands.is_closed()
    }
}

/// How long a process that lost its input may take to end before it is killed.
const KILL_AFTER: Duration = Duration::from_secs(2);

/// `whinchat-media` next to the running executable.
#[must_use]
pub fn default_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("whinchat-media"))
}

/// Reads events from `reader` until it ends or misbehaves; the first one must be `Ready`.
async fn read_events<R: AsyncRead + Unpin>(
    mut reader: R,
    events: mpsc::Sender<Event>,
    ready: tokio::sync::oneshot::Sender<Result<SandboxReport, StartError>>,
) {
    let mut ready = Some(ready);
    let mut frames = FrameReader::new();
    let mut buf = vec![0u8; 64 * 1024];
    let violation = 'read: loop {
        let n = match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break false,
            Ok(n) => n,
        };
        frames.feed(&buf[..n]);
        loop {
            match frames.next_frame::<Event>() {
                Ok(Some(event)) => {
                    if let Some(tx) = ready.take() {
                        match event {
                            Event::Ready { protocol, sandbox } if protocol == PROTOCOL_VERSION => {
                                let _ = tx.send(Ok(sandbox));
                                continue;
                            }
                            _ => {
                                let _ = tx.send(Err(StartError::Protocol));
                                return;
                            }
                        }
                    }
                    if event.validate().is_err() || matches!(event, Event::Ready { .. }) {
                        break 'read true;
                    }
                    // Real time: a full channel drops a frame, never a control event.
                    if matches!(event, Event::Frame { .. }) {
                        let _ = events.try_send(event);
                    } else if events.send(event).await.is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Err(_) => break 'read true,
            }
        }
    };
    if violation {
        let _ = events
            .send(Event::Error {
                session: None,
                error: MediaError::Engine,
            })
            .await;
    }
    if let Some(tx) = ready {
        let _ = tx.send(Err(StartError::Unavailable));
    }
}

async fn write_commands<W: AsyncWrite + Unpin>(
    mut writer: W,
    mut commands: mpsc::Receiver<Command>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) {
    loop {
        let c = tokio::select! {
            biased;
            // `stop` (or the handle dropped): the other side reads the end of its input.
            _ = &mut stop => {
                let _ = writer.shutdown().await;
                return;
            }
            c = commands.recv() => match c {
                Some(c) => c,
                None => return,
            },
        };
        let Ok(bytes) = encode(&c) else {
            continue;
        };
        if writer.write_all(&bytes).await.is_err() || writer.flush().await.is_err() {
            return;
        }
        if c == Command::Shutdown {
            return;
        }
    }
}

/// Connects the two halves of a pipe to a [`MediaClient`] and waits for `Ready`.
async fn attach<R, W>(
    reader: R,
    writer: W,
) -> Result<(MediaClient, mpsc::Receiver<Event>), StartError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (ev_tx, ev_rx) = mpsc::channel(CHANNEL_DEPTH);
    let (cmd_tx, cmd_rx) = mpsc::channel(CHANNEL_DEPTH);
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(read_events(reader, ev_tx, ready_tx));
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(write_commands(writer, cmd_rx, stop_rx));
    let sandbox = tokio::time::timeout(Duration::from_secs(10), ready_rx)
        .await
        .map_err(|_| StartError::Unavailable)?
        .map_err(|_| StartError::Unavailable)??;
    Ok((
        MediaClient {
            commands: cmd_tx,
            sandbox,
            reaper: std::sync::Mutex::new(None),
            stop: std::sync::Mutex::new(Some(stop_tx)),
        },
        ev_rx,
    ))
}

/// Starts the real process. It applies its own sandbox before it reads a byte; one that cannot
/// does not start, and that is [`StartError::Unavailable`].
///
/// # Errors
/// [`StartError`].
pub async fn spawn_process(
    exe: impl Into<PathBuf>,
    env: &[(&str, &str)],
) -> Result<(MediaClient, mpsc::Receiver<Event>), StartError> {
    let mut cmd = std::process::Command::new(exe.into());
    cmd.env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Read by the process in debug builds only (`whinchat-sandbox`).
    if let Some(v) = std::env::var_os("WHINCHAT_SANDBOX") {
        cmd.env("WHINCHAT_SANDBOX", v);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut cmd = tokio::process::Command::from(cmd);
    cmd.kill_on_drop(true).process_group(0);
    HostSandbox
        .apply(&mut cmd)
        .map_err(|_| StartError::Unavailable)?;
    let mut child = cmd.spawn().map_err(|_| StartError::Unavailable)?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(StartError::Unavailable);
    };
    // The child is reaped here. When the handle goes away, or the process never got to `Ready`
    // or broke the protocol (the handle is dropped then too), it gets a moment to end on the
    // closed pipe and is killed after that: a process that ignores the end of its input must not
    // outlive its call.
    let (reaper, gone) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        tokio::select! {
            _ = child.wait() => {}
            _ = gone => {
                if tokio::time::timeout(KILL_AFTER, child.wait()).await.is_err() {
                    let _ = child.kill().await;
                }
            }
        }
    });
    let (client, events) = attach(stdout, stdin).await?;
    *client
        .reaper
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(reaper);
    Ok((client, events))
}

/// Serves `server` over a pair of async pipes, for the in-process engine (and for tests that want
/// the process's loop without the process).
pub async fn serve_async<E, R, W>(mut server: MediaServer<E>, mut reader: R, mut writer: W)
where
    E: crate::engine::MediaEngine,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let ready = Event::Ready {
        protocol: PROTOCOL_VERSION,
        sandbox: SandboxReport::none("in-process"),
    };
    async fn write_all<W: AsyncWrite + Unpin>(w: &mut W, events: &[Event]) -> bool {
        for e in events {
            let Ok(bytes) = encode(e) else {
                return false;
            };
            if w.write_all(&bytes).await.is_err() {
                return false;
            }
        }
        w.flush().await.is_ok()
    }
    if !write_all(&mut writer, &[ready]).await {
        return;
    }
    let mut frames = FrameReader::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let wait = sleep_until(
            server.next_deadline(),
            Instant::now(),
            Duration::from_secs(1),
        );
        tokio::select! {
            n = reader.read(&mut buf) => {
                let Ok(n) = n else { return };
                if n == 0 {
                    return;
                }
                frames.feed(&buf[..n]);
                loop {
                    match frames.next_frame::<Command>() {
                        Ok(Some(c)) => {
                            let events = server.handle(c, Instant::now());
                            if !write_all(&mut writer, &events).await || server.is_shutdown() {
                                return;
                            }
                        }
                        Ok(None) => break,
                        Err(_) => return,
                    }
                }
            }
            () = tokio::time::sleep(wait) => {}
        }
        let events = server.tick(Instant::now());
        if !events.is_empty() && !write_all(&mut writer, &events).await {
            return;
        }
    }
}

/// The synthetic engine in this process, behind the same framing as the real one: what the demo
/// and the tests use. No device, no network, no process.
///
/// # Panics
/// Never for a working runtime; the in-process pipe cannot fail to start.
pub async fn spawn_synthetic() -> (MediaClient, mpsc::Receiver<Event>) {
    let (a, b) = tokio::io::duplex(256 * 1024);
    // Two ends of one pipe: what the server writes on `a`, the client reads on `b`.
    let (server_read, server_write) = tokio::io::split(a);
    let (client_read, client_write) = tokio::io::split(b);
    let server = MediaServer::new(SyntheticEngine::new());
    tokio::spawn(serve_async(server, server_read, server_write));
    attach(client_read, client_write)
        .await
        .expect("the synthetic engine starts")
}
