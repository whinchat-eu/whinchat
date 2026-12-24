# Threat model

What Whinchat 0.1.0-alpha.1 protects, against whom, and where it stops. It is an alpha, a
spare-time project and **not externally audited**. Report problems as described in
`SECURITY.md`. When a statement here stops being true, fix this page in the same change.

## Parts

- **Interface** (`whinchat`): the window, the core, the keyring access, the message cache,
  drafts, settings, link previews. Not sandboxed.
- **Backend hosts** (`whinchat-host`): one process per account, which talks to the service.
  Landlock and seccomp (`docs/sandbox.md`); it gets its own secrets from the interface through a
  broker and has no session bus (`docs/ipc.md`).
- **Decoder** (`whinchat-decoder`): parses images, voice messages and link-preview pages. No
  network, no files.
- **Media** (`whinchat-media`): call audio and video. **Plugin host** (`whinchat-plugin-host`):
  experimental.

## Assets

- Credentials: passwords (only while signing in), access and refresh tokens, the keys of the
  message cache, the drafts, the Matrix store and TDLib's database. They live in the system
  keyring.
- Content: messages, files, voice messages, contacts, call audio and video.
- Metadata: who talks to whom and when, presence, read state, the IP address.
- Data at rest: cache, drafts, scheduled messages, contacts, OpenPGP and MLS keys, the stores
  of the backends.
- The integrity of the program's processes: foreign content must not run code.

## Attackers

### A malicious or compromised server

The homeserver, Nextcloud, Mattermost, Microsoft or Telegram.

Protected:
- Everything a server sends is parsed in the account's sandboxed host; pictures, voice and
  preview pages in the decoder. Received HTML goes through an allowlist sanitizer
  (`docs/formatting.md`): no script, no style, no image, no remote resource.
- Pictures of other hosts are not loaded; link previews are fetched only on a click
  (`docs/link-previews.md`).
- Certificate and host name checks cannot be switched off (`docs/tls.md`).
- End-to-end encrypted conversations (Matrix rooms with encryption, MLS, OpenPGP; all
  experimental) hide the text from the server.

Not protected:
- Content of conversations that are not end-to-end encrypted (Talk, Mattermost, Teams, Telegram
  cloud chats, unencrypted Matrix rooms) and all metadata.
- Calls: encrypted to the server or the other end (DTLS-SRTP), not end to end. The server hands
  out the TURN servers.
- Matrix: the PBKDF2 round count of a key backup passphrase comes from the server without an
  upper bound; a hostile homeserver can make a restore very slow.
