//! The secret broker: how a backend host gets at the keyring without having a
//! session bus.
//!
//! The host's sandbox allows no connection to the session bus (that bus would
//! give a compromised host every secret of the user's keyring and every other
//! service on the bus). The interface, which holds the keyring, serves the
//! host's secret requests on a second socket pair next to the main
//! connection (`--secret-fd`): a plain, synchronous request/answer protocol
//! with one request in flight. Why a channel of its own: a backend reads its
//! secrets while it is created, before the main connection is served, and from
//! synchronous code.
//!
//! The interface side ([`Broker`], [`serve`]) allows only the keys of the
//! account the supervisor started the host for ([`Namespace`], made from the
//! profile the supervisor passed, never from what the host says), bounds sizes,
//! limits the request rate and logs a violation once, without values. The host
//! side ([`BrokerClient`]) is a [`SecretStore`] that the host installs for its
//! backend.
//!
//! Frame: `u32` big-endian length (1 ..= [`MAX_SECRET_FRAME`]) and a
//! `postcard` value ([`SecretRequest`] from the host, [`SecretReply`] from the
//! interface).

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use whinchat_protocol::secrets::{
    MAX_VALUE_BYTES, Namespace, SecretError, SecretErrorKind, SecretOp, SecretStore, SecretValue,
    valid_key,
};
use zeroize::Zeroizing;

/// The largest frame: a value at its limit plus the key and the framing.
pub const MAX_SECRET_FRAME: usize = MAX_VALUE_BYTES + 1024;

/// How long the host waits for an answer (the keyring may ask the person to
/// unlock it first).
const ANSWER_WAIT: Duration = Duration::from_secs(120);

/// A request of a host.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum SecretRequest {
    /// Whether the interface has a working keyring.
    Status,
    Get {
        key: String,
    },
    Set {
        key: String,
        value: SecretValue,
    },
    Delete {
        key: String,
    },
}

/// The answer of the interface.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum SecretReply {
    Available(bool),
    Value(Option<SecretValue>),
    Done,
    Err(SecretError),
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

fn decode<T: DeserializeOwned>(payload: &[u8]) -> io::Result<T> {
    if payload.is_empty() || payload.len() > MAX_SECRET_FRAME {
        return Err(bad("secret frame size"));
    }
    let (value, rest) =
        postcard::take_from_bytes::<T>(payload).map_err(|_| bad("secret frame is malformed"))?;
    if rest.is_empty() {
        Ok(value)
    } else {
        Err(bad("trailing bytes"))
    }
}

/// Decodes a request payload (no length prefix).
///
/// FUZZ: entry point. Never panics; memory stays below a small multiple of the
/// input.
///
/// # Errors
/// `InvalidData` for anything that is not exactly one request.
pub fn decode_request(payload: &[u8]) -> io::Result<SecretRequest> {
    decode(payload)
}

/// Decodes an answer payload (no length prefix); same guarantees as
/// [`decode_request`].
///
/// # Errors
/// `InvalidData` for anything that is not exactly one answer.
pub fn decode_reply(payload: &[u8]) -> io::Result<SecretReply> {
    decode(payload)
}

fn write_frame<T: Serialize>(w: &mut impl Write, value: &T) -> io::Result<()> {
    let body = Zeroizing::new(postcard::to_stdvec(value).map_err(|_| bad("cannot encode"))?);
    if body.len() > MAX_SECRET_FRAME {
        return Err(bad("secret frame too large"));
    }
    let len = u32::try_from(body.len()).map_err(|_| bad("secret frame too large"))?;
    let mut out = Zeroizing::new(Vec::with_capacity(4 + body.len()));
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&body);
    w.write_all(&out)?;
    w.flush()
}

/// Reads one payload; `None` at a clean end of the stream. The buffer grows
/// with what arrives, not with what the peer claims.
fn read_payload(r: &mut impl Read) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    let mut first = [0u8; 1];
    match r.read(&mut first)? {
        0 => Ok(None),
        _ => read_rest(r, first[0]).map(Some),
    }
}

