# Calls: architecture and decisions

Status: **foundation only.** The protocol, the state machine, the sandboxed media process with
a synthetic engine, the hub and the demo exist and are tested. No real WebRTC engine is built in
yet and no backend offers calls yet, so a real run cannot place a call. This document says what
was decided, why, and what the next steps are. Facts about third-party projects were read in
December 2026 and will age; check them again before building on them.

## 1. Decision in short

| Question | Decision |
|---|---|
| WebRTC stack | **str0m** (sans-IO Rust), inside a separate sandboxed program `whinchat-media`. |
| Who owns the sockets | **The interface process**, never the media process. It opens each socket only after the proxy, `deny_hosts` and "hide my address" rules allow it, and moves opaque datagrams to and from the media process. The media process has no network syscall at all. |
| Capture and playback | **In the interface process**, after the person accepted. Raw frames cross a small, length-checked pipe. |
| Codecs | Opus for audio; VP8 for video first (mandatory in WebRTC), VP9, AV1 and H.264 later. |
| Encryption shown | Honest: `None`, `TransportOnly` (DTLS-SRTP up to the service), `EndToEnd` only when a backend negotiated keys. The media process can never claim `EndToEnd`. |
| Backends | A trait capability (`Capabilities::call_*`, `Backend::start_call` and friends). Interfaces hide what a backend cannot do. |

## 2. What the stack has to do

* Be licensed compatibly with GPL-3.0-or-later and be packageable as Flatpak, Arch and Debian
  without a toolchain nobody has (no multi-hour C++ builds, no vendored forks).
* Run in a process that has **no files and no network**, so that a parser bug in a hostile
  offer, a STUN packet or an RTP stream cannot reach tokens, the key store or messages.
* Let us decide, for every single socket, whether it may exist. `require_proxy` and `deny_hosts`
  are promises to the organisation that run through the whole program; WebRTC must not be the hole.
* Do ICE (host, server-reflexive, relayed), TURN over UDP, TCP and TLS, DTLS-SRTP, Opus, and
  one video codec, with data channels and simulcast as nice-to-have.
* Be maintained, and be written in a memory-safe language, because it parses everything the
  other side sends.

## 3. The candidates

| | str0m | webrtc-rs (`webrtc`, `rtc`) | GStreamer `webrtcbin` | libwebrtc (Google) | libdatachannel, Pion |
|---|---|---|---|---|---|
| Language | Rust, `#![forbid(unsafe_code)]` | Rust | C (GLib), plugin in gst-plugins-bad | C++ | C++ (MPL-2.0), Go |
| Licence | MIT OR Apache-2.0 | MIT OR Apache-2.0 | LGPL-2.1-or-later | BSD-3-Clause | MPL-2.0, MIT |
| Style | **Sans-IO**: it takes bytes and time in, gives bytes and events out; no sockets, no threads, no clock of its own | Async layer over a sans-IO core (`rtc`); the async crate owns UDP sockets and tasks | Pipeline element; ICE by libnice, DTLS by OpenSSL, SRTP by libsrtp; owns its sockets | Owns everything | Own sockets |
| Control of every socket | **Complete**: we write the sockets | Possible with the `rtc` core; the async `webrtc` crate opens its own sockets | Poor: libnice opens and manages sockets, proxy support is partial (HTTP proxy for TURN over TCP only) | None | Poor |
| Sandbox with no network syscalls | **Yes** | Only with the sans-IO core | No | No | No |
| TURN client | **Not included** (needs one; RFC 8656 is small) | Included (`rtc-turn`, TLS behind a feature) | Through libnice | Yes | Yes |
| Media capture, encode, decode | None (packetizes and depacketizes; codecs are ours) | None in the crate | Whole pipeline | Yes | Partly |
| SDP, ICE, DTLS-SRTP, data channels, simulcast, NACK, bandwidth estimation | Yes | Yes | Yes | Yes | Mostly |
| Maintenance (read Dec 2026) | One main maintainer, regular releases (about monthly), DTLS is its own young crate (`dimpl`) | Several contributors, sponsor-driven, breaking minor releases, older DTLS crates had advisories | Large project, slow release cycle for `-bad`, distro-packaged | Very active, huge | Active |
| Packaging | `cargo` only; default crypto backend pulls a C build (`aws-lc-sys`, already in our tree through `rustls`) | `cargo` only | System GStreamer, plugins (`-bad`, `-good`, `libnice`), Flatpak runtime has them | No distro packages, own toolchain | `cargo`/C++ |
| Attack surface in the sandbox | Small, memory-safe | Memory-safe, larger | C parsers, large | C++, large | C++ / Go runtime |

