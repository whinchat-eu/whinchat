//! The supervisor: starts one host process per account, watches it and
//! restarts it.
//!
//! [`ProcessBackendFactory`] is a plain `BackendFactory`: `create(profile)`
//! returns a [`RemoteBackend`] at once and a supervisor task per profile
//! starts the host (`whinchat-host`) behind it. The task
//!
//! - gives the host one end of a socket pair as an inherited descriptor (no
//!   path in the file system), and, when the factory has a secret store, the
//!   end of a second pair on which the host asks for its secrets
//!   (`crate::secrets`: the host has no session bus),
//! - answers a crash or a silent host (heartbeat) with a restart after an
//!   exponential backoff, and gives up with `Failed` when the restarts of a
//!   window exceed the limit,
//! - publishes a [`ProcessState`] per profile.
//!
//! The states are read through [`ProcessControl`], which the factory
//! implements besides `BackendFactory` (the trait stays as it is; an
//! interface that owns the factory as `Arc<ProcessBackendFactory>` reads the
//! states, one that only has `dyn BackendFactory` does not need them).

use std::collections::{HashMap, VecDeque};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::time::Instant;
use whinchat_protocol::secrets::SecretStore;
use whinchat_protocol::{Backend, BackendFactory, BoxFuture, Error, ErrorKind, Result};

use whinchat_sandbox::SandboxReport;

use crate::client::{BoxedStream, CloseReason, ConnectOptions, Link, RemoteBackend};

/// What the supervisor knows about the process of one account.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProcessState {
    /// The process is being started; the handshake is not done.
    Starting,
    /// The process answers.
    Running,
    /// The process died; the supervisor starts it again in `next_in`
    /// (`attempt` counts the restarts since the last stable run).
    Restarting { attempt: u32, next_in: Duration },
    /// The supervisor gave up (too many restarts, or the handshake was
    /// refused). `restart` tries again.
    Failed { reason: String },
    /// Stopped on request; the backend was dropped or `stop` was called.
    Stopped,
}

/// Timing and limits of the supervisor. The defaults are the production
/// values; tests shorten them.
#[derive(Clone, Debug)]
pub struct SupervisorConfig {
    pub ping_interval: Duration,
    pub ping_misses: u32,
    pub backoff_initial: Duration,
    pub backoff_max: Duration,
    /// A run this long resets the backoff and the restart count.
    pub stable_after: Duration,
    /// More restarts than this within `restart_window` end in `Failed`.
    pub max_restarts: u32,
    pub restart_window: Duration,
    /// A process that is not connected after this long is killed.
    pub start_timeout: Duration,
    /// After a stop request the process may exit by itself for this long.
    pub stop_grace: Duration,
    /// A call waits this long for a process that is (re)starting, then fails
    /// with a retryable error.
    pub call_wait: Duration,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            ping_interval: Duration::from_secs(5),
            ping_misses: 3,
            backoff_initial: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            stable_after: Duration::from_secs(300),
            max_restarts: 8,
            restart_window: Duration::from_secs(600),
            start_timeout: Duration::from_secs(30),
            stop_grace: Duration::from_secs(2),
            call_wait: Duration::from_secs(5),
        }
    }
}

/// Hook point for the supervisor side of the sandbox.
///
/// `apply` runs on the command before it is spawned. An implementation sets
/// up its restrictions with `unsafe { cmd.pre_exec(..) }` (they then run in
/// the child between `fork` and `exec`, after the descriptor handling of the
/// supervisor) or changes the command (another executable, wrapper
/// arguments). The default does nothing.
pub trait Sandbox: Send + Sync {
    /// Prepares `cmd`, or refuses to start the process.
    ///
    /// # Errors
    /// Any error keeps the process from starting.
    fn apply(&self, _cmd: &mut tokio::process::Command) -> io::Result<()> {
        Ok(())
    }
}

/// No sandbox hook (tests with the fake host).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoSandbox;

impl Sandbox for NoSandbox {}

