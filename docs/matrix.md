# Matrix

`whinchat-backend-matrix` talks to one homeserver the person names, through the
matrix-rust-sdk (password sign-in, end-to-end encryption with the SDK's
encrypted sqlite store). `docs/matrix-test-instance.md` describes the local
Synapse the integration tests run against.

## Verification of keys

- Another device of the own account and other people are verified by comparing
  emoji (SAS). Verifying a person needs a direct chat with them: the request
  travels as a message of that room.
- Nothing is accepted or confirmed by the program itself. An incoming request
  only becomes a state (`Requested`) and a notification; `accept_verification`
  and `confirm_verification` are called by the person's clicks.
- `list_members` returns the joined members of a conversation (not the own
  account) with `Verified` or `Unverified` for an encrypted room and
  `NotApplicable` for a plain one. The interface shows a shield for it.

## Key backup (opt-in)

- Off until the person sets it up (`enable_key_backup`). It creates the
  server-side key backup and secret storage with the SDK's recovery API and
  returns the recovery key once. Whinchat never stores the key, logs it or
  records it in the traffic log; the interface shows it on screen once and puts
  it on the clipboard only when the person clicks "Copy the key".
- Setting it up again is refused (`Conflict`) because the SDK would silently
  replace the key the person wrote down. A backup that exists on the server
  but is unknown to this device is restored, not replaced.
- `restore_key_backup` opens the secret storage with the typed key, imports the
  secrets and then asks for the room keys of the encrypted rooms. A wrong key is
  `PermissionDenied`. `key_backup_state` says `Disabled`, `Incomplete` (a backup
  exists but this device lacks its secrets) or `Enabled`.
- The only host involved is the homeserver. The data sheet lists the flow
  `key-backup`.

## Single sign-on in the browser

- The sign-in form asks the homeserver what it offers (`GET /_matrix/client/v3/login`, no
  credentials) when the address is typed. Only when the server lists `m.login.sso` the form
  shows "Sign in with single sign-on", or one button per identity provider (at most 32;
  an id that is not a plain path segment, a name with control characters and duplicates are
  dropped). The password form stays.
- The click starts `begin_sso_sign_in(provider, redirect)`. The **interface** listens on
  `127.0.0.1` (the backend's sandbox has no listening socket): a port the system picks, the
  path `/sso/<128 random bits>`, only a `GET` with `Host: 127.0.0.1:<port>` (DNS rebinding is
  refused), 3 s to send the request head, 8 KiB at most, 32 wrong requests at most, 5 minutes
  in all. The first good request is answered with a static page (no token, no scripts, no
  referrer: `Referrer-Policy: no-referrer`, `Content-Security-Policy: default-src 'none'`)
  and the listener is closed; a second request has nowhere to go. A callback without a
  `loginToken` ends the sign-in as declined. Cancelling closes the listener.
- The backend builds `<server>/_matrix/client/v3/login/sso/redirect[/<provider>]?redirectUrl=...`
  (the redirect must be `http://127.0.0.1:<port>/...`, nothing else), the page opens in the
  system browser and is shown as a link as well. The address the browser arrived at is
  checked again by the backend (same port and path, exactly one `loginToken`) and the token
  is exchanged with `m.login.token`. The token is a secret: never logged, never in an error,
  never in the state.
- The program contacts the homeserver only; the identity provider is reached by the browser.
  The data sheet lists the optional flow `sso-sign-in`.
- No password is typed, so the one-time authentication that sets up cross-signing cannot be
  answered: it is tried without and the account stays as it is when the server asks for more.
  The new device is then unverified until another device verifies it (see above).
- Tests: parsers and the address check in the crate (`sso/tests.rs`), the listener
  (`core/sso/tests.rs`: wrong state, wrong host, a second request, no token, timeout, silent
  and oversized requests, cancel), the hub against a fake backend (`core/tests/sso.rs`), QML
  (`tst_spaces_sso.qml`) and the fuzz targets `matrix_sso` and `gui_sso_request`. There is no
  single sign-on provider in the local Synapse (it would need a real or emulated identity
  provider), so the exchange of the token is tested against the container with a token Synapse
  issues itself (`single_sign_on_trades_a_login_token`, see `docs/matrix-test-instance.md`);
  the flow document and the failure cases are tested against a local TLS server in the crate.

## Spaces

- A space is a room of type `m.space` that lists rooms with `m.space.child` events (an event
  without a `via` is a removed link). A room may claim a parent with `m.space.parent`; the claim
  counts only when the parent lists the room. `list_spaces` returns the joined and the invited
  spaces with their children and parents. A space is not a conversation: it is no longer in the
  conversation list.
- `space_hierarchy(space, limit)` asks `GET /_matrix/client/v1/rooms/{roomId}/hierarchy`
  (pages of 100, at most 1000 rooms, 2 MiB per page) and returns the rooms and spaces below
  with name, topic, member count, "suggested", the servers to join through and whether the
  account has joined them. Ids, server names and texts from the answer are checked and capped.
- `join_space_room(room, via)` joins a room or space, or accepts the invitation to it. It is
  called only by a click.
- The interface (`Capabilities::spaces`, Matrix only) shows a switcher above the list: "All
  conversations" and one chip per space (nested spaces indented, unread counts, invitations
  marked). A chosen space filters the list to its rooms and the rooms of the spaces below
  it. "Rooms to join" lists the rooms of the chosen space the account has not joined, each
  with a "Join" button. Without a space (or on another backend) nothing of it is shown.