Why not the others:

* **webrtc-rs** is a fine project, but its convenient async layer owns the sockets. To get the
  same isolation we would use its sans-IO core, whose API is newer and changes more often than
  str0m's. It remains the **fallback** if str0m's single-maintainer risk materialises: the
  engine sits behind a trait (`MediaEngine`), so swapping it touches one module.
* **GStreamer `webrtcbin`** brings capture, codecs and rendering in one box, which is attractive,
  but it opens its own sockets (libnice), links OpenSSL and libsrtp, and cannot run in a process
  without network access. It also drags a large C media framework into the process that parses
  hostile input. It would be acceptable only for a build that gives up the "no sockets in the
  media process" rule, and that rule is the main thing the architecture buys.
* **libwebrtc, libdatachannel, Pion**: C++ or Go builds that no distribution packages for us,
  and none lets us own the sockets.

Costs of the choice, accepted knowingly:

* **We write the TURN client** (sans-IO, in the media process, RFC 8656 with TLS). First look at
  `rtc-turn` to see whether it can be used standalone; otherwise a small own implementation with
  fuzz targets like the other parsers.
* **Video encode and decode** are ours: VP8 through libvpx (a system library, loaded only in the
  media process) first.
* **str0m's DTLS** (`dimpl`) is young and has not been audited as far as we could find. The
  crypto backend choice (`aws-lc-rs`, or `rust-crypto`) decides which cryptography runs; DTLS
  *handshake logic* is the part to watch. DTLS-SRTP is transport protection only, which is why
  the interface never calls it end-to-end.
* **Bus factor.** One maintainer. Mitigated by the trait and by pinning exact versions.

## 4. Processes and trust

```
 +---------------------------- interface process (whinchat) ----------------------------+
 |  Qt UI    hub / call actor    capture + playback    network pump (all sockets)        |
 |           CallBook state      (Qt Multimedia,        gate: require_proxy, deny_hosts, |
 |           machine, policy      PipeWire, portal)     "hide my address"                |
 +----------------|-----------------------|-----------------------|----------------------+
        backend IPC (existing)     media pipe: stdin/stdout, framed, checked
                 |                                      |
        backend host process                  +---------+-----------+
        (Nextcloud, Matrix, ...)              |  whinchat-media      |  Landlock: no files, no net
        signalling over HTTPS                 |  str0m + TURN + Opus |  seccomp: kill on anything else
                                              |  SDP/ICE validator   |  no tokens, no keys, no messages
                                              +----------------------+
```

* The **backend host** (existing) carries the signalling: it speaks to Nextcloud Talk or Matrix
  with the account's token. It never sees media.
* The **interface process** decides. It owns the call state, the policy, the devices and the
  sockets. It is the only place where "may this call exist" is answered.
* The **media process** sees only what it is handed: configuration, ICE servers (the credentials
  are secret for the length of the call and never logged), remote SDP and candidates, frames,
  datagrams. It has no path to the account, the key store, messages or the profile. It starts
  only after the person pressed answer (or started the call).

### The media pipe

Framing: `u32` big-endian length, then a `postcard` body. The length is checked against
`MAX_FRAME_BYTES` (largest video frame plus 64 KiB) **before** any buffer is allocated; trailing
bytes after a message are refused. The process says `Event::Ready { protocol, sandbox }` first; a
different protocol version or a first message that is not `Ready` ends the session. Every
command and event has a `validate()` that checks shapes and limits (frame sizes against track and
format, strings against length and charset, sessions against `MAX_SESSIONS`).

Commands to the process: `Open`, `CreateOffer`, `CreateAnswer`, `SetRemote`,
`AddRemoteCandidate`, `EndOfRemoteCandidates`, `SetMute`, `SetVideoEnabled`, `Frame`,
`NetOpened`, `NetFailed`, `NetRecv`, `NetClosed`, `GetStats`, `Close`, `Shutdown`.
Events from the process: `Ready`, `Sdp`, `LocalCandidate`, `EndOfLocalCandidates`, `State`,
`Security`, `Frame`, `Stats`, `NetOpen`, `NetSend`, `NetClose`, `Error`.

