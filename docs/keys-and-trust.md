# Keys and trust

One place for the OpenPGP keys of this program (see [pgp.md](pgp.md)) and for the verification of
Matrix devices. Open it in **Settings > OpenPGP > Manage keys and trust…**. It is a view of what the
OpenPGP module already keeps (the sealed key list `pgp-keys.bin`); there is no second store and no
cryptography of its own: Sequoia does everything, through the crate `whinchat-pgp`.

Like OpenPGP itself the view is **experimental and off until you switch OpenPGP on**.

## Own keys

Each key shows its name, fingerprint in groups of four, algorithm, state (valid, expired, revoked),
whether it is a key in this program or in the GnuPG agent, and its dates. Actions:

| Action | What it does |
| --- | --- |
| New key | Makes a Curve25519 key (Ed25519 and X25519) with a name such as `Name <address>`, valid for 1 year, 2 years or without expiry. **Its secret part is always locked with a passphrase** (at least 12 characters, typed twice); there is no unprotected key and no way to recover a lost passphrase. The lock is Argon2id (3 passes, 4 lanes, 64 MiB) with AES-256 in OCB mode (see "Secret key protection" below). The first own key becomes the signing key. |
| Renew | Signs a new expiry date with the key (needs the passphrase). The expiry is set on the primary key; the subkeys end with it. Your contacts get the new date when you send them the public key again. |
| Revoke | Signs a revocation with the key (needs the passphrase). A revoked key is never used for encryption or signing again. It cannot be undone. |
| Export / copy | The **public** key as armor, to a file or the clipboard. The secret part is never part of it. |
| Back up | Writes the secret key into an **age file** (`age-encryption.org/v1`, passphrase mode, scrypt N = 2^17, 128 MiB; the format of the settings backup, see [backup.md](backup.md)) under a backup passphrase of at least 12 characters. The key inside is still locked by its own passphrase, so the file needs both. The dialog asks for the key's passphrase too: the copy in the file is locked again with it in the form GnuPG reads (see "Secret key protection"); the stored key does not change. The file is written like every private file (mode 0600, atomic replace). The secret key is held in memory only for the time of the write and is wiped afterwards. It also opens with the `age` tool. |
| Restore | Reads such a file (strictly: a regular file of at most 1 MiB, one scrypt stanza) and adds the key. A file whose key needs more than 256 MiB of memory (work factor 2^19 or 2^20) is opened only after the person allowed it in the dialog; above 1 GiB it is refused before the passphrase is used (backups of earlier versions, 2^18, open as before). A key the list already holds is **merged**, not replaced: a revocation or a later expiry the list knows of stays, whatever the age of the backup. A wrong passphrase and a damaged file look the same. |
| Remove | Removes the key from the list (nothing else). |

A key that lives in the GnuPG agent (a smartcard, a YubiKey) is shown with its public part only;
renewing, revoking and backing up are done where the secret is (`gpg`, the token tools).

### Secret key protection

A key made here locks each of its three secret parts (primary key and both subkeys) with
**Argon2id** (RFC 9580 S2K type 4; 3 passes, 4 lanes, 2^16 KiB = 64 MiB, RFC 9106's second
recommendation) and **AES-256 in OCB mode** (S2K usage 253, the AEAD protection RFC 9580 defines
for v4 keys too). Before, keys were locked like GnuPG does it: the iterated and salted SHA-256 S2K
with AES-256, which costs an attacker who has the locked key little memory per guess and so suits
graphics cards. Argon2 makes every guess at the passphrase cost 64 MiB of memory.

The key itself is still a **v4 key**: its fingerprint and its public key are what they would be
otherwise, so contacts with any OpenPGP program, GnuPG included, see no difference. Only the secret
part, which never leaves the computer except in a backup, uses the new format.

- **Reading it back.** Whinchat and every program on Sequoia read and unlock such a key (tested:
  every part unlocks with the passphrase and not with another one).
- **Exported for compatibility.** GnuPG 2.4 cannot import a secret key in this form (checked with
  2.4.9: `S2K pseudo algo 253 is not yet supported`). So the one export of a secret key, the key
  backup, does not hold the stored form: Whinchat unlocks the key with its passphrase and locks
  the copy again, with the same passphrase, as GnuPG does it (iterated and salted SHA-256 over
  65 011 712 bytes, AES-256, S2K usage 254). That copy is as weak against guessing as any GnuPG
  key; the age file around it (scrypt) adds the backup passphrase on top. Tested: the exported
  parts use the iterated S2K and no AEAD, Sequoia unlocks them, a wrong passphrase writes no file;
  checked by hand that `gpg --import` (2.4.9, a scratch `GNUPGHOME`) takes the secret key of
  `age -d backup.age` and signs with it. Restoring such a backup over the key the list holds keeps
  the stored Argon2 lock; restored into an empty list the key keeps the backup's protection.