- Not done: space avatars (a picture would need a media request per space).

## Mentions, pinned messages, threads, polls

The "@ me" view reads `m.mentions.user_ids` (nothing is searched in the text); pins are the state
event `m.room.pinned_events`; a thread is a relation of type `m.thread`; polls are read in the stable
and the unstable spelling and sent with the unstable one. Details and limits in
`docs/conversations.md`. Not tested against a real homeserver here (the Synapse test instance of
`docs/matrix-test-instance.md` is the place for it).

## Calls (one to one)

A call between two people uses the Matrix VoIP events of version 1 (`m.call.invite`,
`m.call.answer`, `m.call.candidates`, `m.call.hangup`, `m.call.reject`, `m.call.select_answer`,
`m.call.negotiate`). The backend carries the signalling only; the media runs in `whinchat-media`
(`docs/calls-architecture.md`). Capabilities: `call_audio`, `call_video`, `call_screen_share` and
`call_reoffer` (`call_group` is off), `call_security` is `TransportOnly`. Video is VP8
(`docs/video-codec.md`) and only from the start of a call: the offer of a video call has the
video section; an audio call does not get one later (a `negotiate` carries ICE restarts, not a new
video section). The camera goes off and on in the call by stopping the track (the peer keeps a
black picture), and a shared screen replaces the camera's picture on the same track; neither needs
a new offer.

**ICE restart** (`call_reoffer`): the specification names `m.call.negotiate` for "media pause,
hold/resume, ICE restarts and voice/video call up/downgrading", sent by either party once the call
is answered. A new offer of ours on a running call (after a long outage or a changed network) goes
out as `m.call.negotiate` with `description: {type: "offer", sdp}` and a `lifetime` of 60 s; the
peer's `negotiate` answer is handed to the engine, once. A `negotiate` offer of the peer is handed
over as an offer, and our answer goes back as `negotiate` with `type: "answer"`. Taken only from the
party in the call, only after the answer, only within its `lifetime` (missing or 0: ignored),
with an SDP of at most the usual size; an answer nobody waits for, another type (`pranswer`) and
more than 32 renegotiations of one call are ignored. Each renegotiation gives the peer's candidates
a new budget of 128. In this program only the caller restarts (`docs/calls-architecture.md`), so
there is no glare of two `negotiate` offers; a `negotiate` offer that another client sends to our
caller's side is not answered (the hub takes offers only on the answering side).

What the backend does:

- **Starting.** `start_call` works in a chat with exactly two joined members and makes the call
  (a random call id and party id); the invitation goes out with the offer, because the offer is the
  invitation (`lifetime` 60 s, `invitee` the other person). The candidates are collected for a
  moment and sent in one `m.call.candidates` event (at most 32 each); the empty candidate ends
  them. The callee's first answer is taken and chosen with `m.call.select_answer`; later answers
  of other devices are ignored.
