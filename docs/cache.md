# Message cache

Whinchat keeps the messages you have seen in an encrypted cache on this
computer, so that you can read them without a connection and search them across
all accounts. The cache is **local only**: nothing in it is ever sent anywhere,
and no backend, host or third party reads it. It is a front end feature
(`crates/whinchat-gui/src/core/cache/`); the backends know nothing about it.

## What is stored

- Conversations (title, kind, last activity) and messages (id, conversation,
  sender name and id, text, time sent, names of attached files, own message,
  edited) of each account, as far as the front end has loaded them.
- No attachment bytes, no thumbnails, no previews of links, no credentials, no
  tokens. Drafts are not stored yet (the record format has room for them).
- Edits and deletions that arrive as events are mirrored: an edited message is
  replaced, a deleted one is removed.

## Where and how

```text
<data>/whinchat/cache/
  settings.json                 retention and index bound per account (no content)
  <account-key>/
    seg-00000001.wcs            append-only segments, 0600
    seg-00000002.wcs
```

`<account-key>` is the account id with every character other than ASCII
letters, digits, `-` and `_` written as `%XX` (so `corp:p1` is `corp%3Ap1`).
Directories are 0700 and files 0600 (Unix; elsewhere the permissions of the
profile folder apply).

A segment is a header and encrypted frames:

```text
file   = header frame*
header = "WCS1" version(1) 0 0 0 segment-id(u64 BE)                16 bytes
frame  = seq(u64 BE) len(u32 BE) nonce(24) ciphertext(len >= 16)
```

- Cipher: XChaCha20-Poly1305 (RustCrypto, pure Rust), a random 192-bit nonce
  per frame, one random 256-bit **data key per account**.
- Associated data of a frame: `"wcs1" | len(account) | account | segment id |
  seq`. A frame therefore opens only in its own account, its own segment and
  under its own sequence number. Frames copied between accounts, segments or
  positions do not open.
- The plaintext of a frame is one record: a format byte (1) and a JSON object
  with a tag `t` (`convs`, `msgs`, `del`, `delconv`, `prune`). A reader skips
  record kinds and fields it does not know.
- Sequence numbers only grow. The reader skips a frame whose number is not above
  the last one taken (replay) and counts it; a frame that fails authentication
  is skipped and counted. A frame cut off at the end of the file (a crash while
  writing) is ignored and the writer truncates it before it appends. A length
  that cannot be right ends the segment; the writer starts a new one.
- Segments are at most 8 MiB. Files are only appended to; a compaction (when
  more than 1000 and more than half of the records are dead) writes new
  segments atomically (temporary file, `fsync`, rename) and then removes the old
  ones. A crash in between leaves both; the reader applies them in order, so the
  later record of an id wins and nothing is lost.

## The key

The data key lives **only in the operating system's keyring** (Secret Service
on Linux, Keychain on macOS, Credential Manager on Windows), entry
`whinchat` / `cache:<account>`. It is never written to a file, a log or the
settings. It is wiped from memory when dropped (`zeroize`).

- No keyring (not running, locked and refusing, access denied): the cache of
  that account is **off** and the settings page says so. Nothing is stored and
  nothing is written unencrypted; there is no plaintext fallback. The keyring is
  tried again every five minutes.
- A key that does not open any frame (wrong key): the old data is dropped and a
  new key is made. A key that is gone while data exists: the data is dropped
  (nobody can read it any more).
- Tests and the demo never use the real keyring (`WHINCHAT_NO_KEYRING` or the
  demo mode switches the cache off; tests inject a fake `KeyStore`).

## Threat model

