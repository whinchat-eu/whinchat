# Keyboard shortcuts

The shortcuts are fixed (they cannot be changed), except the panic lock. The same list is in the app:
Ctrl+/ or ? (also in the settings under General, "Show keyboard shortcuts").

| Keys | What it does |
|---|---|
| Ctrl+K | Command palette and quick switcher: type a few letters of a conversation, its account or its last message (fuzzy, all accounts), or of a command (settings pages, pause notifications, reply later, bookmarks, snippets, search, calendar, areas and accounts). `>` first shows commands only, `@` first direct chats only. Up and Down choose, Enter opens or runs, Esc closes. While it is open it shows the area "All"; closing it without a choice puts your area back (`docs/quick-access.md`) |
| Ctrl+Shift+M | Open the list of messages that mention you ("@ me") |
| Ctrl+Shift+L | Reply later: mark the open conversation, with an optional reminder |
| Ctrl+Shift+B | Open the list of bookmarks |
| / | In an empty composer: a list of your text snippets. Type an abbreviation or a part of the name, Up and Down choose; a preview shows the text with its placeholders filled in, Enter puts exactly that into the composer (it is never sent from there), Esc closes |
| Ctrl+F | Search conversations and saved messages: type three or more characters to search the saved messages of all accounts (Down moves to the results, Enter opens the message); fewer filter the conversation list |
| Ctrl+Shift+C | Open the contacts of all accounts |
| Ctrl+Shift+F | End the running focus profile (or the status for several accounts), or open the focus profile menu |
| Ctrl+, | Open the settings |
| Ctrl+/ or ? | Show the shortcuts (`?` only when no text field has the focus) |
| F1 | Open the help (offline: first steps, what the padlocks mean, what is new). It rests under a dialog like the other keys. F1 cannot be the panic key or the push-to-talk key |
| Esc | Close a dialog or the quick switcher; in a narrow window leave the history and go back to the list |
| Ctrl+Alt+L | Panic lock: covers the window, empties the views and drops the keys from memory. The key can be changed in the settings under Security; it works while a Whinchat window has the focus (the tray menu has "Lock" too). Combinations that the app or the text field uses (Ctrl+B/I/U/E/W/K/F/A/C/V/X/Z/Y, Ctrl+1…9, Ctrl+Shift+C/F/L/B/M/U/N/K/X/Z, Ctrl+Alt+A/D/H/M/V, F1, F5, F6) are refused as the key |
| Alt+Up, Alt+Down | Previous or next conversation in the list (in the pane you work in) |
| Ctrl+Shift+U | Next conversation with unread messages (muted ones are skipped) |
| Shift+Page Up | Jump to the first unread message of the conversation you work in (the line "New"); older messages load until it is there (`docs/comfort.md`). In the message list and in the composer too (there it is not "select one page up"; Shift+Up and Ctrl+Shift+Home still select). The date grid of the search filters keeps Shift+Page Up for "one year back". The button "Jump to the first unread message" above the history does the same |
| Ctrl+1 to Ctrl+9 | Switch area: 1 is All, 2 the first area, and so on |
| F6, Shift+F6 | Move the focus between areas, list, messages and composer (and the same of the second pane); Tab moves within a part |
| Enter | Send the message (default) |
| Shift+Enter | New line (default) |
| Ctrl+Enter | Send the message; always works. With the setting "Ctrl+Enter sends" Enter breaks the line instead |
| Ctrl+Up, Ctrl+Down | In the message list: choose the previous or next message (the message cursor). Then Enter or the menu key opens its menu (reply, edit, react, copy, save a file, open a link, delete), R replies, E edits your own message, Delete deletes it (after a question), Esc leaves the cursor |
| L, B | On the message cursor: reply later, bookmark that message |
| Q | On the message cursor: quote the message (or the part you selected) into the composer |
| Up | In an empty composer: edit your last message (Esc cancels); with text in the field Up moves the cursor |
| Ctrl+B, Ctrl+I, Ctrl+U, Ctrl+E | In the composer: bold, italic, underline and code around the selection (or an empty pair to type into) |
| Ctrl+Shift+X, Ctrl+Shift+C | In the composer: strike-through and code around the selection; here Ctrl+Shift+C is not the contacts (`docs/formatting.md`) |
| @ and a name | In the composer: a list of people appears; Up and Down choose, Enter or Tab inserts the name, Esc closes the list |
| Esc | In the composer while you answer or edit a message: cancel it |
| Ctrl+Alt+Right | Open the highlighted conversation of the list in the split view (second pane) |
| Ctrl+Alt+Left | Close the split view |
| Left, Right | Move the divider of the split view by 5 % (divider focused with Tab) |
| Shift+F10 or Menu key | Context menu of the focused conversation (open in split view, open in new window, reply later, mark as unread or read, mark all of the account as read, mute, unmute) |
| Shift+F10 or Menu key on an area tile | Menu of the area: mark all as read (after a question), rename, delete; the tile "All" has only "Mark all as read" |
| Ctrl+Shift+N | Open the conversation in a window of its own; in a chat window: move the chat back into the main window |
| Ctrl+W | In a chat window: close it |
| Ctrl+Tab, Ctrl+Shift+Tab | Next or previous window of the program (main window and chat windows) |
| F6, Shift+F6 | In a chat window: messages and composer in turn |