- **Ringing.** An invitation rings only if all of this holds: version `"1"` (a number, version 0,
  is another protocol), the sender has joined the room, the room has exactly two joined members,
  the invitation is not for somebody else (`invitee`), its age (the server's `unsigned.age`, else
  the local clock against `origin_server_ts`) is below its `lifetime` (a longer lifetime than two
  minutes is cut to two), the offer is a SDP of at most 64 KiB, the call id is new, and in an
  encrypted room the event really arrived encrypted (a plain `m.call.*` event in an encrypted room
  could be a homeserver's own and is dropped). An invitation that is already running for the same
  room is a second call and is ignored. Ids are at most 128 bytes without control characters.
- **Glare** (both people ring each other at once): the call of the **smaller user id** wins. The
  other side hangs up its own call (`m.call.hangup`) and the person is asked about the winner's
  call; it is not answered by itself (the specification answers automatically; here nothing opens
  a microphone without a decision).
- **Other devices.** An answer, rejection or hangup of another device of the same account stops
  the ring here (shown as a missed call: the interface has no "answered elsewhere"). A
  `select_answer` that names another party does the same.
- **Ending.** `hangup` sends `m.call.hangup` (`user_hangup`), declining sends `m.call.reject`; an
  invitation of ours that nobody answered within its lifetime ends with `invite_timeout`. Reasons
  of the other side are mapped (`user_busy`, `ice_failed`, `invite_timeout`).
- **TURN.** `call_ice_servers` reads `/_matrix/client/v3/voip/turnServer` and keeps the answer
  until 80 % of its `ttl` is over, then asks again. Only `stun:`, `stuns:`, `turn:` and `turns:`
  addresses are taken. A homeserver without TURN gives an empty list (no call goes to a server
  the homeserver did not name: there is no built-in fallback server). The credentials change
  hands only in memory and are not shown in logs.
- **Switch.** The privacy switch `calls` turns every call function off for the account: no capability, no new call, an invitation is not shown.
- **Data sheet.** The feature `calls` lists the homeserver only; the TURN servers the homeserver
  hands out are reached by the media path of a call, which the network pump of the interface
  checks against `require_proxy` and `deny_hosts`.

**"End-to-end encrypted room" is not "end-to-end encrypted call".** In an encrypted room the
signalling (the offer, the answer and the candidates, which contain addresses) is encrypted for
the two people. The media is DTLS-SRTP between the two programs, with the DTLS fingerprints in
the (encrypted) offer and answer. That protects the media against anybody on the network and, with
verified devices, against a homeserver that swaps fingerprints, but the program does not check that
and so shows the call as **transport protection only**. `m.call.encryption_keys` (frame keys, as
MatrixRTC uses them) are not exchanged: the media engine has no frame encryption.

**Group calls are not built.** Matrix group calls are MatrixRTC (MSC3401/MSC4143/MSC4195:
`org.matrix.msc3401.call.member` state events, a `/get_token` request to the LiveKit JWT service,
and a WebSocket session with a LiveKit selective forwarding unit). That needs a LiveKit client
engine (signalling over the SFU WebSocket, a publisher and a subscriber peer connection, simulcast
and data channels, end-to-end frame keys), which this program does not have. `call_group` stays
off. What the backend does: a `call.member` event of somebody else in a room (also the older
`memberships` list) becomes a hint, "a call is going on in this room" (`CallEvent::Notice`,
`InProgress`), and its end a hint `Ended`; nothing can be joined. A MatrixRTC call in a room of
two is not answered either: only the hint shows.

Not supported inside one-to-one calls: hold and stream metadata (`sdp_stream_metadata`,
`m.call.sdp_stream_metadata_changed`), `m.call.replaces`, DTMF, and version 0 clients. Tested against transcripts
(`call.rs`), the fuzz target `matrix_call_events` and, with the Synapse test instance, in
`tests/integration.rs` (an invitation, answer, candidates both ways, hangup and decline between two
people; a glare; an encrypted room; a room of three refused). Synapse refuses a call invitation in
a public room (the test uses private rooms).

## Not supported

- **Group calls (MatrixRTC) and call-level end-to-end keys** (see "Calls (one to one)"); video
  and screen sharing work in one-to-one calls only.
- **OIDC-native sign-in** (the account-management flow of the newest servers): the sign-in
  uses the classic `m.login.sso` / `m.login.token` exchange, which servers keep for clients
  that are not registered with the identity provider.
