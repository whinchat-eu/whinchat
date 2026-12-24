# Privacy features: panic lock, self-destructing cache, tracker remover

All three work on this computer only. None of them sends anything anywhere.

## Panic lock

One key press (default **Ctrl+Alt+L**, changeable in Settings > Security) or the tray menu
entry "Lock" locks Whinchat at once:

1. The window is covered by the lock screen. Open dialogs, the conversation in view and the
   chat view are closed. The window title no longer shows the unread number.
2. The message list, the history of both panes, the search results, the member lists and the
   link previews are emptied (in the core and in the QML models). The pictures of the viewer
   and the voice clips are dropped, a sound that plays stops, and a microphone that is open
   closes with the recording discarded (`docs/media.md`).
3. The key of the message cache is dropped from memory and zeroised. The drafts are deleted,
   always and with no choice to keep them: the unsent drafts of all conversations, the file
   `drafts.bin` and its key in the keyring (the texts in memory are overwritten with zeros
   first). The file is removed, not overwritten; a copy that stays on the disk cannot be opened
   without the key. Sent messages, the cache and the accounts are not touched by this. Every
   message field is emptied without saving, also the one of a chat window of its own (which is
   only hidden) and the answer field of the thread panel: the draft text, the quote and an edit
   under way. Nothing of it comes back after the unlock; the next draft gets a new key. The
   in-memory full-text index is scrubbed (texts overwritten with zeros) and replaced by an
   empty one. Nothing of the cache can be read until unlock. The
   lists of `quick.bin` (reply later, bookmarks, snippets) are written and leave the memory
   with their key too; a reminder that falls due while locked waits for the unlock. Without a
   keyring (or when the file cannot be written) they stay in memory, because they exist
   nowhere else.
4. Notifications show no content while locked (neither a name nor a text), and the ones that
   are still on the screen are withdrawn at once, before the lists leave the memory. This
   holds for the reminders of "reply later" too.
5. Commands from the interface are refused while locked, except what the lock screen needs
   (unlock, window active, show window, pause notifications).

Locking is fast and never waits for the network. The slow part (writing the cache, dropping
the keys, deleting the drafts) runs on a worker thread; the screen is covered before it
starts. A message that is being sent finishes; its result is not shown.

### Options (all off by default)

- **Passphrase.** Without one, a click unlocks. With one, the passphrase must be typed. It is
  stored only as a salted PBKDF2-HMAC-SHA-256 hash (600,000 rounds, random 16-byte salt) in
  `privacy.json` beside `gui.json` (private file). Three wrong tries are free; then the wait
  doubles with each try (2, 4, 8 ... up to 60 seconds). Parallel tries are serialised, so many
  attempts at once do not beat the wait. The passphrase must have at least 8 characters.
  `privacy.json` is not part of a settings export or import, so the hash never travels and an
  imported file cannot switch the lock off. "Delete all local data" removes it.
- **Delete the message cache when locking.** Asks for confirmation when switched on. Deletes
  the cache files of all accounts (overwritten with zeros, then removed; see the limits below).
  It does not touch accounts, tokens or the keyring entries of accounts.
- **Disconnect the accounts while locked.** The accounts go offline at lock and reconnect at
  unlock. Without it, accounts stay connected, but incoming messages are not stored in the
  cache while locked and are not shown.
- **Change the keys at the next unlock.** Calls the key rotation of the local stores after the
  stores are opened again. The rotation itself is provided by a hook (`Core::set_key_rotator`);
  while none is registered the setting shows "not available" and nothing changes.
- **A shared screen closes with the lock.** The lock and the panic lock end every call, and with
  it the portal session of a screen share, before they return (`docs/screen-sharing.md`); a
  notice stays visible for as long as a share lives.

### What it protects

- Someone who sits down at the unlocked computer while Whinchat is open: they see a lock screen
  and no content, and cannot read the cache through the window.
- Someone who takes a memory snapshot of Whinchat after the lock has finished: the cache key,
  the drafts with their key, the index texts and the quick-access lists with their key are
  gone from the process. The conversation list (names, last-message previews) stays in the
  process memory, hidden from the interface, as do the account tokens, which the accounts need.

### Limits worth knowing

- The lock is not stored: after a restart the application starts unlocked, as the cache and the
  stores read their keys again from the system keyring.
- A keyword alarm ignores the mute of a conversation, and a mute made by a rule is sticky. Both
  are on purpose, so that a word you asked for is not lost.
- The pre-migration copies that a layout change leaves are not deleted by the application; remove
  them by hand when you no longer need them.

### What it does not protect

- A program that runs as you or as the administrator can read the memory of Whinchat, the
  keyring and the files. The lock is a barrier for a person, not for malware.
- Freed memory is not overwritten except the keys and the index texts. Remains of messages
  that were shown before may stay in freed memory until the system reuses it.
- The shortcut is **not system wide**: it works while a Whinchat window has the focus. For the
  case that Whinchat is hidden in the tray, use the tray entry. A system wide key would need
  a desktop portal that is not available everywhere.
- The system's notification history, screenshots, the clipboard and files you saved or
  downloaded are not touched.
- The passphrase check protects the lock screen only. It is not an encryption key; the cache
  key is in the system keyring and is read again at unlock.