/// The rest of a payload whose first byte was read.
fn read_rest(r: &mut impl Read, first: u8) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut head = [first, 0, 0, 0];
    r.read_exact(&mut head[1..])?;
    let len = u32::from_be_bytes(head) as usize;
    if len == 0 || len > MAX_SECRET_FRAME {
        return Err(bad("secret frame size"));
    }
    let mut payload = Zeroizing::new(Vec::new());
    let got = r.take(len as u64).read_to_end(&mut payload)?;
    if got < len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(payload)
}

// --- the interface's side --------------------------------------------------

/// A token bucket: `burst` requests at once, `per_second` on average.
#[derive(Debug)]
pub struct RateLimiter {
    burst: f64,
    per_second: f64,
    tokens: f64,
    last: Instant,
}

impl RateLimiter {
    #[must_use]
    pub fn new(burst: u32, per_second: u32, now: Instant) -> Self {
        Self {
            burst: f64::from(burst),
            per_second: f64::from(per_second),
            tokens: f64::from(burst),
            last: now,
        }
    }

    /// Whether a request at `now` is within the limit (and counts it).
    pub fn allow(&mut self, now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + dt * self.per_second).min(self.burst);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// What the interface answers to one host: the store, the account's keys and
/// the limits.
pub struct Broker {
    store: Arc<dyn SecretStore>,
    namespace: Namespace,
    /// For the log: the backend and profile, nothing else.
    label: String,
    limiter: Mutex<RateLimiter>,
    warned: AtomicBool,
}

impl Broker {
    /// 100 requests at once and 50 a second: far above what a backend does
    /// (it reads its entry at start and writes it when a token changes).
    pub const BURST: u32 = 100;
    pub const PER_SECOND: u32 = 50;

    #[must_use]
    pub fn new(store: Arc<dyn SecretStore>, backend: &str, profile: &str) -> Self {
        Self::with_limits(store, backend, profile, Self::BURST, Self::PER_SECOND)
    }

    #[must_use]
    pub fn with_limits(
        store: Arc<dyn SecretStore>,
        backend: &str,
        profile: &str,
        burst: u32,
        per_second: u32,
    ) -> Self {
        Self {
            store,
            namespace: Namespace::new(backend, profile),
            label: format!("{backend}/{profile}"),
            limiter: Mutex::new(RateLimiter::new(burst, per_second, Instant::now())),
            warned: AtomicBool::new(false),
        }
    }

    /// Says once per host that it broke a rule (never a key or a value).
    fn violation(&self, what: &str) {
        if !self.warned.swap(true, Ordering::Relaxed) {
            tracing::warn!(host = %self.label, "the host's secret request was refused: {what}");
        }
    }

    fn refuse(&self, kind: SecretErrorKind, what: &str) -> SecretReply {
        self.violation(what);
        SecretReply::Err(SecretError::new(kind, what))
    }

    fn key_check(&self, op: SecretOp, key: &str) -> Result<(), SecretReply> {
        if !valid_key(key) {
            return Err(self.refuse(SecretErrorKind::TooLarge, "the key is not valid"));
        }
        if !self.namespace.allows(op, key) {
            return Err(self.refuse(
                SecretErrorKind::Denied,
                "the key is outside the account's namespace",
            ));
        }
        Ok(())
    }

