# Known limitations of 0.1.0-alpha.1

This is an alpha. This page says plainly what is missing, what has only been tested against
stand-ins, and what can go wrong. It complements `CHANGELOG.md` (what was built) and the
feature documents in `docs/` (how it works). If something here is no longer true, fix this page
in the same change.

## How the program was tested

- **No test talks to a real service.** Every automated test runs against mock servers, fakes
  and simulated networks on the machine, or against local containers on 127.0.0.1: Synapse
  (Matrix), coturn (TURN), Nextcloud with Talk, Mattermost. Telegram runs only against a fake
  `libtdjson` with hand-written transcripts, never against the real TDLib or a Telegram server.
  No call has run over the internet or through a relay server outside the machine. Browser
  clients (Element Web, the Talk web UI) were called only in local containers, in a headless
  Chromium with synthetic media (`scripts/interop-integration.sh`).
- **No real device.** Microphone, speaker, camera and screen are reached through traits; the
  tests and `--demo` use synthetic devices (a generated tone, a test pattern, a fake portal).
  No test opened a real microphone, camera or screen. How the ring tone sounds on real speakers
  and how the echo canceller works in a real room are not checked.
- **Interface.** The QML tests use mocks; a few tests run the real `Main.qml` with the demo
  backend offscreen. The program has seen little use on real desktops: notifications, the tray
  icon and the launcher badge are barely tested there, and the tray inside the Flatpak is not
  verified.
- **Load.** The performance numbers in `docs/performance.md` come from synthetic profiles,
  offscreen, without a graphics card. They say nothing about rendering speed on your hardware.
- **Fuzzing** covers the parsers that read untrusted input (`docs/fuzzing.md`), with short runs
  on one machine; it is not a continuous campaign.
- The sound test of the Talk group call through a signaling server (`CALL_HPB=1`) failed now and
  then. The cause was the mixer, which played a late voice shifted in time; since the fix the full
  run passed 14 of 14 times. Other end-to-end call tests can still be slow on a heavily loaded
  machine.

## Services

- **Matrix**, **Mattermost** and **Telegram** are experimental. Matrix single sign-on was tested
  only against Synapse, not a real identity provider; the newer OIDC-native sign-in is missing.
  Mattermost has no single sign-on (use an access token). Telegram needs a TDLib you install
  yourself (1.8.21 or newer) and your own API ID and hash.
- **Nextcloud Talk** rooms are not end-to-end encrypted.
- Matrix: entering a recovery passphrase derives a key with the PBKDF2 round count that the
  homeserver hands out, without an upper bound; a hostile homeserver can make that step very slow
  (only when you restore a key backup).
- **Large accounts.** The list is paged, but Teams, Talk, Matrix and Mattermost have no page API
  for it: the backend reads the whole list once and hands out pages from it (kept for 120
  seconds). Matrix reads at most 5,000 rooms. The title search asks the service only on Telegram;
  elsewhere it searches the list the backend has read. A search the service could not answer
  shows an error with a retry, not "no hits". Setting or clearing the list filter at 5,000 rows
  takes 90 to 140 ms.
- **Matrix, read receipts off:** other people do not see what you have read, but your homeserver
  still stores your read position (a private read receipt `m.read.private` and the `m.fully_read`
  marker) so that your devices stay in sync. Deliberate; the data sheet says so.
- **The line "New" is an estimate.** It goes above as many of the newest messages of others as
  the service counted as unread; the services give no read position. Where a service counts
  thread answers or system events too, the line sits too high.
- **"Mark all as read" with read receipts off** sends nothing on Nextcloud Talk and Telegram, so
  the service keeps its unread count and the next reload of the list shows it again (the single
  "Mark as read" does the same). Many conversations are told one after the other; a service with
  a rate limit may refuse some of them, and those stay unread on the service.
- **Presence off does not make an account look offline at once.** Matrix changes only the presence
  that the next sync reports and sends no request of its own, so the account stays "online" until
  the homeserver times it out. Mattermost probably sets the status online on the server whenever
  the WebSocket is active, whatever the switch says (not verified). Whether TDLib shows a Telegram
  account online by itself is not verified.
- **Typing notices** are neither sent nor shown, so there is no switch for them.

## Calls

- **Not end-to-end encrypted.** Calls are encrypted to the server or the other end of the
  connection (DTLS-SRTP); the service can listen in. The call window says so. Calls in an
  end-to-end encrypted Matrix room are not end-to-end encrypted either.
- **Which calls.** Talk: one to one, and group calls through a signaling server with a media
  server (tested against a local signaling server 2.2 with Janus 1.4 and coturn,
  `scripts/hpb-instance.sh`, not against a production setup). Matrix: one to one in chats of exactly two
  people; MatrixRTC room calls are not supported. Teams and Telegram calls are not carried; the
  call list only shows a hint.
- **Video** (VP8) works one to one on Talk and Matrix and in Talk group calls through a signaling
  server, and is chosen when the call starts: a voice call cannot become a video call, and video
  cannot be added later in the call. When you switch the
  camera off the other side sees a black picture, not a notice. Video in group calls is tested
  only against the local signaling server and Janus. A full HD screen at 30 frames per second is at the limit of the decoder. The Flatpak has
  no camera access (no camera portal path, no `--device=all`).
