# Contacts, focus profiles and alarm mode

Three front end features that work across all accounts. They live in the core of the
front end (`crates/whinchat-gui/src/core/`: `contacts/`, `focus.rs`, `alarm.rs`,
`hub/contactbook.rs`, `hub/focusmode.rs`); the backends know nothing about them. Nothing here
is uploaded, synced between devices or written back to a service.

## Unified contacts

One person often has an account on several services. The contact book lets you treat them as
one contact (name, colour, notes) and see all their accounts and conversations in one place.

- **Where.** The contacts button in the rail, Ctrl+Shift+C, or "Show contact" in the menu of a
  message of somebody else (it opens the contact of the writer).
- **Where the people come from.** Direct chats (one person per conversation) and the writers
  seen in conversations that are open. No backend is asked for its whole address book. An
  address or a number is shown only where a backend already exposes it.
- **Merging is always your decision.** "Join with …" on a contact, or "Join" on a suggestion.
  Nothing is joined by itself, ever.
- **Suggestions** are hints in their own tab: the same name, the same address or number (where a
  backend exposes one), a similar user name or a similar name, only between *different*
  accounts. "Not the same person" remembers the pair (it is not suggested again; "Show the
  dismissed suggestions again" brings them back). A merge clears the dismissals inside it.
- **Unmerge is lossless.** "Separate" gives one account back with the name and the notes it had
  before it was joined; "Separate all" dissolves the contact. Nothing else changes.
- **Open conversation** per account goes to the conversation of that account.
- **Search and mentions.** The unified list also feeds the people search of the mention
  completion (so it finds a person by any of their names, also where a backend has no people
  search). Messages in the global search are unchanged.

### Storage

`<data>/whinchat/contacts.bin`, encrypted like the drafts: XChaCha20-Poly1305, a random data key
that lives in the keyring entry `cache:contacts-v1`, the file magic `WCCONTA1` as associated
data, written atomically with mode 0600. Without a keyring the book stays in memory only (the
dialog says so) and is lost on exit. The file holds only what you made: the contacts you
joined, renamed, coloured or annotated, and the dismissed pairs; a person you did not touch is
not stored. It is removed by "Delete all local data"; signing out of an account removes that
account's identities from the book. It is **not** part of the settings export (the export lists
allowed keys only; a test checks it).

## Focus profiles

A profile is a named set of choices:

- a **status** to show (available, busy, do not disturb, away, be right back, or "do not change
  my status") on all or on chosen accounts,
- what is **muted** while it runs: accounts, areas, single conversations,
- what may still **notify**: all (except the muted), only alarm contacts and keywords, or
  nothing at all (not even the alarm),
- an optional **auto end** after N minutes,
- an optional weekly **schedule** (days and times, local time, same editor as the notification
  schedule of an area).

A profile starts by hand (sidebar menu under the own status, tray menu, Ctrl+Shift+F which ends
the running profile or opens the menu, or the settings page) or by its schedule when you wrote
one. Without a schedule it never starts by itself.

### The status, and what is skipped

The status goes out through the same path as the status you set by hand, only to accounts

- whose service has a status feature (capability `presence`),
- where the "Status" feature is not switched off in the account's data sheet (privacy), and
- that are not blocked.

Every skipped account is listed with its reason on the profile card ("This service has no
status", "Status is switched off for this account", "Account is blocked"). An account that is
not connected yet is retried every few seconds while the profile runs.

### Ending restores the previous status

On start the app notes, per account, the status you had set by hand in Whinchat (or "automatic",
which gives control back to the service). Ending the profile - by hand, by the timer, by its
schedule or when the app starts and finds one that ran out - puts exactly that back. If you
change the status of an account by hand while a profile runs, the profile lets go of that
account once the service has taken the new status: it stays, while the profile runs and after its
end. If the service does not take it (the account is offline, for instance), the profile keeps
the account and puts the old status back at its end. A status that was set
elsewhere (another device) is not known to Whinchat and is not restored; the service decides
then.

The running profile survives a restart (the state is in the settings file). After the start its
status is set again on every account it had changed, as each account comes up (a service may
have reset it meanwhile). A profile whose end passed while the app was closed is ended at the
next start; an account that is still starting, or is there but not connected yet, gets its status
back once it is up. An account that does not start - signed out in the meantime, its sign-in ran
out, or no longer allowed by the organisation's policy - is skipped and keeps what the service has;
the profile does not wait for it, so scheduled profiles start again.

## Status for several accounts

The status menu at the top of the left bar has "For several accounts…", and the command palette
(Ctrl+K) has "Set a status for several accounts". The dialog sets one status on the accounts you
choose until a time: 30 minutes, 1, 2 or 4 hours, or tomorrow 08:00 (local time; as for "reply
later", chosen between midnight and 08:00 it is 08:00 of the next day, not of the same day).

- Every account is listed. All that can show a status are chosen at the start; switch off the
  ones that should keep theirs. An account that cannot show it is greyed out with the reason,
  the same as for a profile: "This service has no status" (Telegram), "Status is switched off
  for this account" (privacy), "Account is blocked".
- When the time is up, each account gets back what it had before, as for a profile (also after a
  restart, also when the time passed while the app was closed). The focus menu shows "Status:
  … until …" with "End the status now", and Ctrl+Shift+F ends it as well.
- It works like a profile without a name: it mutes nothing and leaves the notifications as they
  are. It replaces a focus profile that runs (the dialog says so); the accounts it does not cover
  get their status back at once. While it runs, a scheduled profile does not start.
- It is not passed on by the status sync: an account that follows another but was not chosen
  keeps its status.
- "All accounts" in the status menu (no account selected) skips the accounts that cannot show a
  status instead of reporting an error for them.

Profiles are stored in `gui.json` (the normal settings file) and are **not** part of the settings
export or import.

## Alarm mode

Off by default. When on, only what you add breaks through:

- **contacts** (a unified contact, so every account of it) and single **accounts of a person**,
- **keywords**: plain words, case-insensitive, optionally whole word only. No patterns or regular
  expressions (the text is only searched; the first 16 KiB of a message at most).

A message that matches notifies with the title "Alarm: …" and, if you chose so, asks the desktop
for an alarm sound and urgent priority (whether it sounds is up to the desktop). It breaks
through: do not disturb status, muted conversations and areas, areas switched off, notification
schedules and quiet hours, the pause, and focus profiles - except a profile with notifications
"None". It does **not** break through for the conversation you are looking at, for blocked
accounts or for your own messages. The setting "no message text in notifications" still applies
(the alarm shows only the title then). "Test alarm" shows one test notification the same way.

Matching is a pure function (`core/alarm.rs`) with fixed limits (200 contacts, 200 senders, 50
keywords of 64 characters). Fuzz targets: `gui_alarm_focus` and `contact_book`.

## Privacy summary

| What | Where | Leaves the device |
| --- | --- | --- |
| Contact book | `contacts.bin`, encrypted | never |
| Focus profiles, alarm settings | `gui.json` | never (only the chosen status goes out, as when set by hand) |
| Status for several accounts (status, chosen account ids, end time, what to put back) | `gui.json`, key `focus` | never (only the chosen status goes out, to the chosen accounts) |
| Suggestions | computed in memory | never |
| Which chats were in windows of their own, and where (ids and numbers only, `docs/windows.md`) | `gui.json` | never |
