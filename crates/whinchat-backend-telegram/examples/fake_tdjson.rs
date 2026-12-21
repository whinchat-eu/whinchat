// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A fake `libtdjson` for the tests of this crate: a shared library (built as
//! a `cdylib` example) that exports the C functions of TDLib's JSON interface
//! (`td_create_client_id`, `td_send`, `td_receive`, `td_execute`) and answers
//! the way a script says. It is **not** TDLib and talks to no network: it
//! replays hand-written JSON transcripts (`tests/transcripts/*.json`) so that
//! the `dlopen` layer, the routing by `@client_id` and the whole JSON flow of
//! the backend run for real, without a Telegram account or the real library.
//! All data in the transcripts is synthetic.
//!
//! # Script
//!
//! ```json
//! {
//!   "start": [ {"@type": "updateAuthorizationState", "authorization_state": {...}} ],
//!   "rules": [
//!     {"match": {"@type": "setAuthenticationPhoneNumber"},
//!      "times": 1,
//!      "reply": [ {"@type": "ok", "$answer": true}, {"@type": "updateAuthorizationState", ...} ]}
//!   ]
//! }
//! ```
//!
//! * `start` is sent when the client gets its first request.
//! * A request is matched against the rules in order: a rule matches when its
//!   `match` object is contained in the request (objects recursively, every
//!   other value equal). `times` (default: unlimited) says how often a rule
//!   can be used.
//! * The objects of `reply` are queued in order. The one marked `"$answer"`
//!   gets the `@extra` of the request (it is the answer); without such an
//!   object an `ok` answer is made. The others are updates.
//! * Built in (when no rule matches): `getOption` answers a recent version,
//!   `close` ends in `authorizationStateClosed`. Anything else is answered
//!   with an `error` `FAKE_NO_RULE`, so a test fails visibly.
//!
//! # Test hooks
//!
//! `fake_td_set_script(json)` sets the script for the next client created on
//! the calling thread; `fake_td_last_client()` is its id and
//! `fake_td_requests(id)` the requests it received, as a JSON array.

// TDLib is a name, not code.
#![allow(clippy::doc_markdown)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::{CStr, CString, c_char, c_double, c_int};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};

struct Client {
    script: Value,
    used: Vec<u32>,
    started: bool,
    requests: Vec<Value>,
}

struct World {
    next: c_int,
    clients: BTreeMap<c_int, Client>,
    queue: VecDeque<String>,
}

static WORLD: Mutex<World> = Mutex::new(World {
    next: 1,
    clients: BTreeMap::new(),
    queue: VecDeque::new(),
});
static BELL: Condvar = Condvar::new();

thread_local! {
    static SCRIPT: RefCell<Option<Value>> = const { RefCell::new(None) };
    static LAST: Cell<c_int> = const { Cell::new(0) };
    static OUT: RefCell<Option<CString>> = const { RefCell::new(None) };
}

fn world() -> MutexGuard<'static, World> {
    WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether `want` is contained in `got`.
fn contains(got: &Value, want: &Value) -> bool {
    match (got, want) {
        (Value::Object(g), Value::Object(w)) => w
            .iter()
            .all(|(k, v)| g.get(k).is_some_and(|gv| contains(gv, v))),
        _ => got == want,
    }
}

