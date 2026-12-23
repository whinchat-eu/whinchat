# OpenPGP messages (experimental)

Whinchat can encrypt the text of a message with OpenPGP before it is sent, and read
OpenPGP messages that arrive, on top of **any** account (Teams, Nextcloud Talk, Matrix,
Telegram). The service carries ordinary text (an ASCII armor block); it never gets the
plaintext or a key. This is a stage-1 end-to-end layer that works the same everywhere,
independent of what the service itself offers.

**Status: experimental, off by default.** It has met throwaway keys, mock servers and a
scripted agent, and a real `gpg-agent` in the tests; it has not been reviewed by others.
The interface says so, and so should you when you rely on it.

## What it does

- **Encrypt.** In a conversation, the OpenPGP button next to the message field switches
  encryption on for that conversation (off for every conversation until then) and picks
  the recipients' keys. The message is encrypted to them **and to your own key** (so you can
  read it later), signed with your key unless you switch that off, and sent as armor. When
  anything fails (no key, expired or revoked key, a key change waiting, locked key, text over
  128 KiB), the message is **not sent** and the reason is shown; there is no fallback to
  plain text. Files are not encrypted by this feature: a conversation with encryption on
  refuses to send one.
- **Read.** A message that holds one OpenPGP block is detected and decrypted in the
  background when a secret key of yours can read it; the plaintext replaces the armor in the
  message view, with a line that says what is known (signed by a key you verified, signed by
  a key you have not verified, not signed, signature bad / expired key / revoked key / unknown
  key / weak algorithm). A message for a key you do not have, a damaged one and one with
  several blocks are shown as such, never as armor noise. Text beside the block is shown and
  flagged as **not encrypted**.
- **Keys.** Contacts' public keys come from a file (armored or binary), pasted text, the Web
  Key Directory of the address' domain, or a key server, the last two only when you press a
  button. Your own keys come from a secret key file (protected by its passphrase, stored
  encrypted) or stay in the GnuPG agent (a smartcard, a YubiKey or any key `gpg` manages);
  you then import only the public key.
- **Key change.** The first key seen for an e-mail address is pinned. A different key for the
  same address is stored as *waiting* and **blocks encrypting to that address** until you decide
  in a dialog that shows both fingerprints: keep the old key, use the new one, or accept both.
  A new key is never silently used. Expired and revoked keys are refused for encryption.
