// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The state of one backend instance.
//!
//! The code of this crate was written for one account per process and keeps
//! its sign-in, caches and push channel in statics. [`Scoped`] turns such a
//! static into one value per [`Instance`]: the declaration stays a `static`
//! and every use (`CACHE.lock()`, `COUNTER.fetch_add(..)`) stays as it is,
//! but the value it reaches is the current instance's.
//!
//! The current instance is set by [`scope`] (and [`Instance::run`]) for the
//! time a future (or closure) runs, on whatever thread polls it. Code that
//! starts a task of its own uses [`spawn`], which takes the current
//! instance along. Where no instance is
//! set (the command line's direct calls, most unit tests) the process-wide
//! default instance answers, which is the behaviour from before instances
//! existed.
//!
//! The values of an instance are owned by it (`Arc`s in its slot table) and
//! dropped with it; nothing is leaked. A `Scoped` static hands out a
//! reference through `Deref`, which the type system cannot tie to the
//! instance, so the reference is valid as long as the instance is alive:
//! see the safety note at [`Scoped`]'s `Deref`.
//!
//! Every static of this crate with interior mutability is a `Scoped` one,
//! except the few listed, with their reasons, in `static_allowlist.txt`
//! (a test fails for any other).

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::task::{Context, Poll};

/// The longest profile name accepted.
pub const MAX_PROFILE_LEN: usize = 64;

