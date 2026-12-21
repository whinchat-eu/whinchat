# Plugins (EXPERIMENTAL, off by default)

> **Experimental.** The plugin interface can change or go away between versions
> (API version 1 today), it is switched **off** by default, and nothing in the
> application loads a plugin until the user switches it on. Treat a plugin like any
> program you install: the sandbox below makes a bad plugin hard to exploit, not
> harmless to trust.

The crates are `whinchat-plugins` (manifest, permissions, URL rules, answer checks; no
WebAssembly engine) and `whinchat-plugin-host` (the engine and the sandboxed process). A plugin is a WebAssembly core module that runs inside
[wasmtime](https://wasmtime.dev) with **no** file access, **no** network access, no clock
and no environment. The only things it can do beyond computing are the two functions of the
host API below, and every one of them is checked against a permission the user granted to
that plugin (default: nothing) and against hard limits.

## Where plugins come from

Only from the user's own plugin folder, never from the network. There is no download,
install or update code. Layout:

```
<plugin folder>/<name>/manifest.json
<plugin folder>/<name>/<module>.wasm
```

The folder name must equal the manifest's `name`. A module over 4 MiB or a manifest over
16 KiB is refused. At most 64 plugin folders are read.

Files are opened without a race (`whinchat_plugins::safefs`): the plugin folder is opened once
(`O_DIRECTORY | O_NOFOLLOW`), every folder and file below it is opened relative to that
descriptor (`openat`) with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`, and the **opened
descriptor** is checked with `fstat` and read; no path is opened twice. A symbolic link, FIFO,
device, socket or folder (also one swapped in after the folder was listed) is refused with a
clear message and never blocks. A file must also be owned by you, have exactly one hard link
and not be writable by group or others (`chmod go-w`; with a user-private-group umask of 002
new files need this once); the plugin folder and the plugin folders in it need the same.
`settings.json` and `permissions.json` are read the same way. The plugin folder itself must
not be a symbolic link (point the setting at the real folder).

### Manifest

```json
{
  "name": "gif-search-mock",
  "version": "0.1.0",
  "api_version": 1,
  "module": "gif_search_mock.wasm",
  "sha256": "<64 hex digits: SHA-256 of the module file>",
  "description": "EXPERIMENTAL sample: GIF search against a mock provider",
  "permissions": ["net.http_get", "log"],
  "hosts": ["gifs.example.invalid"]
}
```

Unknown fields are an error (`deny_unknown_fields`). `name`: `[a-z0-9][a-z0-9_-]{0,39}`.
`api_version` must be 1. `module`: a plain file name ending in `.wasm`. The SHA-256 is
compared with the bytes that are then compiled, so what was checked is what runs.
`permissions` may name `log` and `net.http_get` (duplicates and unknown names are an error).
`hosts` lists the DNS names `http_get` may reach; it is required with `net.http_get` and
refused without it (lower-case names, at least two labels, no IP literals, no ports).

## Permissions: the prompt model

* The manifest **declares**; it never grants.
* The **user** grants or revokes each permission per plugin
  (`PluginManager::grant` / `revoke`; the UI shows the declared permissions and the
  hosts and asks). The default is **denied**. A plugin must also be switched on
  (`set_plugin_enabled`, bound to the module hash too); one that is not gets no permission
  at a call.
* The decision is stored in `permissions.json` (mode 0600, replaced atomically) and is
  **bound to the module's SHA-256 and to the manifest's `hosts`**: a plugin whose module or
  host list changed starts again with nothing granted (a file written before the host list
  was recorded grants nothing to a plugin that has hosts). A damaged file means nothing granted.
* A grant for a permission the manifest does not declare is refused when made, ignored
  when read from the file, and ignored again at call time.
* A revoke takes effect on the next call (each call reads the current decisions).

## Module ABI (version 1)

Exports: `memory`, `alloc(size: i32) -> i32`, `handle(ptr: i32, len: i32) -> i64`. The host
calls `alloc`, writes the request (JSON) there, calls `handle`; the result is
`(ptr << 32) | len` of the answer in the module's memory. Each call gets a fresh
instance, so no state survives between calls.

Imports, all in the module `whinchat`; any other import (WASI included) makes the module
fail to instantiate:

| Import | Needs | Behaviour |
| --- | --- | --- |
| `log(ptr, len)` | `log` | Appends to a log buffer of at most 4 KiB per call, returned to the host. Not written to any file by the crate. |
| `http_get(url_ptr, url_len, out_ptr, out_cap) -> i32` | `net.http_get` | HTTPS GET through the host's `HttpProvider`. Returns the body length, or a negative code: `-1` denied, `-2` URL not allowed, `-3` call limit, `-4` provider failed, `-5` too large, `-6` bad pointer or length. |

`http_get` allows only: scheme `https`, no user name or password, port 443, a DNS name
(never an IP literal) that equals one of the manifest's `hosts`, at most 2048 bytes.
At most 4 calls per run, and a response of at most 128 KiB. In the plugin process the `HttpProvider` is the pipe to the interface (see "The plugin
process and the broker"); `NoNetwork` and `MockHttp` remain for the in-process tests. The
interface's fetch must use TLS 1.2 or newer with the system trust store, must **not follow
redirects**, and carries its own connect and read timeouts.

## Limits (`Limits`, defaults)

| Limit | Default | What happens |
| --- | --- | --- |
| Fuel (about one unit per instruction) | 50 000 000 | trap, `Error::OutOfFuel` |
| Wall-clock time (epoch interrupt, 10 ms ticks) | 2 s | trap, `Error::Timeout` |
| Linear memory, tables | 16 MiB, 10 000 elements | the grow traps, `Error::Trap` |
| Functions per module | 10 000 | `Error::Module`, before compiling |
| Stack | 256 KiB | trap |
| Request / answer size | 16 KiB / 64 KiB | `InputTooLarge` / `OutputTooLarge` |
| `http_get` calls / response size | 4 / 128 KiB | `-3` / `-5` |
| Log per call | 4 KiB | cut |

A trap, a Rust panic on the host side of a call and a bad answer come back as an `Error`;
the runtime and the next call are not affected (tests: `tests/security.rs`).

## The GIF-search sample

`plugins/gif-search-mock` is a `no_std` Rust crate (about 1.5 KB of wasm). It builds a URL
for a **mock** provider (`https://gifs.example.invalid/...`, which does not exist) from the
search text and returns what `http_get` gives back. The host validates the answer
(`gif::parse_response`: at most 20 hits, titles without control characters, `https` URLs
without credentials, unknown fields refused) because plugin output is untrusted. Show titles
as plain text.

```sh
rustup target add wasm32-unknown-unknown      # once, user area
scripts/build-plugins.sh [out dir]            # default: plugins/dist
```

`cargo test --workspace` does **not** need the target: `tests/gif_example.rs` reads the
built plugin from `plugins/dist` (or `$WHINCHAT_PLUGIN_DIST`) and says `SKIPPED` on stderr
when it is not there. All hostile-plugin tests use hand-written `.wat` modules and always
run.

## Using it from an application

```rust
let mut m = PluginManager::open(&plugin_dir, &state_dir, provider);   // off by default
m.set_enabled(true)?;          // the user's choice; nothing is read from disk before this
for p in m.plugins() { /* show name, declared permissions, hosts, granted */ }
m.grant("gif-search-mock", Permission::HttpGet)?;   // after the user said yes
let hits = m.search_gifs("gif-search-mock", "cat")?;
```

The application does not link wasmtime. It uses `whinchat-plugins` (manifest, permissions,
URL rules, answer checks) and talks to `whinchat-plugin-host`, the process that does:

```rust
let mut m = PluginManager::open(&plugin_dir, &state_dir);   // off by default
m.set_enabled(true)?;          // the user's choice; nothing is read from disk before this
m.set_plugin_enabled("gif-search-mock", true)?;             // per plugin, bound to the module hash
for p in m.plugins() { /* show name, declared permissions, hosts, granted, enabled */ }
m.grant("gif-search-mock", Permission::HttpGet)?;           // after the user said yes
// one process per plugin, supervised, with the broker answering http_get:
let process = PluginProcess::new(PluginProcess::default_exe().unwrap());
let out = process.call(&spec, &granted, &request, &broker).await?;
let hits = gif::parse_response(&out.response)?;
```

## The plugin process and the broker

```
GUI process                              whinchat-plugin-host (one per plugin)
-----------                              -------------------------------------
PluginManager: folder, hash, grants      Landlock (no rules) + seccomp + rlimits
PluginProcess: start, timeout, backoff   wasmtime: compile, fuel, epoch, memory caps
Broker: permission, hosts, size, HTTPS   http_get import = a request on the pipe
```

* **Process**: `crates/whinchat-plugin-host`, one process per plugin, started on the first
  call, killed after a crash, a timeout or a protocol violation. The sandbox is
  `Profile::plugin_host()` (`docs/sandbox.md`): no file, no socket, no network, no new
  process. It refuses to run (exit status 3) when the system cannot enforce it.
* **Wire** (`whinchat_ipc::plugin`, frames as the decoder's: `u32` length and `postcard`;
  fuzz target `plugin_ipc_frame`). Interface to process: `Load` (name, version, SHA-256,
  declared permissions, hosts, the module bytes; up to 4 MiB), `Call` (request, the
  permissions granted now), `HttpReply`. Process to interface: `Ready` (the sandbox report),
  `Loaded` or `LoadFailed`, `HttpGet` (URL, size the plugin can take), `Done`. This is a
  protocol of its own: `WIRE_VERSION` of the account hosts is unchanged.
* **Broker** (`core/plugins.rs`, interface side): for each `HttpGet` it checks, from its
  own record and not from the process, that `net.http_get` is granted, that the URL is
  `https`, port 443, no credentials, a DNS name that is one of the manifest's hosts, at most
  2048 bytes, and then makes the request: TLS 1.2 or newer, **no redirect is followed** (a
  redirect is a failure), at most 128 KiB read (an announced length above it is refused
  before reading), 10 s limit. At most 4 requests per call reach the broker; the process's
  claim of how much it can take is capped at 128 KiB.
* **Supervision**: a failed plugin shows `failed` in the settings with the reason; the
  next start waits 2 s, then 4 s, doubling to 60 s; after 5 failures in a row the interface
  stops trying until the user presses "Try again". A plugin that fails by its own rules (a
  trap, out of fuel) is an error of that call, not a failure of the process. A crashing or
  compromised plugin process costs one failed call; the interface does not share an address
  space with it.

## The settings page

Settings, "Plugins" (labelled experimental): the master switch (**off by default**; while
off nothing is read from the plugin folder and no process exists), the list of the plugins
in `<data>/whinchat/plugins/`, and for each one its state (off, on and starting when used,
running, failed), the switch for this plugin (a new plugin is **off**, bound to the module
hash like the grants), its declared permissions with allow and take back, and, for a plugin
whose hosts are all `.invalid` names (the mock), a **Test plugin** action: a search for
"cat" through the real process and broker with a built-in mock provider, so no network is
used. The permission dialog lists exactly the hosts of the manifest and what the plugin
receives; the core refuses the grant when the hosts changed after the dialog showed them.
Granted hosts appear in the data sheet of the application (`plugins`, optional, third party,
message texts) and the switch is not part of the settings export. The GIF button in the
composer is not built; `Plugins::search_gifs` is what it will call.

## Threat model

Assets: the user's files, accounts and tokens, their network position, and the
confidentiality of their messages. Attackers: (1) a plugin file the user was talked into
installing; (2) whoever can write into the plugin folder; (3) a service the plugin talks to
(its answers are data, never code).

What the design stops:

* **Files, sockets, processes, environment, clocks**: not imported, so not callable. The
  runtime is built without WASI. A module that imports them does not instantiate.
* **Using a capability without consent**: every host function checks the grant first. The
  default is denied, grants are per plugin, per permission, bound to the module hash, and
  cannot exceed the manifest.
* **A swapped module**: the manifest hash must match the bytes; a new hash drops the grants.
* **Network abuse**: only HTTPS to the manifest's hosts on port 443, no IP literals, no
  credentials in the URL, 4 requests of 128 KiB per call. A plugin sees only the request
  the host hands it (the search text), so what it can send out is what it was given plus
  what it computes: a granted `net.http_get` lets it send that to the listed hosts, and the
  user must be told so in the permission prompt.
* **Resource exhaustion**: fuel, wall-clock epoch, memory and table caps, stack cap, output
  and log caps. A fresh instance per call.
* **Hostile answers**: parsed strictly, bounded, URLs checked. A bad answer is an error.
* **Hostile files**: manifest, permission file and plugin answer are fuzzed
  (`plugin_manifest`, `plugin_host_api`, `plugin_ipc_frame`).

What it does **not** stop (residual risks, the reason for "experimental"):

* A bug in wasmtime or Cranelift could allow an escape. The code runs in a sandboxed process of its own, so an
  escape has that process's (very few) rights: it can use the pipe to the interface and
  nothing else. Keep wasmtime current
  (`cargo audit`/`cargo deny` run in CI); the version is pinned in `Cargo.lock`.
* **Compiling** a module is not covered by fuel or the epoch clock. The 4 MiB size cap, a
  cap of 10 000 functions per module (300 000 empty functions took 15 s to compile on a
  release build; the function section is read before anything is compiled) and the rule that
  nothing is compiled while the feature is off bound it, but a crafted module can still
  cost seconds of CPU while it is compiled. Call `PluginManager::search_gifs` (the first
  call compiles) from a worker thread, never from the interface thread.
* A host function is not interrupted: a slow fetch holds the call. The broker's fetch has a
  10 s limit and the supervisor's call timeout (15 s) ends the process in any case.
* Timing and cache side channels (Spectre class) are as good as wasmtime's defaults.
* The SHA-256 protects the integrity of the file, not its origin. There is no signature
  and no registry: whoever can write the manifest can write its hash.

### The process boundary

The plugin runs in a process of its own (`whinchat-plugin-host`) with Landlock and seccomp
(`docs/sandbox.md`), so an escape from wasmtime ends in a process with no file, no socket
and no way to start anything, not in the application. What an escape still gets: the pipe
to the interface (every frame it sends is checked by `whinchat_ipc::plugin`: sizes, ids,
request counts, URL length, and the broker's own permission check), the plugin's own module
and the CPU and memory limits of `RLIMIT_AS`. The limits that remain: a compromised process
can burn CPU until the call timeout (15 s) kills it, and it can lie in its answers, which
are validated as before. Compiling is done inside that process, so the compile-time
exposure listed above is now confined there too.

## Build and size cost

wasmtime 51 with `default-features = false, features = ["runtime", "cranelift", "std"]`:
no WASI, no component model, no cache, no profiling, no parallel compilation, no pooling
allocator, no GC, no text-format parser (`wat` is a test-only dependency).

Measured on the build machine (16 cores, 6 build jobs), release profile with thin LTO and
`strip`, a probe binary that creates the runtime and compiles a module:

| | Binary | Clean build of the dependencies |
| --- | --- | --- |
| baseline (hello world) | 0.3 MB | 1 s |
| with `whinchat-plugins`, Cranelift | 11.5 MB (+11.2 MB) | 44 s |
| with Winch instead of Cranelift | 10.9 MB | 63 s |

Winch is not smaller (it still pulls in Cranelift's code generator crates) and builds slower, and
Cranelift is the better tested compiler, so Cranelift stays. A debug build of the crate and its
tests is about 20 s on top of a warm cache. The 11 MB are in `whinchat-plugin-host` only; the GUI links `whinchat-plugins`, which has no engine. `cargo deny check` passes (licences
in `THIRD-PARTY-LICENSES.md`).

## Tests and fuzzing

* `crates/whinchat-plugin-host/tests/security.rs`: endless loop (fuel and time), memory bombs
  (grow, initial size, tables), recursion, traps, oversized and out-of-range output, file and
  network imports (WASI, `env`, wrong signatures), non-binary modules, missing exports,
  `http_get` without or beyond a grant, off-allowlist URLs, bad pointers, call limits,
  failing and panicking providers, `log` limits.
* `crates/whinchat-plugin-host/tests/process.rs`: the real process behind `PluginProcess`
  (sandbox on, `http_get` through a broker, a plugin that traps, a killed process, backoff and
  restart, a call that times out, give-up and reset). `crates/whinchat-ipc/tests/plugin_hostile.rs`:
  a compromised process (request flood, huge size claims, long URLs, wrong ids, junk).
  `crates/whinchat-sandbox/tests/escape.rs`: the profile. `crates/whinchat-gui/src/core/plugins.rs`:
  the broker (no grant, wrong host, redirect, oversize, status) against a loopback server, the
  permission dialog rule and the Test action. `qml/tests/tst_plugins.qml`: the page.
* `crates/whinchat-plugin-host/tests/gif_example.rs`: the sample through scan, hash check, grant, revoke, hostile answers.
* Unit tests in each module (manifest, URL rules, permission store, scan, manager).
* Fuzz targets `plugin_manifest` and `plugin_host_api` (`docs/fuzzing.md`).

Result of the first long run (10 minutes each, seeds in `fuzz/seeds`): `plugin_manifest`
8.6 million executions and `plugin_host_api` 0.34 million (each one instantiates a module),
no finding.
