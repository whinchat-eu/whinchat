# Where each account keeps its data

Every account has a folder of its own, so the sandbox of its backend host
(`docs/sandbox.md`) can be given exactly that folder and no other account's. Names
are profile names (`valid_profile_name`, `valid_file_profile_name` in
`whinchat_protocol::paths`); `<config>` and `<data>` are `$XDG_CONFIG_HOME/whinchat`
and `$XDG_DATA_HOME/whinchat`.

| Backend | Folder per profile | What is in it |
|---|---|---|
| Corporate | `<config>/profiles/<p>` (the first account: `<config>` itself) | configuration, staging, caches of the backend |
| (all) | `<config>/mentions-seen.json` beside the drafts file | the "@ me" view's seen marks: account keys, conversation ids and times, never a text or a name (`docs/conversations.md`) |
| (all) | `<config>/gui.json`, key `comfort` | mutes on this computer (conversation key and end time, and whether the service holds the mute too; one that has ended but not yet been taken back on the service stays, expired, until it was), conversations marked as unread, the emoji used last. Bounded: 500 mutes and 500 marks; the file is read up to 2 MiB. Local only: not in the settings export, removed by "Delete all local data" and, per account, when the account is removed (`docs/comfort.md`) |
| (all) | `<config>/gui.json`, key `windows` | which conversations are open in windows of their own and where: account and conversation ids and numbers only, at most 32 entries, never a title or a text. Local only; removed like the key above (`docs/windows.md`) |
| (all) | `<config>/drafts.bin` (sealed), the `reply_to` of a draft | the quoted message of an unsent reply as a small JSON text (`{"id","sender","preview"}`, at most 2 KiB; a longer one is dropped, not cut). It holds a sender name and a preview of a message, so it is sealed like the draft text and goes with it |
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
   database folders (this can be large; if the disk is full the move stops here and
   nothing has changed).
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

A crash at any step is resumed from the journal at the next start. A failure (for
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
back, move the contents of the matching `<backend>.pre-migration-<n>` folder back
(for Telegram also `<data>/profiles/<p>/telegram-db` and `<data>/staging`, which are in
the copy under the same relative paths), and remove `<backend>/.layout-2`. Changes
made after the move (new accounts, new messages stored by the backend) are not in the
copy.

### What is not moved

The corporate backend is not changed. The message cache, drafts, settings and plugins
of the interface are not part of this layout.
