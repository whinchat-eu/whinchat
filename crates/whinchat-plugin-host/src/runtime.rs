//! The WebAssembly runtime around one plugin call.
//!
//! The module ABI (version 1):
//!
//! * exports `memory`, `alloc(size: i32) -> i32` and `handle(ptr: i32, len: i32) -> i64`;
//! * the host calls `alloc`, writes the request there, calls `handle`; the result packs
//!   the response as `(ptr << 32) | len`;
//! * imports are only those of [`whinchat_plugins::host`]; a module that imports anything else (WASI
//!   included) does not instantiate.
//!
//! Every call gets a fresh instance (no state leaks between calls) with a fuel budget, an
//! epoch deadline, a memory cap and bounded input, output, log and host calls.

use std::collections::BTreeSet;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use wasmtime::{
    Caller, Config, Engine, Extern, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    Trap, TypedFunc,
};

use whinchat_plugins::host::{
    ERR_DENIED, ERR_LIMIT, ERR_MEMORY, ERR_PROVIDER, ERR_TOO_LARGE, ERR_URL, HttpProvider,
    MAX_URL_BYTES, check_url,
};
use whinchat_plugins::manifest::{Manifest, Permission};
use whinchat_plugins::registry::LoadedPlugin;

const TICK: Duration = Duration::from_millis(10);

#[derive(Debug, Clone)]
pub struct Limits {
    /// Wasm instructions (roughly) one call may run.
    pub fuel: u64,
    /// Wall-clock time of one call, including the time spent in `http_get`.
    pub timeout: Duration,
    /// Linear memory of the instance.
    pub memory_bytes: usize,
    pub max_input: usize,
    pub max_output: usize,
    pub max_http_calls: u32,
    pub max_http_response: usize,
    pub max_log_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            fuel: 50_000_000,
            timeout: Duration::from_secs(2),
            memory_bytes: 16 * 1024 * 1024,
            max_input: 16 * 1024,
            max_output: 64 * 1024,
            max_http_calls: 4,
            max_http_response: 128 * 1024,
            max_log_bytes: 4 * 1024,
        }
    }
}

#[derive(Debug)]
pub enum Error {
    /// The module does not compile or validate.
    Module(String),
    /// The module does not fit the ABI (missing export, wrong type, unknown import).
    Abi(String),
    OutOfFuel,
    Timeout,
    /// A trap, or a resource limit (memory) the module hit.
    Trap(String),
    InputTooLarge,
    OutputTooLarge,
    /// `handle` returned a range outside the module's memory.
    BadOutput,
    /// The host side panicked; contained.
    Internal,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Module(e) => write!(f, "plugin module rejected: {e}"),
            Error::Abi(e) => write!(f, "plugin does not fit the interface: {e}"),
            Error::OutOfFuel => write!(f, "plugin used up its compute budget"),
            Error::Timeout => write!(f, "plugin took too long"),
            Error::Trap(e) => write!(f, "plugin failed: {e}"),
            Error::InputTooLarge => write!(f, "request is too large for the plugin"),
            Error::OutputTooLarge => write!(f, "plugin answer is too large"),
            Error::BadOutput => write!(f, "plugin answer points outside its memory"),
            Error::Internal => write!(f, "internal error while running the plugin"),
        }
    }
}

impl std::error::Error for Error {}

/// Owns the engine and the thread that advances its epoch clock.
pub struct Runtime {
    engine: Engine,
    limits: Limits,
    stop: Arc<AtomicBool>,
    ticker: Option<std::thread::JoinHandle<()>>,
}

impl Runtime {
    pub fn new(limits: Limits) -> Result<Self, Error> {
        let mut c = Config::new();
        c.consume_fuel(true);
        c.epoch_interruption(true);
        c.max_wasm_stack(256 * 1024);
        // Small virtual reservation: the memory cap is the reservation, bounds are checked in code.
        c.memory_reservation(limits.memory_bytes as u64);
        c.memory_guard_size(64 * 1024);
        // No memfd_create: the sandbox's call list has no use for an anonymous file.
        c.memory_init_cow(false);
        c.wasm_multi_memory(false);
        c.wasm_memory64(false);
        // Nothing the ABI needs: less compiler surface for a hostile module to reach (threads,
        // exceptions and function references are not compiled into this build at all).
        c.wasm_simd(false);
        c.wasm_relaxed_simd(false);
        c.wasm_tail_call(false);
        c.wasm_gc(false);
        let engine = Engine::new(&c).map_err(|e| Error::Module(e.to_string()))?;
        let stop = Arc::new(AtomicBool::new(false));
        let ticker = {
            let (engine, stop) = (engine.clone(), stop.clone());
            std::thread::Builder::new()
                .name("plugin-epoch".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(TICK);
                        engine.increment_epoch();
                    }
                })
                .map_err(|e| Error::Module(e.to_string()))?
        };
        Ok(Runtime {
            engine,
            limits,
            stop,
            ticker: Some(ticker),
        })
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Compiles the module of a plugin whose hash was checked by [`whinchat_plugins::scan`]. Binary
    /// modules only (the text format is not compiled in).
    pub fn load(&self, plugin: &LoadedPlugin) -> Result<Plugin, Error> {
        self.load_bytes(plugin.manifest.clone(), &plugin.module)
    }

    pub fn load_bytes(&self, manifest: Manifest, module: &[u8]) -> Result<Plugin, Error> {
        // Compiling costs about 50 us per function whatever its size (300 000 empty
        // functions took 15 s), and cannot be interrupted: refuse before it starts.
        match function_count(module) {
            Some(n) if n <= MAX_FUNCTIONS => {}
            _ => return Err(Error::Module("too many functions or not a module".into())),
        }
        let module = Module::new(&self.engine, module).map_err(|e| Error::Module(short(&e)))?;
        Ok(Plugin { manifest, module })
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.ticker.take() {
            let _ = t.join();
        }
    }
}