fn text_of(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the caller passes a NUL-terminated string, as TDLib's API requires.
    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

fn queue(w: &mut World, client: c_int, mut v: Value) {
    v["@client_id"] = json!(client);
    w.queue.push_back(v.to_string());
}

fn answer(extra: Option<&Value>, mut v: Value) -> Value {
    if let (Some(e), Some(o)) = (extra, v.as_object_mut()) {
        o.insert("@extra".into(), e.clone());
    }
    v
}

fn handle(w: &mut World, id: c_int, request: &Value) {
    let Some(client) = w.clients.get_mut(&id) else {
        return;
    };
    client.requests.push(request.clone());
    let mut out: Vec<Value> = Vec::new();
    if !client.started {
        client.started = true;
        out.extend(
            client.script["start"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        );
    }
    let extra = request.get("@extra");
    let kind = request["@type"].as_str().unwrap_or("");
    let rules = client.script["rules"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut matched = false;
    for (i, rule) in rules.iter().enumerate() {
        let left = rule["times"].as_u64().map(|t| t as u32);
        if client.used.len() <= i {
            client.used.resize(i + 1, 0);
        }
        if left.is_some_and(|l| client.used[i] >= l) || !contains(request, &rule["match"]) {
            continue;
        }
        client.used[i] += 1;
        matched = true;
        let replies = rule["reply"].as_array().cloned().unwrap_or_default();
        if !replies.iter().any(|r| r.get("$answer").is_some()) {
            out.push(answer(extra, json!({"@type": "ok"})));
        }
        for mut r in replies {
            if r.as_object_mut()
                .and_then(|o| o.remove("$answer"))
                .is_some()
            {
                r = answer(extra, r);
            }
            out.push(r);
        }
        break;
    }
    if !matched {
        match kind {
            "getOption" => out.push(answer(
                extra,
                json!({"@type": "optionValueString", "value": "1.8.99"}),
            )),
            "close" => {
                for s in ["authorizationStateClosing", "authorizationStateClosed"] {
                    out.push(json!({"@type": "updateAuthorizationState",
                        "authorization_state": {"@type": s}}));
                }
            }
            _ => out.push(answer(
                extra,
                json!({"@type": "error", "code": 400, "message": "FAKE_NO_RULE"}),
            )),
        }
    }
    for v in out {
        queue(w, id, v);
    }
    BELL.notify_all();
}

/// Sets the script of the next client this thread creates.
///
/// # Safety
/// `script` is a NUL-terminated JSON text.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fake_td_set_script(script: *const c_char) -> c_int {
    let Some(v) = text_of(script).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return 0;
    };
    SCRIPT.with(|s| *s.borrow_mut() = Some(v));
    1
}

/// The id of the client this thread created last.
#[unsafe(no_mangle)]
pub extern "C" fn fake_td_last_client() -> c_int {
    LAST.with(Cell::get)
}

/// The requests a client received, as a JSON array (valid until the next call
/// of this function or of `td_receive` on the same thread).
#[unsafe(no_mangle)]
pub extern "C" fn fake_td_requests(id: c_int) -> *const c_char {
    let list = world()
        .clients
        .get(&id)
        .map_or_else(Vec::new, |c| c.requests.clone());
    keep(&Value::Array(list).to_string())
}

fn keep(text: &str) -> *const c_char {
    let c = CString::new(text.replace('\0', "")).unwrap_or_default();
    OUT.with(|o| {
        let mut o = o.borrow_mut();
        *o = Some(c);
        o.as_ref().map_or(std::ptr::null(), |c| c.as_ptr())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn td_create_client_id() -> c_int {
    let script = SCRIPT
        .with(|s| s.borrow_mut().take())
        .unwrap_or_else(|| json!({}));
    let mut w = world();
    let id = w.next;
    w.next += 1;
    w.clients.insert(
        id,
        Client {
            script,
            used: Vec::new(),
            started: false,
            requests: Vec::new(),
        },
    );
    LAST.with(|l| l.set(id));
    id
}

/// # Safety
/// `request` is a NUL-terminated JSON text.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_send(client: c_int, request: *const c_char) {
    let Some(v) = text_of(request).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return;
    };
    handle(&mut world(), client, &v);
}

#[unsafe(no_mangle)]
pub extern "C" fn td_receive(timeout: c_double) -> *const c_char {
    let mut w = world();
    if w.queue.is_empty() {
        let wait = Duration::try_from_secs_f64(timeout.max(0.0)).unwrap_or(Duration::ZERO);
        w = BELL
            .wait_timeout_while(w, wait, |w| w.queue.is_empty())
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    }
    match w.queue.pop_front() {
        Some(text) => keep(&text),
        None => std::ptr::null(),
    }
}

/// # Safety
/// `request` is a NUL-terminated JSON text.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn td_execute(_request: *const c_char) -> *const c_char {
    keep(r#"{"@type":"ok"}"#)
}
