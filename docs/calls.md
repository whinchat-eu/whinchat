# Calls

Voice and video calls, in the program itself. This page says what you see, what the program
never does, and which rules decide whether a call rings. How it is built (processes, WebRTC
stack, trust) is in `docs/calls-architecture.md`; the interface for the QML code is in
`docs/gui-contract.md` (singletons `Calls` and `CallDevices`).

A call button appears **only** where the account can place that kind of call. A backend that
cannot call offers nothing: there is no greyed-out button and no promise. The organisation can
switch calls, video and screen sharing off (`docs/enterprise.md`); the buttons then stay away
and the settings page says "set by your organisation".

## What you see

* **Ringing.** A small window on top of the others shows who calls (name, the account, voice or
  video) with *Accept*, *Decline* and, for a video call, *Accept as voice call only*, and the ring
  tone plays (see "The ring tone" below). Enter accepts, Esc silences the ring (the tone stops,
  the window goes) and leaves the call in the call list (it can still be answered there until the
  caller gives up). The microphone and the camera are **not** opened before you accept.
* **The call.** A window of its own: a tile per person (a grid, or one big speaker with the
  others small; the button in the bar switches), your own picture small in the corner (only with
  the camera on), the time, a quality indicator (three bars, with the word as text for screen
  readers), and the buttons *Mute*, *Camera*, *Share screen*, *Small window* and *Hang up*. Closing
  the window of a running call makes it small (a bar that stays on top where the desktop lets it);
  only the red button ends the call.
* **The lock in the call.** The same words and colours as the lock of a conversation, and it
  tells the truth:

  | Shown | Meaning |
  |---|---|
  | Not protected yet (red) | Nothing is negotiated yet, or the connection is not encrypted |
  | Encrypted to the server, not end-to-end (blue) | DTLS-SRTP up to the service or the other end of the connection; **the service can listen in**. This is what the first backends offer |
  | End-to-end encrypted (green) | Shown **only** when the backend really negotiated the keys |

* **Direct or relayed.** A line under the lock says how the media travels. *Direct*: the other
  side can see your IP address. *Relayed*: through a relay server (TURN), the other side does not
  see your address. Nothing is shown while that is not yet known.
* **Sharing your screen.** While you share, a banner "You are sharing your screen" with a *Stop*
  button stays in the call window, also in the small window. It cannot be hidden. The program
  asks the desktop what to share; the program never picks a screen on its own. The banner follows
  the real state: while the system's dialog is open it says nothing is shared yet (with *Cancel*),
  and "You are sharing your screen" only when pictures flow. The main window has the same strip
  and the tray tooltip says it too. The screen goes out on the call's video track in place of
  the camera, so sharing needs a video call; see `docs/screen-sharing.md`.