    /// Answers one request.
    pub fn handle(&self, request: SecretRequest) -> SecretReply {
        let allowed = self
            .limiter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .allow(Instant::now());
        if !allowed {
            return self.refuse(SecretErrorKind::RateLimited, "too many secret requests");
        }
        let done =
            |r: Result<(), SecretError>| r.map_or_else(SecretReply::Err, |()| SecretReply::Done);
        match request {
            SecretRequest::Status => SecretReply::Available(self.store.available()),
            SecretRequest::Get { key } => match self.key_check(SecretOp::Get, &key) {
                Err(r) => r,
                Ok(()) => match self.store.get(&key) {
                    // Written by another program: it would not fit a frame and end the channel.
                    Ok(Some(v)) if v.expose().len() > MAX_VALUE_BYTES => {
                        self.refuse(SecretErrorKind::TooLarge, "the secret is too large")
                    }
                    Ok(v) => SecretReply::Value(v),
                    Err(e) => SecretReply::Err(e),
                },
            },
            SecretRequest::Set { key, value } => match self.key_check(SecretOp::Set, &key) {
                Err(r) => r,
                Ok(()) if value.expose().len() > MAX_VALUE_BYTES => {
                    self.refuse(SecretErrorKind::TooLarge, "the secret is too large")
                }
                Ok(()) => done(self.store.set(&key, &value)),
            },
            SecretRequest::Delete { key } => match self.key_check(SecretOp::Delete, &key) {
                Err(r) => r,
                Ok(()) => done(self.store.delete(&key)),
            },
        }
    }
}

/// Serves `stream` until the host closes it or breaks the framing (a frame
/// above [`MAX_SECRET_FRAME`], a request that does not decode): the channel is
/// closed then, and every later call of the host fails.
pub fn serve(mut stream: UnixStream, broker: &Broker) {
    // A blocking stream; the host's end is the only one that waits with a timeout.
    let _ = stream.set_nonblocking(false);
    loop {
        let payload = match read_payload(&mut stream) {
            Ok(Some(p)) => p,
            Ok(None) => return,
            Err(e) => {
                if e.kind() == io::ErrorKind::InvalidData {
                    broker.violation("the frame is not valid");
                }
                return;
            }
        };
        let Ok(request) = decode_request(&payload) else {
            broker.violation("the request is not valid");
            return;
        };
        let reply = broker.handle(request);
        drop(payload);
        if write_frame(&mut stream, &reply).is_err() {
            return;
        }
    }
}

/// Starts [`serve`] on a thread of its own; it ends when the host's end closes.
#[must_use]
pub fn spawn(stream: UnixStream, broker: Broker) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("secret-broker".into())
        .spawn(move || serve(stream, &broker))
        .ok()
}

// --- the host's side -------------------------------------------------------

/// The host's end of the channel and how many answers of timed-out requests
/// are still to come.
struct Channel {
    stream: UnixStream,
    stale: usize,
}