| Attacker | Gets |
|---|---|
| Reads the disk (stolen laptop, backup, another user's copy of the profile) without the keyring | File sizes, file times, the number of frames and their rough length. No text, no names, no ids. |
| Reads the disk and has the unlocked keyring (the same user session, malware as the user) | Everything in the cache. The cache does not protect against code running as you. |
| Changes a file | Detected: frames that fail authentication are dropped; the account is marked "altered" in the settings and the rest is used. |
| Moves frames between accounts, files or positions | Does not open (associated data). |
| Replays an old frame | Skipped (sequence numbers only grow). |
| Cuts frames or a whole segment out of the middle of the log | Detected: sequence numbers count up by one, a hole marks the account "altered". |
| Truncates a file at a frame boundary or restores an older copy of the whole profile | Detected, see below. |

### Rollback

The keyring entry holds, next to the key, a counter: the highest sequence
number written. It is stored every 256 records, every minute, at pruning and
at shutdown. The counter never goes down. If the files end below the stored counter, the
account is marked "rolled back" for that run, the old files are not read into memory and
are replaced by an empty log (new records count on from the stored counter), so the
cache starts again and fills from the service.

Honest limits:

- Records written after the last checkpoint (up to 256 records or about 60
  seconds) can be cut off without notice.
- An attacker who can also write the keyring can reset the counter. The
  protection is against someone who has only the disk.
- Removing the whole account directory is a deletion, not a rollback; the
  messages are simply gone and are loaded again from the service.
- The cache does not hide that a message was once there from someone who
  controls the keyring and the disk.

### Not protected

The search index lives in memory in plain form while Whinchat runs (it has to
be searchable). It is not swapped out on purpose, but the operating system may
do so. Whinchat does not lock memory pages.

## Search

An in-memory index is built in a background thread when the cache opens
(search shows "building" until it is done) and kept up to date by every stored
message, edit and deletion. It is never written to disk.

- Words are lower-cased and folded (`ä` to `a`, `é` to `e`, `ß` to `ss`,
  `æ` to `ae`, `œ` to `oe`, combining marks dropped), so `Süd` finds `sud` and
  `école` finds `ecole`. Han, hiragana and katakana characters are one token
  each.
- Every word of the query is a prefix (`gam` finds `gamma`); all words must
  match (AND); `"two words"` in quotes is a phrase.
- Ranking: 65 % how exact the match is (whole word over prefix), 35 % recency
  (half life 60 days), and a bonus for a phrase.
- A hit carries a snippet around the match, HTML-escaped with `<b>` around the
  matches (for `Text.StyledText`).
- Filters: accounts, area, one conversation, sender, date range, has attachment.
- The index holds at most 200,000 messages (default). Above that the oldest are
  dropped from the index and, through a `prune` record, from the cache. The
  bound is per Whinchat, over all accounts.

## Retention

Per account: off, 1 hour, 1 day, 7 days, 30 days (default), 90 days, 1 year or forever. Messages
older than that (by time sent) are removed at start, at unlock and every minute (a timer
ticks every minute). **Off** deletes the cache of that account at once and
stores nothing more. A shorter retention takes effect immediately for the
index. When a sweep removed something, the segment files are rewritten at once and the old
files are overwritten with zeros before they are unlinked (best effort, see
[privacy-features.md](privacy-features.md) for the limits on SSDs).

## Locking

The panic lock drops the key and empties the in-memory index (see
[privacy-features.md](privacy-features.md)). While locked the cache serves nothing and stores
nothing. Unlock reads the key from the keyring again and rebuilds the index.

## Offline reading

When an account is not connected, its conversations and the history of a
conversation come from the cache (role `cached` on each message, the composer is
off with a hint). When the account connects again the live history is merged by
message id: new messages are added, edited ones replaced, the `cached` flag
cleared. Sending is only possible while connected.

## Wiping

- "Clear cache of this account" and "Clear all caches" (settings, Message
  cache) delete the files; the key stays.
- Sign-out and removing an account delete the cache directory and the key.
- "Delete all local data" removes the whole `cache/` folder and the keys of
  every account in the store and of every cache directory found (also
  accounts that were removed earlier and left a directory).

## Fuzzing

`fuzz/fuzz_targets/cache_segment.rs` feeds any bytes to the segment reader under
a fixed key, and also builds a well-formed segment from the input and checks
that it reads back with no bad or replayed frame. Run it with

```sh
cargo +nightly fuzz run cache_segment -- -max_total_time=600
```

Result of the ten-minute run (cargo-fuzz 0.13, nightly, AddressSanitizer):
6,771,686 executions, 1,388 corpus entries, no crash, no timeout and no
out-of-memory. The reader never allocates more than the input holds.

## Performance

Measured with `cargo test -p whinchat-gui --release -- cache::tests::a_large_corpus --nocapture`
on 100,000 synthetic messages (about 6 to 17 words each, a skewed vocabulary,
three accounts, forty conversations):

| Step (release build) | Result |
|---|---|
| Build the index of 100,000 messages | 271 ms |
| `alpha0` (one word, 16,796 hits) | 0.9 ms |
| `alpha0 beta1` (two words, 7,408 hits) | 2.3 ms |
| `"alpha0 beta"` (phrase, 2,423 hits) | 16.9 ms |
| `gam` (prefix, 78,656 hits) | 3.8 ms |
| `omega` (prefix, 80,617 hits) | 3.1 ms |
| `süd5 école6` (folded, 1,018 hits) | 0.4 ms |
| `zzzz` (no hit) | under 0.01 ms |

Each query returns the best 50 hits with snippets. In a debug build the same
test takes 1.4 s for the index and 5 to 230 ms per query; it asserts only
generous bounds (120 s, 2 s), so it passes on a busy machine. The memory of the
index was not measured; the bound of 200,000 messages keeps it proportional to
the text of at most that many messages.
