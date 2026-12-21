//! The interface's side: starts the worker when it is needed, gives every request a time
//! limit, and starts a new process after a crash or a timeout. What comes back from the worker
//! is checked against the limits it promises; a violation counts as a crash.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;
use whinchat_sandbox::SandboxReport;

use crate::proto::{
    MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, MAX_TEXT_BYTES, Refusal, Request, Response, decode,
    encode, plain_name,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslateError {
    /// The worker refused the request.
    Refused(Refusal),
    /// No answer in time; the worker was ended.
    Timeout,
    /// The worker died or broke the protocol; the next call starts a new one.
    Crashed,
    /// The worker cannot be started (missing program, or no sandbox on this system: it refuses
    /// to run without).
    Unavailable,
    /// The arguments are out of range (checked before anything is sent).
    BadArgument,
}

impl std::fmt::Display for TranslateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Refused(_) => "refused",
            Self::Timeout => "timeout",
            Self::Crashed => "crashed",
            Self::Unavailable => "unavailable",
            Self::BadArgument => "bad argument",
        })
    }
}

impl std::error::Error for TranslateError {}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Something that translates (the worker, or a fake in the interface's tests).
pub trait Translate: Send + Sync {
    fn translate<'a>(
        &'a self,
        model: &'a str,
        text: &'a str,
    ) -> BoxFuture<'a, Result<String, TranslateError>>;
}

struct Session {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    next_id: u64,
    sandbox: SandboxReport,
    engine: String,
}

/// How to start a worker.
#[derive(Clone, Debug)]
pub struct WorkerConfig {
    /// `whinchat-translate`.
    pub exe: PathBuf,
    /// The folder with one folder per installed model.
    pub models: PathBuf,
    /// The engine program (absolute path).
    pub engine: PathBuf,
    /// Seconds the engine may take for one request.
    pub engine_timeout_secs: u64,
    /// The deterministic test engine (the worker must be built with `fake-engine`).
    pub fake: bool,
}

pub struct Worker {
    cfg: WorkerConfig,
    timeout: Duration,
    session: Mutex<Option<Session>>,
    env: Vec<(String, String)>,
}

/// `whinchat-translate` next to the running executable.
pub fn default_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("whinchat-translate"))
}

