// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! TDLib's JSON interface, loaded with `dlopen` at run time.
//!
//! Nothing links against TDLib: the workspace builds and tests without it, and
//! a machine without `libtdjson` only fails when a Telegram account is used
//! (`ErrorKind::Unsupported`). The library is the file at the absolute path in
//! `WHINCHAT_TDJSON`, or the first `libtdjson.so` in the system library folders
//! ([`SYSTEM_DIRS`]). Either way the file must pass [`check_library`] before it
//! is loaded: a regular file, owned by root or by the user, writable by nobody
//! else, in a folder nobody else can swap files in. The dynamic loader's own
//! search (`LD_LIBRARY_PATH`, the current directory) is never used.
//!
//! The library is never part of this repository or of Whinchat's packages: a
//! packager or the user supplies it (`docs/packaging.md`, `docs/telegram.md`).
//!
//! This is the multi-client interface of TDLib 1.7 and later:
//! `td_create_client_id`, `td_send`, `td_receive` (one global receiver, so one
//! thread routes each object to its client by `@client_id`) and `td_execute`.
//!
//! **Not tested against a real TDLib**: the tests load a fake `libtdjson` that
//! implements the same C functions and replays scripted JSON transcripts
//! (`examples/fake_tdjson.rs`), so the `dlopen`, the routing by `@client_id`
//! and the JSON flow run for real, but nothing here ever met the real library.
//! The functions below follow `td/telegram/td_json_client.h`.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use whinchat_protocol::{Error, ErrorKind, Result};

use crate::td::{TdClient, TdFactory};

/// The environment variable that names the library by absolute path.
pub const ENV_LIBRARY: &str = "WHINCHAT_TDJSON";

/// The folders searched for `libtdjson.so` when `WHINCHAT_TDJSON` is not set
/// (all of them below the places the sandbox of the host can read).
pub const SYSTEM_DIRS: &[&str] = &[
    "/usr/lib",
    "/usr/lib64",
    "/usr/lib/x86_64-linux-gnu",
    "/usr/lib/aarch64-linux-gnu",
    "/usr/local/lib",
    "/lib",
    "/lib64",
];

#[cfg(unix)]
fn unavailable(why: &str) -> Error {
    Error::new(
        ErrorKind::Unsupported,
        format!("TDLib (libtdjson) could not be loaded: {why}. See docs/telegram.md"),
    )
}

/// Whether a folder (or any ancestor of the library) is safe: owned by root or by `user`,
/// and nobody else can add or swap files in it, unless it is sticky.
#[cfg(unix)]
fn safe_folder(meta: &std::fs::Metadata, user: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    (meta.uid() == 0 || meta.uid() == user)
        && (meta.mode() & 0o022 == 0 || meta.mode() & 0o1000 != 0)
}

/// Whether every folder from `path`'s parent up to `/` is safe (see [`safe_folder`]).
#[cfg(unix)]
fn safe_ancestors(path: &std::path::Path, user: u32) -> bool {
    path.ancestors()
        .skip(1)
        .all(|d| std::fs::metadata(d).is_ok_and(|m| m.is_dir() && safe_folder(&m, user)))
}

/// Opens the library at `path` once and checks what was opened: a regular file (a link is
/// followed) owned by root or by `user`, that no other user can write to, whose folder and
/// every folder above it (the link's and the target's) no other user can add files to
/// (unless sticky). The checks are made on the open file (`fstat`), not on the path, and the
/// caller loads that file through the descriptor ([`proc_name`]): the path is not resolved
/// a second time, so nothing can be swapped between the check and the load.
///
/// # Errors
/// `ErrorKind::Unsupported`, with a text that names the rule, never a path.
#[cfg(unix)]
pub fn check_library(path: &std::path::Path, user: u32) -> Result<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(unavailable("WHINCHAT_TDJSON must be an absolute path"));
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| unavailable("the library file is not there"))?;
    let meta = file
        .metadata()
        .map_err(|_| unavailable("the library file cannot be read"))?;
    if !meta.is_file() {
        return Err(unavailable("the library path is not a regular file"));
    }
    if meta.uid() != 0 && meta.uid() != user {
        return Err(unavailable(
            "the library file belongs to neither root nor you",
        ));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(unavailable("the library file can be changed by others"));
    }
    // The folders decide who can swap the file for another: those of the path as given
    // (a link can be replaced there) and those of the file that was opened (where a link
    // led; the kernel names it for the descriptor).
    let real = std::fs::read_link(proc_name(&file));
    let folders_ok = safe_ancestors(path, user)
        && real
            .as_ref()
            .is_ok_and(|r| r.is_absolute() && safe_ancestors(r, user));
    if !folders_ok {
        return Err(unavailable("the library's folder can be changed by others"));
    }
    Ok(file)
}

