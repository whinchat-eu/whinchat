# Nextcloud Talk backend: calls

This page describes the calls of the Talk backend (`crates/whinchat-backend-selfhosted`, backend id
`talk`). The call model, the media process and the decisions behind them are in
`docs/calls-architecture.md`; the test server is in `docs/talk-test-instance.md`.

## What works

Calls are offered when the server says it can carry them: `config.call.enabled` is not false and
the features `audio`, `signaling-v3`, `in-call-flags` and `conversation-call-flags` are present. If
one is missing, every call capability stays off and the interface shows no call button.

| Capability | Value |
| --- | --- |
| `call_audio` | on, when the server features above are present |
| `call_video` | on when the server has the feature `video` (`ENGINE_VIDEO` in `calls.rs`: the media engine sends and receives VP8, `docs/video-codec.md`). Video is negotiated when the call starts; a voice call does not become a video call |
| `call_screen_share` | on with `call_video` (`ENGINE_SCREEN_SHARE`): the shared screen goes out on the call's video track in place of the camera, so only a video call can share. Talk's web client shows it where the camera picture was; Talk's own separate "screen" connection is not built |
| `call_group` | on only with a signaling server (HPB) that has a media server, see below |
| `call_reoffer` | on for calls on Talk's own signaling (a second offer with the same connection id), off with a signaling server (HPB) |
| `call_security` | `TransportOnly`: DTLS-SRTP up to the peer or the media server. Never `EndToEnd` |

The two constants switch video off for a build again. The privacy switch `calls` (feature key `calls`, shown as "Calls") turns every
call function off for an account.

### One-to-one calls (internal signaling)

* Rooms of type one-to-one, group and public can be called. Notes to self and changelog rooms
  cannot.
* The backend joins the room as a session (`POST v4/room/{token}/participants/active`, with
  `force`), joins the call with the flags in-call, audio (and video, once offered), and polls
  `GET v3/signaling/{token}` (long poll, about 30 s). Offer, answer and candidates travel as
  signaling messages (`POST v3/signaling/{token}`). The PHP session cookie is kept by hand
  because the HTTP client has no cookie store; it is never logged and never leaves the account's
  server.
* STUN and TURN servers come from `GET v3/signaling/settings` (time-limited credentials). Only
  `stun`, `stuns`, `turn` and `turns` addresses are accepted, a TURN entry without login is
  dropped, at most 8 servers with 8 addresses each are used. There is no built-in fallback: a
  server that announces none gets calls without STUN. Talk announces `stun.nextcloud.com:443`
  by default; that public service then sees this device's public IP address (who sees which
  address: `docs/privacy-features.md`, "Calls: hosts and addresses").
* A ring is detected from the room list: a room whose `hasCall` turns from false to true rings,
  unless the account is busy, the room's call notifications are off (`notificationCalls`), or the
  call was dismissed. A call that was already running when the stream started does not ring. A
  call that ends while it rings is reported as a missed call (`Remote::Hangup`).
* The caller's offer waits until the other session shows up in the call's participant list; the
  answer and candidates are sent to that session. Messages from or to other sessions, with a
  wrong `sid` or a room type other than `video`, are dropped.
* Glare: the caller offers, and keeps its `sid`. Talk's web client lets the session with the larger
  id offer, and offers itself after 10 s without an offer, so it may offer as well when it joins a
  call that our side placed. Its offer and the messages under its `sid` are dropped then; the web
  client ends its own connection when our offer comes and answers ours under our `sid`.
* Timeouts: an unanswered outgoing call ends as `TimedOut` after `Timing.call_ring` (90 s). A POST
  that fails is repeated once, then the call fails with `Signaling`.
* Declining: Talk has **no API to refuse a call**. `decline_call` only dismisses the ring on this
  side; the caller sees nothing. The interface treats it as "not answering".

### Group calls (signaling server, HPB)

A group call needs the signaling server (nextcloud-spreed-signaling, "high-performance backend")
**and** a media server behind it (the `mcu` feature of its `welcome` message). Without the media
server (a signaling server alone, or none) group calls are not offered (`call_group = false`) and
starting one in a group room is refused with `Unsupported`.

* The WebSocket URL is the server address from the settings, `https` to `wss`, plus `/spreed`.
  Credentials, queries and fragments in that address are refused. A plain `ws://` is used only if
  the account allows unprotected connections and does not require quantum-safe TLS.
* The connection follows the account's network settings: it is routed through the configured
  proxy (HTTP CONNECT, no https proxy), `require_quantum_safe` is checked on the handshake, and
  the host is recorded in the data sheet before the first byte is sent.
