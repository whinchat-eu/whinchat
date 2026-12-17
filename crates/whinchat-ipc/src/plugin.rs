//! The plugin host process (EXPERIMENTAL): `whinchat-plugin-host` runs one WebAssembly
//! plugin inside the tightest sandbox after the decoder's (no file, no socket, no network,
//! no new process; `whinchat-sandbox`, profile `plugin-host`). There is one process per
//! plugin, so the interface knows which plugin a request comes from.
//!
//! The plugin process talks to the interface over its standard input and output:
//!
//! * the interface sends the module (hash checked by the interface) in [`ToHost::Load`],
//!   then [`ToHost::Call`] requests;
//! * the one thing a plugin may ask the outside world for, an HTTPS GET, is a request
//!   ([`FromHost::HttpGet`]) that a [`Broker`] on the interface's side answers: it checks
//!   the permission the user granted, the host allowlist and the size limits, and does the
//!   fetch. The plugin process never opens a socket.
//!
//! [`PluginProcess`] is the interface's side. It starts the process on the first call,
//! gives every call a time limit, answers a crash, a timeout or a protocol violation by
//! killing the process and marking the plugin failed, and allows the next start only after
//! an exponential backoff (and not at all after too many failures in a row until
//! [`PluginProcess::reset`]). A compromised or crashing plugin process therefore costs the
//! interface one failed call.
//!
//! Frames: `u32` big-endian length (1 ..= the limits below), then a `postcard` value, as for
//! the decoder. Every decoder here is total (a `Result`, never a panic). See
//! `docs/plugins.md` and `docs/sandbox.md`.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;
use tokio::time::Instant;
use whinchat_protocol::BoxFuture;
use whinchat_sandbox::SandboxReport;

use crate::decoder::{FrameError, encode, frame_len, payload};
use crate::supervisor::{HostSandbox, Sandbox};

/// The largest module the interface sends (the plugin folder's own limit).
pub const MAX_MODULE_BYTES: usize = 4 * 1024 * 1024;
/// The largest frame to the plugin process: a module and a little.
pub const MAX_TO_HOST_BYTES: usize = MAX_MODULE_BYTES + 256 * 1024;
/// The largest frame from the plugin process: an answer of 64 KiB, its log, a URL.
pub const MAX_FROM_HOST_BYTES: usize = 256 * 1024;
/// The most `http_get` requests the interface serves for one call (the host's own limit).
pub const MAX_HTTP_PER_CALL: u32 = 4;
/// The largest response body of one `http_get`.
pub const MAX_HTTP_BODY: usize = 128 * 1024;
/// The longest URL the plugin process may ask for.
pub const MAX_URL_BYTES: usize = 2048;
/// The largest request of a call.
pub const MAX_REQUEST_BYTES: usize = 16 * 1024;

// --- messages -------------------------------------------------------------

/// What the interface knows about a plugin (its manifest, checked) and its module.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct LoadSpec {
    pub name: String,
    pub version: String,
    /// SHA-256 of `module`; the host checks it again.
    pub sha256: [u8; 32],
    /// Declared permissions (`log`, `net.http_get`).
    pub permissions: Vec<String>,
    pub hosts: Vec<String>,
    pub module: Vec<u8>,
}

impl std::fmt::Debug for LoadSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadSpec")
            .field("name", &self.name)
            .field("module_bytes", &self.module.len())
            .finish_non_exhaustive()
    }
}

/// Interface to plugin process.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum ToHost {
    /// Compile the module (once, the first message after `Ready`).
    Load(LoadSpec),
    /// Run the plugin on `request` with the permissions in `granted` (a subset of the
    /// declared ones; the user's decisions as the interface sees them now).
    Call {
        id: u64,
        request: Vec<u8>,
        granted: Vec<String>,
    },
    /// The answer to a [`FromHost::HttpGet`] of the call `id`: the body, or an error code of
    /// the host API (`whinchat_plugins::host::ERR_*`).
    HttpReply {
        id: u64,
        result: Result<Vec<u8>, i32>,
    },
}

/// What a finished call returns.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CallOutput {
    pub response: Vec<u8>,
    /// What the plugin logged (only with the `log` permission; bounded).
    pub log: String,
    pub fuel_used: u64,
}

