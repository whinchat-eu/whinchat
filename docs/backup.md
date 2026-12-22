# Settings export and import

Settings → Backup writes your settings to a file and reads them back from one. The file can be
**encrypted** with a passphrase (the format of the [age](https://age-encryption.org/v1) tool) or
plain JSON. The plain export has existed since the first settings export and is unchanged; the
encrypted one is the same JSON inside an age file.

## What is in the file, and what never is

Allow-list, written by `core/backup.rs` and checked by a test that scans an export for every
other field:

- the interface settings (the `gui` object: language, theme, accent colour, text size, split view,
  send mode, reduced motion, the privacy defaults and so on; the alarm and the focus profiles are
  removed because they name people and conversations of this installation),
- the areas (id and name),
- per account: backend, server, label, abbreviation, colour, area, the privacy choices (read
  receipts, typing indicator, disabled features, status sync, "allow unprotected" in the
  export, never taken over when it widens protection), and the id the account had.

Never in the file, encrypted or not: passwords, tokens, keys, certificates, messages, the cache,
drafts, the contact book, the traffic log, profile directories. An import makes accounts that are
not there yet **placeholders, signed out**: no sign-in data ever comes from a file.

Not in the file, as before: rules, snippets, focus profiles, alarms, the contact book, the
panic-lock choices, the update-check opt-in. A file does not switch on anything that sends data. A setting it makes less private (external
content that loads by itself, notifications that show their text, no quantum-safe requirement)
is marked `loosened` in the preview, like such an account choice.

## Writing an encrypted file

"Export encrypted…" asks for a file name (`.age`) and then a passphrase, twice.

- At least **12 characters** (counted as characters, not bytes), at most 1024 bytes. The dialog
  shows a hint (too short, weak, good, strong); the core checks the length again and refuses a short
  passphrase (`weak-passphrase`), whatever the interface did.
- The file is age v1, one `scrypt` recipient: work factor **N = 2^17** (`r = 8`, `p = 1`; 128 MiB
  of memory and about half a second of work; `ENCRYPT_LOG_N` in `core/agefile.rs`), a random
  16-byte salt, a random file key, the header MAC, and the payload in 64 KiB ChaCha20-Poly1305
  chunks. The factor is fixed, not measured on the computer that writes the file: a file made on a
  fast machine has to open on a small one, and 128 MiB fits everywhere Whinchat runs. Files made by
  earlier versions use 2^18 (256 MiB, also `age`'s default) and still open without a question. It is written like every other settings file
  (a private file, atomic replace).
- Whinchat does not keep the passphrase. Lost passphrase, lost file; nobody can recover it.

The file opens with the age tool:

```sh
age -d settings.age > settings.json
```

and a file made with `age -p` (passphrase mode) opens in Whinchat. Both directions are tested
against the real tool when it is installed (`core/agefile.rs` tests; they skip when `age` or
`python3` is missing).

## Reading a file

1. "Import…" takes `.json` or `.age`. A file over 272 KiB is refused before it is read in full
   (`too-big`); the plain text inside an age file is limited to 256 KiB as well.
2. An age file asks for its passphrase in a dialog. A wrong passphrase and a damaged file look the
   same on purpose (`wrong-passphrase`) and ask again; closing the dialog drops the file.
3. **Limits on the work a file can demand.** The header is read first (at most 4 KiB, strict:
   one `scrypt` stanza, canonical base64, no extra stanzas), and the work factor in it decides
   what happens **before** any key is derived (`import_cost` in `core/agefile.rs`):
   - up to **2^18** (256 MiB): the passphrase is asked as usual (all files Whinchat ever wrote);
   - **2^19 or 2^20** (512 MiB, 1 GiB): the passphrase dialog says how much memory the file needs
     and the file is opened only after the person switched on "Allow this much memory"; the core
     refuses such a file (`work-factor`) when the agreement is missing, whatever the interface did;
   - above **2^20**: refused at once (`work-factor`), no passphrase is asked.

   So a hostile file cannot make the reader compute for minutes or take gigabytes unasked. The
   scrypt memory is allocated with a fallible call; out of memory is `resources`, never an abort.
   The age format allows up to 2^22 (4 GiB), the reader of `agefile.rs` too, but an import never
   allows more than 1 GiB. A file made by another tool with a smaller factor opens faster. The
   file itself must be a regular file: a FIFO or a device is refused before it is opened. The
   restore of an OpenPGP key backup ([keys-and-trust.md](keys-and-trust.md)) uses the same rules.
   The key inside such a backup is locked with the iterated S2K GnuPG reads, not with the Argon2
   lock of the stored key (see "Secret key protection" there), so `age -d` and `gpg --import`
   take it.
4. Every chunk is authenticated; a file that ends early, has bytes after its last chunk, has a
   changed header or a flipped bit is refused (`corrupt` or `wrong-passphrase`).
5. **Preview.** Nothing changes yet. The preview shows the file version, whether it was
   encrypted, how many entries the file has that this version does not know (ignored, up to 8
   names are shown; invisible, direction and control characters are removed from them), and the
   list of changes, per part: **Settings**, **Areas**, **Accounts**. An account line that makes
   an account less private (read receipts or typing indicator switched on, a disabled feature
   switched back on, status sync switched on) carries the warning "less private".
6. **Per-part apply.** Each part has a switch (on by default when it has changes). Switching one off
   removes its lines from the list and from what is applied. With every part off, Apply is off and
   the core refuses (`nothing-selected`) as well.
7. **Apply is atomic.** The previous state is first written to `settings-backup.json` (a private
   file in the data directory). If that cannot be written, **nothing is applied**. Settings, areas and
   account metadata are then written (the store first, then the settings file); when a write
   fails the import reports `write`, nothing is applied, the store file goes back to what it was
   and the undo file stays. "Undo last import" restores that copy, once.

## Versions

The file says `"version"`. This program writes 1 and reads 1. Older versions go through the
table `MIGRATIONS` in `core/backup.rs` step by step before they are read (the table is empty
today; the machinery is tested with a made-up table). A **newer** version is refused
(`too-new`), not read in part: a field this program does not know could mean something that
makes the rest unsafe to apply. Unknown keys inside a known version are ignored and counted.

## Where the secret is, and where it is not

- The passphrase goes from the dialog to the core once. In the core it is held as `Passphrase`
  (a wiping string, no `Debug` output) and wiped when it is dropped. The plain JSON of an export
  and the plain text of an import are wiped as well, and so are the scrypt memory and the keys.
- On the Qt side the text of a password field is a `QString` and **cannot** be wiped by us. The
  dialog clears the fields when it closes, but the memory may keep a copy until reused. The
  application is not a defence against a person who can read its memory while it runs.
- A passphrase is never written to a log, a file, the command line or an error text.
- The file is as strong as the passphrase: scrypt at 2^18 slows guessing, it does not stop
  guessing of a weak passphrase. Use a long one.

## Implementation notes and limits

- **age and scrypt are written here.** The `age` and `scrypt` crates are not in the dependency
  tree, and a new package needs a review of its own. `core/agefile.rs` writes the passphrase mode
  of the age v1 format (RFC-style: HKDF-SHA-256, HMAC-SHA-256, ChaCha20-Poly1305) from parts
  already in the tree plus `hkdf` and `hmac` (packages already in the lock file, now direct
  dependencies of the interface). scrypt (RFC 7914, `r = 8`, `p = 1`) is written on top of
  PBKDF2 with a hand-made Salsa20/8; it is tested against reference values from another
  implementation and against the age tool. X25519 recipients and identity files are not
  supported: only passphrase files open.
- **Tests use a small work factor.** In test builds `encrypt` uses 2^8 so that unoptimised test
  runs stay fast; production uses 2^18 (a unit test pins the constant).
- Fuzz target `age_import` (header parser, `decrypt` under a small limit, seal/open round trip,
  one flipped bit, the settings reader), seeds in `fuzz/seeds/age_import/`.
- The interface calls are in [gui-contract.md](gui-contract.md), "Settings export and import".