* **Video.** A video call has one picture each way (VP8, `docs/video-codec.md`). The camera
  button switches your picture off and on during the call; the other side then keeps a black
  picture, not your last one. Video is decided when the call starts: a voice call (also a video
  call answered "as voice call only") shows no camera and no share button, because none of the
  services lets this program add video to a running call (Matrix renegotiates only for an
  ICE restart, Talk's would need a new offer that is not built). On a slow line the picture gets smaller,
  then stops; the voice always goes first.
* **Why a call ended.** The window says it in words: hung up, declined, busy, not answered, no
  network path, blocked by the proxy or host rules, blocked by the privacy setting "Hide my IP
  address", not allowed by your organisation, the device went away, or a failure of signalling,
  media or encryption.
* **The call list** (the phone button in the rail, or "Calls" in the command palette). Calls that
  ring (also the ones the rules held back, see below), calls that run, and the log: missed calls
  are lit until you have seen them, each row calls back (voice, or video where the account can),
  *Mark as seen* clears the lit rows, and a button above the list limits it to one account. The
  rail button shows how many missed calls are not seen. The log lives **in memory only** (at most
  200 entries): it is gone when the program ends, and it is not part of a settings export.

## Calls this program cannot take

Teams, Telegram and Matrix room calls (MatrixRTC) are not carried by this program. When one rings
or ends, the call list shows a hint ("Demo Bravo is calling. This program cannot take this call:
answer it in the service's own app") with no button to accept or decline, one line per
conversation (the newest). Hints are kept in memory, are blanked under the lock screen and are gone
when the program ends.

## No engine, no call

A call needs the sandboxed media program next to the interface. When it is not found, the program
reports no call ability for any account (no call button), declines an incoming call at once and
logs it as failed; nothing is sent to the backend for it. The synthetic engine that the demo uses
is never connected to a real backend.

## Settings: Calls

| Setting | Meaning |
|---|---|
| Microphone, speaker, camera | The system choice first, then the devices. A button runs a **level meter** or a **camera preview**; both stop when you leave the page. Nothing opens a device before you press it |
| Echo cancellation, noise suppression, automatic volume | The first two are on by default (`docs/device-privacy.md`) |
| Push to talk | Press and hold a key to speak. The key is captured in the settings: a letter, a digit, Space or F1 to F12 on its own; keys the program uses (`docs/shortcuts.md`) and your panic key are refused with a message. It works while a call window has the focus, never as a system-wide hook |
| Hide my IP address | The setting of the whole program (`docs/privacy-features.md`): only relayed connections (TURN); a call that could only go direct is not placed, and the window says which rule stopped it. An organisation can force it on (`calls_hide_ip`, `docs/enterprise.md`); the switch then says "managed by your organisation". Off: the notice "the other side can see your IP address when the connection is direct" stays in the settings; the other side then also learns this device's address in the local network (that of the default route). Who sees which address: `docs/privacy-features.md` |
| Ring sound | On by default: the ring tone of incoming calls and the ringback of outgoing ones, on the chosen speaker. Switch it off, or set its volume (0 to 100, default 70) |
| Notification for calls | A desktop notification when a call rings |

These settings stay on the device. They are not part of an export (`docs/backup.md`).

## The ring tone

The program makes its own tones while they play (`crates/whinchat-gui/src/core/devices/ring.rs`,
GPL-3.0-or-later like the rest of the code): no sound file, nothing of anyone else.

* **Ring** (an incoming call): two soft chimes, 784 Hz and 523 Hz with an octave above each,
  0.4 s apart, every 3 s.
* **Ringback** (an outgoing call that rings at the other end): 440 Hz with a little 480 Hz, 1 s on,
  3 s off.

Both go through the same device layer as the sound of a call (`DeviceHost`, `docs/device-privacy.md`):
the speaker you chose in Settings > Calls opens for the tone and closes when it stops. In tests and
in `--demo` the speaker is the synthetic one; no real device is opened. Rules:

* It plays only for an incoming call that rings out loud by the rules below (do not disturb, a
  pause, quiet hours, a focus profile, a muted conversation and a blocked contact keep it quiet;
  an alarm contact breaks through), and never while the program is locked.
* It stops at once on accept, decline, Esc (or closing the ring window), the caller giving up,
  the ring running out, the lock screen and the panic lock. When a call is answered, the speaker
  is closed and opened again for the call, so no rest of the tone is heard.
* One tone for the whole program: several calls (also the same call on several accounts) and
  several windows never ring twice. While a call runs, a second incoming call rings in its window
  only; the running call keeps the speaker.
* The ringback follows the same switch and volume. It is not held back by do not disturb: you
  started the call yourself.

## When does a call ring?

An incoming call follows **the same rules as a message of that conversation**; nothing new is
invented. What the rules say for a call:

| Rule | Call rings (window, sound, notification) | Call still in the list and log |
|---|---|---|
| Conversation muted | no | yes, missed if nobody answered |
| Contact blocked | no | yes |
| Presence "do not disturb" | no | yes |
| Notifications paused, or quiet hours | no | yes |
| Notifications switched off for that area | no | yes |
| A focus profile that does not let the conversation through | no | yes |
| Contact marked as an **alarm** contact | **yes**, breaks through pause, quiet hours and a focus profile | yes |
| Text rules (keywords) | not applied: a call has no text | - |
| Lock screen on | no window, no names; a neutral notification ("Incoming call", no name) if notifications are allowed, else only the log without names | yes, without names |
| Calls forbidden by the organisation | the call is refused at once and logged | yes, as "not allowed" |

A call held back this way can be answered from the call list while it lasts. If nobody answers,
it becomes a missed call; the rail badge counts it silently.

## Privacy

* Microphone and camera are opened **only after you accept** (or after you start a call). They
  are released at once when you hang up, when the call ends for any reason, when the program is
  locked and on the panic lock. Quitting the program hangs up running calls, so the other side
  is told; a call that still rings is left alone.
* **The panic lock and the lock screen end every running call** and release the devices before
  the window is covered. A locked program shows no call content: no name, no conversation.
* While a call runs, the program looks at this device's address and route tables once a second
  (`/proc`, nothing else) to notice another network or a wake-up from standby, so that the call
  finds a new route at once. Nothing of it is kept, logged or sent.
* There is **no recording**, and none is planned. There is no setting for it.
* `require_proxy` and `deny_hosts` apply to calls too. When a call would have to leave the
  allowed way (a direct UDP path past a proxy, a host on the deny list), the call is **blocked**
  with a message; it is never sent around the rule. See `docs/calls-architecture.md`.
* **Addresses in your own network.** A participant's candidates in a private network (such as
  192.168.x.x) are ignored unless the account's server is itself in a private network or you
  switch on "Calls: allow peers in the local network" on the account's page (default off; it
  stays on the device and is not exported). Loopback, link-local and cloud metadata addresses are
  never used. The program sends call datagrams only to the addresses the other side announced
  (and accepted by these rules), to the call's relay and STUN servers, and within a send budget;
  see `docs/calls-architecture.md`, section 5.
