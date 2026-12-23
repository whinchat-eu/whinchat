# Whinchat-to-Whinchat encryption with MLS (experimental)

**Status: experimental, off by default, not externally audited.** Two people who both use
Whinchat can encrypt a one-to-one conversation end to end with the Messaging Layer Security
protocol (MLS, [RFC 9420](https://www.rfc-editor.org/rfc/rfc9420)). The messages travel as normal
chat messages through the service you already use (first Nextcloud Talk, then Mattermost); there
is no server of our own and no cryptography of our own. The interface says "experimental, not
externally audited" wherever the feature shows up, and so should you when you rely on it.

## Threat model

### What it protects

- **The content of text messages against the provider.** The service (its operator, anyone who
  reads its database or its backups, an administrator of the server) stores and forwards only
  ciphertext. It cannot read the text and cannot change it without the change being noticed:
  a changed message does not decrypt and is shown as damaged.
- **Forward secrecy of the keys.** Each message has its own key, derived in a ratchet and deleted
  after use (the secrets of the last 3 epochs are kept for late messages). Whoever steals the state
  of a device later cannot decrypt old ciphertexts with it. It does **not** hide the history this
  installation already shows: the plaintexts of the last 2000 messages of each conversation are
  kept, sealed, in the state file (see "Storage"), and whoever has that file and its keyring key
  reads them, as with any message history on the computer.
- **Recovery after a compromise.** The two sides renew their keys in turns (an MLS commit, see
  "Key renewal"). After a renewal an attacker who had copied the old state cannot read new messages.
- **Who wrote a message.** Every message is signed with the sender's MLS identity key; a message
  that the other side did not sign does not decrypt.

### What it does not protect (be honest about it)

- **Metadata stays visible to the provider.** The service still sees who writes to whom, when,
  how often, roughly how long each message is, that the conversation is encrypted with Whinchat,
  and the invitation, acceptance and key renewal messages as such. MLS hides none of that.
- **A man in the middle before verification.** The invitation travels through the provider. A
  provider that wants to read along can answer the invitation itself and open a second session
  with the other person. The safety number then differs on the two sides. Only comparing the
  safety number (or the QR code text) over another channel rules this out; until then the session
  is marked "not verified".
- **Crossed invitations.** When both sides invite at once, the provider can make its own invitation
  count (see "Crossed invitations" below): nothing is accepted by itself and nothing goes out in
  plain text, but the chat waits for one more acceptance and shows a changed key.
- **Files, images, voice messages, polls, reactions, edits shown by the service.** Only the text of
  messages is encrypted. A conversation with an active session refuses to send files, voice
  messages and polls (they would go out in the clear). Reactions are made by the service.
- **Dropping, delaying and replaying.** The provider can hold messages back, delete them or show an
  old ciphertext again in another place. A missing key renewal is noticed (the session is out of
  step and is rebuilt); a ciphertext shown again as a new message (a replay), or an own message
  shown as one of the other side (a reflection), is marked "could not be read (already read)"
  instead of showing its text again.
- **The end points.** Malware on either computer, a screenshot, a forwarded text.
- **Quantum computers.** The cipher suite is classic (X25519, Ed25519). It is **not post-quantum**;
  see "Cipher suite". The "require quantum-safe" setting does not make these messages quantum-safe.
- **Several devices.** A session belongs to one installation. Messages sent from a second device
  of the same person are not readable on the first and vice versa.

## Library

| Question | Answer |
| --- | --- |
| Library | [OpenMLS](https://github.com/openmls/openmls) `openmls` 0.9.2 (the newest stable release; 0.10 exists only as release candidates), with `openmls_rust_crypto` 0.6 (RustCrypto: pure Rust, no C library), `openmls_basic_credential` 0.6 and `openmls_traits` 0.6. |
| Licence | MIT for all four, compatible with GPL-3.0-or-later (`cargo deny check`). |
| Maintenance | Active upstream (releases through 2026, a 0.10 line in release candidates); maintained by the OpenMLS team, implements RFC 9420. |
| C code | None at build or run time. `libcrux-secrets` names a Valgrind helper (`crabgrind`, built with `bindgen`) only under the test configuration `cfg(valgrind_ct_test)`; it is in `Cargo.lock` but never built. |
| Advisories | `cargo audit` and `cargo deny` were run. Accepted with reasons in `deny.toml` / `.cargo/audit.toml`: `RUSTSEC-2026-0620` (curve25519-dalek 4.1.3, wrong results in the AVX-512 back end, which that crate selects only when it is built with a **nightly** compiler; releases are built with stable Rust, the fuzz builds are not shipped), `RUSTSEC-2026-0173` (`proc-macro-error2` unmaintained; a build-time macro of `hax-lib`), `RUSTSEC-2026-0330` and `RUSTSEC-2026-0331` (`libcrux-kem` 0.0.9: panics on short hybrid keys; the crate sits in `Cargo.lock` as an optional dependency of `hpke-rs` that is not enabled, so it is not compiled; accepted for cargo-audit only, so `cargo deny`, which checks the compiled graph, fails if it ever gets compiled). |
| Build cost | About 60 new packages in `Cargo.lock`, among them duplicates of RustCrypto crates in older versions. |

### Cipher suite

`MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519` (suite 1 of RFC 9420, the mandatory one). OpenMLS
0.9 has post-quantum suites only behind the feature `draft-ietf-mls-pq-ciphersuites`, i.e. for a
draft that may still change; that is not a stable hybrid suite, so it is **not used. The sessions
are not post-quantum.** The lock level of the conversation is "end-to-end", never "quantum-safe".

## Design

```
crates/whinchat-mls      the library: wire format, the session state machine (OpenMLS inside)
core/mls/                the glue in the interface process: the sealed store, sending, reading
```

Like OpenPGP ([pgp.md](pgp.md)) everything runs in the interface process. A backend gets the
wire text through `send_message` like any other text and returns it on receive; no backend code
changes. Each conversation has its own MLS group with exactly two members; the group state lives
in an OpenMLS in-memory store that is written, sealed, to disk after every change.

### Wire format

Every message is two lines of ordinary text:

```
[Whinchat: encrypted message. It can be read in Whinchat (experimental).]
whinchat-mls:1:<kind>:<payload>
```

The first line is the neutral hint that a person without Whinchat sees instead of noise (there is
one per kind: invitation, acceptance, message, decline, end). The second line carries the MLS
message, TLS-encoded as RFC 9420 defines it, in URL-safe base64 without padding: letters, digits,
`-` and `_`, which every backend keeps as it is (no HTML, no Markdown control characters except `_`,
which the services keep in the stored text). Kinds:

| Kind | Payload | Sent when |
| --- | --- | --- |
| `invite` | An MLS `KeyPackage` of the inviter | You start a session. |
| `accept` | An MLS `Welcome` (with the ratchet tree) | You accept an invitation. |
| `msg` | An MLS `PrivateMessage` (a text, or a key renewal commit) | You write, or it is your turn to renew. |
| `decline` | Empty | You decline an invitation. |
| `end` | Empty | You end the session. |

The reader (`whinchat_mls::wire::parse`) is strict and bounded: at most 64 KiB of text, exactly
one marker line, the version `1`, a known kind, canonical base64 of at most 48 KiB, empty payload
for `decline` and `end`, nothing else on the marker line. Anything else is not an MLS message and
is shown as the service delivered it. The text of a message is limited to 8000 bytes before
encryption, so a message fits the limits of Talk (32 000 characters) and Mattermost (16 383).

### State machine (one per conversation)

```
        start (you)                      invite received
 Idle ───────────────► Inviting   Idle ─────────────────► Invited
  ▲                       │              ▲                   │ accept (you)  decline (you)
  │ end / decline         │ accept       │ decline           ▼                  │
  │                       ▼ received     │                 Active ◄───────────┘ (to Idle)
  └──────────────────── Active ◄─────────┘
                          │ out of step, restore, damaged state
                          ▼
                        Broken ── rebuild (you) ──► Inviting
```

- **Consent on both sides.** Nothing is encrypted until both people agreed: the one who starts
  the session confirms a dialog that says what is and is not protected, the other one sees the
  invitation as a banner in the conversation and presses **Accept** (or **Decline**). An
  invitation never starts a session by itself, and an acceptance is only taken for an invitation
  this installation sent and still waits for.
- **Crossed invitations (known limitation).** When both sides press **Start** before either
  invitation arrives, the invitation with the smaller key package reference counts on both sides.
  The side whose own invitation lost shows the other side's invitation with **Accept** and
  **Decline**; nothing is accepted by itself. Until the person decides, that side sends nothing,
  in plain text neither ("you both started"), also after a restart and with the feature switched
  off (the bar then offers **End**). **Decline** goes back to waiting for the own invitation,
  an `end` that arrives leaves the chat *Broken*, and the invitation of a blocked key is dropped
  while the own invitation keeps holding the chat; only **End** (or **Cancel**) allows plain text
  again. The service can always win such a race with an invitation of its own (it picks the
  reference): its key is then pinned at once and the chat shows that the key changed, the trust
  level goes back to *unknown* and the old key stays in the history with its level, so the change
  is never silent; accepting it is a session with that key (see "A man in the middle before
  verification"). The own invitation that lost cannot be accepted any more, so a crossing always
  costs one more acceptance.
- **Identity and trust.** This installation has one MLS identity key (Ed25519), made on this
  computer when the first session starts.
  The **safety number** of a session is SHA-256 over both identity keys, sorted, shown as 12
  groups of 5 digits, and a QR code of the text `whinchat-mls:1?sn=<60 digits>`. Both sides see the
  same number. The trust levels are those of [keys-and-trust.md](keys-and-trust.md): *unknown*
  until you compare the number with the other person and mark it *verified*; the level is your
  decision, kept on this computer only. The other side's identity key is pinned per conversation:
  a session rebuilt with a **different** key starts *unknown* again, the old key goes into the
  conversation's key history and the conversation shows that the key changed; a session rebuilt
  with the same key keeps its level. The four levels (*unknown*, *seen*, *verified*, *blocked*) are
  set in the chat bar or in **Keys and trust**, where the MLS keys have a section of their own. A
  **blocked** key gets no session: blocking ends the running one (the end is sent), starting and
  accepting are refused, an invitation of that key is dropped (the other side is not told), and the key stays
  blocked when it comes back after another key.
- **Never plaintext by accident.** While a session is *Inviting*, *Active* or *Broken* (or this
  side answers crossed invitations, see above), every send
  in the conversation is encrypted or refused: when the text cannot be encrypted (too long, the
  state not readable, the store locked, out of step) the send fails with the reason and the text
  stays in the composer. Files, voice messages and polls are refused. Only ending the session
  (an explicit action, confirmed) allows plain text again. An `end` that arrives is not signed
  (the service could send one in the other side's name), so it closes an active or broken session
  but leaves it *Broken* ("the other side ended it"): this side rebuilds it or ends it too. An
  invitation or acceptance of a blocked key is dropped without touching the running or broken
  session and without moving the pinned key.

### Key renewal and concurrent commits

The two members renew their keys in turns: in epoch *n* only the member with leaf index
*n mod 2* may commit. Whinchat makes that commit before the 50th message of an epoch it sends.
Because only one side may commit in an epoch, two honest clients never make concurrent commits.
A commit from the member whose turn it is not (a damaged or rolled-back client, or a forgery) is
refused and the session becomes *Broken*, and so is a commit that adds or removes a member or
brings another identity key than the pinned one (the safety number and the trust level belong to
that key). A commit is applied by its sender as it is sent; the other side applies it when it
arrives.

### Lost, duplicated, reordered, edited and deleted messages

| Case | What happens |
| --- | --- |
| Lost text message | Nothing: the next ones decrypt (the ratchet skips up to 1000 keys). |
| Duplicate (history loaded again) | Each wire text is processed once; its plaintext is remembered (sealed) by the SHA-256 of the text, with the service's id of the message it came in, and shown again for that message only. The same text under another message id is shown as already read. |
| Reordered within an epoch | Decrypts (out-of-order window of 100 messages). |
| A message of the previous epochs after a renewal | Decrypts (the secrets of 3 past epochs are kept). |
| A message of the next epoch before its renewal commit | Held back and shown as "waiting for the key renewal", read when the commit arrives. |
| Lost or deleted renewal commit | After 3 held-back messages, or a message two epochs ahead, the session is **out of step**. |
| Edited message | An edit made in Whinchat sends a new ciphertext; the service shows the new text, which is read as a new message. A text changed by the service does not decrypt and is shown as damaged. |
| Deleted message | Nothing to do. Its remembered plaintext stays in the sealed state until it drops out of the last 2000 of the conversation (or "Delete all local data"). |
| Own messages | MLS cannot decrypt what this installation sent; the plaintext is remembered (sealed) when it is sent and shown for the echo. A message sent from another device shows "sent from another device". |

**Out of step (divergence):** the conversation shows a banner "The encrypted session is out of
step. Nothing is sent until it is rebuilt." with **Rebuild**. Rebuilding deletes the group and
sends a new invitation; the other side has to accept it again. Messages that could not be read
stay unreadable.

### Storage, backup and restore

- `mls-state.bin` beside the drafts, mode 0600, sealed with XChaCha20-Poly1305 under a random key in
  the system keyring (entry `cache:mls-v1`), the same mechanism as the OpenPGP key list and the
  drafts. It holds the identity keys, the OpenMLS state of each session, the pinned keys and trust
  levels, and the plaintexts of the last 2000 messages of each conversation (needed to show the
  history again: the keys that read them are gone).
- Without a keyring nothing is written: sessions live in memory and end with the program. A
  session whose state could not be stored is still used for the program run.
- **Restore never reuses old keys.** The keyring entry holds a write counter. A file that is older
  than the counter (a backup put back, a copied profile) is not used as it is: its identity keys,
  trust levels and remembered plaintexts are kept, every session in it is set to *Broken*
  ("restored from a backup") and its group state is deleted, so nothing is ever encrypted again
  with the old keys. The person rebuilds the session. A file that does not open is set aside as
  `mls-state.bin.unreadable`. The settings backup ([backup.md](backup.md)) never contains MLS
  state or keys.
- **A lost state is not a fresh start.** A file that does not open, a file that is gone while the
  keyring counter says one was written, a keyring that does not answer, a file or a session of
  another version, or an older copy put back (it does not know the sessions begun after it, and
  its switch may be off): the feature counts as
  on (its switch was in the file), and no text goes out in a Nextcloud Talk or Mattermost
  conversation until the person presses **Start again** in the bar of a one-to-one chat or on the
  settings page (switching the feature off does not lift it, as for a known session). Other
  services are not held up; they never carry a session. A file that is gone while the keyring did
  not answer at the start looks like a first start; when the keyring answers (at the next send or
  the first write) with a counter, the state counts as lost from then on and that write does not
  start a new one. The bar first says to put back a copy of `mls-state.bin` (its identity and
  trust levels come back, the sessions are rebuilt; a keyring that did not answer is unlocked and
  Whinchat restarted); **Start again** asks for a confirmation that names what is lost.
  Receiving and reading go on meanwhile: a session that is still in memory reads its messages,
  others show "could not be read".
- **Switched off with a session.** With the feature off (by the person or by the policy), a
  conversation with a session refuses every send; its bar stays and offers only **End**, the
  way back to plain text.
- "Delete all local data" removes the file, the set-aside copy and the keyring entry, and ends the
  block of a lost state with them. Removing an
  account removes the sessions, pins and remembered texts of its conversations.
- No plaintext, key or wire payload is written to the log or the traffic log.

### Lock level

The conversation's lock shows **end-to-end** only while its session is *Active*, and the security
details say "MLS (experimental, not externally audited)" with "verified" or "not verified". In every
other state the lock is what the service reports (Talk and Mattermost: encrypted to the server).

### Plain text during a session

Only the wire messages are protected. The service can still put an ordinary text into the
conversation, in the other side's name or as one of this person's own (from "another device").
Such a message is marked **"Not end-to-end encrypted"** (a warning badge on the message, also its
accessible name) when it came while the conversation's session was *Active* or *Broken*; the
header and the bar go on describing the session, the badge describes the message.

"Came" is judged on this installation, never by the time the service gives the message: the
interface keeps, sealed in the state file with the rest (the last 2000 per conversation), the
plain-text messages it has seen and whether each came during the session. A plain text that was
not seen before and shows behind one that was, and behind the message that started the session
when that is shown, is new and marked; when nothing shown was seen before (more came than the
history window holds), all of it is new. What shows in front of everything seen is older
history (an older page that loads later) and is not marked, and neither is anything that came
before the session started, after the person ended it, or while the feature was switched off.
The mark stays when the session ends later, and it survives a restart when the state does.
Without a keyring it lasts for the program run, like the session.

Limits: a text the service delivers only in the loaded history and places in front of everything
seen, or before the start of the session, looks like older history and is not marked (it shows
above what the person already read, or above "the encrypted chat started"). This side never sends
plain text while a session protects the conversation (see "Never plaintext by accident"), so an
own message in plain text can only come from another device or the service.

### Enterprise policy

`mls = "forbidden"` switches the feature off and disables its switch; sessions are not started or
accepted and messages are not read (they show the hint line). `mls = "required"` switches the
feature on and locks it on; a session cannot be ended by the person (an `end` from the other side
leaves it *Broken*, as always, and here the person cannot end it either). `"forbidden"` wins over `"required"`. See
[enterprise.md](enterprise.md).

### Groups and several devices (design only, not built)

- **Groups:** MLS is made for groups; a group conversation would be one MLS group with one leaf per
  member and Add/Remove commits when the service reports joins and leaves. The turn rule for
  commits does not scale; it would need the service's message order as the arbiter (the first
  commit of an epoch in the conversation wins, the others are dropped and re-proposed).
- **Several devices:** each device would be its own leaf (a client in MLS terms), the identity a
  credential that links the devices of one person. That needs a way to introduce a new device to
  the old one (a QR code between them), which is not built.

## Limits

- One-to-one conversations of Nextcloud Talk and Mattermost only; text only.
- No separate helper process: the state is held in the interface process, like OpenPGP.
- The safety number is compared by reading it or by pasting the text of the QR code; there is no
  camera code.
- Not externally audited. Tests use two in-process clients over a fake transport and the Talk and
  Mattermost mock servers; nothing has met a real attacker.

## Tests and fuzzing

- `whinchat-mls`: two in-process clients over a fake transport: invitation, consent, lost,
  duplicated, reordered, edited and deleted messages, key renewal in turns, concurrent commits,
  restore from a backup, rebuild, hostile input.
- The interface module: no plaintext fallback, consent, the lock level, the policy, the sealed file
  and rollback, plain text during a session; a round trip through the Talk and Mattermost mock
  backends.
- Fuzz target `mls_wire` (`docs/fuzzing.md`): any text as a wire message, and any bytes as MLS
  message and invitation fed into a session.
- Demo picture: `WHINCHAT_DEMO_MLS=1 whinchat --demo --chat 0:c1` gives the first one-to-one demo
  chat an active session with an in-process second client, once its history has come, two
  encrypted messages from it and a plain text "from the service" that shows the warning badge.