impl Channel {
    /// The first byte of an answer, when it arrives within `wait` (`None`: only what is there
    /// already). `Ok(None)`: nothing came, and nothing was consumed.
    fn first_byte(&mut self, wait: Option<Duration>) -> io::Result<Option<u8>> {
        match wait {
            Some(w) => self.stream.set_read_timeout(Some(w))?,
            None => self.stream.set_nonblocking(true)?,
        }
        let mut b = [0u8; 1];
        let got = self.stream.read(&mut b);
        self.stream.set_nonblocking(false)?;
        match got {
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(_) => Ok(Some(b[0])),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    fn read_reply(&mut self, first: u8) -> io::Result<SecretReply> {
        // The rest of a frame the interface wrote whole.
        self.stream
            .set_read_timeout(Some(Duration::from_secs(30)))?;
        decode_reply(&read_rest(&mut self.stream, first)?)
    }

    /// One request and its answer. `Ok(None)`: no answer in time, the channel
    /// stays usable; `Err`: the channel is broken.
    fn exchange(
        &mut self,
        request: &SecretRequest,
        wait: Duration,
    ) -> io::Result<Option<SecretReply>> {
        while self.stale > 0 {
            let Some(first) = self.first_byte(None)? else {
                return Ok(None);
            };
            self.read_reply(first)?;
            self.stale -= 1;
        }
        write_frame(&mut self.stream, request)?;
        let Some(first) = self.first_byte(Some(wait))? else {
            self.stale += 1;
            return Ok(None);
        };
        self.read_reply(first).map(Some)
    }
}

/// The host's [`SecretStore`]: asks the interface. One request at a time; a
/// broken channel stays broken, so later calls fail with `Unavailable` and the
/// backend keeps its secret in memory. A timed-out request (an unlock prompt
/// left open) keeps the channel: its late answer is read and dropped before the
/// next request, as answers come in order.
pub struct BrokerClient {
    stream: Mutex<Option<Channel>>,
    wait: Duration,
    /// Only a yes is kept: a keyring that opens later must still be found.
    available: AtomicBool,
}

impl BrokerClient {
    /// Takes over the host's end of the secret channel.
    #[must_use]
    pub fn new(stream: UnixStream) -> Self {
        Self::with_wait(stream, ANSWER_WAIT)
    }

    fn with_wait(stream: UnixStream, wait: Duration) -> Self {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
        Self {
            stream: Mutex::new(Some(Channel { stream, stale: 0 })),
            wait,
            available: AtomicBool::new(false),
        }
    }

    fn unavailable() -> SecretError {
        SecretError::new(
            SecretErrorKind::Unavailable,
            "The secret service is not reachable",
        )
    }

    fn round_trip(&self, request: &SecretRequest) -> Result<SecretReply, SecretError> {
        let mut guard = self
            .stream
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ch = guard.as_mut().ok_or_else(Self::unavailable)?;
        match ch.exchange(request, self.wait) {
            Ok(Some(reply)) => Ok(reply),
            Ok(None) => Err(Self::unavailable()),
            Err(_) => {
                *guard = None;
                Err(Self::unavailable())
            }
        }
    }

    /// Blocks the thread; on a multi-threaded runtime it tells the runtime so
    /// (its other tasks, the connection's reader among them, move to other
    /// workers meanwhile).
    fn call(&self, request: &SecretRequest) -> Result<SecretReply, SecretError> {
        use tokio::runtime::{Handle, RuntimeFlavor};
        match Handle::try_current() {
            Ok(h) if h.runtime_flavor() == RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(|| self.round_trip(request))
            }
            _ => self.round_trip(request),
        }
    }
}

impl SecretStore for BrokerClient {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretError> {
        match self.call(&SecretRequest::Get {
            key: key.to_string(),
        })? {
            SecretReply::Value(v) => Ok(v),
            SecretReply::Err(e) => Err(e),
            _ => Err(Self::unavailable()),
        }
    }

    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretError> {
        if value.expose().len() > MAX_VALUE_BYTES {
            return Err(SecretError::new(
                SecretErrorKind::TooLarge,
                "The secret is too large",
            ));
        }
        match self.call(&SecretRequest::Set {
            key: key.to_string(),
            value: value.clone(),
        })? {
            SecretReply::Done => Ok(()),
            SecretReply::Err(e) => Err(e),
            _ => Err(Self::unavailable()),
        }
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        match self.call(&SecretRequest::Delete {
            key: key.to_string(),
        })? {
            SecretReply::Done => Ok(()),
            SecretReply::Err(e) => Err(e),
            _ => Err(Self::unavailable()),
        }
    }

    fn available(&self) -> bool {
        if self.available.load(Ordering::Relaxed) {
            return true;
        }
        let yes = matches!(
            self.call(&SecretRequest::Status),
            Ok(SecretReply::Available(true))
        );
        self.available.store(yes, Ordering::Relaxed);
        yes
    }

