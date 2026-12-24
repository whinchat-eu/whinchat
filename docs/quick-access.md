# Quick access: reply later, bookmarks, text snippets, command palette

Four small features that help you get around fast. All of them are local: nothing is sent to
any service, and none of them changes the read state, the pinned or saved messages or any
other data of an account.

## What is stored

One file, `<data>/quick.bin` (mode 0600), sealed with XChaCha20-Poly1305 under a key of its
own in the system key store (entry `cache:quick-v1`). The associated data binds the file's purpose
(`WCQUICK1`). The file holds three lists:

| List | Content | Limit |
|---|---|---|
| Reply later | account, conversation, optionally a message id, the title of the conversation, the due time, whether it was announced | 500 |
| Bookmarks | account, conversation, optionally a message id, title, your note, one tag; **a short excerpt and the sender only when you tick "keep a copy"** (280 characters at most) | 2000 |
| Snippets | name, optionally an abbreviation, and text | 200 |

Without a key store the lists live in memory only and are gone when the program ends
(status `memory`). A file that does not open (damaged, wrong key) is left alone until you
save the next change (status `unreadable`). A file that is older than the counter kept in the
key store (a copy that was put back) is not trusted (status `rolled-back`), like the message
cache (`docs/cache.md`).

"Delete all local data" removes the file and its key. Removing an account removes its marks
and bookmarks. The key can be replaced with `Core::quick_rotate_key()`; the new key is
written under a second entry first, so a crash in the middle loses nothing. The settings
export does not contain these lists.

## Reply later

Mark a conversation (or a message of it) that you want to answer later:

- message menu "Reply later…", the conversation list menu, the clock button in the message
  header, or Ctrl+Shift+L for the open conversation;
- presets: in 1 hour, in 3 hours, this evening (18:00), tomorrow morning (08:00), a date and
  time of your own, or no reminder at all (only the mark);
- the reminder is a notification at the due time. It follows the rules of the notifications:
  the pause, quiet hours, the area switched off, the account's presence. If the pause holds it
  back, it is tried again every few seconds until it can be shown. If you are looking at the
  conversation, nothing is shown; the mark stays. With "hide content" or while the panic lock
  is on, the notice does not name the conversation; a reminder that is still on the screen is
  withdrawn at the lock. With a keyring the lists leave the memory at the lock, and a reminder
  that falls due meanwhile comes after the unlock (`docs/privacy-features.md`). A reminder
  never contains message text. More than three at once become one notice. A click on a notice
  opens the conversation;
- a marked conversation shows a clock in the list (filled when it is due), and a bar above
  the messages with "Snooze" and "Done";
- the list (rail button with the number of due marks, or the palette) is sorted by due time:
  open, jump to the message, snooze, done. Tab and Shift+Tab go through all rows in order and
  scroll the row with the focus into sight;
- the mark goes away when you send a message in that conversation or press "Done". A message
  you send from another device does not clear it (the core does not see it).

## Bookmarks

Bookmark a message or a conversation (message menu "Bookmark…", the bookmark button in the
header, key B on the message cursor, the palette) with an optional note and tag. The list
(rail button, Ctrl+Shift+B) has a search over note, tag and title, filter chips for tags and
accounts, and jumps to the message in its conversation. Bookmarks are independent of the
server's saved and pinned messages. By default a bookmark is a reference only; "Keep a copy"
adds a short excerpt and the sender's name, and can be switched off again at any time.

## Text snippets

Named texts with placeholders: `{date}` (2026-12-21), `{time}` (09:05), `{name}` (the other
person of the conversation, or its title) and `{me}` (your name in the account). `{{` and `}}`
give literal braces; anything else in braces stays as typed. Values are cleaned of control and
direction-changing characters, the result is cut to 16 KiB. No nesting, no code, no lookups.

- Manage them in Settings, "Snippets" (add, edit, remove; import and export as a JSON file
  through a file dialog that you open; nothing is read or written without it).
- An abbreviation is optional: a short word without spaces, 16 characters at most, unique
  among your snippets (case folded). A leading `/` is dropped. Save refuses a bad or a taken
  one; an import keeps the snippet and drops an abbreviation that another snippet already has.
- Insert one: type `/` in an empty composer, use the snippet button beside the composer, or
  the palette entry "Insert a text snippet". In the list, type the abbreviation or a part of
  the name: an exact abbreviation comes first, then abbreviations that start with what you
  typed, then names. Below the list the chosen snippet is shown with its placeholders filled
  in (the preview). Enter, the "Insert" button, a click on the snippet that is already chosen
  or a double click puts exactly that text into the composer; the first click only chooses.
  Nothing is ever sent from the list: you send the message yourself.
- The export file (`"format": "whinchat-snippets"`, `"version": 1`) holds `name`, `text`
  and `abbr` (only for a snippet that has one). Files without `abbr` still import.
- Older builds read `quick.bin` and export files with abbreviations, but ignore them: if you go
  back to an older build, its next save drops the abbreviations, the snippets stay.

The expander, the checks and the import reader are pure functions with a fuzz target
(`quick_snippet`).

## Command palette (Ctrl+K)

Ctrl+K opens the quick switcher, which is now also a palette: type to find conversations and
commands together. `>` at the start shows commands only, `@` direct chats only (for "new
message to a person": the backend contract cannot start a conversation yet, so it opens the
list of people you already chat with). Up and Down choose, Enter runs, Esc closes. The fuzzy
matcher (`core/quick/fuzzy.rs`) folds case and Latin accents and prefers prefixes, consecutive
letters and word starts.

Commands: switch conversation, open each settings page (also Snippets), pause and resume
notifications, jump to an area or an account, open reply later, bookmarks and snippets, search
messages, open the calendar, new message to a person, show the shortcuts, set a status for
several accounts (`docs/contacts-focus.md`). Commands that need
something (an open conversation, an account, the calendar) are only listed while it is there.

### Registry for other features

`core::quick::CommandRegistry` holds the commands. A feature registers its own after
`Core::start`:

```rust
core.register_command(Entry::new("focus.work", "cmd-focus-work", handler)
    .when(|ctx| ctx.has_accounts));
```

`Entry::new(id, title_key, handler)` takes a key of `gui.ftl` for the title and looks the
words to find it by in `<title_key>-keywords`; `Entry::fixed` and `Entry::named` take text
that is already translated. The handler returns `Outcome::Core(Command)` (dispatched) or
`Outcome::Ui { action, arg }` (published as `Quick.uiActionJson`, which `Main.qml` handles:
`settings`, `area`, `account`, `later`, `later-add`, `bookmarks`, `bookmark-add`, `snippets`,
`search`, `calendar`, `people`, `shortcuts`). Ids are unique; the registry holds 512 entries
at most. `CommandRegistry::register_provider` adds a function that lists entries on demand
(the area and account commands use it).

## Interface contract

See `docs/gui-contract.md`, "Quick access". The shortcuts are in `docs/shortcuts.md`.