/// Plugin process to interface.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum FromHost {
    /// The first frame: what the process's sandbox enforces.
    Ready(SandboxReport),
    Loaded,
    /// The module does not compile or does not fit the interface.
    LoadFailed(String),
    /// The plugin wants a URL (already checked once by the host; the interface checks
    /// again). `max_bytes` is the most the plugin can take.
    HttpGet {
        id: u64,
        url: Vec<u8>,
        max_bytes: u32,
    },
    /// The call is over: the plugin's answer, or why it failed (a trap, fuel, time).
    Done {
        id: u64,
        result: Result<CallOutput, String>,
    },
}

// --- framing --------------------------------------------------------------

/// Decodes the first frame of `bytes` as a message to the plugin process and says how
/// many bytes it took.
///
/// FUZZ: entry point (`plugin_ipc_frame`). The plugin process reads its input with this;
/// it must never panic and never allocate more than a small multiple of the input.
///
/// # Errors
/// [`FrameError`].
pub fn decode_to_host_frame(bytes: &[u8]) -> Result<(ToHost, usize), FrameError> {
    let head = bytes.first_chunk::<4>().ok_or(FrameError::Incomplete)?;
    let end = 4 + frame_len(*head, MAX_TO_HOST_BYTES)?;
    let body = bytes.get(4..end).ok_or(FrameError::Incomplete)?;
    Ok((payload(body)?, end))
}

/// As [`decode_to_host_frame`] for what the interface reads from a plugin process, which
/// may be compromised.
///
/// FUZZ: entry point (`plugin_ipc_frame`).
///
/// # Errors
/// [`FrameError`].
pub fn decode_from_host_frame(bytes: &[u8]) -> Result<(FromHost, usize), FrameError> {
    let head = bytes.first_chunk::<4>().ok_or(FrameError::Incomplete)?;
    let end = 4 + frame_len(*head, MAX_FROM_HOST_BYTES)?;
    let body = bytes.get(4..end).ok_or(FrameError::Incomplete)?;
    Ok((payload(body)?, end))
}

/// Reads one message to the plugin process from a blocking stream; `None` at a clean end
/// between frames. (The plugin process uses this on standard input.)
///
/// # Errors
/// See [`FrameError`].
pub fn read_to_host<R: Read>(r: &mut R) -> Result<Option<ToHost>, FrameError> {
    let mut head = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut head[got..])? {
            0 if got == 0 => return Ok(None),
            0 => return Err(FrameError::Incomplete),
            n => got += n,
        }
    }
    let len = frame_len(head, MAX_TO_HOST_BYTES)?;
    // The buffer grows with what arrives, not with what the peer claims.
    let mut buf = Vec::new();
    let n = r.take(len as u64).read_to_end(&mut buf)?;
    if n < len {
        return Err(FrameError::Incomplete);
    }
    payload(&buf).map(Some)
}

/// Writes one message from the plugin process to a blocking stream and flushes.
///
/// # Errors
/// See [`FrameError`].
pub fn write_from_host<W: Write>(w: &mut W, m: &FromHost) -> Result<(), FrameError> {
    w.write_all(&encode(m, MAX_FROM_HOST_BYTES)?)?;
    w.flush()?;
    Ok(())
}

async fn write_to_host<W: tokio::io::AsyncWrite + Unpin>(
    w: &mut W,
    m: &ToHost,
) -> Result<(), FrameError> {
    w.write_all(&encode(m, MAX_TO_HOST_BYTES)?).await?;
    w.flush().await?;
    Ok(())
}

/// Reads one frame from the process's output. Not cancel-safe; the caller kills the
/// process when it gives up.
async fn read_from_host<R: tokio::io::AsyncRead + Unpin>(r: &mut R) -> io::Result<FromHost> {
    let bad = |e: FrameError| io::Error::new(io::ErrorKind::InvalidData, e.to_string());
    let mut head = [0u8; 4];
    r.read_exact(&mut head).await?;
    let len = frame_len(head, MAX_FROM_HOST_BYTES).map_err(bad)?;
    let mut buf = Vec::new();
    let n = r.take(len as u64).read_to_end(&mut buf).await?;
    if n < len {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
    }
    payload(&buf).map_err(bad)
}

// --- the interface's side -------------------------------------------------