- **Older keys.** Keys made by earlier versions, and keys imported from GnuPG, keep the
  protection they have (the iterated S2K) and work as before; nothing is converted.
- **Limits on keys that are read.** A key is unlocked for every message it signs or opens, so the
  Argon2 work a secret key may ask for is bounded: at most 256 MiB with up to 8 passes, or 64 MiB
  with up to 32 passes (`policy.rs` in `whinchat-pgp`; Sequoia's own default allows 2 GiB). A
  secret key that asks for more is refused when it is imported or restored
  (`unsupported-secret`), and no passphrase is ever tried on it.

## Keys of your contacts

Each key shows its origin (**file**, **pasted**, **received** as an attachment, **Web Key
Directory**, **key server**), creation and expiry dates, algorithm, state and fingerprint.
Importing is by file, by pasted text, or, as before, by the lookups in the OpenPGP settings (only when
you press the button there). **Received** is the origin of a key that came with a message; nothing
imports such a key by itself, the origin exists so that a key you add from an attachment is labelled.

### Trust levels

| Level | Meaning | Effect |
| --- | --- | --- |
| Unknown | Never looked at. | The key is used for encryption. A signature of it is shown as "not verified". |
| Seen | You looked at the key and its fingerprint. | As unknown. |
| Verified | You compared the fingerprint with its owner. | A signature of it gets the verification shield. |
| Blocked | You do not want this key used. | **Never used:** nothing is encrypted to it (the send fails with its own reason, nothing goes out in plain text), and a signature of it is not shown as verified. |

The level is **your** decision, kept in the sealed key list **on this computer only**. It is not
uploaded, not shared with a server, not written to a key server and not published anywhere; there is
no public notarization and no web of trust. Older lists, which only knew "unverified" and "verified",
read as unknown and verified. The switch "verified" of the OpenPGP settings moves between verified and
unknown and leaves seen and blocked as they are.

### Key change

The first key seen for an address is pinned. A **different** key for the same address (from a file,
a lookup, anywhere), and also a key you already hold that **gains** an address another contact's key
is pinned to (an update with a new name), is stored as *waiting*, shown as a warning banner at the top of the view and
in the card of the contact, and:

- **no encrypted message is sent** to that address while the change waits (for every level, and
  in particular for a **verified** contact: the card says so),
- in a conversation set to encrypt, **nothing at all is sent** (also not in plain text, not as a
  scheduled message, not as a file): the send fails with the reason and the text stays in the composer,
- you decide in a dialog that shows both fingerprints: keep the old key (reject the new one),
  use the new key (it starts as *unknown*, the old one is removed), or keep both (the new one starts
  as *unknown*). Nothing happens without that decision, and the verified level is never moved to a new
  key by itself.

A blocked key whose address gets a new key waits the same way; the block stays on the old key.

A conversation that is set to OpenPGP sends **only encrypted text**: files, voice messages and
polls are refused there with a reason (they would go out unencrypted), as is every send when the
key list is not available.

## Comparing fingerprints and the QR code

"Compare…" on a key shows its fingerprint in groups of four (five groups to a line, so it can be read
aloud), a QR code and the text of that code. The code holds a fingerprint and a name, never key
material:

```
whinchat-key:1?fp=<40 or 64 hex digits>[&uid=<percent-encoded name and address>]
```

- **Making it:** the code is drawn from the text with the `qrcode` crate (pure Rust, no
  dependencies). "Copy the text of the code" puts the text on the clipboard so it can be sent over a
  channel you trust.
- **Reading it:** paste its text (or open a text file that holds it) into the field of the dialog
  and press "Check", or let the program read the code:
  - **"Scan with the camera…"** opens a scan dialog, and the camera opens with it and only for it:
    it closes when the dialog closes (Esc, Close, a code was read), when the window is minimised or
    hidden to the tray, and at once on the lock and the panic lock; while locked it does not open.
    The policy's `call_video = "forbidden"` keeps it closed. The camera goes through the device
    layer of calls (`DeviceHost::scan_start`), never to Qt directly, and no microphone opens.
  - **"Read the code from a picture…"** takes a picture file (PNG, JPEG, GIF, WebP; a screenshot of
    a code works) instead; no camera opens. The file is opened without following a link, must be a
    regular file and at most 32 MiB.
  - **Where the picture is read:** never in the interface process. The grey part of a camera frame
    (one frame in flight at a time, at most 1920 x 1080) or the file goes to the decoder process
    (`whinchat-decoder`: no network, no files, Landlock and seccomp, `docs/sandbox.md`), which reads
    it with `rqrr` (pure Rust) and answers only the text of the first code: at most 512 bytes of
    UTF-8 without control characters, else nothing. A file is decoded under the bounds of every
    picture (and made at most 1440 pixels a side). Frames and pictures are not kept.
  - **What is handed on:** only a code of this program (`whinchat-key:` here; the scan dialog
    also knows the `whinchat-mls:` safety-number code for later use). Any other code (a web address,
    say) is reported as "not a key code of Whinchat" and its content is dropped. The text then goes
    through the same strict parser and check as pasted text.
  - **Demo and tests:** `--demo` and every test use the synthetic camera, which shows a generated
    code of a made-up key while a scan runs (`--view keysScan`); no real camera is opened.
- **What checking does:** it compares only. The dialog says whether the code names *this* key
  (the fingerprint matches), or a different key (a warning). Nothing is imported and nothing is marked
  by checking; "I compared it: mark as verified" is your own click.
- **The text is untrusted input.** The parser (`whinchat_pgp::payload`) is strict and bounded: at most
  512 bytes, exactly the version `1` prefix, `fp` once with only hex digits (40 or 64), `uid` at most
  once with at most 160 decoded bytes of UTF-8 without control characters, percent escapes spelled
  correctly, no other parameter, nothing after it. Anything else is refused as a whole, not skipped. It
  has the fuzz target `key_import` and a test with hostile input.

## Whinchat-to-Whinchat keys (MLS)

A section of its own lists the MLS identities ([mls.md](mls.md), experimental): this installation's key
and, per one-to-one chat that had an encrypted chat, the other side's key as a fingerprint (SHA-256 of
the key, hex in groups of four), its level, a warning when it changed, and the keys it had before with
the date of the change and the level they had. The levels are the same four:

