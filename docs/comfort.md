# Small comfort features

Recently used emoji, editing the last message with Up, quoting, drafts, mark as unread and
mute with a duration. Everything here is about this computer first; where a service can hold
the same thing (a mute, a "marked unread" flag) the service is told as well, and the
interface says which part stays local.

## Emoji used last

- The emoji picker has a first tab "Recently used" (24 emoji at most, the newest first). It
  opens on that tab when there is something in it. Search stays as it was.
- The reaction picker (a backend with a fixed reaction set) puts the recent emoji of that set
  first and never offers anything outside the set (`Capabilities`, `allowed`).
- Keyboard: Tab reaches the tabs, Enter picks the tab, Down moves from the search field into the
  grid, arrows move, Enter or Space picks (the same as before).
- Storage: the key `comfort` of the GUI settings file (`gui.json`), local only. "Delete all
  local data" removes the file with it. The list is **not** part of the settings export: like
  the focus profiles and the alarm lists it describes this computer, and an import must not
  fill another computer's list. The import keeps the list that is there.

## Up edits the last message

In an empty composer (no text, no picked person, no quote, no edit under way) the Up key starts
editing the last message of the person that can be edited. Conditions: the backend offers
editing in that conversation (`caps.edit`), the message is the person's own, it is settled
(not sending, not failed, not deleted) and, when the capabilities carry a limit
(`caps.editWindowMs`, 0 or absent for none), not older than the limit. No backend gives a
limit today, so the check is only the first three. Esc cancels the edit and puts back what was
in the field before (nothing, because the field was empty). In a field with text, Up moves the
cursor as always; while the mention list is open Up and Down choose a person.

## Quote

The message menu has "Quote" (key Q on the message cursor). It inserts the selected part of the
message, or the whole text, into the composer as `> ` lines at the cursor; empty lines become
`>`. A text of more than 2000 characters is cut with an ellipsis. It is plain text, so every
backend takes it, and the answer (`reply_to`) is not touched. A message that is deleted cannot
be quoted. The selection is the one in the message text field (mouse selection); it is read
when the menu opens.

## Drafts

Each conversation keeps its own draft (`core/vault.rs`, file `drafts.bin`): sealed with
XChaCha20-Poly1305, the key in the system key store (a rollback counter protects against an old
file), written a moment after the last key and at once on a switch of conversation and on
exit. A draft holds the text, the people picked from the mention list and the quote bar (the
message id, sender and preview of the answer, at most 2 KiB). A quote alone is a draft too.
Drafts survive switching chats, restarts and a crash (at most the last 2.6 seconds of typing
are lost: 0.6 s before the composer saves, 2 s before the core writes); a sent message leaves
none. The conversation list shows a pencil on every conversation with a draft except the open
one; a screen reader hears "Draft" with the row. The list learns only which conversations have
a draft, never the text. The panic lock always deletes the drafts of all conversations, the
file and its key in the keyring, and empties every composer, also in a chat window of its own
and the answer field of a thread panel; nothing of them comes back after the unlock
(`docs/privacy-features.md`).

## Quick switcher

Ctrl+K (`docs/quick-access.md`) opens the quick switcher: conversations of all accounts by a
few letters of the title, the account or the last message, and the commands. Nothing was
missing for this feature.

## Mark as unread

The conversation list menu (right click, Shift+F10 or the menu key) has "Mark as unread"; for
a conversation that has unread messages or a mark it says "Mark as read".

- Local: the conversation shows a dot (and "Marked as unread" in its accessible name), counts
  as one in the account total and for Ctrl+Shift+U, and the dot goes when the conversation is
  opened. The mark is stored in `gui.json` (`comfort.markedUnread`). Reading the conversation
  elsewhere does not clear it: only opening it here does.
- Service: where `Capabilities::mark_unread` is true the service is told with
  `Backend::mark_unread(account, conversation, unread)`; the default answers `Unsupported`.
  Matrix sets the room flag `m.marked_unread`, Telegram calls `toggleChatIsMarkedAsUnread`.
  Teams and Talk have nothing like it: the mark stays on this computer, and the menu entry says
  "(this computer only)".

## Catch up quickly

- **The line "New".** A conversation that is opened with unread messages shows a line "New"
  above the first unread message (in the first pane, the second pane and chat windows; screen
  readers hear "New" before that message). The protocol knows no read position, so the line
  comes from the unread count of the service: it goes above as many of the newest messages of
  others as were unread (`state/catchup.rs`). Once it has found its message it stays there;
  messages that arrive while you read do not move it. While the first unread message is not
  loaded yet the line sits on the first row. Opened again with nothing unread, there is no line.
  Working in the other pane or window again after new messages came there puts it above those.
  The line lives in memory only: nothing is stored.
