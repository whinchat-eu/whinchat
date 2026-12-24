# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0-alpha.1] - YYYY-MM-DD

The first public pre-release. Everything marked experimental has only met simulated
services and local test servers, never a real account.

**The release date is not decided yet.** `YYYY-MM-DD` above is a placeholder: the owner
replaces it, and the date in the metainfo, with the day of the tag (`docs/releasing.md`).
`scripts/check-release-ready.sh --release` refuses the placeholder.

### Added

#### Calls

- Calls, foundation: the decision document `docs/calls-architecture.md` (str0m in
  a sandboxed process, the interface owns every socket and capture, honest lock levels); the call
  types, the call state machine and the capabilities `call_audio`, `call_video`,
  `call_screen_share`, `call_group` and `call_security` in `whinchat-protocol` with optional
  backend methods (`start_call`, `accept_call`, `decline_call`, `hangup`, `send_call_signal`,
  `call_ice_servers`) and `Event::Call`, appended to the wire (version 8); the new crate
  `whinchat-media` (the sandboxed program, its checked pipe, a validator for SDP and ICE
  candidates and a synthetic engine without devices or network); the policy keys `calls`,
  `call_video` and `screen_share`; a call book, log and actor in the interface core; scripted calls
  in the demo (`WHINCHAT_DEMO_CALL=audio|video`); fuzz targets `media_ipc` and `media_sdp`.
- Calls: the media process carries a real WebRTC call for audio. It runs str0m (ICE, DTLS-SRTP, RTP) with Opus in the sandbox, with no socket and no C code: all datagrams go through the interface, and the cryptography is pure Rust. Tested with two engines over an in-memory network (loss of 5 and 20 %, reordering, a short and a long outage, a changed address, a hostile peer, a relay-only call that never uses a direct address) and with two real, sandboxed processes that call each other; a 440 Hz tone comes out as the tone that went in. The media pipe is at protocol 2: `AddLocalCandidate`, `RestartIce`, `LocalGatheringDone` and `MediaError::Unsupported` are added at the end of the enums. Video came later (the entry "Video calls" below). New fuzz target `media_net_recv` feeds arbitrary datagrams to a running engine.
- Calls, network side: the new crate `whinchat-stun` (sans-IO STUN and TURN client, with a fuzz target) and a network pump in the interface that owns every socket of a call. Each socket and each datagram destination passes `deny_hosts` and the address rules, `require_proxy` is never bypassed (over a proxy only TURN over TCP or TLS through `CONNECT` is used; a call that has no allowed route ends as blocked with the reason), and TURN credentials are never logged.
- Setting "Hide my IP address" for calls (`calls.hide_ip`, off by default): only relayed candidates, no STUN, no direct connection; a call without a relay does not start. Organisations can force it with the policy key `calls_hide_ip`. The call list shows whether a connection is direct or relayed.
- Nextcloud Talk calls (tested against a mock server and a fake signaling WebSocket only; no real
  Talk server, signaling server, TURN server or WebRTC media engine was involved): voice calls one to one
  through the internal signaling (join, ring detection from the room list, offer, answer and
  candidates, STUN and TURN from the server's settings) and group calls through the high-performance
  backend (WebSocket, one published session and one received session per participant). The lock level
  is "transport only". Video and screen sharing came with the video engine (`ENGINE_VIDEO`,
  `ENGINE_SCREEN_SHARE`, the entry "Video calls" below), declining only dismisses the ring (Talk has no API for
  it), and there is no reconnect of the signaling connection. New fuzz target `talk_signaling`, a new
  privacy switch key `calls`, and a note in `docs/talk.md`. Wire: `CallEvent` gets a last variant
  `MediaServer` (wire version unchanged at 8); the interface keys its media sessions by call and
  participant.
- Matrix calls, one to one: the backend carries the signalling of audio calls with the Matrix
  VoIP events of version 1 (`m.call.invite`, `answer`, `candidates`, `hangup`, `reject`,
  `select_answer`; party ids, a 60 second lifetime, glare resolved by the smaller user id, only in
  chats of exactly two people, old or foreign invitations and plain events in an encrypted room
  ignored) and the TURN servers of the homeserver (`/voip/turnServer`, kept until 80 % of the
  lifetime). The call is shown as transport protection only: an encrypted room protects the
  signalling, not the media. Video came later (the entry "Video calls" below); no group calls (MatrixRTC needs a LiveKit client that this
  program does not have; a room call is reported as a hint), no `m.call.encryption_keys`. New fuzz
  target `matrix_call_events`, a Synapse test of the whole exchange (plain and encrypted room, glare,
  decline, a room of three refused).
- Hints about calls this program cannot join (`CallEvent::Notice`, no call id, nothing to accept
  or decline, appended inside `CallEvent`, wire version unchanged): Teams (call messages of the
  chat: started, ended, missed), Telegram (`updateNewCall`, `updateCall` and `messageCall` of
  incoming calls; TDLib's call API is never used) and Matrix (a MatrixRTC room call). The call
  buttons of those backends stay hidden. The core keeps the newest hint per conversation.
- Calls, interface: the ring window (accept, decline, accept as voice call only), the call window (tiles or speaker, your own picture, mute, camera, share screen, small window, quality indicator, elapsed time), an honest lock of the call (red, encrypted to the server, end-to-end only when negotiated), a direct or relayed notice, a permanent banner while the screen is shared, reasons in words for an ended call, the call list with missed calls and call back, and the settings page Calls (devices with a level meter and a camera preview, echo cancellation, noise suppression, automatic volume, push to talk, "Hide my IP address" and the notification). Hints about calls the program cannot join are listed too. Without the media program no call button shows, an incoming call is declined and logged as failed, and the synthetic engine is never connected to a real backend. Calls ring (window, notification and the ring tone) by the rules of your notifications (mute, do not disturb, pause, quiet hours, focus profiles; alarm contacts break through) and are logged as missed when held back. The panic lock ends every call. Shortcuts Ctrl+Alt+A, D, H, M and V; `docs/calls.md`.
- Calls: an audible ring tone for incoming calls and a ringback for outgoing ones, made by the program itself while it plays (no sound file), on the chosen speaker through the device layer of calls. Do not disturb, a pause, quiet hours, focus profiles and muted conversations keep it quiet, as they hold back the ring; it stops at once on accept, decline, Esc in the ring window, the caller giving up, the lock and the panic lock, and plays once however many calls, accounts and windows ring. Settings > Calls has a switch and a volume slider. `docs/calls.md`, "The ring tone".
- Calls: ICE restart. After a route stays lost for 8 s the side that offers restarts ICE once per
  outage (new offer through the backend, the pump gathers again under the same network rules). A
  changed network (another Wi-Fi, a cable, a VPN up or down) and a wake-up from standby restart it
  at once instead of after the 8 s timer; bursts of changes are one restart. The watcher reads the
  kernel's address and route tables under `/proc` while a call has media (no privilege, no bus).
  Matrix carries the new offer and its answer as `m.call.negotiate`; Talk with a signaling server
  cannot carry a second offer (`Capabilities::call_reoffer`), and there the reconnect timer ends the
  call. Only the offering side restarts.
- Devices of calls (`docs/device-privacy.md`): microphone, speaker, camera and screen behind
  traits with synthetic implementations for tests and `--demo`; a device host that opens a device
  only for an answered call (or the explicit test of the settings page) and closes it at hang-up,
  lock, panic, on any error and, for the camera, while no call window is on screen if chosen. The
  privacy rule is tested at the level of the hub. Qt Multimedia implementations (device by id,
  hot-plug, camera to I420), a `CallDevices` bridge object, choices in `devices.json`, noise
  suppression (RNNoise via `nnnoiseless`), an echo canceller (adaptive filter, measured on a
  synthetic echo), automatic gain, a level meter and a camera preview for the settings page, and
  push-to-talk that works only while a call window has the keyboard.
- Screen sharing in calls (`docs/screen-sharing.md`): the screen is asked for through the desktop portal (Qt Multimedia's Wayland screen capture; the system's own dialog appears every time, nothing is remembered) and refused on X11. While a share lives, or its dialog is open, a notice that cannot be dismissed stays in the call window (also the small one), in a strip of the main window and in the tray tooltip, with a *Stop sharing* button; "sharing" is shown only when pictures really flow. A cancelled dialog, a refusal or an ended stream only stops the share. Stop, hang-up, lock and panic close the portal session at once. Since the video calls (below) the pictures go out on the video track of Talk and Matrix calls; the path is also tested with a fake portal and works in `--demo` (`--view callSharing`). No new dependency.
- Video calls (`docs/video-codec.md`, `docs/calls-architecture.md` section 7): VP8 in the sandboxed
  media process, encoded with `vp8-encoder` and decoded with `fabric_vp8` (both pure Rust; the
  decoder has no `unsafe`), no new system package. Every frame from the network is checked for
  size, rate and picture size before it is decoded; a frame that cannot be used asks the peer for
  a keyframe (PLI or FIR, both ways). The bandwidth estimate (TWCC) sets the video rate after the
  audio's share, the picture gets smaller on a slow line and video stops before the voice does.
  Talk and Matrix offer video calls and screen sharing (`call_video`, `call_screen_share`); video
  is chosen when the call starts (no renegotiation), the camera goes off and on in the call (the
  peer keeps a black picture), and a shared screen replaces the camera on the video track. A voice
  call shows no camera or share button. The Flatpak has no camera access (no `--device=all`, the
  camera portal is not built). Fuzz target `media_video`. The media pipe writes sound and pictures
  as one block of bytes (the same bytes on the pipe as before, so no protocol change; a 320 × 180
  picture costs 0.6 ms instead of 10 ms in a debug build), and debug builds optimise the denoiser
  and its FFTs, which held up every datagram of a call in the integration test.
- Calls: interop tests against real web clients on this machine, `scripts/interop-integration.sh`: Element Web (its one-to-one calls) and the Talk web UI, each in a headless Chromium in a container with synthetic media only, call a core of the end-to-end tests; sound and VP8 pictures are measured both ways (`docs/calls.md`, "Interop with web clients"). The call test scripts give Talk the local coturn as STUN and TURN server instead of its public default.
- End-to-end call tests (`scripts/call-integration.sh`, `core::tests::e2e_calls`, ignored by
  default): two cores with their own profiles, sandboxed media processes and synthetic devices call
  each other through a local Synapse and coturn (Matrix), and through a local Nextcloud Talk
  (`CALL_TALK=1`); a tone arrives both ways, also with "hide my IP address" (relay only), under
  packet loss, reordering, delay and blackholes (made in the pump's socket layer, no root), and
  after the media process of one side was killed. `scripts/matrix-instance.sh` can hand out a TURN
  server (`MATRIX_TURN_URIS`, `MATRIX_TURN_SECRET`). `docs/calls.md`, "End-to-end tests".
  "Hide my IP address" is tested with TURN over UDP, TCP and TLS (coturn with a certificate of an
  authority made for the run); `CALL_CAPTURE=1` runs everything in a network namespace of its own
  and proves with a packet capture per test that no packet of a hidden call went anywhere but the
  TURN server.

#### Encryption, keys and privacy

- Whinchat-to-Whinchat encryption with MLS (RFC 9420, OpenMLS with its pure-Rust provider),
  EXPERIMENTAL, off by default, not externally audited: one-to-one chats of Nextcloud Talk and
  Mattermost between two Whinchat users, carried as normal messages with a neutral hint line for
  people without Whinchat. Invitation and acceptance with consent on both sides, a safety number with a
  QR code, the key pinned per conversation with the four levels of Keys and trust (a blocked key gets
  no session; a changed key starts unknown and is kept in a history; the MLS keys have a section in
  Keys and trust); key renewal in turns; lost, duplicated, reordered, edited
  and deleted messages handled, an out-of-step session is shown and rebuilt; never a fallback to plain
  text. State sealed like the drafts; a restored older copy never reuses old keys. Lock level
  "end-to-end" only while a session is active. Policy `mls = "forbidden" | "required"`. Fuzz target
  `mls_wire`. `docs/mls.md`.
- **Keys and trust.** A key manager (Settings > OpenPGP > "Manage keys and trust…", `--view keys` in the
  demo): your own keys and your contacts' keys with their origin (file, pasted, received, Web Key
  Directory, key server), dates, algorithm, state and fingerprint; make a new key, renew and revoke
  it, export public keys, apply a revocation certificate, back up a secret key into a
  passphrase-protected age file and restore it. Each contact's key has a trust level (unknown,
  seen, verified, blocked), kept on this computer only; a blocked key is never used, and a changed
  key of a verified contact stops every send in an encrypted conversation until you decide, never
  falling back to plain text. A fingerprint comparison dialog shows the fingerprint in groups and a
  QR code (`whinchat-key:1`), and checks a pasted code; there is no camera. Matrix device
  verification sits in the same view as a separate section with its own state. New fuzz target
  `key_import`. See [docs/keys-and-trust.md](docs/keys-and-trust.md).
- Keys and trust: the comparison code of a key can be scanned. "Scan with the camera…" opens a
  scan dialog; the camera opens with it and only for it, and closes with the dialog, when the window
  is minimised or hidden and at once on the lock and the panic lock. "Read the code from a picture…"
  takes a picture file instead. Frames and pictures are read only in the sandboxed decoder process
  (new requests `ScanQr` and `ScanQrImage` of its pipe, with the pure Rust reader `rqrr`); only the
  text of a code of this program (at most 512 bytes, no control characters) comes back and goes
  through the strict check of pasted text; other codes are refused. The demo and the tests use a
  synthetic camera that shows a generated code (`--view keysScan`). Fuzz target `decoder_qr`.
- Experimental OpenPGP messages (off by default, `docs/pgp.md`) on top of any account: a
  conversation can encrypt what you send with the public keys of the people you pick (and your own
  key, so you can read it later), signed unless you switch that off, and sent as ordinary armor text
  through the account. Incoming armor is detected (a bounded, fuzzed detector that tolerates quoting,
  line wrapping and invisible characters), decrypted when a key of yours can read it, and shown with
  an honest line: signed by a key you verified (the verification shield), signed by an unverified
  key, not signed, or a bad, expired, revoked, unknown or weak signature. A failed encryption never
  falls back to plain text. Files are not encrypted and are not sent in an encrypted conversation.
- New crate `whinchat-pgp` (Sequoia-PGP, pure-Rust crypto back end, no C library). Policy: no MD5,
  SHA-1, 3DES, CAST5, IDEA, DSA, ElGamal or RSA under 2048 bits; only integrity-protected messages;
  plaintext capped at 128 KiB; nothing read before its integrity check. Secret keys held by the
  program must be Curve25519; RSA and NIST-curve keys stay in the GnuPG agent (this also keeps the
  RSA private-key code of the pure-Rust back end, which has a known advisory, out of use).
- Keys: public keys from a file, pasted text, the Web Key Directory or a key server (the last two
  only when you press a button, key server off by default, each with a data sheet row and traffic
  log entries); own keys from a secret key file (stored sealed, key in the system keyring, a rollback
  of the file is noticed) or from the GnuPG agent (smartcard, YubiKey): PIN in the agent's dialog or,
  by choice, in this program, never stored; an incoming message never starts a PIN prompt. A
  different key for an address you already have is held back with a dialog showing both
  fingerprints; nothing is encrypted to that address until you decide.
- Settings page "OpenPGP", a button next to the message field, a line under each message that holds
  armor, and "Remove keys from memory". English, German and French texts.
- Fuzz targets `pgp_armor`, `pgp_message`, `pgp_keys`, `pgp_agent`.
- Encrypted settings export and import (Settings → Backup): "Export encrypted…" writes the
  settings as an age v1 passphrase file (scrypt 2^18, ChaCha20-Poly1305; `age -d` opens it, and a
  file made by `age -p` opens here); the passphrase needs 12 characters, is asked twice and is
  wiped after use. Import accepts `.json` and `.age`, refuses files over the size limit and work
  factors above 2^20 before any key work, shows a preview (file version, encrypted or not, unknown
  entries ignored), lets you switch the parts Settings, Areas and Accounts on or off, applies
  atomically with a rollback copy and an undo, and migrates older file versions step by step.
  Never in the file: tokens, passwords, keys, messages. age and scrypt are written in
  `core/agefile.rs` from parts already in the tree (`hkdf` and `hmac` are now direct dependencies of
  the interface, no new package). Fuzz target `age_import`; see `docs/backup.md`.
- Panic lock: Ctrl+Alt+L (changeable) or the tray entry covers the window, empties the views,
  drops the cache and draft keys from memory and withholds notification content. Optional
  passphrase (salted PBKDF2 hash, with a wait after wrong tries), optional deletion of the
  cache, optional disconnect, and a hook for key rotation at unlock. See
  `docs/privacy-features.md` for what it does not protect.
- Self-destructing cache: the retention per account now has 1 hour, 1 day and 90 days besides
  7 days, 30 days, 1 year and forever. The check runs every minute, at start and at unlock;
  segment files are rewritten when something expired and the old files are overwritten before
  they are removed (best effort).
- Tracker remover for links: tracking parameters (utm_\*, fbclid, gclid and others) are taken
  out of links when they are opened or copied; redirect wrappers of Safe Links, Facebook,
  Google, Instagram and YouTube are unwrapped locally. The list is editable in the settings.
  Optional display of cleaned links in messages. A "Copy link" entry in the link menu.
- Fuzz target `tracker_links`.
- Link previews on click. A link in a message shows its host and a "Preview" button; nothing is
  requested before the click and there is no "always preview" setting. The click makes the
  interface fetch the page through the plugin provider's open mode (new in
  `whinchat-plugin-net`: https and port 443 only, no IP literals or local names, every resolved
  address checked and pinned, redirects to any public https host with the checks repeated at each
  hop, 256 KiB of page and 2 MiB of picture at most, 10 s, no cookies, credentials, referrer or
  language header, a generic user agent). Known tracking parameters are removed from the address
  first. Only bytes go to the sandboxed decoder process, whose protocol gains `ParsePreview` (Open
  Graph, Twitter card, title, and the picture decoded to 240 pixels with the existing caps);
  strings are cut and cleaned again by the interface. One connection log line per request (host
  only), a data sheet entry `link-previews` and a switch in Settings > Privacy. Backend-side
  previews stay separate. Fuzz target `preview_page`; `docs/link-previews.md`.
