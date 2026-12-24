# Scheduled messages and rules

Both features work on this computer only. Nothing about them is sent to a server except the
message itself, at the time you chose, through the normal send path of the account.

## Scheduled messages ("Send later")

The clock button of the composer keeps the message (text, the people you picked with `@`, the
quoted message and up to 10 files) until a time you pick. The dialog has presets (in 30
minutes, in 1 hour, in 3 hours, this evening 18:00, tomorrow 08:00, Monday 08:00) and a typed
date and time. It always shows the exact local time that will be used.

**Whinchat must be running at that time.** There is no background service and no daemon;
the dialog and the list say so. A message that is due while the program is closed is not sent
(see "Missed times").

### Sending

A timer looks at the items once a second. An item is sent when its time has come and the
account is connected, through the same function as a message typed by hand, so capabilities
(replies, mentions, attachments, size limits), the helper process and the offline state are
respected. The text goes first, then each file as its own message; the number of parts that
went out is written after every part, so a send that is taken up again never repeats a part.

- A failure that may pass (no network, rate limit, service error, sign-in expired, connection
  not protected) is tried again every 15 seconds while the time is within the grace window.
- A refusal (not allowed, not supported, refused) ends in the state "Not sent", with the
  reason, and a notice. A conversation that does not exist any more, or an account that was
  removed, ends in "Cannot be sent". The item stays in the list until you delete it.
- A notice tells you when a message was sent or could not be. It follows the notification
  settings: pause, quiet hours and the do-not-disturb status silence it, and with "hide
  content" it does not name the conversation. The text of the message is never in a notice.

### Missed times

A message that is more than **5 minutes** past its time is *missed*. It is never sent by
itself. At the next start (or as soon as it happens while the program runs) one dialog lists
every missed item with a choice for each: send now, in 1 hour, tomorrow, or discard. "Decide
later" leaves everything as it is; the list under Settings, Rules shows it again. Nothing is
sent without a click.

All of this uses the program's clock. If the clock jumps back, items simply wait; if it jumps
forward, items whose time was skipped become missed instead of being sent.

### A send that may have happened

Before the first byte of a send leaves, the state `sending` is written to disk. If the program
ends in the middle (crash, power loss), the item comes back as *unclear*: it is not sent again
by itself, because a duplicate message is worse than none. The dialog says so and offers
"Send again" or "Do not send". An item whose parts all went out before the crash is removed
quietly.

### Time zones and summer time

The zone is the one of this computer. A typed time that does not exist because the clocks
jump forward moves to the next valid time (and the dialog says so); a time that happens twice
is the first one. The moment is computed once and shown, so what you read is what is kept.

### Storage

| File | Content |
|---|---|
| `scheduled.bin` | The index: magic `WCSCHED1`, a write counter, a nonce and the sealed JSON of all items (format version 1). Mode 0600, next to `drafts.bin`. |
| `scheduled/<id>.blob` | One sealed copy of an attached file (magic `WCSBLOB1`, chunks of 1 MiB). Mode 0600. |

Everything is sealed with XChaCha20-Poly1305 under a random key in the system keyring (entry
`cache:sched-v1`), like the drafts (`docs/cache.md`):

- A write counter in the keyring and in the file detects an older copy of the file, which is
  then not applied (the page says so).
- The chunks of a file carry their blob id, their number and an "is last" flag as associated
  data, so chunks cannot be moved, swapped, repeated or cut off.
- The key rotation (Settings, Security, and the panic lock) re-seals the index and every blob
  under a new key, crash-safe; a rotation that was cut off is finished or taken back at the
  next start.
- "Delete all local data" removes the index, the blobs and the key. Removing an account keeps
  its items (state "Cannot be sent") so you can see and delete them.
- Without a keyring nothing is written: text-only items stay in memory until the program
  ends, files are refused, and the dialog says so.
- A file is decrypted only when it is sent, into the staging folder of the account's profile
  (the one place the helper process may read), and the copy is removed afterwards, whatever
  the outcome. Files of 1 MiB or less go inline.

Limits: 100 items, 64 KiB of text, 10 files and 100 MiB per item, 400 MiB of files in all,
a time at most one year ahead. A file larger than the account accepts is refused when you
schedule it.