Chat windows (`docs/windows.md`) have the keys of the message view and composer too; the keys
of the main window that work with the list (Alt+Up, Ctrl+K, ...) belong to the main window.

The buttons beside the composer (attach a file, emoji) and in the message list can be
reached with Tab (composer) or through the message menu (list); the emoji picker has a
search field, arrow keys in the grid, Enter inserts, Esc closes.

### Calls

| Key | What it does |
|---|---|
| Ctrl+Alt+A | Accept the ringing call (as the kind it is: video stays video) |
| Ctrl+Alt+D | Decline the ringing call |
| Ctrl+Alt+H | Hang up the running call |
| Ctrl+Alt+M | Mute or unmute the microphone of the running call |
| Ctrl+Alt+V | Turn the camera on or off |
| Enter, Esc | In the ring window: Enter accepts, Esc silences the ring and leaves the call in the call list |
| Esc | In the small call window: back to the big one |
| Push-to-talk key | The key you choose in the settings under Calls; works while a call window has the focus (`docs/calls.md`) |

All buttons of the ring and the call window can be reached with Tab; the call list opens
from the phone button in the rail or from the command palette ("Calls").

### Picture viewer and voice messages

| Key | What it does |
|---|---|
| Click on a preview | Open the picture in the viewer |
| + or =, - | Zoom in, zoom out (the mouse wheel and a pinch do the same) |
| 0, 1 | Show the picture whole, show it at 100 % |
| Arrow keys | Move a picture that is larger than the window; when it fits, Left and Right show the previous and next picture |
| Page Up, Page Down, Home, End | Previous, next, first, last picture |
| Esc | Close the viewer |
| Left, Right on a voice message's waveform | Seek back or forward by five seconds |
| Space or Enter on the speed button | Speed 1x, 1.5x, 2x |

New conversation (Ctrl+N) is not offered: the backend contract has no way to
start a conversation yet.

## Calendar

The calendar view is read only and lists the appointments of all accounts that
have a calendar. Open it with the calendar button in the rail or Ctrl+Shift+K.

| Key | Action |
|-----|--------|
| Ctrl+Shift+K | Open the calendar |
| Left, Right | Previous / next week or day range |
| T | Jump to today |
| W, A | Week view, agenda view |
| Up, Down | Move through the appointments |
| F5 | Read the calendars again |
| Esc | Close the calendar (dialog default) |

## Split view

Two conversations side by side, also of different accounts. Open one with the
context menu of a list row ("Open in split view") or Ctrl+Alt+Right. The pane you
work in (focus, click, F6) carries an accent bar in its header; a conversation
chosen in the list opens in that pane. Only the conversation in the pane you work
in counts as read. Below a window width of 980 px (scaled with the text size) the
window shows the single view again. The settings keep whether the split view is on
and the width ratio, not the conversations.