/// Answers the `http_get` requests of one call. The interface implements it: it holds the
/// permissions and the hosts of the plugin and does the fetch. Whatever the plugin process
/// sends is untrusted: check everything.
pub trait Broker: Send + Sync {
    /// `Err` carries the host API's error code (`-1` denied, `-2` URL not allowed, `-4`
    /// failed, `-5` too large).
    fn http_get<'a>(
        &'a self,
        url: &'a [u8],
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, i32>>;
}

/// Why a call failed, from the interface's point of view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginError {
    /// The plugin reports a failure of its own (trap, out of fuel, bad answer); the
    /// process is fine.
    Plugin(String),
    /// The module was refused when it was loaded.
    Rejected(String),
    /// No answer in time; the process was killed.
    Timeout,
    /// The process died or broke the protocol; it was killed.
    Crashed,
    /// The program cannot be started (missing, or the sandbox is not available).
    Unavailable,
    /// A failed plugin is not started again before this has passed.
    Backoff(Duration),
    /// Too many failures in a row; [`PluginProcess::reset`] (the user's action) clears it.
    GaveUp,
    /// The caller's arguments are out of range (checked before anything is sent).
    BadArgument,
}

impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plugin(e) => write!(f, "plugin failed: {e}"),
            Self::Rejected(e) => write!(f, "plugin module rejected: {e}"),
            Self::Timeout => f.write_str("the plugin took too long"),
            Self::Crashed => f.write_str("the plugin process stopped"),
            Self::Unavailable => f.write_str("the plugin process cannot be started"),
            Self::Backoff(d) => write!(f, "the plugin failed; next try in {} s", d.as_secs()),
            Self::GaveUp => f.write_str("the plugin failed too often"),
            Self::BadArgument => f.write_str("bad argument"),
        }
    }
}

impl std::error::Error for PluginError {}

/// What the interface shows about one plugin process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginState {
    /// Not started (yet, or ended by the user).
    Idle,
    /// The process is up and the module is loaded.
    Running,
    /// The last start or call failed. `retry_in` is `None` once it gave up.
    Failed {
        reason: String,
        retry_in: Option<Duration>,
    },
}

/// Timing and limits; the defaults are the production values, tests shorten them.
#[derive(Clone, Debug)]
pub struct PluginConfig {
    /// Wall-clock time of one call, including the time the broker takes.
    pub call_timeout: Duration,
    /// Start, sandbox and compile of the module (compiling can take seconds).
    pub load_timeout: Duration,
    pub backoff_initial: Duration,
    pub backoff_max: Duration,
    /// This many failures in a row end in [`PluginError::GaveUp`].
    pub max_failures: u32,
    /// Environment variables of the process (it gets an empty environment otherwise; for
    /// tests).
    pub env: Vec<(String, String)>,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            call_timeout: Duration::from_secs(15),
            load_timeout: Duration::from_secs(30),
            backoff_initial: Duration::from_secs(2),
            backoff_max: Duration::from_secs(60),
            max_failures: 5,
            env: Vec::new(),
        }
    }
}

struct Session {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    next_id: u64,
    /// What this process was loaded with: another module, other hosts or other declared
    /// permissions need a new process.
    identity: (String, [u8; 32], Vec<String>, Vec<String>),
}

fn identity(spec: &LoadSpec) -> (String, [u8; 32], Vec<String>, Vec<String>) {
    (
        spec.name.clone(),
        spec.sha256,
        spec.permissions.clone(),
        spec.hosts.clone(),
    )
}

#[derive(Default)]
struct Health {
    failures: u32,
    retry_at: Option<Instant>,
    last: String,
    running: bool,
}

/// The interface's handle on the process of one plugin.
pub struct PluginProcess {
    exe: PathBuf,
    config: PluginConfig,
    session: Mutex<Option<Session>>,
    health: StdMutex<Health>,
    report: StdMutex<Option<SandboxReport>>,
}

impl PluginProcess {
    /// A plugin process of `exe` (started on the first call).
    #[must_use]
    pub fn new(exe: impl Into<PathBuf>) -> Arc<Self> {
        Self::with_config(exe, PluginConfig::default())
    }

    #[must_use]
    pub fn with_config(exe: impl Into<PathBuf>, config: PluginConfig) -> Arc<Self> {
        Arc::new(Self {
            exe: exe.into(),
            config,
            session: Mutex::new(None),
            health: StdMutex::new(Health::default()),
            report: StdMutex::new(None),
        })
    }