## Rules

A rule says: *if* conditions *then* actions. Settings, Rules lists them in the order they run;
you can reorder, switch off, edit, delete, test, export and import them.

**Conditions** (at most 5 per rule, combined with "all" or "any"):

| Field | Compared with |
|---|---|
| account | one of the accounts you pick |
| sender | name or id: equal, or contains (case-insensitive) |
| conversation | id or title: equal, or contains |
| keyword | the text of the message: the whole word, or contains (case-insensitive) |

A sender or conversation **name** is the name that the other side chose; someone else can use
the same name. A rule that must not be fooled uses the id.
A rule made by name can be matched by a look-alike.

Each condition holds up to 10 values, any of which may match. There are no regular
expressions; a pattern cannot be written, so a rule cannot be made to run for long.

**Actions:**

| Action | Effect |
|---|---|
| `mute` | The conversation is muted on this computer: no notification, no unread number. |
| `bookmark` | Hands the message to the bookmarks. In a build without the bookmarks feature the action is stored and does nothing. |
| `area` | Lists the conversation under this area, whatever area its account is in. An area that does not exist is ignored. |
| `low_priority` | The conversation sorts after the others. |
| `no_notification` | No notification for this message only; it still arrives and counts as unread. |
| `never_mute` | The alarm: the message is shown even when another rule or the conversation mutes it. |

Rules are evaluated in order. A rule marked **Stop here** ends the evaluation when it matches.
Up to 100 rules fit.

### Precedence

1. `never_mute` always wins over `mute` and `no_notification` of any rule and over the muting
   of the conversation, whatever the order of the rules.
2. `mute` and `no_notification` hold back the notification of the message. `mute` also marks
   the conversation as muted (kept in `rules.json`) until you undo it with "Undo what rules did
   to conversations"; `low_priority` and `area` are kept the same way.
3. The first rule that names an area decides the area.
4. `never_mute` only lifts the *mute*. Do not disturb, quiet hours and a pause still hold a
   notification back. The alarm mode of contacts (which breaks through do not disturb) and the
   focus profiles are separate features that decide afterwards: a focus profile may hold back
   what a rule lets through, and an alarm contact breaks through everything. A build that has
   both should treat `never_mute` as the alarm flag of the message.

Own messages and edits are not looked at.

### File and import

Rules are kept in `rules.json` next to `gui.json` (a separate file, because `gui.json` is
size-limited and holds the settings). The file has `version`, `rules` and the `routes` (what
rules did to conversations). It is read like any untrusted input:

- strict schema, a version number (a newer one is refused), a hard cap of 256 KiB, bounds on
  every list and string (names 60 characters, values 100), control characters refused;
- keys it does not know are ignored with a warning (at most 20 are reported);
- one flaw rejects the whole file and names the rule, so nothing is half applied;
- a stored file that does not read is moved to `rules.json.rejected` (`.rejected-2`, ... when
  that exists; an earlier copy is never replaced), not deleted, and the page says so. A file
  of a newer version is not touched: the start ends as for the other files of a newer version
  (see data-layout.md).

Export writes the rules (without the routes) to a file you choose; import reads one, and asks
whether to add to or replace the present rules. Nothing happens in the background. An imported
rule that has the id of a present one gets a new id.

### Test

"Test rule" shows which of the last 200 messages (kept in memory only, 80 characters of each,
cleared when the account is removed, "Delete all local data" or the panic lock) the rule
would have caught. It changes nothing.

## For developers

- Core: `core/sched.rs` (model, time logic), `core/schedvault.rs` (sealed store),
  `core/hub/sched.rs` (timer and send), `core/rules.rs` (model and parser),
  `core/hub/rules.rs` (hub, file), `core/state/sched.rs` (what rules did to conversations).
- Interface: the singletons `Scheduler` and `Rules` (`bridge/sched.rs`,
  `docs/gui-contract.md`).
- Fuzz target `rules_json` (`docs/fuzzing.md`).
- Tests use the injected `Clock` (`core/tests/sched.rs`, `core/tests/rules.rs`) and never sleep
  for the due time.
