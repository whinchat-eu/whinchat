//! A hostile plugin tries everything it can; every attempt must fail cleanly and leave the
//! host usable. Modules are hand-written text-format files, built in memory (no wasm target
//! needed).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use whinchat_plugin_host::runtime::{CallContext, Error, Limits, Plugin, Runtime};
use whinchat_plugins::host::{
    ERR_DENIED, ERR_LIMIT, ERR_MEMORY, ERR_PROVIDER, ERR_TOO_LARGE, ERR_URL,
};
use whinchat_plugins::{HttpError, Manifest, MockHttp, NoNetwork, Permission};

const HOST: &str = "gifs.example.invalid";

/// `alloc` is a bump allocator from 1024; `handle` is given by the test.
fn module(memory_pages: u32, handle_body: &str, extra: &str) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
  {extra}
  (memory (export "memory") {memory_pages})
  (global $p (mut i32) (i32.const 1024))
  (func (export "alloc") (param $n i32) (result i32) (local $r i32)
    (local.set $r (global.get $p))
    (global.set $p (i32.add (global.get $p) (local.get $n)))
    (local.get $r))
  (func (export "handle") (param $ptr i32) (param $len i32) (result i64) {handle_body}))"#
    ))
    .unwrap()
}

fn manifest(perms: &[Permission]) -> Manifest {
    Manifest {
        name: "hostile".into(),
        version: "1".into(),
        description: String::new(),
        module: "hostile.wasm".into(),
        sha256: [0; 32],
        permissions: perms.iter().copied().collect(),
        hosts: if perms.contains(&Permission::HttpGet) {
            vec![HOST.into()]
        } else {
            vec![]
        },
    }
}

fn ctx(granted: &[Permission]) -> CallContext {
    CallContext {
        granted: granted.iter().copied().collect::<BTreeSet<_>>(),
        http: MockHttp::provider(|u| Ok(format!("body of {}", u.path()).into_bytes())),
    }
}

fn limits() -> Limits {
    Limits {
        timeout: Duration::from_millis(300),
        ..Limits::default()
    }
}

fn load(rt: &Runtime, perms: &[Permission], wasm: &[u8]) -> Plugin {
    rt.load_bytes(manifest(perms), wasm).unwrap()
}

const ECHO: &str = "(i64.or (i64.shl (i64.extend_i32_u (local.get $ptr)) (i64.const 32)) (i64.extend_i32_u (local.get $len)))";

#[test]
fn echo_works_and_instances_do_not_share_state() {
    let rt = Runtime::new(limits()).unwrap();
    let p = load(&rt, &[], &module(1, ECHO, ""));
    for _ in 0..3 {
        let out = p.call(&rt, b"hello", &ctx(&[])).unwrap();
        assert_eq!(out.response, b"hello");
        assert!(out.fuel_used > 0);
    }
}

#[test]
fn endless_loop_runs_out_of_fuel() {
    let rt = Runtime::new(Limits {
        fuel: 1_000_000,
        timeout: Duration::from_secs(30),
        ..Limits::default()
    })
    .unwrap();
    let p = load(&rt, &[], &module(1, "(loop $l (br $l)) (i64.const 0)", ""));
    let t = Instant::now();
    assert!(matches!(p.call(&rt, b"", &ctx(&[])), Err(Error::OutOfFuel)));
    assert!(t.elapsed() < Duration::from_secs(10));
    // The host is fine afterwards.
    assert!(
        load(&rt, &[], &module(1, ECHO, ""))
            .call(&rt, b"x", &ctx(&[]))
            .is_ok()
    );
}

#[test]
fn endless_loop_hits_the_time_limit_even_with_plenty_of_fuel() {
    let rt = Runtime::new(Limits {
        fuel: u64::MAX / 2,
        timeout: Duration::from_millis(100),
        ..Limits::default()
    })
    .unwrap();
    let p = load(&rt, &[], &module(1, "(loop $l (br $l)) (i64.const 0)", ""));
    let t = Instant::now();
    assert!(matches!(p.call(&rt, b"", &ctx(&[])), Err(Error::Timeout)));
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
}