/// The supervisor's half of the host sandbox, the default of
/// [`ProcessBackendFactory`]. In the child between `fork` and `exec` it makes
/// the host die with its supervisor (`PR_SET_PDEATHSIG`: the signal follows
/// the *thread* that forked, which is a worker of the supervisor's runtime and
/// lives as long as the runtime) and forbids core dumps. Everything else
/// (Landlock, seccomp, limits; the profile by backend id) the host puts on
/// itself right after reading its arguments (`whinchat_sandbox::Profile`), so
/// the same sandbox holds when the host is started by other means, for
/// example inside Flatpak.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostSandbox;

impl Sandbox for HostSandbox {
    fn apply(&self, cmd: &mut tokio::process::Command) -> io::Result<()> {
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: the closure runs in the child between fork and exec and
        // calls only `prctl`, `setrlimit` and `getppid`, which are
        // async-signal-safe, on constant arguments and a local struct.
        unsafe {
            cmd.pre_exec(move || {
                let none = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0
                    || libc::setrlimit(libc::RLIMIT_CORE, &raw const none) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                // The supervisor may have gone before the signal was armed.
                if libc::getppid() != parent {
                    return Err(io::Error::from(io::ErrorKind::BrokenPipe));
                }
                Ok(())
            });
        }
        Ok(())
    }
}

/// What an interface can ask the supervisor.
pub trait ProcessControl {
    /// The state of the process of `profile`, observable; `None` when this
    /// factory never created it.
    fn process_state(&self, profile: &str) -> Option<watch::Receiver<ProcessState>>;
    /// Starts the process again now (also out of `Failed`).
    fn restart(&self, profile: &str);
    /// Stops the process; the backend stays but fails its calls.
    fn stop(&self, profile: &str);
    /// The operating system's id of the running process.
    fn process_id(&self, profile: &str) -> Option<u32>;
    /// The last lines the process wrote to its error output (no secrets: see
    /// `docs/ipc.md`).
    fn recent_log(&self, profile: &str) -> Vec<String>;
    /// What the host's sandbox enforces, as the host reported in its last
    /// handshake; `None` when this factory never created the profile.
    fn sandbox_report(&self, profile: &str) -> Option<SandboxReport>;
    /// Options every later start of every process of this factory gets besides
    /// its own (the network settings: own CAs, proxy). Replaces the earlier
    /// ones; a process that runs keeps what it started with until it restarts.
    fn set_extra_options(&self, options: &std::collections::BTreeMap<String, String>) {
        let _ = options;
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// --- the log ring --------------------------------------------------------

const LOG_LINES: usize = 200;
const LOG_LINE_BYTES: usize = 512;
const REDACTED: &str = "[line withheld: it may contain a secret]";

/// The last lines of the child's standard error, bounded in count and length.
#[derive(Default)]
struct LogRing(Mutex<VecDeque<String>>);

impl LogRing {
    fn push(&self, line: &str) {
        let lower = line.to_ascii_lowercase();
        let secret = [
            "token",
            "secret",
            "password",
            "bearer",
            "authorization",
            "cookie",
            "eyj",
            "refresh",
            "key=",
        ]
        .iter()
        .any(|w| lower.contains(w));
        let mut ring = lock(&self.0);
        if ring.len() == LOG_LINES {
            ring.pop_front();
        }
        ring.push_back(if secret {
            REDACTED.to_string()
        } else {
            line.to_string()
        });
    }

    fn lines(&self) -> Vec<String> {
        lock(&self.0).iter().cloned().collect()
    }
}

/// Reads lines of at most `LOG_LINE_BYTES` (the rest of a longer line is
/// dropped) until the stream ends.
async fn read_log(stream: impl AsyncRead + Unpin, ring: Arc<LogRing>) {
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        let (consumed, done) = match reader.fill_buf().await {
            Ok([]) | Err(_) => break,
            Ok(buf) => {
                let end = buf.iter().position(|b| *b == b'\n');
                let take = end.unwrap_or(buf.len());
                let room = LOG_LINE_BYTES.saturating_sub(line.len());
                line.extend_from_slice(&buf[..take.min(room)]);
                (end.map_or(buf.len(), |i| i + 1), end.is_some())
            }
        };
        reader.consume(consumed);
        if done {
            ring.push(&String::from_utf8_lossy(&line));
            line.clear();
        }
    }
    if !line.is_empty() {
        ring.push(&String::from_utf8_lossy(&line));
    }
}

// --- the environment ------------------------------------------------------

/// Whether the host gets the environment variable `name`: the XDG
/// directories, `HOME`, the language and the proxies. Nothing else leaks into
/// the process; in particular not the session bus address (the host gets its
/// secrets from the interface, not from the Secret Service).
#[must_use]
pub fn env_allowed(name: &str) -> bool {
    name.starts_with("XDG_")
        || matches!(
            name,
            "HOME" | "LANG" | "LC_ALL"
                // Read by the host in debug builds only (`whinchat-sandbox`).
                | "WHINCHAT_SANDBOX"
        )
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "http_proxy" | "https_proxy" | "all_proxy" | "no_proxy"
        )
}