Remote SDP and candidates are **validated before an engine sees them** (`sdp.rs`): size and line
limits, only `UDP/TLS/RTP/SAVPF`, a DTLS fingerprint is mandatory, no SDES keys, unknown
attributes are dropped, the output is a re-serialised sanitised form, not the peer's text.
Candidate addresses with loopback, link-local, unspecified, multicast or broadcast values, port
0 or host names are refused; `.local` (mDNS) candidates are dropped because they cannot be
resolved safely here.

Media frames are rate-limited in the process (a token bucket; drops are counted in the stats and
frames are dropped, never queued, when the interface cannot keep up). Audio is mono PCM, signed
16 bit little endian at 48 kHz in 10, 20, 40 or 60 ms frames; video is I420 up to 1920×1080.

### Sandbox profile `media`

Same recipe as the image decoder (`docs/sandbox.md`): Landlock with no file and no network
right, seccomp with kill on anything outside a short list, `no_new_privs`, non-dumpable,
closed inherited descriptors, scrubbed environment, `RLIMIT_AS` 2 GiB and 16 descriptors. The list
is the decoder's plus `ppoll`, `clock_gettime` (and `poll` on x86-64). **No socket, no `openat`,
no `execve`, no `clone`, no `ptrace`.** A process that cannot apply the sandbox does not start
(fail-closed, exit code 3). Landlock does not filter UDP on current kernels (ABI 8), which is one
more reason the sockets live outside: seccomp alone enforces "no socket" in the media process.

## 5. Sockets and the network pump

The engine says what it wants (`NetOpen { socket, transport, target }`), the interface answers
(`NetOpened` or `NetFailed`) and moves bytes (`NetSend`, `NetRecv`). For each request the pump
applies, in order:

1. **`deny_hosts`** and the organisation's address rules against the target and, for datagrams,
   the destination of each packet (a candidate pair to an address that is denied never gets a
   packet).
2. **`require_proxy`**: UDP cannot go through an HTTP or SOCKS5-without-UDP proxy. When a proxy is
   required and the proxy cannot carry the transport, the answer is `NetFailed { Blocked }`. The
   only way left is TURN over TCP or TLS through the proxy's CONNECT, which the pump can do for
   `turn:?transport=tcp` and `turns:`. If no allowed route exists the call ends with
   `EndReason::NetworkBlocked` and a clear message; it is never silently sent around the proxy.
3. **"Hide my address"**: sets `MediaPolicy::relay_only`. The engine then gathers only relayed
   candidates and refuses to start without a TURN server. The call shows when the connection is
   direct, because then the peer sees this device's address.

Today the hub answers every `NetOpen` with `Blocked`: the pump is the first piece of work for the
real engine. The synthetic engine opens no sockets, so tests and the demo are not affected.

## 6. Capture and playback

Capture runs in the interface process because that is where the desktop portals, PipeWire and Qt
Multimedia live, where the user's permission prompts belong, and because a sandbox with no files
and no sockets cannot open a device at all. Devices are opened **only after the person accepted**
(or the other side answered) and released at hang-up, lock and panic. No recording feature exists.
`docs/device-privacy.md` has the rules, the processing and the bridge API.

* **The host** (`core/devices`): one `DeviceHost` opens and closes every device. The call actor
  tells it after every step which calls are past answering (`sync_calls`); the host opens what
  those need and closes the rest. It is synchronous; `pump()` is called every 20 ms (by the actor
  while calls run, by the interface for the settings test) and returns the frames due and for
  whom. The lock and the panic lock call `lock_down()` synchronously before they return.