- Opt-in crash reports (new crate `whinchat-crashreport`, Settings > Crash reports). Off by
  default, and then nothing is written. When on: a local report (mode 0600, kept for 7 to 90
  days, 20 at most) when the interface panics, a helper process dies or times out, or the last
  run ended without a normal end (marker file, no signal handler, no new C code). A report
  holds the component, versions, build id, system and kernel, Qt version, sandbox state, the
  place of a panic (file and line), signal or exit code, function names, a re-scrubbed tail of
  the log and counts; never message content, names, addresses, tokens, keys, URLs with queries
  or server names (unless ticked). *Review* shows each field with its real value, optional parts
  can be unticked, the exact text can be copied or saved, and *Send* posts exactly that text
  once to an https address the person entered (empty by default: there is no server and no
  default address; TLS stack, connection log and data sheet apply). A policy hook
  `crash_reports_allowed()` and the setting `crash_reports_policy_locked` switch it off.
  Fuzz target `crashreport_scrub`; `docs/crash-reports.md`.

#### Services and accounts

- Mattermost backend (`whinchat-backend-teamserver`, backend id `teamserver`) on the official REST API v4 and its WebSocket: sign-in with a password (a second factor as "password, space, code") or a personal access token (user name `[token]`), teams as spaces, public and private channels, direct and group messages, threads, reactions, pins, edit and delete, file upload and download, mentions, Markdown, unread counts and "mark read", mute, presence and incoming typing. A broken connection is made again with a growing wait and a resync (no post lost, none shown twice); an HTTP 429 is waited out as the server says; a message is sent with a client-made `pending_post_id`, so a repeat after a lost answer is not a second post. TLS 1.2 or newer with no switch to skip the check, `require_proxy` and `require_quantum_safe` also hold for the WebSocket, and the data sheet names the one server. Single sign-on is not offered. Tests against a loopback mock server and, with `scripts/teamserver-integration.sh`, against a local Mattermost container; new fuzz target `mm_events`. See `docs/mattermost.md`.
- The enterprise policy knows the backend `teamserver` (`backends.allow`, `[servers]`), and `network.deny_hosts` now also refuses a server address typed for a Talk, Matrix or Mattermost account.
- Telegram, prepared for the real TDLib (still **only tested against fakes**, never against the
  real library or a Telegram server): the `libtdjson` file is checked before it is loaded
  (absolute path, regular file, owned by root or you, not writable by others, in a folder others
  cannot write to; no search by the dynamic loader); `loadChats` before `getChats`; the history
  no longer repeats the message a page starts from; flood waits are read from all three
  wordings TDLib uses (`FLOOD_WAIT_n`, `retry after n`, `retry_after`); a refused API id or hash
  ends the sign-in as "not set up". The sign-in shows the two-step password's hint, a countdown
  until a new code can be asked for and a "Send the code again" button
  (`resendAuthenticationCode`). `apply_proxy` and `TelegramFactory::with_proxy` hand a proxy
  policy to TDLib before the person is asked for anything (the host turns it on from the network settings). New fake
  `libtdjson` (an example crate target) with hand-written JSON transcripts; 20 new tests; the
  `telegram_updates` fuzz target covers the new shapes. `SignInPrompt` has a new field `hint`
  (IPC wire version 8). See `docs/telegram.md` ("Needs a human test") and `docs/packaging.md`.
- Matrix: single sign-on in the browser (`m.login.sso`, finished with `m.login.token`). The
  sign-in form looks up what the typed homeserver offers (`GET /_matrix/client/v3/login`) and
  shows "Sign in with single sign-on" (or one button per identity provider) only when the
  server offers it. The interface listens once on `127.0.0.1` (a port the system picks, a
  random 128-bit state in the path, the exact `Host` header, one good request, 5 minutes at
  most, no redirect and a page without secrets) and opens the server's page in the system
  browser; the one-time token goes to the backend and nowhere else. Capability `sso_sign_in`
  (Matrix only); new trait methods `sso_options` and `begin_sso_sign_in`. Fuzz targets
  `matrix_sso` and `gui_sso_request`.
- Matrix: Spaces. The backend reads `m.space.child` / `m.space.parent` (a claimed parent counts
  only when the parent lists the room), lists joined and invited spaces and asks the server's
  `/hierarchy` for the rooms of a space; spaces no longer appear as conversations. The sidebar
  has a space switcher (nested spaces, unread counts, invitations) that filters the
  conversation list, and a dialog with the rooms of the chosen space you have not joined, each
  with a "Join" button. Capability `spaces` (Matrix only); new trait methods `list_spaces`,
  `space_hierarchy` and `join_space_room`.
- Matrix: the key backup dialog has a "Copy the key" button; the recovery key still reaches the
  clipboard only on that click, is shown once, and is never stored or logged. Integration tests
  for the verification of another device of the same account and for a mismatch; the local
  Synapse test instance gets users `frank` and `grace` and `login_via_existing_session`.
- IPC wire version 8: requests `SsoOptions`, `BeginSsoSignIn`, `ListSpaces`, `SpaceHierarchy`
  and `JoinSpaceRoom`, responses `SsoOptions`, `Spaces` and `SpaceRooms` (appended).

#### Conversations and messages

- Conversation list without the limit of 50 per account: backends hand it out in pages
  (`Capabilities::conversation_paging`, `Backend::conversations_page`; Teams, Talk, Mattermost,
  Matrix, Telegram and the demo). The list loads the next page when scrolled near its end, a few
  more in the background (one every two seconds), and says "Loading more conversations …" while
  it goes on. The search shows the conversations whose title matches and, on a click, asks the
  services for those not loaded yet (`Capabilities::conversation_search`,
  `Backend::search_conversations`). Wire: the requests `ConversationsPage` and
  `SearchConversations` and the response `ConversationPage` appended (version 8 stays).
  `docs/conversations.md`.
- Pictures, files and voice messages (`docs/media.md`). A **picture viewer** opens on a click on
  a picture: zoom by wheel, pinch, keys and buttons, fit and 100 %, pan, next and previous
  picture, save as, Esc. The full picture is fetched only then and decoded only in the sandboxed
  decoder, which hands back a re-encoded PNG. A **file gallery** per conversation lists the
  files of the loaded history (pictures as thumbnails, audio, other files; filter; newest
  first; view, save, show in the conversation); nothing is stored for it. **Voice messages**
  play in a voice card (waveform, seek, speed 1x, 1.5x, 2x) and can be recorded (5 minutes at
  most, consent text, visible indicator, cancel) where the backend has them: Matrix (`m.audio`
  with the voice marker, length and waveform) and Telegram (voice note, EXPERIMENTAL, fake
  TDLib only); Corp and Nextcloud Talk have no record button. Opus in Ogg is decoded and encoded
  in the decoder process by the pure Rust `rusty-opus` (new decoder requests `DecodeVoice` and
  `EncodeVoice`, a bounded Ogg reader, fuzz target `decoder_voice`); the sandbox profile did not
  change. Sound goes through Qt Multimedia: new build dependency `qt6-multimedia` (Flatpak:
  `--socket=pulseaudio`). Wire version 8: `AttachmentUpload` has an optional `voice` field.
- Conversation features (`docs/conversations.md`, wire version 8): an "@ me" view of the
  messages that mention you, across accounts, with an unseen badge on a rail button, Ctrl+Shift+M
  and a palette action (the service says who is mentioned, never the text; the encrypted cache
  keeps the flag, a `mentions-seen.json` beside the drafts holds only ids and times); pinned
  messages with a bar above the history (Matrix, Telegram, demo); threads with a chip, a side
  panel and a composer of its own (Matrix, demo; a backend without threads gets a quote of the
  root); polls with a card in the message, a "Create a poll" dialog, voting and closing (Matrix,
  Talk with `talk-polls`, Telegram, demo). Every control is gated on the new capabilities `pins`,
  `threads` and `polls`. Protocol: `Message::mentions_me`, `thread_root` and `poll`, the types
  `Poll`, `PollOption` and `NewPoll`, the events `PinsChanged` and `PollChanged`, the requests
  `PinMessage`, `UnpinMessage`, `ListPinned`, `SendInThread`, `CreatePoll`, `VotePoll` and
  `ClosePoll`. Parsers for the new data have hostile-input tests and fuzz seeds
  (`matrix_events/polls.json`, `talk_json/poll*.json`, `telegram_updates/poll.json`). More tests for
  reactions.
- Formatting of messages. The composer has a formatting bar (buttons only for what the
  conversation's service shows, a preview of the message as the other side gets it, a note before
  sending that names what will arrive as plain text; the bar can be hidden and the choice is
  kept) and the shortcuts Ctrl+B, Ctrl+I, Ctrl+U, Ctrl+Shift+X and Ctrl+Shift+C. Typed
  Markdown works. A new document model in `whinchat-protocol` (`richtext`) holds the
  parser, the degradation (what a service cannot show becomes plain text, never dropped), the
  one allowlist sanitizer for received HTML and the writers; Teams gets HTML (through the same
  sanitizer as received HTML), Matrix `org.matrix.custom.html` with a plain `body`, Talk Markdown
  and Telegram entities; edits carry the formatting too. Colours come from a fixed palette,
  links are `http`, `https` or `mailto` only. IPC protocol version 8 (`OutgoingMessage.format`,
  request `EditMessageWith`). Fuzz target `richtext_parse`; `docs/formatting.md`.
- Global search: filter by person (picked from the people the encrypted index knows, by account and
  stable id; a person you joined in the contact book counts as one entry over all their accounts),
  by any two days with a keyboard-accessible calendar picker (the presets stay), and by kind of
  attachment (image, audio, video, document, archive, other, or any). All filters combine; a
  reversed date range or an unknown person finds nothing, never everything. Nothing new is written
  to disk: the index stays in memory, the cache stays sealed. Fuzz target `search_query`.