* The call buttons and the call list are not shown while an account cannot call. The window of a
  call never shows a lock that was not negotiated.

## Keyboard and screen readers

Everything is reachable with the keyboard (`docs/shortcuts.md`, section Calls): Tab order follows
the visual order, Enter and Esc work in the ring, and the shortcuts Ctrl+Alt+A (accept),
Ctrl+Alt+D (decline), Ctrl+Alt+H (hang up), Ctrl+Alt+M (mute) and Ctrl+Alt+V (camera) work while any
program window has the focus. They are among the keys the panic shortcut refuses. Buttons carry
names and roles, the ring and a change of the call state are announced as alerts, the quality is
a word and not only a colour, and the colours come from the theme (also in the high-contrast
theme).

## End-to-end tests

`sh scripts/call-integration.sh` proves calls between **two instances of the program's core**
against local servers: a throw-away Synapse (`scripts/matrix-instance.sh`) and a coturn container
(both on 127.0.0.1, random ports, a random shared secret per run; the script removes everything,
also when a test fails). The tests are `core::tests::e2e_calls` in `crates/whinchat-gui` (ignored
by default, one at a time); `CALL_FILTER=<part of a test name>` runs one of them.

* Each side is a whole core: its own profile folder, the real Matrix backend signed in as alice or
  bob, its own **sandboxed `whinchat-media` process** (the program built from the same
  tree, started through a link of its own, `Seccomp: 2`, `NoNewPrivs: 1` are checked), its own network pump and its own synthetic
  devices. Nothing opens a real microphone, speaker, camera or screen.
* Signalling goes through the homeserver in a new private room of two, the TURN server comes from
  `/voip/turnServer` (Synapse's `turn_uris` and `turn_shared_secret`), the media is real UDP.
  The media program refuses loopback candidates on purpose, so the test sockets sit on
  127.0.0.1 but are *named* 192.0.2.10 (TEST-NET-1); the test's socket layer and coturn
  (`external-ip`) translate. No real interface is used or exposed.
* A 440 Hz tone is what one side's microphone makes (the other side's is silent, so the direction
  is proven); what arrives at the other side's speaker is measured: the share of the energy that
  is the tone, the level, and how much of the expected audio came.
