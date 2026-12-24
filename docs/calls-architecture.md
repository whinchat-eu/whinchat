# Calls: architecture and decisions

Status: **audio and video engine built (Opus, VP8), signalling for Matrix and Talk.** The protocol, the state machine, the
sandboxed media process, the hub and the demo exist and are tested. The media process contains a
real WebRTC engine (str0m with Opus audio, section 4) that two instances of the process have been
shown to carry a call with, under the real sandbox, over an in-memory network. The network pump in
the interface process and the devices exist; the Matrix backend carries the signalling of
one-to-one calls (`docs/matrix.md`). Video (VP8, section 7) is negotiated at the start of a call. This document says
what was decided, why, and what the next steps are. Facts about third-party projects were read in
December 2026 and will age; check them again before building on them.

## 1. Decision in short

| Question | Decision |
|---|---|
| WebRTC stack | **str0m** (sans-IO Rust), inside a separate sandboxed program `whinchat-media`. |
| Who owns the sockets | **The interface process**, never the media process. It opens each socket only after the proxy, `deny_hosts` and "hide my address" rules allow it, and moves opaque datagrams to and from the media process. The media process has no network syscall at all. |
| Capture and playback | **In the interface process**, after the person accepted. Raw frames cross a small, length-checked pipe. |
| Codecs | Opus for audio; VP8 for video (mandatory in WebRTC, pure Rust, `docs/video-codec.md`); VP9, AV1 and H.264 later. |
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
| Packaging | `cargo` only; its default crypto crate pulls a C build (`aws-lc-sys`) only to create the certificate, which we replaced (section 4) | `cargo` only | System GStreamer, plugins (`-bad`, `-good`, `libnice`), Flatpak runtime has them | No distro packages, own toolchain | `cargo`/C++ |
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

* **The TURN client is ours** and lives with the network pump in the interface process (section 5):
  relayed candidates reach the engine through `Command::AddLocalCandidate`, the engine sends
  from the relayed address through the pump's socket. str0m has none.
* **Video encode and decode** are ours too; see section 7 and `docs/video-codec.md`.
* **str0m's DTLS** (`dimpl`) is young and has not been audited as far as we could find. The
  cryptography underneath is RustCrypto (pure Rust); DTLS *handshake logic* is the part to watch.
  DTLS-SRTP is transport protection only, which is why the interface never calls it end-to-end.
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
bytes after a message are refused. The sound and the pictures (`pcm`, `i420`) are written as one
block of bytes, not as a sequence of single bytes; in postcard both look the same on the pipe, so
this is no change of the protocol, but a picture is copied in one go (in a debug build 0.6 ms
rather than 10 ms to write and read a 320 × 180 frame). The process says `Event::Ready { protocol, sandbox }` first; a
different protocol version or a first message that is not `Ready` ends the session. Every
command and event has a `validate()` that checks shapes and limits (frame sizes against track and
format, strings against length and charset, sessions against `MAX_SESSIONS`).

Commands to the process: `Open`, `CreateOffer`, `CreateAnswer`, `SetRemote`,
`AddRemoteCandidate`, `EndOfRemoteCandidates`, `SetMute`, `SetVideoEnabled`, `Frame`,
`NetOpened`, `NetFailed`, `NetRecv`, `NetClosed`, `GetStats`, `Close`, `Shutdown`, and, appended
for the network pump, `AddLocalCandidate`, `RestartIce` and `LocalGatheringDone`. Events from the process: `Ready`, `Sdp`, `LocalCandidate`, `EndOfLocalCandidates`, `State`,
`Security`, `Frame`, `Stats`, `NetOpen`, `NetSend`, `NetClose`, `Error`.

`AddLocalCandidate { session, socket, candidate }` is how the interface hands the engine a local
candidate it gathered itself, above all a **relayed** address that its network pump got from a
TURN server (the process has no socket and cannot). `socket` is a number the interface chose
from `EXTERNAL_SOCKET_BASE` (2^31) up; the process numbers its own `NetOpen` requests below it.
Datagrams whose source is that candidate's address leave as `Event::NetSend` on that socket
(the pump wraps them for the relay), and `Command::NetRecv` on it counts as received *at that
candidate's address*. The engine signals the candidate to the peer with `Event::LocalCandidate`
like every other one, so the hub does not need a second path. A server-reflexive candidate
names the socket of its base. Under `relay_only` the engine refuses anything but relayed
candidates (`PolicyViolation`). `LocalGatheringDone { session }` tells the process that the pump
has no more to add: only then (and when its own sockets are done) does the process send
`EndOfLocalCandidates`, so a session with STUN or TURN servers does not claim the end of its
candidates before the relayed ones are in. `RestartIce { session }` is for a changed network: the engine
asks for fresh sockets, drops the old ones' candidates and answers with a new offer.
The protocol version is 2 since these three were added (and `MediaError::Unsupported`).