- Small comfort features (`docs/comfort.md`): a "Recently used" tab in the emoji picker and
  first in the reaction picker (24 at most, local, not exported, removed by "Delete all local
  data"); Up in an empty composer edits your last message; "Quote" in the message menu (key Q)
  quotes the selection or the whole message without making it an answer; a quote bar is now part
  of the encrypted draft; "Mark as unread" / "Mark as read" and "Mute…" (1 hour, 8 hours, 1 day,
  1 week, until turned on) and "Unmute" in the conversation menu, with the mutes listed in
  Settings > Notifications. Mutes and marks work locally for every backend (alarm contacts and
  keywords still break through a mute); `Backend::mark_unread` and `Backend::set_muted`
  (unsupported by default) pass them on to Matrix (`m.marked_unread`, push rule), Telegram
  (`toggleChatIsMarkedAsUnread`, `setChatNotificationSettings` with a duration), Talk
  (notification level) and Teams (`alerts`). IPC wire version 8 (`MarkUnread`, `SetMuted`).
- Chat windows: a conversation can be opened in a window of its own ("Open in new window" in
  the list menu and the header, Ctrl+Shift+N, the command palette). Each window has its own
  message list, composer state and scroll position; only the window you work in marks its chat
  as read; a chat that has a window is brought to the front instead of opened twice (also from a
  notification); up to 8 windows. Ctrl+W closes a chat window, Ctrl+Tab and Ctrl+Shift+Tab go
  through the windows, F6 moves between messages and composer, every window's title is its
  accessible name ("Chat: <name>"). Position and size are remembered per conversation, the open
  windows come back at the next start (setting "Restore chat windows", on by default) and are
  moved onto the screens that exist. The settings file keeps ids only; the list is not exported
  and goes with "Delete all local data". `--view chatWindow` for screenshots. See
  `docs/windows.md`.
- Chat windows of their own have the thread entries and the thread panel, the pin line and the poll dialog, like the main window (`docs/windows.md`).
- Unified contacts across all accounts (`docs/contacts-focus.md`): a local, encrypted contact
  book (`contacts.bin`, wiped by "Delete all local data", never exported) that joins the identities
  of one person into a contact with a name, colour and notes. Joining is always manual
  ("Join with …" or an accepted suggestion); suggestions (same name, same address or number where a
  backend exposes it, similar names) are only hints, "Not the same person" is remembered, and an
  unmerge gives every account back as it was. Contacts dialog (rail button, Ctrl+Shift+C), "Show
  contact" in the message menu, and the unified list feeds the mention completion.
- Focus profiles: named profiles with a status to show on all or chosen accounts (only where the
  service has a status and its privacy switch allows it, with the reason shown for every account
  that is skipped), muted accounts, areas and conversations, a notification policy (all, only
  alarm, none), an optional end timer and an optional weekly schedule. Quick switch in the sidebar,
  the tray menu and Ctrl+Shift+F; ending restores the previous status. Settings page "Focus".
- Alarm mode (off by default): chosen contacts, accounts of a person and plain keywords break
  through do not disturb, mute, schedules, pause and focus (except the policy "None") with an
  "Alarm" notification, optional alarm sound and a test button. Settings page "Alarm".
- Fuzz targets `gui_alarm_focus` and `contact_book`.
- Quick access (`docs/quick-access.md`): "Reply later" marks with a reminder (presets or a
  time of your own, a list with snooze and done, a notification that follows the pause, quiet
  hours and hide-content rules, a marker in the conversation list); local bookmarks of messages
  and conversations with a note and a tag (a reference only unless you keep a copy); text
  snippets with `{date}`, `{time}`, `{name}` and `{me}` (a `/` trigger in the composer, a
  picker, JSON import and export); and Ctrl+K as a command palette next to the quick switcher,
  with a registry in the core that other features add commands to. The lists live in an
  encrypted local file (`quick.bin`) with rollback protection and a replaceable key, and
  "Delete all local data" removes it. New fuzz targets: `quick_snippet`, `quick_fuzzy`,
  `quick_data`.
- Scheduled messages ("Send later" in the composer, `docs/scheduling-rules.md`): text,
  mentions, the quoted message and up to 10 files are kept encrypted on this computer
  (XChaCha20-Poly1305, own keyring entry, rollback protection, covered by the key rotation and
  by "Delete all local data") and sent through the normal send path at the chosen time, while
  Whinchat is running; the dialog says so. Presets or a typed local time with the exact time
  shown, summer time handled. A time that was missed by more than 5 minutes is never sent by
  itself: one dialog asks per item (send now, later, discard). The state `sending` is written
  before a send, so after a crash the item is asked about instead of sent twice. A list shows
  every item with its state; an item of a removed account stays visible as "Cannot be sent".
  Notices respect pause, quiet hours, do not disturb and "hide content".
- Rules (Settings, Rules): if account, sender, conversation or a word in the text matches,
  mute, bookmark, move to an area, sort lower, no notification, or never mute. In order, with a
  stop flag, switch per rule, a test over the recent messages, and JSON import and export.
  No regular expressions; the rules file is read strictly and with size limits (fuzz target
  `rules_json`).
- Local translation and summary (EXPERIMENTAL, off by default, forced off by the policy,
  `docs/ai.md`). Translation of single messages by the program `bergamot` (not part of
  Whinchat; the settings page says when it is not installed), run by a new sandboxed helper
  `whinchat-translate` (Landlock without network and read-only on exactly one model folder,
  seccomp deny list, memory limit; escape tests with a hostile engine) over a framed protocol.
  Language detection with `whatlang`, locally. Model manager: a versioned registry (the one
  shipped is empty; the user adds their own entries in `ai-models.json`), a download only on a
  click in a dialog that shows host, size and SHA-256 of every file (https, one host,
  public addresses only and pinned, same-host redirects, size cap, SHA-256 and size verified
  before the atomic install, no resume), delete and disk use. A message menu entry, a
  per-conversation toggle for incoming messages and a settings page. Summary of a
  conversation by an OpenAI-compatible server on this computer (or, after a confirmation,
  in the user's own network, never a public address): the dialog shows the number of
  messages and characters and the address before anything is sent; only the selected
  messages go out, quoted as data; the answer is untrusted plain text, shown and not stored;
  optional bearer token in the keyring; typed errors. Translations and summaries stay in
  memory and are forgotten on lock and wipe. Data sheet flows
  `translation-models-download` and `summary-local-server`. New crates `whinchat-ai`
  and `whinchat-translate`; fuzz targets `ai_registry`, `ai_summary_json`, `ai_endpoint`,
  `ai_settings`, `translate_frame`.

#### Interface and help

- Setup assistant on the first start of a new profile: language, look, privacy (it only shows the switches that exist and changes none by itself; nothing that sends data is turned on), the first account (the normal sign-in) and notifications. Every step and the whole assistant can be skipped, Back works, Esc skips it; it is never shown for a profile that has an account or a settings file. `firstStartDone` is kept in the settings file (a file without the key counts as done; the settings export does not carry it) and Settings > General has "Run the setup again". `--demo --view wizard[:step]` shows it; plain `--demo` does not.
- Plain error messages: one shared notice (`ProblemNotice`) with a message in plain words, the next step to take and a folded "Details" (code, step and version only, never a secret or a message). Used for sign-in, a failed send, the offline banner, the stopped-backend notice and, new, a settings or account file that cannot be written (`error-storage`). The places not moved yet are listed in `docs/gui-contract.md`.
- In-app help (F1, the question mark in the left bar, Settings > General): start tips, the shortcut list, what the padlock levels of messages and of calls mean, and "What's new" built into the program (`crates/whinchat-gui/data/whatsnew.md`, English, German and French). Works offline. F1 is reserved: it cannot be chosen as a panic key or push-to-talk key.
- `docs/manual.md`: the user manual.
- The user manual inside the program (Help or Settings > General, "Open the manual"): contents, the
  text of each section and a full-text search that marks every hit; Enter and Shift+Enter walk the
  hits, everything works with the keyboard and in a 360 px window. English (`docs/manual.md`),
  German and French (`crates/whinchat-gui/data/manual.de.md`, `manual.fr.md`), built in: no file or
  network access. The manual now covers the ring tone, the reconnect after a network change, calls
  to the local network, the paused voice recording and the memory warning of an import.
- "What's new" in the help lists every user-visible change of this version (21 lines) in English,
  German and French, and marks what is experimental.
- `docs/known-limitations.md`: what 0.1.0-alpha.1 lacks and what was only tested against mocks,
  fakes and local test servers.

#### Organisations, network and plugins

- **Organisation policy.** Files in `/etc/whinchat/policy.d/*.toml` (Flatpak:
  the host's `/etc` when given to the sandbox) can fix settings, allow only some
  backends and servers, require quantum-safe connections, limit how long the
  cache keeps messages, forbid plugins, crash reports, local AI and OpenPGP key
  lookups, and force the update check on or off. A policy only restricts; files
  that are not root-owned, are writable by others, are links or are invalid are
  ignored with a warning (`strict_on_error` refuses new accounts instead). The
  new Policy page in Settings shows what is fixed and by which file; fixed
  controls are disabled with "Managed by your organisation". See
  [docs/enterprise.md](docs/enterprise.md).
- **Own certificate authorities and proxy.** Settings, Network adds root
  certificates (to the system's, checks stay on) and an HTTP(S) proxy over
  `CONNECT` with an optional login (only for an `https://` proxy, kept in the
  keyring) and a `NO_PROXY` list; the environment is the default. TLS stays end
  to end and the backend sandboxes allow exactly the proxy's port. The security
  details show them.
- **Support bundle.** Settings, Support writes a `.tar.gz` with versions, system
  facts, a fixed list of settings, the policy summary, process states and
  scrubbed log tails, but no messages, tokens or keys, and host names only when
  asked. It is never uploaded.
- Fuzz targets `policy_parse` and `net_settings`.
- **Plugins, link previews and model downloads now go through the proxy.** They used
  to connect directly because the SSRF protection (resolve, check, pin the address)
  cannot work when a proxy resolves the name. One shared function
  (`whinchat_plugin_net::Egress::connect`) now decides per connection: no proxy applies:
  as before (pinned, public addresses only); a proxy applies: the name is checked in
  front (no address in any spelling, no `localhost`/`.local`/`.internal`/... names, no
  address spelled into a name, `https` on 443, no login), on every redirect hop too, and
  the proxy resolves it. A broken proxy setting, or a policy that requires a proxy while
  none applies, refuses the connection; a proxy that fails fails the request; there is
  never a fallback to a direct connection. The plugins' host lists, the link preview caps
  and the model checksums are unchanged. New policy keys `require_proxy` and
  `[network] deny_hosts` (restrictions only). Settings, Network shows for each path whether
  it goes through the proxy, direct, is refused or is a local server. The residual risk
  (the proxy resolves names) is described in `docs/enterprise.md`, "Proxy and SSRF".
  Telegram: `whinchat-host` hands the proxy decision (`NetConf::transport_proxy`) to TDLib; a
  policy `require_proxy` without a proxy keeps Telegram accounts from connecting. Fuzz target `proxy_route`.
- Plugin `http_get` now has a real provider, in the interface process (new crate
  `whinchat-plugin-net`): only the hosts the user granted (one spelling: case, IDNA and one
  trailing dot are normalised), name lookup by the application with **every** resolved address
  checked (private, loopback, link-local, unique-local, CGNAT, multicast, reserved,
  documentation and benchmarking ranges, and IPv4-mapped, 6to4 and NAT64 forms of those; one
  blocked address in the answer refuses the request) and the connection pinned to the checked
  addresses, so DNS rebinding cannot redirect it. Redirects are followed (at most 3) only to
  hosts that are on the list too, over https, and the lookup and checks run again for every
  hop; no cookies, credentials or referrer. Answers: 200 only, 16 KiB of headers, no
  compression (refused), 128 KiB of body at most (reading stops at the limit and the call
  fails), 10 s in all; 30 requests a minute and 2 under way per plugin. Every request is a line
  of the connection log (host and sizes, feature `plugins:<name>`). The permission dialog says
  that redirects, addresses inside the user's network and credentials are never involved.
  Fuzz target `plugin_net`.

#### Tests, tools and build

- `scripts/check-release-ready.sh` reports entries still under `[Unreleased]` (an error with
  `--release`) and headings repeated in the section of the version; tested in
  `tools/test-release-scripts.sh`.
- Load and soak tools: `tools/perf-cache.sh` (cache, list models and core at 10 accounts, 2,000
  conversations and 500,000 synthetic messages), `tools/perf-gui.sh` (start-up, memory and idle CPU
  of the offscreen demo at scale, `WHINCHAT_DEMO_SCALE`) and `tools/soak-demo.sh` (a long run with
  samples of memory, file handles and threads, and a verdict on steady growth). All use their own
  folders and never the real profile. Automated fault tests for a full or refusing disk, a damaged
  cache folder and the interface's reaction to both.
- A test runs the real `Main.qml` offscreen with the demo backend (`--demo --ui-report`) and checks what is visible and has state at the three demo levels, in the second window and under every dialog (`docs/gui-contract.md`).
- `--demo --screenshot` has `--chat <account>:<id>` and `--draft <text>` and many more views (format bar, poll dialog, pins, thread, "@ me", search filters, mute list, voice message and recording, gallery and viewer, conversation menu), for demo pictures.
- CI on other distributions: `.github/workflows/distros.yml` builds and tests the workspace
  and runs the QML tests on Ubuntu 24.04, Debian 13 and the current Fedora in containers
  (`scripts/ci-distro.sh`, the same script runs in rootless podman). Skipped tests are
  listed as warnings and in the job summary. Reports only; `ci.yml` and its required checks
  are unchanged. Overview of all workflows: `docs/ci.md`.
- `scripts/flatpak-lint.sh` runs `flatpak-builder-lint`, `appstreamcli` and
  `desktop-file-validate` on the Flatpak manifest and the metadata (also a warn-only CI job
  and a step of `scripts/package-check.sh`). The metainfo gained `vcs-browser` and keywords,
  and says that the app wants an internet connection.
- CycloneDX SBOM per shipped binary: `scripts/make-sbom.sh` (cargo-cyclonedx pinned, output
  deterministic, an archive added to `SHA256SUMS`), and the workflow
  `.github/workflows/release-artifacts.yml` that builds tarball and SBOM on a tag or on demand
  and keeps them as a workflow artifact. It signs and publishes nothing: the owner signs
  (`docs/releasing.md`). `scripts/check-release-ready.sh` warns if the SBOM script is missing.
- Reproducible-build check: `scripts/repro-check.sh` builds the release binaries twice in
  different directories and compares them; `.github/workflows/reproducible.yml` runs it
  weekly and on `main`/`dev` as a warning that never blocks.

#### Backends, interface and the foundations

- Experimental plugins (off by default) run in a sandboxed process of their own,
  `whinchat-plugin-host` (one process per plugin, Landlock with no rules, a seccomp list of
  about 40 calls without any file, socket or process call, no network). Wasmtime lives only in
  that process; the interface no longer links it. A plugin's `http_get` is a request over the
  pipe that the interface's broker answers after checking the permission, the host list, the URL
  rules and the size (no redirect is followed, 128 KiB at most). The supervisor kills a process
  that crashes, times out or breaks the protocol, marks the plugin failed and restarts it with an
  exponential backoff (a user action after 5 failures in a row). New wire protocol
  `whinchat_ipc::plugin` (fuzz target `plugin_ipc_frame`); `WIRE_VERSION` of the account hosts is
  unchanged.
- Settings page "Plugins" (experimental): master switch (off), the plugins of
  `<data>/whinchat/plugins/`, per plugin a switch, its state (off, starts when used, running,
  failed), permission dialog that lists exactly the requested servers, revoke, retry, and a
  "Test plugin" action for the mock plugin (no network). Granted servers appear in the data sheet.
  English, German and French texts.
- Packaging builds and installs `whinchat-plugin-host` (`scripts/dev.sh install`, Flatpak,
  Arch).

- `whinchat-gui`: the week of the calendar is now a time grid: hours down the side, one
  column per day, all-day appointments in a strip on top, blocks placed and sized by time,
  overlapping appointments side by side, a line at the current time, account colours, and
  keyboard navigation with names for screen readers. The agenda view stays. Layout maths in
  `CalendarGrid.js`, tested without a window.
- `whinchat-gui`: create, change and delete appointments from the calendar view, **off by
  default** per account ("Allow changing appointments", never exported, ignored on import).
  Every change first becomes a proposal; a question names the account, the calendar, the
  title and the time, and only its button (the proposal's single-use token) writes. Works for
  Teams (Graph, `Calendars.ReadWrite`) and Nextcloud (CalDAV). A change or delete carries the
  version tag the person saw (`If-Match`); a conflict is reported and never overwritten.
  Busy blocks made by the mirroring, series members and appointments with hidden titles are
  not changed from here. New texts in en, de, fr (machine translated). Tests: core flow with
  fake backends, mock-driven QML flow, iCal writer injection tests, and a new fuzz target
  `ical_generate` (round trip).
- Matrix: verification of other people and an opt-in key backup. New trait methods
  `Backend::list_members` (the people of a conversation with the verification state of their
  keys), `key_backup_state`, `enable_key_backup` and `restore_key_backup`, the capability
  `key_backup`, and the types `Member`, `KeyBackupState` and `RecoveryKey` (its `Debug` is
  redacted and its text is erased on drop). Wire version 6. The Matrix backend implements them
  with the SDK's recovery API: the backup is set up only when asked for, the recovery key is
  returned once and never stored, logged or recorded in the traffic log, a wrong key is
  `PermissionDenied`, and setting up a second time is refused so that a key the person wrote
  down is never replaced silently. The local test instance gets a fifth user (`erin`) for the
  backup test; the verification test also checks the people list.
- `whinchat-gui`: verify other people. A people button in the header of a conversation (for
  backends that can verify) opens the list of members with a shield (check mark when
  verified) and a "Verify" button; the dialog compares emoji with the person. An incoming
  request from a person raises a notification (it does not name the person when notification
  content is hidden) and opens the dialog, which only offers to accept or decline: nothing is
  accepted or confirmed without a click. `App.verifyJson` gains `with`; new `App.membersJson`.
- `whinchat-gui`: key backup in the account settings (Matrix). Shows whether a backup exists,
  sets one up on request and shows the recovery key once on screen (no copy button, not
  stored, not logged), and restores the keys from a typed recovery key. New `App.keyBackupJson`
  and invokables, see `docs/gui-contract.md`; English, German and French texts.
- `whinchat-backend-telegram`: EXPERIMENTAL file attachments (send, download on click,
  previews) through TDLib's `sendMessage`/`downloadFile`, tested against the fake TDLib only
  and never run against a real TDLib or Telegram. Received media (document, photo, video,
  audio, animation, voice and video notes) is listed in `Message::attachment_info` without any
  download, and TDLib's own auto-download is switched off. Limit 100 MiB, checked before a file
  is read or requested; uploads come from the profile's staging folder (links and `..` are
  refused) or inline, under a sanitised name; downloads are streamed in 64 KiB chunks through the
  common download guard and TDLib's plaintext copy is deleted afterwards. The privacy switch
  `attachments` turns it off. No new hosts. The Qt front end resolves the staging folder of
  Telegram accounts like the others. See `docs/telegram.md` ("Files").
- `whinchat-gui`: calendar. A read-only view (week and agenda) over all accounts with a
  calendar, in account colours, with overlaps between accounts marked and clear empty, error
  and permission-missing states (the missing scope is named). Open it with the rail button
  or Ctrl+Shift+K; keyboard navigation and screen reader names included. In the account
  settings: an optional "Busy" blocker per account pair (off by default; time block only, no
  details, origin marker, only own copies are deleted), real-time sync per pair and
  direction (off by default, strong warning with confirmation, dry-run preview), a manual
  "Mirror now". The hub runs the sync engine on a 60 s scheduler only in a real run and only
  for pairs switched on. The switches are never exported and are ignored on import. New
  singleton `Calendar`, demo calendars with synthetic appointments, French texts machine
  translated.
- `whinchat-gui`: message functions and files. Reply with a quote (context menu, bar above the
  input), edit and delete own messages (delete asks first), reactions (chips with counters, the
  own highlighted, the picker follows the backend's list), `@` mentions with a list of people
  from `search_people`, Markdown in the input and in messages (bold, italic, code, quotes,
  links; the text is always escaped, only a few tags exist, a link opens after a dialog that
  shows its real address), an emoji picker from a built-in list (categories, search in English
  and German, no outside source), and a draft per conversation, encrypted with the cipher and
  the key store of the message cache (no key store: memory only). Attachments: send with a file
  chooser (the size limit is checked before anything is read; big files go through the
  backend's staging folder), show name, size and kind, picture previews made by the decoder
  process (the GUI never decodes the original), save only on click with progress, cancel and a
  clear error, the file name made safe. Every function is hidden when the backend does not
  offer it. The message list has a keyboard cursor (Ctrl+Up/Down). New singleton `Messaging`,
  new roles of `MessagesModel`, new fuzz target `markdown_render`, QML tests and a richer demo
  backend. See `docs/gui-contract.md` ("Messages: ...") and `docs/shortcuts.md`.
- EXPERIMENTAL plugin interface (`whinchat-plugins`, off by default, not wired into
  the GUI yet). Plugins are WebAssembly core modules run by wasmtime (Cranelift, no
  WASI, no component model) with no file and no network access; the only way out is a
  host API of two functions (`log`, `http_get`), each behind a permission that the
  manifest declares and the user grants per plugin (default denied, stored, bound to the
  module's SHA-256). `http_get` is HTTPS GET to the manifest's host allowlist through a
  provider the application supplies. Limits: fuel, wall-clock epoch, memory, stack, answer,
  log and request sizes. Plugins load only from the user's plugin folder, with a manifest
  (name, version, API version, permissions, hosts, SHA-256), never from the network. Sample
  plugin `plugins/gif-search-mock` (mock provider, no real service, `scripts/build-plugins.sh`),
  fuzz targets `plugin_manifest` and `plugin_host_api`. Costs about 11 MB of binary and
  44 s of clean build time per binary that links it. See `docs/plugins.md` (threat model,
  why it does not run in the sandbox process yet).
- `whinchat-gui`: an encrypted message cache per account with offline reading and full-text
  search across all accounts. Append-only segment files with XChaCha20-Poly1305 (associated data
  binds account, segment and sequence), one random data key per account that lives only in the
  system keyring (no keyring: the cache is off, never plaintext), a rollback counter, and
  tamper, swap, replay and truncation detection. An in-memory index (diacritics folding,
  prefix, phrase, AND, ranking, snippets, filters, bound of 200,000 messages) is built in the
  background. Retention off, 7 days, 30 days (default), 1 year or forever, pruned at start and
  daily. The sidebar search field searches all accounts from three characters, a hit opens the
  conversation at the message; offline the cached history is shown and the composer is off. New
  settings page "Message cache". Wiped by sign-out, account removal and "Delete all local data".
  Fuzz target `cache_segment`. See `docs/cache.md` and `docs/gui-contract.md`.
- Telegram. `whinchat-backend-telegram` (backend id `telegram`) uses TDLib's JSON
  interface, loaded with `dlopen` at run time (no build dependency; a missing
  library is a clear `Unsupported`; TDLib is BSL-1.0, see
  `THIRD-PARTY-LICENSES.md`). Sign-in is stepwise: phone number, code, optional
  two-step password (new in the trait: `Capabilities::stepwise_sign_in`,
  `Backend::continue_sign_in`, `SignInOutcome`; new wire request `ContinueSignIn`
  with a redacted input, `WIRE_VERSION` 4). Conversations, history, sending with
  quotes and mentions (UTF-16 ranges), edit, delete, reactions, read marks,
  events and reconnects. API id and hash only from the environment or the
  keyring (`WHINCHAT_TELEGRAM_API_ID`, `WHINCHAT_TELEGRAM_API_HASH`), never in the
  repository; without them the backend is "not configured". The TDLib database
  is encrypted with a key in the keyring. Attachments, people search and the
  rest are `Unsupported`. Tested against a scripted fake client only; the
  `dlopen` layer and the sandbox's system call list have not been run against a
  real TDLib. Fuzz target `telegram_updates`. See `docs/telegram.md`.
- Calendar. `whinchat-backend-selfhosted` reads and writes the calendars of a
  Nextcloud server through CalDAV (discovery, time-range queries, own iCalendar
  reader with bounded recurrence expansion, time zones, all-day and cancelled
  events, `If-Match` writes, a stale etag is `Conflict`); `whinchat-backend-corp`
  reads and writes Teams calendars through Microsoft Graph as far as the Graph
  token's permission goes (`Calendars.Read` reads, `Calendars.ReadWrite` writes,
  otherwise a permission error that names it; no consent flow). Both have the
  feature keys `calendar` and `calendar-sync` in the data sheet and the privacy
  settings. `whinchat-gui` has a Qt-free core module for a merged agenda,
  conflict groups between accounts and optional busy-block mirroring between
  accounts (origin marker, only own blocks are changed, loop free, idempotent,
  dry run, write caps, kill switch). Everything is off by default, nothing starts
  the mirroring yet, and the settings export never carries its switches (the
  account store is version 3). Fuzz targets `ical_parse` and `caldav_multistatus`.
  See `docs/calendar.md`.
- Attachments in both backends (`send_attachment`, `Message::attachment_info`,
  `fetch_attachment`, `fetch_thumbnail`). Teams: OneDrive chat files (simple
  PUT or upload session, cancelled on drop). Talk: WebDAV `PUT` plus share
  (`shareType` 10), previews through `core/preview`. Limit 100 MiB; size checked
  before reading; download only on an explicit call. New in `whinchat-protocol`:
  `sanitize_filename` (one shared, fuzzed file name sanitiser), content-type
  checks and a `DownloadGuard` (announced size, truncation, type mismatch).
  The data-sheet flow `files` is now `attachments` (optional). New fuzz target
  `filename_sanitize`. See `docs/backend-contract.md`.
- `whinchat-gui`: desktop notifications (freedesktop portal, with a fallback to the older
  notification interface), a weekly do-not-disturb schedule and the notification settings per
  area (new settings page "Notifications"), a manual pause (30 minutes, 1 hour, until tomorrow
  morning) in the rail and the tray menu, rate limits (one per conversation per 3 s, ten a
  minute, then one summary), a tray icon with the number of unread messages (a StatusNotifierItem
  served by the core, no new library; closing to the tray is a setting, off by default), the unread number in the
  window title and as a launcher badge. Notifications are local and use no network. In `--demo`
  they are listed on the settings page instead of shown. See `docs/gui-contract.md`.
- Message actions in both backends (`docs/backend-contract.md`): replies, mentions (on send and on
  received messages), edit, delete, reactions and people search through the `Backend` trait, with
  `MessageEdited`, `MessageDeleted` and `ReactionsChanged` events and capability flags. Teams (corp)
  keeps the code in `trait_actions.rs` and `teams_mentions.rs` (escaped markup, fuzz target
  `teams_mentions`); Nextcloud Talk probes the server's capabilities and caches them. New optional
  data sheet flows `reactions` and `edit` in both backends; a switched-off feature or a host not on
  the data sheet fails closed before any request. `scripts/talk-instance.sh` takes `TALK_PREFIX`
  to run a second test instance.
- `whinchat-gui`: status sync (per account switches to share a presence change with other accounts
  and to follow others, both off by default, loop-safe), export and import of the settings as a
  JSON file with a preview, undo and placeholders for accounts that need a sign-in (no credential
  ever comes from a file), and an optional update check (off by default, one request to the
  GitHub releases API at most once a day, a notice only, never a download). See
  `docs/gui-contract.md`.
- `whinchat-ipc` and `whinchat-host`: process isolation (the interface uses it, see the
  entry below). Every backend account can run in its own
  `whinchat-host` process behind a versioned wire protocol (length-prefixed
  `postcard` frames, 4 MiB limit, total decoders with `decode_frame` and
  `decode_message` as fuzz entry points). `serve` answers requests of every
  `Backend` and `BackendFactory` method with a local backend, with cancellation,
  chunked lists, credit-controlled event and attachment streams, and a check
  that every call names the one account of the process. `RemoteBackend`
  implements `Backend` over the wire and survives restarts of the process
  (events resume after `Reconnecting`, privacy and security settings are
  replayed). `ProcessBackendFactory` is a `BackendFactory` that starts,
  watches (heartbeat) and restarts the host processes with backoff and a
  `ProcessState` per account; the sandbox has a hook. See `docs/ipc.md`.
- Sandbox and decoder process (`whinchat-sandbox`, `whinchat-decoder`, `docs/sandbox.md`).
  Every `whinchat-host` puts a sandbox on itself before it opens a connection:
  Landlock (files only below the account's own folders, TCP connect only to the
  ports it needs, unix sockets only the session bus, no signals or abstract
  sockets outside the process), a seccomp allow-list per backend (every other call
  ends the process), `NO_NEW_PRIVS`, not dumpable, no core files, descriptor and
  address-space limits, death with the supervisor, a reduced environment. The first
  account (empty profile name) never gets the folder of the other profiles.
  `--allow-rw <path>` and `ProcessBackendFactory::with_allowed_rw` add folders.
  `whinchat-decoder` decodes images (PNG, JPEG, GIF, WebP, with size and pixel
  limits), extracts link previews from HTML and checks attachment headers in a
  process with no files and no network (12 system calls); `Decoder` in
  `whinchat-ipc` calls it with timeouts and restarts it after a crash. Escape tests
  with a probe binary (`whinchat-sandbox/tests/escape.rs`), a keyring round trip
  inside the sandbox, fuzz targets `wire_frame`, `wire_message` and
  `decoder_frame` (10 minutes each, no finding), and a tracer (`syscall-trace`) to derive the call lists.
- The handshake carries the sandbox report: `Welcome::Accepted` has a new field
  `sandbox`, `WIRE_VERSION` is 2 (an old host or interface is rejected cleanly).
  `RemoteBackend::sandbox_report()` and `ProcessControl::sandbox_report()` give it
  to the interface.
- GUI: every account runs in its own `whinchat-host` process, started and watched by the
  interface, which holds no sign-in, token or keyring access any more (sign-in flows pass
  the login address and the one-time return address through the existing wire calls).
  The host is found next to the executable, never through `PATH`; `scripts/dev.sh install`,
  the Arch package and the Flatpak install it next to `whinchat`. `--in-process` (debug
  builds only) keeps the old single-process mode, `--demo` stays in process. The process
  state (starting, running, restarting, failed, stopped) shows in the account list and the
  account settings in plain words, with the restart count in a tooltip, the sandbox line as
  a placeholder until the host reports it, and a "Restart" button after a failure; the
  conversations of a restarting account stay, marked; the composer waits with a hint and
  keeps what was typed; a message sent meanwhile waits and is never dropped. After a
  restart the conversations and open histories are fetched again (counters are the
  backend's, nothing twice). Scrolling up loads older messages in chunks (`loadOlder`,
  `currentHasOlder`, `currentLoadingOlder`); lists are read through the chunked methods
  `Backend::conversations_stream` and `messages_stream` (default methods in
  `whinchat-protocol`). New `--process` option for demo screenshots, `--view accounts`.
  See `docs/ipc.md` and `docs/gui-contract.md`.
- GUI: keyboard shortcuts (quick switcher Ctrl+K over all accounts, navigation,
  area switch, F6 focus zones, help dialog; `docs/shortcuts.md`), accessibility
  work (names and roles, focus ring contrast test, focus handling in dialogs,
  reduced motion that follows the desktop or a setting, 32 px touch targets),
  text size from 80 to 200 percent driven by one factor in `Theme`, a compact
  view, and a split view with two conversations side by side (second pane with
  its own messages model; only the pane in focus marks its conversation read).
  New `--font-scale`, `--compact` and `--split` options for screenshots.

- `whinchat-backend-matrix`: backend for Matrix homeservers (id `matrix`) on
  matrix-rust-sdk with rustls and the SDK's encrypted sqlite store: password
  sign-in (the password is not stored; token and store passphrase go to the
  keyring), rooms and history, sending, edit, delete, reactions, replies,
  mentions, attachments up to 50 MiB, typing, read receipts and presence that
  follow the privacy settings, end-to-end encryption with emoji verification,
  transport report from the real connection (the SDK's HTTP client carries the
  connector layer of `whinchat-tls`; `require_quantum_safe` is checked before the
  first request byte), `allow_unprotected` enforcement, and a data sheet that lists only the
  configured homeserver. Backend tests: unit tests with mock data and
  integration tests against a local Synapse (`scripts/matrix-instance.sh`,
  `scripts/matrix-integration.sh`, `docs/matrix-test-instance.md`).
- `whinchat-protocol`: optional `Backend` methods `sign_in_with_password` and
  the emoji verification (`start_verification`, `accept_verification`,
  `verification_emojis`, `confirm_verification`, `cancel_verification`) with
  `Unsupported` defaults, the `Event::Verification` event and the capability
  flags `password_sign_in` and `device_verification`. See
  `docs/backend-contract.md`.
- `whinchat-gui`: Matrix in the list of backends (en, de, fr texts) and a sign-in
  form for backends that sign in with a password (`needsPassword`,
  `beginPasswordSignIn`: server address, user name and password; the password
  goes to the backend once and is kept nowhere). See `docs/gui-contract.md`.
- `whinchat-ipc` and `whinchat-host`: `WIRE_VERSION` 2 carries password sign-in
  and the emoji verification (requests, the emoji response, `Event::Verification`);
  the password is redacted in `Debug`. `whinchat-host --backend matrix` runs the
  Matrix backend in its own process.
- Fuzz target `matrix_events` (event decoding, text helpers, homeserver address,
  profile file, stored sign-in).
- `whinchat-protocol`: the optional parts of the `Backend` contract, all default
  methods that fail with `Unsupported` and new `Capabilities` flags (default
  off): attachments (`send_attachment`, `fetch_attachment`, `fetch_thumbnail`,
  `Message::attachment_info`, size limits), message actions (`send_message_with`
  with quote and mentions, `edit_message`, `delete_message`, `react`,
  `search_people`, reactions, edited and deleted flags), calendar
  (`list_calendars`, `list_events`, `create_event`, `update_event`,
  `delete_event`), new events and feature keys, and `ErrorKind::Conflict`. See
  `docs/backend-contract.md`.
- Packaging, first pass: Flatpak (`packaging/flatpak`, KDE 6.11 runtime, offline
  cargo sources, AppStream metadata) and an improved Arch `PKGBUILD` built from a
  release tarball, with scripts for the build and the release checksum. See
  `docs/packaging.md`.
- Cargo workspace with three crates: `whinchat-protocol`,
  `whinchat-backend-corp` and `whinchat-cli`.
- `whinchat-protocol`: the `Backend` trait and its types for accounts,
  conversations, messages and presence.
- `whinchat-protocol`: Fluent localisation scaffold (`Localizer`), English as
  the default and the fallback.
- `whinchat-backend-corp`: sign-in, push channel, configuration, networking,
  redaction and sanitising code, and the API clients for chats, messages,
  teams and channels, derived from OST (MIT). See `THIRD-PARTY-LICENSES.md`.
- `whinchat-backend-corp`: texts through Fluent (`locales/en`, `locales/de`),
  `i18n::install` sets the app language; lists are joined with ICU list
  patterns. German texts fall back to English where missing.
- `whinchat-cli`: command-line client on top of the `Backend` trait (login,
  accounts, chats, read, send, presence, watch). Tokens stay in the keyring.
- Logo and branding files in `assets/branding` (CC BY-SA 4.0, name and logo
  reserved as trademarks), shown in the README.
- Linux integration prepared: application id `eu.whinchat.Whinchat`, a desktop
  entry in `assets/linux`, and `scripts/dev.sh install` puts the icons into the
  hicolor theme under `~/.local/share/icons`.

- `whinchat-gui`: the Qt Quick front end (`whinchat`), built with cxx-qt. A Qt-free
  core talks to the backends through the `Backend` trait only, several backends
  at once, with a demo backend (`--demo`). The interface covers sign-in (a window of the
  app with Qt WebEngine, including a prompt for security keys and passkeys, or a
  device code), accounts, conversations with unread markers, history,
  sending, live incoming messages, presence and settings (language, theme).
  Own design with a light and a dark theme from the logo colours, Phosphor
  icons (MIT) and Atkinson Hyperlegible (OFL); all texts through Fluent.
- `scripts/dev.sh install` installs the GUI, the desktop entry and the icons;
  `packaging/arch/PKGBUILD` is a draft.
- The notes chat is part of the conversation list of every account.
- Several accounts at once: `whinchat-gui` runs any number of accounts of both
  backends, including two Teams accounts of different tenants, in one process.
  Accounts have a name, colour and abbreviation of their own and can be grouped
  into areas (Work, Private, ...); the conversation list merges the accounts of
  the selected area.
- `whinchat-backend-selfhosted`: backend for Nextcloud Talk on a self-hosted
  server (id `talk`): Login Flow v2 sign-in with the app password kept in the
  keyring, rooms, messages, presence and unread counts. The server address is
  asked for before sign-in.
- Protection levels: unprotected, encrypted, end-to-end encrypted and
  quantum-safe, taken from what a connection negotiated (TLS version, key
  exchange, end-to-end state). Each has its own padlock icon, label and tooltip,
  and a details dialog; shown per account and per conversation.
- Optional quantum-safe-only mode: refuses every connection without a
  post-quantum key exchange.
- Privacy settings per account (read receipts, typing indicator, optional
  features) and global (external content only on click, notifications without
  message text, delete all local data).
- Data sheet per account (which feature contacts which hosts, with which kind
  of data) and a local log of the outgoing connections of the last 24 hours;
  the log never holds content. The Teams backend refuses a connection to a host
  that is not in its sheet.
- `whinchat-protocol`: `Capabilities`, `SecurityInfo`, `ProtectionLevel`,
  `SecurityPolicy`, `DataSheet`, `PrivacySettings`, `TrafficRecord`,
  `BackendFactory`, the events `Unread`, `Typing` and `Traffic`, the unread
  count of a conversation and `ErrorKind::InsecureConnection`.
- A local Nextcloud Talk test instance (`scripts/talk-instance.sh`, see
  `docs/talk-test-instance.md`) and `tools/run-gui-tests.sh` for the headless
  QML unit tests, with a CI job.
- Four security icons (`security-*.svg`), original drawings of the project.
- `whinchat-gui`: Telegram in the account chooser, marked "Experimental" (en, de, fr), with a
  sign-in page for the stepwise sign-in: phone number, code and, if the account has one, the
  two-step password (masked). Each input goes to the backend once (`continue_sign_in`) and is
  never kept, logged or stored. "Not configured" (API id and hash missing) and "TDLib not
  found" show their own texts that point to `docs/telegram.md`. New `App` members
  `beginStepwiseSignIn`, `continueSignIn`, `signInStep` and `signInState` `step`; `BACKENDS`
  and the debug in-process table list `telegram`.
- `whinchat-gui`: device verification of a Matrix account. The account settings offer "Verify
  device" (when the backend has `device_verification`); a dialog asks the account's other
  devices, shows the seven emoji with their names, confirms or reports a mismatch, and shows
  every state and error. An incoming request is taken and shown. New `App.verifyJson`, the
  invokables `startVerification`, `acceptVerification`, `confirmVerification`,
  `cancelVerification`, `closeVerification` and the role `capVerification`. The trait and the
  wire protocol needed no change; what the interface still lacks (verifying other people, a
  notification for an incoming request) is listed in `docs/gui-contract.md`. Tested with a
  scripted fake backend and in the QML tests.
- Text snippets can have an abbreviation: type / in an empty message field and then the
  abbreviation or a part of the name; a preview shows the text with its placeholders filled in
  before it goes into the message field, and nothing is ever sent by itself
  (docs/quick-access.md).
- Catch up quickly: a line "New" above the first unread message, Shift+Page Up or a button to
  jump to it, and "Mark all as read" for an account, an area (also "All") or a Matrix space,
  after a question; read receipts follow each account's switch (docs/comfort.md).
- Reply later: the panic lock withdraws reminders that are on the screen; a reminder that falls
  due while locked does not name the conversation (with a keyring it waits for the unlock); Tab
  and Shift+Tab reach every row of the reply-later list in order.
- Status for several accounts: set one status on the accounts you choose (status menu or Ctrl+K)
  for 30 minutes to tomorrow 08:00; each account gets back its previous status afterwards, also
  after a restart, and accounts that cannot show a status are greyed out with the reason.
- Drafts per conversation, sealed (XChaCha20-Poly1305, key in the keyring) in drafts.bin: they
  survive a restart and a crash, the conversation list marks conversations with a draft (never
  the text), and the panic lock always deletes them together with their key.

### Changed

- Matrix, Talk and Mattermost send `User-Agent: Whinchat` without the program version; Telegram
  gets `application_version` with major and minor only (`0.1`). Teams is unchanged
  (`docs/threat-model.md`).
- The Matrix data sheet says on its read-receipts row what switching them off does: other people
  do not see what you have read, your homeserver still stores your read position so that your
  devices stay in sync (it said that nothing is sent).
- Demo mode (`--demo`): the first account no longer claims post-quantum end-to-end encryption
  ("MLS-PQ", level quantum-safe), which no real backend negotiates. It has post-quantum TLS with
  Megolm/Olm as Matrix does (level end-to-end); a third of its conversations stay unverified
  (`docs/gui-contract.md`).
- Encrypted backups (settings, OpenPGP key) are written with scrypt 2^17 (128 MiB) instead of
  2^18. On import the work factor is read first: up to 256 MiB opens as before (older backups
  included), 512 MiB or 1 GiB only after the person allows the memory in the dialog, more is
  refused before the passphrase is used. `docs/backup.md`.
- OpenPGP: new keys lock their secret parts with Argon2id (64 MiB) and AES-256/OCB instead of the
  iterated SHA-256 S2K; the key stays a v4 key (same public key). The key backup holds a copy
  locked again with the key's passphrase in the iterated form GnuPG 2.4 imports (the dialog asks
  for that passphrase). Every unlock bounds the Argon2 work (at most 256 MiB); a secret key asking
  for more is refused at import. `docs/keys-and-trust.md`, "Secret key protection".
- The URL check of `http_get` accepts one trailing dot and any capitalisation of a listed
  host and requests the one normalised spelling.
- On the first start after the update, the files of existing Talk, Matrix and Telegram
  accounts are moved to the new layout, before any host starts. Before it moves anything it
  copies the old layout to `<backend>.pre-migration-<n>` next to it (owner-only; kept, the
  program never deletes it; delete it yourself when everything works; "Delete all local
  data" removes it), moves by rename with a journal (a crash is resumed), and on any
  error rolls back and leaves your data untouched. The files of Telegram uploads by path
  (`staging`) now lie in the profile's own folder, where the host can read them.
  Going back to an older version needs the copy (`docs/data-layout.md`).
- The cache no longer checks the retention once a day but every minute, and compacts the files
  when messages expired.

- The corp, Talk and update-check HTTP clients say `no_gzip()` explicitly (and enable
  reqwest's `gzip` feature themselves): matrix-sdk turns that feature on for the
  whole build, which would otherwise make them inflate bodies on their own.

- `whinchat-host` and `whinchat-decoder` refuse to start (exit status 3) when the kernel gives no
  Landlock enforcement or seccomp cannot be installed. Only debug builds and builds
  with the feature `developer` of `whinchat-sandbox` read `WHINCHAT_SANDBOX=off|log`.

- Breaking: the `Backend` trait takes the account on every call, and a backend
  can serve several accounts. Code that implements or calls the trait must pass
  an `AccountId`.
- All types of `whinchat-protocol` are `serde`-serialisable, so a backend can
  later run behind an IPC boundary.
- `whinchat-backend-corp` keeps its state (sign-in, caches, push channel) per
  instance instead of per process; each profile has one instance while it lives.
  Profile names are lower case only.
- The icon licence notes name the exception to Phosphor Icons.
- Sign-in and error texts no longer mention OST, teams-cli or a text UI.
- The contact card picture is generated by `tools/gen_contact_card.py`.
- Clippy runs with `pedantic` through a workspace lint table; CI fails on any
  warning.
- Keyring access uses `keyring-core` with the Secret Service store, which
  removes three unmaintained crates from the dependency tree.
- Test data uses placeholder names, addresses and ids only.
- CI checks out with `actions/checkout@v7` (the repository uses SHA-256 object ids) and
  installs the Qt development packages.
- The chat sync is skipped for personal accounts, which have no such service.
- Cleanup: comments no longer refer to the former project, its CLI or UI toolkit; confirmations log through `tracing`; the `test-support` feature builds; the policy example path in the licence notes is complete.

- TLS moved from the system's OpenSSL (native-tls) to rustls with aws-lc-rs, in
  both backends; the new crate `whinchat-tls` holds the shared setup. The
  post-quantum hybrid X25519MLKEM768 is offered first (key share in the first
  flight), TLS 1.2 is the lowest version, certificates are checked against the
  system's trust store (rustls-native-certs), so corporate CAs apply.
  `libssl-dev` is no longer needed to build; see `docs/tls.md`.
- `SecurityInfo` (version, key exchange, post-quantum) now comes from the real
  connections: the connector layer reads what each handshake negotiated and
  hands it to the account's guard (per host and port, latest). The separate
  probe handshake, its cache and the "key exchange unknown behind a proxy" case
  are gone; the origin's handshake is seen through a CONNECT tunnel.
- `require_quantum_safe` is checked on the real connection after its handshake
  and before any request data is sent (HTTP and WebSocket); a handshake that
  was not seen is refused. With an `http://` server it now refuses in the Talk
  backend too (no TLS, no such key exchange).

### Fixed

- Link previews: a title, description or site name cut after a space could be one character
  longer than its limit. With wide characters the answer of the decoder was then larger than
  the interface allows, so the preview failed and a decoder crash was noted. Found by fuzzing.
- Link previews: a link within the length limit whose normal form (percent-encoded, punycode)
  is longer got a "Preview" button, and the fetch then refused it. Such a link now gets no
  button, as the rules of the fetch would refuse it. Found by fuzzing.
- Backends: a message history, an update or an answer with more elements than the interface
  takes in one piece (very many reactions, mentions or space links) broke the connection to the
  backend, for a history on every load. Lists now come in smaller parts, an update that does not
  fit makes the interface fetch its state again, and an answer that does not fit gives an error.
- Matrix: a message shows each mentioned person once and at most 100 mentions, and keeps at most
  100 different reactions (more new kinds are not shown; reactions of a kind already shown still
  count). A room member could otherwise break the loading of the room with a few messages.
- Matrix spaces: with many large spaces the list stays within what the interface takes; spaces
  late in the list may show fewer rooms instead of the connection breaking.
- Matrix: editing a long message, or sending one with many quotes or much formatting, could pass
  the length check and then fail with "The file is too large for the server". Such a message is
  now refused as too long before it is sent, also in encrypted rooms.
- Teams: a call message in a chat with an unusually long id no longer breaks the connection to the
  account; it gives no call hint.
- Proxy: a password or user name containing `%` no longer makes every connection through the
  proxy fail with an authentication error.
- Proxy: an address that becomes too long once its host is converted for the network is refused
  in the settings, instead of being saved and then blocking every connection.
- Calendars load and save on a Nextcloud installed in a sub path (for example
  `https://host/nextcloud`); before, Whinchat looked for them at the root of the host.
- Plugins: a web address within the length limit whose normal form is longer is refused as a bad
  address at once, instead of being reported to the plugin as a failed request.
- AI: a summary model name or server address with umlauts or other wide characters is kept at
  the next start, and so is a server address pasted with a tab or another control character. A
  conversation whose key the settings file cannot hold can no longer be switched to automatic
  translation (the setting was dropped at the next start), and 500 auto-translated conversations
  with long ids no longer make the settings file too large to read, which reset every AI setting.
- Translation: a long message with many quotes, backslashes, line breaks or control characters is
  translated; before, it was refused although it was within the length limit.
- Link previews: the interface's own second check could let a title, description or site name
  cut after a space run one character over its limit.
- Scheduled messages: after a restart, a file with a long name no longer loses its extension (such
  as ".pdf").
- Rules: a change that would make the rule list larger than the app reads back is refused with
  "The file is too large." instead of being saved, which set all rules aside at the next start.
  An export of a rule list near the limit can be imported again.
- Network settings: a CA file that is missing or cannot be read is no longer called "too big";
  only a file that exists and is too large is, every other case names the read error.
- Manual: searching jumps to the hit again. Typing chooses the first hit, and the reader no
  longer stays at the top because of a call that Qt Quick layouts do not have.
- The hints on external content (settings and first-start wizard, English, German and French)
  and the manual no longer promise pictures after a click: a service's link previews load only
  after "Load", pictures behind addresses stay links.
- Long button labels wrap inside the button instead of running out of it in a narrow pane;
  one-line buttons keep their size. The conversation hits of a search shrink down to one row in
  a low pane, and open search filters scroll instead of covering the account row.
- The calendar keeps its toolbar and period inside a narrow dialog, and the all-day label wraps
  instead of being cut off.
- "What's new" follows `--lang` at the start instead of staying in English.
- Menus are as wide as their widest entry (at most the width of the window), so long entries
  are no longer cut off.
- The emoji picker opens above the text field instead of covering it.
- In a small pane the header moves the rarer buttons (video call) into a menu, so the title
  keeps its room; the button row of the snippets page wraps in a narrow window.
- Contrast: coloured text in messages stays readable on every bubble, and text and state icons
  are no longer drawn in the accent fill colour (a light accent reached only about 2.4:1).
- Network settings say "Proxy" once and call plugins "Plugins", like the plugin page.
- The menu key opens the conversation menu at the chosen row instead of the top left corner.
- Screenshot hook (`--screenshot`): with `QT_SCALE_FACTOR` other than 1 the picture showed only
  a magnified quarter and dialogs were shifted or missing. Pictures at factor 1 are unchanged.
- Matrix: with presence switched off (and before the settings of the interface arrive) the
  homeserver showed the account online, because each sync left the presence to the SDK's
  default. Every sync now asks to stay offline while presence is off.
- Mattermost: with read receipts switched off, the read state still went to the server (also
  when "unread" was taken back). It stays here now. With presence switched off, the own status
  is no longer asked for.
- A feature switched off in the data sheet is hidden in every backend: Matrix no longer sends
  attachments, reactions, edits and deletions, people searches and single sign-on requests with
  their switch off, and Talk, Mattermost, Teams and the demo hide what they already refused
  (attachments, presence, link previews, the calendar). The switch "Show when I am typing" is
  gone: no backend sends typing notices.
- A shared test suite (`whinchat_protocol::contract`) runs the same checks against every
  backend's mock: sending, editing, deleting, reading, files and switched-off features.
- The title search on the servers says when an account's search failed and offers to search
  again; before, a failure looked like "no other conversations with this name".
- Matrix: rooms with the same last activity are listed in the order of their room id, so the
  list and its pages agree.
- An account whose service refused the session (its event stream ended) only looked offline;
  the window now says that the sign-in expired and how to sign in again.
- Teams: an answer that is not valid JSON was a network error ("check your connection"); it is a
  service error now.
- The hint for a network error also names the server address and the certificate authorities
  under Settings > Network (a certificate the account does not trust is told as a network error).
- Matrix: a request that met a server error or a rate limit was repeated for up to a quarter of
  an hour (or as long as the server asked), so a send or a page of history could hang that long;
  it is now sent once, like on the other services, and fails with a clear error.
- Matrix: a gateway that cannot reach the homeserver (502, 503, 504) is told as a network error,
  not as an error of the service.
- Group calls: a voice whose packets arrived late was played later than its time, with gaps
  of silence; the mixer now drops what such a voice owes, so it stays in time.
- Profile data: a second start on the same profile ends with a message instead of running the
  backends twice; a profile saved by a newer version is not opened (nothing in it is changed);
  an account store or settings file that does not read is moved aside as `.unreadable` instead of
  being overwritten by the defaults; a sealed file without read permission is never written
  over; the move of the old folder layout checks the free space before its copy and leaves the
  layout of a newer version alone; a missing OpenPGP key list is reported (nothing is encrypted
  until the copy is back or an empty list is chosen) instead of starting empty. See
  `docs/data-layout.md`, "When the profile does not open".
- OpenPGP: a signature made by a clock a little ahead of this one (even by one second, or a
  second after the message was opened) showed as "bad". The library's clock skew tolerance of 30
  minutes now applies; a signature from further in the future is still bad.
- OpenPGP with gpg-agent: about one key in 256 (an ECC point whose first byte after the prefix is
  0x40 as well) got a wrong key grip, so the agent never found it. Only the prefix is dropped now.
- Calls: a `turns:` TURN server listed after a `turn:?transport=tcp` one was never used (only two
  allocations were gathered: UDP and the first stream). The pump now allocates once per way (UDP,
  TCP, TLS), and the relayed candidates prefer UDP, then TCP, then TLS (they had the same priority).
- Talk calls placed by Whinchat to the Talk web client connect: our ICE candidates named the media section "0", but our offers name their sections at random, and the browser refused the candidates. They now name the section of our own offer or answer (internal signaling and the signaling server). Found by the interop tests.
- Talk calls placed by Whinchat to the Talk web client no longer time out when both sides offer (glare: the web client offers when it joins the call). The backend took the connection id of the web client's offer, which the caller ignores, and then dropped the web client's answer to our offer. The caller keeps its connection id now; the web client answers our offer (`docs/talk.md`, "Glare").
- Calls with Element Web: Element now plays what Whinchat sends. The answer of the media program named its streams with the ids of the caller's own streams, so Element took them for its own and dropped them (no sound from Whinchat). The answer names its own streams now, and our offers put sound and pictures into one stream. Found by the interop tests (`docs/calls.md`, "Interop with web clients").
- Talk group calls through a real signaling server (2.2) and Janus (1.4), found with the new local
  test setup (`scripts/hpb-instance.sh`, `CALL_HPB=1 sh scripts/call-integration.sh`): the media
  engine never started its connectivity checks toward an ICE-lite peer such as Janus, so no
  session connected; participants who joined after this side were never received (the in-call
  update names the Nextcloud session in `nextcloudSessionId`); the voices of several participants
  were played one after the other as one stream of twice the length instead of mixed; and the
  candidates sent to Talk named the media section `0` instead of the SDP's first `mid`, which
  Janus drops as browsers do (the same fix as the Talk web client entry above). The caller of a
  one-to-one Talk call through a signaling server heard nothing: the other side was announced
  before its joining answered the call, and its session was never opened.
- Calls, bug hunt: a blocked account (insecure connection, policy) no longer places, answers or
  rings a call; "Delete all local data" ends running calls and wipes the call log and
  `devices.json`; signing an account out forgets its call-log lines; Matrix honors the "Calls"
  privacy switch (capabilities, start, incoming invite); quitting the program hangs up running
  calls so the peer is told.
- Calls, privacy review: under "Hide my IP address" the media process can no longer open a socket
  to a STUN server of the call, and an SDP or candidate that names a direct address is not
  forwarded (the call ends as blocked); the signaling WebSocket of Talk calls obeys
  `require_proxy` and `network.deny_hosts` (it used to read neither); the settings test of the
  microphone and the camera is refused by the core where the policy forbids calls or video, and
  ends when the window is hidden; sound captured before a microphone is opened is dropped; a
  device that reports a sample rate below 4 kHz is refused.
- The microphone no longer drops the rest of a chunk that ends inside a sample frame.
- Quitting no longer crashes now and then ("QMutex: destroying locked mutex", a damaged heap): the program left while Qt's image loader still read a picture. The QML engine and the application are now closed, and Qt's threads ended, before the program exits.
- A short message with an OpenPGP or MLS line above it no longer shows its time outside the bubble.
- A PNG whose palette is no whole number of colours made the decoder process crash (a panic in
  the PNG library, inside the sandbox; the next picture started a new decoder). Such a palette
  is now refused before the library sees it. Found by the new fuzz target `decoder_qr`.
- The message input had no room in a narrow window: at 360 px it was 0 px wide (nothing could be
  typed), at 480 px a few letters. Below 600 px the input and the send button now get a line of
  their own and the buttons (attach, record, poll, snippets, later, format, emoji) wrap below.
- The paused voice recording in a narrow window (360 px, German, French) pushed "Fortsetzen",
  "Abbrechen" and "Senden" past the right edge and over the note: below 560 px the buttons show
  their icons only (with names and tips), and the note gives way.
- The help in a narrow window (360 px, German) no longer runs past the right edge: the call padlock
  "Bis zum Server verschlüsselt, nicht Ende-zu-Ende" was one line wider than the window and widened
  the whole dialog. The padlock label of the help wraps now.
- Mattermost: a post that arrives while the channel list is being read (first connection or resync), or that the server sends twice, no longer counts twice in the unread count.
- Performance and stability (see `docs/performance.md`): a conversation that moves up the list
  because of a new message no longer resets the whole list model (rows that move are removed and
  inserted, the list keeps its scroll position and selection, and a long message list is rebuilt
  about ten times faster, because the plain text of a message is made once); the cache log no
  longer grows past the index bound (messages dropped by the bound count as dead records and the
  log is compacted; start-up reads about 40 % less), the cache index is also bounded in bytes
  (256 MiB), a write that failed halfway no longer leaves a piece of a frame in front of the
  next one, a disk that refuses the cache folder is shown as `write-failed` and not as a missing
  keyring, and what the disk missed is written again later; a disk that refuses the account store
  or the settings file now shows a banner ("could not be saved") instead of failing silently.
- The pin bar of a conversation loaded no pins: the account and the conversation id arrive one after the other, and the request went out with an empty id. Also the "@ me" badge and the demo had no state to show.
- The menus of the conversation list (and the pause menu and the area menu of the rail) had no width and did not show on Qt 6.12.
- A stored panic shortcut that the app or the text field uses is now said at every start (a line at the top and in the security settings), never switched off or changed silently.
- The messaging and conversation objects were never started in `Main.qml`: the composer had no attach, voice, poll or formatting buttons (what the backends offer never reached the interface), and pins, threads and polls got no state. Both are started now, and a test checks that `Main.qml` starts every object with an `init`.
- Final UI review: chat windows no longer offer thread entries they cannot open, the pin bar jumps in its own pane or window, shortcuts rest and the panic lock closes every dialog (viewer, gallery, poll, space rooms, chat window dialogs), dates in lists follow the app language, a missing import preview text, gallery voice durations round like the voice card, the panic key cannot be a writing or app shortcut, and smaller accessibility and text fixes.
- Matrix: `matrix-sdk` and its crypto crates are updated from 0.20.0 to 0.20.1, which fixes five
  advisories in the verification and cross-signing code (RUSTSEC-2026-0699 to 0703: a
  homeserver could add keys to an identity, replace a running emoji verification, inject its own
  master key during QR verification, get a recovery-key entry to verify its identity, or use
  in-room verification invites to reach encrypted history). `Cargo.lock`, `fuzz/Cargo.lock` and
  the Flatpak crate list are updated.
- Rich text, after a review: HTML with a link over many line breaks no longer grows to
  megabytes (the link is written once, link addresses and repeated marks have a budget); a
  backslash before an ordinary character is text again (`\\server\share` goes out as typed);
  code blocks keep their lines in the display and the preview; a `*` or `~` in a link address
  no longer breaks the link inside bold or italic; a mention is one unit for marks; links with
  non-ASCII host names, bad ports or `mailto:` queries are no links; Matrix refuses formatting
  that does not fit instead of sending it without the formatting, and Telegram refuses more
  than 500 entities instead of cutting mentions; an OpenPGP edit encrypts the same text as a
  send.
- Final bug hunt (Rust side): single sign-on and the capabilities that a backend reports after
  its handshake (Talk, privacy dependent features) now reach the interface when the backend
  runs in its own process; a space counts unread like the account does; the panic lock also
  hides spaces and the sign-in, verification and key backup views; notifications, alarm words,
  rules, "@ me" and pin snippets and the search use the text people read, not its Markdown
  source; a poll, a voice note or a bare file is not offered for editing; the settings import
  marks settings it makes less private; Telegram gets an IPv6 proxy host without brackets.
- Applying an import reports `write` when the settings file or the account store cannot be
  written (nothing is applied, the way back is kept), instead of "applied".
- Review fixes for the conversation, comfort and window features: "Delete all local data"
  also forgets the seen marks of the "@ me" list in memory, so they are not written back; polls,
  threads and pins work in chats in windows of their own; a message dated far in the future no
  longer sets the seen mark (and the list order) for good (at most 5 minutes ahead of the clock
  count); the panic lock ends the focus of a window; `Spaces`, `SpaceRooms`, `SsoOptions` and the
  `via` list of a join count towards the limit of nested list elements of an IPC frame; a
  deeply nested formatted text (more than 32 levels) is refused when read instead of
  overflowing the stack of the process; a mute the service holds is kept (and tried again at
  every tick) until the service has taken it back, also after a restart and after "Clear all";
  a damaged end time of a mute drops the entry instead of muting for ever; a mute can be lifted
  for a conversation that is gone; the mute list, the "@ me" list, the pins, the thread panel
  and the window titles are empty while the panic lock is on; `gui.json` is read up to
  2 MiB, so a full list of mutes and marks cannot make every other setting fall back to
  defaults; loading the history of a chat in a window nobody works in no longer clears its
  "unread" mark or its notification, a new window counts as worked in only when it reports
  focus, and unlocking loads each window once. `docs/data-layout.md` lists the keys `comfort` and
  `windows` of `gui.json` and the quote of a draft.
- The plugin process test of `whinchat-gui` skipped itself with newer cargo (test binaries
  moved below `target/debug/build/`); it now finds `whinchat-plugin-host` and runs.

- Calendar backends: changing or deleting an event without a usable version tag is refused
  before any request (CalDAV and Graph) instead of overwriting blindly; the CalDAV writer
  sanitises the UID, escapes line separators (U+2028/9) and reads the origin marker back
  unescaped like it writes it. The calendar view asked the period end from a binding that
  might not have been updated yet.
- `whinchat-gui`: the tray icon now appears. It was a Qt Labs Platform `SystemTrayIcon` whose
  menu needs Qt Widgets, so under the program's `QGuiApplication` nothing was registered. The core
  now serves a StatusNotifierItem with a dbusmenu itself (Open, Pause, Quit; the unread number as
  pixels) through the D-Bus library the notifications already use: no Qt Labs, no new crate.
  "Closing the window keeps Whinchat in the tray" only takes effect while a tray host really shows
  the icon; if the panel goes away while the window is hidden, the window comes back.

- Pushed messages keep their send time; presence pushes for the own account
  reach the GUI; the event stream ends at sign-out.
- An HTTP 401 asks for a new sign-in instead of showing a service error.
- After an account switch no chats, caches or sends of the earlier account
  remain; a retry that was in flight is sent again after a restart.
- The GUI keeps its scroll position on updates, follows new messages to the
  real end, shows no 1970 dates for unknown times and names yesterday
  correctly across a clock change.
- A second sign-in answer no longer breaks the running sign-in; a language
  switch also translates the shown error and the notes title.
- The edit box keeps spaces between formatted words; more preview and error
  texts are translated.
- Smaller fixes: paging of tagged contacts, failed app lookups are not kept,
  tab rename checks, link texts in tab descriptions, Trouter frame checks,
  the keyring switch of the command line, Ctrl+C in `watch`.
- Self-hosted calendar: a single calendar object with long texts or many recurrence dates can no
  longer use up memory and CPU; texts are cut at 2000 characters and one object gives at most
  2000 instances.
- Self-hosted calendar: an event with an endless DURATION no longer overflows its end time.
- Self-hosted calendar: calendars and events with names of up to 255 bytes are no longer
  skipped.
- Self-hosted calls: a proxy password containing percent signs no longer breaks calls through
  the signaling server.
- Self-hosted calls: a signaling session id longer than 512 bytes is ignored instead of causing
  resyncs and an invisible participant.
- Self-hosted calls: the session tables a signaling server fills during a call are bounded.
- Self-hosted Talk: a message gives at most 100 mentions, files and reactions, so a hostile
  server can no longer make a conversation unloadable; a mention of you past the first 100 still
  counts.
- Self-hosted Talk: mentioning a federated user with the same id as yours no longer counts as a
  mention of you.
- Self-hosted Talk: guests, bridged and federated senders are marked "(guest)", "(bridge)" or
  "(federated)", and their names lose control and direction characters.
- Mattermost: a channel whose missed posts cannot be read (too large or not understood) no
  longer stops the resync after a reconnect; the next resync reads it again from where it was
  behind, so its missed posts still arrive once. A post or unread notice for a channel the
  account was taken out of no longer drops the connection.
- Mattermost: post ids from the WebSocket and the resync must have the server's form, and
  deleted posts no longer grow the list of reported posts without limit.
- Mattermost: history is read in pages of 50 posts with the same page size throughout, so long
  posts no longer fail the whole request and the history no longer stops at 200 messages; a page
  naming posts it does not hold ends the paging.
- Mattermost: a message keeps at most 100 different reactions, 100 mentions and 100 files.
- Mattermost: the server's answer to a file upload is read with the usual size limit.
- Mattermost: a send whose answer was lost is only repeated within 25 seconds of the first try,
  so a late timeout no longer posts the message twice.
- Mattermost: names of people, channels and teams no longer carry control characters, line
  breaks or direction overrides.
- Matrix: a plain message, edit or poll in an encrypted room, and an encrypted message the
  server moved to another sender, are now marked "[Not encrypted]" instead of passing as
  end-to-end encrypted messages of their sender; plain reactions and votes there are ignored.
- Matrix: a room member counts as verified only when every device of theirs is signed by their
  verified keys, and invited people count for the room's lock when the room's history is visible
  to them.
- Matrix: a message whose key arrives later (or comes from the key backup) replaces its "could
  not be decrypted" placeholder without a restart.
- Matrix: member names lose control, bidirectional and zero-width characters, and a name two
  members share shows the Matrix id; mentions of such a name are still found.
- Matrix: finished verification requests are forgotten, and at most 16 incoming requests of
  other people are followed at once.
- Matrix: signing in again while the keyring is unavailable no longer deletes the encrypted
  store of the session kept in the keyring.
- Matrix: in an encrypted room, an edit the server attaches to a message is used only when it
  came decrypted from a device of its sender, so the server can no longer swap in a different
  text.
- Matrix: an event of one room can no longer delete, edit, react to or vote on a message of
  another room, a quote no longer shows a message of another room, and a message of another room
  can no longer take the place of an undecryptable message.
- Matrix: a reaction key longer than 1024 bytes is ignored, so a message with many long keys no
  longer breaks the history of its room.
- Matrix: a person counts once per reaction key, and the reactions of a message are capped at
  10000; a reaction sent twice by one person stays counted once until both copies are taken
  back.
- Matrix: a member with an oversized name or id is left out of the member list instead of hiding
  everyone after them, and the list stays within the size of one transfer.
- Matrix: a sync reads the members of a room once instead of once per event, so large rooms no
  longer slow down the sync.
- Matrix: attachment file names are cleaned like in every other backend (no faked extensions,
  line breaks or overlong names).
- Matrix: a message time far in the future, live or read at start, no longer keeps a room on top
  of the list with a frozen preview.
- Work accounts: service answers are read up to 16 MiB, so a misbehaving endpoint or proxy can
  no longer make the app buffer gigabytes; file downloads keep their own larger limits.
- Work accounts: a sender is named from the directory instead of the name their client sent;
  names that messages came with are shown only when no lookup knows the person and never stand
  in for a looked-up name. A 1:1 chat is no longer named after a topic or a sender name the
  other person picked ("Unknown" until the profile is known), and sender names in the chat list
  and chat requests are cleaned of control and bidi characters.
- Work accounts: a shared file with an unusual ending (such as `.code-workspace` or `.c++`)
  downloads instead of being listed but never loading.
- Work accounts: messages that arrive live or are edited keep their file attachments and
  downloads.
- Work accounts: live events lost while the interface was busy now make the app read the
  conversations again instead of missing messages.
- Work accounts: services no longer fail with expired sign-in errors after the computer wakes
  from sleep, and embedded apps are no longer told a token lasts longer than it does.
- Work accounts: a call started or ended in a channel post shows its hint in the channel.
- Work accounts: a crafted reaction can no longer show control or text-reordering characters.
- A rules.json written by a newer version no longer gets moved aside by an older one; a second
  rules file that does not read no longer replaces the first kept copy (`.rejected-2`, …).
- A conversation id from a server too long for the rules file no longer makes rules.json
  unreadable at the next start.
- A thread answer is no longer lost without a word when its conversation is no longer shown: the
  thread panel hides until the conversation is shown again.
- "@ me" seen marks follow the newest mention instead of the clock, and a long list of marks no
  longer makes the whole file unreadable.
- Scheduling a message into a conversation with an overlong id is refused instead of the message
  vanishing at the next start.
- An account abbreviation such as "ßß" is checked after upper-casing, so what is saved survives
  a restart.
- Notifications are no longer held back for as long as the wall clock was set back.
- A run of large messages no longer makes the message cache fail to write, compact or rotate its
  key.
- Undoing a settings import works after a restart also when the settings are large.
- An unreadable privacy.json or netconf.json (app lock, proxy, added authorities) is moved aside
  and reported instead of being replaced by defaults.
- Corporate: an outbox that cannot be read is kept aside instead of being overwritten, and a
  second bad outbox no longer replaces the first copy.
- The documented way back to an older folder layout no longer leaves the new layout in place,
  which made later starts of the new version stop the move every time.
- Telegram: an unreachable keyring no longer deletes the stored Telegram database; the account
  waits until the keyring answers.
- Telegram: formatting that would grow past the frame limit is shown as plain text instead of
  failing the history.
- Telegram: the reactions of a message are bounded in number and length.
- Telegram: a queued message that Telegram refuses later shows as failed instead of as sent or
  not at all, and shows once when the history is loaded again.
- Telegram: an answer to a message of another chat shows no wrong quote.
- Telegram: a mention that formatting would hide keeps the text plain, so the mention is not
  lost.
- A keyring that starts after Whinchat or misses the first request is used once it answers; a
  failed open is tried again after a minute instead of staying off for the whole run.
- A secret request that times out while an unlock prompt is open no longer breaks the host's
  secret channel for the rest of its run.
- An OpenPGP key list too large to read back is no longer written, so the last readable list,
  own secret keys included, is kept.
- Drafts, contacts, quick lists and scheduled messages whose key is out of sight in the keyring
  are set aside instead of being written over, and scheduled files are kept while such a copy
  exists.
- MLS conversations read their state again once a locked keyring answers, instead of refusing to
  send for the whole run; until then no session can be started or accepted.
- A message cache key rotation whose commit fails keeps the cache closed until the journal is
  finished, so no key is replaced in between.
- A scheduled-message file that cannot take its place during a key rotation is placed at the
  next start instead of being lost.
- A keyring value too large for a frame is refused instead of closing the host's secret channel.
- A contact whose identity key is too long or holds control characters no longer turns into a
  ghost identity after a restart.
- One history or conversation-list item too large for a frame (a 5 MiB message or more than 20
  000 reactions) arrives as a stand-in ("[Message too large to show]", a conversation without
  its preview) instead of failing the whole list, so the history loads and older messages stay
  reachable; a live message event that large comes as the same stand-in instead of a resync. The
  stand-in of an own message cannot be edited, so an edit cannot replace the real text.
- A spaces list whose spaces alone exceed one answer is cut to what fits instead of leaving the
  space list empty.
- A poll's vote total stops at the largest count instead of wrapping to zero.
- A formatted text too large for one request (a pasted log with a mark in it) is sent as plain
  text with its marks visible instead of failing.
- A member list the Matrix backend cut (too many people, or ids and names too long) is marked as
  cut, and the People dialog says not everyone is shown.
- Calls: a server-reflexive candidate on the media engine's own host socket is accepted, and one
  that arrives for a socket an ICE restart has just closed no longer ends the call.
- Calls: incoming audio is decoded at most at twice real time, invented frames included, so a
  flood of packets cannot keep the decoder busy.
- Calls: a jump back of the RTP clock by a second or more resynchronises the audio instead of
  muting it.
- Calls: a call whose ICE was restarted several times finds a new route again: the limit of peer
  addresses counts per ICE round (at most 16 rounds per call) instead of for the whole call, and
  an offer or answer that reaches the wrong side no longer adds addresses the media may be sent
  to.
- Calls: datagrams larger than the media limit are dropped before they reach the media process.
- Calls: ICE server entries the media process would refuse (not STUN or TURN over UDP) are
  filtered out instead of failing the call.
- A reminder that is snoozed or set again at the moment it is announced is no longer lost.
- The panic lock also withdraws a reminder on the screen that was snoozed or set again after it
  appeared, and removing an account withdraws its reminders on the screen.
- A scheduled message that was being sent when the panic lock came is no longer offered as a
  send that may not have arrived after the unlock (a second try would have sent it twice).
- Self-hosted Talk: placeholders in a message can no longer grow its text without limit.
- Self-hosted calendar: a long UID or an unusable version tag is no longer copied into every
  instance of a series.
- Mattermost: team names, the channels of a team's directory and their purpose lose control and
  direction characters like other names.
- A conversation list page with one conversation too large for a frame, or with many large ones,
  no longer fails as a whole ("An item is too large to transfer"); oversized conversations come
  as short stand-ins and the account's list loads.
- A message whose sender name is too large for a frame now comes as its stand-in instead of
  being dropped silently, and the stand-in keeps the mark that the message mentions you.
- Drafts, contacts, quick lists and scheduled messages whose file was set aside because its key
  was out of sight no longer make a new keyring key under the same name, which replaced the old
  key and left the set-aside copy unreadable for good; changes stay in memory for the rest of
  the run, and a rotation cut off earlier no longer replaces that key either.
- An account being restored at start counts as starting right away, so the end of a focus run no
  longer drops it before its start begins and its earlier status is given back.

### Security

- Calls: the one local address this device offers the other side is that of the interface of
  the default route; before, the direct socket sat on the interface that reaches the first STUN
  server, which could be a container bridge or a VPN. STUN and TURN servers in a private network
  are used when the account's own server is in a private network too (before never; loopback and
  link-local stay refused, `deny_hosts` and the proxy rules apply). The data sheet of the calls
  says who sees which address, with and without "Hide my IP address" (`docs/privacy-features.md`).
- Foreign text is never Qt rich text outside the message body: a reaction (any text the sender
  chose) was shown with Qt's `AutoText`, so `<img src>` in it made the client contact a host of
  the sender's choice as soon as the message was on screen, and an `<img>` in a pinned message
  or a display name crashed the program when the list of pins was opened (Qt 6.12). A source
  test makes every QML `Text` name its format.
- QML no longer loads a picture from an address in a message. It decoded the bytes in the
  interface process instead of the sandboxed decoder, ignored `require_proxy`, `deny_hosts` and
  the public-address check, allowed plain `http` and local addresses, and one "Load" click also
  loaded the other picture addresses of the message. The click-only link preview is the way to
  see what is behind such an address.
- CLI: a line break in a received text no longer starts a line that reads like a message of
  its own (a forged `me:` line); further lines of a text are indented.
- The host of the first corporate account no longer gets `mls-state.bin`: it could overwrite
  the sealed MLS state, which then opened as lost.
- MLS: a lost state (a file that does not open, is gone while the keyring counter says one was
  written, holds content this version does not read, or a keyring that does not answer) no longer
  reads as "switched off" with no sessions, which let a protected chat send in plain text. The
  feature counts as on and Talk and Mattermost chats refuse to send until the person starts again.
  A saved session whose group state does not load is broken, not idle.
- The log scrubber also removes the quoted value of a credential field that is not JSON (a
  tracing field `password="…"`, a struct's debug form `access_token: "…"` or `Some("…")`) and
  Synapse access tokens (`syt_…`) on their own.
- `docs/threat-model.md`: assets, attackers, what is protected and what is not, and the known
  limits; `SECURITY.md` sums it up.
- The interface process writes no core file in release builds (soft `RLIMIT_CORE` 0 at start): it
  holds keys, MLS state and plaintext. Debug builds keep the shell's limit (`docs/sandbox.md`,
  "The interface process").
- Calls: an ICE check from a private network (a peer-reflexive address) makes that address a
  peer only under the same rule as private candidates (the account's server is in a private
  network, or the person allowed it); before, one check got this device sending into its own
  network.
- Calls: whether the account's server is in a private network is no longer asked of the local
  resolver when the network settings route the server through a proxy (the proxy resolves it).
- Calls: "Hide my IP address" switched on during a call also holds for that call: a new host or
  reflexive candidate (for example after an ICE restart on another network) is not sent, and the
  call ends as blocked for privacy.
- Talk signaling server: an IPv4-mapped spelling of a loopback or link-local address, a
  `localhost.` with a final dot, and a name that resolves to such an address are refused like the
  plain address.
- MLS (experimental): crossed invitations (both sides pressed "Start" at once) no longer let the
  side whose invitation lost send in plain text until it accepted. It now sends nothing until the
  person decides, also after a restart or with the feature off; declining goes back to the own
  invitation. Known limitation in `docs/mls.md`.
- OpenPGP and MLS (EN-18): sending stays blocked while the key list or MLS state is lost, but
  "Start with an empty key list" and "Start again" now ask first, naming what is lost and the way
  back through a copy of the file; a refused OpenPGP send says why (`error-pgp-lost`).
- MLS (experimental): an `end` that arrives no longer opens plain text. It is not signed, so the
  service could send one in the other side's name; an active or broken session now stays closed
  ("the other side ended it") until the person ends it too or rebuilds it. An invitation of a
  blocked key no longer ends a session or moves the pinned key.
- MLS (experimental): a key renewal that brings another identity key than the pinned one is
  refused (the session is out of step); before, the session went on under the new key while the
  safety number and the "verified" mark still named the old one.
- MLS (experimental): a ciphertext that the service shows again as a new message, or an own
  message it shows as one of the other side, is marked as already read; before, the remembered
  text was shown again as if it had just been sent.
- MLS (experimental): a plain text that the service puts into a conversation while its session is
  active (or broken) is marked "Not end-to-end encrypted"; before, it looked like any other
  message while the header said end-to-end. What came is judged by the order this installation
  saw the messages in, not by the service's time; older history is not marked. The mark is kept
  in the sealed state.
- Calls: the network pump sends datagrams of the media process only to the peers of its call (the
  candidates of the other side that the interface accepted, and addresses that sent an ICE check)
  and to the call's servers, within a send budget per call (4000 packets and 4 MiB per second);
  everything else is dropped and counted. Candidates of the other side in a private network are
  used only when the account's server is in one or the new per-account switch "Calls: allow
  peers in the local network" is on (default off, not exported); loopback, link-local, broadcast,
  multicast and cloud metadata addresses are refused in both directions. The media process can no
  longer map executable memory once its sandbox is on (W^X in its seccomp filter), and data
  channels (`m=application`) of a peer are rejected in the answer instead of being negotiated.
- Lock and panic lock stop the microphone, the camera and the media process locally at once
  (under 200 ms, tested with a backend that does not answer); hang-ups and refusals go to the
  server in the background with a 20 s bound and never hold up the calls' actor (review F4).
- The camera of a call follows the call window: it stops while no call window is on screen
  (minimised or hidden) and comes back when one is shown; the main window in the tray no longer
  decides it (review F8).
- Calls: a camera opened for the test of the settings page or for scanning a QR code sends no
  picture into a video call whose windows are hidden; before, the call got every picture of it.
- A voice recording pauses (microphone off, recording kept) when its window is minimised or
  hidden, its pane shows another conversation, or the screen locks; "Resume" opens the
  microphone again. A started recording is no longer dropped without a click (review F9).
- A poll is no longer sent in a conversation that is set to OpenPGP (its question and answers
  would have gone out as plain text); like a file, it is refused with a reason.
- Restoring a key backup or importing a secret key that the key list already holds merges it
  instead of replacing it, so an older backup can no longer undo a revocation or a later expiry.
- Mattermost: a post that carries another display name (a webhook or integration) shows the real
  account in brackets; attachment names and types are made safe like those of the other
  backends; a user id that is not an id of the server is refused at sign-in.
- A key that is already in the list and gains an address another contact's key is pinned to (an
  update that adds a name) is a key change now: it waits for the decision instead of being merged.
- Names in keys and in key-comparison codes lose direction marks and zero-width characters (a
  name could read as another one); a code with such a name is refused.
- Importing an encrypted settings file or key backup reads the scrypt work factor first and
  accepts at most 2^20 (1 GiB), 2^19 and 2^20 only after the person agrees, not 2^22 (4 GiB) as
  before: a hostile `.age` file could make the program allocate gigabytes before the passphrase
  was checked (see Changed for the new export factor).
- The import preview marks an account change that makes it less private (read receipts, typing
  indicator, features switched back on, status sync) with a warning, and shows the names of
  unknown entries without bidi, zero-width and control characters.
- The import refuses a FIFO or a device as the file (no wait for a writer).
- **PGP key lookup, crash report upload and update check now follow the network settings
  and the policy.** The key lookup and the crash report upload used their own HTTP clients and
  ignored a manual proxy, a broken proxy setting, `require_proxy` and `deny_hosts` (with "No
  proxy" the proxy of the environment still applied); the update check ignored `require_proxy`
  and `deny_hosts`. All three now call the one function that plugin HTTP, link
  previews and model downloads use (`Egress::connect`): the proxy of the settings, a refusal
  when the setting is broken or a proxy is required and none applies, `deny_hosts`, and a
  direct connection only to public addresses (resolved and pinned). The mail domain of a key
  lookup comes from the other side of a conversation: `bob@127.0.0.1`, `bob@2130706433` and
  a mail domain that is an internal name (`wiki.corp`) no longer reach anything. Consequences: these paths need `https` on port
  443 (a key server or crash collector on another port, or on an address of your own
  network, is refused); a key server on this computer (`http://localhost`) is unchanged.
  Settings > Network lists the three paths. `Egress::connect` now checks scheme, port and
  login also for a direct connection, and the local-name list has `.svc`, `.test`, `.intra`,
  `.domain` and `.localnet`.
- Telegram: `libtdjson` is opened once and checked on the open descriptor (owner, mode),
  every folder above it and above the target of a link is checked, and the loader gets
  `/proc/self/fd/<n>`: no second path lookup between check and load. The start of a stored
  account may still connect before TDLib has the proxy; documented as a residual risk and
  a step of the human test (`docs/telegram.md`).
- Matrix single sign-on: the listener serves each connection on its own task with its own
  time limit and no longer ends the sign-in after 32 stray requests (a probe from a local
  program or a web page could cancel the sign-in or hold up the browser's return); only the
  five minutes end the wait. The nonce in the address that the system opener gets is a
  residual risk on shared computers (`docs/enterprise.md`, "Matrix single sign-on").
- Matrix single sign-on: a redirect address or a returned address with a blank, tab, line
  break or other control character is refused before it is parsed (the URL parser silently
  drops tabs and line breaks, so the checked address was not the given text; found by the
  `matrix_sso` fuzz target, kept as a seed).
- Matrix spaces: the servers to join a room through come from the space that lists the room
  and that the space asked for reaches, nearest first, not from whichever space of the page
  comes first. Names and topics lose bidirectional marks and zero-width characters (as the
  names of sign-in providers do now).
- The sign-in page link only opens `http`, `https` and `mailto` addresses. The policy's
  `deny_hosts` and `require_proxy` are set before the link previews and plugins can connect.
- Talk, Matrix and Telegram now keep one folder per profile (`<backend>/<profile>/`, see
  `docs/data-layout.md`) and the sandbox of a host gets exactly its own folder. Before,
  the host of every profile could read and write one folder shared by all profiles of its
  backend (Matrix's encrypted stores, Talk's and Telegram's sign-in files), and the
  corporate backend's first account also got the folders of the other backends, the
  interface's own files and the copies of an old layout. Now a compromised host of one
  account cannot read or write another account's folder of the same or of another
  backend (`an_account_cannot_reach_the_folders_of_the_others` covers all four
  backends). The one-shot listing of profiles has no write or file right any more. The
  sandbox also stops making `profiles/<profile>` for the other backends (which showed up
  as an empty account of the corporate backend).
- Plugin folder: files are opened without a race (`O_NOFOLLOW`, `O_NONBLOCK`, `openat`
  relative to an opened folder descriptor) and checked on the opened descriptor (regular
  file, one link, owned by you, not writable by group or others, size). A FIFO, link,
  device or folder swapped in after the listing is refused and never blocks. The state
  files (`settings.json`, `permissions.json`) are read the same way.
- Drafts (`drafts.bin`) have rollback protection like the message cache: a write counter
  bound into the encryption and kept in the keyring; an older copy of the file is not
  applied (neutral note in the composer). Format 2; a file of the first format is read once
  and replaced.
- Settings > Cache: "Rotate encryption key" re-encrypts the message cache and the drafts
  under new keys and deletes the old ones from the keyring (crash-safe with a journal, a
  cut-off rotation is finished or undone at the next start); also the entry point for the
  panic lock, with a "rotate on next start" flag. Messages that leave the in-memory
  index are zeroised.
- Decoder: hard memory bounds per request (at most 256 MiB decoded, `RLIMIT_AS` 1 GiB,
  text/profile/animation chunks of a PNG dropped before decoding, the picture is made small
  before it is converted). Frames: the nested lists of one frame are bounded to 20 000
  elements together, so a 4 MiB frame cannot grow to about 100 MiB in memory.
- `deny.toml` ignores `RUSTSEC-2023-0071` and `RUSTSEC-2026-0387` (RustCrypto `rsa` and
  `crypto-bigint`, pulled in by Sequoia's pure-Rust back end), with the reason: no RSA or NIST secret
  key is ever used by the program. The two Sequoia crates are allowed under their LGPL-2.0-or-later
  licence.
- Teams: a redirect of a request that carries the Skype token is no longer followed to a
  SharePoint site (`*.sharepoint.com`). Any tenant has a name there, and the token's headers
  survive a change of host.
- Matrix: the homeserver named in a login answer (`well_known`) is no longer taken over. The
  client kept the token, and sent the password for the cross-signing setup, to that address,
  also over plain http and past the security policy's checks.
- Teams: a queued message whose replay was still checking for its server copy when the account
  signed out could go out under the next sign-in's token. The sign-in session is now taken before
  that check (and when Retry is pressed).

- Backend hosts no longer have the session bus. Before, every host could connect to the whole
  D-Bus session bus, so a compromised host could read any secret of the user's keyring (all
  accounts, all apps; the Secret Service does not know who asks) and call other bus services
  (on many desktops the systemd user manager, a way out of the sandbox). Now the interface serves
  the hosts' keyring requests over a second socket (the secret broker of `whinchat-ipc`,
  `--secret-fd`), for the keys of the host's own account only (the namespace comes from the
  profile the supervisor started the host with), with size limits (key 128 bytes, value 64 KiB),
  a rate limit, one log line per violation without any value, and redacting, zeroizing secret
  values. The host sandbox allows no unix socket except the local resolver (Landlock ABI 9; on
  older kernels `socket(AF_UNIX)` fails with `EACCES`), the host gets no `DBUS_SESSION_BUS_ADDRESS`
  and the backends no longer link the Secret Service client (`whinchat_protocol::secrets` holds
  the `SecretStore`; the direct keyring is the new crate `whinchat-keyring`, used by the
  interface, the command line and the `in-process` mode). Keyring entry names are unchanged, so
  stored sign-ins keep working. `WIRE_VERSION` 5. In the Flatpak, a corporate host now keeps its
  tokens in the keyring through the interface (the sealed-file store with the Secret portal
  needs the bus and applies only to programs that have it): a sign-in that was sealed by an
  earlier build needs one new sign-in.

- Connections without TLS are blocked by default. An account whose connection
  would be unprotected is refused (`ErrorKind::InsecureConnection`) until the
  person allows it for that account behind a warning.
- TLS 1.2 is the lowest version accepted. There is no setting that turns
  certificate checks off.
- Secret scan with gitleaks (pre-commit hook and CI), `cargo audit` and
  `cargo deny` in CI.
- Fixes from a security review: terminal escapes in command line output,
  size limits for downloads, token caches and table layouts, checked broker
  requests and link-app patterns, token hosts for the chat service
  aggregator, a pinned gitleaks checksum in CI.
- The log scrubber also removes Synapse refresh tokens (`syr_…`) and the access, refresh and
  compatibility tokens of a Matrix authentication service (`mat_`, `mar_`, `mct_`, `mcr_`), and
  the values of passphrase, recovery key, TDLib database key and API hash fields.
- OpenPGP: with the key list missing (the keyring knows it was written), no message is sent at all
  until the person starts with an empty list: which conversations were set to OpenPGP was in the
  lost file, so "normal sending" could be plain text in one of them. A conversation set to
  OpenPGP while OpenPGP is switched off as a whole refuses to send instead of sending in the
  clear.
- OpenPGP: a key list that does not open or is older than the last one written blocks sending
  the same way, and no longer gives way to a new empty list at the next change on the settings
  page (switching on, an import, a conversation setting, a removed account), which turned the
  chats set to OpenPGP into plain text. Only "Start with an empty key list" ends the block.
- A file name in the message menu ("Save …") and in the tooltips of the file buttons is shown as
  text. Both labels read markup (an `<img>` in the menu entry crashes Qt 6.12); received names
  reach them only through `sanitize_filename`, which already replaces `<` and `>`, so this is
  a second line of defence.
- MLS: an older copy of the state put back, a state or a session of another version, and switching
  the feature off while the state is lost no longer let a protected chat send in plain text; the
  settings page offers "start again" as well.
- Removing an account now also removes the MLS sessions (with the remembered texts of its
  messages) and the OpenPGP settings of its conversations from the sealed files.
- Teams: a channel post for other channels too, whose link preview was still loading when the
  account signed out and in again, went out under the new sign-in (the cross-post mints its token
  then). The send now stops once the session changed.
- Matrix: a room's history and pins never show a message of another room with the same event id,
  so a server can no longer slip an unmarked plain message into an encrypted room.
- Matrix: verification requests that claim to come from your own account are bounded too.
- The panic lock also deletes a drafts file that was set aside because its key was out of sight.

### Packaging

- The Arch package's `check()` failed in a deep build folder (an AUR helper's, such as `~/.cache/paru/clone/whinchat/src`) on kernels with Landlock ABI 9: three sandbox tests bound unix sockets whose path did not fit the 107 bytes of `sun_path`. The tests now set up their scratch world in the temp dir when the build folder leaves too little room.
- `scripts/package-check.sh` no longer installs the Flatpak and its runtimes into the user installation of whoever runs it: it uses an installation of its own in the scratch dir (`FLATPAK_USER_DIR`), a scratch `HOME` and runtime dir and no session bus for every flatpak command, refuses a scratch dir in or above `~/.local/share/flatpak` or `~/.var`, and fails if the refs, remotes or top two levels of the user's own installation, or the top of `~/.var/app/eu.whinchat.Whinchat`, changed during the run (checked on every exit). The Flatpak build now needs a native `flatpak-builder`: the Builder app runs its flatpak commands on the host through the session bus, outside the isolation. The Flatpak workflow bundles from the scratch installation.
- The Flatpak and the Arch package build the media program `whinchat-media` in its own cargo run, so the WebRTC engine is linked into it and not into the interface (features unify inside one cargo run). The build fails if `whinchat` contains `str0m` or `whinchat-media` is missing. The Flatpak is built and checked for real (offline from a regenerated `cargo-sources.json`, Qt Multimedia from the KDE runtime, no `--device=all`, no new permission).
- `scripts/package-check.sh` checks that `whinchat-media` is in both packages, that it starts under its sandbox in the Flatpak and sends `Ready`, that the engine is only in the media program, and that Qt Multimedia and its backends are in the runtime. The CycloneDX SBOM has a document for `whinchat-media` too, and the reproducible-build check builds it.
- New workflow `flatpak.yml`: the Flatpak build with the smoke tests on a version tag, weekly and on demand (not blocking). `scripts/flatpak-build.sh` uses a natively installed `flatpak-builder` when there is one.
- `THIRD-PARTY-LICENSES.md`: sections for the STUN/TURN client and for Qt Multimedia and the system libraries behind calls.

- Flatpak and Arch package checked end to end: `scripts/package-check.sh` builds both from
  `HEAD` and checks crate sources, metainfo, permissions, start, and the Landlock/seccomp
  sandbox of `whinchat-host` and `whinchat-decoder` inside the Flatpak. Crate sources
  regenerated from the current `Cargo.lock`. The PKGBUILD depends on `sqlite` (linked) and no
  longer on `openssl` (not linked) and suggests `qt6-wayland`; `.SRCINFO` regenerated.
  `scripts/set-repository-url.sh` replaces the placeholder repository URL in one go.
  `docs/packaging.md` has the measured sizes and times, the permission reasons and the open
  findings (release build of `whinchat-gui`, `sigaltstack` in the decoder filter under the
  Flatpak, tray menu).
- `scripts/check-release-ready.sh` checks the date of the version's changelog section: the placeholder `YYYY-MM-DD`, or a date other than the metainfo's, is an error with `--release` and a warning without (tested in `tools/test-release-scripts.sh`).