* Cases: a direct call with the tone both ways and a hangup (both sides log `Ended(Hangup)`, no
  device and no socket left); "hide my IP address" with the TURN server reached over UDP, over TCP
  and over TLS (`turns:`, a certificate of an authority made for the run, added to both sides as a
  person adds their own; verified as every other connection), one test each: every datagram or
  connection goes to the TURN server, none to the peer, `route` is `Relayed`; 5 % and 20 % loss, reordering, a delay, a blackhole of 3 s;
  blackholes of 10 s and 20 s; a changed network (the caller's sockets die and its watcher says
  so: the caller restarts ICE through `m.call.negotiate` and the tone is back in under 8 s,
  measured 2.3 s); a media process killed with SIGKILL (the call ends as
  `Failed(Media)` on that side, the other side as `Hangup`, the next call starts a new process).
  The bad network is a wrapper of the pump's datagram sockets (`Dialer`), so no root and no `tc`.
* `CALL_TALK=1 sh scripts/call-integration.sh` also starts the Nextcloud instance
  (`scripts/talk-instance.sh`; `prepare` downloads the Talk app from the Nextcloud app store
  before the run enters its network namespace without a way out) and runs a
  Talk one-to-one call through internal signalling (polling).
* `CALL_HPB=1 sh scripts/call-integration.sh` also starts `scripts/hpb-instance.sh`: the Nextcloud
  instance with three users and a group conversation, a signaling server
  (`nextcloud-spreed-signaling`), its media server (Janus with the videoroom plugin, ICE-lite, in a
  network namespace of its own with its ports published on 127.0.0.1) and a coturn that Talk hands
  out as its only STUN and TURN server. Three cores (alice, bob, carol) join one Talk group call
  through it: the tone of each reaches the other two (the talker hears silence), carol leaves and
  the other two go on, carol joins the running call again; and with "hide my IP address" on all
  three every datagram goes to the TURN server (none to the media server, `route` is `Relayed`);
  a video group call shows the synthetic camera's pictures on every side. Without `CALL_TALK=1`
  the one-to-one Talk test runs through the signaling server too. Each group test waits until the
  conversation has no call left: a call that already runs when a side first sees the conversation
  does not ring there.

`CALL_CAPTURE=1 sh scripts/call-integration.sh` (podman only) proves the "hide my IP address"
cases with a real packet capture. Every run of the script runs in a network namespace of its own
(`scripts/lib/egress.sh`, `podman unshare unshare -n`: owned by podman's user namespace, only a
loopback, so every packet in it belongs to the run, nothing leaves the machine, and no root is
needed; see `docs/ci.md`). coturn and Synapse
join it with `--network host`; tcpdump (image `docker.io/nicolaka/netshoot`, `CAPTURE_IMAGE`)
captures the headers of every packet on it, one capture per test. After each test a summary
counts the packets by port: signalling to Synapse, a client and a TURN listener (UDP, TCP, TLS),
coturn's relay ports among themselves, and anything else. A "hide my IP address" test whose
capture has one packet of the last kind fails the run.

The script is not part of the blocking CI: the core needs the Qt build (about 3 minutes of
compile for the test binary on a warm cache) plus two images.

## Interop with web clients

`sh scripts/interop-integration.sh` calls one core of the end-to-end tests (bob, with its
sandboxed media program and synthetic devices) from real web clients, all on this machine. It runs
`scripts/call-integration.sh` with `CALL_INTEROP=1` (and `CALL_TALK=1`, `CALL_TALK=` leaves Talk
out); the tests are `core::tests::e2e_calls::interop`.