/// What a call may use from the host.
pub struct CallContext {
    /// The permissions the user granted (see `PermissionStore::granted`).
    pub granted: BTreeSet<Permission>,
    pub http: Arc<dyn HttpProvider>,
}

pub struct Plugin {
    manifest: Manifest,
    module: Module,
}

struct State {
    limiter: StoreLimits,
    granted: BTreeSet<Permission>,
    hosts: Vec<String>,
    http: Arc<dyn HttpProvider>,
    http_calls: u32,
    max_http_calls: u32,
    max_http_response: usize,
    max_log_bytes: usize,
    log: Vec<u8>,
}

/// The answer of a call.
#[derive(Debug)]
pub struct Output {
    pub response: Vec<u8>,
    /// What the plugin logged (lossy UTF-8, cut at the limit).
    pub log: String,
    pub fuel_used: u64,
}

impl Plugin {
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Runs one request. Never panics and never takes the host down: a trap, an endless loop,
    /// a memory bomb or a bad answer comes back as an [`Error`].
    pub fn call(&self, rt: &Runtime, request: &[u8], ctx: &CallContext) -> Result<Output, Error> {
        let l = &rt.limits;
        if request.len() > l.max_input {
            return Err(Error::InputTooLarge);
        }
        catch_unwind(AssertUnwindSafe(|| self.call_inner(rt, request, ctx)))
            .unwrap_or(Err(Error::Internal))
    }

    fn call_inner(&self, rt: &Runtime, request: &[u8], ctx: &CallContext) -> Result<Output, Error> {
        let l = &rt.limits;
        let state = State {
            limiter: StoreLimitsBuilder::new()
                .memory_size(l.memory_bytes)
                .instances(1)
                .tables(2)
                .memories(1)
                .table_elements(10_000)
                .trap_on_grow_failure(true)
                .build(),
            // A permission the manifest does not declare is never usable, whatever the store says.
            granted: ctx
                .granted
                .intersection(&self.manifest.permissions)
                .copied()
                .collect(),
            hosts: self.manifest.hosts.clone(),
            http: ctx.http.clone(),
            http_calls: 0,
            max_http_calls: l.max_http_calls,
            max_http_response: l.max_http_response,
            max_log_bytes: l.max_log_bytes,
            log: Vec::new(),
        };
        let mut store = Store::new(&rt.engine, state);
        store.limiter(|s| &mut s.limiter);
        store
            .set_fuel(l.fuel)
            .map_err(|e| Error::Module(short(&e)))?;
        let ticks = (l.timeout.as_millis() / TICK.as_millis()).max(1) as u64 + 1;
        store.set_epoch_deadline(ticks);
        store.epoch_deadline_trap();

        let mut linker = Linker::<State>::new(&rt.engine);
        link_host_api(&mut linker).map_err(|e| Error::Module(short(&e)))?;
        let instance = linker
            .instantiate(&mut store, &self.module)
            .map_err(|e| classify(&e, true))?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| Error::Abi("no exported memory".into()))?;
        let alloc: TypedFunc<i32, i32> = instance
            .get_typed_func(&mut store, "alloc")
            .map_err(|_| Error::Abi("no export alloc(i32) -> i32".into()))?;
        let handle: TypedFunc<(i32, i32), i64> = instance
            .get_typed_func(&mut store, "handle")
            .map_err(|_| Error::Abi("no export handle(i32, i32) -> i64".into()))?;

        let req_len = request.len() as i32;
        let ptr = alloc
            .call(&mut store, req_len)
            .map_err(|e| classify(&e, false))?;
        memory
            .write(&mut store, ptr as u32 as usize, request)
            .map_err(|_| Error::Abi("alloc returned a range outside the memory".into()))?;
        let packed = handle
            .call(&mut store, (ptr, req_len))
            .map_err(|e| classify(&e, false))? as u64;
        let (out_ptr, out_len) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
        if out_len > l.max_output {
            return Err(Error::OutputTooLarge);
        }
        let data = memory.data(&store);
        let response = out_ptr
            .checked_add(out_len)
            .and_then(|end| data.get(out_ptr..end))
            .ok_or(Error::BadOutput)?
            .to_vec();
        let fuel_used = l.fuel.saturating_sub(store.get_fuel().unwrap_or(0));
        let log = String::from_utf8_lossy(&store.data().log).into_owned();
        Ok(Output {
            response,
            log,
            fuel_used,
        })
    }
}