Remote SDP and candidates are **validated before an engine sees them** (`sdp.rs`): size and line
limits, only `UDP/TLS/RTP/SAVPF`, a DTLS fingerprint is mandatory, no SDES keys, unknown
attributes are dropped, the output is a re-serialised sanitised form, not the peer's text.
Candidate addresses with loopback, link-local, unspecified, multicast or broadcast values, the
metadata services of cloud platforms (`169.254.169.254`, `fd00:ec2::254`, `fd20:ce::254`,
`100.100.100.200`, `192.0.0.192`, `168.63.129.16`, also as IPv4-mapped or NAT64 addresses), port
0 or host names are refused, in both directions (a local address of that kind is never announced
either); `.local` (mDNS) candidates are dropped because they cannot be resolved safely here.
**Data channels are refused**: the engine carries none. The validator sets the port of an
`m=application` section of a peer to 0 (rejected) and takes its `mid` out of the BUNDLE group;
the media server then hands the engine the SDP without that section (str0m would set up SCTP for
it even with port 0) and puts it back, rejected and at its place, into the engine's answer (an
answer keeps the media lines of the offer). No SCTP association is ever set up, so SCTP is never
parsed for a peer. A browser that offers a data channel next to the audio still gets the audio.

Media frames are rate-limited in the process (a token bucket; drops are counted in the stats and
frames are dropped, never queued, when the interface cannot keep up). Audio is mono PCM, signed
16 bit little endian at 48 kHz in 10, 20, 40 or 60 ms frames; video is I420 with even sides of 16
to 1920 pixels and at most 1920×1080 pixels in all (a portrait 1080×1920 is allowed).

### The real engine

`WebRtcEngine` (`crates/whinchat-media/src/webrtc.rs`, Cargo feature `webrtc`, on by default for
the program `whinchat-media`, which does not build without it) implements `MediaEngine` with
str0m 0.26. The interface crate depends on `whinchat-media` with the `client` feature only, so no
engine code is linked into the interface process.

* **Input**: every command passes the pipe checks and the SDP and candidate validator before the
  engine sees it. The engine rewrites the `o=` line of what it produces to `o=- ...`, so the
  library name and version are not sent to the peer.
* **Sockets**: none. The engine asks for one host socket (`NetOpen`), learns its concrete address
  from `NetOpened`, and advertises it as the host candidate. Datagrams leave as `NetSend` and
  arrive as `NetRecv`; the engine drops datagrams over 2048 bytes, to port 0, to an address the
  validator refuses, or from a socket nobody opened. With `relay_only` it asks for no host
  socket at all, refuses every candidate that is not relayed (`PolicyViolation`) and ends the call
  with `NetworkBlocked` when no TURN server was configured.
* **Candidates from outside**: the interface's pump gathers server-reflexive and relayed
  candidates itself and passes them with `AddLocalCandidate { socket, candidate }`, using socket
  ids from `EXTERNAL_SOCKET_BASE` (2^31) upwards, so they never collide with the engine's own.
  Datagrams on such a socket count as received at that candidate's address. When the pump has
  nothing more to gather it sends `LocalGatheringDone`; the engine emits
  `EndOfLocalCandidates` once its own sockets answered and (no ICE servers were configured or the
  pump said it is done). `RestartIce` makes the engine close its own sockets, gather again and send
  a new offer; the interface sends it after a changed network or a long outage.
* **Security level**: always `TransportOnly` (DTLS-SRTP). Nothing here can say `EndToEnd`.
* **Cryptography**: str0m's default crypto crate would pull a C library (`aws-lc-sys`) only to
  create the DTLS certificate, and that library needs system calls the sandbox forbids. The glue
  to RustCrypto (SRTP AES-CM and AES-GCM, SHA-1, SHA-256, the DTLS crypto interface; MIT or
  Apache-2.0, from `str0m-rust-crypto`) is therefore kept in `src/crypto/`, with a small own
  generator for the self-signed P-256 certificate (`cert.rs`; keys from `getrandom`). The build
  has no C code (`cargo tree -p whinchat-media -i aws-lc-rs` finds nothing).
