# Chat windows

A conversation can have a window of its own, next to the main window. Useful for a second
screen, or to keep one chat in sight while you work in another.

## Opening and closing

| How | What happens |
|---|---|
| Context menu of a conversation in the list ("Open in new window"; Shift+F10 or the menu key on the focused row) | The conversation opens in a new window |
| The window button in the header of a conversation | Same |
| Ctrl+Shift+N in the main window | The conversation of the pane you work in opens in a new window |
| Command palette (Ctrl+K), "Open this conversation in a new window" | Same |
| Ctrl+Shift+N in a chat window | The chat moves back into the main window and the window closes |
| Ctrl+W, the close button of the window, or the X in its header | The window closes; the conversation is in the list again (it is not selected) |

A conversation is in one place only. Opening it in a window takes it out of the panes of the
main window (first or second pane). Choosing a conversation that already has a window (in the
list, the quick switcher, a search hit, the contacts, a notification) brings that window to the
front instead of opening it a second time; a jump to a single message of a search hit is not
made in the window. At most **8** chat windows are open at once; "Open in new window" is greyed
out in the list menu when all are used (a chat that has a window can still be chosen).

Closing the main window quits the program, also while chat windows are open, unless the
program stays in the tray (then the chat windows stay too). The panic lock hides the chat
windows and empties them, the message field too; they come back with their messages after
the unlock, without the draft, which the lock deletes.

## What a window holds

The same message view and composer as the main window, bound to one conversation: its own
message list, scroll position, "older messages" loading, quote or edit state, and attachments
in flight. The draft is the one of the conversation (the core keeps it, encrypted, per
conversation), so it is the same text wherever the chat is shown. Unread counters, the tray and
the badge are the program's and do not depend on windows. Dialogs a window needs (security
details, people, reply later, bookmarks, shortcut help) open inside that window; the contact
card and the verification of a person open in the main window, which then comes to the front.

Pinned messages, threads and polls work in a window of its own as in the main window: the pin
line above the history (a click jumps to the pin **in that window**; a pin that is not loaded
there is not opened in the main window), the poll button and the poll dialog, "Reply in thread" and
the thread chip, and the thread panel. The core holds one thread at a time, and it shows in the
window that shows its conversation: beside the messages in a chat window (over them when the window
is narrower than 640 px), in the main window for a chat that has no window. Closing the window closes
its thread.

## What counts as read

Only the conversation of the window you are working in counts as read: a message is marked
read when its window is **active and not minimised**. A window that is open but not in focus
shows new messages, but they keep counting as unread (and notify) until you work in the window.
A chat window that is restored at the start is not in focus either, so restoring never marks
anything as read. A notification for a chat with a window brings that window to the front and
leaves the main window alone. While any window of the program is active, notifications are not
shown for what is open in the window you work in (as in the main window).

## Position, size and restore

The settings file (`gui.json`) keeps, per conversation that ever had a window, the position and
size (device independent pixels) and whether it was open when the program ended. At the next
start the open ones come back as soon as their account has its conversation list, at the same
place; the position is moved into the screens that exist now (a monitor that is gone is
handled: a window that is mostly off every screen is centred on the first one, and a window
bigger than its screen is cut to it). The setting **Restore chat windows** (Settings, Display,
on by default) switches the restore off; with it off the list of open windows is cleared at the
start, so nothing comes back by surprise when it is switched on later. A window you close with
Ctrl+W or the close button is not restored; a window that closes because the program ends is.
At most 32 conversations are remembered; closed ones with only a position are dropped first.

Privacy: the file holds account and conversation **ids** and numbers, never a title, a name or
text. As the ids name conversations of this installation, the list is handled like the focus
profiles: it is not part of the settings export (and an import keeps what is there), it is
removed with "Delete all local data", and an account that is removed takes its entries with it.
A demo run (`--demo`) has no settings file and remembers nothing.

## Keyboard

| Keys | Where | What |
|---|---|---|
| Ctrl+Shift+N | main window | Open the conversation of the pane in focus in a new window |
| Ctrl+Shift+N | chat window | Move the chat back into the main window |
| Ctrl+W | chat window | Close the window (Ctrl+W does nothing in the main window) |
| Ctrl+Tab, Ctrl+Shift+Tab | every window | The next or previous window of the program (the main window counts when it is shown) |
| F6, Shift+F6 | chat window | Messages and composer in turn (the main window cycles areas, list, messages and composer) |
| Ctrl+/ or ? | chat window | Shortcut help |
| Esc | chat window | Closes the dialog, the emoji picker, a quote or edit, or leaves the message cursor; it never closes the window |

The title of each window is its accessible name: "Chat: <name of the conversation>" for a
chat window, "Whinchat" (with the unread count) for the main window.

## Demo and screenshots

`whinchat --demo --screenshot out.png --open 0 --view chatWindow` opens the first conversation in
a window and saves a picture of that window.

## Internals

`core/state/windows.rs` holds the windows (a list of panes like the second pane of the split
view; messages are not duplicated: each conversation is in exactly one list), `core/hub/windows.rs`
the commands and the restore, `core/winprefs.rs` what the settings file keeps. The bridge has
the QML singleton `Windows` and the list model `WindowMessagesModel` (`bridge/windows.rs`); the
windows are `ChatWindow.qml`, built by `ChatWindows.qml` from `Windows.idsJson`; the clamp of a
remembered place is `WindowGeometry.js`. Contract: `docs/gui-contract.md`.