    fn is_brokered(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::secrets::MemoryStore;

    fn pair(store: Arc<dyn SecretStore>, backend: &str, profile: &str) -> BrokerClient {
        let (host, ui) = UnixStream::pair().unwrap();
        let broker = Broker::new(store, backend, profile);
        std::thread::spawn(move || serve(ui, &broker));
        BrokerClient::new(host)
    }

    #[test]
    fn a_host_reads_and_writes_its_own_key() {
        let store = Arc::new(MemoryStore::default());
        let c = pair(store.clone(), "talk", "a1");
        assert!(c.available());
        assert_eq!(c.get("talk:a1").unwrap(), None);
        c.set("talk:a1", &SecretValue::new("v1")).unwrap();
        assert_eq!(c.get("talk:a1").unwrap().unwrap().expose(), "v1");
        assert_eq!(store.get("talk:a1").unwrap().unwrap().expose(), "v1");
        c.delete("talk:a1").unwrap();
        assert_eq!(c.get("talk:a1").unwrap(), None);
        assert!(c.is_brokered());
    }

    #[test]
    fn two_accounts_cannot_read_each_other() {
        let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
        let a = pair(store.clone(), "talk", "a1");
        let b = pair(store.clone(), "talk", "a2");
        a.set("talk:a1", &SecretValue::new("secret-of-a1")).unwrap();
        b.set("talk:a2", &SecretValue::new("secret-of-a2")).unwrap();
        for (host, other) in [(&a, "talk:a2"), (&b, "talk:a1")] {
            let e = host.get(other).unwrap_err();
            assert_eq!(e.kind, SecretErrorKind::Denied, "{e}");
            assert_eq!(
                host.delete(other).unwrap_err().kind,
                SecretErrorKind::Denied
            );
            assert_eq!(
                host.set(other, &SecretValue::new("x")).unwrap_err().kind,
                SecretErrorKind::Denied
            );
        }
        assert_eq!(
            store.get("talk:a1").unwrap().unwrap().expose(),
            "secret-of-a1"
        );
        assert_eq!(
            store.get("talk:a2").unwrap().unwrap().expose(),
            "secret-of-a2"
        );
        // Another backend's or an application's key is out as well.
        for key in [
            "matrix:a1",
            "teams-tokens",
            "cache:x",
            "telegram-api",
            "talk:",
        ] {
            assert_eq!(
                a.get(key).unwrap_err().kind,
                SecretErrorKind::Denied,
                "{key}"
            );
        }
    }

    #[test]
    fn oversize_values_and_keys_are_refused() {
        let store = Arc::new(MemoryStore::default());
        let c = pair(store.clone(), "talk", "a1");
        let big = SecretValue::new("x".repeat(MAX_VALUE_BYTES + 1));
        // The client refuses before it sends; the broker refuses what arrives.
        assert_eq!(
            c.set("talk:a1", &big).unwrap_err().kind,
            SecretErrorKind::TooLarge
        );
        let ok = SecretValue::new("x".repeat(MAX_VALUE_BYTES));
        c.set("talk:a1", &ok).unwrap();
        assert_eq!(
            c.get("talk:a1").unwrap().unwrap().expose().len(),
            MAX_VALUE_BYTES
        );
        let long = format!("talk:{}", "a".repeat(200));
        assert_eq!(c.get(&long).unwrap_err().kind, SecretErrorKind::TooLarge);
        // The broker itself, with a value the client would not have sent.
        let broker = Broker::new(store, "talk", "a1");
        let r = broker.handle(SecretRequest::Set {
            key: "talk:a1".into(),
            value: big,
        });
        assert!(matches!(r, SecretReply::Err(e) if e.kind == SecretErrorKind::TooLarge));
    }

    #[test]
    fn a_frame_above_the_limit_ends_the_channel() {
        let (mut host, ui) = UnixStream::pair().unwrap();
        let broker = Broker::new(Arc::new(MemoryStore::default()), "talk", "a1");
        let t = std::thread::spawn(move || serve(ui, &broker));
        let len = u32::try_from(MAX_SECRET_FRAME + 1).unwrap();
        host.write_all(&len.to_be_bytes()).unwrap();
        t.join().unwrap();
        // Garbage that is no request ends it as well.
        let (mut host, ui) = UnixStream::pair().unwrap();
        let broker = Broker::new(Arc::new(MemoryStore::default()), "talk", "a1");
        let t = std::thread::spawn(move || serve(ui, &broker));
        host.write_all(&[0, 0, 0, 3, 0xff, 0xff, 0xff]).unwrap();
        t.join().unwrap();
        let mut rest = Vec::new();
        host.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty());
    }

    #[test]
    fn a_flood_is_limited() {
        let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
        let broker = Broker::with_limits(store, "talk", "a1", 10, 1);
        let mut limited = 0;
        for _ in 0..200 {
            if matches!(
                broker.handle(SecretRequest::Get {
                    key: "talk:a1".into()
                }),
                SecretReply::Err(SecretError {
                    kind: SecretErrorKind::RateLimited,
                    ..
                })
            ) {
                limited += 1;
            }
        }
        assert!(limited >= 150, "{limited}");
    }

    #[test]
    fn the_bucket_refills() {
        let t0 = Instant::now();
        let mut l = RateLimiter::new(2, 1, t0);
        assert!(l.allow(t0) && l.allow(t0) && !l.allow(t0));
        assert!(l.allow(t0 + Duration::from_secs(1)));
        assert!(!l.allow(t0 + Duration::from_secs(1)));
    }

    /// A keyring whose reads take a while (an unlock prompt left open).
    #[derive(Default)]
    struct SlowStore {
        inner: MemoryStore,
        slow: AtomicBool,
    }