/// Most functions a module may define (a Rust plugin with a JSON parser has a few thousand).
const MAX_FUNCTIONS: u32 = 10_000;

/// The number of functions the module's function section declares (0 when it has none).
/// `None` when the section headers do not parse as a binary module.
fn function_count(wasm: &[u8]) -> Option<u32> {
    fn leb(b: &[u8], at: &mut usize) -> Option<u32> {
        let (mut v, mut shift) = (0u64, 0);
        loop {
            let byte = *b.get(*at)?;
            *at += 1;
            v |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return u32::try_from(v).ok();
            }
            shift += 7;
            if shift >= 35 {
                return None;
            }
        }
    }
    if wasm.get(..8)? != b"\0asm\x01\0\0\0" {
        return None;
    }
    let mut at = 8;
    while at < wasm.len() {
        let id = wasm[at];
        at += 1;
        let size = leb(wasm, &mut at)? as usize;
        let end = at.checked_add(size).filter(|e| *e <= wasm.len())?;
        if id == 3 {
            return leb(&wasm[..end], &mut at);
        }
        at = end;
    }
    Some(0)
}

fn short(e: &wasmtime::Error) -> String {
    let s = format!("{e:#}");
    s.chars().take(200).collect()
}

fn classify(e: &wasmtime::Error, instantiating: bool) -> Error {
    match e.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => Error::OutOfFuel,
        Some(Trap::Interrupt) => Error::Timeout,
        Some(t) => Error::Trap(t.to_string()),
        None if instantiating => {
            let s = short(e);
            if s.contains("unknown import") || s.contains("incompatible import") {
                Error::Abi(s)
            } else {
                Error::Trap(s)
            }
        }
        None => Error::Trap(short(e)),
    }
}

fn link_host_api(linker: &mut Linker<State>) -> wasmtime::Result<()> {
    linker.func_wrap(
        "whinchat",
        "log",
        |mut c: Caller<'_, State>, ptr: i32, len: i32| {
            if !c.data().granted.contains(&Permission::Log) {
                return;
            }
            let room = c.data().max_log_bytes.saturating_sub(c.data().log.len());
            let take = (len.max(0) as usize).min(room);
            if let Some(bytes) = read_mem(&mut c, ptr, take) {
                c.data_mut().log.extend_from_slice(&bytes);
            }
        },
    )?;
    linker.func_wrap(
        "whinchat",
        "http_get",
        |mut c: Caller<'_, State>, url_ptr: i32, url_len: i32, out_ptr: i32, out_cap: i32| -> i32 {
            http_get(&mut c, url_ptr, url_len, out_ptr, out_cap)
        },
    )?;
    Ok(())
}

fn memory_of(c: &mut Caller<'_, State>) -> Option<Memory> {
    match c.get_export("memory") {
        Some(Extern::Memory(m)) => Some(m),
        _ => None,
    }
}

/// Copies `len` bytes at `ptr` out of the plugin's memory, if the range lies inside it.
fn read_mem(c: &mut Caller<'_, State>, ptr: i32, len: usize) -> Option<Vec<u8>> {
    let mem = memory_of(c)?;
    let start = ptr as u32 as usize;
    mem.data(&*c)
        .get(start..start.checked_add(len)?)
        .map(<[u8]>::to_vec)
}

fn http_get(
    c: &mut Caller<'_, State>,
    url_ptr: i32,
    url_len: i32,
    out_ptr: i32,
    out_cap: i32,
) -> i32 {
    if !c.data().granted.contains(&Permission::HttpGet) {
        return ERR_DENIED;
    }
    if c.data().http_calls >= c.data().max_http_calls {
        return ERR_LIMIT;
    }
    c.data_mut().http_calls += 1;
    let (Ok(url_len), Ok(out_cap)) = (usize::try_from(url_len), usize::try_from(out_cap)) else {
        return ERR_MEMORY;
    };
    if url_len > MAX_URL_BYTES {
        return ERR_URL;
    }
    let Some(raw) = read_mem(c, url_ptr, url_len) else {
        return ERR_MEMORY;
    };
    let url = match check_url(&raw, &c.data().hosts) {
        Ok(u) => u,
        Err(code) => return code,
    };
    let max = out_cap.min(c.data().max_http_response);
    let Ok(body) = c.data().http.clone().get(&url, max) else {
        return ERR_PROVIDER;
    };
    if body.len() > max {
        return ERR_TOO_LARGE;
    }
    let Some(mem) = memory_of(c) else {
        return ERR_MEMORY;
    };
    if mem.write(&mut *c, out_ptr as u32 as usize, &body).is_err() {
        return ERR_MEMORY;
    }
    body.len() as i32
}