* **Element Web** (`docker.io/vectorim/element-web`, pinned in `scripts/interop/setup.sh`) is
  served by its own nginx on 127.0.0.1 and signs in to the local Synapse as alice. Element Web
  1.12 calls one to one in a room of two people with its own legacy calls (`m.call.*`, VoIP
  version 1), the stack this program speaks; Element Call (MatrixRTC) is only offered when the
  homeserver names a LiveKit service, and the test switches it off in Element's config so that no
  other stack can be picked. Group calls and MatrixRTC are not covered (see "Calls this program
  cannot take").
* **The Talk web UI** of the local Nextcloud (internal signalling, no signalling server) signs in
  as alice and starts the call in the one-to-one conversation. The script gives Talk the local
  coturn as its STUN and TURN server (Talk's default STUN server is a public one). In its second
  call (Whinchat calls the browser) both sides may offer; see `docs/talk.md` ("Glare").
* The browser is Debian's Chromium, headless, in a container built from
  `scripts/interop/Containerfile`, driven by `scripts/interop/browser.py` (Selenium, Debian's
  ChromeDriver). Media are synthetic only: Chromium's fake camera (a moving test pattern) and a
  generated 440 Hz tone as its microphone (`--use-fake-device-for-media-stream`,
  `--use-file-for-fake-audio-capture`); no device is opened, the sound goes to a fake output. Its
  host resolver knows `localhost` only. The test CAs are trusted inside the container only.
* **Network.** The browser has a network namespace of its own (pasta) whose loopback reaches the
  host's loopback only on the forwarded ports of the web servers and of coturn, so it binds nothing
  on the host's interfaces. Its connection is forced to relay candidates
  (`scripts/interop/shim.js`): its media go through the local coturn, which talks to Whinchat on
  127.0.0.1. As in the end-to-end tests the servers name coturn 192.0.2.10; the page script turns
  that name into 127.0.0.1 for the browser and signals only the relay candidates. Nothing else in
  the SDP is changed.
* **What is measured.** Two video calls in one browser session (a second sign-in of Element
  would first have to confirm the new session): the browser calls Whinchat, then Whinchat calls
  the browser; the other side takes the call each time. In each call Whinchat sends the tone, then
  silence; the browser measures with `getStats()` (packets, `totalAudioEnergy`, frames decoded and
  encoded, codecs, the selected route) and an `AnalyserNode` on the received track (the share of
  the energy that is 440 Hz) and checks that the browser plays the stream out
  (`totalSamplesReceived`). The Talk web UI reports a `totalAudioEnergy` of 0 for the stream it
  plays though the analyser hears the tone (seen with Talk 24.0 in Chromium 156; the cause was not
  looked into), so the energy is printed but not checked. While Whinchat is silent its speaker
  measures the browser's tone.
  One direction at a time: the browser's echo canceller takes the far side's 440 Hz out of its
  own 440 Hz microphone. Whinchat must decode new pictures of the browser's camera (VP8), the
  browser must decode Whinchat's (VP8, `framesDecoded`). Whinchat hangs up; the browser must see
  the call end, and no device or socket of Whinchat's may be left open.
* A failed run leaves the browser's report in the test output (connections, candidates, buttons);
  `WHINCHAT_INTEROP_KEEP=<folder>` keeps a copy of its work folder (screenshots, console log,
  the remote SDP, the measurements).

Found with it: the answer of the media program named its streams with the offer's own `msid`
ids (the engine copies them), so Element took Whinchat's stream for its own and never played it:
no sound from Whinchat in a call with Element. The answer now names its own streams
(`an_answer_names_its_own_streams_not_those_of_the_offer` in `crates/whinchat-media`). And the
candidates of our Talk calls named the media section `0` while the media program names the
sections of its offers at random: the Talk web client refused them, and a call that Whinchat
placed to it never connected. They now name the section of our own SDP
(`an_outgoing_call_runs_from_the_join_to_the_hangup` in `crates/whinchat-backend-selfhosted`).

## Demo and screenshots

`whinchat --demo` runs calls through a synthetic engine: no network, no device. A test pattern
stands in for the other side's video.

* `WHINCHAT_DEMO_CALL=audio|video` makes the first demo account ring about four seconds after the start.
* `--view callRinging`, `--view callActive`, `--view callList`, `--view settings:calls` open the
  ring window, a running video call, the call list (with a few synthetic entries) and the
  settings page; see `docs/gui-contract.md`.
