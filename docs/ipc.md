# Process isolation (IPC)

Every backend account can run in its own process, `whinchat-host`. The
interface process holds no tokens and no sign-in state; the host process holds
them and talks to the service. Between the two there is one socket pair per
account and the wire protocol of the crate `whinchat-ipc`.

This page describes the layer itself. The interface does not use it yet (a later
stage wires it in). The host puts a sandbox on itself (Landlock, seccomp); that is
described in `docs/sandbox.md`, with the decoder process for images and link
previews.
The interface (`whinchat-gui`) runs every account in such a process; see
"The interface" below. The sandbox of the host (Landlock, seccomp) is a later
stage; the hook for it exists.

## Parts

| Part | Where | Job |
|---|---|---|
| wire format | `whinchat-ipc::wire` | frames, messages, codec, limits |
| server | `whinchat-ipc::server` | `serve(backend, stream)`: runs in the host, answers requests with a local `Backend` |
| client | `whinchat-ipc::client` | `RemoteBackend`: implements `Backend` over a connection, survives restarts |
| supervisor | `whinchat-ipc::supervisor` (Unix) | `ProcessBackendFactory`: starts, watches and restarts the hosts |
| host | `crates/whinchat-host` | the executable: builds the factory of one backend, creates the instance of one profile, calls `serve` |

```
interface process                              host process (one per account)
+-----------------------------+                +-----------------------------+
| ProcessBackendFactory       |  socket pair   | whinchat-host --backend corp|
|  supervisor task ---------- spawn/watch ---> |   --profile acc --fd 3      |
|  RemoteBackend  <======= frames (postcard) ==> serve(Arc<dyn Backend>)     |
+-----------------------------+                |   CorpBackend / TalkBackend |
                                               +-----------------------------+
```

## Starting a host

```
whinchat-host --backend <id> --profile <name> --fd <n> [--secret-fd <n>] [--data-dir <path>] [--option k=v]...
whinchat-host --backend <id> --list-profiles
whinchat-host --backend <id> --profile <name> --remove-profile [--secret-fd <n>]
```

- `--backend` is looked up in the registry function `registry` in
  `crates/whinchat-host/src/main.rs`: one line per backend (`corp`, `talk`, `matrix`,
  `telegram`).
- `--profile` names the instance's storage (stored sign-in, keyring entry, data
  directory). The host creates the instance of exactly this profile and reads
  no other. The name is limited to 64 characters of `A-Za-z0-9_-`.
- `--fd` is the inherited socket. The supervisor creates a `socketpair`, keeps
  one end and gives the other to the child; there is no socket path in the file
  system that another process could connect to. The host refuses descriptors
  below 3 and descriptors that are not sockets. This is the only `unsafe` code
  of the layer besides the one `pre_exec` call that clears close-on-exec on that
  descriptor in the child (`whinchat_ipc::fd`, `supervisor::spawn_child`; both
  carry a safety comment).
- `--secret-fd` is the second inherited socket, the channel to the secret broker
  (see "The secret broker" below). Only given when the factory has a secret
  store (`with_secret_store`); without it a backend keeps its secrets in memory.
- `--data-dir` moves the storage: the host starts itself again with
  `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_STATE_HOME`
  below that directory (created with mode 0700). The backends find their files
  through these variables, so no backend code needs to know about it.
- `--option k=v` hands the options of `BackendFactory::create_with` (server
  address, security policy flags) to `create_with`. They are not secret; they
  are visible in the process list.
- The one-shot forms serve `BackendFactory::profiles` and `remove_profile`
  without an account process running.

### The child's environment

The supervisor clears the environment and passes only: `XDG_*`, `HOME`, `LANG`,
`LC_ALL` and the proxy variables (`http_proxy`, `https_proxy`, `all_proxy`, `no_proxy`, either case).
Standard input and output are `/dev/null`. Standard error goes to a ring of the
last 200 lines (512 bytes each, longer lines are cut). The host itself writes
only fixed texts and error kinds, and its panic hook prints only the source
location. Lines that contain `token`, `secret`, `password`, `bearer`,
`authorization`, `cookie`, `eyj`, `refresh` or `key=` are replaced by a notice
before they enter the ring: a safety net, not the main defence. The child is its
own process group leader and is killed when the supervisor drops it
(`kill_on_drop`); it also ends by itself when the socket closes.

### Sandbox hook