    impl SecretStore for SlowStore {
        fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretError> {
            if self.slow.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(600));
            }
            self.inner.get(key)
        }
        fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretError> {
            self.inner.set(key, value)
        }
        fn delete(&self, key: &str) -> Result<(), SecretError> {
            self.inner.delete(key)
        }
    }

    #[test]
    fn a_timed_out_answer_is_dropped_and_the_channel_keeps_working() {
        let store = Arc::new(SlowStore::default());
        store
            .inner
            .set("talk:a1", &SecretValue::new("old"))
            .unwrap();
        let (host, ui) = UnixStream::pair().unwrap();
        let broker = Broker::new(store.clone(), "talk", "a1");
        std::thread::spawn(move || serve(ui, &broker));
        let c = BrokerClient::with_wait(host, Duration::from_millis(100));
        store.slow.store(true, Ordering::SeqCst);
        let e = c.get("talk:a1").unwrap_err();
        assert_eq!(e.kind, SecretErrorKind::Unavailable);
        // The late answer is not there yet: no new request, no long wait.
        assert_eq!(
            c.get("talk:a1").unwrap_err().kind,
            SecretErrorKind::Unavailable
        );
        store.slow.store(false, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(800));
        c.set("talk:a1", &SecretValue::new("new")).unwrap();
        assert_eq!(c.get("talk:a1").unwrap().unwrap().expose(), "new");
    }

    /// A keyring that answers "no" until `up` is set (one that starts late).
    #[derive(Default)]
    struct LateStore {
        inner: MemoryStore,
        up: AtomicBool,
    }

    impl SecretStore for LateStore {
        fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretError> {
            self.inner.get(key)
        }
        fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretError> {
            self.inner.set(key, value)
        }
        fn delete(&self, key: &str) -> Result<(), SecretError> {
            self.inner.delete(key)
        }
        fn available(&self) -> bool {
            self.up.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn a_keyring_that_comes_up_later_is_found() {
        let store = Arc::new(LateStore::default());
        let c = pair(store.clone(), "talk", "a1");
        assert!(!c.available());
        store.up.store(true, Ordering::SeqCst);
        assert!(c.available());
    }

    #[test]
    fn a_value_too_large_for_a_frame_is_refused_and_the_channel_stays() {
        let store = Arc::new(MemoryStore::default());
        // Written by another program (the fake takes any size, as the keyring does).
        store
            .set(
                "talk:a1",
                &SecretValue::new("x".repeat(MAX_VALUE_BYTES + 2048)),
            )
            .unwrap();
        let c = pair(store.clone(), "talk", "a1");
        assert_eq!(
            c.get("talk:a1").unwrap_err().kind,
            SecretErrorKind::TooLarge
        );
        c.set("talk:a1", &SecretValue::new("small")).unwrap();
        assert_eq!(c.get("talk:a1").unwrap().unwrap().expose(), "small");
    }

    #[test]
    fn a_dead_channel_is_unavailable_and_stays_so() {
        let (host, ui) = UnixStream::pair().unwrap();
        drop(ui);
        let c = BrokerClient::new(host);
        assert_eq!(
            c.get("talk:a1").unwrap_err().kind,
            SecretErrorKind::Unavailable
        );
        assert!(!c.available());
    }

    #[test]
    fn requests_and_replies_do_not_print_values() {
        let r = SecretRequest::Set {
            key: "talk:a1".into(),
            value: SecretValue::new("synthetic-secret-value"),
        };
        assert!(!format!("{r:?}").contains("synthetic-secret"));
        let r = SecretReply::Value(Some(SecretValue::new("synthetic-secret-value")));
        assert!(!format!("{r:?}").contains("synthetic-secret"));
    }

    #[test]
    fn the_codec_round_trips() {
        let r = SecretRequest::Set {
            key: "talk:a1".into(),
            value: SecretValue::new("v"),
        };
        let bytes = postcard::to_stdvec(&r).unwrap();
        assert_eq!(decode_request(&bytes).unwrap(), r);
        assert!(decode_request(&[]).is_err());
        let mut more = bytes;
        more.push(0);
        assert!(decode_request(&more).is_err());
    }
}