- *Verified* can be chosen only while the session runs, after comparing its safety number in the chat
  (the verify dialog of the chat bar marks it, too); taking the mark back sets *seen*.
- *Blocked* ends the session at once (the other side gets the end), refuses a new one in both
  directions (an invitation of that key is dropped; the other side is not told), and stays with the key: when the other side
  comes back later with the same key, it is blocked again.
- A different key starts as *unknown*, the old one goes into the history (at most ten).

The levels live in the sealed MLS state (`mls-state.bin`), not in the OpenPGP list.

## Matrix devices

Verifying your own Matrix devices and other people (the emoji comparison, cross-signing) is a
**separate section** of the same view. It lists the Matrix accounts that can verify and opens the
existing verification dialog. Its state lives in the Matrix account (the SDK's own store), is not part of
the trust levels above and never changes them; the levels never change it. A Matrix account without the
capability `device_verification` is not listed.

## Where things are stored, and what leaves the computer

- Levels, origins, keys and the choice of the signing key: `pgp-keys.bin` (sealed, mode 0600, the key
  in the system keyring); without a keyring only in memory for the session. See [pgp.md](pgp.md).
- A backup file: where you save it.
- **Nothing is uploaded.** The only network requests of the OpenPGP feature remain the two lookups
  (Web Key Directory, key server), each only on a button press and listed in the data sheet. Making,
  renewing, revoking, exporting, backing up, restoring, comparing and trusting use no network.
- No secret key, passphrase or fingerprint comparison text is logged or put in the traffic log.

## Demo

`whinchat --demo --view keys` shows the view with synthetic keys made on the spot (an own key and
contacts in every level and origin, an expired key and a waiting key change). The seeding works only in a
demo run and only on an empty list.

## Limits

- Only Curve25519 keys are made and kept as secret keys here ([pgp.md](pgp.md), "Choice of algorithms").
- Renewing sets the expiry of the primary key only (subkeys end with it); a key that lives in the
  GnuPG agent is not renewed, revoked or backed up here.
- A revocation certificate is applied only to keys in the list; one by a designated revoker is not
  recognised.
- Revocations and new dates reach other people only when you send them your public key again; there is
  no upload here.
- No camera scan and no picture decoding (see above).