- **Screen sharing** needs a Wayland session with the desktop portal; X11 is refused. The screen
  replaces the camera in the one video stream; there is no second stream as browser clients send.
  With a Qt older than 6.5 screen sharing is not available.
- **Interoperability** with other clients was tried with Element Web 1.12.38 (its one-to-one
  calls, `m.call.*`) and the Talk web UI, both ways, sound and video, on one machine. Not tried:
  Element Call (MatrixRTC), other clients, screen sharing, muting and a network change against
  them. Element notes that our events carry no `sdp_stream_metadata`. The Talk web UI offers again
  under a new connection id when our answer takes longer than 10 s; Whinchat does not connect such
  a call (the suspected cause of one failed run under load, `docs/talk.md`, "A second offer of the
  web client").
- **Network changes.** Only the side that placed the call restarts ICE; the other side recovers
  through the caller's 8-second outage timer. Talk group calls through a signaling server do not
  restart. A change that keeps the same addresses and routes (the same Wi-Fi with the same
  address) is not noticed. A peer-reflexive address can be spoofed by someone who knows the port;
  the send budget per call bounds what that costs.
- **Relays.** TURN over UDP, TCP and TLS is tested with a local coturn; through a proxy, TURN over
  TCP and TLS is tested only against a simulated proxy.
- **Ringing.** No call-waiting tone: a second call during a call only shows in its window. The
  ringback of a call you place does not follow Do not disturb.
- **Lock and panic** stop the devices and the media program at once, but a request that the
  calls' actor has already sent to the server (start, accept) is not aborted; the server may hear
  of the hang-up up to 20 seconds later.

## Profile and start

- **One program per profile.** A second start on the same profile ends at once. A profile written
  by a newer version is not opened at all, so that this version cannot damage it. Both messages
  go only to the terminal (standard error): started from the application menu, the window simply
  does not open. Start `whinchat` in a terminal to read why (`docs/data-layout.md`, "When the
  profile does not open").
- **Going back to an older version** needs a copy of the profile made with it; older versions do
  not have these checks and may damage a newer profile.

## Pictures in messages

- A picture address in a message stays a link: Whinchat never loads it, not even after a click
  on "Load". Pictures come from attachments (read in the sandboxed decoder) and from link previews
  you ask for (`docs/link-previews.md`).

## Voice messages

- A paused recording (at most 5 minutes) stays in the memory of the interface while the window
  is locked, so that it is not lost. Everything else is cleared on lock.

## Encryption of messages

- **MLS (Whinchat-to-Whinchat encryption)** is experimental, off by default and **not externally
  audited**. It covers one-to-one chats over Nextcloud Talk and Mattermost, between two Whinchat
  users, and tested only against mock servers. Only the text is encrypted: files, voice messages
  and polls are refused in such a conversation. **Metadata stays visible** to the provider: who
  writes to whom, when, how often, roughly how long, and that MLS is used. The suite is not
  post-quantum. No group chats, no second device. Messages are processed only while the
  conversation is shown, so a key renewal outside the loaded history can put the session out of
  step (it is then rebuilt; nothing falls back to plain text). When the stored MLS state is lost,
  damaged or cannot be read (or the keyring does not answer), the chats that had a session send
  nothing on Talk and Mattermost until you press "Start again" in the bar above the message field;
  this costs availability on purpose. Comparing the safety number is up
  to you; there is no camera scan of its QR code (the scan exists for OpenPGP key codes only).
  See `docs/mls.md`.
- **OpenPGP** messages are experimental and not reviewed by others. New keys are stored with
  Argon2id and AES-256/OCB, which GnuPG 2.4 cannot import; the key backup therefore holds a copy
  locked the older way (iterated S2K), behind the passphrase of the backup file. See
  `docs/keys-and-trust.md`.
- When the OpenPGP key list (`pgp-keys.bin`) is missing although the keyring says one was saved,
  Whinchat does not start with an empty list: OpenPGP is blocked until you put the copy back or
  choose "Start with an empty key list" (`docs/pgp.md`). While the keyring does not answer, no
  message is sent either, until it answers or you start with an empty list for this run. A list
  that is gone while the keyring does not answer during the whole run looks like a profile that
  never used OpenPGP and is not held up.
- MLS invitations that cross (both sides press "Start" at once) cost one more acceptance: the side
  whose invitation lost sends nothing until it accepts the other one, and the service can win the
  race with an invitation of its own, which shows as a changed key (`docs/mls.md`).

## Security

What is protected against whom, and the known gaps (sandbox, TLS, memory, data at rest, single
sign-on, the Telegram proxy window, `rusty-opus`), are in `docs/threat-model.md`.

## Platform and packaging

- The sandbox needs a Linux kernel with Landlock; some protections need Landlock ABI 9.
- The program needs Qt 6.5 or newer for its window; with an older Qt it ends with a message.
- The French translation is machine-made and not reviewed.
- There are no published packages yet. The Flatpak and the Arch package were built from the source
  tarball in clean containers, installed, started with `--demo`, updated from an older build and
  removed (`docs/packaging.md`, "Verified (fourth pass)"); the Arch checksum and the AppStream
  screenshots are filled in on release day (`docs/releasing.md`).
- Whinchat is a spare-time project and not an audited product. Weigh that before you rely on it
  with accounts that matter.