fn clean_env(cmd: &mut std::process::Command, extra: &[(String, String)]) {
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        if k.to_str().is_some_and(env_allowed) {
            cmd.env(k, v);
        }
    }
    for (k, v) in extra {
        cmd.env(k, v);
    }
}

// --- the factory ----------------------------------------------------------

enum Cmd {
    Restart,
    Stop,
}

enum LinkEvent {
    Connected(u64),
    Closed(u64, CloseReason),
}

/// The stream of the newest process, waiting for the client to take it.
#[derive(Default)]
struct Slot {
    stream: Mutex<Option<(u64, BoxedStream)>>,
    closed: Mutex<bool>,
    notify: Notify,
}

struct ProcLink {
    slot: Arc<Slot>,
    events: mpsc::UnboundedSender<LinkEvent>,
}

impl Link for ProcLink {
    fn next_stream(&self, after: u64) -> BoxFuture<'_, Option<(u64, BoxedStream)>> {
        Box::pin(async move {
            loop {
                {
                    let mut s = lock(&self.slot.stream);
                    if s.as_ref().is_some_and(|(g, _)| *g > after) {
                        return s.take();
                    }
                }
                if *lock(&self.slot.closed) {
                    return None;
                }
                self.slot.notify.notified().await;
            }
        })
    }

    fn on_connected(&self, generation: u64) {
        let _ = self.events.send(LinkEvent::Connected(generation));
    }

    fn on_closed(&self, generation: u64, reason: &CloseReason) {
        let _ = self
            .events
            .send(LinkEvent::Closed(generation, reason.clone()));
    }
}

/// The secret channel of one host process: a socket pair, the child's end
/// given to the host as `--secret-fd`, the other end served by a thread of the
/// interface for the keys of this account only.
struct SecretChannel {
    parent: std::os::unix::net::UnixStream,
    child: std::os::unix::net::UnixStream,
    broker: crate::secrets::Broker,
}

impl SecretChannel {
    fn open(
        cmd: &mut std::process::Command,
        store: &Arc<dyn SecretStore>,
        backend: &str,
        profile: &str,
    ) -> io::Result<Self> {
        let (parent, child) = std::os::unix::net::UnixStream::pair()?;
        let fd = child.as_raw_fd();
        cmd.arg("--secret-fd").arg(fd.to_string());
        // SAFETY: the closure runs in the child between fork and exec and calls
        // only `fcntl`, which is async-signal-safe: it keeps the child's end of
        // the secret channel open across exec.
        unsafe {
            use std::os::unix::process::CommandExt as _;
            cmd.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(Self {
            parent,
            child,
            // The namespace comes from what the supervisor started, not from
            // anything the host says.
            broker: crate::secrets::Broker::new(store.clone(), backend, profile),
        })
    }

    /// After the host was spawned: closes our copy of the child's end and
    /// serves the host's requests until it closes its end.
    fn serve(self) {
        drop(self.child);
        let _ = crate::secrets::spawn(self.parent, self.broker);
    }
}

/// Stops the process when the `RemoteBackend` is dropped.
struct StopOnDrop(mpsc::UnboundedSender<Cmd>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(Cmd::Stop);
    }
}