impl Worker {
    pub fn new(cfg: WorkerConfig) -> Self {
        let timeout = Duration::from_secs(cfg.engine_timeout_secs + 15);
        Self {
            cfg,
            timeout,
            session: Mutex::new(None),
            env: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_timeout(mut self, t: Duration) -> Self {
        self.timeout = t;
        self
    }

    /// An environment variable of the worker process (the environment is otherwise empty; tests).
    #[must_use]
    pub fn with_env(mut self, name: &str, value: &str) -> Self {
        self.env.push((name.into(), value.into()));
        self
    }

    /// What the running worker's sandbox enforces and which engine runs; `None` before the
    /// first request.
    pub async fn status(&self) -> Option<(SandboxReport, String)> {
        self.session
            .lock()
            .await
            .as_ref()
            .map(|s| (s.sandbox.clone(), s.engine.clone()))
    }

    /// Ends the worker (the next request starts a new one).
    pub async fn shutdown(&self) {
        if let Some(s) = self.session.lock().await.take() {
            kill_group(s).await;
        }
    }

    /// Translates `text` with the installed model `model`.
    ///
    /// # Errors
    /// [`TranslateError`].
    pub async fn translate(&self, model: &str, text: &str) -> Result<String, TranslateError> {
        if !plain_name(model) || text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return Err(TranslateError::BadArgument);
        }
        let mut guard = self.session.lock().await;
        if guard.is_none() {
            *guard = Some(self.start().await?);
        }
        let s = guard.as_mut().expect("just started");
        let id = s.next_id;
        s.next_id += 1;
        let bytes = encode(
            &Request::Translate {
                id,
                model: model.into(),
                text: text.into(),
            },
            MAX_REQUEST_BYTES,
        )
        .map_err(|_| TranslateError::BadArgument)?;
        let exchange = async {
            s.stdin.write_all(&bytes).await?;
            s.stdin.flush().await?;
            read_response(&mut s.stdout).await
        };
        let outcome = tokio::time::timeout(self.timeout, exchange).await;
        let timed_out = outcome.is_err();
        match outcome {
            Ok(Ok(Response::Translated { id: got, text })) if got == id && sane(&text) => Ok(text),
            Ok(Ok(Response::Refused { id: got, why })) if got == id => {
                // A refusal is an answer: the worker stays (an engine that failed once may work
                // for the next text).
                Err(TranslateError::Refused(why))
            }
            _ => {
                if let Some(dead) = guard.take() {
                    kill_group(dead).await;
                }
                Err(if timed_out {
                    TranslateError::Timeout
                } else {
                    TranslateError::Crashed
                })
            }
        }
    }

    async fn start(&self) -> Result<Session, TranslateError> {
        let mut cmd = std::process::Command::new(&self.cfg.exe);
        cmd.arg("--models")
            .arg(&self.cfg.models)
            .arg("--engine")
            .arg(&self.cfg.engine)
            .arg("--timeout")
            .arg(self.cfg.engine_timeout_secs.to_string());
        if self.cfg.fake {
            cmd.arg("--fake");
        }
        cmd.env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(v) = std::env::var_os("WHINCHAT_SANDBOX") {
            cmd.env("WHINCHAT_SANDBOX", v);
        }
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        let mut cmd = tokio::process::Command::from(cmd);
        // Its own process group: a kill reaches the engine too.
        cmd.kill_on_drop(true).process_group(0);
        whinchat_ipc::supervisor::Sandbox::apply(&whinchat_ipc::supervisor::HostSandbox, &mut cmd)
            .map_err(|_| TranslateError::Unavailable)?;
        let mut child = cmd.spawn().map_err(|_| TranslateError::Unavailable)?;
        let (Some(stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(TranslateError::Unavailable);
        };
        let ready = tokio::time::timeout(Duration::from_secs(15), read_response(&mut stdout)).await;
        if let Ok(Ok(Response::Ready { sandbox, engine })) = ready {
            return Ok(Session {
                child,
                stdin,
                stdout,
                next_id: 1,
                sandbox,
                engine,
            });
        }
        let _ = child.kill().await;
        Err(TranslateError::Unavailable)
    }
}

impl Translate for Worker {
    fn translate<'a>(
        &'a self,
        model: &'a str,
        text: &'a str,
    ) -> BoxFuture<'a, Result<String, TranslateError>> {
        Box::pin(Worker::translate(self, model, text))
    }
}

/// A translation is text: no control characters but line breaks and tabs, not absurdly long.
fn sane(t: &str) -> bool {
    t.len() <= MAX_TEXT_BYTES * 4
        && !t
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t' && c != '\r')
}

async fn kill_group(mut s: Session) {
    #[cfg(unix)]
    if let Some(pid) = s.child.id().and_then(|p| i32::try_from(p).ok()) {
        // SAFETY: SIGKILL to the process group this client created for the worker (pgid = pid).
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = s.child.kill().await;
}

async fn read_response<R: tokio::io::AsyncRead + Unpin>(r: &mut R) -> std::io::Result<Response> {
    let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut head = [0u8; 4];
    r.read_exact(&mut head).await?;
    let len = u32::from_be_bytes(head) as usize;
    if len == 0 || len > MAX_RESPONSE_BYTES {
        return Err(bad());
    }
    let mut buf = Vec::new();
    let n = r.take(len as u64).read_to_end(&mut buf).await?;
    if n < len {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
    }
    let mut framed = head.to_vec();
    framed.extend_from_slice(&buf);
    decode::<Response>(&framed, MAX_RESPONSE_BYTES)
        .map(|(r, _)| r)
        .map_err(|_| bad())
}
