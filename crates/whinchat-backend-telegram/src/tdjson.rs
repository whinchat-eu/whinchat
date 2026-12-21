// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! TDLib's JSON interface, loaded with `dlopen` at run time.
//!
//! Nothing links against TDLib: the workspace builds and tests without it, and
//! a machine without `libtdjson` only fails when a Telegram account is used
//! (`ErrorKind::Unsupported`). The library is looked up as `libtdjson.so` by
//! the dynamic loader (its search path, never the current directory), or at
//! the absolute path in `WHINCHAT_TDJSON`.
//!
//! This is the multi-client interface of TDLib 1.7 and later:
//! `td_create_client_id`, `td_send`, `td_receive` (one global receiver, so one
//! thread routes each object to its client by `@client_id`) and `td_execute`.
//!
//! **Not tested against a real library**: the tests of this crate use a fake
//! client. The functions below follow `td/telegram/td_json_client.h`.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use whinchat_protocol::{Error, ErrorKind, Result};

use crate::td::{TdClient, TdFactory};

/// The environment variable that names the library by absolute path.
pub const ENV_LIBRARY: &str = "WHINCHAT_TDJSON";

#[cfg(unix)]
mod imp {
    use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};

    use super::{Error, ErrorKind, HashMap, Mutex, Result, Sender};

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
    unsafe impl Sync for Lib {}

    fn unavailable(why: &str) -> Error {
        Error::new(
            ErrorKind::Unsupported,
            format!("TDLib (libtdjson) could not be loaded: {why}. See docs/telegram.md"),
        )
    }

    impl Lib {
        pub fn open() -> Result<Self> {
            let name = match std::env::var(super::ENV_LIBRARY) {
                Ok(p) if p.starts_with('/') => p,
                Ok(_) => return Err(unavailable("WHINCHAT_TDJSON must be an absolute path")),
                Err(_) => "libtdjson.so".to_string(),
            };
            Self::open_named(&name)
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

use imp::Lib;

/// The process's one library, loaded at the first use.
fn library() -> Result<&'static Arc<Lib>> {
    static LIB: OnceLock<std::result::Result<Arc<Lib>, Error>> = OnceLock::new();
    LIB.get_or_init(|| {
        let lib = Arc::new(Lib::open()?);
        // No log lines from TDLib: they can hold names and numbers.
        lib.execute(r#"{"@type":"setLogVerbosityLevel","new_verbosity_level":0}"#);
        lib.execute(r#"{"@type":"setLogStream","log_stream":{"@type":"logStreamEmpty"}}"#);
        let thread_lib = lib.clone();
        std::thread::Builder::new()
            .name("tdjson-receive".into())
            .spawn(move || route_forever(&thread_lib))
            .map_err(|_| Error::new(ErrorKind::Service, "cannot start the TDLib thread"))?;
        Ok(lib)
    })
    .as_ref()
    .map_err(Clone::clone)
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
    Arc::new(|| {
        let lib = library()?.clone();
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
        }) as Arc<dyn TdClient>)
    })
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
}