struct Entry {
    state: watch::Receiver<ProcessState>,
    cmd: mpsc::UnboundedSender<Cmd>,
    log: Arc<LogRing>,
    pid: Arc<AtomicU32>,
    sandbox: Mutex<Option<Arc<Mutex<SandboxReport>>>>,
    /// Closed when the supervisor task has ended.
    done: Mutex<Option<oneshot::Receiver<()>>>,
}

/// What every process of one factory shares.
struct Spec {
    id: &'static str,
    host_exe: PathBuf,
    config: SupervisorConfig,
    sandbox: Arc<dyn Sandbox>,
    env: Vec<(String, String)>,
    data_dir: Option<PathBuf>,
    allow_rw: Vec<PathBuf>,
    /// The keyring the hosts' secret requests are answered from.
    secrets: Option<Arc<dyn SecretStore>>,
    /// See [`ProcessControl::set_extra_options`].
    extra_options: Mutex<std::collections::BTreeMap<String, String>>,
}

impl Spec {
    /// The app folders the host of this backend works in: below `--data-dir` when
    /// given, else those of this process's environment (the host inherits them).
    fn layout_bases(&self) -> Option<whinchat_protocol::layout::Bases> {
        match &self.data_dir {
            Some(d) => Some(whinchat_protocol::layout::Bases::under(d)),
            // The environment the host gets: what was set for it explicitly, else this
            // process's own (never the real folders when a test points the host elsewhere).
            None => whinchat_protocol::layout::Bases::from_lookup(&|k| {
                self.env
                    .iter()
                    .rev()
                    .find(|(n, _)| n == k)
                    .map(|(_, v)| std::ffi::OsString::from(v))
                    .or_else(|| std::env::var_os(k))
            }),
        }
    }

    /// Talk, Matrix and Telegram keep a folder per profile; a layout of an older
    /// version is moved first (`whinchat_protocol::layout`): before any host of the
    /// backend starts, so the host's sandbox never sees the old layout and never has
    /// to move it. A failure is an error of the backend, shown like any other; the
    /// old data is untouched then.
    fn ensure_layout(&self) -> Result<()> {
        match self.layout_bases() {
            Some(bases) => whinchat_protocol::layout::ensure(&bases, self.id).map_err(Into::into),
            None => Ok(()),
        }
    }
}

/// A `BackendFactory` whose backends run in their own host process.
pub struct ProcessBackendFactory {
    spec: Arc<Spec>,
    entries: Mutex<HashMap<String, Arc<Entry>>>,
}

impl ProcessBackendFactory {
    /// A factory for the backend `id`, with `whinchat-host` at `host_exe`.
    #[must_use]
    pub fn new(id: &'static str, host_exe: impl Into<PathBuf>) -> Self {
        Self {
            spec: Arc::new(Spec {
                id,
                host_exe: host_exe.into(),
                config: SupervisorConfig::default(),
                sandbox: Arc::new(HostSandbox),
                env: Vec::new(),
                data_dir: None,
                allow_rw: Vec::new(),
                secrets: None,
                extra_options: Mutex::new(std::collections::BTreeMap::new()),
            }),
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// `whinchat-host` next to the running executable.
    #[must_use]
    pub fn default_host_exe() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.join("whinchat-host"))
    }

    fn edit(mut self, f: impl FnOnce(&mut Spec)) -> Self {
        let mut spec =
            Arc::try_unwrap(self.spec).unwrap_or_else(|_| unreachable!("not shared yet"));
        f(&mut spec);
        self.spec = Arc::new(spec);
        self
    }

    /// Replaces the timing and limits.
    #[must_use]
    pub fn with_config(self, config: SupervisorConfig) -> Self {
        self.edit(|s| s.config = config)
    }

    /// Replaces the sandbox hook.
    #[must_use]
    pub fn with_sandbox(self, sandbox: Arc<dyn Sandbox>) -> Self {
        self.edit(|s| s.sandbox = sandbox)
    }