## Self-destructing cache

Settings > Message cache > "Keep messages for", per account: off, 1 hour, 1 day, 7 days,
30 days (default), 90 days, 1 year, forever.

- Messages older than the period (by the time they were sent) are removed. The check runs at
  start, at unlock, after the lock and every minute, with the injected clock of the cache.
- The in-memory index is purged with the files, so removed messages do not show up in the
  search.
- When something was removed, the segment files are rewritten without it. The old files are
  overwritten with zeros and then unlinked (best effort).
- The page states what the period does ("Messages older than ... are removed from this
  computer, from the disk too. The server keeps its own copy.").

**Limits of the secure delete.** Overwriting a file in place does not reliably erase data on
SSDs, on flash storage with wear levelling, on copy-on-write or journalling file systems
(btrfs, ZFS, XFS with reflinks, ext4 with data journalling), in snapshots or in backups. The
cache is encrypted and its key is deleted with the account, so a leftover block of an old
file is ciphertext; the overwrite is an extra step, not the protection. For strong guarantees
use full disk encryption.

**Single source of truth.** The period is the retention of the cache (`cache::Retention`,
stored per account in `<cache>/settings.json`, set with `Cache::set_retention` or the command
`SetCacheRetention`). A limit set by an administrator policy has to be applied through the
same setting; there is no second place.

## Tracker remover for links

When you open or copy a link from a message, Whinchat removes tracking parameters first
(Settings > Privacy and security > Privacy > Links; on by default). The dialog that asks before opening shows the
cleaned address and says "Tracking parameters were removed from this address." when
something was taken out.

- The list of names is in `crates/whinchat-gui/data/tracking-params.txt` (utm_\*, fbclid,
  gclid, msclkid and similar). You can add and remove names in the settings; "Reset to the
  standard list" restores the built-in one. A name is letters, digits and `_ . -`, with an
  optional `*` at the end for a prefix (at least three characters before it). Generic names such
  as `ref`, `source` or `id` are never in the standard list because sites use them for real
  content.
- Only the query string is changed: scheme, user information, host, port, path and fragment
  stay as they were, the order of the remaining parameters stays, and nothing is
  re-encoded. A malformed percent sequence stays as it is. Cleaning twice gives the same
  result as cleaning once.
- Known redirect wrappers are unwrapped locally, without a network request: Microsoft
  Safe Links, `l.facebook.com/l.php`, `google.com/url`, `l.instagram.com` and
  `youtube.com/redirect`. The result must be an http or https address (no user information);
  otherwise the original stays. Unwrapping repeats, then the parameters are removed.
- Addresses longer than 16 KiB are not touched.
- "Show links in messages without tracking" (off by default) changes only what is displayed
  in the message: the link text and the target. The stored message is not changed.

The functions are pure (`core/tracker.rs`), covered by property tests with a generated corpus
and hostile-input tests, and by the fuzz target `tracker_links`.

## Conversation features

The "@ me" view, pins, threads and polls add no new service and no new connection: they use what
the backend already talks to, and every backend call is a line of the connection log under the
feature `messages`. Locally only the "seen" marks of the "@ me" list are written
(`mentions-seen.json`: account keys, conversation ids and times); the list itself is rebuilt from
the encrypted message cache, the pins and the thread panel live in memory, and the privacy lock and
"delete all data" clear them. A poll is as public as the service makes it: Talk polls created here
are public (the server shows who voted), Telegram polls are anonymous, Matrix polls are open
(`m.poll.disclosed`) so everyone in the room sees the votes. See `docs/conversations.md`.

## Calls: hosts and addresses

A call contacts only the STUN and TURN servers that the account's own server hands out and the
addresses of the peer's candidates, through the interface's network pump, which applies
`deny_hosts` and `require_proxy` to every socket and every datagram destination
(`docs/calls-architecture.md`, section 5). No STUN or TURN server is built in. STUN and TURN
servers in a private network are used only when the account's own server is in a private network
too; loopback and link-local addresses never. TURN credentials are not logged. By default a direct
connection shows the peer this device's address; the call list says whether the connection is
direct or relayed. "Hide my IP address" (off by default; an organisation can force it with the
policy key `calls_hide_ip`) allows only the relay, so the peer sees the relay's address and the
call does not start when the server offers no relay.

Who sees which address (the data sheet of an account with calls says the same):

| Who | Without "Hide my IP address" | With it |
|---|---|---|
| The account's server (Talk, Matrix, ...) | This device's public IP address, as with every request | The same |
| The STUN servers it names | This device's public IP address | Not contacted |
| The TURN servers it names | This device's public IP address, when a relay is used | This device's public IP address |
| The other participants, or the media server of a group call | This device's public IP address (the reflexive candidate) and its address in the local network: only the address of the interface of the default route, never that of a container bridge, a VPN or another interface | Only the relay's address |

The STUN and TURN servers are whatever the account's server announces. A Nextcloud Talk server
announces `stun.nextcloud.com:443` (a public service run by Nextcloud) unless its administrator
changed the setting; that service then sees this device's public IP address when a call starts.
Without a TURN server, a call under "Hide my IP address" does not start and says why.