    /// `whinchat-plugin-host` next to the running executable.
    #[must_use]
    pub fn default_exe() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.join("whinchat-plugin-host"))
    }

    fn health(&self) -> std::sync::MutexGuard<'_, Health> {
        self.health
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Idle, running or failed (with the time to the next try).
    #[must_use]
    pub fn state(&self) -> PluginState {
        let h = self.health();
        if h.failures > 0 {
            let retry_in = if h.failures >= self.config.max_failures {
                None
            } else {
                Some(h.retry_at.map_or(Duration::ZERO, |t| {
                    t.saturating_duration_since(Instant::now())
                }))
            };
            return PluginState::Failed {
                reason: h.last.clone(),
                retry_in,
            };
        }
        if h.running {
            PluginState::Running
        } else {
            PluginState::Idle
        }
    }

    /// What the running process's sandbox enforces (`None` before the first start).
    #[must_use]
    pub fn sandbox_report(&self) -> Option<SandboxReport> {
        self.report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Forgets the failures (the user switched the plugin off and on, or asked to retry).
    pub async fn reset(&self) {
        *self.health() = Health::default();
        self.stop().await;
    }

    /// Ends the process (the next call starts a new one); failures stay.
    pub async fn stop(&self) {
        if let Some(mut s) = self.session.lock().await.take() {
            let _ = s.child.kill().await;
        }
        self.health().running = false;
    }

    /// The operating system's id of the running process, `None` while there is none.
    pub async fn process_id(&self) -> Option<u32> {
        self.session
            .lock()
            .await
            .as_ref()
            .and_then(|s| s.child.id())
    }

    fn fail(&self, reason: &str) {
        let mut h = self.health();
        h.failures += 1;
        h.running = false;
        h.last = reason
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect();
        let exp = h.failures.saturating_sub(1).min(16);
        let wait = self
            .config
            .backoff_initial
            .saturating_mul(1u32 << exp)
            .min(self.config.backoff_max);
        h.retry_at = Some(Instant::now() + wait);
    }

    /// Runs `request` through the plugin `spec` (the module is loaded into a new process
    /// when there is none, or when it is another module than the running one).
    /// `granted` are the permissions of the user's decisions now; `broker` answers the
    /// `http_get` requests of this call.
    ///
    /// # Errors
    /// [`PluginError`]; every failure of the process kills it and starts the backoff.
    pub async fn call(
        &self,
        spec: &LoadSpec,
        granted: &[String],
        request: &[u8],
        broker: &dyn Broker,
    ) -> Result<CallOutput, PluginError> {
        if request.len() > MAX_REQUEST_BYTES || spec.module.len() > MAX_MODULE_BYTES {
            return Err(PluginError::BadArgument);
        }
        let mut guard = self.session.lock().await;
        {
            let h = self.health();
            if h.failures >= self.config.max_failures {
                return Err(PluginError::GaveUp);
            }
            if let Some(t) = h.retry_at.filter(|t| *t > Instant::now()) {
                return Err(PluginError::Backoff(t - Instant::now()));
            }
        }
        if guard.as_ref().is_some_and(|s| s.identity != identity(spec)) {
            if let Some(mut old) = guard.take() {
                let _ = old.child.kill().await;
            }
        }
        if guard.is_none() {
            match self.start(spec).await {
                Ok(s) => *guard = Some(s),
                Err(e) => {
                    self.fail(&e.to_string());
                    return Err(e);
                }
            }
        }
        let s = guard.as_mut().expect("just started");
        let outcome = self.run(s, granted, request, broker).await;
        match outcome {
            Ok(done) => {
                let mut h = self.health();
                h.failures = 0;
                h.retry_at = None;
                h.running = true;
                drop(h);
                done
            }
            Err(e) => {
                // A timeout, a crash, a wrong id or garbage: the process is not trusted
                // any more.
                if let Some(mut dead) = guard.take() {
                    let _ = dead.child.kill().await;
                }
                self.fail(&e.to_string());
                Err(e)
            }
        }
    }

    async fn start(&self, spec: &LoadSpec) -> Result<Session, PluginError> {
        let mut cmd = std::process::Command::new(&self.exe);
        cmd.env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Read by the process in debug builds only (`whinchat-sandbox`).
        if let Some(v) = std::env::var_os("WHINCHAT_SANDBOX") {
            cmd.env("WHINCHAT_SANDBOX", v);
        }
        for (k, v) in &self.config.env {
            cmd.env(k, v);
        }
        let mut cmd = tokio::process::Command::from(cmd);
        cmd.kill_on_drop(true).process_group(0);
        HostSandbox
            .apply(&mut cmd)
            .map_err(|_| PluginError::Unavailable)?;
        let mut child = cmd.spawn().map_err(|_| PluginError::Unavailable)?;
        let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill().await;
            return Err(PluginError::Unavailable);
        };
        let handshake = async {
            let FromHost::Ready(report) = read_from_host(&mut stdout).await? else {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            };
            write_to_host(&mut stdin, &ToHost::Load(spec.clone()))
                .await
                .map_err(|e| io::Error::other(e.to_string()))?;
            let answer = read_from_host(&mut stdout).await?;
            Ok::<_, io::Error>((report, answer))
        };
        match tokio::time::timeout(self.config.load_timeout, handshake).await {
            Ok(Ok((report, FromHost::Loaded))) => {
                *self
                    .report
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(report);
                Ok(Session {
                    child,
                    stdin,
                    stdout,
                    next_id: 1,
                    identity: identity(spec),
                })
            }
            Ok(Ok((_, FromHost::LoadFailed(why)))) => {
                let _ = child.kill().await;
                Err(PluginError::Rejected(clean(&why)))
            }
            // A process that cannot put the sandbox on ends before it says anything:
            // that is "unavailable", not a crash of the plugin.
            Ok(Err(_)) | Err(_) => {
                let _ = child.kill().await;
                Err(PluginError::Unavailable)
            }
            Ok(Ok(_)) => {
                let _ = child.kill().await;
                Err(PluginError::Crashed)
            }
        }
    }

    /// One call on a loaded process. The outer `Result` is the process's health (an error
    /// kills it); the inner one is the plugin's own answer.
    async fn run(
        &self,
        s: &mut Session,
        granted: &[String],
        request: &[u8],
        broker: &dyn Broker,
    ) -> Result<Result<CallOutput, PluginError>, PluginError> {
        let id = s.next_id;
        s.next_id += 1;
        let deadline = Instant::now() + self.config.call_timeout;
        let exchange = async {
            write_to_host(
                &mut s.stdin,
                &ToHost::Call {
                    id,
                    request: request.to_vec(),
                    granted: granted.to_vec(),
                },
            )
            .await
            .map_err(|_| PluginError::Crashed)?;
            let mut http_calls = 0u32;
            loop {
                match read_from_host(&mut s.stdout)
                    .await
                    .map_err(|_| PluginError::Crashed)?
                {
                    FromHost::HttpGet {
                        id: call,
                        url,
                        max_bytes,
                    } if call == id => {
                        http_calls += 1;
                        let max = (max_bytes as usize).min(MAX_HTTP_BODY);
                        let result = if http_calls > MAX_HTTP_PER_CALL {
                            Err(-3)
                        } else if url.len() > MAX_URL_BYTES {
                            Err(-2)
                        } else {
                            broker
                                .http_get(&url, max)
                                .await
                                // Whatever the broker says, the body is cut to what the
                                // plugin can take.
                                .and_then(|b| if b.len() > max { Err(-5) } else { Ok(b) })
                        };
                        write_to_host(&mut s.stdin, &ToHost::HttpReply { id, result })
                            .await
                            .map_err(|_| PluginError::Crashed)?;
                    }
                    FromHost::Done { id: call, result } if call == id => {
                        return Ok(result.map_err(|e| PluginError::Plugin(clean(&e))).and_then(
                            |o| {
                                if o.response.len() > MAX_FROM_HOST_BYTES {
                                    Err(PluginError::Plugin("answer too large".into()))
                                } else {
                                    Ok(CallOutput {
                                        log: clean(&o.log),
                                        ..o
                                    })
                                }
                            },
                        ));
                    }
                    _ => return Err(PluginError::Crashed),
                }
            }
        };
        match tokio::time::timeout_at(deadline, exchange).await {
            Ok(r) => r,
            Err(_) => Err(PluginError::Timeout),
        }
    }
}

