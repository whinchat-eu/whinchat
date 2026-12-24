# Telegram

`whinchat-backend-telegram` (backend id `telegram`) talks to Telegram through
[TDLib](https://github.com/tdlib/td), Telegram's own client library. This page
says what you need, what works, what does not, and what has not been tested
against the real thing yet.

**Status.** Everything is tested against two fakes of TDLib: a scripted
in-process one (`crates/whinchat-backend-telegram/src/fake.rs`, a small world)
and a **fake `libtdjson`**, a real shared library with TDLib's C functions that
replays hand-written JSON transcripts (`examples/fake_tdjson.rs`,
`tests/transcripts/`; see "The fake libtdjson" below). Nothing in the repository
has ever talked to a Telegram server or run against the real TDLib: not even
Telegram's test servers are used, because they are a real service too. The
first real sign-in is a manual test with a test account: see "Needs a human
test" and "First real test" below.

## What you need

1. **TDLib 1.8.21 or newer** as a shared library, `libtdjson.so`. On Arch Linux
   the package is `tdlib`. Whinchat does not link against it and never ships
   it: it opens the library when a Telegram account is used (`dlopen`), at the
   absolute path in `WHINCHAT_TDJSON`, or else the first `libtdjson.so` in
   `/usr/lib`, `/usr/lib64`, `/usr/lib/x86_64-linux-gnu`,
   `/usr/lib/aarch64-linux-gnu`, `/usr/local/lib`, `/lib`, `/lib64`. The
   dynamic loader's own search (`LD_LIBRARY_PATH`, the current directory) is
   never used. Before it is loaded the file is checked: an absolute path, a
   regular file (a link is followed), owned by root or by you, writable by
   nobody else, in a folder nobody else can add files to (a sticky folder such
   as `/tmp` counts as safe for the folder, not for the file). A file that fails
   is refused with a text that names the rule, not the path. A machine without
   the library builds, tests and runs everything else; a Telegram account then
   fails with "TDLib (libtdjson) could not be loaded", a clear message, and
   there is no fallback to a mock. Packagers: `docs/packaging.md`. Older
   versions are refused (`getOption version` is checked before anything is
   sent). TDLib is licensed under the Boost Software License 1.0 (see
   `THIRD-PARTY-LICENSES.md`); it is not part of this repository or of the
   binaries.
2. **Your own API id and API hash.** Telegram gives every application a key
   pair. Whinchat ships none, on purpose: a key pair shared by all users would
   be rate limited together and could be revoked for all of them. Get yours for
   free:
   1. Open <https://my.telegram.org> and sign in with your phone number.
   2. Choose "API development tools" and create an application (any title, a
      short name, the platform "Desktop").
   3. Copy `api_id` (a number) and `api_hash` (32 hexadecimal digits).

   Give them to Whinchat in the environment of the program:

   ```sh
   export WHINCHAT_TELEGRAM_API_ID=<the number from Telegram>
   export WHINCHAT_TELEGRAM_API_HASH=<the 32 hexadecimal digits from Telegram>
   ```

   or store them in the system keyring (service `whinchat`, entry
   `telegram-api`, value `{"api_id": <number>, "api_hash": "<hash>"}`). The
   environment wins. The host process of a backend keeps `WHINCHAT_*`
   variables through its sandbox clean-up. Without a valid pair the backend is
   "not configured": every sign-in fails with `SignInBlocked` and a text that
   names these two variables. The values are checked for their shape only, are
   never printed, never put into an error or a log line, and the API hash is
   dropped from memory after it went to TDLib.

Do not share the pair and do not put it into a file of a repository (the
repository's secret scan would refuse it).

## Sign-in

Telegram asks for one input after the other, so it uses the stepwise sign-in
that this backend added to the trait (`Capabilities::stepwise_sign_in`,
`Backend::continue_sign_in`, wire request `ContinueSignIn`; see
`docs/backend-contract.md`):

| Step | `SignInPrompt::user_code` | Input | TDLib request |
|---|---|---|---|
| 1 | `phone` | the phone number with country code (spaces, dashes and brackets are dropped) | `setAuthenticationPhoneNumber` |
| 2 | `code` | the code Telegram sent to your other Telegram app (or SMS) | `checkAuthenticationCode` |
| 3, if the account has one | `password` | the two-step password (`SignInPrompt::hint` is the hint the account set, shown as plain text) | `checkAuthenticationPassword` |

The code step carries `expires_in_secs`: the seconds until Telegram allows
another code (`code_info.timeout`). The input `resend` at the code step (not
digits, so never a code) sends `resendAuthenticationCode`; the answer is the
code step again with the new timeout. The hint and the timeout are text and a
number from the person's own account; neither is a secret, neither is logged.

A wrong input fails with `InvalidInput` and the same prompt stays valid; a
flood wait is `RateLimited` (the text gives the seconds, read from
`FLOOD_WAIT_<n>`, from `Too Many Requests: retry after <n>` or from a
`retry_after` field, whichever TDLib used); a refused API id or hash is
`SignInBlocked`; an expired code is `SignInExpired`. Steps this backend does not offer end the sign-in with
`SignInBlocked` and a text: the e-mail code step, the registration of a new
account (create the account in the official app first) and the confirmation
on another device (QR). The `begin_sign_in` and `complete_sign_in` calls of the
trait are not how Telegram signs in (`complete_sign_in` is `Unsupported`).

After the sign-in the account id is Telegram's user id and the name is the
one on the Telegram profile. Sign-out calls `logOut` (the session ends on Telegram's side if
the network is there) and always removes the local database, the keyring entry
and the profile file.

**Interface.** The Qt front end offers Telegram in the account chooser, marked "Experimental" (en,
de, fr; fr is machine translated). Choosing it starts `begin_sign_in`; the sign-in page then asks for
one input after the other, with a label that follows `SignInPrompt::user_code` (`phone`, `code`,
`password`): the phone number and the code are shown while typed, the two-step password is masked,
its hint is shown under the field, and the code step shows a countdown until "Send the code again"
is offered. "Cancel" is on every step and removes the half-made profile.
Each input goes to the backend once (`continue_sign_in`, wire request `ContinueSignIn`) and is dropped
at once; the front end keeps it in no property, log, traffic log or file. A wrong input or a flood
wait keeps the same step with a message. A backend that is "not configured" (no API id or hash) or
needs a step it does not offer ends the sign-in with a text that names this page; a missing
`libtdjson` ends it with a text that says TDLib was not found. The account's data sheet and security
information are shown like those of any other account. See `docs/gui-contract.md`
(`beginStepwiseSignIn`, `continueSignIn`, `signInStep`). Tests use a scripted fake backend only.

## What works

Tested against the fake, and offered in `Capabilities` only for that reason:

- Conversations: private chats, groups, channels, "Saved Messages" (the chat
  with yourself, kind `Notes`), secret chats (kind `Direct`), with title,
  unread count, mute state, last activity and a short preview.
- Messages: the history of a chat, oldest first. TDLib answers the first
  history request with fewer messages than asked while it loads; the backend
  asks again from the oldest one until the window is full. Media shows a
  bracketed label (`[Photo]`, `[File]`, ...), the caption if there is one, and
  the file name in `Message::attachments`.
- Sending text, with a quote (`reply_to`) and mentions. A mention is a
  `textEntityTypeMentionName` with the user id; the ranges are converted
  between Whinchat's Unicode scalar values and TDLib's UTF-16 units in both
  directions. The call returns when Telegram confirmed the message. A message
  that stays pending (no network) is not an error: TDLib keeps it and sends it
  as soon as it can, and it arrives as an event then. If Telegram refuses it
  later, it arrives as an event with `Message::failed` set; a message the
  history holds as failed is read the same way. It is never sent again by the
  backend.
- Edit, delete (for everybody, `revoke`) and emoji reactions on own and other
  messages as far as Telegram allows them. These follow the privacy switches
  `edit` and `reactions`; switched off they are hidden and refused before any
  request.
- Pinned messages (`pinChatMessage`, `unpinChatMessage`, `searchChatMessages` with the pinned
  filter) and polls (`inputMessagePoll`, `setPollAnswer`, `stopPoll`, `updatePoll`), see
  `docs/conversations.md`. No threads: a Telegram thread is a forum topic or a channel comment
  thread, not an answer chain.
- **Files (EXPERIMENTAL).** Send and receive of files through the attachment
  functions of the backend trait (see "Files" below).
- Read marks (`mark_read` is `viewMessages`) only while the read receipts
  switch is on.
- Events: new, edited and deleted messages (a deletion that only leaves
  TDLib's cache is not reported), reaction changes, unread counts, other
  people's presence (while the `presence` switch is on) and the connection
  state (`Connected` for ready and updating, `Reconnecting` for connecting and
  waiting for the network). A client that TDLib closed is started again by
  the next call; the database opens without a prompt.

## Calls: a hint only

This program takes no part in Telegram calls: TDLib's call API (`createCall`, `acceptCall`,
`discardCall`, the key exchange, the call protocol) is not used, the capabilities `call_audio`,
`call_video`, `call_screen_share` and `call_group` stay off and no call button is shown. The
backend does tell what TDLib says, as `CallEvent::Notice` (a hint, no call id, nothing to accept or
decline), so the interface can say "incoming call on Telegram, answer in the Telegram app":

- `updateNewCall` / `updateCall` of an **incoming** call (`is_outgoing` false): pending is
  *ringing*; exchanging keys or ready is *in progress* (somebody answered, perhaps another device of
  the account); discarded is *missed* (reason missed) or *ended*; an error ends it. A call that ends
  without having been shown is no news. Outgoing calls (placed in another Telegram program of the
  account) say nothing.
- `messageCall`, the service message a call leaves in the chat: *missed* or *ended*, for an incoming
  call.

The conversation of a hint is the private chat of the caller (its chat id is the user id). Names are
cut to 100 characters without control characters; at most 32 calls are remembered. The backend
never sends `acceptCall` or any other call request (the test checks the recorded requests).

## What does not work, and why

| | |
|---|---|
| Albums, stickers, locations, contacts, polls as files | Shown as a bracketed label only; an album is several messages with one file each. Sending a picture sends it as a file (`disable_content_type_detection`), not as a compressed photo. |
| Files above 100 MiB | Refused (the contract's ceiling, `MAX_ATTACHMENT_BYTES`), though Telegram takes up to 2 GB. |
| People search, typing indicator, own presence, link previews, calendar, calls | `Unsupported`, flags off. A call that rings or ends is only a hint (see "Calls"). |
| Starting a secret chat | Not offered. Existing secret chats are shown and sent to like others; TDLib handles their keys. |
| E-mail code, registration, QR confirmation at sign-in | End the sign-in with a clear error. |
| Test data centers | Never used (`use_test_dc` is false). |
| Proxy | TDLib ignores the environment's proxy variables. The proxy of the network settings is handed to TDLib by `whinchat-host` (`apply_proxy`, "Proxy" below). |
| Typing indicator | The backend trait has no call to send one, so the capability stays off. |
| Window of history | At most 200 messages and 200 chats per call. |

## Files

**EXPERIMENTAL.** The Telegram backend itself is experimental, and the file
functions more so: they are tested against the scripted fake of TDLib only
(`downloadFile`, `updateFile`, `deleteFile`, `cancelDownloadFile`,
`setAutoDownloadSettings` and `sendMessage` with `inputMessageDocument` are
simulated from TDLib's documentation). **They have never run against a real
`libtdjson` or a real Telegram server**; the JSON shapes (the `file` objects of
`messageDocument`, `messagePhoto`, ..., `local.path`, the thumbnail formats)
may differ between TDLib versions. Check them in the first real test below.

- **Capability.** `Capabilities::attachments` is on, with
  `max_attachment_bytes` = 100 MiB (the contract's ceiling). The privacy switch
  `attachments` turns all three calls off (`PermissionDenied`, no request) and
  hides the function. The data sheet has the flow `attachments` (category
  `Files`, optional) with the same hosts as the rest of the backend: **nothing
  new is contacted**, files travel to Telegram's data centers (and, for a
  download, possibly `*.telegram-cdn.org`, both already listed).
- **Receive.** A message with a document, photo, video, audio, animation, voice
  note or video note carries `Message::attachment_info`: name (made safe), type
  as the sender said it, size, kind and whether there is a preview. The
  attachment id is `m<message id>` (a Telegram message holds one file).
  **Nothing is downloaded by listing or receiving a message**, and TDLib's own
  auto-download is switched off at the start of each client
  (`setAutoDownloadSettings`, best effort). Only `fetch_attachment` and
  `fetch_thumbnail` (the person's click) call `downloadFile`.
- **Fetch.** The message is read again, its size is checked against the limit
  (the smaller of the caller's and 100 MiB) **before** `downloadFile` is sent,
  then TDLib downloads the file below its files folder
  (`<profile folder>/db/files`). The backend opens it there (a path outside
  that folder is `PermissionDenied`, links are not followed), checks that its
  size is the one announced, and hands it out in chunks of at most 64 KiB
  through the common download guard (limit, announced size, content against
  claimed type; a preview must be a bitmap). It then asks TDLib to delete its
  copy, because TDLib's file folder is not encrypted; a stream that is dropped
  cancels a running download and deletes what came. A preview is the small
  size of a photo or the thumbnail of a document or video (JPEG, PNG or WebP,
  at most 8 MiB).
- **Send.** The file comes by `AttachmentSource::Path` (it must lie in the
  staging folder `<data dir>/whinchat/telegram/<profile>/staging`, owner-only; the
  interface copies it there first; `TelegramBackend::staging_dir` and
  `staging_path`) or inline (up to 1 MiB). `upload.size` above the limit, an
  inline buffer above 1 MiB and a file whose real size is not the declared one
  are `InvalidInput` **before** the file is read or any request is made. A path
  that leads out of the staging folder (`..`, a link, an absolute path
  elsewhere) is `PermissionDenied`; a file that is not there is `NotFound`.
  TDLib takes the name from the path, so the file is copied (counted while
  copying) to `<profile folder>/staging/.send-<unique>/<safe name>` and sent from
  there; the copy is removed when Telegram confirmed or refused the message.
  A message that stays pending (offline) keeps its copy for TDLib to upload;
  signing out removes the whole staging folder. The call waits up to 30 minutes
  for the confirmation.
- **Logs.** No file name, path or content is in an error text or a log.
- **Front end.** The Qt front end finds the staging folder of every backend,
  Telegram included, through `whinchat_protocol::paths::staging_path` (its
  `staging_resolver`): a file up to 1 MiB goes inline, a larger one is copied
  there and sent by path, up to the limit above.

## Data at rest

Everything of a profile lies in one folder, `<data dir>/whinchat/telegram/<profile>/`
(mode 0700), and that folder is all the host's sandbox gives it (no other
profile's folder, not the folder of the backend). TDLib's database (and its file
cache) is `db/` in it. TDLib encrypts the database with a key that Whinchat makes
(32 random bytes from the system) and keeps in the keyring (service `whinchat`,
entry `telegram:<profile>`). `profile.json` in the folder is a marker without any
secret or content: it tells the one-shot listing which profiles were signed in (it
may list the names below the backend's folder, not read the inside of the profile
folders). `staging/` is where the interface copies a file before it goes out by path.
Versions before the folder per profile kept the marker in a shared folder and the
database in `profiles/<profile>/telegram-db`; the first start of the new version
moves them (`docs/data-layout.md`).

Without a working keyring there is no way to open the database again, so the
key stays in memory, nothing is marked as signed in and the old database is
removed at the next start: you sign in again each time. A keyring that is
there but cannot be read does not delete anything; the sign-in fails with
`Service`. TDLib's own log is switched off at start (`logStreamEmpty`, level
0), because its lines can hold names and numbers.

Telegram's own protection is MTProto 2.0: cloud chats are encrypted between
your app and Telegram's servers, and Telegram can read them. `security()` says
so: transport `secure`, "MTProto 2.0" (not TLS), not post-quantum, level
`Encrypted`. Secret chats are end-to-end encrypted by TDLib and are reported as
`EndToEnd` with verification `Unverified` (the key picture is not shown).
Telegram's key exchange is not post-quantum, so a person who sets
`require_quantum_safe` gets no Telegram connection at all: the backend refuses
every call with `InsecureConnection` before TDLib is started, and closes a
client that was already up when the rule is set.

## Hosts (data sheet)

The data sheet lists, per feature, the networks Telegram publishes for its data
centers (`149.154.160.0/20`, `91.108.4.0/22`, `91.108.8.0/22`,
`91.108.12.0/22`, `91.108.16.0/22`, `91.108.20.0/22`, `91.108.56.0/22`,
`95.161.64.0/20`, `185.76.151.0/24`) and `*.telegram.org`,
`*.telegram-cdn.org`. TDLib connects to those addresses directly. The CIDR
entries are matched by a person reading the sheet; `DataSheet::lists` matches
names only.

A second flow, `config-fallback`, marked third party, lists what TDLib asks for
a fresh list of data-center addresses when it cannot reach any (a blocked
network): `dns.google`, `mozilla.cloudflare-dns.com`,
`firebaseremoteconfig.googleapis.com`, `firestore.googleapis.com`,
`software-download.microsoft.com`. TDLib has no switch to turn this off. The
list comes from reading TDLib's source (`ConfigManager`), not from a capture:
check it against the TDLib version in use (see the checklist).

## Sandbox

The host of the `telegram` backend runs under the common profile of
`whinchat-sandbox` (Landlock and seccomp, see `docs/sandbox.md`) with its
profile folder and the shared `telegram` folder as the only writable places.

- **What TDLib needs, and no more.** Read of the library and of the system
  folders the common profile already lists (CA store, `/etc/resolv.conf`, ...);
  write only to the profile folder (`<data>/whinchat/telegram/<profile>`: its
  database, its files, the staging folder); TCP to Telegram's data centers; no
  other folder, no other profile, no D-Bus (the database key comes over the
  host's secret channel, `docs/sandbox.md`). Nothing was added to the Landlock
  rules or the system call list for the fake-library work, and nothing is
  added "just in case": a call that a real TDLib needs and the list lacks must
  come with a trace (see below).
- **Network.** Landlock filters TCP by port, not by host. TDLib connects to
  Telegram's data centers on port 443 as far as known (other ports are not
  expected; the trace in the checklist shows it), so the profile's port 443
  is what matters; **nothing
  restricts the hosts**. With a policy proxy set (`apply_proxy`) TDLib talks
  to the proxy only, and the proxy's port is the one that matters (the host's
  profile already allows the port of the configured proxy). A compromised host process could connect to any
  address on port 443. The data sheet and this page are the documentation, not
  a guard; the connection guard that the HTTP backends have does not apply,
  because TDLib opens its own sockets.
- **Library.** `dlopen` happens after the sandbox is applied: the library must
  lie below `/usr`, `/lib` or `/lib64` (the read-only places), or at such a path
  in `WHINCHAT_TDJSON`. A library elsewhere is not readable. The file checks
  (owner, mode, folder) run before the `dlopen`; they need only `stat`, which
  the read-only places allow.
- **System calls.** The common host list is used, unchanged: nothing was
  added for Telegram and the profile was not widened. A call that TDLib needs
  and the list lacks ends the host, which the supervisor shows as a failed
  process.

### What is verified under the sandbox, and what is not

Verified by tests that run on every machine that can enforce the sandbox (no
TDLib, no network, no real profile; they skip loudly where Landlock or seccomp is
missing, and fail with `WHINCHAT_REQUIRE_SANDBOX=1`):

- `crates/whinchat-host/tests/host.rs`: the real `whinchat-host --backend telegram`
  starts under the full profile (Landlock rules, seccomp in kill mode, no new
  privileges), says so in the handshake (`each_host_sandboxes_itself_and_says_so`),
  sends its data sheet and answers `accounts` without any TDLib present
  (`each_registered_backend_runs_in_its_own_process`). The library is loaded
  lazily, so starting the host does not call `dlopen`.
- `crates/whinchat-sandbox/tests/escape.rs`
  (`the_telegram_host_can_dlopen_a_library_below_the_system_folders`): under the
  profile of the `telegram` host, `dlopen` (the flags the backend uses) of a
  system library succeeds by absolute path (`WHINCHAT_TDJSON`) and by name through
  the loader's cache (`libtdjson.so`), and a call into the loaded library works, so
  the system call list carries the loader (open, map with execute, protect, close).
  A library that does not exist and a library outside `/usr`, `/lib`, `/lib64`
  are errors (`ErrorKind::Unsupported` in the backend), not the end of the host.

Not verified, because it needs a real `libtdjson` and a Telegram account:

- Every system call TDLib makes after it is loaded (its threads, its event loop, its
  SQLite database with locking and syncing, TLS, DNS). The list has the usual
  candidates (`flock`, `fcntl`, `fsync`, `fdatasync`, `fallocate`, `ftruncate`,
  `pread64`, `pwrite64`, `epoll_*`, `eventfd2`, `sendmmsg`, `recvmmsg`); calls it does
  not have and TDLib might use are, for example, `sysinfo`, `timerfd_create`,
  `msync`, `fadvise64`, `copy_file_range`, `membarrier`. That is a guess, not a trace.
- That the data centers use port 443 only (see Network above).
- That TDLib finds its database folder and the CA store inside the allowed paths.

**Open point (not changed here):** run the checklist step 6 with a real TDLib and
trace it (`TRACE_ALL=1 TRACE_BACKEND=telegram syscall-trace <test>`). If calls are
missing, add them to `host_extras("telegram")` in
`crates/whinchat-sandbox/src/syscalls.rs` for the Telegram profile only, each with its
reason, and record the trace here. The common list and the other backends stay as
they are.

## Proxy

TDLib opens its own sockets and ignores `HTTPS_PROXY` and friends, so a proxy
policy has to be handed to it. `apply_proxy(&ProxyPolicy) -> Result<Value>`
makes the request, and the engine sends it right after `setTdlibParameters` (the
only point where TDLib takes it) and holds back every sign-in prompt and the
ready state until TDLib answered, so nothing is sent before it:

| Policy | Request |
|---|---|
| `Direct` | `{"@type":"disableProxy"}` (also turns off a proxy TDLib stored in its database) |
| `Http { host, port, credentials }` | `{"@type":"addProxy","server":host,"port":port,"enable":true,"type":{"@type":"proxyTypeHttp","username":..,"password":..,"http_only":false}}` |
| `Blocked`, or a host/port/credentials that cannot be right | an error (`InsecureConnection`); no client is started and nothing falls back to a direct connection |

`TelegramFactory::with_proxy(policy)` gives every account of the factory the
policy; without it TDLib's own setting is left alone. `http_only` is false
because Telegram's protocol needs `CONNECT`. HTTPS proxies (TLS to the proxy)
are not offered by TDLib. The request holds the proxy's credentials in memory
until it is sent; `ProxyPolicy`'s `Debug` prints nothing of them. Tested against
the fake library only.

### Residual risk: the first moments of a start

The proxy request is sent after TDLib has answered `setTdlibParameters` (it is only taken after
that, and nothing in this repository documents what TDLib does with a request that is sent before
the answer). TDLib starts to connect to its data centres once it has its parameters, so for the
moment between the answer and the processing of `addProxy` / `disableProxy` it may connect
without the proxy of the network settings, or through a proxy it stored in its own database from
an earlier run. This matters for a stored account (the session is there, TDLib connects at once)
and for an organisation that wants no direct connection to Telegram at all: `require_proxy` keeps
an account from starting without a proxy, but cannot close that gap. The sign-in prompts and the
ready state are held back until the proxy request is answered, so the person never sees an
account that is "connected" without it; the sockets are not under our control. Sending the
proxy request without waiting for the answer, or `setNetworkType(networkTypeNone)` first,
are the ideas to try, but they depend on how the real TDLib orders such requests and were not
verified. The checklist below gets a step for it.

## The fake libtdjson

`crates/whinchat-backend-telegram/examples/fake_tdjson.rs` is a `cdylib` that
exports `td_create_client_id`, `td_send`, `td_receive` and `td_execute` like
TDLib's `td_json_client.h` and answers from a script. The tests build it (a
nested `cargo build --example fake_tdjson`) and load it with `dlopen` through
the same code as the real library. The scripts are in
`tests/transcripts/*.json` (format at the top of the example; synthetic data).
It proves: the `dlopen` layer, routing by `@client_id`, answers matched by
`@extra`, the order and shape of the requests this crate sends, and that the
shapes TDLib is documented to send are read (and hostile ones survived). It does
**not** prove that a real TDLib sends those shapes or accepts those requests:
the transcripts are written from `td_api.tl` and the documentation, not
recorded from a live session, because no real service may be contacted.

## Needs a human test

Verified only against the fakes. Before a release somebody has to run the
checklist below once with the real TDLib and a **test account** (a spare number,
never a daily account):

- the whole sign-in: phone number, code, resend, wrong code, two-step password
  and its hint, flood wait (the text TDLib really uses), logout, restart with the
  stored database (the encryption key as base64 in `setTdlibParameters` and
  `checkDatabaseEncryptionKey`);
- `loadChats` + `getChats` (that the first page is complete), `getChatHistory`
  with `offset` 0 (that `from_message_id` is repeated, as the code assumes),
  `sendMessage` with `reply_to`, `editMessageText`, `deleteMessages`,
  `addMessageReaction` (`reactionTypeEmoji`), `viewMessages` (`source`);
- files: `downloadFile`, `local.path`, the thumbnail formats;
- `addProxy`/`disableProxy` against a real HTTP proxy that takes `CONNECT`; and the start of a
  stored account with a packet capture on the interface: does TDLib connect to a data centre
  before the proxy request is processed (see "Residual risk: the first moments of a start")?
- the load of the library through its descriptor (`/proc/self/fd/<n>`, see `docs/packaging.md`)
  under the sandbox of the host, with a real `libtdjson`;
- the sandbox trace (checklist step 6), the ports and the system calls.

## Tests

`cargo test -p whinchat-backend-telegram` (about 90 tests, no network, no real
library): 15 of them run through the fake `libtdjson` (the sign-in with 2FA, wrong
code and password, flood wait, resend, a refused API key, hostile updates, restart with a
stored session, logout, chats and writing, the proxy) and `tdjson` checks which
library files are safe to load. The rest: the sign-in state machine with wrong and right inputs, the errors of
TDLib classified, keys and secrets (never in an error or a `Debug` output),
restart with the same key, no keyring, a lost session, sign-out cleaning up,
conversations, history with a short first answer, sending with quotes and
mentions (UTF-16 offsets), queued and refused sends, edit, delete, reactions
and the privacy switches, every event, connection changes, a closed client,
security levels, the post-quantum refusal, capabilities, the data sheet, the
factory, and the files: send (by path and inline, safe names, the copy
removed), a file too large or of the wrong size refused before a read or a
request, paths outside the staging folder (`..`, links) refused, received
files listed without any download, the download streamed in chunks and
cleaned up (also when the stream is dropped), limits, content that is not what
was claimed, a download outside TDLib's folder, previews, unknown attachment
ids and the privacy switch. The fake keeps one small world and records every request. The
decoders are fuzzed (`telegram_updates`, `docs/fuzzing.md`).

## First real test (the morning checklist)

Do this once, by hand, on a machine with TDLib and your own key pair. Use a
scratch profile so nothing of your daily setup is touched: set `XDG_CONFIG_HOME`,
`XDG_DATA_HOME` and `XDG_CACHE_HOME` to empty folders, and use a Telegram
account you do not mind testing with.

1. `pacman -Q tdlib` (or build TDLib 1.8.21 or newer); `ls /usr/lib/libtdjson.so`.
2. Export `WHINCHAT_TELEGRAM_API_ID` and `WHINCHAT_TELEGRAM_API_HASH`.
3. Start the host or a small test program that creates `TelegramBackend::new("test")`,
   calls `begin_sign_in`, then `continue_sign_in` with the phone number, the
   code and, if set, the password. Expect the prompts `phone`, `code`,
   (`password`) and then the account.
4. `conversations`, `messages`, `send_message` to "Saved Messages" (the chat
   with yourself), `edit_message`, `react`, `delete_message`; watch `events`.
   Files (experimental): put a small file in `<profile folder>/staging` and
   `send_attachment` it to "Saved Messages"; check the name and that
   `.send-*` is empty afterwards; list the messages and check that
   `db/files` stays empty (no auto-download); `fetch_attachment` the
   file and `fetch_thumbnail` of a photo, compare the bytes, and check that
   TDLib's copy is gone afterwards.
5. Check that the database folder is 0700, that the keyring has the entry
   `telegram:test`, and that no `api_hash` is anywhere on disk or in the log.
6. Run the host under the sandbox (`whinchat-host --backend telegram ...`) and
   look at what it reports; if it dies on a system call, trace it as above.
7. With a packet capture (your own machine, your own account) compare the
   hosts and ports against the data sheet.
8. Things that differ between TDLib versions and that the fake cannot show:
   the shape of `reply_to`, `interaction_info.reactions`, the way
   `sendMessage` reports a pending message, `viewMessages`' `source` argument,
   the `file` objects and `local.path` of media messages, the thumbnail
   formats, and `setAutoDownloadSettings`.
   The decoders accept the shapes of 1.8.2x and older; a failure shows as a
   missing quote or reaction, not a crash.