* **Lost route**: str0m's own timers notice a dead route after about ten seconds (five STUN
  retransmits). Besides that the engine reports `Disconnected` after 8 s without any datagram
  while media was up, and `Connected` again when datagrams return. A short blackout heals itself;
  if the route stays dead past the ICE timeout the call needs `RestartIce` from the interface
  (tested both ways).
* **Audio** (`src/audio.rs`): Opus through `rusty-opus` (pure Rust, BSD-3-Clause), 48 kHz mono,
  20 ms frames, voice mode, in-band FEC on. Incoming RTP is reordered by str0m; the receiver
  conceals up to five missing frames (loss concealment or the FEC of the next packet), treats a
  longer gap as a pause, and keeps at most half a second of decoded audio (more is dropped and
  counted). Packet length and the Opus table of contents are checked before decoding. The bitrate
  follows the loss that the peer reports (32, 28, 24, 16 kbit/s and the expected loss up to 30 %).
* **Video**: VP8 in a video session, see section 7.
* **Statistics**: round trip, lost packets, path kind (direct or relayed), bytes and the
  frame counters, from str0m's reports.

### Sandbox profile `media`

Same recipe as the image decoder (`docs/sandbox.md`): Landlock with no file and no network
right, seccomp with kill on anything outside a short list, `no_new_privs`, non-dumpable,
closed inherited descriptors, scrubbed environment, `RLIMIT_AS` 2 GiB and 16 descriptors. The list
is the decoder's plus `ppoll`, `clock_gettime` and `gettid` (and `poll` on x86-64). **No socket, no `openat`,
no `execve`, no `clone`, no `ptrace`, no executable memory** (`mmap` and `mprotect` only without
`PROT_EXEC` once the filter is on; see `docs/sandbox.md`). A process that cannot apply the sandbox does not start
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

### What exists

The pump lives in `crates/whinchat-gui/src/core/hub/calls_net.rs` (with `gate.rs`, `io.rs` and
`relay.rs`), the STUN and TURN client in the crate `whinchat-stun`.

- **`whinchat-stun`** is sans-IO: it consumes and produces bytes and timer deadlines and owns no
  socket. It speaks RFC 8489 and RFC 8656 (Allocate with long-term credentials, Refresh,
  CreatePermission, ChannelBind, Send and Data indications, ChannelData) over UDP and over a byte
  stream (TCP, TLS), with IPv4 and IPv6. It answers 401 and 438 with a new nonce, treats 437 and
  other errors as failures, retransmits over UDP (500 ms, doubling, six times) and times out on
  streams after 20 s. Parsing is strict and bounded (messages up to 33 KiB, 24 attributes, 32
  pending requests, 32 peers); a success response to a signed request is only believed when its
  message integrity verifies. The fuzz target `stun_turn_parse` covers the parser, the stream
  decoder and the client state machine. Credentials are never logged (`Debug` hides them).
- **`Gate`** (`gate.rs`) applies the three rules above to a target address and to each datagram
  destination, using `whinchat_plugin_net::Egress` (the same decision as for plugin HTTP).
- **`Dialer`** (`io.rs`) is the only code that opens a socket. A test replaces it with a loopback
  fake. Through a proxy it sends `CONNECT` (strict: status 200, no bytes after the header, header
  at most 8 KiB, Basic login if configured).
- **`Pump`** tracks the sockets of each call (at most 16, of them at most 2 relays). The engine may
  only open sockets to hosts and ports that appear in the call's ICE server list. When a call
  closes, the pump closes every socket and releases each relay allocation (refresh with
  lifetime 0).
- **Destinations.** A datagram of the media process goes, directly or through a relay, only to a
  *peer* of its session: an address of a candidate of the other side that the interface accepted
  (from the remote SDP or a trickled candidate, see below; at most 256 per ICE round, the round
  before an ICE restart stays allowed until the next restart, at most 16 rounds per session), or an
  address that sent the session an ICE check (a STUN Binding request; a peer-reflexive candidate,
  RFC 8445 section 7.3.1.3, which a peer behind a NAT that maps per destination needs; from a
  private network only under the rule for private candidates below). A socket
  to a call server sends only to that server. Everything else the process asks for is dropped
  and counted (`Pump::dropped`), logged once per session and kind, and as counts when the session
  closes, never with content or address.