    /// Sets an environment variable of the host explicitly (beyond the
    /// allowlist; for tests and special set-ups).
    #[must_use]
    pub fn with_env(self, name: &str, value: &str) -> Self {
        self.edit(|s| s.env.push((name.to_string(), value.to_string())))
    }

    /// Lets the hosts' sandbox read and write one more file or folder
    /// (absolute, existing). The first account (empty profile name) keeps its
    /// files in the app's base folder, which also holds the folders of all
    /// other accounts, so its sandbox cannot be given that folder; it gets the
    /// entries that exist and this list.
    #[must_use]
    pub fn with_allowed_rw(self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        self.edit(|s| s.allow_rw.push(path))
    }

    /// The store that answers the hosts' secret requests (the interface's
    /// keyring). Every host gets a secret channel and may use the keys of its
    /// own account only. Without a store the hosts have none and keep their
    /// secrets in memory.
    #[must_use]
    pub fn with_secret_store(self, store: Arc<dyn SecretStore>) -> Self {
        self.edit(|s| s.secrets = Some(store))
    }

    /// Gives the hosts a separate data directory (`--data-dir`).
    #[must_use]
    pub fn with_data_dir(self, dir: impl Into<PathBuf>) -> Self {
        self.edit(|s| s.data_dir = Some(dir.into()))
    }

    fn start(
        &self,
        profile: &str,
        options: &std::collections::BTreeMap<String, String>,
    ) -> Result<Arc<dyn Backend>> {
        let rt = tokio::runtime::Handle::try_current().map_err(|_| {
            Error::new(
                ErrorKind::Service,
                "No async runtime to run the backend process in",
            )
        })?;
        self.spec.ensure_layout()?;
        if !self.spec.host_exe.is_file() {
            return Err(Error::new(
                ErrorKind::Service,
                "The backend host program is missing",
            ));
        }
        let (state_tx, state_rx) = watch::channel(ProcessState::Starting);
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (link_tx, link_rx) = mpsc::unbounded_channel();
        let (done_tx, done_rx) = oneshot::channel();
        let slot = Arc::new(Slot::default());
        let entry = Arc::new(Entry {
            state: state_rx,
            cmd: cmd_tx.clone(),
            log: Arc::new(LogRing::default()),
            pid: Arc::new(AtomicU32::new(0)),
            sandbox: Mutex::new(None),
            done: Mutex::new(Some(done_rx)),
        });
        // A second instance of a profile replaces the first, after the first
        // process is gone: two processes never share one profile.
        let prev = lock(&self.entries).insert(profile.to_string(), entry.clone());
        let prev_done = prev.and_then(|p| {
            let _ = p.cmd.send(Cmd::Stop);
            lock(&p.done).take()
        });
        let actor = Actor {
            spec: self.spec.clone(),
            profile: profile.to_string(),
            options: options.clone(),
            state: state_tx,
            slot: slot.clone(),
            cmd_rx,
            link_rx,
            log: entry.log.clone(),
            pid: entry.pid.clone(),
            generation: 0,
        };
        rt.spawn(async move {
            actor.run(prev_done).await;
            drop(done_tx);
        });
        let link = Arc::new(ProcLink {
            slot,
            events: link_tx,
        });
        let mut opts = ConnectOptions::new(self.spec.id, profile);
        opts.ping_interval = self.spec.config.ping_interval;
        opts.ping_misses = self.spec.config.ping_misses;
        opts.wait_for_connection = self.spec.config.call_wait;
        let _guard = rt.enter();
        let remote = RemoteBackend::new(opts, link, Some(Box::new(StopOnDrop(cmd_tx))));
        *lock(&entry.sandbox) = Some(remote.sandbox_cell());
        Ok(Arc::new(remote))
    }

    fn entry(&self, profile: &str) -> Option<Arc<Entry>> {
        lock(&self.entries).get(profile).cloned()
    }