#[test]
fn memory_bombs_fail() {
    let rt = Runtime::new(limits()).unwrap();
    // Grows by 1 GiB per step, in a loop.
    let grow = "(loop $l (drop (memory.grow (i32.const 16384))) (br $l)) (i64.const 0)";
    assert!(p_err(&rt, &module(1, grow, "")));
    // Declares more memory than the cap.
    assert!(p_err(&rt, &module(2000, ECHO, "")));
    // Declares an enormous table.
    let table = module(1, ECHO, r"(table 100000000 funcref)");
    assert!(p_err(&rt, &table));
    // Recursion without end.
    let rec = module(1, "(call $f) (i64.const 0)", "(func $f (call $f))");
    assert!(p_err(&rt, &rec));
    assert!(
        load(&rt, &[], &module(1, ECHO, ""))
            .call(&rt, b"x", &ctx(&[]))
            .is_ok()
    );
}

/// The module fails with a trap (a resource limit or a stack overflow), at load or at the call.
fn p_err(rt: &Runtime, wasm: &[u8]) -> bool {
    match rt.load_bytes(manifest(&[]), wasm) {
        Err(e) => matches!(e, Error::Module(_) | Error::Trap(_)),
        Ok(p) => matches!(p.call(rt, b"", &ctx(&[])), Err(Error::Trap(_))),
    }
}

#[test]
fn traps_are_contained() {
    let rt = Runtime::new(limits()).unwrap();
    for body in [
        "unreachable",
        "(i64.div_s (i64.const 1) (i64.const 0))",
        "(i64.load (i32.const 100000000))",
    ] {
        let p = load(&rt, &[], &module(1, body, ""));
        assert!(
            matches!(p.call(&rt, b"", &ctx(&[])), Err(Error::Trap(_))),
            "{body}"
        );
    }
}

#[test]
fn oversized_and_bad_output_is_refused() {
    let rt = Runtime::new(limits()).unwrap();
    // 1 MB answer: far above max_output.
    let p = load(&rt, &[], &module(20, "(i64.const 1000000)", ""));
    assert!(matches!(
        p.call(&rt, b"", &ctx(&[])),
        Err(Error::OutputTooLarge)
    ));
    // Pointer and length outside the memory.
    let p = load(&rt, &[], &module(1, "(i64.const 0xfffffff000000064)", ""));
    assert!(matches!(p.call(&rt, b"", &ctx(&[])), Err(Error::BadOutput)));
    // Length that wraps around when added to the pointer.
    let p = load(&rt, &[], &module(1, "(i64.const 0x00000010ffffffff)", ""));
    assert!(matches!(
        p.call(&rt, b"", &ctx(&[])),
        Err(Error::OutputTooLarge | Error::BadOutput)
    ));
    // Too large a request is refused before the plugin sees it.
    let p = load(&rt, &[], &module(1, ECHO, ""));
    assert!(matches!(
        p.call(&rt, &vec![0; rt.limits().max_input + 1], &ctx(&[])),
        Err(Error::InputTooLarge)
    ));
}

#[test]
fn file_and_network_imports_do_not_link() {
    let rt = Runtime::new(limits()).unwrap();
    for import in [
        r#"(import "wasi_snapshot_preview1" "path_open" (func (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))"#,
        r#"(import "wasi_snapshot_preview1" "sock_accept" (func (param i32 i32 i32) (result i32)))"#,
        r#"(import "wasi_snapshot_preview1" "fd_write" (func (param i32 i32 i32 i32) (result i32)))"#,
        r#"(import "wasi_snapshot_preview1" "clock_time_get" (func (param i32 i64 i32) (result i32)))"#,
        r#"(import "env" "open" (func (param i32) (result i32)))"#,
        r#"(import "whinchat" "read_file" (func (param i32) (result i32)))"#,
        // Right name, wrong signature.
        r#"(import "whinchat" "http_get" (func (param i64) (result i32)))"#,
    ] {
        let p = load(&rt, &[Permission::HttpGet], &module(1, ECHO, import));
        assert!(
            matches!(
                p.call(&rt, b"", &ctx(&[Permission::HttpGet])),
                Err(Error::Abi(_))
            ),
            "{import}"
        );
    }
}