- **Send budget.** Per call (the sessions of the participants of a call through a media server
  share it) a token bucket of 4000 packets and one of 4 MiB per second, holding one second.
  Audio needs about 50 packets of 100 bytes per second; video at 2.5 Mbit/s with its
  retransmissions about 300. What is above is dropped, as on a full link.
- **Candidates of the other side** (`hub/calls_net/peers.rs`), checked in the interface before the
  engine sees them: never loopback, link-local, unspecified, multicast, broadcast or a metadata
  service (whatever type the line claims); a private address (RFC 1918, carrier NAT
  `100.64.0.0/10`, unique-local `fc00::/7`) only when the account's own server resolves to private
  addresses only (a company or home server), or the person allowed it for the account
  ("Calls: allow peers in the local network", default off, never exported). Otherwise a
  participant could make this device send connectivity checks into its own network. A refused
  candidate is left out of the SDP or not forwarded; one bad candidate does not end the call.
  Peers on the same LAN still reach each other through their public (reflexive) or relayed
  candidates where the router allows it.

TLS for `turns:` is done by the interface, with the profile's TLS configuration
(`whinchat_tls::client_config`), not in the media process: the engine sees a plain byte stream.
This keeps certificate stores and the TLS stack out of the sandbox.

A call whose network rules leave no way ends as `EndReason::NetworkBlocked`. The call log keeps
the reason (`NetBlock`: denied host, proxy required, broken proxy setting, a proxy that cannot
carry UDP, an address that is not allowed, no relay, direct connection forbidden) and the interface
shows it in the person's language. `CallRow::route` says whether the connection is direct or
relayed (unknown until the first statistics arrive) and `CallRow::hide_ip` whether the setting
applied. As a second line of defence a call under "Hide my IP address" whose engine reports a
direct path ends as blocked.

### Relay candidates

With a TURN server the pump allocates on the relay, then hands the relayed address to the engine
as a local candidate that is bound to the pump's own socket id (ids from `0x8000_0000` up, so
they never clash with the engine's). The engine sends through it with `NetSend { socket, to }`
and receives with `NetRecv { socket, from }`; the pump wraps and unwraps TURN framing and creates
permissions and channels on demand. The candidate carries no related address (`raddr 0.0.0.0
rport 0`), and the mapped address of the allocation is never passed on, so under "Hide my IP
address" the peer does not learn this device's address from the candidate either.

The pump makes one allocation per way the account's server names (UDP, TCP, TLS; at most three,
`MAX_RELAYS`), as browsers do, so that a network that drops UDP or blocks the TURN port still has
`turns:` (often on 443). The candidate's priority prefers the relay reached over UDP, then TCP,
then TLS (local preference 65535, 65534, 65533): a stream adds latency and stalls on a lost
segment. The relayed address itself is always UDP.

The hub starts this gathering only when it is switched on (`NetSetup::gather`), because the
engine needs one command that does not exist yet. The hub side is prepared
(`local_candidate_command` in `hub/calls.rs` returns `None` today). The media pipe expects:

    Command::AddLocalCandidate { session: SessionId, socket: SocketId, candidate: String }

(plus, optionally, a "no more local candidates" command so the engine can finish gathering). The
engine adds the candidate to its agent as a local candidate with that socket id, and from then on
treats `NetSend` and `NetRecv` for that id like any other socket. Without it the call uses the
engine's own sockets (`NetOpen`) and the rules above apply to them.

Two more checks sit behind the media process. Under "Hide my IP address" the pump does not even
let it open a socket to a STUN server of the ICE list (only to relays), and the interface refuses
to forward an SDP or a candidate that names a host or reflexive candidate (or one it cannot read):
the call then ends as blocked for privacy instead of telling the peer an address of this device.

### Hosts a call contacts

Only the ICE servers that the account's own server hands out (STUN, TURN) and the addresses of
the peer's candidates. Nothing else; no public STUN server is built in. Over a proxy (or with
"Hide my IP address") only the relay and the proxy are contacted. An ICE server in a private
network (RFC 1918, carrier NAT, unique-local) is used only when the account's own server resolves
to private addresses only (`Gate::private_servers`; the person's switch for private peers does
not widen this); loopback, link-local and metadata addresses never, and `deny_hosts` and the proxy
rules apply as for any server.