- **Shields.** The shield on a message is the reserved verification shield, shown **per
  message** and only when the message was signed with a key whose fingerprint you marked as
  verified ("I checked this fingerprint with the owner"). Everything else gets a plain line,
  and problems get a warning. The conversation-level hint ("the latest messages here were all
  encrypted") appears only when every recent message was read as encrypted; it says nothing
  about older messages.

## What is not protected

Be clear about this before relying on it:

- **Metadata.** The service sees who writes to whom, when, how often, how long a message is
  and in which conversation. OpenPGP hides none of it. The recipients' key IDs may be visible
  in the message (the library writes them; hidden recipients are not used).
- **Where it ends.** Search in the cache and notifications work on what the service
  delivered, which is the armor; the plaintext is held in memory only and is not written to
  the cache, a draft or a log. The *draft* of a message you are typing is kept (sealed) as
  typed, as always.
- **Files and images** are not encrypted by this feature.
- **Timing and size.** Sizes are close to the plaintext size plus overhead; there is no
  padding.
- **Forward secrecy.** There is none. Whoever gets your secret key later can read every
  recorded message encrypted to it. Use a new key if one leaks.
- **Quantum safety.** The algorithms are the classic ones (Curve25519, RSA). The
  "require quantum-safe" setting of the program does not make OpenPGP messages quantum-safe.
- **The other side.** A contact who forwards, screenshots or loses their key defeats it.
- **Your computer.** Malware on this computer reads the plaintext and the keys.
- **A malicious service** can drop, reorder or replay messages; signatures show who wrote a
  message but not that none is missing.

## Design

`crates/whinchat-pgp` (library) does the OpenPGP work with [Sequoia](https://sequoia-pgp.org)
(`sequoia-openpgp`) and its pure-Rust crypto back end; there is no C library (no Nettle, no
OpenSSL). `crates/whinchat-gui/src/core/pgp/` is the glue in the interface process. The key
handling lives **only in the interface process**, never in a backend host: a backend is
handed armor text through `send_message` exactly like any other text and returns armor on
receive, and is unchanged. The decryption of an incoming message runs on a blocking worker of
the interface; there is no separate helper process in this stage (see limits).

| Piece | Where | What |
| --- | --- | --- |
| Detector | `armor.rs` | Finds `BEGIN PGP MESSAGE` blocks in chat text. Line based (no regular expression): at most 512 KiB of text looked at, 256 KiB per block, 4 blocks, at most 16 header lines. Tolerates `>` quoting, CRLF, wrapping at any width, zero-width and soft-hyphen characters, and a block flattened onto one line. Only the canonical re-wrapped armor is passed on. Never fetches anything. |
| Policy | `policy.rs` | The standard policy, and in addition no MD5, SHA-1 or RIPEMD-160 signatures, no 3DES/CAST5/IDEA/Blowfish, no unencrypted data, no RSA under 2048 bits, no DSA or ElGamal, no old-style encrypted packets without integrity protection. Only integrity-protected messages (MDC or AEAD) are read. |
| Engine | `engine.rs` | Encrypt (sign, then encrypt; SEIPDv1 for the widest compatibility; no compression), decrypt, verify. Reads the plaintext completely and checks its integrity before any of it is released; refuses plaintext over 128 KiB (which also bounds compression bombs); refuses nested compression, binary literal data and non-UTF-8. Failures are coarse on purpose (no "bad padding" versus "bad MDC" difference). |
| Key list | `keyring.rs` | Contacts, own keys, waiting key changes; limits (2000 contacts, 16 own keys, 32 waiting changes, 1 MiB per import, 16 keys per import, 256 KiB per key). |
| Lookups | `discovery.rs` | Builds the Web Key Directory addresses (SHA-1 of the lower-cased local part, z-base-32; advanced method first, then direct) and the key server addresses (HKP/HKPS and VKS). **The library does no network I/O**; the interface fetches. Answers are filtered to the key that was asked for and have secret parts removed. |
| Agent | `agent.rs` | A small Assuan client for `gpg-agent` (Unix socket; computes keygrips, `PKDECRYPT`, `PKSIGN`). No library, no `gpg` process for the operations. |

### Where the secrets live

- **Key list file** `pgp-keys.bin` next to `drafts.bin` (`~/.local/share/whinchat/`),
  mode 0600, sealed with XChaCha20-Poly1305. The 256-bit key is in the **system keyring**
  (entry `cache:pgp-v1`), never in a file. The sealed JSON holds contacts, your secret keys
  *as imported* (a passphrase-protected key stays protected by its passphrase inside the
  seal; a key made in Whinchat is locked with Argon2id and AES-256/OCB, see
  [keys-and-trust.md](keys-and-trust.md), "Secret key protection"), the choices per
  conversation and the settings. A write counter is kept in the keyring
  entry: a file that opens but is older than the counter was put back by someone, and is set
  aside (`pgp-keys.bin.unreadable`) instead of used. A file that does not open is set aside the
  same way; nothing is silently destroyed or silently restored. A file that is gone while the
  keyring entry says a list was written is not taken for "no keys yet". In all three cases the
  settings page says so, nothing is written (no change on the settings page, no import and no
  removed account writes a new list over the loss) and no message is sent at all (which
  conversations were set to OpenPGP was in the lost file, so "the others" cannot be told apart)
  until you put a good copy of the file back and restart, or choose "Start with an empty key
  list". A file that is gone while the keyring did not answer at the start looks like a profile
  that never had a list; when the keyring answers (at the next send or the first write) and knows
  of a list, it counts as gone too, and that write does not start a new one. **Limit:** a file
  that is gone while the keyring does not answer for the whole run cannot be told from a profile
  that never used OpenPGP; it is treated like one (sending is not held up), so new users are never
  blocked. A profile that never switched OpenPGP on or imported a key has no file and no keyring
  entry and is never held up.
- **What the person sees.** The settings page names the reason and first the way back through a
  copy of `pgp-keys.bin` (or unlocking the keyring); a refused send says the same in short
  (`error-pgp-lost`). "Start with an empty key list" asks for a confirmation that names what is
  lost: the contacts' keys with their trust levels and blocks, which conversations use OpenPGP
  (they send unencrypted until set again), and that own secret keys come back only from a key
  backup. Receiving and reading go on in every one of these states: messages are shown as they
  arrived, and read when the feature is on and the key is in memory.
- **Keyring that does not answer.** While the keyring does not answer, the stored list is
  neither read nor written and no message is sent (the settings page says so); no conversation
  can be set to OpenPGP and no key can be imported or made meanwhile, since that would be dropped
  when the list is read. When
  the keyring answers, the list is read at the next send. "Start with an empty key list" goes on
  with an empty list in memory for this run and leaves the file for the next start.
- **Export.** The only way a secret key leaves the list is the key backup. Its copy is locked
  again, with the key's own passphrase, in the older protection every OpenPGP program reads
  (iterated and salted SHA-256, 65 011 712 bytes, AES-256, S2K usage 254), so GnuPG 2.4 imports
  it; the stored key keeps Argon2. The backup dialog asks for the key's passphrase for that.
- **No keyring, no file.** Without a system keyring (or with `WHINCHAT_NO_KEYRING`, or in the
  demo) the list lives in memory only and is gone when the program ends. Secret keys are never
  written unsealed. "Delete all local data" removes the file, the set-aside copy and the keyring
  entry. Removing an account removes the settings of its conversations.
- **Passphrases and PINs** are asked in a dialog of this program, kept in memory for at most ten
  minutes (by key), zeroed when dropped, forgotten by "Remove keys from memory", and never written,
  logged or put in the traffic log. A passphrase that failed is dropped at once.
- **Plaintext** of read messages is kept in memory (at most 512 messages and 32 MiB), zeroed when
  evicted, and dropped when the feature is switched off or the keys are removed from memory.
- **Smartcards, YubiKeys, and every key you keep in `gpg`** stay where they are. The program
  asks the agent to decrypt or sign; the PIN is asked by the agent's own dialog, or in this
  program's dialog when you switch on "Ask for the PIN in this program" (loopback mode, needs
  `allow-loopback-pinentry` in the agent's `gpg-agent.conf`). An **incoming message never
  triggers** a PIN prompt or a touch request: a message for such a key shows "Read with my
  key" and waits for your click.

### Choice of algorithms for secret keys (and a known advisory)

The pure-Rust crypto back end of Sequoia is marked experimental by its authors, and it builds
on RustCrypto's `rsa` and `crypto-bigint` crates, which carry known advisories
(`RUSTSEC-2023-0071`, a timing side channel in RSA private-key operations, and
`RUSTSEC-2026-0387`). They are listed with their reasons in `deny.toml`. The way this program
uses the library avoids what they are about:

- **Secret keys held by this program must be Curve25519** (Ed25519 and X25519). RSA and NIST-curve
  secret keys are refused at import (the message says to keep them in the GnuPG agent, which does
  the private operation itself). So the vulnerable private RSA code is never run on your secret
  key.
- RSA and NIST **public** keys of your contacts can be encrypted to (a public-key operation);
  signatures of any allowed algorithm can be verified.

If the crypto back end is replaced later (Sequoia's OpenSSL or Nettle back end), this restriction
can be lifted.

### Network use

Two kinds of request exist, each **only when you press a button**, over the program's own TLS
stack (rustls through `whinchat-tls`, TLS 1.2 or newer, the system's certificate store, no
redirects followed, 1 MiB at most, 15 seconds, no cookie or identifier). Each appears in the
traffic log and has a row in the data sheet of the application:

| Feature | Host | What it learns |
| --- | --- | --- |
| `pgp-wkd` | `openpgpkey.<domain>`, then `<domain>` | The hash of the local part of the address you asked for, your IP address. |
| `pgp-keyserver` | The server you configured (off by default; `https://keys.openpgp.org` is suggested) | The address or fingerprint you asked for, your IP address. |

The key server must be `https` on port 443; plain `http` is accepted only for a server on this computer
(`localhost`, `127.0.0.1`, `::1`). Both requests are made under the network settings and the policy like
plugin HTTP and link previews (`Egress::connect`, see `docs/enterprise.md`, "Proxy and SSRF"): the proxy
of Settings > Network, `require_proxy` and `deny_hosts` apply, a direct connection only goes to public
addresses, and the mail domain of an address (it comes from the other side of a conversation) is never an
address or an internal name: `bob@127.0.0.1` and a mail domain such as `wiki.corp` reach nothing. The program never fetches a key because a message names one.

## Limits and honest gaps

- **No separate helper process.** The key handling runs in the interface process (its own
  threads), which also holds the plaintext. A backend host cannot reach it. A later stage can move
  it into a sandboxed helper like the decoder.
- **Unix only for the agent.** The agent client uses a Unix socket; other platforms can use secret
  key files only.
- **One key per decision.** The list pins the key per e-mail address; there is no web of trust.
  "Verified" is your own mark.
- **Edits.** Editing a message in an encrypted conversation sends the edit as new armor; services
  that show the history show both armors.
- **Reactions, quotes** (the quoted preview) and the conversation preview in the list are built by
  the service from what it received, so they show armor or nothing readable.
- **Who signed.** A valid signature proves that the key signed, and the key is pinned to the
  address in the list; it is not tied to the sender name the service shows. A service can show
  another name above a message that was signed by a known key.
- **No marker per message.** A message that arrives in the clear in an encrypted conversation is
  shown like the others; only the conversation as a whole shows the lock.
- **Keys without a keyring.** Without a system keyring the keys cannot be stored; they stay in
  memory for the session and the panic lock does not remove them, because nothing could bring
  them back.
- **Fail closed.** While the keyring or the key list is not readable, a conversation that is set
  to encrypt (or was seen encrypted) refuses to send, also for scheduled messages and files.
  Nothing goes out in the clear. With OpenPGP switched off as a whole, a conversation set to it
  refuses to send as well; switch it off in that conversation to write in plain text there.
- **Keys.** Making, renewing, revoking, exporting and backing up keys is described in
  [keys-and-trust.md](keys-and-trust.md). Only Curve25519 keys are made here, and a key that lives in
  the GnuPG agent is managed there (this program cannot renew, revoke or back it up).

## Tests and fuzzing

- `whinchat-pgp`: round trip, several recipients, damaged and truncated messages, the signature
  states (good, bad, expired, revoked, unknown, weak), the policy, hostile inputs (compression
  bombs, nesting, binary data, huge input), key change handling, expired and revoked recipients,
  stored-list limits, the Web Key Directory hash against the specification's example, the Assuan
  and S-expression parsers with a scripted fake agent, a fake token that wants a PIN, and (skipped
  when `gpg` is missing) a live run against a real `gpg-agent` in a throwaway `GNUPGHOME`.
- The interface module: encrypting before sending, no fallback, the other side reading, text beside
  a block, locked keys and passphrases, the key change flow, lookups against a fake fetcher and a
  server on 127.0.0.1, the sealed file, rollback, tampering, delete all. All keys are made fresh in
  the tests; nothing touches a real profile, keyring or server.
- Fuzz targets (`docs/fuzzing.md`): `pgp_armor` (the detector), `pgp_message` (any bytes as a
  message, and a valid message with changed bytes), `pgp_keys` (key import, answers of lookups, the
  stored list, addresses) and `pgp_agent` (Assuan lines, S-expressions).

## Build cost

The crate adds 88 packages (about 1000 lines) to `Cargo.lock` (Sequoia and RustCrypto) but no
C code: it builds with the normal Rust toolchain. Measured on a loaded 5-job machine: the crate and its
dependencies build from scratch in about 15 s (debug check) and about 45 s (release, thin LTO). A
stripped release test program that generates a key and armors it is 3.2 MB, so the linked size of
the feature is in the order of 3 MB (a lower bound for the full program: signing, encryption and
parsing add some more). Licences: Sequoia is LGPL-2.0-or-later
(allowed in `deny.toml` for `sequoia-openpgp` and `buffered-reader` only); the rest is MIT/Apache-2.0
as before (`THIRD-PARTY-LICENSES.md`).