    /// Runs `whinchat-host` once for a factory operation that needs no
    /// process of its own account (listing, removing), and returns what it
    /// printed.
    ///
    /// `secrets_of` is the profile whose secrets the host may use (removing a
    /// profile deletes its keyring entry); without it the host gets no secret
    /// channel.
    fn one_shot(&self, args: &[&str], secrets_of: Option<&str>) -> Result<String> {
        let fail = |why: &str| Error::new(ErrorKind::Service, why.to_string());
        self.spec.ensure_layout()?;
        let mut cmd = std::process::Command::new(&self.spec.host_exe);
        cmd.arg("--backend").arg(self.spec.id).args(args);
        let channel = match (secrets_of, &self.spec.secrets) {
            (Some(profile), Some(store)) => Some(
                SecretChannel::open(&mut cmd, store, self.spec.id, profile)
                    .map_err(|_| fail("The backend host program cannot be started"))?,
            ),
            _ => None,
        };
        if let Some(d) = &self.spec.data_dir {
            cmd.arg("--data-dir").arg(d);
        }
        clean_env(&mut cmd, &self.spec.env);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd
            .spawn()
            .map_err(|_| fail("The backend host program cannot be started"))?;
        if let Some(channel) = channel {
            channel.serve();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(fail("The backend host program did not answer"));
                }
            }
        };
        if !status.success() {
            return Err(fail("The backend host program failed"));
        }
        let mut out = String::new();
        if let Some(mut stdout) = child.stdout.take() {
            use std::io::Read as _;
            let _ = stdout.by_ref().take(64 * 1024).read_to_string(&mut out);
        }
        Ok(out)
    }
}

impl BackendFactory for ProcessBackendFactory {
    fn id(&self) -> &'static str {
        self.spec.id
    }

    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>> {
        self.start(profile, &std::collections::BTreeMap::new())
    }

    /// The options go to the host as `--option key=value` (an address and
    /// flags, no secrets), and again on every restart.
    fn create_with(
        &self,
        profile: &str,
        options: &std::collections::BTreeMap<String, String>,
    ) -> Result<Arc<dyn Backend>> {
        self.start(profile, options)
    }

    /// Stops the process of `profile`, then has a one-shot host process
    /// remove what the backend stored for it.
    fn remove_profile(&self, profile: &str) -> Result<()> {
        if let Some(entry) = self.entry(profile) {
            let _ = entry.cmd.send(Cmd::Stop);
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while *entry.state.borrow() != ProcessState::Stopped
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        self.one_shot(&["--profile", profile, "--remove-profile"], Some(profile))?;
        // The host has rights inside the profile's folder, not on it: what it made
        // empty is removed here (only empty folders go).
        if let Some(bases) = self.spec.layout_bases() {
            whinchat_protocol::layout::forget_profile_folders(&bases, self.spec.id, profile);
        }
        Ok(())
    }

    fn profiles(&self) -> Vec<String> {
        self.one_shot(&["--list-profiles"], None).map_or_else(
            |_| Vec::new(),
            |out| out.lines().take(1000).map(str::to_string).collect(),
        )
    }
}

impl ProcessControl for ProcessBackendFactory {
    fn process_state(&self, profile: &str) -> Option<watch::Receiver<ProcessState>> {
        self.entry(profile).map(|e| e.state.clone())
    }

    fn restart(&self, profile: &str) {
        if let Some(e) = self.entry(profile) {
            let _ = e.cmd.send(Cmd::Restart);
        }
    }

    fn stop(&self, profile: &str) {
        if let Some(e) = self.entry(profile) {
            let _ = e.cmd.send(Cmd::Stop);
        }
    }

    fn process_id(&self, profile: &str) -> Option<u32> {
        self.entry(profile)
            .map(|e| e.pid.load(Ordering::Relaxed))
            .filter(|p| *p != 0)
    }

    fn recent_log(&self, profile: &str) -> Vec<String> {
        self.entry(profile).map_or_else(Vec::new, |e| e.log.lines())
    }

    fn sandbox_report(&self, profile: &str) -> Option<SandboxReport> {
        let cell = lock(&self.entry(profile)?.sandbox).clone()?;
        Some(lock(&cell).clone())
    }