The one host candidate this device offers is the address of the interface of the default route
(the pump binds its direct socket toward a documentation address of the STUN server's family,
`192.0.2.1` or `2001:db8::1`, never toward the STUN server itself), so an address of a container
bridge, a VPN or another interface is never offered. The reflexive candidate names it as its
related address.

### Residual risks

- A compromised engine can send datagrams only to the peers of its call (the accepted candidates
  and addresses that sent an ICE check) and its call servers, within the send budget. It can
  still put what it wants into those datagrams (to the peer, which already gets the media) and
  could, if it ran its own TURN client over a server socket, name relay peers inside the TURN
  messages, which the pump does not read (the engine has no TURN client today; the pump does
  TURN). An ICE check from a forged source address makes that address a peer; only the peer
  knows the port, and the budget bounds what goes there.
- ICE servers on a private network are reached only when the account's server is in a private
  network too: a TURN server inside a company network behind a public account server is not
  reached. Peers on a private network are (under the rule for private candidates above).
- A relay allocation lingers on the server for up to two seconds after the call ends.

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
* **Screen**: Qt Multimedia's screen capture on a Wayland session, which runs the
  `xdg-desktop-portal` ScreenCast flow and reads the PipeWire stream; the portal asks the person
  which monitor or window, every time. Any other platform is refused (X11 would be read without
  asking). The capture is built and tested with a fake portal (`core/devices/screen.rs`, notice
  and closing rules in `docs/screen-sharing.md`); its pictures go out on the video track of a
  video call (section 7).
* **Playback**: decoded PCM from `Event::Frame` goes to the speaker (and, as the reference, to the
  echo canceller); decoded pictures go to the call window (`calls.frames`, `core/callframe.rs`).
* **Threads**: Qt devices live on the Qt thread. The proxies that the host holds only write what
  they *want* (open with this id, closed) and move samples through bounded buffers; the Qt thread
  makes it so and reports failures back. A device that the host closed is closed on the Qt thread
  at the next turn of its event loop.

Every device sits behind a trait so tests and `--demo` use synthetic sources only; no test opens
a real microphone, camera or screen.

## 7. Codecs