/// A profile's name: lower-case letters, digits, `-` and `_` only, at most
/// [`MAX_PROFILE_LEN`] long, and not a name Windows reserves for devices
/// (it names a folder, a keyring entry and files, so never a path). Upper
/// case is refused: file systems that ignore case (macOS, Windows) would
/// give `Foo` and `foo` one folder but two keyring entries.
#[must_use]
pub fn valid_profile_name(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= MAX_PROFILE_LEN
        && p.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !is_device_name(p)
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9` and `LPT1`..`LPT9`: names
/// Windows reserves, whatever their case (names here are lower case).
fn is_device_name(p: &str) -> bool {
    matches!(p, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|d| {
            p.strip_prefix(d)
                .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
        })
}

/// Which profile an instance works on.
enum Profile {
    /// The environment's (`WHINCHAT_PROFILE`), read once when the
    /// process-wide default instance is made.
    Env(Option<String>),
    /// A fixed one; `None` is the first account's.
    Named(Option<String>),
}

/// The state one backend owns: its profile and the values of every
/// [`Scoped`] static.
pub struct Instance {
    id: u64,
    profile: Profile,
    slots: Mutex<HashMap<usize, Arc<dyn Any + Send + Sync>>>,
    #[cfg(any(test, feature = "test-support"))]
    test_config: Mutex<Option<Arc<crate::config::Config>>>,
}

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

impl Instance {
    fn make(profile: Profile) -> Arc<Self> {
        Arc::new(Self {
            id: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            profile,
            slots: Mutex::new(HashMap::new()),
            #[cfg(any(test, feature = "test-support"))]
            test_config: Mutex::new(None),
        })
    }

    /// The instance of `profile` (`None` or empty: the first account's):
    /// the process-wide default instance when that is the profile it runs,
    /// else the one already made for it while it lives, else a new one. A
    /// profile has one instance, so its refresh lock, token caches and push
    /// loop are not doubled (refresh tokens of personal accounts rotate on
    /// use: two sets of them would spend each other's). `Err` for a name
    /// that is not a profile name.
    pub fn new(profile: Option<&str>) -> anyhow::Result<Arc<Self>> {
        static MADE: Mutex<BTreeMap<String, Weak<Instance>>> = Mutex::new(BTreeMap::new());
        let name = profile.unwrap_or_default();
        if !name.is_empty() {
            anyhow::ensure!(valid_profile_name(name), "Not a profile name");
        }
        let process = Self::process();
        if process.profile().unwrap_or_default() == name {
            return Ok(process);
        }
        let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
        made.retain(|_, i| i.strong_count() > 0);
        if let Some(i) = made.get(name).and_then(Weak::upgrade) {
            return Ok(i);
        }
        let i = Self::make(Profile::Named((!name.is_empty()).then(|| name.to_string())));
        made.insert(name.to_string(), Arc::downgrade(&i));
        Ok(i)
    }

    /// The process-wide default instance: the profile of the environment.
    #[must_use]
    pub fn process() -> Arc<Self> {
        static DEFAULT: OnceLock<Arc<Instance>> = OnceLock::new();
        DEFAULT
            .get_or_init(|| {
                let env = std::env::var("WHINCHAT_PROFILE")
                    .ok()
                    .map(|p| p.trim().to_string())
                    .filter(|p| valid_profile_name(p));
                Instance::make(Profile::Env(env))
            })
            .clone()
    }

    /// The instance running now: the one set by [`scope`], else the
    /// process-wide default.
    #[must_use]
    pub fn current() -> Arc<Self> {
        CURRENT
            .with(|c| c.borrow().clone())
            .unwrap_or_else(Self::process)
    }

    /// Whether this is the process-wide default instance.
    #[must_use]
    pub fn is_default(&self) -> bool {
        matches!(self.profile, Profile::Env(_))
    }

    /// Which instance this is (a number, for logs and tests).
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// This instance's profile: `None` for the first account's.
    #[must_use]
    pub fn profile(&self) -> Option<String> {
        match &self.profile {
            Profile::Env(p) | Profile::Named(p) => p.clone(),
        }
    }

    /// Runs `f` with this instance as the current one.
    pub fn run<R>(self: &Arc<Self>, f: impl FnOnce() -> R) -> R {
        let _entered = Entered::new(self);
        f()
    }

    /// The value of `slot` for this instance, made on first use.
    fn slot<T: Send + Sync + 'static>(&self, slot: &Scoped<T>) -> *const T {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let any = slots
            .entry(slot.key())
            .or_insert_with(|| Arc::new((slot.init)()));
        std::ptr::from_ref(any.downcast_ref::<T>().expect("a slot keeps its type"))
    }

    /// This instance's test configuration (tests: in place of the profile's
    /// file and keyring).
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn test_config(&self) -> &Mutex<Option<Arc<crate::config::Config>>> {
        &self.test_config
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<Instance>>> = const { RefCell::new(None) };
}

/// Makes an instance the current one on this thread until dropped.
struct Entered(Option<Arc<Instance>>);

impl Entered {
    fn new(instance: &Arc<Instance>) -> Self {
        Self(CURRENT.with(|c| c.borrow_mut().replace(instance.clone())))
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        let before = self.0.take();
        CURRENT.with(|c| *c.borrow_mut() = before);
    }
}

/// A value of its own for each [`Instance`], declared like a static:
/// `static CACHE: Scoped<Mutex<Option<X>>> = Scoped::new(|| Mutex::new(None));`.
pub struct Scoped<T: 'static> {
    init: fn() -> T,
    key: OnceLock<usize>,
}

static NEXT_KEY: AtomicUsize = AtomicUsize::new(1);

impl<T: 'static> Scoped<T> {
    pub const fn new(init: fn() -> T) -> Self {
        Self {
            init,
            key: OnceLock::new(),
        }
    }

    fn key(&self) -> usize {
        *self
            .key
            .get_or_init(|| NEXT_KEY.fetch_add(1, Ordering::Relaxed))
    }
}

impl<T: Send + Sync + 'static> std::ops::Deref for Scoped<T> {
    type Target = T;

    fn deref(&self) -> &T {
        let value: *const T = CURRENT.with(|c| match &*c.borrow() {
            Some(i) => i.slot(self),
            None => Instance::process().slot(self),
        });
        // SAFETY: `value` points into an `Arc` that the instance's slot table
        // keeps (never removed or replaced) until the instance is dropped.
        // The instance is alive for as long as the code that reached it
        // runs: the process-wide default is never dropped, and any other
        // is held by the `Entered` guard of `Instance::run` or by the
        // `Scope` that polls the future (which drops the future before its
        // own handle). Code must not keep the reference (or a lock guard
        // made from it) past that: nothing here does, and the isolation
        // tests run instances to their drop.
        unsafe { &*value }
    }
}

/// A future (or stream) that runs with an instance as the current one.
pub struct Scope<F> {
    instance: Arc<Instance>,
    /// Only `None` while dropping.
    inner: Option<Pin<Box<F>>>,
}

impl<F> Drop for Scope<F> {
    /// The future's locals (guards that unregister, caches that clear)
    /// drop as the instance's, also when it is cancelled before it ends.
    fn drop(&mut self) {
        let inner = self.inner.take();
        self.instance.run(|| drop(inner));
    }
}

/// Runs `future` with `instance` as the current instance.
pub fn scope<F>(instance: Arc<Instance>, future: F) -> Scope<F> {
    Scope {
        instance,
        inner: Some(Box::pin(future)),
    }
}

impl<F: Future> Future for Scope<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let _entered = Entered::new(&self.instance);
        self.inner
            .as_mut()
            .expect("polled while dropping")
            .as_mut()
            .poll(cx)
    }
}

impl<S: futures::Stream> futures::Stream for Scope<S> {
    type Item = S::Item;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let _entered = Entered::new(&self.instance);
        self.inner
            .as_mut()
            .expect("polled while dropping")
            .as_mut()
            .poll_next(cx)
    }
}

/// `tokio::spawn`, carrying the current instance into the task.
pub fn spawn<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(scope(Instance::current(), future))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    static COUNT: Scoped<AtomicU32> = Scoped::new(|| AtomicU32::new(0));
    static NAMES: Scoped<Mutex<Vec<String>>> = Scoped::new(|| Mutex::new(Vec::new()));

    /// Remembers which instance was current when it dropped.
    struct NotesInstance(Arc<Mutex<Option<u64>>>);

    impl Drop for NotesInstance {
        fn drop(&mut self) {
            *self.0.lock().unwrap() = Some(Instance::current().id());
        }
    }

    #[tokio::test]
    async fn a_cancelled_scope_drops_its_future_as_the_instance() {
        let a = Instance::new(Some("drop-scope")).unwrap();
        let noted = Arc::new(Mutex::new(None));
        let held = NotesInstance(noted.clone());
        let mut s = Box::pin(scope(a.clone(), async move {
            let _held = held;
            std::future::pending::<()>().await;
        }));
        // Started (the local is alive in the future), then cancelled.
        let _ = futures::poll!(s.as_mut());
        assert!(noted.lock().unwrap().is_none());
        drop(s);
        assert_eq!(*noted.lock().unwrap(), Some(a.id()));
    }

    #[test]
    fn profile_names_are_checked() {
        assert!(valid_profile_name("account2"));
        assert!(valid_profile_name(&"a".repeat(MAX_PROFILE_LEN)));
        for bad in ["", "..", "a/b", "a\\b", ".", "a b", "ä", &"a".repeat(65)] {
            assert!(!valid_profile_name(bad), "{bad:?}");
            if !bad.is_empty() {
                assert!(Instance::new(Some(bad)).is_err(), "{bad:?}");
            }
        }
        assert_eq!(
            Instance::new(Some("x")).unwrap().profile().as_deref(),
            Some("x")
        );
        assert_eq!(Instance::new(Some("")).unwrap().profile(), None);
        assert_eq!(Instance::new(None).unwrap().profile(), None);
    }

    #[test]
    fn each_instance_has_its_own_value() {
        let (a, b) = (
            Instance::new(Some("a")).unwrap(),
            Instance::new(Some("b")).unwrap(),
        );
        a.run(|| COUNT.fetch_add(5, Ordering::SeqCst));
        b.run(|| COUNT.fetch_add(1, Ordering::SeqCst));
        a.run(|| NAMES.lock().unwrap().push("a".into()));
        assert_eq!(a.run(|| COUNT.load(Ordering::SeqCst)), 5);
        assert_eq!(b.run(|| COUNT.load(Ordering::SeqCst)), 1);
        assert!(b.run(|| NAMES.lock().unwrap().is_empty()));
        // No instance set: the default one, which neither of them touched.
        assert_eq!(Instance::current().id(), Instance::process().id());
        assert!(Instance::process().is_default());
    }

    #[test]
    fn nested_scopes_restore_the_outer_instance() {
        let (a, b) = (Instance::new(None).unwrap(), Instance::new(None).unwrap());
        a.run(|| {
            b.run(|| assert_eq!(Instance::current().id(), b.id()));
            assert_eq!(Instance::current().id(), a.id());
        });
        assert_eq!(Instance::current().id(), Instance::process().id());
    }

    #[tokio::test]
    async fn spawned_tasks_and_streams_carry_the_instance() {
        use futures::StreamExt;
        let (a, b) = (Instance::new(None).unwrap(), Instance::new(None).unwrap());
        let id = |i: &Arc<Instance>| i.id();
        let seen = scope(a.clone(), async {
            spawn(async { Instance::current().id() }).await.unwrap()
        })
        .await;
        assert_eq!(seen, id(&a));
        // Two scoped futures interleaved on one thread keep their own.
        let both = futures::future::join(
            scope(a.clone(), async {
                tokio::task::yield_now().await;
                Instance::current().id()
            }),
            scope(b.clone(), async {
                tokio::task::yield_now().await;
                Instance::current().id()
            }),
        )
        .await;
        assert_eq!(both, (id(&a), id(&b)));
        let mut s = scope(
            b.clone(),
            futures::stream::unfold(0, |n| async move {
                (n < 2).then(|| (Instance::current().id(), n + 1))
            }),
        );
        assert_eq!(s.next().await, Some(id(&b)));
    }
}
