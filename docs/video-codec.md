# Video codec of calls: the decision

Status: **decided and built** (December 2026). Video calls use **VP8**, encoded with the crate
`vp8-encoder` and decoded with the crate `fabric_vp8`, both pure Rust, both only inside the
sandboxed media process `whinchat-media`. How the codec is driven (limits, keyframes, bandwidth)
is in `docs/calls-architecture.md`, section 7. Facts about the crates were read in December 2026
and will age; check them again before an update.

## What the choice had to meet

| Need | Why |
|---|---|
| Memory-safe, or C that is fuzzed hard | The decoder reads bytes a hostile peer chose. It runs in the media process (no files, no sockets, seccomp), but a bug there is still the peer's code running in our process. |
| No executable memory, no threads | The media process has no `clone`, and after start no `PROT_EXEC` mapping is allowed. A codec that wants a JIT or a thread pool does not run there. |
| Licence compatible with GPL-3.0-or-later | The program is GPL-3.0-or-later. |
| Packaging | Arch (`PKGBUILD`), Flatpak on the freedesktop runtime, Debian: no build step that a distribution or the runtime does not have. |
| Interoperation | The peers are browsers (Element Web, Nextcloud Talk in the browser) and their mobile apps. |

## Candidates

| | VP8, pure Rust (`vp8-encoder` + `fabric_vp8`) | VP8, libvpx (C) | H.264 (OpenH264, C) | AV1 (`rav1e` + `dav1d`/`rav1d`) |
|---|---|---|---|---|
| Browsers | **Every WebRTC browser must offer it** (RFC 7742) | same | every browser, but it is optional in the RFC | Chrome, Firefox, Safari 17+; not every mobile app |
| Memory safety | Encoder `#![forbid(unsafe_code)]`; decoder without a single `unsafe` | C, fuzzed by OSS-Fuzz for years | C++, fuzzed | encoder Rust (with assembly), decoder C or a Rust port with much `unsafe` |
| Exec memory, threads | none, none | none; threads optional | none; threads optional | assembly paths; thread pools by default |
| Licence | MIT OR Apache-2.0, with the BSD-3-Clause notice of the RFC 6386 reference decoder | BSD-3-Clause | BSD-2-Clause, **but patents**: only Cisco's binary carries the patent licence | BSD-2-Clause, AOM patent licence |
| Build | `cargo` only | `libvpx` headers and library, `pkg-config`, a binding crate (bindgen or prebuilt) | Cisco binary downloaded at run time, or a source build without the patent cover | `nasm` for speed, a C decoder library |
| Arch / Flatpak | nothing new | `libvpx` (both have it) | `openh264` (Flatpak: an extension) | `dav1d` (both have it) |
| Real-time at 720p, one core | measured: encode about 9 ms, decode about 13 ms per frame | faster | faster | far too slow to encode in software at this size |
| Maturity | young (0.1), small, single authors | the reference | mature | mature |

## Decision

**VP8 through the two pure Rust crates.** VP8 is the one codec every browser peer must accept,
the crates add no C build requirement, need neither executable memory nor threads, and the
decoder that meets the hostile bytes has no `unsafe` code at all. Our own code checks every
frame before it reaches the decoder (see below), and the fuzz target `media_video` runs the
decoder and str0m's depacketizer on hostile input.

* **Encoder: `vp8-encoder` 0.1.3** (MIT OR Apache-2.0 AND BSD-3-Clause, `forbid(unsafe_code)`):
  real-time rate control with a target that can change any time, keyframes on request (for PLI
  and FIR), frame skipping when over budget. It only ever sees our own pictures. It pulls
  `vp8-decoder` 0.1.3 for shared tables and the loop filter of its reconstruction; that crate has
  SIMD loop filters with `unsafe` (SSE2 on x86-64), which run on our own pictures only.
* **Decoder: `fabric_vp8` 0.1.3** (MIT OR Apache-2.0, a port of the RFC 6386 reference decoder
  under its BSD-style licence): no `unsafe`, no dependencies, bit-exact with libvpx. It is about
  2.5 times slower than `vp8-decoder`'s SIMD path (720p: 13 ms against 5 ms a frame), which the
  limits below allow for; safety was chosen over speed for the bytes a peer sends.
* Measured on this machine: a stream of `vp8-encoder` decoded by `fabric_vp8` and by
  `vp8-decoder` gives identical pictures; the P10 measurement (`docs/calls-architecture.md`,
  section 7) found the encoder's stream decoded by libvpx's `vpxdec` identically, and libvpx's
  stream decoded identically by the crate. A 3000-run mutation test of both decoders on damaged
  streams found no panic. Against real browsers: Chromium (Element Web and Talk's web client,
  `scripts/interop-integration.sh`) decodes our VP8 and we decode Chromium's, both ways in one
  call; see `docs/calls.md`, "Interop with web clients".

What was not taken, and when to look again:

* **libvpx** is the fallback if the young crates fail in practice (bad quality against a browser,
  a bug the fuzzer finds and nobody fixes). It is a system library in Arch and in the freedesktop
  runtime, would be loaded only in the media process, and needs no exec memory. It adds a C build
  requirement, which is why it is not the first choice.
* **H.264** only through Cisco's OpenH264 binary because of patents; not shipped in our packages.
* **AV1** has no real-time software encoder for this use; decoding only would still need VP8 to
  send. Later, as a second codec, when a safe decoder exists.
* **VP9** has no Rust encoder; later, together with simulcast for group calls.

## Limits held before decoding

A frame from the network is dropped, and counted, before the decoder sees it when:

* it is larger than 512 KiB (`MAX_VP8_FRAME_BYTES`);
* it is a keyframe whose header names a size above 1920 pixels on a side or above 1920 × 1080
  pixels in all (`MAX_VIDEO_WIDTH`, `MAX_VIDEO_PIXELS`), or below 16 pixels on a side; a portrait
  1080 × 1920 is allowed;
* it is not a keyframe and no keyframe was decoded yet, or the stream had a gap (then a keyframe
  is asked for with PLI, at most every 300 ms, and the frames until it are dropped);
* more than 30 frames a second arrive (a token bucket, burst of ten).

Frames we send are refused above 1280 × 720 for the camera and 1920 × 1080 for the screen
(`MAX_CAMERA_*`, `MAX_SCREEN_*`), and are sent at most 30 times a second.

## The sandbox

Nothing changed in the media process's sandbox for video: both crates are plain computation
on the heap. They need no new system call, no thread, no file and no executable mapping, so
the rule that forbids `PROT_EXEC` after start is not loosened for them.

## Packaging

No new system package: the crates are built by `cargo` like the rest. `THIRD-PARTY-LICENSES.md`
lists them with the RFC 6386 notice; `cargo deny check` accepts the licences.