* **Opus** is mandatory in WebRTC and the only audio codec we offer. It is built (section 4).
* **VP8** is mandatory too and has a clean royalty-free licence. It is the video codec, built
  with two pure Rust crates in the media process: `vp8-encoder` and `fabric_vp8` (the decoder,
  no `unsafe`). Why these and not libvpx, H.264 or AV1: `docs/video-codec.md`. The code is
  `crates/whinchat-media/src/video.rs`; the engine wiring is in `webrtc.rs`.
  * **Sections.** A video session (`CallKind::Video`, allowed by the policy) offers one VP8
    video section next to Opus, with NACK, PLI, FIR and transport-wide congestion control. An
    audio session enables no video codec, so a peer's video section is answered as refused;
    `SetVideoEnabled(true)` and a camera frame are `Unsupported` there (no renegotiation).
  * **One track for camera and screen.** Camera pictures go out while the camera is on
    (`SetVideoEnabled`). A screen picture (`Track::Screen`, needs `MediaPolicy::allow_screen`)
    takes the track: camera pictures wait until no screen picture came for one second. A change
    of source or size starts with a keyframe. Received pictures always come out as
    `Track::Camera`: the peer's stream does not say what it shows.
  * **Camera off** leaves the peer a black keyframe at the last size, not the last face.
  * **Limits before decoding** (`docs/video-codec.md`): 512 KiB a frame, a keyframe header with a
    picture of 16 to 1920 pixels a side and at most 1920 × 1080 pixels (portrait allowed), 30
    decoded frames a second (burst 10); after a gap or a refused frame only a keyframe is
    decoded. What is dropped is counted in `frames_dropped`. We send at most 30 frames a second,
    camera up to 1280 × 720, screen up to 1920 × 1080; a larger picture is `BadFrame`.
  * **Keyframes.** A peer's PLI or FIR makes the next frame a keyframe, but keyframes come at
    most every 300 ms (a keyframe costs several frames' bits and rate control never skips one, so
    a peer asking with every frame would multiply our rate); one comes every 300 frames anyway. A frame we cannot use asks the peer for one (PLI, else FIR), at most every
    300 ms.
  * **Bandwidth.** str0m's TWCC estimate (or a peer's REMB) less 48 kbit/s for audio is the
    video budget (start 300 kbit/s; at most 1.5 Mbit/s camera, 2.5 Mbit/s screen). The encoder
    follows it; when a picture would get fewer than 0.04 bits a pixel at 30 frames a second,
    it is sent at half, then a quarter of each side; below 30 kbit/s no video is sent at all.
    Audio is never paced and goes first.
  * **Tests** (`tests/loopback.rs`, `tests/process.rs`, unit tests in `video.rs`): pictures both
    ways next to the tone; 600 ms of lost video brings a keyframe and the picture back; a link of
    400 kbit/s brings the rate below it while the tone stays clean; the rate grows on a wide
    link; camera off and on; the screen takes the track and its pictures stop within the send
    queue (at most 0.6 s measured at a low rate) after the stop; two real processes carry video
    under the sandbox; hostile frames are refused before the decoder. The fuzz target
    `media_video` runs str0m's depacketizers and our checks and decoder.
  * **Against real browsers** (`scripts/interop-integration.sh`, `docs/calls.md`, "Interop with
    web clients"): Element Web and Talk's web client in a headless Chromium call a core and are
    called by it; sound and VP8 pictures are measured both ways. Not tested there: screen
    sharing, muting, video added to a running call. Talk's
    web client shares the screen on a separate connection of its own; ours arrives where the
    camera was. Neither service tells our program that the peer switched the camera off (a
    black picture or a frozen one is what is seen).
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

Timers: ringing 45 s, calling 60 s, connecting 30 s, reconnecting 30 s, ICE restart 8 s
(configurable, `Timeouts`).

### ICE restart after a long outage or a changed network

The engine heals a short outage itself. When the route of a media session stays lost (the
engine reports `Disconnected`) for the ICE timeout (8 s, `Timeouts::ice_restart`), the hub
asks for a restart, **once per outage** (an outage ends when the session is `Connected` again;
a new outage is a new episode). Rules:

* **Only the side that offers.** The caller of a one-to-one call, and the call's own session in
  a call through a media server (the server offers each participant's session): that side sends
  `RestartIce { session }`, the engine answers with a new offer (`Event::Sdp`), the hub sends it
  as a normal `CallSignal::Offer`, and the peer's hub answers it like any offer (`SetRemote` and
  `CreateAnswer`, already the path of the first offer). The answering side never restarts, so
  there is no glare. A lost session of another participant in a group call is not ours to restart
  (nothing asks the media server for a new offer; Talk's `requestoffer` is not wired). Only the
  sessions that lost their route are looked at; the others are left alone.
* **Only for a living call** (active or reconnecting) and **only when the backend can carry a
  new offer**: `Capabilities::call_reoffer`. Talk on its own signaling has it (the second offer
  goes to the same peer with the same connection id; the hub's own answering path takes it, the
  interoperation with Talk's web client was not tried); Matrix has it (the new offer and its
  answer travel as `m.call.negotiate`, `docs/matrix.md`); Talk through a signaling server (HPB)
  does not (nothing was tried there). Without
  the capability nothing is sent and the engine is left alone (a restart that cannot finish
  would throw the old routes away for nothing): the call goes on until the reconnect timer
  (30 s) ends it as `Timeout`. If the backend refuses the new offer anyway, the call does not
  end by itself either; the reconnect timer decides.
* **The network rules hold.** Before the restart the pump releases the allocations it made (the
  relayed and reflexive sockets; the engine is told with `NetClosed`) and gathers again with the
  gate of the session: "hide my IP address", a required proxy and the deny list are applied as
  for the first gathering, and a candidate of a released allocation is dropped. The engine
  closes its own sockets itself. The hide-address check on every outgoing SDP and candidate
  applies to the new offer too.
* **A changed network restarts at once.** A watcher in the interface process
  (`core/netwatch.rs`, trait `NetWatch`) reports a changed address or route (another Wi-Fi, a
  cable, a VPN up or down) and a wake-up from standby. The hub waits until a burst of changes is
  over (1.5 s after the last one, at most 6 s after the first), then restarts every session that
  the rules above allow (the side that offers, a living call, `call_reoffer`), without waiting
  for the outage timer. A session that still has no route gets a fresh outage clock, so a
  restart on a network that was not ready yet is tried once more after the ICE timeout. The
  answering side does not restart (no glare); its changed address is healed by the caller's
  outage timer, as before.
* **The system's watcher** needs no privilege, no bus and no socket: only while a call has
  media it reads `/proc/net/route`, `/proc/net/if_inet6` and `/proc/net/fib_trie` once a second
  and compares a hash of them (an address lifetime that is refreshed does not show in these
  files, a new or vanished address or route does); a wake-up shows as the boot clock
  (`/proc/uptime`, which counts the time asleep) running more than 3 s ahead of the monotonic
  one. Nothing of it is kept, logged or sent. It runs only in a real run on Linux; `--demo` and
  every test have none or the fake (`netwatch::Fake`). Chosen over netlink and over
  NetworkManager or logind on D-Bus because it needs no new dependency and no bus, works the
  same inside a Flatpak, and costs nothing while no call runs; the price is up to a second of
  delay. A restart when nothing relevant changed (a container's bridge coming up) costs one
  renegotiation and no media.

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
  sessions. The hub keys its routes by `(call, peer)` for that (done with the Talk backend:
  `CallEvent::MediaServer` marks a call whose media goes through a media server; the `peer` of
  a signal then names the participant's session, an empty peer is the call's own published
  session). `CallInfo::group` and `CallEvent::PeerJoined`/`PeerLeft` carry the roster. See
  `docs/talk.md`.
* **Matrix backend** (done for 1:1, `docs/matrix.md`): `m.call.*` events through the same
  methods, `call_audio` and `TransportOnly`. The offer is the invitation, so `start_call` only
  makes the call and the invitation leaves with `send_call_signal(Offer)`. MatrixRTC with a
  LiveKit server for groups is a further engine concern (a SFU session) and is **not built**:
  it needs a LiveKit client (SFU WebSocket signalling, publisher and subscriber peer
  connections, simulcast, data channels, frame keys), advertised only when it works; the
  backend reports a room call as a hint. Matrix end-to-end calls (`m.call.encryption_keys`) would
  set `call_security` to `EndToEnd` and report it with `CallEvent::Security` when keys were really
  exchanged; the engine has no frame keys, so they are not exchanged and an encrypted *room* is
  still a `TransportOnly` *call*.
* **Calls this program cannot join (hints)**: `CallEvent::Notice(CallNotice { conversation,
  kind, peer, what })` with `NoticeKind` `Ringing`, `InProgress`, `Ended`, `Missed` is information
  only: it has no call id, never enters the call book, never opens a session or a device, and the
  interface offers no accept or decline for it ("incoming call on Teams: answer in the Teams
  app"). The hub keeps the newest hint per conversation (at most 20) in `CallsView::notices`;
  lock, panic and sign-out forget them. Teams (`Event/Call` chat messages) and Telegram
  (`updateNewCall`, `updateCall`, `messageCall`) report hints and keep their call capabilities
  off; Matrix reports MatrixRTC member events so.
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

## 11. Next steps

Done: the engine with Opus audio (steps 1 and 2 of the earlier plan, without the TURN client),
its loopback tests, the two-process test under the real sandbox and a fuzz target for datagrams
(`media_net_recv`).

1. The network pump and the TURN client in the interface process (section 5), with tests against
   `deny_hosts`, a required proxy and relay-only. The engine's side of it is finished
   (`AddLocalCandidate`, `LocalGatheringDone`, `RestartIce`).
2. Capture and playback behind device traits, portals for screen sharing, release on lock.
3. Done: the hub sends `RestartIce` when `Disconnected` lasts longer than the ICE timeout and
   at once on a changed network or a wake-up (see "ICE restart after a long outage or a changed
   network"); Matrix carries it with `m.call.negotiate`.
4. Done: video (section 7). Open: video added to a running call (renegotiation, Talk and
   Matrix), the camera portal for the Flatpak. Done: tests against real browsers (Element Web,
   Talk's web client; `scripts/interop-integration.sh`).
5. Re-check the licence and maintenance facts of this document.

## 12. Deliberately not done

* No recording and no call content in logs, ever.
* No fall-back to a direct connection when "hide my address" or a required proxy forbids it.
* No `EndToEnd` unless a backend negotiated keys.
* No mDNS candidates, no loopback or link-local candidates, no SDES keys, no plain RTP.
* No device access from the media process; no network access from the media process.
* No WebRTC engine in the interface process and none inside a backend host process.