- A server can lie about everything it reports (names, read state, presence).
- What a server learns about the program: Matrix, Talk and Mattermost get `User-Agent: Whinchat`
  (the name, no version), Telegram gets `application_version` with major and minor only (`0.1`,
  TDLib needs one). Teams gets the identity of the Teams web client (`backend-corp`), not
  Whinchat's. The helpers name only themselves (`whinchat-update-check`, `whinchat-keys`,
  `whinchat-plugin`, `whinchat-model-download`, `whinchat-summary`, `Whinchat-CrashReport`), link
  previews send a generic `Mozilla/5.0 (compatible; LinkPreview)`. WebSocket handshakes
  (Mattermost, Talk's signalling server) send no `User-Agent`. The TLS handshake still shows a
  rustls client.
- MLS: when both sides invite at once, a server can make its own invitation count; the chat then
  shows a changed key and waits for the person (`docs/mls.md`, "Crossed invitations").

### A malicious contact

Sends hostile messages, files, links or call offers.

Protected:
- Hostile files and pages are handled in the decoder, with size, time and memory limits.
- Links: tracking parameters are removed; a preview needs a click, and then only public `https`
  hosts are fetched, every address checked (`docs/link-previews.md`).
- File names are cleaned before they touch the disk.
- A picture address in a message is never loaded, and foreign text outside the message body
  (reactions, pins, names) is shown as plain text, never as Qt rich text, so a message cannot
  make the program contact a host without a click.
- "Hide my IP address" makes calls relayed only (TURN).

Not protected:
- A click on a link or a preview tells the linked server your IP address (or your proxy's).
- A direct call shows your IP address to the other side unless "Hide my IP address" is on.
- Deception: a message can look like anything.

### A network attacker

On the path between Whinchat and a server.

Protected:
- TLS 1.2 or newer, certificates checked against the system's roots, no bypass switch. A
  hybrid post-quantum key exchange is preferred and a policy can require it. Plain `http` is
  refused unless a policy allows it.

Not protected:
- Traffic analysis: host names (DNS, TLS SNI), timing and sizes.
- Any certificate authority the system trusts can intercept, including a company's TLS
  inspection proxy. No pinning. The Teams backend reports the handshake it saw, but does not
  compare the certificate's issuer with the expected one, so it cannot name an interception
  (`backend-corp/src/security.rs`, K-02).
- Telegram start: the proxy of the network settings is handed to TDLib after TDLib answered
  its parameters. In that moment TDLib may connect directly, or through a proxy it stored
  earlier. `require_proxy` cannot close that gap (`docs/telegram.md`, "Proxy").

### A compromised backend host

An exploit in one account's protocol code.

Protected (`docs/sandbox.md`):
- Files: read-write only in that account's folders; read-only system files.
- TCP: `connect` only to the allowed ports (443, 53, the server's port, the proxy's port).
- Secrets: only its own keyring entry, through the broker, rate limited; no session bus, no
  other account, no other keyring entry.
- Seccomp allowlist; no `ptrace`, no `bind`, `PR_SET_DUMPABLE=0`.

Not protected:
- Any host on an allowed port: the data sheet's host list is enforced inside the same process,
  which a compromised host can skip. It can send the account's tokens and messages to its own
  HTTPS server.
- UDP is not restricted (the resolver needs it): datagrams to any address and port.
- Landlock below ABI 4 has no port rules at all; below ABI 6 no signal and abstract socket
  scope; below ABI 9 unix socket paths are not restricted (seccomp refuses `socket(AF_UNIX)`
  instead). The sandbox report says what the kernel gave.
- `stat`, `access` and `readlink` are not covered by Landlock: the host can learn whether a path
  exists and where a link points. `/etc/machine-id` is readable: a stable identifier of the
  computer it could send.

### Another program of the same user

Not protected. A program that runs as you can read the unlocked keyring through the Secret
Service, read and change your files, and inspect the interface process (it is not sandboxed).
The app lock and the panic lock are barriers for a person at the screen, not for code.

### Another user of the same computer

Protected: files and folders are private (0600, 0700).

Not protected:
- Single sign-on: the return address holds a 128-bit nonce, and the system opener gets it on
  its command line. Without `hidepid` on `/proc`, another user can read it and complete the
  sign-in with an account of their own first (login CSRF). Not in the Flatpak, which opens the
  address over D-Bus (`docs/enterprise.md`).
- Appending to a private file checks for a link and opens in two steps, without `O_NOFOLLOW`
  (`gui/src/core/fsutil.rs`, K-11). A race needs write access to the folder, which only the owner
  has unless its mode was changed.

### A stolen disk or a copy of the files

Protected:
- Message cache, drafts, scheduled messages, contacts, the quick-access lists (reply later,
  bookmarks, snippets in `quick.bin`) and the OpenPGP key list are sealed
  (XChaCha20-Poly1305) with keys from the keyring; tokens are in the keyring; the Matrix store and
  TDLib's database are encrypted with keys from the keyring (`docs/cache.md`,
  `docs/data-layout.md`).
- An older copy of the cache or of `drafts.bin` is detected through a counter in the keyring and
  not used.

Not protected:
- The keyring itself: whoever has the keyring and the disk (a login keyring unlocked by the same
  password, for example) has everything. Someone who can write the keyring can reset the rollback
  counter.
- Records written after the cache's last checkpoint (up to 256 records or about 60 seconds) can be
  cut off without notice.
- Plain files: settings, the account list (server addresses), the connection log (host names,
  24 hours), the seen marks of mentions.
- Swap, hibernation images and core dumps of the interface can hold plain text.

## Memory

- The search index of the cache is plain text in memory while Whinchat runs; message text is in
  the window's models. No page is locked against swapping.
- Passwords and passphrases pass through Qt's `QString`, which cannot be wiped. On the Rust side a
  password is cleared when it is dropped, without the `zeroize` crate; a copy the allocator made
  while the buffer grew is not reached (`gui/src/core/mod.rs`, K-14).

## Data sheets and switches

Each backend's data sheet lists the hosts of every feature. Switching an optional feature off
hides it (the capabilities follow the switches) and the backend refuses its calls before any
request. The contract tests (`docs/backend-contract.md`) check this for every backend, and
`tools/net-capture.sh` records every connection of the integration tests and checks it against the
sheet.

- **Mattermost**, read receipts off: reading a channel sends nothing; the read state stays on this
  computer.
- "Mark all as read" (`docs/comfort.md`) makes the same read call for every conversation it
  reaches, also for those that were not opened; the switch of each account decides as above.
- **Matrix**, read receipts off: other people do not see what you have read. A **private** read
  receipt (`m.read.private`) and the `m.fully_read` marker still go to your own homeserver, which
  keeps your read position so that your devices stay in sync. This is deliberate; the account's
  data sheet says so on the read-receipts row.
- **Matrix**, presence off: every sync from then on asks the homeserver to keep you offline.
  Switching it off sends no request of its own, so the account stays "online" for others until
  the homeserver times that presence out.
- **Mattermost**, presence off: Whinchat neither asks nor sets the status, but the server probably
  marks the account online on its own when the WebSocket is active (not verified).
- **Telegram**, presence off: whether TDLib shows you online by itself is not verified.
- Typing indicators are sent by no backend.

## Supply chain

- Rust dependencies are checked with `cargo deny` and `cargo audit`; the exceptions are listed in
  `deny.toml` and `.cargo/audit.toml`.
- The Opus codec is `rusty-opus`: pure Rust, but a small project whose README makes claims that
  cannot be verified, with about 190 `unsafe` items in its SIMD kernels. It runs only in the
  sandboxed decoder and media processes, with an address-space limit, a timeout and a restart
  after a crash (`docs/media.md`).
- Telegram uses a TDLib you install yourself; it is loaded only from a file and folder that no
  other user can change (`docs/telegram.md`).

## Out of scope

Kernel bugs (including in Landlock and seccomp), a compromised system or root, the desktop
environment, hardware attacks, and the security of the services themselves.
