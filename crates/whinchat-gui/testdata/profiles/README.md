# Profiles of earlier versions

Each folder holds the files that an earlier development state of Whinchat wrote for a
synthetic profile, for the upgrade test `core::tests::upgrade` (in
`src/core/tests/upgrade.rs`). The content is invented: two accounts of the test backend
(`corp:p1` "Work Demo" in the area "Office", `corp:p2` "Club Demo"), the language German,
the dark theme, hidden notification content, a draft with a reply, the cached history
"one", "two" of one conversation and, where the state had them, a scheduled message, a
bookmark, an OpenPGP key list with the public key of `fixture@example.invalid` and the
MLS switch.

| Folder | Made by | What it has |
|---|---|---|
| `p6` | `c9c73f7` (`feature/p6-hardening`) | accounts, settings, draft, cache |
| `p7` | `aeaa603` (`feature/p7-nightly`) | as `p6`, plus scheduled message, bookmark, OpenPGP |
| `p8` | `5e87b9e` (`feature/p8-polish`) | as `p7` |
| `p9` | `468321f` (`feature/p9-nightly`) | as `p7` |
| `p10` | `2852803` (`feature/p10-nightly`) | as `p7` |
| `p11` | `2a7e01e` (`feature/p11-nightly`) | as `p7`, plus MLS |

The folders mirror the XDG folders of a run: `c` is `XDG_CONFIG_HOME`, `d` is
`XDG_DATA_HOME`. `keyring.json` is the keyring of that run (entry name and the text the
program stores, `v1:<key>:<counter>`); its keys are random test keys that seal only these
files.

## Making one again

1. Check out the state in a scratch worktree: `git worktree add --detach <dir> <commit>`.
2. Add a test to its `crates/whinchat-gui/src/core/tests/` that starts the core with
   `LocalPaths::standard` on folders below a temporary folder (`HOME`, `XDG_CONFIG_HOME`,
   `XDG_DATA_HOME`, `XDG_CACHE_HOME`, `XDG_STATE_HOME` mapped to `home`, `c`, `d`, `x`, `s`),
   a `MemoryKeyStore` and a `FakeFactory` with the profiles `p1` and `p2`, makes the items
   above with the commands of that state, shuts the core down, copies the folders and dumps
   the key store.
3. Run only that test in an isolated environment (scratch XDG folders, no keyring), copy the
   result here and drop `traffic.jsonl` (empty). Never use a real profile.
