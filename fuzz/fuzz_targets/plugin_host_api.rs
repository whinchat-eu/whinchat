#![no_main]
//! The host API a plugin calls: the URL check, and `http_get` itself with attacker chosen
//! pointers, lengths and counts (a probe module forwards the request bytes to the import) and
//! an attacker chosen provider answer. Nothing may panic, and the probe's answer is a code.
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use whinchat_plugin_host::runtime::{CallContext, Limits, Plugin, Runtime};
use whinchat_plugins::{Manifest, MockHttp, Permission};

const HOSTS: [&str; 1] = ["gifs.example.invalid"];

struct World {
    rt: Runtime,
    plugin: Plugin,
}

fn world() -> &'static World {
    static W: OnceLock<World> = OnceLock::new();
    W.get_or_init(|| {
        // Header of the request: url_ptr, url_len, out_ptr, out_cap, n (i32 LE each).
        let wasm = wat::parse_str(
            r#"(module
  (import "whinchat" "http_get" (func $http (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 2)
  (func (export "alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "handle") (param $ptr i32) (param $len i32) (result i64) (local $i i32) (local $rc i32)
    (local.set $i (i32.load offset=16 (local.get $ptr)))
    (loop $again
      (local.set $rc (call $http
        (i32.load offset=0 (local.get $ptr)) (i32.load offset=4 (local.get $ptr))
        (i32.load offset=8 (local.get $ptr)) (i32.load offset=12 (local.get $ptr))))
      (local.set $i (i32.sub (local.get $i) (i32.const 1)))
      (br_if $again (i32.gt_s (local.get $i) (i32.const 0))))
    (i32.store (i32.const 512) (local.get $rc))
    (i64.const 0x0000020000000004)))"#,
        )
        .unwrap();
        let rt = Runtime::new(Limits { fuel: 200_000, ..Limits::default() }).unwrap();
        let manifest = Manifest {
            name: "probe".into(),
            version: "1".into(),
            description: String::new(),
            module: "probe.wasm".into(),
            sha256: [0; 32],
            permissions: [Permission::HttpGet].into(),
            hosts: HOSTS.iter().map(ToString::to_string).collect(),
        };
        let plugin = rt.load_bytes(manifest, &wasm).unwrap();
        World { rt, plugin }
    })
}

fuzz_target!(|data: &[u8]| {
    let hosts: Vec<String> = HOSTS.iter().map(ToString::to_string).collect();
    let _ = whinchat_plugins::host::check_url(data, &hosts);
    // First byte: where the request ends and the provider answer begins.
    let Some((&cut, rest)) = data.split_first() else { return };
    let cut = (cut as usize).min(rest.len());
    let (request, answer) = rest.split_at(cut);
    let answer = answer.to_vec();
    let w = world();
    let ctx = CallContext {
        granted: [Permission::HttpGet].into(),
        http: MockHttp::provider(move |_| Ok(answer.clone())),
    };
    if let Ok(out) = w.plugin.call(&w.rt, request, &ctx) {
        assert_eq!(out.response.len(), 4);
    }
});