/// Text from the plugin process, for display: no control characters, bounded.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> LoadSpec {
        LoadSpec {
            name: "demo".into(),
            version: "1".into(),
            sha256: [7; 32],
            permissions: vec!["log".into()],
            hosts: vec![],
            module: vec![0, 1, 2],
        }
    }

    #[test]
    fn frames_round_trip_and_hostile_input_is_an_error() {
        let m = ToHost::Load(spec());
        let bytes = encode(&m, MAX_TO_HOST_BYTES).unwrap();
        assert_eq!(decode_to_host_frame(&bytes).unwrap(), (m, bytes.len()));
        let f = FromHost::HttpGet {
            id: 3,
            url: b"https://x.example.invalid/".to_vec(),
            max_bytes: 10,
        };
        let bytes = encode(&f, MAX_FROM_HOST_BYTES).unwrap();
        assert_eq!(decode_from_host_frame(&bytes).unwrap().0, f);
        assert!(matches!(
            decode_to_host_frame(&[0, 0, 0, 0]),
            Err(FrameError::BadLength(0))
        ));
        assert!(matches!(
            decode_from_host_frame(&[0xff; 8]),
            Err(FrameError::BadLength(_))
        ));
        assert!(matches!(
            decode_from_host_frame(&[0, 0, 0, 9, 1]),
            Err(FrameError::Incomplete)
        ));
        let mut seed = 0x1234_5678_u32;
        for len in 0..300 {
            let junk: Vec<u8> = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect();
            let _ = decode_to_host_frame(&junk);
            let _ = decode_from_host_frame(&junk);
            let mut framed = (junk.len() as u32).to_be_bytes().to_vec();
            framed.extend(&junk);
            let _ = decode_to_host_frame(&framed);
            let _ = decode_from_host_frame(&framed);
        }
    }

    #[test]
    fn a_stream_reader_stops_at_a_clean_end_and_on_a_short_frame() {
        let m = ToHost::Call {
            id: 1,
            request: vec![1],
            granted: vec![],
        };
        let mut bytes = encode(&m, MAX_TO_HOST_BYTES).unwrap();
        bytes.extend(encode(&m, MAX_TO_HOST_BYTES).unwrap());
        let mut r = &bytes[..];
        assert_eq!(read_to_host(&mut r).unwrap(), Some(m.clone()));
        assert_eq!(read_to_host(&mut r).unwrap(), Some(m));
        assert_eq!(read_to_host(&mut r).unwrap(), None);
        let mut cut = &bytes[..bytes.len() / 2 - 1];
        assert!(matches!(
            read_to_host(&mut cut),
            Err(FrameError::Incomplete)
        ));
    }

    #[test]
    fn a_missing_program_is_unavailable_then_backs_off_then_gives_up() {
        struct Never;
        impl Broker for Never {
            fn http_get<'a>(
                &'a self,
                _: &'a [u8],
                _: usize,
            ) -> BoxFuture<'a, Result<Vec<u8>, i32>> {
                Box::pin(async { Err(-1) })
            }
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap();
        rt.block_on(async {
            let cfg = PluginConfig {
                max_failures: 3,
                ..PluginConfig::default()
            };
            let p = PluginProcess::with_config("/nonexistent/whinchat-plugin-host", cfg);
            assert_eq!(p.state(), PluginState::Idle);
            let s = spec();
            let call = || p.call(&s, &[], b"{}", &Never);
            assert_eq!(call().await.unwrap_err(), PluginError::Unavailable);
            assert!(matches!(
                p.state(),
                PluginState::Failed {
                    retry_in: Some(_),
                    ..
                }
            ));
            // Inside the backoff nothing is started.
            assert!(matches!(call().await.unwrap_err(), PluginError::Backoff(_)));
            tokio::time::advance(Duration::from_secs(3)).await;
            assert_eq!(call().await.unwrap_err(), PluginError::Unavailable);
            tokio::time::advance(Duration::from_secs(5)).await;
            assert_eq!(call().await.unwrap_err(), PluginError::Unavailable);
            // Three in a row: given up, until the user resets.
            assert_eq!(call().await.unwrap_err(), PluginError::GaveUp);
            assert!(matches!(
                p.state(),
                PluginState::Failed { retry_in: None, .. }
            ));
            p.reset().await;
            assert_eq!(p.state(), PluginState::Idle);
            assert_eq!(call().await.unwrap_err(), PluginError::Unavailable);
        });
    }
}
