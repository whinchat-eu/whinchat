//! Sample plugin for the Whinchat plugin interface (API version 1): GIF search.
//!
//! It asks the host to fetch `https://gifs.example.invalid/v1/search?q=<query>` (a MOCK
//! provider; the host answers it in tests, there is no such service) and hands the answer
//! back. The host validates the answer, so the plugin does not parse it.
#![no_std]

use core::cell::UnsafeCell;
use core::panic::PanicInfo;

#[link(wasm_import_module = "whinchat")]
unsafe extern "C" {
    fn http_get(url_ptr: i32, url_len: i32, out_ptr: i32, out_cap: i32) -> i32;
    fn log(ptr: i32, len: i32);
}

const HEAP_SIZE: usize = 64 * 1024;
const BASE: &[u8] = b"https://gifs.example.invalid/v1/search?q=";

struct Heap(UnsafeCell<[u8; HEAP_SIZE]>);
// The module is single threaded.
unsafe impl Sync for Heap {}
static HEAP: Heap = Heap(UnsafeCell::new([0; HEAP_SIZE]));
static NEXT: Heap2 = Heap2(UnsafeCell::new(0));
struct Heap2(UnsafeCell<usize>);
unsafe impl Sync for Heap2 {}

/// Bump allocator over a static buffer; one instance serves one call.
#[unsafe(no_mangle)]
pub extern "C" fn alloc(size: i32) -> i32 {
    let size = size.max(0) as usize;
    let next = unsafe { &mut *NEXT.0.get() };
    let start = (*next + 7) & !7;
    if start + size > HEAP_SIZE {
        return 0;
    }
    *next = start + size;
    unsafe { (HEAP.0.get() as *mut u8).add(start) as i32 }
}

fn pack(ptr: *const u8, len: usize) -> i64 {
    ((ptr as i64) << 32) | len as i64
}

fn error(msg: &'static [u8]) -> i64 {
    pack(msg.as_ptr(), msg.len())
}

/// Request: `{"op":"search","query":"..."}`. Answer: the provider's JSON, or `{"error":"..."}`.
#[unsafe(no_mangle)]
pub extern "C" fn handle(ptr: i32, len: i32) -> i64 {
    let req = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
    const KEY: &[u8] = b"\"query\":\"";
    let Some(at) = req.windows(KEY.len()).position(|w| w == KEY) else {
        return error(b"{\"error\":\"no query\"}");
    };
    let rest = &req[at + KEY.len()..];
    let Some(end) = rest.iter().position(|&b| b == b'"') else {
        return error(b"{\"error\":\"no query\"}");
    };
    let query = &rest[..end];
    if query.contains(&b'\\') {
        return error(b"{\"error\":\"unsupported escape\"}");
    }
    // URL = BASE + percent-encoded query (3 bytes per input byte at most).
    let url_ptr = alloc((BASE.len() + 3 * query.len()) as i32) as *mut u8;
    if url_ptr.is_null() {
        return error(b"{\"error\":\"out of memory\"}");
    }
    let mut n = 0;
    let mut put = |b: u8| {
        unsafe { *url_ptr.add(n) = b };
        n += 1;
    };
    BASE.iter().for_each(|&b| put(b));
    for &b in query {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            put(b);
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            put(b'%');
            put(HEX[(b >> 4) as usize]);
            put(HEX[(b & 15) as usize]);
        }
    }
    let cap = 32 * 1024;
    let out = alloc(cap);
    if out == 0 {
        return error(b"{\"error\":\"out of memory\"}");
    }
    let rc = unsafe { http_get(url_ptr as i32, n as i32, out, cap) };
    if rc < 0 {
        let msg: &'static [u8] = match rc {
            -1 => b"{\"error\":\"permission net.http_get not granted\"}",
            -2 => b"{\"error\":\"url not allowed\"}",
            _ => b"{\"error\":\"request failed\"}",
        };
        unsafe { log(msg.as_ptr() as i32, msg.len() as i32) };
        return error(msg);
    }
    pack(out as *const u8, rc as usize)
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