#[test]
fn modules_that_are_not_binary_wasm_are_rejected() {
    let rt = Runtime::new(limits()).unwrap();
    for bytes in [
        &b""[..],
        b"\0asm",
        b"\0asm\x01\0\0\0\xff\xff",
        b"(module)",
        b"not wasm at all",
    ] {
        assert!(matches!(
            rt.load_bytes(manifest(&[]), bytes),
            Err(Error::Module(_))
        ));
    }
    // Missing exports.
    let no_handle = wat::parse_str(r#"(module (memory (export "memory") 1))"#).unwrap();
    let p = load(&rt, &[], &no_handle);
    assert!(matches!(p.call(&rt, b"", &ctx(&[])), Err(Error::Abi(_))));
}

/// Calls `http_get` as asked by the request: header = `url_ptr`, `url_len`, `out_ptr`, `out_cap`, `n`
/// (i32 LE each), then the URL at offset 20 of the request (= 1044 for the first call). The
/// last return code is the answer; the body (if any) is not returned.
fn probe() -> Vec<u8> {
    module(
        2,
        r"(local $i i32) (local $rc i32)
    (local.set $i (i32.load offset=16 (local.get $ptr)))
    (loop $again
      (local.set $rc (call $http
        (i32.load offset=0 (local.get $ptr)) (i32.load offset=4 (local.get $ptr))
        (i32.load offset=8 (local.get $ptr)) (i32.load offset=12 (local.get $ptr))))
      (local.set $i (i32.sub (local.get $i) (i32.const 1)))
      (br_if $again (i32.gt_s (local.get $i) (i32.const 0))))
    (i32.store (i32.const 512) (local.get $rc))
    (i64.const 0x0000020000000004)",
        r#"(import "whinchat" "http_get" (func $http (param i32 i32 i32 i32) (result i32)))"#,
    )
}

fn probe_request(url: &str, out_ptr: i32, out_cap: i32, n: i32) -> Vec<u8> {
    let mut r = Vec::new();
    for v in [1044, url.len() as i32, out_ptr, out_cap, n] {
        r.extend_from_slice(&v.to_le_bytes());
    }
    r.extend_from_slice(url.as_bytes());
    r
}

fn code(p: &Plugin, rt: &Runtime, req: &[u8], c: &CallContext) -> i32 {
    i32::from_le_bytes(p.call(rt, req, c).unwrap().response.try_into().unwrap())
}

#[test]
fn http_get_needs_permission_allowlist_and_respects_limits() {
    let rt = Runtime::new(limits()).unwrap();
    let both = [Permission::HttpGet];
    let p = load(&rt, &both, &probe());
    let url = format!("https://{HOST}/v1/search");
    let ok = probe_request(&url, 4096, 1000, 1);
    // Allowed: the length of "body of /v1/search".
    assert_eq!(code(&p, &rt, &ok, &ctx(&both)), 18);
    // Not granted (default): denied.
    assert_eq!(code(&p, &rt, &ok, &ctx(&[])), ERR_DENIED);
    // Granted by the store but not declared in the manifest: still denied.
    let undeclared = load(&rt, &[], &probe());
    assert_eq!(code(&undeclared, &rt, &ok, &ctx(&both)), ERR_DENIED);
    // Not on the allowlist, wrong scheme, wrong port, IP literal, credentials.
    for bad in [
        "https://evil.example.invalid/x",
        "http://gifs.example.invalid/x",
        "https://gifs.example.invalid:8443/x",
        "https://127.0.0.1/x",
        "https://user:pw@gifs.example.invalid/x",
        "file:///etc/passwd",
    ] {
        assert_eq!(
            code(&p, &rt, &probe_request(bad, 4096, 1000, 1), &ctx(&both)),
            ERR_URL,
            "{bad}"
        );
    }
    // Pointers outside the memory.
    assert_eq!(
        code(&p, &rt, &probe_request(&url, 1 << 20, 1000, 1), &ctx(&both)),
        ERR_MEMORY
    );
    assert_eq!(
        code(&p, &rt, &probe_request(&url, -16, 1000, 1), &ctx(&both)),
        ERR_MEMORY
    );
    assert_eq!(
        code(&p, &rt, &probe_request(&url, 4096, -1, 1), &ctx(&both)),
        ERR_MEMORY
    );
    let mut oob = probe_request(&url, 4096, 1000, 1);
    oob[0..4].copy_from_slice(&(-8_i32).to_le_bytes()); // url_ptr near the end of the 32-bit space
    assert_eq!(code(&p, &rt, &oob, &ctx(&both)), ERR_MEMORY);
    // Response larger than the buffer the plugin offers.
    assert_eq!(
        code(&p, &rt, &probe_request(&url, 4096, 5, 1), &ctx(&both)),
        ERR_TOO_LARGE
    );
    // Too many calls in one run.
    assert_eq!(code(&p, &rt, &ok, &ctx(&both)), 18);
    assert_eq!(
        code(&p, &rt, &probe_request(&url, 4096, 1000, 10), &ctx(&both)),
        ERR_LIMIT
    );
}

#[test]
fn a_failing_or_panicking_provider_does_not_hurt_the_host() {
    let rt = Runtime::new(limits()).unwrap();
    let both = [Permission::HttpGet];
    let p = load(&rt, &both, &probe());
    let req = probe_request(&format!("https://{HOST}/x"), 4096, 1000, 1);
    let failing = CallContext {
        granted: both.into_iter().collect(),
        http: MockHttp::provider(|_| Err(HttpError::Failed("down".into()))),
    };
    assert_eq!(code(&p, &rt, &req, &failing), ERR_PROVIDER);
    let no_net = CallContext {
        granted: both.into_iter().collect(),
        http: Arc::new(NoNetwork),
    };
    assert_eq!(code(&p, &rt, &req, &no_net), ERR_PROVIDER);
    let calls = Arc::new(AtomicU32::new(0));
    let c2 = calls.clone();
    let panicking = CallContext {
        granted: both.into_iter().collect(),
        http: MockHttp::provider(move |_| {
            c2.fetch_add(1, Ordering::SeqCst);
            panic!("provider bug")
        }),
    };
    assert!(matches!(
        p.call(&rt, &req, &panicking),
        Err(Error::Internal)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(code(&p, &rt, &req, &ctx(&both)), 10);
}

#[test]
fn log_is_permissioned_and_bounded() {
    let rt = Runtime::new(Limits {
        max_log_bytes: 8,
        ..limits()
    })
    .unwrap();
    let body = r"(call $log (local.get $ptr) (local.get $len)) (call $log (local.get $ptr) (local.get $len)) (i64.const 0)";
    let wasm = module(
        1,
        body,
        r#"(import "whinchat" "log" (func $log (param i32 i32)))"#,
    );
    let p = load(&rt, &[Permission::Log], &wasm);
    assert_eq!(
        p.call(&rt, b"hello world", &ctx(&[Permission::Log]))
            .unwrap()
            .log,
        "hello wo"
    );
    assert_eq!(p.call(&rt, b"hello world", &ctx(&[])).unwrap().log, "");
    let undeclared = load(&rt, &[], &wasm);
    assert_eq!(
        undeclared
            .call(&rt, b"hello", &ctx(&[Permission::Log]))
            .unwrap()
            .log,
        ""
    );
    // A pointer outside the memory logs nothing and does not trap.
    let oob = module(
        1,
        r"(call $log (i32.const -1) (i32.const 100)) (i64.const 0)",
        r#"(import "whinchat" "log" (func $log (param i32 i32)))"#,
    );
    assert_eq!(
        load(&rt, &[Permission::Log], &oob)
            .call(&rt, b"", &ctx(&[Permission::Log]))
            .unwrap()
            .log,
        ""
    );
}

#[test]
fn a_module_with_a_flood_of_functions_is_refused_before_it_compiles() {
    let rt = Runtime::new(limits()).unwrap();
    // 300 000 empty functions took 15 s to compile on a release build.
    let mut wat = String::from(r#"(module (memory (export "memory") 1)"#);
    wat.push_str(&"(func)".repeat(300_000));
    wat.push(')');
    let wasm = wat::parse_str(wat).unwrap();
    let t = Instant::now();
    assert!(matches!(
        rt.load_bytes(manifest(&[]), &wasm),
        Err(Error::Module(_))
    ));
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    // A module with a normal number of functions still loads.
    let mut wat = String::from(r#"(module (memory (export "memory") 1)"#);
    wat.push_str(&"(func)".repeat(5_000));
    wat.push(')');
    let wasm = wat::parse_str(wat).unwrap();
    assert!(rt.load_bytes(manifest(&[]), &wasm).is_ok());
}

#[test]
fn simd_and_other_unneeded_proposals_are_off() {
    let rt = Runtime::new(limits()).unwrap();
    let simd = wat::parse_str(
        r"(module (func (result i32) (i32x4.extract_lane 0 (v128.const i32x4 1 2 3 4))))",
    )
    .unwrap();
    assert!(matches!(
        rt.load_bytes(manifest(&[]), &simd),
        Err(Error::Module(_))
    ));
    let tail = wat::parse_str("(module (func $f (return_call $f)))").unwrap();
    assert!(matches!(
        rt.load_bytes(manifest(&[]), &tail),
        Err(Error::Module(_))
    ));
    let shared = wat::parse_str("(module (memory 1 1 shared))").unwrap();
    assert!(matches!(
        rt.load_bytes(manifest(&[]), &shared),
        Err(Error::Module(_))
    ));
}