    fn set_extra_options(&self, options: &std::collections::BTreeMap<String, String>) {
        *lock(&self.spec.extra_options) = options.clone();
    }
}

// --- the supervisor task --------------------------------------------------

struct Actor {
    spec: Arc<Spec>,
    profile: String,
    options: std::collections::BTreeMap<String, String>,
    state: watch::Sender<ProcessState>,
    slot: Arc<Slot>,
    cmd_rx: mpsc::UnboundedReceiver<Cmd>,
    link_rx: mpsc::UnboundedReceiver<LinkEvent>,
    log: Arc<LogRing>,
    pid: Arc<AtomicU32>,
    generation: u64,
}

enum Outcome {
    Stop,
    Restart,
    /// The process ended on its own, after `ran_for` of being connected.
    Crashed {
        ran_for: Duration,
    },
    Rejected(String),
}

impl Actor {
    fn set(&self, state: ProcessState) {
        self.state.send_replace(state);
    }

    async fn run(mut self, prev_done: Option<oneshot::Receiver<()>>) {
        if let Some(prev) = prev_done {
            let _ = prev.await;
        }
        let cfg = self.spec.config.clone();
        let mut attempt: u32 = 0;
        let mut history: VecDeque<Instant> = VecDeque::new();
        loop {
            self.set(ProcessState::Starting);
            let failed_reason = match self.run_child().await {
                Outcome::Stop => break,
                Outcome::Restart => {
                    attempt = 0;
                    history.clear();
                    continue;
                }
                Outcome::Rejected(reason) => Some(reason),
                Outcome::Crashed { ran_for } => {
                    if ran_for >= cfg.stable_after {
                        attempt = 0;
                        history.clear();
                    }
                    let now = Instant::now();
                    history.push_back(now);
                    while history
                        .front()
                        .is_some_and(|t| now.duration_since(*t) > cfg.restart_window)
                    {
                        history.pop_front();
                    }
                    if history.len() as u32 > cfg.max_restarts {
                        Some(format!(
                            "the backend process died {} times within {} s",
                            history.len(),
                            cfg.restart_window.as_secs()
                        ))
                    } else {
                        attempt += 1;
                        let delay = cfg
                            .backoff_initial
                            .saturating_mul(1u32 << (attempt - 1).min(16))
                            .min(cfg.backoff_max);
                        self.set(ProcessState::Restarting {
                            attempt,
                            next_in: delay,
                        });
                        tokio::select! {
                            () = tokio::time::sleep(delay) => {}
                            cmd = self.cmd_rx.recv() => match cmd {
                                Some(Cmd::Restart) => { attempt = 0; history.clear(); }
                                Some(Cmd::Stop) | None => break,
                            },
                        }
                        None
                    }
                }
            };
            if let Some(reason) = failed_reason {
                self.set(ProcessState::Failed { reason });
                match self.cmd_rx.recv().await {
                    Some(Cmd::Restart) => {
                        attempt = 0;
                        history.clear();
                    }
                    Some(Cmd::Stop) | None => break,
                }
            }
        }
        *lock(&self.slot.closed) = true;
        self.slot.notify.notify_one();
        self.set(ProcessState::Stopped);
    }