/// The name under which the loader opens exactly the file behind `file`.
#[cfg(unix)]
pub(crate) fn proc_name(file: &std::fs::File) -> std::path::PathBuf {
    use std::os::fd::AsRawFd;
    // (`/dev/fd` where there is no `/proc`; then `read_link` in `check_library` decides.)
    let root = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    std::path::PathBuf::from(format!("{root}/{}", file.as_raw_fd()))
}

/// The library to load: `WHINCHAT_TDJSON`, or the first of [`SYSTEM_DIRS`], checked and
/// open (see [`check_library`]).
#[cfg(unix)]
fn library_file() -> Result<std::fs::File> {
    // SAFETY: `geteuid` has no arguments and cannot fail.
    let user = unsafe { libc::geteuid() };
    let path = match std::env::var_os(ENV_LIBRARY) {
        Some(p) => std::path::PathBuf::from(p),
        None => SYSTEM_DIRS
            .iter()
            .map(|d| std::path::Path::new(d).join("libtdjson.so"))
            .find(|p| p.exists())
            .ok_or_else(|| unavailable("not found in the system library folders"))?,
    };
    check_library(&path, user)
}

#[cfg(unix)]
mod imp {
    use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};

    use super::{HashMap, Mutex, Result, Sender};

    type CreateClientId = unsafe extern "C" fn() -> c_int;
    type SendFn = unsafe extern "C" fn(c_int, *const c_char);
    type ReceiveFn = unsafe extern "C" fn(c_double) -> *const c_char;
    type ExecuteFn = unsafe extern "C" fn(*const c_char) -> *const c_char;

    /// The loaded library and its four functions. The handle is never closed:
    /// the receiver thread uses it until the process ends.
    pub struct Lib {
        create: CreateClientId,
        send: SendFn,
        receive: ReceiveFn,
        execute: ExecuteFn,
        pub routes: Mutex<HashMap<i32, Sender<String>>>,
    }

    // SAFETY: the functions are plain C entry points that TDLib documents as
    // callable from any thread (`td_receive` from one thread at a time, which
    // `crate::tdjson` guarantees with its single receiver thread).
    unsafe impl Send for Lib {}
    // SAFETY: as for `Send`; the one field changed through `&Lib`, `routes`, is behind a mutex.
    unsafe impl Sync for Lib {}

    use super::unavailable;

    impl Lib {
        pub fn open() -> Result<Self> {
            // The file that was checked is the file that is loaded: through its descriptor,
            // not through the path again. (The loader keeps its own mapping; the
            // descriptor is closed when `file` is dropped.)
            let file = super::library_file()?;
            Self::open_named(&super::proc_name(&file).to_string_lossy())
        }

        pub fn open_named(name: &str) -> Result<Self> {
            let c = CString::new(name).map_err(|_| unavailable("bad library name"))?;
            // SAFETY: `c` is a valid C string; RTLD_NOW fails early on a
            // missing symbol of the library itself.
            let handle = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if handle.is_null() {
                return Err(unavailable("not found"));
            }
            let sym = |n: &str| -> Result<*mut c_void> {
                let n = CString::new(n).map_err(|_| unavailable("bad symbol"))?;
                // SAFETY: `handle` came from a successful dlopen.
                let p = unsafe { libc::dlsym(handle, n.as_ptr()) };
                if p.is_null() {
                    Err(unavailable("too old (no multi-client interface)"))
                } else {
                    Ok(p)
                }
            };
            // SAFETY: the symbols have exactly these signatures in
            // td_json_client.h; a function pointer and `*mut c_void` have the
            // same size on every platform with dlsym.
            unsafe {
                Ok(Self {
                    create: std::mem::transmute::<*mut c_void, CreateClientId>(sym(
                        "td_create_client_id",
                    )?),
                    send: std::mem::transmute::<*mut c_void, SendFn>(sym("td_send")?),
                    receive: std::mem::transmute::<*mut c_void, ReceiveFn>(sym("td_receive")?),
                    execute: std::mem::transmute::<*mut c_void, ExecuteFn>(sym("td_execute")?),
                    routes: Mutex::new(HashMap::new()),
                })
            }
        }

        pub fn create_client_id(&self) -> i32 {
            // SAFETY: no arguments; thread-safe per the TDLib documentation.
            unsafe { (self.create)() }
        }

        pub fn send(&self, client: i32, request: &str) {
            if let Ok(c) = CString::new(request) {
                // SAFETY: `c` is a valid C string for the duration of the call;
                // TDLib copies the request.
                unsafe { (self.send)(client, c.as_ptr()) };
            }
        }

        /// A synchronous request that needs no client (log settings).
        pub fn execute(&self, request: &str) {
            if let Ok(c) = CString::new(request) {
                // SAFETY: as for `send`; the answer is ignored.
                unsafe { (self.execute)(c.as_ptr()) };
            }
        }

        /// The next object of any client, copied out of TDLib's buffer.
        pub fn receive(&self, timeout: f64) -> Option<String> {
            // SAFETY: called from the one receiver thread only; the pointer is
            // valid until the next call of `td_receive`, and is copied here.
            let p = unsafe { (self.receive)(timeout) };
            if p.is_null() {
                return None;
            }
            // SAFETY: a non-null result is a NUL-terminated string.
            Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use super::{Error, ErrorKind, HashMap, Mutex, Result, Sender};

    pub struct Lib {
        pub routes: Mutex<HashMap<i32, Sender<String>>>,
    }

    impl Lib {
        pub fn open() -> Result<Self> {
            Self::open_named("")
        }
        pub fn open_named(_: &str) -> Result<Self> {
            Err(Error::new(
                ErrorKind::Unsupported,
                "TDLib is only loaded on Unix systems",
            ))
        }
        pub fn create_client_id(&self) -> i32 {
            0
        }
        pub fn send(&self, _: i32, _: &str) {}
        pub fn execute(&self, _: &str) {}
        pub fn receive(&self, _: f64) -> Option<String> {
            None
        }
    }
}

pub(crate) use imp::Lib;

/// The process's one library, loaded at the first use.
fn library() -> Result<&'static Arc<Lib>> {
    static LIB: OnceLock<std::result::Result<Arc<Lib>, Error>> = OnceLock::new();
    LIB.get_or_init(|| start(Lib::open()?))
        .as_ref()
        .map_err(Clone::clone)
}