- **Jump to the first unread message.** Shift+Page Up (in the main window and in chat windows,
  also while the composer has the focus, where it replaces "select one page up"; the date grid of
  the search filters keeps the key for "one year back"), or the button "Jump to the first unread message" above
  the history while the line is above the shown part (Tab reaches it). When the line still sits
  on the first row and older messages exist, they are loaded until the line has found its
  message or nothing older is left.
- **Next unread conversation.** Ctrl+Shift+U (see "Mark as unread").
- **Mark all as read.** The conversation menu has "Mark all in (account) as read", the menu of an
  area tile in the rail (right click, Shift+F10 or the menu key) and of the tile "All" has "Mark
  all as read", and the space bar has "Mark space as read" while a space with unread messages is
  chosen. Each asks first. Confirmed, every conversation of the account, the area, all areas or
  the space (with the spaces below it) that has unread messages or the mark is read: muted ones
  too, blocked accounts are left out. The counts go at once, the marks go with one write of
  `gui.json` (the same atomic write as every settings change), and each service hears of its
  conversations one after the other with the same call as opening one: `Backend::mark_read`,
  and `mark_unread(false)` for a conversation that had the mark where the service holds marks.
  Whether a read receipt goes out is decided by the backend from the account's switch, as when
  you open a conversation (`docs/threat-model.md`, "Data sheets and switches"); the question says
  so. Errors of single calls are dropped like those of the single entry.

## Mute with a duration

The conversation menu has "Mute…" (1 hour, 8 hours, 1 day, 1 week, until I turn it on) and
"Unmute" for a muted conversation.

- Local mutes always work. They count as `muted` in the notification decision
  (`core/notify.rs`, `Incoming.muted`), so a muted conversation is quiet exactly like one the
  service muted; the alarm contacts and keywords break through it the same way, and a
  `never_mute` rule still lifts it. Muted conversations do not count in the account totals and
  the "All" number, and Ctrl+Shift+U skips them.
- A mute ends by itself: the end time is stored (`comfort.mutes`) and a timer, which reads the
  clock the core was started with, removes it at the time.
- Settings > Notifications lists the local mutes with their end, a button to lift each and one
  to lift all.
- Service: where `Capabilities::mute_chats` is true `Backend::set_muted(account, conversation,
  MuteSetting)` is called (`Off`, `Until(ms)`, `Forever`; default `Unsupported`).

| Backend | Mute on the service | Duration |
|---|---|---|
| Matrix | push rule for the room (`set_room_notification_mode(Mute)`); `Off` removes the user rule only when it is a mute | none: `Until` is held for good |
| Telegram | `setChatNotificationSettings` (`mute_for` seconds) | yes, to the second; "until turned on" is `i32::MAX` |
| Talk | notification level 3 (never); `Off` is level 0, or 1 on a server without level 0 | none; needs the server feature `notification-levels` |
| Teams | the conversation property `alerts` | none |

Where the service has no duration (Matrix, Talk, Teams) the mute is held there until the end
time; the application then sends `Off`, so the mute ends while the application runs. The
mute entry remembers that the service took it (`onService`), and only such an entry sends the
`Off`; "Clear all" does the same for every entry. A mute that ends while the application is not
running ends locally at once on the next start and on the service at the next tick of the
timer. A call that cannot be made (no connection, the account not up yet, an error of the
service) does not lose the mute: the entry stays in `gui.json` as ended, is not muted any more,
and every tick tries again until the service took it back. Calls for one conversation run one
after the other and each sends what is wanted when its turn comes, so "1 h" followed quickly by
"Off" ends with the service not muted. Lifting a mute works for a conversation that is gone or
not loaded yet. Nothing is sent for a service without the capability.

## Wire and capabilities

`WIRE_VERSION` is 8: `Request::MarkUnread` and `Request::SetMuted` were added at the end
(`docs/ipc.md`). The capabilities `mark_unread` and `mute_chats` already existed; they are now
set for the backends in the table above.

## Privacy

A damaged entry in `gui.json` (an end time that is missing, not a number or not positive) is
dropped; only an explicit `null` means "until turned off". While the panic lock is on the
interface gets no mute list.

`gui.json` holds the conversation keys (`account|conversation`), the end times and the
emoji; no message text and no names. No host is contacted for any of this beyond the calls the
service already gets for a mute or a mark.