`Sandbox::apply(&self, &mut tokio::process::Command)` runs just before the
spawn. The default is `HostSandbox`: in the child, between `fork` and `exec`, it
sets `PR_SET_PDEATHSIG(SIGKILL)` (and checks that the supervisor is still there)
and `RLIMIT_CORE=0`. `NoSandbox` does nothing (tests). The sandbox proper
(Landlock, seccomp, limits) is applied by `whinchat-host` to itself at the start of
`main`, because that works the same in a Flatpak and needs no helper; the report
travels in `Welcome`. `ProcessBackendFactory::with_allowed_rw(path)` passes
`--allow-rw <path>` to hosts (an extra read-write file or folder; see
`docs/sandbox.md`). The environment allow-list of the host also passes
`WHINCHAT_SANDBOX` (read only in developer builds).

## Wire format

One connection is a byte stream of frames:

```
u32 big-endian length (1 ..= 4 MiB) | postcard-encoded Frame
```

- The length is checked before anything is allocated, and the payload buffer
  grows only with the bytes that really arrive. A length of 0 or above 4 MiB
  (`MAX_FRAME_BYTES`) ends the connection.
- The codec is `postcard` (MIT or Apache-2.0): compact and deterministic. It is
  not self-describing, so every change of a wire type, including a type of
  `whinchat-protocol`, needs a new `WIRE_VERSION` (currently 8; version 8 added the calls (`Capabilities::call_audio`, `call_video`, `call_screen_share`, `call_group`, `call_reoffer` and `call_security`; the type `CallSecurity` and the call types of `whinchat_protocol::calls`; `Event::Call`; appended the requests `StartCall`, `AcceptCall`, `DeclineCall`, `Hangup`, `SendCallSignal` and `CallIceServers` and the responses `CallInfo` and `IceServers`), the field `hint` to `SignInPrompt` (Telegram's two-step password hint), the field `format` (`Option<Document>`, the formatted text, see `docs/formatting.md`) to `OutgoingMessage`, the request `EditMessageWith` (an edit that carries an `OutgoingMessage`), the conversation features (`Message` got `mentions_me`, `thread_root`, `poll` and `failed` (an own message whose queued send the service refused later); the types `Poll`, `PollOption` and `NewPoll`; the events `PinsChanged` and `PollChanged`; the requests `PinMessage`, `UnpinMessage`, `ListPinned` (answered like `Messages`), `CreatePoll`, `VotePoll`, `ClosePoll` and `SendInThread`), appended the requests `MarkUnread` and `SetMuted` (with the type `MuteSetting`), `SsoOptions`, `BeginSsoSignIn`, `ListSpaces`, `SpaceHierarchy` and `JoinSpaceRoom` and the responses `SsoOptions`, `Spaces` and `SpaceRooms`, the response `MembersCut` (a `ListMembers` answer cut to at most 20 000 people and one frame, or one the backend cut with `Backend::list_members_cut`; `RemoteBackend::list_members_cut` reports the cut), and the optional `voice` field (type `VoiceMeta`: length and waveform) to `AttachmentUpload` (always present in the frame, postcard is not self-describing); version 7 added the new capability fields `rich_text` (type `RichText`), `threads`, `polls`, `pins`, `mute_chats`, `mark_unread`, `voice_messages`, `spaces` and `sso_sign_in`; version 6 added `ListMembers`, `KeyBackupState`, `EnableKeyBackup` and `RestoreKeyBackup` with the responses `Members`, `KeyBackupState` and `RecoveryKey`; version 5 is the secret broker: the host has no session bus and gets a second inherited descriptor, `--secret-fd`, with a protocol of its own, below; the frames themselves are unchanged. Version 4 added the stepwise sign-in `ContinueSignIn`, answered with `SignInPrompt` or `Account`; version 3 added password sign-in and the emoji verification: the requests `SignInWithPassword`, `StartVerification`, `AcceptVerification`, `VerificationEmojis`, `ConfirmVerification` and `CancelVerification`, the response `VerificationEmojis` and `Event::Verification`). The handshake
  refuses a peer with another version instead of misreading it.
- Decoders are total: hostile input gives a `WireError`, never a panic, and
  memory is bounded by the frame limit (a claimed list length is not trusted:
  `serde` caps what it reserves in advance). The worst case is a frame of 4 MiB
  that decodes into many small items; the decoded form is a small multiple of
  the frame (an empty `Message` is about 20 bytes on the wire and a few hundred
  in memory). Chunk frames must hold at most 1000 items and attachment chunks
  at most 64 KiB, or they are malformed. Lists **inside** items are bounded as well:
  the elements of all nested lists of one frame (attachment names, reactions and
  mentions of the messages, the top-level lists of an answer, the emoji of a
  verification, the mentions and options of a request) are at most 20 000 together
  (`MAX_NESTED_ITEMS`, checked in `Frame::check` from lengths only). Without it a
  decoded element can take 24 times its wire size (an empty `String` is one byte there
  and 24 in memory), so a 4 MiB frame of empty strings became about 100 MiB; now the
  extra memory of a frame is a few MiB. What remains: a frame's own bytes count 1:1 (text
  is text), so an event stream with its full credit window (256 frames, 256 more queued)
  can still hold about 1 GiB of real text from a hostile host. A byte budget per stream
  needs a wire change and is not done.
- Entry points for the fuzzer: `wire::decode_frame` (length prefix and payload
  from a slice) and `wire::decode_message` (payload only). Both carry a `FUZZ:`
  note in their documentation.

### Frames

| Frame | From | Meaning |
|---|---|---|
| `Hello { wire_version, backend, profile, account }` | client | first frame |
| `Welcome::Accepted { .., capabilities, data_sheet, sandbox }` / `Rejected { reason }` | server | answer; the snapshot serves the synchronous trait methods |
| `Request { id, request }` | client | one call; `Request` has one variant per method of `Backend` and `BackendFactory` |
| `Response { id, response }` | server | the final answer of a call (`Response::Err` carries the backend's `Error` with its kind) |
| `Data { id, data }` | server | a chunk of a list, a chunk of an attachment or an event |
| `StreamEnd { id, error }` | server | end of a stream (events, download) |
| `Cancel { id }` | client | the client no longer wants the answer |
| `Credit { id, items }` | client | flow control of a stream |
| `Ping` | client | heartbeat (a `Ping` from the host is a protocol violation: answering it would let a hostile host grow the client's write queue) |
| `Pong` | server | answer to `Ping` |
| `Shutdown` | both | clean end |

The optional P5 methods (attachments, message actions, calendar) are plain
requests; a backend that does not offer them answers with
`ErrorKind::Unsupported` from the trait's default, and that error crosses the
wire unchanged. Factory requests (`FactoryId`, `FactoryCreate`,
`FactoryRemoveProfile`, `FactoryProfiles`) only ever concern the profile the
process serves.

### Multiplexing and cancellation

Requests carry a 64-bit id chosen by the client; many are in flight over one
connection (at most 128 on the client, 256 on the server). The server runs each
request as its own task. If the future of a call is dropped on the client, the
client sends `Cancel` and the server aborts the task, which drops the backend's
future. A call that finishes before its `Cancel` arrives is harmless.

### Lists in chunks

`conversations`, `messages`, `list_events` and `search_people` do not travel as
one value. The server sends `Data` frames of at most 100 items (and well below
the frame limit, by encoded size), then `Response::Done { total }`. An item
that does not fit into a frame on its own (more than 4 MiB, or more than
`MAX_NESTED_ITEMS` nested elements) does not cost the rest of the list: a
message goes as a stand-in (same id, conversation, sender, time, `from_me` and
thread, the text `[Message too large to show]`, nothing else) and a conversation
without its preview and with its title cut to 1 KiB, so the count stays (a
shorter answer would look like the start of the history). A person or a
calendar event, or a stand-in that is still too large, is left out. `total`
counts what was sent. A message event too large for a frame goes as the same
stand-in; any other such event becomes a `Resync`. The client
rejects more items than it asked for (capped at 100 000). The trait still
returns a `Vec`; `RemoteBackend` has the chunk-aware helpers
`conversations_chunked` and `messages_chunked`, which return a `Stream` of
chunks so that the interface can show the first chunk before the rest has
arrived. Dropping the stream cancels the call.

### Attachments

`fetch_attachment` and `fetch_thumbnail` answer `Response::StreamOpen`, then
send `Data::Attachment` chunks (at most 64 KiB, as the trait promises) and
`StreamEnd`. They are credit-controlled: the server may have 16 chunks (1 MiB)
in flight and takes credit before it reads the next chunk from the backend. A
limit error (`InvalidInput`) arrives as `Response::Err` before the first byte or
as `StreamEnd { error }`. Uploads travel as `AttachmentUpload` as the trait
defines them: a path inside a folder the host may read, or at most 1 MiB inline.

### Events and flow control

`events(account)` answers `StreamOpen`, then pushes `Data::Event`. The client
grants credit (`Credit`) as the interface consumes events; the server may have
256 event frames in flight. Without credit, events wait in a bounded queue
(1024) on the server:

- When the queue is full, the oldest traffic record or typing event makes room.
  Nothing else is dropped.
- When it is full of messages and other state changes, the server stops reading
  the backend's stream (back pressure).
- If the consumer stays stalled for 30 s, the server discards the queue and
  sends one `Resync { dropped }` instead. The client turns it into
  `Connection(Reconnecting)` followed by `Connection(Connected)`, the same
  signal as after a reconnect: the interface fetches its state again. A message
  is thus never lost silently.

### One process, one account

The handshake names the backend id and the profile; the server refuses a client
that names others. The account is bound by `Hello::account` or, when the client
does not know it yet, to the first account the backend reports (`accounts`,
`complete_sign_in`). The server then answers every call that names another
account with `ErrorKind::NotFound` before it reaches the backend. A completed
`sign_out` of the bound account frees the binding (so a profile can be signed in
as someone else).

## Client and restart

`RemoteBackend::new(opts, link, keepalive)` takes its connections from a `Link`.
A supervisor is a `Link` that hands over the stream of the newest process;
`RemoteBackend::connect(stream, opts)` is the one-stream variant for tests.

- A call waits up to 5 s (`call_wait`) for a connection while the process is
  (re)starting, then fails with `ErrorKind::Network` (retryable).
- When the connection breaks, calls in flight fail with `ErrorKind::Network`
  ("the backend process stopped or restarted; try again"), which
  `Error::is_retryable` reports.
- Every `events` stream survives the restart: the client emits
  `Event::Connection(Reconnecting)`, waits for the next connection and opens the
  stream again on the new process, on the same `Stream` object the interface
  holds. The new backend emits its own `Connected`.
- `set_privacy` and `set_security_policy` are remembered per account and sent to
  the new process before it serves any other call, so a restart never runs with
  weaker settings than the person chose. (Presence is the service's state and is
  not replayed; the interface sets it again when it sees the reconnect.)
- The synchronous methods `id`, `capabilities`, `data_sheet` answer from the
  handshake snapshot (nothing before the first connection);
  `refresh_static` (the trait's `refresh_capabilities`) fetches them again. The
  GUI calls it before it reads the capabilities of a fresh instance, after
  every `Connected` event and after every `set_privacy`.

## Supervisor

`ProcessBackendFactory::new(id, host_exe)` implements `BackendFactory`.
`create(profile)` returns a `RemoteBackend` at once and a supervisor task starts
the host behind it. A second instance of the same profile stops the first
before it starts, so two processes never share a profile. Dropping the
`RemoteBackend` sends the host a `Shutdown` and ends its supervisor (state
`Stopped`). `profiles()` and `remove_profile()` run the one-shot forms of the
host (`remove_profile` first stops the profile's process).

### Shape of the state API

The existing `BackendFactory` trait stays as it is. The states come through a
second trait, `ProcessControl`, which `ProcessBackendFactory` implements: an
interface that owns the factory as `Arc<ProcessBackendFactory>` can call
`process_state(profile) -> watch::Receiver<ProcessState>`, `restart`, `stop`,
`process_id` and `recent_log`; code that only has `dyn BackendFactory` does not
need any of it.

### State machine

```
            create                  Welcome ok
  (none) ----------> Starting ------------------> Running
                       ^  |                          |
          restart now  |  | spawn fails,             | child exits, heartbeat
          (ProcessControl::restart)   start timeout  | lost (3 missed pings),
                       |  v                          v protocol error
                   Restarting{attempt, next_in} <----+
                       |
                       | more than 8 restarts in 10 min, or handshake refused
                       v
                    Failed{reason} --restart--> Starting
  any state --stop / backend dropped--> Stopped
```

- Backoff: 1 s, 2 s, 4 s ... capped at 60 s. A run of at least 5 minutes resets
  attempt count, backoff and restart history.
- More than `max_restarts` (8) deaths within `restart_window` (10 min) end in
  `Failed`; a refused handshake (version, backend or profile mismatch) fails at
  once because starting the same program again cannot help. In `Failed`, calls
  fail with a retryable error; `ProcessControl::restart` tries again.
- The heartbeat is a ping every 5 s; if nothing at all arrives from the host for
  3 intervals, the connection is dead, the supervisor kills the process
  (`SIGKILL`) and restarts it. A host that does not connect within 30 s is
  killed as well.
- All times are in `SupervisorConfig`; the tests use milliseconds.

## The interface

`whinchat-gui` builds one `ProcessBackendFactory` per backend id from one table
(`BACKENDS` in `crates/whinchat-gui/src/main.rs`: `corp`, `talk`, `matrix`, `telegram`, `teamserver`; a further backend is one
more entry there and one in the host's `registry`) and gives them to the core as
ordinary `BackendFactory` values, plus a `ProcessControl` per backend for the
states. The interface process creates no backend of its own: it holds no token, no
refresh token and opens no keyring. Everything that touches a credential runs in the host.

- **Finding the host.** `whinchat-host` next to the running executable
  (`std::env::current_exe()` directory), never through `PATH`. Debug builds also take
  an absolute `WHINCHAT_HOST` when there is none beside the executable. A missing host
  shows as a service error and a message on standard error; no account starts.
  Installation puts it next to `whinchat` (`scripts/dev.sh install`, the Arch package,
  the Flatpak: `/usr/bin` and `/app/bin`).
- **Debugging.** `--in-process` (or `WHINCHAT_IN_PROCESS=1`) keeps the backends in the
  interface process, as before the isolation. It exists in debug builds with the cargo feature `in-process` only
  (`cargo run -p whinchat-gui --features in-process`); a release build links no backend
  crate at all (the interface takes the staging folders from `whinchat_protocol::paths`
  and its log scrubber from `whinchat-redact`) and cannot create a backend in its own
  process. `--demo` uses synthetic backends inside the process.
- **Sign-in.** The host performs it. Nothing new is needed on the wire: the existing
  calls carry the flows. `begin_sign_in` returns a `SignInPrompt`: for the device-code
  flow the address and the user code to show (the host waits in `complete_sign_in`
  until the person is done); for the browser flow the address of the login page and
  `needs_response`. The interface opens that address in its sign-in window (Qt WebEngine
  without storage, so no cookie or token stays on disk) and, when the page ends on the
  return address, hands that address to `complete_sign_in(prompt, Some(address))`. The
  host keeps the secrets of the exchange (the PKCE verifier), exchanges the one-time
  code from the address for tokens and stores them in its own keyring entry. The
  interface sees the login page and the one-time return address, which a person could
  also paste; it never sees a token. A prompt for a window of the interface is thus a
  `SignInPrompt` the host returns and an address the interface returns; no frame was
  added for it.
- **Supervision.** The core follows `process_state(profile)` of each account's process
  and shows it (`docs/gui-contract.md`, "Background processes"): `AccountsModel` roles
  `processState`, `processText`, `processTip`, `processRestarts`, a mark on the
  conversations of the account, a composer that waits with a hint, a "Restart" button
  after `Failed`. `Hello` does not carry the sandbox state yet; the role
  `sandboxSummary` stays empty until the sandbox stage fills it.
- **After a restart.** `RemoteBackend` reopens the event stream on the new process and
  signals `Reconnecting`, then `Connected`. The core treats that as a resync: it fetches
  the conversation list and the open histories again. Unread counters then are the
  backend's, and history is merged by message id, so nothing is shown twice. Messages
  that arrived while the process was down are in the backend's history, not in the
  event stream, which is why the histories are fetched again.
- **Lists.** The core reads `conversations` and `messages` through
  `Backend::conversations_stream` and `messages_stream` (default methods of the trait
  that deliver one chunk; `RemoteBackend` delivers the wire's chunks). The newest page of
  messages (50) is shown as soon as it arrives. Scrolling up asks for the held messages
  plus 100 more (`loadOlder`); the unknown messages of the first chunk are shown at once,
  and the whole window is merged when it is complete. The window is the newest N
  messages, so one step transfers N messages again; at the usual depth of a few hundred
  that is small. A backend that caps the window (a server-side limit) ends the scroll
  at its cap.
- **Sign-out and delete all local data.** Both end the account's process and remove
  its profile through the host's one-shot `--remove-profile` (`BackendFactory::remove_profile`
  stops the process first). In process mode the interface knows no paths inside a
  backend's profile and removes none; the host removes what it stored (keyring entry,
  profile folder or file).

## The secret broker

A backend keeps its tokens and passwords in the system keyring. The host's
sandbox allows no connection to the session bus (`docs/sandbox.md`), because the
Secret Service does not know which account asks: through the bus a compromised host
would read every secret of the user's keyring, and call every other service on
the bus. So the host asks the interface, which holds the keyring, over a second
socket pair (`--secret-fd`) next to the main connection. A channel of its own,
not frames on the main connection, because a backend reads its secrets while it
is created (before the main connection is served) and from synchronous code.

- Backends use the `SecretStore` of `whinchat_protocol::secrets` (installed once per
  process, `secrets::install`) and never the keyring crate: the direct keyring
  (`whinchat-keyring`, `DirectStore`) in the interface, the command line, the
  `in-process` debug mode and tests; `whinchat_ipc::secrets::BrokerClient` in
  `whinchat-host`. The host does not link the Secret Service client any more. The
  names of the keyring entries are unchanged (service `whinchat`; `talk:<profile>`,
  `matrix:<profile>`, `telegram:<profile>`, `teamserver:<profile>`, `teams-tokens[:<profile>]`), so what is
  stored keeps working.
- Protocol: `u32` big-endian length (1 ..= 64 KiB + 1 KiB, `MAX_SECRET_FRAME`) and a
  `postcard` value; `SecretRequest` (`Status`, `Get`, `Set`, `Delete`) from the host,
  `SecretReply` (`Available`, `Value`, `Done`, `Err`) back. One request in flight; the
  host waits up to 120 s (the keyring may ask the person to unlock it). A channel
  that fails or times out stays closed (a late answer would be taken for the next
  one): later calls fail with `Unavailable` and the backend keeps the secret in memory.
- The interface serves the channel with `secrets::Broker` on a thread of its own, for
  one account: the namespace is made from the backend id and the profile that the
  supervisor started the host with, never from anything the host sends. A host may use
  only its own key (`Namespace::allows`); the one exception is the read-only
  `telegram-api` (the application's own key pair) for the Telegram host. A key outside
  the namespace, a key that is not well formed (plain characters, at most 128 bytes) or a
  value above 64 KiB gets an error answer (`Denied`, `TooLarge`) and one log line per
  host, without the key or any value. A frame above the limit or a request that does not
  decode closes the channel. The rate is limited to 100 requests at once and 50 a second
  (`RateLimited`). Values are `SecretValue`: `Debug` prints nothing, and the memory is
  overwritten on drop (and the frame buffers on both sides).
- Fuzz entry points: `secrets::decode_request` and `decode_reply` (target `secret_frame`).
- The one-shot `--remove-profile` gets the channel as well (removing a profile deletes
  its keyring entry); `--list-profiles` does not.
- Flatpak: the interface (which has the Secret Service permission of the package) answers
  for the hosts, so the corporate host's sealed-file store with the Secret portal
  (`portal_secret`, which needs the bus) applies only where a program has the bus itself
  (the command line, the `in-process` mode); a host keeps its tokens in the keyring.

## Threat model

The host process is the untrusted side: it holds the tokens (keyring entries,
refresh tokens), speaks to the service, and parses content from it. The
interface process holds none of this. The layer is built so that a compromised
or crashing host cannot do more than its own account can:

- What flows over the wire: the requests of the `Backend` trait with their
  arguments (message text, file bytes, settings) one way; results, events and
  attachment bytes the other way. No token, password or key is part of any
  message type, and the trait says errors never contain credentials. The
  interface holds nothing the host would need to ask for.
- The interface never answers a `Ping` of the host (the host has no reason to send one)
  and checks what the decoder process answers against the limits it promises (PNG
  header and size, string lengths, file name) before it uses it.
- The interface decodes everything the host sends with total decoders and
  limits (frame size, items per chunk, items per list, credit): a host that
  sends garbage, too much data, or data without credit loses its connection or
  stream, and the interface does not crash or grow without bound.
- One process, one account, one profile: the wire refuses calls for another
  account, and the host creates only its own profile. This is a rule of the
  protocol; the sandbox (`docs/sandbox.md`: Landlock to the profile's folders,
  seccomp) is what makes it hold against a hostile host. The interface can read
  what the host applied (`SandboxReport` in `Welcome`).
- The socket is an inherited descriptor, not a path, so no other process can
  connect to it. The environment, standard streams and log of the host are
  restricted as above.
- A hostile interface (a compromised GUI) can ask a host anything the trait
  allows for its account, but gets no tokens either; the host rejects other
  accounts, other profiles, malformed and oversized frames.
- Not covered: denial of service by a host that answers slowly (calls wait for
  it, the heartbeat catches a host that does not answer at all), what the sandbox
  does not cover (any host on the allowed ports; see `docs/sandbox.md`). The host
  has no session bus and reaches the keyring only through the secret broker, for
  its own account's keys.

## Measured values

Measured with `cargo test --release` on a 16-core desktop machine (Linux,
tmpfs for the test directories), other work running in parallel; read them as
orders of magnitude. The loopback numbers use `UnixStream::pair()` in one
process; `RemoteBackend` and `serve` run on different tasks.

| Value | Result |
|---|---|
| ping round trip (loopback) | median 9 us, p99 13 us |
| small call (`presence`) round trip | median 10 us, p99 14 us |
| list of 5000 messages (345 KiB of text) in chunks of 100 | first chunk after 1.2 ms, all 50 chunks after 4.6 ms (about 1.1 million messages/s); as one `Vec` through the trait method 2.7 ms |
| start of the test host (`ipc-fake-host`): spawn to first response | median 0.54 ms, max 1.7 ms; RSS 3.6 MiB |
| start of `whinchat-host --backend corp`: spawn to first response (signed out) | median 1.5 ms, max 1.7 ms; RSS 10 MiB |
| start of `whinchat-host --backend talk`: spawn to first response (signed out) | median 6.9 ms, max 10.8 ms; RSS 16 MiB |
| GUI hub over the real process path (`ipc-fake-host`, 5000-message conversation) | sign-in to first conversations 6.6 ms; opening the conversation to the first 50 rows 6.2 ms; first older chunk 5.3 ms; all 5000 rows after 50 `loadOlder` steps 0.48 s |

Notes: the first chunk of a list is measured from the call, so it includes the
time the (fake) backend needs to build the whole `Vec`: the trait returns a
`Vec`, so the host can start sending only when the backend is done. Chunking
helps the transfer and the rendering side (the interface shows the first 100
items while 4900 more are still being decoded), not the backend. RSS is read
from `/proc/<pid>/status` right after the first response, with the process
idle and nobody signed in; it grows with the account's caches. Each start
number is the median of 10 starts.

Reproduce with:

```
cargo test -p whinchat-ipc --release --test bench -- --ignored --nocapture
cargo test -p whinchat-host --release --test host -- --ignored --nocapture
```

## State inside the corp host

The host serves one account, but the corp backend can also run several
accounts in one process (the interface process before this layer, tests). So
the crate keeps no state that mixes accounts:

- Everything that used to be a process-wide global belongs to a backend
  instance (`crates/whinchat-backend-corp/src/instance.rs`): the UI language
  (`CorpBackend::set_language`), the organization policy snapshot (read on
  first use, again only on `CorpBackend::reload_policy`), the guard with its
  policy, privacy settings, traffic log, connection and request counters and
  connection watcher, the shared HTTP clients, the credential store handle
  (keyring-core's process-wide default store is never set), the portal
  secret, the token and name caches, the unread tracker, the link patterns.
- Instance values are owned by the instance (`Arc`) and dropped with it.
  Nothing is leaked (`Box::leak` and `set_var` are refused by a test).
- A `static` outside `Scoped` is allowed only if it is immutable data from
  constants, the instance machinery, test-only code or a developer aid. The
  list with the reasons is `crates/whinchat-backend-corp/static_allowlist.txt`;
  `static_state_tests.rs` fails for any other, and for a stale entry.
- The account's folder is exactly its own folder: `profiles/<name>` for the
  corporate backend, `<backend>/<name>` for Talk, Matrix and Telegram
  (`docs/data-layout.md`); a host with `--profile name` never lists or opens
  another one, also not of the same backend. Only the corporate backend has a
  first account (empty profile), which keeps its files in the base folder next to
  the folders of everything else: a sandbox must grant its files, not that folder.
  Before a host of Talk, Matrix or Telegram starts, the supervisor makes sure that
  the folders of an older version are moved (`whinchat_protocol::layout::ensure`);
  a failed move is an error of the backend and leaves the old data untouched.
- Environment variables that stay read at call time are device settings, the
  same for every account (`XDG_*`, `HOME`, `FLATPAK_ID`, `WHINCHAT_NO_KEYRING`,
  the `dev-hooks` and mock-service variables). The profile
  (`WHINCHAT_PROFILE`) is read once, when the default instance is made.

Measured (release build of `whinchat-host --backend corp`, signed out, idle,
RSS of 10 starts, median): 5.1 MiB after, 5.3 to 5.9 MiB before (the spread
between runs is as large as the difference: one account has no leak to lose).
What the leak cost is per instance: creating 3000 instances that each use the
guard and the unread tracker grew the process by 110 MiB before (about 37 KiB
for each instance) and by 0.3 MiB after.

## Conversation pages over the wire

Two requests and one response follow the call variants (appended at the end of the enums, version
8 as above, with the capability fields `conversation_paging` and `conversation_search` appended at
the end of `Capabilities`): `ConversationsPage { account, cursor, limit }` is answered with
`ConversationPage(ConversationPage { conversations, next })`, `SearchConversations { account,
query, limit }` as a chunked list of `Data::Conversations` like `SearchPeople`. The server cuts
`limit` to `MAX_PAGE` (200) and `Frame::check` refuses a page with more. The cursor is opaque to
the client: it hands back the `next` of the page before; a backend refuses one longer than 512
bytes or one it did not write (`InvalidInput`). A backend without the capabilities answers
`Unsupported`. See `docs/conversations.md`.

## Calls over the wire and the media pipe

Calls add six requests, two responses and one event to the wire (appended at the end of the
enums, version 8 as above): `StartCall { account, conversation, kind }` is answered with
`CallInfo`, `AcceptCall`, `DeclineCall`, `Hangup` and `SendCallSignal { account, call, peer,
signal }` with `Ok` (an empty `peer` is the one other side of a 1:1 call), `CallIceServers` with
`IceServers`. Everything the other side does arrives as `Event::Call(CallEvent)` (the variants
`MediaServer { call }` and `Notice(CallNotice)` come last. `MediaServer` says that the call's media goes through a media
server: one session for the call's own media, one more for every participant announced by
`PeerJoined`; the `peer` of a `CallEvent::Signal` and of `SendCallSignal` names that
participant's session, an empty one is the call's own. `Notice` is a hint about a call on a service
where the program cannot take part, with no call id, bounded like the other call texts). A backend
that does not offer calls answers `Unsupported`. Both are variants inside an event, so the number of
`Event` variants and `WIRE_VERSION` (8) do not change. `Frame::check` bounds the strings of a call
(identifiers and names 512 bytes, a signal 64 KiB, at most 8 ICE servers with 8 addresses each)
and counts the lists inside for `MAX_NESTED_ITEMS`; `IceServer`'s `Debug` never prints a credential.

The media process (`whinchat-media`) has a pipe of its own, between the interface and a process
without files or network. It is not the backend wire: the frame is a `u32` big-endian length
(1 ..= `MAX_FRAME_BYTES`, the largest 1080p I420 frame plus 64 KiB), then a postcard
`Command` (to the process) or `Event` (from it); the process says `Ready { protocol, sandbox }`
first (protocol 2). Every message has a `validate()` that checks shapes and limits, a
message with trailing bytes is refused, and the SDP and candidate strings of the peer are
re-parsed and re-written by a validator before an engine sees them. The full list of messages
and the reasoning are in `docs/calls-architecture.md`; the fuzz targets are `media_ipc` and
`media_sdp`.

## Tests

- `crates/whinchat-ipc/tests/wire.rs`: every `Frame`, `Request`, `Response`,
  `Data` and `Event` variant round-trips (the lists are checked against
  exhaustive matches, so a new variant does not compile until it is listed);
  truncated, bit-flipped and random input never panics; frame limits.
- `crates/whinchat-ipc/tests/loopback.rs`: `serve` with a fake backend against
  `RemoteBackend` over a socket pair: every trait method, optional methods as
  `Unsupported`, 100 calls on one connection, cancellation, chunked lists,
  attachment credit, a slow consumer (traffic dropped, messages never), resync,
  version/backend/profile mismatch, oversized and garbage frames, wrong
  account, factory requests, clean shutdown, restart with event resumption and
  settings replay, heartbeat death.
- `crates/whinchat-ipc/tests/supervisor.rs`: a real child process
  (`ipc-fake-host`) that crashes and freezes on command: start, restart with
  doubling backoff, stable-run reset, `Failed` and `restart`, watchdog kill,
  log ring without secrets, environment allowlist, process group, replacement.
- `crates/whinchat-host/tests/host.rs`: the real `whinchat-host` runs `corp` and
  `talk` in their own process with isolated storage; `--data-dir`; bad
  arguments.
- `crates/whinchat-gui/src/core/tests/process.rs`: the core of the interface with
  `ProcessBackendFactory` and `ipc-fake-host` (built by the test when it is missing): a
  crash shows `Restarting`, recovers, events resume, no message twice, unread counters
  stay the backend's; `Failed` and the restart; sign-in through the wire (device code and
  browser); sign-out and delete-all stop the process and have the host remove the
  profile; 5000 messages in chunks. The fake accepts magic message texts (`crash`,
  `peer:<conversation>:<text>`); `FAKE_LIST_SIZE` sets its list sizes.