/// Silences TDLib's log and starts the one thread that receives for all clients.
fn start(lib: Lib) -> Result<Arc<Lib>> {
    let lib = Arc::new(lib);
    // No log lines from TDLib: they can hold names and numbers.
    lib.execute(r#"{"@type":"setLogVerbosityLevel","new_verbosity_level":0}"#);
    lib.execute(r#"{"@type":"setLogStream","log_stream":{"@type":"logStreamEmpty"}}"#);
    let thread_lib = lib.clone();
    std::thread::Builder::new()
        .name("tdjson-receive".into())
        .spawn(move || route_forever(&thread_lib))
        .map_err(|_| Error::new(ErrorKind::Service, "cannot start the TDLib thread"))?;
    Ok(lib)
}

/// Hands each object to the client it belongs to (`@client_id`).
fn route_forever(lib: &Lib) {
    #[derive(serde::Deserialize)]
    struct Head {
        #[serde(rename = "@client_id")]
        client: Option<i32>,
    }
    loop {
        let Some(text) = lib.receive(1.0) else {
            continue;
        };
        let Some(client) = serde_json::from_str::<Head>(&text)
            .ok()
            .and_then(|h| h.client)
        else {
            continue;
        };
        let routes = lib
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(tx) = routes.get(&client) {
            let _ = tx.send(text);
        }
    }
}

/// A client of the loaded library.
struct Real {
    lib: Arc<Lib>,
    id: i32,
    rx: Mutex<Receiver<String>>,
}

impl TdClient for Real {
    fn send(&self, request: &str) {
        self.lib.send(self.id, request);
    }

    fn receive(&self, timeout: Duration) -> Option<String> {
        let rx = self
            .rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        rx.recv_timeout(timeout).ok()
    }
}

impl Drop for Real {
    fn drop(&mut self) {
        // `close` flushes the database; the route stays until the process ends
        // so that the closing updates have somewhere to go.
        self.lib.send(self.id, r#"{"@type":"close"}"#);
    }
}

/// The factory of real clients: each call opens a new TDLib client.
pub fn factory() -> TdFactory {
    Arc::new(|| client_of(library()?.clone()))
}

/// A factory for a library that was opened by hand (the tests' fake).
#[cfg(test)]
pub fn factory_for(lib: Lib) -> Result<TdFactory> {
    let lib = start(lib)?;
    Ok(Arc::new(move || client_of(lib.clone())))
}

fn client_of(lib: Arc<Lib>) -> Result<Arc<dyn TdClient>> {
    let (tx, rx) = channel();
    let id = lib.create_client_id();
    lib.routes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(id, tx);
    // TDLib starts the client with its first request.
    lib.send(id, r#"{"@type":"getOption","name":"version"}"#);
    Ok(Arc::new(Real {
        lib,
        id,
        rx: Mutex::new(rx),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_library_is_a_clear_error() {
        // Nothing is loaded and nothing is sent: the path does not exist.
        let e = Lib::open_named("/nonexistent/libtdjson.so").err().unwrap();
        assert_eq!(e.kind(), ErrorKind::Unsupported);
        assert!(e.message().contains("docs/telegram.md"));
    }

    #[cfg(unix)]
    #[test]
    fn only_a_safe_library_file_is_loaded() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::tests::Dir::new();
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        let sub = dir.0.join("lib");
        std::fs::create_dir(&sub).unwrap();
        let mode = |p: &std::path::Path, m: u32| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        };
        mode(&sub, 0o755);
        let file = sub.join("libtdjson.so");
        std::fs::write(&file, b"not a library").unwrap();
        let refused = |p: &std::path::Path, user: u32| {
            let e = check_library(p, user).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Unsupported);
            assert!(e.message().contains("docs/telegram.md"));
            // A refusal names the rule, not the path.
            assert!(p.as_os_str().is_empty() || !e.message().contains(p.to_str().unwrap()));
        };

        mode(&file, 0o644);
        check_library(&file, me).unwrap();
        // A link to a good file is as good as the file.
        let link = sub.join("link.so");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        check_library(&link, me).unwrap();

        // Writable by others: refused, also for the group.
        mode(&file, 0o666);
        refused(&file, me);
        mode(&file, 0o664);
        refused(&file, me);
        mode(&file, 0o644);
        // A folder where others can swap the file.
        mode(&sub, 0o777);
        refused(&file, me);
        mode(&sub, 0o1777);
        check_library(&file, me).unwrap();
        mode(&sub, 0o755);
        // Owned by somebody else than root and the user.
        if me != 0 {
            refused(&file, me + 1);
        }
        // A link in a clean folder to a file in a folder where others can swap files.
        let loose = dir.0.join("loose");
        std::fs::create_dir(&loose).unwrap();
        let target = loose.join("libtdjson.so");
        std::fs::write(&target, b"not a library").unwrap();
        mode(&target, 0o644);
        let via = sub.join("via.so");
        std::os::unix::fs::symlink(&target, &via).unwrap();
        mode(&loose, 0o755);
        check_library(&via, me).unwrap();
        mode(&loose, 0o777);
        refused(&via, me);
        mode(&loose, 0o755);
        // A folder higher up that others can write to (they can rename the folder below).
        let deep = sub.join("deep");
        std::fs::create_dir(&deep).unwrap();
        let inner = deep.join("libtdjson.so");
        std::fs::write(&inner, b"not a library").unwrap();
        mode(&inner, 0o644);
        check_library(&inner, me).unwrap();
        mode(&sub, 0o777);
        refused(&inner, me);
        mode(&sub, 0o755);
        // Not absolute, not there, not a file.
        refused(std::path::Path::new("libtdjson.so"), me);
        refused(std::path::Path::new("./lib/libtdjson.so"), me);
        refused(&sub.join("missing.so"), me);
        refused(&sub, me);
        refused(std::path::Path::new(""), me);
    }

    #[cfg(unix)]
    #[test]
    fn the_checked_file_is_the_file_that_is_named_for_the_loader() {
        use std::io::Read as _;
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::tests::Dir::new();
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        let file = dir.0.join("libtdjson.so");
        std::fs::write(&file, b"the checked file").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut checked = check_library(&file, me).unwrap();
        // After the check the path is pointed at another file (a swap).
        std::fs::rename(&file, dir.0.join("moved.so")).unwrap();
        std::fs::write(&file, b"the swapped file").unwrap();
        // What the loader is told to open is the checked file, not what the path now says.
        let mut text = String::new();
        std::fs::File::open(proc_name(&checked))
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "the checked file");
        text.clear();
        checked.read_to_string(&mut text).unwrap();
        assert_eq!(text, "the checked file");
    }
}
