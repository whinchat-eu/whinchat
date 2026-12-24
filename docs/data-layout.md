# Where each account keeps its data

Every account has a folder of its own, so the sandbox of its backend host
(`docs/sandbox.md`) can be given exactly that folder and no other account's. Names
are profile names (`valid_profile_name`, `valid_file_profile_name` in
`whinchat_protocol::paths`); `<config>` and `<data>` are `$XDG_CONFIG_HOME/whinchat`
and `$XDG_DATA_HOME/whinchat`.

| Backend | Folder per profile | What is in it |
|---|---|---|
| Corporate | `<config>/profiles/<p>` (the first account: `<config>` itself) | configuration, staging, caches of the backend |
| (all) | `<data>/mentions-seen.json` beside the drafts file | the "@ me" view's seen marks: account keys, conversation ids and times, never a text or a name (`docs/conversations.md`) |
| (all) | `<config>/gui.json`, key `comfort` | mutes on this computer (conversation key and end time, and whether the service holds the mute too; one that has ended but not yet been taken back on the service stays, expired, until it was), conversations marked as unread, the emoji used last. Bounded: 500 mutes and 500 marks; the file is read up to 2 MiB. Local only: not in the settings export, removed by "Delete all local data" and, per account, when the account is removed (`docs/comfort.md`) |
| (all) | `<config>/gui.json`, key `focus` | the focus profiles and the run that is on: profile id, start and end time, the account ids still to be set, the status each account had before (to put it back), and for a status for several accounts (key `active.adhoc`) the status and the chosen account ids; at most 16 profiles, lists of 200. No message, name or text of a conversation. Local only: not in the settings export (`docs/contacts-focus.md`) |
| (all) | `<config>/gui.json`, key `windows` | which conversations are open in windows of their own and where: account and conversation ids and numbers only, at most 32 entries, never a title or a text. Local only; removed like the key above (`docs/windows.md`) |
| (all) | `<data>/drafts.bin` (sealed), the `reply_to` of a draft | the quoted message of an unsent reply as a small JSON text (`{"id","sender","preview"}`, at most 2 KiB; a longer one is dropped, not cut). It holds a sender name and a preview of a message, so it is sealed like the draft text and goes with it. The conversation list learns only which conversations have a draft (the keys, in memory), never the text. The file and its key are deleted by "Delete all local data" and by every panic lock |
| (all) | `<data>/quick.bin` (sealed, key `cache:quick-v1` in the keyring) | the reply-later marks, the bookmarks and the text snippets (name, an optional abbreviation, text); what each list holds and its limits are in `docs/quick-access.md`. Local only: not in the settings export, removed by "Delete all local data" |
| Talk | `<config>/talk/<p>` | `profile.json` (server address, no secret), `staging/` |
| Matrix | `<config>/matrix/<p>` and `<data>/matrix/<p>` | `profile.json` (server address, no secret); the encrypted SDK store, `staging/` |
| Mattermost (`teamserver`) | `<config>/teamserver/<p>` | `profile.json` (server address, no secret), `staging/`; the token is in the keyring only (`teamserver:<p>`) |
| Telegram | `<data>/telegram/<p>` | `profile.json` (marker, no secret), `db/` (TDLib's encrypted database and files), `staging/` |

Passwords, tokens and database keys are in the keyring, never in these folders. One
exception, an explicit opt-in: a Corporate account keeps its tokens in its `config.toml`
(mode 0600, not encrypted) when `WHINCHAT_NO_KEYRING=1` is set, or when there is no keyring
and its configuration has `allow_token_file`. The other backends keep a secret in memory only
when there is no keyring.
`<backend>/` itself holds nothing but the profile folders and three bookkeeping files
of the move below (`.layout-2`, `.layout.lock`, and while a move runs `.layout-journal`);
no host can read it. The sandbox also makes `<backend>/<p>` in cache, state and runtime
folders when a host starts (empty unless the backend uses them there).

## The move from the shared layout

Versions before this one kept the sign-in file of every Talk, Matrix and Telegram
profile in one folder per backend (`talk/<p>.json`, `matrix/<p>.json`,
`telegram/<p>.json`), the Talk staging folders in `talk/staging/<p>`, the Matrix ones
in `<data>/matrix/staging/<p>`, the Telegram staging folders in `<data>/staging/<p>`,
and TDLib's database in `<data>/profiles/<p>/telegram-db`. The first start of a
version with the new layout moves all of it. This happens in the interface (and, as
a second guard, in the supervisor before any host of the backend starts), never in a
sandboxed host: a host must not see the old layout.

For each of Talk, Matrix and Telegram (`whinchat_protocol::layout::ensure`):

1. **Copy.** The old layout is copied whole to `<backend>.pre-migration-<n>` next to
   it (`<n>` = 1, 2, ...; in `<config>` and in `<data>` when both hold something), with
   folders 0700 and files 0600. Links are copied as links and never followed; pipes and
   sockets are skipped. The copy is compared with the original before anything moves.
   For Telegram the copy holds the old shared folder, the staging folder and the
   database folders (this can be large). The free space is checked before the copy
   begins (the files rounded up to whole blocks); when it is too small, or the disk
   fills up during the copy anyway, the move stops here, the half copy is removed and
   nothing has changed.
2. **Journal.** The planned steps are written to `.layout-journal` in the backend's
   folder (0600, written whole and synced).
3. **Rename.** Each file or folder is renamed to its new place: a rename, not a copy
   followed by a delete, so a file is always at the old or at the new place, never
   half way. A file that is group- or world-readable is made 0600, a folder 0700.
   A file that is read-only stays read-only. Names that are not profile names, links
   and anything else that is not a plain file or folder are left where they are (they
   are in the copy).
4. **Marker.** When every step is done and checked, `.layout-2` is written, as the
   last step, and the journal is removed. With the marker present the check at each
   start is one `stat`.

A crash at any step is resumed from the journal at the next start (tested with a
process killed by `SIGKILL` at every step). A failure (for
example a read-only folder, a full disk, a file that cannot be read) rolls the
renames back, restores from the copy whatever is missing, removes the copy it made
once the old layout is whole again, and reports an error of the backend through the
usual channel: the interface prints it and the accounts of that backend show an error
instead of starting. Nothing is changed in that case, and the move is tried again at
the next start (only once per run of the program). Two processes at once are kept
apart by a lock file.

### The copies

The program never deletes `<backend>.pre-migration-<n>` by itself, and shows nothing
about it. Once you have used the new version for a while and everything is as it
should be, you can delete these folders (they hold the same data as your accounts, so
treat them as private files). "Delete all local data" removes them too. They are
outside every host's reach.

### Going back to an older version

An older version does not know the new layout: it would find no accounts. To go
back, first rename the folder `<backend>` (for Telegram also `<data>/telegram`) to a
name of your choice, so nothing of the new layout stays in its place; then move the
contents of the matching `<backend>.pre-migration-<n>` folder back (for Telegram also
`<data>/profiles/<p>/telegram-db` and `<data>/staging`, which are in the copy under the
same relative paths). With the new layout left in place, a later start of the new
version finds the new places taken and stops the move at every start. Changes made
after the move (new accounts, new messages stored by the backend) are not in the copy.

A folder that carries the marker of a later layout (`.layout-3` and up) was moved on
by a newer version: this version does not touch it and the accounts of that backend
show an error.

### What is not moved

The corporate backend is not changed. The message cache, drafts, settings and plugins
of the interface are not part of this layout.

## When the profile does not open

Every check below changes nothing it cannot undo, and says what happened. The messages of
a start that ends go to the standard error output (start Whinchat from a terminal to read
them).

| Situation | What Whinchat does | Way back |
|---|---|---|
| A second start on the same profile (same `<config>`) | The second program ends at once with "Whinchat already runs with this profile". The first keeps a lock on `<config>/.instance.lock` for as long as it runs; the system drops it when the program ends, also after a crash. | Use the open window, or end that program first. |
| A profile saved by a **newer version** (the account store `gui-accounts.json`, a part of `gui.json` or `rules.json` with a higher `version`, a sealed file with a higher number in its magic, such as `WCDRAFT3`, or a layout marker `.layout-3`) | The start ends with "This profile was saved by a newer version of Whinchat (file)"; nothing in the profile is changed. For a layout marker the accounts of that backend show an error instead. | Start the newer version again. To use this version anyway, restore a copy of the profile made with it (see below). |
| The file `gui-accounts.json`, `gui.json`, `privacy.json` or `netconf.json` cannot be read (cut, not JSON, too big, no permission) | It is moved aside unchanged as `<name>.unreadable` (`.unreadable-2`, ... when that exists), the defaults are used, and the window says so. The accounts themselves are still found (they come from the backends); their labels, colours and areas, or the settings, start from the defaults. | Repair the file (or give it back its permission), end Whinchat, and rename it back over the new one. "Delete all local data" removes the copies. |
| A sealed file (`drafts.bin`, `pgp-keys.bin`, `mls-state.bin`, `quick.bin`, `scheduled.bin`, `contacts.bin`) cannot be read (no permission, too big) | Its status is `unreadable` and nothing is written over it until it can be read again (each write first tries to read it). The OpenPGP key list and the MLS state move it aside as `<name>.unreadable` instead, as in the next row. | Give the file back its permission; the next start (or write) reads it. For the key list and the MLS state, also rename the copy back. |
| A sealed file does not open (altered, cut, of another kind, its key is no longer in the keyring) | It is never read as plain text. Its status is `unreadable`, and it is set aside as `<name>.unreadable` (`.unreadable-2`, ... when that exists; an earlier copy is never replaced), so a key that is only out of sight for now (another keyring database open) can still open it later. The next change of that list starts a new file. While a set-aside `scheduled.bin` exists, the files of the scheduled messages are kept. "Delete all local data" removes the copies. Nothing else of the profile is affected. | Put back the keyring entry, end Whinchat, and rename the copy back over the new file. |
| `pgp-keys.bin` is missing while the keyring says one was written | See [pgp.md](pgp.md): nothing is written or encrypted until the copy is back or you start with an empty list. | Put the copy back and restart. |
| The disk is full, or the data folder cannot be written | Changes stay in memory, and the window says "Your changes could not be saved to the disk". Files are written whole (a new file, then a rename), so a full disk never leaves half a file. | Free some space; the next change writes everything. |

The tests: `core::tests::damaged` (every sealed and settings file cut, filled with noise,
emptied, of another kind, without permission), `core::profilecheck` (second program,
newer files), `layout::tests` (full disk, killed process, newer layout) and
`core::tests::upgrade` (profiles of the earlier development states, `testdata/profiles`).

### A copy of the whole profile, and going back to an older version

The settings export ([backup.md](backup.md)) holds the settings and the account list, never
messages, keys or sign-ins. A copy of everything is a copy of the folders, made while
Whinchat is not running:

```sh
tar -C ~ -czf whinchat-profile.tar.gz .config/whinchat .local/share/whinchat \
    .local/state/whinchat .cache/whinchat
```

The keys that seal the files are in the system keyring (entries `whinchat` / `cache:*`, and
the sign-ins of the accounts); a copy of the folders without the keyring opens with the
sealed files `unreadable`. A file copy that is older than the keyring's write counter is
shown as `rolled-back` and not used (that is the protection against an old copy put back
by someone else).

To go back to an older version: end Whinchat, move the current folders aside, unpack the
copy that was made with the older version, and start the older version. Changes made
with the newer version since the copy are not in it. Versions before this one have none of
the checks above: they may read a newer profile only in part and write it back without the
rest, so never start an older version on the folders a newer one has used.