* **Traits** (the same pattern as the voice-message recorder): `AudioCapture` (mono 48 kHz
  samples), `AudioPlayback`, `VideoCapture` (I420 within the pipe's limits), `ScreenCapture`, made
  by a `DeviceFactory`. The synthetic factory (a tone, silence, a moving pattern, a fake screen,
  a speaker that keeps what it got) is the default, and the only one that tests and `--demo` get.
  The real factory (`bridge/devices.rs`) is chosen in `main.rs` for a real run.
* **Microphone**: Qt Multimedia `QAudioSource` with a device id, any device format, converted to
  mono 48 kHz by a streaming resampler (windowed sinc), cut into frames of 20 ms. Then, in the
  interface process: echo cancellation, noise suppression, automatic gain (switchable), mute and
  push-to-talk gates. Opus runs in the media process (`rusty-opus`, a pure Rust encoder and
  decoder that the voice messages already use, or libopus).
* **Camera**: Qt Multimedia `QCamera` with `QVideoSink`; each picture is made RGBA, at most
  1280×720, and converted to I420 (BT.601), even sides, within the pipe's limits, before it crosses
  the pipe. The conversions are Rust functions with tests (`core/devices/convert.rs`); the C++ only
  moves buffers.
* **Screen**: `xdg-desktop-portal` ScreenCast with PipeWire (Wayland and X11 alike); the portal
  asks the person which window or screen. Not built yet (the trait and a synthetic screen are).
* **Playback**: decoded PCM from `Event::Frame` goes to the speaker (and, as the reference, to the
  echo canceller); decoded pictures are kept for the call window (`CallDevices.videoUrl`).
* **Threads**: Qt devices live on the Qt thread. The proxies that the host holds only write what
  they *want* (open with this id, closed) and move samples through bounded buffers; the Qt thread
  makes it so and reports failures back. A device that the host closed is closed on the Qt thread
  at the next turn of its event loop.

Every device sits behind a trait so tests and `--demo` use synthetic sources only; no test opens
a real microphone, camera or screen.

## 7. Codecs

* **Opus** is mandatory in WebRTC and the only audio codec we offer.
* **VP8** is mandatory too, has a clean royalty-free licence and a small, well-fuzzed decoder
  (libvpx, loaded only in the media process). It is the first video codec.
* **VP9** and **AV1** next (bandwidth); **H.264** only through a system OpenH264 build because of
  patent licensing, not shipped in our packages.
* Simulcast and SVC are left to group calls through a service's media server.

## 8. The call model in the program

Types live in `whinchat-protocol::calls`:

* `CallId`, `CallDirection`, `CallKind { Audio, Video }`, `CallInfo`.
* `CallState`: `Ringing` (incoming), `Calling` (outgoing), `Connecting`, `Active`,
  `Reconnecting`, `Ended(EndReason)`, `Missed`. Transitions are a table
  (`CallState::apply(CallInput)`) tested exhaustively; an input that does not fit is an error,
  never a silent state change.
* `EndReason`: `Hangup`, `Declined`, `Busy`, `Timeout`, `Failed(CallError)`, `PolicyBlocked`,
  `PrivacyBlocked`, `NetworkBlocked`.
* `CallSecurity`: `None < TransportOnly < EndToEnd`.
* `CallSignal`: `Offer`, `Answer`, `Candidate`, `EndOfCandidates` (strings are untrusted).
* `IceServer { urls, username, credential }`: `Debug` never prints the credential.
* `CallEvent`: `Incoming`, `Remote`, `Signal`, `PeerJoined`, `PeerLeft`, `Security`
  (as `Event::Call`).

Capabilities (`Capabilities`), all default `false` / `None`; `calls` keeps its old meaning
(calendar and meeting links):

`call_audio`, `call_video`, `call_screen_share`, `call_group`, `call_security`.

Backend methods (default `Unsupported`): `start_call`, `accept_call`, `decline_call`, `hangup`,
`send_call_signal` (an empty `peer` is the one other side of a 1:1 call), `call_ice_servers`.
Incoming calls and everything the other side does arrive as `Event::Call`.

### The hub

`core/calls.rs` is pure: the `CallBook` (the calls that exist, one state machine each, at most 8),
the gate (`gate()`: the backend's capabilities first, then policy) and the log (the last 200
entries in memory: who, when, how it ended, how long it carried media; no texts, no media). 
`core/hub/calls.rs` is one task (the *actor*) that handles, in order, the person's commands, the
backend's call events, the media process's events and the timers, so nothing races. It
starts the media process lazily, relays offer, answer and candidates between the backend and the
engine, holds the signals of a call that still rings until it is answered (at most 128), moves
the state machine, closes the media session and tells the backend when a call ends on this side
for a reason the backend does not know (failure, block, timer). A missed call tells nobody.

Timers: ringing 45 s, calling 60 s, connecting 30 s, reconnecting 30 s (configurable).

Policy keys (`docs/enterprise.md`): `calls`, `call_video`, `screen_share`, each `"allowed"`
(default) or `"forbidden"`; forbidding calls removes video and screen sharing too, forbidding
video removes screen sharing. An incoming call under a policy that forbids calls is declined
and logged as `PolicyBlocked`.

### What the lock shows

`CallRow::security` is the strongest level that was really negotiated: the media process
reports `TransportOnly` once DTLS-SRTP is up, a backend reports `EndToEnd` with
`CallEvent::Security` only if it negotiated keys itself. The `security` a backend writes into
`CallInfo` at the start is an expectation and does not count. A call that is only DTLS-SRTP
through a server must never be drawn like an end-to-end chat.

## 9. How the next pieces hook in

* **Nextcloud Talk backend**: implement `start_call`, `accept_call`, `decline_call`, `hangup`,
  `send_call_signal`, `call_ice_servers` (STUN/TURN from the server's settings), and emit
  `Event::Call` from its signalling connection; set `call_audio`, `call_video`, `call_group`,
  `call_screen_share` as the server supports them and `call_security` to `TransportOnly`. Group
  calls through the high-performance backend need **several media sessions per call** (one
  that publishes, one per remote participant that is received): the pipe already allows 32
  sessions, but the hub maps one session to one call today and has to key its routes by
  `(call, peer)` for that. `CallInfo::group` and `CallEvent::PeerJoined`/`PeerLeft` are
  there for it.
* **Matrix backend**: `m.call.*` events for 1:1 through the same methods; MatrixRTC with a
  LiveKit server for groups is a further engine concern (a SFU session), advertised only when it
  works. Matrix end-to-end calls (`m.call.encryption_keys`) set `call_security` to `EndToEnd`
  and report it with `CallEvent::Security` when keys were really exchanged.
* **Interface**: reads `Core::calls_view()` and sends `Command::Call(CallCommand)`. The
  capabilities appear in the account sheet's JSON (`callAudio`, `callVideo`, `callScreenShare`,
  `callGroup`, `callSecurity`) so QML hides what a backend cannot do. Do-not-disturb, focus and
  mute rules decide whether a ring is shown or heard; the hub already logs every call.
* **Privacy**: `Inner::calls_end_all(Block::Privacy)` ends every call for lock and panic; hooking
  it to those two events and to the devices is part of the privacy work. "Hide my address" is a
  `MediaPolicy::relay_only` flag already honoured by the synthetic engine.
* **Packaging**: the program `whinchat-media` is built with the workspace; packages must install
  it next to `whinchat` (it is found with `client::default_exe()`); the Flatpak should use the
  portals for camera and screen (PipeWire socket) and no raw `/dev` access.

## 10. Demo and tests

`whinchat --demo` runs calls through the synthetic engine (a 440 Hz tone every 20 ms and a
320×180 test pattern every 100 ms, no device, no socket): an outgoing call to any chat is answered
by a scripted peer; `WHINCHAT_DEMO_CALL=audio` or `video` makes the first demo account ring once,
a few seconds after start. The post-quantum demo account reports end-to-end protection for its
calls, the others transport only. All of it uses documentation addresses
(`192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24`).

The media pipe and the SDP and candidate validator have fuzz targets (`media_ipc`, `media_sdp`,
`docs/fuzzing.md`). The process tests run the real program under the real sandbox and check
`Seccomp: 2` and `NoNewPrivs: 1` in `/proc`.

## 11. Next steps for the real engine

1. Add `str0m` behind a Cargo feature of `whinchat-media` (`default-features = false`,
   `rust-crypto` or `aws-lc-rs`), implement `MediaEngine` with it and a loopback two-engine test.
   Run `cargo deny` and add the new crates to `THIRD-PARTY-LICENSES.md`.
2. Write the sans-IO TURN client (or adopt `rtc-turn`) with a fuzz target; add the Opus
   encoder and decoder.
3. Write the network pump in the hub (section 5) with tests against `deny_hosts`, a required
   proxy and relay-only.
4. Add VP8 (libvpx) with a frame-size and dimension check against `MAX_VIDEO_*`.
5. Capture and playback behind device traits, portals for screen sharing, release on lock.
6. Re-check the licence and maintenance facts of this document.

## 12. Deliberately not done

* No recording and no call content in logs, ever.
* No fall-back to a direct connection when "hide my address" or a required proxy forbids it.
* No `EndToEnd` unless a backend negotiated keys.
* No mDNS candidates, no loopback or link-local candidates, no SDES keys, no plain RTP.
* No device access from the media process; no network access from the media process.
* No WebRTC engine in the interface process and none inside a backend host process.