    fn spawn_child(&self) -> io::Result<(tokio::process::Child, tokio::net::UnixStream)> {
        let (parent, child_end) = std::os::unix::net::UnixStream::pair()?;
        parent.set_nonblocking(true)?;
        let fd = child_end.as_raw_fd();
        let mut cmd = std::process::Command::new(&self.spec.host_exe);
        cmd.arg("--backend")
            .arg(self.spec.id)
            .arg("--profile")
            .arg(&self.profile)
            .arg("--fd")
            .arg(fd.to_string());
        if let Some(dir) = &self.spec.data_dir {
            cmd.arg("--data-dir").arg(dir);
        }
        let channel = match &self.spec.secrets {
            Some(store) => Some(SecretChannel::open(
                &mut cmd,
                store,
                self.spec.id,
                &self.profile,
            )?),
            None => None,
        };
        for p in &self.spec.allow_rw {
            cmd.arg("--allow-rw").arg(p);
        }
        for (k, v) in lock(&self.spec.extra_options).iter() {
            cmd.arg("--option").arg(format!("{k}={v}"));
        }
        for (k, v) in &self.options {
            cmd.arg("--option").arg(format!("{k}={v}"));
        }
        clean_env(&mut cmd, &self.spec.env);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut cmd = tokio::process::Command::from(cmd);
        cmd.kill_on_drop(true).process_group(0);
        // SAFETY: the closure runs in the child between fork and exec and
        // calls only `fcntl`, which is async-signal-safe. It clears
        // close-on-exec on the child's end of the socket pair, so exactly
        // that descriptor (number `fd`, the same in the child) survives exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        self.spec.sandbox.apply(&mut cmd)?;
        let mut child = cmd.spawn()?;
        drop(child_end);
        if let Some(channel) = channel {
            channel.serve();
        }
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(read_log(stderr, self.log.clone()));
        }
        Ok((child, tokio::net::UnixStream::from_std(parent)?))
    }

    async fn run_child(&mut self) -> Outcome {
        self.generation += 1;
        let generation = self.generation;
        let cfg = self.spec.config.clone();
        let (mut child, stream) = match self.spawn_child() {
            Ok(c) => c,
            Err(e) => {
                self.log
                    .push(&format!("cannot start the host: {}", e.kind()));
                return Outcome::Crashed {
                    ran_for: Duration::ZERO,
                };
            }
        };
        self.pid.store(child.id().unwrap_or(0), Ordering::Relaxed);
        *lock(&self.slot.stream) = Some((generation, Box::new(stream)));
        self.slot.notify.notify_one();

        let mut running_since: Option<Instant> = None;
        let start_deadline = tokio::time::sleep(cfg.start_timeout);
        tokio::pin!(start_deadline);
        let outcome = loop {
            let ran_for = || running_since.map_or(Duration::ZERO, |t| t.elapsed());
            tokio::select! {
                status = child.wait() => {
                    self.log.push(&format!("the host ended: {}", status.map_or_else(|_| "unknown".into(), |s| s.to_string())));
                    break Outcome::Crashed { ran_for: ran_for() };
                }
                ev = self.link_rx.recv() => match ev {
                    Some(LinkEvent::Connected(g)) if g == generation => {
                        running_since = Some(Instant::now());
                        self.set(ProcessState::Running);
                    }
                    Some(LinkEvent::Closed(g, reason)) if g == generation => match reason {
                        CloseReason::Rejected(why) => {
                            let _ = child.kill().await;
                            break Outcome::Rejected(format!("the backend process refused the handshake: {why}"));
                        }
                        CloseReason::Heartbeat | CloseReason::Protocol(_) => {
                            self.log.push("the host is silent or broke the protocol: killed");
                            let _ = child.kill().await;
                            break Outcome::Crashed { ran_for: ran_for() };
                        }
                        // The process ends by itself; `wait` reports it.
                        _ => {}
                    },
                    _ => {}
                },
                cmd = self.cmd_rx.recv() => match cmd {
                    Some(Cmd::Restart) => {
                        let _ = child.kill().await;
                        break Outcome::Restart;
                    }
                    Some(Cmd::Stop) | None => {
                        if tokio::time::timeout(cfg.stop_grace, child.wait()).await.is_err() {
                            let _ = child.kill().await;
                        }
                        break Outcome::Stop;
                    }
                },
                () = &mut start_deadline, if running_since.is_none() => {
                    self.log.push("the host did not connect in time: killed");
                    let _ = child.kill().await;
                    break Outcome::Crashed { ran_for: Duration::ZERO };
                }
            }
        };
        self.pid.store(0, Ordering::Relaxed);
        outcome
    }
}

/// Resident set size of a process in KiB, from `/proc` (Linux).
#[must_use]
pub fn rss_kib(pid: u32) -> Option<u64> {
    let status =
        std::fs::read_to_string(Path::new("/proc").join(pid.to_string()).join("status")).ok()?;
    status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|n| n.parse().ok())
}
