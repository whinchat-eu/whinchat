# Sandbox

Every backend host (`whinchat-host`), the decoder (`whinchat-decoder`) and the
plugin host (`whinchat-plugin-host`, experimental) put a
sandbox on themselves before they touch anything untrusted. The code is the
crate `whinchat-sandbox`; the layer around it is described in `docs/ipc.md`.

The sandbox is Linux only. On other systems nothing is applied and the report
(below) says so. Everything here was built and measured on Linux 7.x
(Landlock ABI 11) on x86-64; aarch64 is covered by the code (the call lists have
their x86-only entries behind `cfg`) but was not run.

## What is applied

The process applies it to itself, right after it has read its arguments and
before it builds its async runtime or opens the first connection:

0. Every inherited descriptor above 2 is closed, except the host's socket and its
   secret channel (`whinchat_sandbox::close_inherited_fds_except`, first thing in `main` of the host and
   the decoder): the sandbox does not take open descriptors away, so a descriptor
   that the interface leaked without close-on-exec would stay usable.
1. `PR_SET_NO_NEW_PRIVS`, `PR_SET_DUMPABLE=0` (nobody else can read its memory,
   environment or descriptors through `/proc`), `RLIMIT_CORE=0`,
   `RLIMIT_NOFILE` (hosts 4096, decoder 16, soft and hard), `RLIMIT_AS` soft
   (hosts 16 GiB, decoder 1 GiB; the filter does not let the process raise it),
   `PR_SET_PDEATHSIG(SIGKILL)` (the supervisor also sets it between `fork` and
   `exec`, so the window before the host's own call is closed).
2. Landlock, with the best ABI the kernel has:
   - files: read-write only below the account's own folders; read-only for the
     system files a TLS client and the C library's resolver need; `/dev/null`
     read-write, `/dev/urandom` read;
   - TCP: `connect` only to the ports below, no `bind` at all (ABI 4);
   - unix sockets: connecting only to the local resolver's socket (ABI 9); not to the
     session bus (the host gets its secrets from the interface, see below). Before
     ABI 9 a path cannot be restricted, so there the filter answers
     `socket(AF_UNIX)` with `EACCES` instead (the resolver plugin for a local
     resolver then falls back to the other name services);
   - scopes: no abstract unix socket and no signal outside the process (ABI 6).
3. seccomp-bpf, an allow-list of system calls per profile; every other call
   ends the process (`SECCOMP_RET_KILL_PROCESS`, the parent sees `SIGSYS`).
4. The environment is reduced to what the process needs (`XDG_*`, `HOME`, locale,
   proxy variables, `WHINCHAT_*`); there is no `DBUS_SESSION_BUS_ADDRESS`.

Landlock and seccomp are one-way: there is no call that takes them off, and
the filter does not allow the calls that would loosen them (`setrlimit`,
`prctl` options other than reading the dumpable flag and naming a thread,
`unshare`, `ptrace`, `bpf`, ...).

### Fail closed

If the kernel gives no Landlock enforcement (no Landlock, not enabled, nothing
enforced) or seccomp cannot be installed, `Profile::apply` returns an error and
the host exits with status 3 before it creates the backend; the supervisor then
treats it as a crash and ends in `Failed` after the usual restarts. A partial
Landlock (an older ABI) is accepted for the parts it cannot do and says so in
the report (`net_rules`, `scoped` false): the file rules are required, the
network and scope rules are what the ABI allows.

The one switch is `WHINCHAT_SANDBOX=off` (nothing applied) or `=log` (seccomp
only logs the calls that are not on the list; used to derive the lists). It is
read in debug builds and in release builds built with the feature `developer`
of `whinchat-sandbox`; an ordinary release build does not read it at all (a
unit test checks this). The host prints the report on start, with
`DEVELOPER OVERRIDE ACTIVE` when a switch weakened it, and sends the same
state in `Welcome` (below).

### The report

`SandboxReport` (in `whinchat-sandbox`, sent in `Welcome::Accepted::sandbox`, wire
version 2): profile name, Landlock ABI of the kernel, `fs_rules`, `net_rules`
and `net_ports`, `scoped`, `seccomp` (`Off`, `Log`, `Kill`), `hardened`,
`developer_override`. `RemoteBackend::sandbox_report()` and
`ProcessControl::sandbox_report(profile)` give it to the interface; the host's
first log line is `SandboxReport::summary()`. The interface does not show it yet.

## Profiles

| Profile | Files read-write | Files read-only | TCP connect | Calls |
|---|---|---|---|---|
| `corp`, `talk`, `telegram` (and `matrix` and `teamserver`: they take the common host list; Telegram has not been traced with a real TDLib) | the account's own folders (below) | `/usr`, `/lib`, `/lib64`, `/etc/ssl`, `/etc/ca-certificates`, `/etc/pki`, `/etc/resolv.conf`, `/etc/hosts`, `/etc/nsswitch.conf`, `/etc/host.conf`, `/etc/gai.conf`, `/etc/localtime`, `/etc/ld.so.cache`, `/etc/machine-id`, `/run/systemd/resolve`, `/proc/self`, `/sys/devices/system/cpu`, `/sys/fs/cgroup`, `/dev/urandom`, `/dev/random` | 443, 53, the port of the `server` option, the port of the stored server of a Talk profile, the ports of the proxy variables | 120-odd, common list plus `corp` extras |
| `decoder` | none | none | none, no bind | 12 |
| `media` (`whinchat-media`) | none | none | none, no bind, no socket call at all | decoder's 12 plus `ppoll`, `clock_gettime`, `gettid` (and `poll` on x86-64); `mmap`/`mprotect` never with `PROT_EXEC` |

The ports are ports, not hosts: Landlock cannot filter by host (see the next
section). 53 is there for the resolver's TCP fallback. A new backend gets its
line in `whinchat_sandbox::syscalls` (`host_extras`) and, if it needs more
folders, in `Profile::for_host`.

### The account's own folders

Folders are `<XDG_CONFIG_HOME|DATA|CACHE|STATE|RUNTIME>/whinchat`, created with
mode 0700 before the rule is made (a Landlock rule needs an existing path). A
side effect: the folder of a named profile exists as soon as its host has started,
so a backend that lists profiles by their folders (corp) lists an account that was
created but never signed in.

- A named profile (`--profile p`) gets exactly one folder in each of them, and
  never the folder that holds the other profiles' folders (a Landlock rule on a
  folder covers everything below it, and there is no way to leave one subfolder out):
  - Talk, Matrix and Telegram: `<folder>/<backend>/p` (`<folder>/talk/p`, ...).
    One host of Talk therefore cannot read the sign-in file, the staging files or
    the encrypted store of another Talk, Matrix or Telegram profile, also not one of
    its own backend. Before this change (see `docs/data-layout.md`) the three
    backends shared one folder per backend, which every profile's host could read
    and write (Matrix's encrypted stores, Talk's and Telegram's sign-in files).
  - Corporate: `<folder>/profiles/p`.
- Only the corporate backend has a first account (empty profile name); its files are
  in `<folder>` itself, which also holds `profiles/` with every other account and the
  folders of the other backends. Landlock rules add up and cannot leave a subfolder
  out, so this host does **not** get `<folder>`: it gets each entry that exists in it
  at start, except `profiles`, `talk`, `matrix`, `telegram`, `teamserver`, the interface's own
  entries (`cache`, `drafts.bin`, `scheduled.bin`, `scheduled`, `rules.json`, `plugins`, `plugin-state`, `gui.json`,
  `gui-accounts.json`, `traffic.jsonl`, `settings-backup.json`, `update-state.json`,
  `devices.json`, `mentions-seen.json`, `mls-state.bin` and the others of the list
  `NOT_THE_FIRST_ACCOUNTS` in `profile.rs`; the test `core::tests::sandboxlist` of
  `whinchat-gui` checks that list against every file name the interface's code uses), every
  half-written file (`*.tmp`: Landlock ties a rule to the file, and the interface's rename
  would make it the real one), what Qt writes there by itself (every entry whose name starts
  with `qt` or `qml`, such as `qmlcache`, the compiled code the interface loads at its next
  start) and the copies of an old layout (`<backend>.pre-migration-<n>`), plus the files and
  folders the supervisor adds with `--allow-rw <path>`
  (`ProcessBackendFactory::with_allowed_rw`). It cannot read or write
  `profiles/<other>/` or any folder of another backend (test
  `an_account_cannot_reach_the_folders_of_the_others`, which also proves that a host
  of profile A cannot read or write profile B of the same backend, for every backend).
  The price: a new top-level entry cannot be created by that host (it would
  need write rights on `<folder>`). The supervisor must create or list such
  entries first. Give the first account its own `--data-dir` if that is not
  acceptable; whoever wires the interface decides (open point, see the end).
  The other backends have no first account: an empty profile name gets them nothing.
- The one-shot listing of profiles (`--list-profiles`) gets no write right and no
  file right at all, only the right to list the names in the one folder that holds
  the profiles (`profiles/`, or `<backend>/`). A Landlock rule covers what is below, so
  it can also list the names of the entries inside a profile's folder, never read them.
- `--data-dir` moves all of this below one directory for all hosts of a
  factory; it is not a per-account isolation by itself.
- A host cannot remove its own folder (it has rights inside, not on it). Removing a
  profile empties the folder; the interface then removes the empty folders
  (`whinchat_protocol::layout::forget_profile_folders`), so the account really is gone.
- The sandbox makes the profile's folder in every XDG folder at start, empty if the
  backend does not use it there (before, `profiles/<p>` was made for every backend
  and showed up as an account of the corporate backend in its listing; that no longer
  happens for the other backends).

An upload by path (`AttachmentSource::Path`) must lie inside the account's
folders (staging below the data folder, as the trait already requires); a file
anywhere else in the user's home is not readable by the host. Larger files need
the interface to copy them into the staging folder, or to pass the folder
with `--allow-rw`.

## Network policy

Landlock restricts the ports a process may connect to; it cannot name hosts.
The data sheet (`Backend::data_sheet()`) lists hosts, so the host list is
enforced where it always was: inside the process, in the connector layer of the
guard, which refuses a host that is not on the sheet before a socket is made.
What the sandbox adds is the floor under it: a compromised host that bypasses
the guard can still reach any host on port 443 and the other ports above, but not
SSH, SMTP, databases, or a service on a loopback port it picked itself. One exception: the
port of the stored server of a Talk, Matrix or Mattermost profile is read from the
profile's own file, which the host writes; a compromised host can store a port there and
gets it after its next start.

**Not done: an own network namespace for the host.** A stricter mode (the child
in `CLONE_NEWUSER|CLONE_NEWNET`, with sockets passed in from the supervisor) was
evaluated and left out:

- An empty network namespace has no interface. Connected sockets would have to
  come from the supervisor, which then does the connecting, DNS and TLS
  preparation for the host: the guard and its connector layer would move into the
  supervisor, a redesign of every backend's HTTP stack, not a flag. The
  alternative is a user-space network helper (`slirp4netns`, `pasta`), an extra
  program and dependency per platform.
- Unprivileged user namespaces are switched off or restricted on several
  distributions (a sysctl on Debian-family kernels, AppArmor on Ubuntu 24.04
  and later) and are not available inside a Flatpak sandbox, where the rest of
  this sandbox works. A mode that exists only on some systems is a mode that
  nobody tests.
- Creating a user namespace gives the child a root-like identity inside it for
  the kernel to parse (`unshare`, `setns`, `clone` namespace flags) before the
  filter exists: more kernel attack surface in the window in front of the
  filter, which is the opposite of the goal.

The decoder does not need any of it: it has no network at all (no TCP rule, and
the filter does not know `socket`).

## System call lists

The lists are in `crates/whinchat-sandbox/src/syscalls.rs`. They are derived, not
guessed: `strace` is not on every machine, so `examples/syscall-trace.rs` (a
`ptrace` tracer, about 100 lines) records the calls a process makes after it
announced its sandbox in log mode:

```
WHINCHAT_SANDBOX=log cargo run -p whinchat-sandbox --example syscall-trace -- <command>
TRACE_ALL=1 ...        # also processes that never announce (code that does not call apply)
TRACE_BACKEND=decoder  # which list the `*` marks refer to
```

It was run on the real `whinchat-host` for both backends (start, serve, stop),
on the mock-server tests of both backends (TLS, HTTP, WebSocket, file cache,
retries; about 500 tests), on a name lookup, on a Secret Service round trip and
on the decoder with every request type. The result lists 85 distinct calls for
the hosts; the allow-list adds the sibling calls that another libc or kernel
picks for the same job (`open` and `openat`, `stat` and `statx`, `poll` and
`ppoll`), and removes what only the test servers used (`bind`, `listen`,
`accept4` stay off; `bind` is on for the local end of datagram and netlink sockets,
and Landlock refuses a TCP bind).

Calls with arguments:

- `socket`: only `AF_UNIX`, `AF_INET`, `AF_INET6`, and `AF_NETLINK` with the route
  protocol (the C library asks for the interface list while it resolves names).
  `AF_PACKET`, raw, Bluetooth, vsock, key and the other netlink protocols end the
  process. `socketpair`: `AF_UNIX` only.
- `clone`: only with `CLONE_THREAD` (threads; no fork, no new namespaces).
  `clone3` answers `ENOSYS` (a second filter), and glibc falls back to `clone`.
- `prctl`: thread name, anonymous mapping name, reading the dumpable and
  no-new-privs flags. `ioctl`: `FIONBIO`, `FIOCLEX`, `FIONCLEX`, `FIONREAD`,
  `TCGETS`. `prlimit64`: reading only.
- `fgetxattr` and `fsetxattr` are there because systemd's `nss-resolve` plugin
  probes extended attributes on its socket; found by the name lookup test.

Not on any list (so they end the process): `execve`, `execveat`, `fork`,
`vfork`, `ptrace`, `mount`, `umount2`, `pivot_root`, `chroot`, `bpf`,
`io_uring_*`, `keyctl`, `add_key`, `request_key`, `personality`,
`process_vm_readv/writev`, `userfaultfd`, `kexec_*`, module and swap calls,
`unshare`, `setns`, `perf_event_open`, `setrlimit`, `kill`, `listen`, `accept`,
the `set*id` family. A unit test checks the list of these against both lists.

The plugin host's list is the core of the host list (about 40 calls) plus the argument-bound
`tgkill`, `prctl`, `clone`, `prlimit64` and `ioctl`: no file, socket, event or pipe call.
The decoder's list is 12 calls: `read`, `write`, `mmap`, `munmap`, `mremap`,
`mprotect`, `madvise`, `brk`, `rt_sigprocmask`, `getrandom`, `exit`, `exit_group`.

The lists depend on the C library and the Rust standard library. A new glibc
that uses a call nobody has seen ends the host with `SIGSYS` (the supervisor
logs "the host ended: signal: 31 (SIGSYS)"). To find it, run the failing case
under the tracer in log mode and add the call (the tracer marks it with `*`).

## The media process

`whinchat-media` is the WebRTC side of calls (`docs/calls-architecture.md`). It uses the decoder's recipe:
no file and no network right, seccomp kill on anything else, `RLIMIT_AS` 2 GiB, 16 descriptors,
non-dumpable. It opens **no sockets**: the interface process owns them, checks every one against the
proxy and deny rules, and passes opaque datagrams over the pipe, so the process's list has no
`socket`, `connect`, `bind`, `openat`, `execve`, `clone` or `ptrace`. Landlock does not filter UDP on
kernels up to ABI 8, which is why seccomp is what enforces this. The tests start the real program
under the real sandbox and read `Seccomp: 2` and `NoNewPrivs: 1` from `/proc`.

**W^X.** Once the filter is on, `mmap` and `mprotect` are allowed only without `PROT_EXEC`
(the filter compares the protection argument with a mask; `pkey_mprotect` is not on the list,
`mremap` keeps a mapping's protection). The program and its libraries are mapped before the
filter is applied, and no part of the engine (Opus, DTLS, SRTP, str0m) generates code. A call that
asks for executable memory ends the process like any other call outside the list. The escape test
`the_media_process_can_map_memory_but_never_executable_memory` maps memory (also large blocks)
under the profile and checks that a JIT-style `mprotect` and an executable `mmap` kill the probe,
and that both work without the sandbox. This needs no Landlock feature, so it holds on ABI 8. A
future library that needs executable memory after the start (a codec with a JIT or run-time
generated assembly) must be documented here and given its own process or profile; the media
profile is not loosened for it.

The VP8 codec of video calls (`docs/video-codec.md`) runs in this process and needed nothing new:
pure Rust computation on the heap, no thread, no file, no executable mapping (so a rule that
forbids `PROT_EXEC` after start holds for it). The test
`two_real_processes_carry_video_under_the_sandbox` sends pictures both ways between two real
processes under this filter.

## The decoder process

`whinchat-decoder` decodes what the network sends and the interface should not
parse: images, link-preview pages and attachment headers. The interface's side is
`whinchat_ipc::decoder::Decoder`:

```rust
let decoder = Decoder::new(Decoder::default_exe().unwrap());
let image = decoder.decode_image(&bytes, 256).await?;     // DecodedImage: a PNG of at most 256 x 256
let page = decoder.link_preview(&html).await?;              // title, description, site name, picture address
let file = decoder.check_attachment(name, mime, &head, size).await?;
let shown = decoder.parse_preview(&html, &image, "https://example.com/page").await?; // ParsedPreview, see below
```

- `parse_preview(html, image, base_url)` is the call of the click-only link previews
  (`docs/link-previews.md`): the interface fetches the page (and the picture) and hands over
  only bytes. At most 1 MiB of page, 2 MiB of picture and a 2048-byte `https` base address; the
  answer is the cleaned `LinkPreview`, the picture as a PNG of at most 240 pixels, or a typed
  `Refusal` for the picture. Requests are appended to the protocol (no variant changes its
  index); `bad address` is a refusal of its own.
- The process has no network, no file and cannot start anything (profile above).
  It reads framed requests on stdin and answers on stdout (`u32` big-endian
  length, `postcard` value; requests up to 32 MiB plus 64 KiB, answers up to
  32 MiB; total decoders with `decode_request_frame` and `decode_response_frame`
  as the fuzz entry points). Its first frame (`Ready`) carries its sandbox report;
  a process that cannot sandbox itself ends and the call fails with `Unavailable`.
- Images: PNG, JPEG, GIF (first frame), WebP, by the bytes and not by the claimed
  type. Limits: input 32 MiB, each side at most 16 384 pixels, at most 64 million
  pixels and at most 256 MiB decoded (`MAX_DECODED_BYTES`, width x height x bytes per
  pixel as the decoder reports it, so 16 bits per channel count double; both checked from
  the header before a buffer is made, refusal `TooLarge`), the image crate's `Limits`
  (`max_alloc` 384 MiB), `RLIMIT_AS` 1 GiB (soft, set before the first request; an
  allocation beyond it fails and ends the process, which the interface counts as a
  crash and restarts, never an out-of-memory kill of anything else). A PNG is cut down to
  its critical chunks and a small `eXIf` before the PNG library reads it (`png_filter.rs`,
  fuzz target `decoder_png_filter`): text, profile and animation chunks are compressed
  and could inflate far beyond their size, so they never reach a decompressor (at most
  4096 other chunks, else `TooLarge`). Animated GIF and WebP give the first frame only (no
  frame loop, so no frame count to bound); JPEG metadata is bounded by the 32 MiB input. The
  picture is made small first and rotated and converted to RGBA after, so no second full
  size copy exists. The answer is
  an RGBA PNG without any other data (EXIF and the rest are dropped, the camera
  rotation is applied first), scaled down to `max_dim` (1 to 4096), never up.
- Link previews: html5ever's tokenizer (as in the Teams backend's sanitiser,
  which is not reused because it depends on the Teams backend and would drag it
  into the decoder). Title, description, site name and picture address from
  `<title>` and `og:`/`twitter:` meta tags in the head; markup in scripts,
  styles and comments is no tag; the strings are plain text without control or
  direction characters, collapsed spaces and length limits; the picture address
  is `https` only, without credentials, not `localhost`, not a private,
  link-local or loopback address, at most 2048 bytes. Nothing is fetched.
- Attachments: type from the first bytes (the magic numbers of the common
  formats; text; unknown is `application/octet-stream`) compared with the claimed
  type (harmless refinements agree: `text/markdown` for text, the Office types
  for ZIP); `executable` for programs, scripts, installers, HTML and SVG (by bytes
  or by extension); a file name without folders, control or direction characters
  and at most 128 bytes; the size against `MAX_ATTACHMENT_BYTES`.
- Voice messages (`docs/media.md`): `DecodeVoice` takes an Opus-in-Ogg file (at most 8 MiB, at
  most 300 s) and answers mono PCM at 24 kHz, the length and 64 waveform bars; `EncodeVoice`
  takes a recording (mono, 48 kHz, at most 5 minutes) and answers Opus in Ogg, the length and
  the bars. The Ogg reader is bounded and checks the page checksums; chained streams, stereo
  beyond two channels and other mappings are refused. The codec is pure Rust (`rusty-opus`), so
  the profile did not change (no new call, no Landlock ABI 9). Fuzz target `decoder_voice`.
- QR codes (`docs/keys-and-trust.md`): `ScanQr` takes a grey picture (a camera frame of the scan
  dialog, at most 4096 a side and 1920 x 1080 pixels, the length exactly width x height) and
  `ScanQrImage` a picture file (decoded under the bounds of `DecodeImage`, then at most 1440 a
  side); both answer `Qr`, the text of the first code (at most 8 candidates are read) when it is
  at most 512 bytes of UTF-8 without control characters, else none. The reader is pure Rust
  (`rqrr`), so the profile did not change. Fuzz target `decoder_qr`; the handle checks the answer
  again.
- The handle gives each request 10 s (`with_timeout`). On a timeout or a crash
  (including `SIGSYS`, an out-of-memory kill, a wrong id or garbage on the pipe)
  it kills the process and the next call starts a new one; the failed call returns
  `Timeout` or `Crashed`. Requests are served one after the other.

## Escape tests

`crates/whinchat-sandbox/tests/escape.rs` starts the helper `sandbox-probe` (a
test binary, not installed), which applies a profile to itself and then makes one
attempt. Each test also runs the attempt without the sandbox where that tells
the sandbox's doing from a missing file or privilege.

| Attempt | Result inside the sandbox |
|---|---|
| read `~/.ssh/<key>`, `/etc/passwd`, `/etc/shadow`, a file outside the folders, `/proc/1/environ`, list `/` | `EACCES` (control: readable) |
| write outside the data folder (other XDG folders, `/etc`, `/usr`), create a folder | `EACCES`; inside its own folders it works |
| TCP connect to a port that is not allowed (a listener is there) | `EACCES`; to the allowed port it works; `bind`/`listen` of TCP `EACCES` |
| `execve("/bin/sh")` | killed (`SIGSYS`); control: the shell runs |
| `fork` (the first step of a fork bomb) | killed; control: works |
| `ptrace` of the parent, `mount`, `io_uring_setup`, `bpf`, `keyctl`, `personality`, `process_vm_readv`, `userfaultfd`, `kexec_load`, `unshare(CLONE_NEWUSER)`, raising `RLIMIT_NOFILE` | killed; control: the kernel's own refusal, no signal |
| `socket(AF_PACKET)`, vsock, Bluetooth, key sockets, netlink other than route | killed |
| open `/proc/<parent>/fd/N`, `/proc/<parent>/mem`, `/proc/<parent>/environ` | `EACCES` (control for the descriptor: works) |
| signal to the parent (`tgkill` with a foreign process id) | killed by the filter, which allows `tgkill` only for the own process id (before Landlock ABI 6 the filter is the only guard); control: works |
| connect to an abstract unix socket of the parent | `EPERM` (control: works) |
| connect to a unix socket, the session bus socket included (the environment names it, as in a desktop session) | `EACCES` (ABI 9; control: works). Before ABI 9 `socket(AF_UNIX)` itself answers `EACCES` |
| `abort` and a segmentation fault | the signal, no core file; `dumpable=0 core=0/0 nofile=4096 nnp=1` |
| name lookup (`localhost`, a name that does not exist) | works (not a kill) |
| the first account reads or writes `profiles/<other>/`, lists `profiles/` | `EACCES` |
| a named account reads another's folder or the base folder's files | `EACCES` |
| plugin host: any `socket` (every family), `connect`, `listen`, name lookup, any file open or listing, `exec`, `fork`, a fork bomb, `ptrace`/`kill`/`/proc/<parent>/mem` of the supervisor, `mount`, `io_uring`, `bpf`, raising `RLIMIT_NOFILE` | killed; with Landlock alone (the plugin host's rules and the host's call list): `EACCES` for files, TCP connect and bind. Still works: a JIT's executable mapping, a timer thread, a handled fault, allocation below `RLIMIT_AS` (4 GiB) |
| decoder: any `socket`, any file open | killed; with Landlock alone (the decoder's rules and the host's call list): `EACCES` for files, TCP connect and bind, other unix sockets |

`crates/whinchat-host/tests/keyring.rs` runs a real secret round trip (set, get,
delete of a throw-away secret) inside the talk host's sandbox through the secret
broker (`docs/ipc.md`), against a private D-Bus session with `gnome-keyring-daemon`
on the interface's side; it never touches the user's keyring. The same test checks
that the sandboxed process cannot connect to the bus socket (control: it can before
the sandbox), that keys of other accounts and other apps are refused, and that the
other account's secret is unchanged afterwards. The tests run the host and the decoder under the sandbox
(`each_host_sandboxes_itself_and_says_so`, `the_decoder_runs_in_its_sandbox`
read `NoNewPrivs` and `Seccomp` from `/proc`).

Without Landlock or seccomp (or the tools for the keyring test) the tests print
`SKIPPED <test>: <what is missing>` and return, and the host and decoder tests run
their process with `WHINCHAT_SANDBOX=off` and a `NOTE`. With
`WHINCHAT_REQUIRE_SANDBOX=1` a missing sandbox fails them instead; use it in a
CI job whose runner is known to have Landlock (GitHub's ubuntu runners have a
kernel that offers it, but the job should say so rather than assume it).

## Measurements

Release build, 16-core desktop, Linux 7.x, other work running in parallel: read as
orders of magnitude. Medians of 10 starts or thousands of calls.

| Value | Without | With |
|---|---|---|
| start of `whinchat-host --backend corp`, spawn to first response | 1.3 ms | 1.9 to 2.1 ms |
| start of `whinchat-host --backend talk` | 4.0 to 4.9 ms | 5.4 ms |
| start of `whinchat-decoder`, spawn to first answer | 2.5 ms | 2.4 ms |
| IPC ping round trip (socket pair in one process, host call filter on) | 9.2 to 9.4 us | 9.4 to 9.6 us |
| IPC small call (`presence`) | 10.1 to 10.5 us | 10.2 to 10.9 us |
| list of 5000 messages, all chunks | 4.4 to 4.9 ms | 4.6 to 5.0 ms |

The sandbox costs about 0.6 ms (corp) to 0.5 ms (talk) at start (reading the
folder entries, building the rules and two filters) and nothing measurable per
call: the filter is a short program per system call and a message crosses the
socket in a handful of them. The seccomp row measures the filter only (the bench
process installs the host's call list on itself; Landlock does not touch sockets
that already exist).

Memory (`VmRSS` after the first response, idle): `whinchat-host` corp 8.5 MiB,
talk 9.8 MiB (with and without the sandbox, the same within 0.1 MiB);
`whinchat-decoder` 4.2 MiB idle, 16 to 18 MiB peak (`VmHWM`) after decoding 2
megapixel images.

Decode throughput of the decoder for a 2.0 megapixel (1732 x 1155) picture to a
256 px thumbnail, including the pipe transfer: PNG (2.2 MiB) 19 to 27 ms (75 to
105 MP/s), JPEG (112 KiB) 8 ms (about 245 MP/s).

Reproduce:

```
cargo test -p whinchat-ipc --release --test bench -- --ignored --nocapture
BENCH_SECCOMP=1 cargo test -p whinchat-ipc --release --test bench -- --ignored --nocapture
cargo test -p whinchat-host --release --features whinchat-sandbox/developer --test host -- --ignored --nocapture
BENCH_NO_SANDBOX=1 cargo test -p whinchat-host --release --features whinchat-sandbox/developer --test host -- --ignored --nocapture
cargo test -p whinchat-decoder --release --features whinchat-sandbox/developer --test decoder -- --ignored --nocapture
```

(`BENCH_SECCOMP` ends the bench in its last part, which starts a process; the
numbers above are printed before that.)

## Threat model

Assumption: the host (or the decoder) runs code that an attacker influences: a
parser bug triggered by a server's answer, a malicious attachment, a bad
dependency. The attacker has the process's rights as the user, but should get no
further than the account.

Protected:

- Files: no read or write outside the account's folders and the listed system
  files: no `~/.ssh`, browser profiles, documents, other accounts (named profiles
  and the first account), no `/etc/passwd`. No core dump, no `/proc` access to the
  process (not dumpable), no access to the supervisor's descriptors or memory.
- Processes: no new program (`execve`), no fork, no `ptrace`, no signal to other
  processes, no namespaces, no `io_uring`, `bpf`, mount, module loading; no
  change of the limits; the process dies with its supervisor.
- Network: TCP only to the listed ports, no listening socket (a Matrix single sign-on listens
  in the interface process, which is not sandboxed: `127.0.0.1` only, one request, see
  `docs/matrix.md`), no raw or packet
  socket, no unix socket except the local resolver's (ABI 9; the session bus is not
  reachable) and no abstract socket of other processes (ABI 6). The decoder has none of it.
- Content: the interface sees decoded images only as a PNG that the decoder wrote,
  link previews as short plain strings, and bounded sizes everywhere.

Not protected, said plainly:

- The connections of plugin HTTP, link previews and model downloads are made by the interface
  process, not by a sandboxed one, and through the proxy of the network settings when one
  applies. With a proxy the address check cannot look at the resolved address (the proxy
  resolves): see "Proxy and SSRF" in [enterprise.md](enterprise.md). The sandbox profiles
  of the host and plugin processes did not change: they still allow only their own ports
  (and the proxy port for backends).

- Any host on the allowed ports. A compromised host can connect to every server on
  443 (and 53, the proxy ports, the server's port): it can exfiltrate what it
  holds (the account's tokens and messages) to an attacker's HTTPS server. The
  host list of the data sheet is enforced by the guard inside the same process,
  which a compromised process can skip. A strict host filter needs the network
  outside the process (see above).
- Its own secrets: a compromised host can read and overwrite the keyring entry of its
  own account through the secret broker (it needs its token), and can ask 50 times a
  second at most. Everything else in the keyring and every other service on the
  session bus is out of reach (see "The secret broker" in `docs/ipc.md`): the host has no
  bus.
- UDP. Landlock's network rules cover TCP only; the resolver needs UDP, so a
  compromised host can send datagrams to any address and port. `stat`, `access`
  and `readlink` are not covered by Landlock either: the host can learn whether a
  path exists and read the target of a link, but not the contents of a file.
- The account's own data and its CPU, disk space and memory (up to the limits).
- Read access to `/usr`, `/lib`, `/etc/ssl` and the other listed system files, and
  `/proc/self`.
- Kernel bugs in the calls that are allowed (`mmap`, sockets, `futex`, the file
  system), and in the Landlock and seccomp code itself.
- Systems without Landlock (kernels before 5.13, or with it disabled): the host
  refuses to start. Older ABIs give less: before ABI 4 there are no port rules,
  before ABI 6 no signal or abstract-socket scope, before ABI 9 any unix socket path can
  be connected to, which the filter on `socket(AF_UNIX)` covers. The report says which.
- Other users' processes run the same way as before; `PR_SET_PDEATHSIG` follows the
  thread that forked the host, so the supervisor must start hosts from a thread
  that lives as long as the runtime (it does: an async task on a worker thread;
  not from `spawn_blocking`).
- The corporate backend's first account without `--allow-rw` cannot create new
  top-level files in its base folder (above).

## Fuzzing

`fuzz/fuzz_targets/wire_frame.rs` (`wire::decode_frame`), `wire_message.rs`
(`wire::decode_message`) and `decoder_frame.rs` (`decoder::decode_request_frame` and
`decode_response_frame`) are the entry points for the host and decoder protocols;
`decoder_frame` and `wire_frame` also check that what decodes encodes to the same
value. The fuzz crate builds again (it had lost the `ui` module that the settings
reader needs).

```
cd fuzz && CARGO_TARGET_DIR=<dir outside /tmp> cargo +nightly fuzz run decoder_frame -- -max_total_time=600
```

Results of the runs of this stage (10 minutes each, `-max_total_time=600`): `wire_frame`
40.9 million executions, `wire_message` 20.1 million, `decoder_frame` 67.2 million; no
crash, no timeout, no out-of-memory. The corpus is not committed (only the seeds in
`fuzz/seeds/decoder_frame`).

## The interface process

The interface process (`whinchat`) has no sandbox of its own, but it holds the keys, the MLS
state and the plaintext. A release build sets its soft `RLIMIT_CORE` to 0 first thing in `main`,
so a crash writes no core file (the kernel and `systemd-coredump`, which logs "Resource limits
disable core dumping", honour it). Debug builds keep the limit of the shell: a developer who
needs a core file runs a debug build with `ulimit -c unlimited`. The crash reports
(`whinchat-crashreport`) do not need core files: they use the panic hook and a run marker.

It does not set `PR_SET_DUMPABLE=0`: that makes `/proc/<pid>/root` unreadable for other
processes of the same user, and `xdg-desktop-portal` (1.22) opens it to tell a Flatpak from a
host program; it then refuses every request of a host install (notifications, the screen cast
of a shared screen). Inside Flatpak the portal could read it (it holds the capabilities of the
sandbox's user namespace), outside it could not (measured with a non-dumpable test process).

## Flatpak

The packaging stage measured that Landlock (ABI 11 on the test machine) and
seccomp filters stack on top of Flatpak's own sandbox, so the self-applied sandbox
works inside it. See `packaging/flatpak/README.md` for what the manifest needs
once the interface starts the host and the decoder.

## Open points

- The interface does not start hosts or the decoder yet; wiring `ProcessBackendFactory`
  and `Decoder` into it, and showing the report, is the next stage. Decide there how
  the first account gets its top-level entries (`--allow-rw` or a data folder of its
  own).
- `matrix` runs on the common list: traced with the integration tests against the
  local Synapse (`TRACE_ALL=1 TRACE_BACKEND=matrix syscall-trace <integration test binary>`:
  sign-in, rooms, attachments, encrypted rooms, restart; nothing outside the list but
  the tracer's own `execve`). Its folders per profile are `<config>/whinchat/matrix/<p>`
  (profile file) and `<data>/whinchat/matrix/<p>` (the encrypted SDK store and the
  staging folder); the port of the stored homeserver is allowed. The trace predates the
  folder per profile; the system calls did not change.
- `telegram` reuses the common list too, with the profile's folder
  `<data>/whinchat/telegram/<p>` (marker, TDLib's database, staging). The host starts under this profile and `dlopen` of a
  system library works under it (both tested, no TDLib needed), but it was **not**
  traced with a real TDLib: see `docs/telegram.md` for what is verified, the trace
  command and what to extend. Landlock cannot restrict TCP to Telegram's
  addresses, only to ports; with a policy proxy handed to TDLib (`apply_proxy`) the
  only peer is the proxy. TDLib needs: read of the library (checked for owner and
  mode before `dlopen`, never bundled), write only to the profile's folder, TCP on
  port 443; no rule or system call was added for it.
- Hardening ideas that were left out: a separate user id for hosts, cgroup limits
  for memory and tasks (they need the service manager), a per-account Secret Service
  collection (needs the keyring side).

## The translation worker (experimental)

`whinchat-translate` (`docs/ai.md`) reads one text at a time over a pipe, runs the external
program `bergamot` on it and writes the translation back. Its profile is
`Profile::translator(models, engine)`:

- Landlock: read-only on the model folder and on the system library folders (the engine is a
  dynamically linked C++ program), `Execute` only on the engine program and the dynamic
  loader, no write right at all except `/dev/null`, and no TCP port, so no network. The
  rules work without ABI 9 (the CI has ABI 8).
- Seccomp, a **deny list** (`SyscallSet::Translator`): everything not listed is allowed,
  because the third-party engine could not be traced in development and an allow list would
  have to be guessed. The list refuses (`EPERM`) sockets, `ptrace`, `process_vm_*`, `mount`
  and the other namespace and administration calls, `bpf`, `perf_event_open`, `kexec`,
  `keyctl`, `io_uring` and similar. The engine child additionally gets `SyscallSet::TranslatorEngine`
  (also no `kill`, `tkill`, `pidfd_*` and `socketpair`), installed between fork and exec.
- `RLIMIT_AS` 8 GiB, `RLIMIT_NOFILE` 64, no core files, not dumpable, dies with its parent; the
  environment is scrubbed and inherited descriptors are closed.
- A request over 96 KiB, text over 64 KiB, an answer over 512 KiB, a wrong frame, a timeout or
  a crash ends the process (the interface kills its process group) and the next request starts a
  new one. A refusal of one request (no model, engine error) keeps it.

Escape test: `crates/whinchat-translate/tests/process.rs` runs the real worker with a hostile
program as the engine and checks that it cannot open a TCP, UDP or unix socket, read a file
outside the model folder or `/etc`, write to the model folder or `/tmp`, start a program, or
signal its parent or `init`. An allow list derived from a trace with the real engine is an open
point (`docs/ai.md`, owner checklist).

## The plugin host process

`whinchat-plugin-host` (experimental, `docs/plugins.md`) runs one WebAssembly plugin in
wasmtime. There is one process per plugin, started by `whinchat_ipc::plugin::PluginProcess`
on the first call. Its profile (`Profile::plugin_host()`) is the decoder's with a longer
call list:

- No Landlock rule at all: no file, no folder, no unix socket, no TCP port. The module does
  not come as a file: the interface reads it from the plugin folder, checks its SHA-256 and
  sends the bytes over the pipe (the process checks the hash again). Wasmtime compiles it
  inside the sandbox.
- Calls: the common core of the host list (memory, futex, time, signals, exit) and nothing
  of the file, socket, event and pipe groups. The additions over the decoder are what a JIT
  needs: executable mappings (`mprotect`), signal handlers and an alternate stack for traps
  (`rt_sigaction`, `rt_sigreturn`, `sigaltstack`), threads (`clone` with `CLONE_THREAD`:
  the epoch timer; `clone3` answers `ENOSYS`) and `nanosleep`. Derived with the tracer
  (`TRACE_BACKEND=plugin`) on the real process running every request type. Wasmtime is
  configured without `memfd_create` (`memory_init_cow(false)`), so no anonymous file is
  needed either.
- Limits: `RLIMIT_NOFILE` 16, `RLIMIT_AS` 4 GiB (soft), no core files, not dumpable, dies
  with its supervisor; inside it the runtime's own limits (fuel, epoch time, 16 MiB of
  memory, output and log caps, 4 `http_get` calls).
- The plugin's `http_get` is a request over the pipe. The interface's broker checks the
  permission, the host list and the size and does the HTTPS request; the process never
  opens a socket. See `docs/plugins.md`.
- A crash, a kill by the filter, a timeout or a protocol violation ends the process and
  marks the plugin failed; the next start waits for an exponential backoff (2 s, doubling,
  at most 60 s) and after 5 failures in a row only the user's "Try again" starts it.

Escape tests: `tests/escape.rs` (`the_plugin_host_*`) and
`crates/whinchat-plugin-host/tests/process.rs` (the real process). A hostile process is
simulated in `crates/whinchat-ipc/tests/plugin_hostile.rs`.