* The signaling server must be on the same host as the Nextcloud server, or on another host
  name. A loopback, unspecified, multicast or link-local IP address is refused for a different
  host, also written as an IPv4-mapped address, and also when a name resolves to one. Under the host sandbox only the Nextcloud server's port is reachable; a signaling server
  on another port needs that port allowed.
* Flow: `hello` (v2 token, or v1 user id and ticket), `room`, then the call is joined through
  the REST API. The backend sends `CallEvent::MediaServer`; the interface then publishes its
  own session (the offer goes to our own signaling session id and the server's answer comes
  back from it) and, for each `PeerJoined`, opens one received session: the backend sends
  `requestoffer` (repeated every `Timing.call_retry`, 10 s, until the offer arrives), the
  server's offer comes from that participant's session, and the answer goes back to it with the
  same `sid`. The interface keys its media sessions by `(call, peer)`; at most 24 participants
  are received per call (`MAX_PEERS`), more stay in the list without media.
* A one-to-one call can also run through the signaling server; it then behaves like the group
  call with a single participant.
* What a real signaling server (2.2) and Janus (1.4) do, and the client follows: the in-call
  updates name the signaling session in `sessionId` and the Nextcloud session in
  `nextcloudSessionId` (older servers send only the Nextcloud one; both are read); Janus runs
  ICE-lite and never sends the first connectivity check (the media engine starts the checks
  itself); a trickled candidate names the first media section of its connection's SDP
  (`sdpMid`; Janus, like a browser, drops a candidate for another one). The voices of the
  received sessions are mixed into one stream for the speaker.

## Hosts and the data sheet

The data sheet gets a flow `calls` (optional, categories "metadata" and "presence") with:

* the Nextcloud server's host (signaling, settings, call list),
* the signaling server's host, once a call used it,
* the STUN and TURN hosts that the server announced, once a call used them.

A host that is not in the sheet is refused, as everywhere else. With the proxy setting
`require_proxy` or `deny_hosts`, the signaling WebSocket obeys them (the host process gets both with
its options; a signaling server on the deny list is refused, and with `require_proxy` and no proxy
that applies nothing is connected); the media transport itself
(STUN, TURN, UDP) is the media process's concern and is covered by the privacy work, not here.

## Limits

* **Tested against local containers only.** Besides the mock server and a fake
  signaling WebSocket (`calls_tests.rs`, `hpb_tests.rs`), the end-to-end tests
  (`docs/calls.md`, "End-to-end tests") run a one-to-one call through the internal signaling of a
  real Talk, and one-to-one calls and voice and video group calls of three through a real
  signaling server, Janus and coturn (`scripts/hpb-instance.sh`), with the real media process.
  The Talk web UI of the local Nextcloud was called both ways, with sound and video, one to one
  through the internal signaling (`docs/calls.md`, "Interop with web clients"). Not tested: screen
  sharing through the signaling server, the web client in a group call or through a signaling
  server, a signaling server on another host, and any real server.
* **Nextcloud container.** The throw-away instance (`scripts/talk-instance.sh`) installs Talk from
  the Nextcloud app store, which needs internet; the official image does not bundle it.
* **A second offer of the web client.** When the web client does not get our answer within 10 s,
  it ends that connection and offers again under a new `sid`. The answering side takes that offer
  as a renegotiation of the session it already has, which does not connect. Not seen since the
  glare fix; a slow answer under heavy load is the suspected cause of one failed run.
* **No reconnect.** A broken signaling WebSocket, a `bye` from the server or a dead pull session
  ends the call with `Failed(Signaling)`. There is no `resumeid` and no rejoin. The pull loop
  itself retries with a back-off and gives up after `Timing.call_pull_fails` (8) failures in a
  row, or at once for 401, 403, 404 or 409.
* **Joining takes the session over.** The room is joined with `force`, as the other Talk clients
  do, so a session of the same account elsewhere in that room is replaced.
* **Not end-to-end.** The lock level is "transport only" (DTLS-SRTP up to the peer or the media
  server). The interface never shows a stronger level for Talk calls.
* **Hostile input.** The parsers for the signaling messages, the settings, the call list and the
  HPB frames are bounded (frame 256 KiB, 256 pulled items, 512 roster entries, 4096-byte
  candidates, 24 peers) and fuzzed (`fuzz/fuzz_targets/talk_signaling.rs`, seeds in
  `fuzz/seeds/talk_signaling/`).
