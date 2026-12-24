<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/branding/svg/whinchat-logo-dark.svg">
    <img src="assets/branding/svg/whinchat-logo-light.svg" alt="Whinchat" height="96">
  </picture>
</p>

# Whinchat

A multi-protocol desktop messenger for Linux, written in Rust.

Whinchat brings conversations from several services together in one
place. Microsoft Teams, Nextcloud Talk (on a server you run yourself), Matrix (on
any homeserver) and Mattermost (on a server you run yourself) are supported, Telegram
experimentally (through a TDLib you install yourself). The protocol layer is kept separate from the interface so that
further services can be added without touching the UI.

Whinchat is an independent project. It is not affiliated with,
endorsed by, or supported by Microsoft, Nextcloud, the Matrix.org Foundation,
Mattermost, Telegram or any other service provider it connects to. Microsoft Teams,
Nextcloud Talk, Matrix, Mattermost, Telegram and all other product names and
trademarks belong to their respective owners.

## Status

Early development. Not ready for daily use.

What exists today:

- `whinchat-protocol`: the `Backend` trait, its error, event and data
  types, and the Fluent localisation scaffold. A UI talks to this crate only.
- `whinchat-backend-corp`: the Microsoft Teams backend, implementing the trait
  (accounts, conversations, messages, presence, live events). Its state is kept
  per instance, so several Teams accounts can run in one process.
- `whinchat-backend-selfhosted`: the Nextcloud Talk backend (backend id `talk`):
  sign-in with Login Flow v2, rooms, messages, presence. It asks for the
  server address before sign-in.
- `whinchat-backend-matrix`: the Matrix backend (backend id `matrix`) on
  matrix-rust-sdk with rustls: password sign-in, rooms, messages with edit,
  delete, reactions, replies and mentions, attachments, read receipts,
  presence, end-to-end encrypted rooms with emoji verification of devices and
  people, an opt-in key backup with a recovery key, single sign-on in the browser
  (a loopback address on this computer, no real identity provider is contacted by the
  program) and Spaces (a switcher that filters the list, nested spaces, invitations and
  the rooms of a space you have not joined). It asks for the homeserver address; the
  sign-in is kept in the system keyring and the SDK's encrypted store. Limits: verifying
  a person needs an existing direct chat; after a single sign-on this device is not
  verified until another device of the account verifies it.
- `whinchat-backend-teamserver`: the Mattermost backend (backend id `teamserver`) on the
  official REST API v4 and its WebSocket only: sign-in with a password (and a code for
  two-step verification) or a personal access token, teams (as spaces), public and private
  channels, direct and group messages, threads, reactions, pins, edit and delete, files,
  mentions, Markdown, unread counts and "mark read", mute and presence. A lost
  connection comes back with a resync (no post lost or shown twice), a rate limit (HTTP
  429) is waited out, a message is never sent twice. Single sign-on is not offered. See
  `docs/mattermost.md`.
- `whinchat-backend-telegram`: the Telegram backend (backend id `telegram`) over
  TDLib, loaded at run time. It needs your own Telegram API key and the TDLib
  library (never bundled; the file is checked before it is loaded); sign-in is stepwise
  (phone number, code with resend, two-step password with its hint). Tested only against
  fakes of TDLib, including a fake `libtdjson` that replays JSON transcripts, never
  against the real library or a Telegram server: `docs/telegram.md`.
- `whinchat-cli`: a small command-line client on top of the trait.
- Each account runs in its own backend process (`whinchat-host`) under Landlock and
  seccomp; images are decoded by `whinchat-decoder` with no network and no files
  (`docs/ipc.md`, `docs/sandbox.md`). TLS is rustls with a post-quantum hybrid
  key exchange (`docs/tls.md`).
- Messages: replies with quotes, edit, delete, reactions, mentions, formatting (bold, italic, underline, strike-through, code, quotes, lists, headings,
  links, a fixed palette of colours; a formatting bar with a preview, and a note when a service cannot show
  something, which then arrives as plain text; `docs/formatting.md`), emoji,
  encrypted drafts, attachments (download only on click). An encrypted local cache
  with full-text search across accounts (`docs/cache.md`), notifications with a tray
  icon and Do Not Disturb, themes, a compact and a split view, chats in windows of their own
  (position and size remembered, restored at the start), keyboard shortcuts.
- Pictures, files and voice messages: a picture viewer (zoom, pan, next and previous, save as;
  the picture is decoded in the sandboxed decoder only), a file gallery per conversation, and
  voice messages that play and, with Matrix and Telegram, record (Opus in Ogg; the microphone
  opens only after a click and a consent text). `docs/media.md`.
- Conversations (`docs/conversations.md`): an "@ me" view of everything that mentions you across
  all accounts, and, shown only where the account's service offers them: pinned messages
  (Matrix, Mattermost, Telegram), threads (Matrix, Mattermost) and polls (Matrix, Talk with the server feature
  `talk-polls`, Telegram); the demo has all three, Teams none. The list has no fixed length:
  it loads more as you scroll, and the search can ask the services for conversations by name
  that are not loaded yet.
- Unified contacts across all accounts (you join them, Whinchat only suggests), focus profiles
  with a status on all accounts and an alarm mode that lets chosen people and words through
  do not disturb; all local (`docs/contacts-focus.md`).
- Quick access (`docs/quick-access.md`): reply-later marks with reminders, bookmarks, text
  snippets and a command palette (Ctrl+K), all local and encrypted.
- Small comforts (`docs/comfort.md`): recently used emoji, Up edits your last message, quote
  from the message menu, drafts that keep their quote, "Mark as unread" and "Mute…" for an
  hour, a day, a week or until you turn it on (kept on this computer; "Mute" is also sent to
  Matrix, Mattermost, Telegram, Talk and Teams where they can hold it, "Mark as unread" to Matrix,
  Mattermost and Telegram).
- Scheduled messages with files (kept encrypted, sent only while the program runs, never
  silently after a missed time) and local rules that mute, sort or route incoming messages
  (`docs/scheduling-rules.md`).
- Experimental and off by default: a shared calendar view (week grid and agenda) with an optional
  Busy blocker and real-time sync between accounts, and optional editing of appointments
  after a confirmation (`docs/calendar.md`), and
  WebAssembly plugins that run in a sandboxed process of their own, with a settings page and a
  permission dialog (`docs/plugins.md`), and local translation (an installed `bergamot`
  engine in a sandboxed helper; models only downloaded on a click, after seeing host, size and
  checksum) and local summaries (a model server on your own machine or network; nothing goes to
  a cloud service), see `docs/ai.md`.
- Calls: voice and video calls through Nextcloud Talk (one-to-one through the internal signaling, groups
  through a signaling server with a media server) and Matrix (one-to-one, VoIP version 1), with
  the lock level "transport only"; Teams, Telegram and Matrix room calls show a hint only. The
  interface has a ring window, a call window with tiles, an honest lock and a direct or relayed
  notice, a call list with missed calls, a settings page for devices and "Hide my IP address", and
  ring rules that follow your notification rules. A call button appears only where the account can
  call and the media program is there; an incoming call rings with a tone made by the program (and
  an outgoing one plays a ringback) on the chosen speaker, held back by the same rules. Calls are
  tested against mocks, against local containers (Talk, a signaling server with Janus and coturn,
  Synapse) and against the browser clients Element Web and the Talk web UI in those containers, all
  on one machine with synthetic devices; never against a real server or over the internet (the demo
  runs calls through a synthetic engine). Video is VP8, encoded and decoded in pure Rust inside the
  sandboxed media program (`docs/video-codec.md`), and is chosen when the call starts: one to one on
  Talk and Matrix, and in Talk group calls through a signaling server.
  See `docs/calls.md`, `docs/calls-architecture.md`, `docs/talk.md` and `docs/matrix.md`.
- **Devices of calls.** A microphone, speaker or camera is open only while an answered call needs
  it (or while you run a test on the settings page), and closes at hang-up, lock and panic. No
  recording, no global key for push-to-talk. See [docs/device-privacy.md](docs/device-privacy.md).
- **Screen sharing in video calls.** A screen is asked for only through the desktop portal on a
  Wayland session, in the system's own dialog each time; a notice with a *Stop* button stays in
  the call window, the main window and the tray tooltip while it lives; X11 is refused. The
  picture goes out on the call's video track in place of the camera. See
  [docs/screen-sharing.md](docs/screen-sharing.md).
- `whinchat-gui` (the `whinchat` binary): a Qt Quick front end on top of the
  trait. Sign-in in a window of the app (Qt WebEngine, nothing stored; passkeys and security keys
  have not been tried against the real service) or with a device code, conversations with
  unread markers, history, sending, live incoming messages, presence, English,
  German and French (machine translated) texts (Fluent), light and dark theme. `whinchat --demo` starts
  with synthetic data and no network. See the next section for accounts,
  protection levels and privacy.

### Accounts, protection and privacy

- **Several accounts at once.** Any number of accounts of any of the five services, for
  example two Teams accounts of different tenants next to a Nextcloud Talk
  account. Each account has its own name, colour and abbreviation, shown as a
  badge in the merged conversation list.
- **Areas.** Accounts can be grouped into areas (for example Work and Private)
  that you create yourself. An area shows only the conversations of its
  accounts; "All" shows everything.
- **Protection levels.** Every account and conversation shows one of four
  levels, each with its own padlock icon, a label and a tooltip: unprotected,
  encrypted (protected in transit, the provider can read messages), end-to-end
  encrypted, and quantum-safe (end-to-end encrypted, with post-quantum
  cryptography in the end-to-end method and in the transport; no backend
  reaches it yet). The level
  is taken from what the real connection negotiated (TLS version, key exchange,
  read from the connection itself), not from configuration; a details dialog shows the facts. A backend that
  reports nothing shows "unknown".
- **Unprotected connections are blocked by default.** The account is marked as
  blocked until you allow it for that account, behind a warning. Certificate
  checks cannot be switched off, and the lowest TLS version accepted is 1.2.
  TLS is rustls (aws-lc-rs) with the system's trust store and the
  post-quantum hybrid X25519MLKEM768 offered first; see [docs/tls.md](docs/tls.md).
- **Optional quantum-safe-only mode.** A global setting that refuses every
  connection without a post-quantum key exchange (off by default). The
  handshake is checked before any request data is sent, also through a proxy.
- **Privacy settings.** Per account: read receipts, and
  every optional feature of the data sheet (for example link previews, GIFs, presence).
  Globally: load external content only on click (on by default), notifications without
  message text, and "delete all local data". A picture address in a message stays a link:
  Whinchat never loads a picture from it (pictures come from attachments, read in the
  sandboxed decoder, and from link previews you ask for).
- **Settings backup.** Export your settings (look, areas, account names and choices; never
  passwords, tokens or messages) to a file, plain or **encrypted with a passphrase** in the age
  format (`age -d` opens it), and import them with a preview, one switch per part, and an undo.
  See [docs/backup.md](docs/backup.md).
- **Data sheet.** For each account, which feature talks to which hosts, which
  kinds of data it sends, whether a host belongs to a third party and whether
  you can switch the feature off.
- **OpenPGP messages (experimental, off by default).** Encrypt what you send with the
  public keys of the people you choose, over any account, and read what they send you; keys from
  a file, the Web Key Directory or a key server (only when you ask), your own key in a file or on a
  smartcard or YubiKey through the GnuPG agent. A changed key is never used until you decide.
  Metadata, files and forward secrecy are not covered. See [docs/pgp.md](docs/pgp.md).
- **Whinchat-to-Whinchat encryption with MLS (experimental, off by default, not externally
  audited).** Two Whinchat users encrypt a one-to-one chat of Nextcloud Talk or Mattermost end to end
  with MLS (RFC 9420, OpenMLS), carried as normal messages; both have to agree, a safety number with a
  QR code verifies, nothing falls back to plain text. The provider still sees the metadata; not
  post-quantum. See [docs/mls.md](docs/mls.md).
- **Keys and trust.** One place for your OpenPGP keys and your contacts' keys: origin, dates,
  fingerprint, trust level (unknown, seen, verified, blocked, kept only on your computer), new
  key, renew, revoke, passphrase-protected backup, fingerprint comparison with a QR code
  (shown, or scanned with the camera or from a picture, read in the sandboxed decoder), and
  Matrix device verification in its own section. See [docs/keys-and-trust.md](docs/keys-and-trust.md).
- **Message cache and search.** Messages you have seen are kept encrypted on this
  computer (the key is in the system keyring; without a keyring the cache stays off) so
  you can read them offline and search all accounts (filters: accounts, area, person, days
  from a calendar picker or presets, attachment kind, one conversation). The cache is local only and never
  sent anywhere; retention per account, and it is deleted by sign-out and "delete all
  local data". See [docs/cache.md](docs/cache.md).
- **For organisations.** Policy files in `/etc/whinchat/policy.d` that can only
  restrict (fixed settings, allowed backends and servers, quantum-safe only,
  retention limits, no plugins, a required proxy), an own certificate authority, an
  HTTP(S) proxy (also for plugins, link previews and model downloads, with the checks that
  replace address pinning) and a support bundle that holds no content; see
  [docs/enterprise.md](docs/enterprise.md).
- **Panic lock, self-destructing cache, tracker remover.** One key press (Ctrl+Alt+L) or the
  tray menu locks Whinchat: the window is covered, the cache key leaves memory, the drafts are
  deleted, an optional passphrase unlocks. The cache can delete messages after 1 hour, 1 day, 7, 30 or 90
  days or 1 year, or keep them for ever; an organisation can set a limit. Links
  lose their tracking parameters when opened or copied. See
  [docs/privacy-features.md](docs/privacy-features.md) for what each protects and what not.
- **Link previews on click.** A link shows its host and a "Preview" button; only
  the click fetches the page, in the interface process with the plugin provider's
  protections (public https hosts only, every address checked and pinned, redirects
  re-checked, size and time limits, no cookies or referrer). A decoder process with no
  network and no files reads the page. One switch in the privacy settings; see
  [docs/link-previews.md](docs/link-previews.md).
- **Crash reports, opt-in.** Off by default; then nothing is written. When on, a crash leaves a
  small local report (versions, system, place in the code, counts; never message content, names,
  addresses, tokens, keys or links). You review every field and the exact text before anything
  is sent, and there is no server and no default address: sending needs an https address
  you enter yourself. See [docs/crash-reports.md](docs/crash-reports.md).
- **Local connection log.** The outgoing connections of the last 24 hours
  (time, host, feature, data category, bytes sent and received, account),
  kept on this machine. It never holds message content.
- **A careful profile.** Only one Whinchat runs on a profile at a time (a second start ends
  with a message on the terminal). A profile written by a newer version is not opened, so
  this version never changes it. A settings file that cannot be read is moved aside
  unchanged, never written over. See [docs/data-layout.md](docs/data-layout.md).
- **Fail closed.** When the state of the Whinchat encryption (MLS) is lost or cannot be read,
  its chats on Talk and Mattermost send nothing in plain text until you choose "Start
  again". When the OpenPGP key list is missing although one was saved before, OpenPGP is
  blocked (nothing is encrypted or signed) until you put the copy back or choose "Start with
  an empty key list" (`docs/pgp.md`).
- **Threat model.** What Whinchat protects against whom, and the known gaps:
  [docs/threat-model.md](docs/threat-model.md) (short form in `SECURITY.md`).

<p align="center">
  <img src="docs/screenshots/demo-light.png" alt="Whinchat with demo data, light theme" width="48%">
  <img src="docs/screenshots/demo-dark.png" alt="Whinchat with demo data, dark theme" width="48%">
</p>

Known limits (the full list is in [docs/known-limitations.md](docs/known-limitations.md)): calls are tested against mocks, local containers and browser clients on one machine, never against a real server or over the internet; the interface has only been run against demo data and local test servers, not yet against live services in everyday use. Nextcloud Talk has no
link previews, and its rooms are not
end-to-end encrypted. Matrix has no link previews and only one-to-one calls. Its data sheet lists only the
homeserver you enter (media live there too; other homeservers in a federated
room are the homeserver's business, not a Whinchat connection). The transport
report for a Matrix account comes from the real connection of the SDK's HTTP
client (see `docs/tls.md`). The command line client works with one Teams account
(`--profile` keeps separate sign-ins).

## Verifying a download

Release tarballs and `SHA256SUMS` are signed with an OpenPGP key (Ed25519). Import
`packaging/release-signing-key.pub`, compare the fingerprint with this one, then verify:

```
CC83 BA26 4999 23C3 DCE9  4C83 FC29 7F71 B3DB AFC6
```

```sh
gpg --import packaging/release-signing-key.pub
gpg --fingerprint CC83BA26499923C3DCE94C83FC297F71B3DBAFC6
gpg --verify whinchat-X.tar.gz.asc whinchat-X.tar.gz
gpg --verify SHA256SUMS.asc SHA256SUMS && sha256sum -c SHA256SUMS
```

## Build and test

Rust (edition 2024), a C++ compiler, Qt 6.5 or newer with Quick and Quick Controls
(`qt6-base`, `qt6-declarative`, `qt6-svg`, `qt6-multimedia`, `qt6-webengine` on Arch) and libdbus are needed.
Secret storage needs a running Secret Service (GNOME Keyring, KeePassXC and
similar).

```sh
scripts/dev.sh build     # build the workspace
scripts/dev.sh test      # run the tests
scripts/dev.sh check     # fmt, clippy, cargo audit, cargo deny, gitleaks
scripts/dev.sh install   # install whinchat, whinchat-host and whinchat-cli to
                         # ~/.local/bin, the desktop entry and the icons under
                         # ~/.local/share
scripts/dev.sh hooks     # enable the git hooks (secret scan before commit)
```

## Graphical client

New here? `docs/manual.md` is the short user manual (install, first start, accounts, privacy, calls, troubleshooting). The same manual is in the app, with a search, in English, German and French: F1 (or the question mark in the left bar), then "Open the manual". A setup assistant runs on the first start of a new profile; Settings > General can run it again.

After `scripts/dev.sh install` Whinchat is in the application menu, or run
`whinchat`. Options: `--demo`, `--lang en|de|fr`, `--theme <name>` (`system`, `light`,
`dark`, `high-contrast-light`, `high-contrast-dark`, `solarized-light`, `solarized-dark`),
`--accent <#rrggbb>`, `--settings <file>`. `--version` and `--help` print and quit
at once; they never open a window or read a profile. Unknown options are left to Qt. Themes: `docs/themes.md`. `packaging/arch/PKGBUILD` is a draft for Arch Linux.

Every account runs in its own process, `whinchat-host`, which the interface starts
and watches (`docs/ipc.md`); the interface holds no sign-in or token. Install
`whinchat-host` in the same directory as `whinchat` (`scripts/dev.sh install`, the
packages and `cargo build` do): it is looked for there and never through `PATH`.
Debug builds only: `WHINCHAT_HOST=<absolute path>` names it when it is somewhere
else (for `cargo run -p whinchat-gui` without a workspace build), and `--in-process`
(or `WHINCHAT_IN_PROCESS=1`, with `cargo run -p whinchat-gui --features in-process`)
keeps the backends in the interface process for debugging. `whinchat --demo` always uses synthetic backends inside the process;
`--demo --process starting|running|restarting|failed|stopped|mixed` shows the
process states.

The QML unit tests run headless with `tools/run-gui-tests.sh` (needs Qt 6's
`qmltestrunner`; extra options such as `-input <file>` go to the runner).

## Test instance for Nextcloud Talk

`scripts/talk-instance.sh up` starts a throw-away Nextcloud with Talk in a
container on `127.0.0.1` for integration tests, with synthetic users and a
self-signed certificate; `down` removes it. Details and the facts verified
against it are in `docs/talk-test-instance.md`.

## Test instance for Matrix

`scripts/matrix-instance.sh up` starts a throw-away Synapse in a container on
`127.0.0.1` with synthetic users and its own certificate;
`scripts/matrix-integration.sh` runs the ignored integration tests against it
and removes it again. See `docs/matrix-test-instance.md`.

## Test instance for Mattermost

`scripts/teamserver-instance.sh up` starts a throw-away Mattermost with PostgreSQL in two
containers on `127.0.0.1` with synthetic users and its own certificate;
`scripts/teamserver-integration.sh` runs the ignored integration tests against it and removes it
again (it says SKIPPED without podman). See `docs/mattermost.md`.

## Command line

```sh
whinchat-cli login                 # personal account; --kind work, --browser
whinchat-cli accounts
whinchat-cli chats --limit 10
whinchat-cli read notes            # `notes` is your notes chat
whinchat-cli send notes "hello"
whinchat-cli presence busy         # or: presence, presence auto
whinchat-cli watch                 # live events, Ctrl+C ends
```

`--json` prints JSON, `--profile NAME` keeps a separate sign-in. Tokens are
stored in the desktop keyring only; without one the CLI refuses to work with an account.

## Priorities

1. Security
2. Stability
3. Maintainability

## On AI-assisted development

This project is developed with substantial help from AI coding tools.
Design decisions, architecture, and review are mine; a large share of
the code is machine-generated and then reviewed. I consider this worth
stating plainly rather than leaving it to be discovered.

What this means in practice: every dependency is checked with
cargo-audit, the handling of credentials and network traffic is
reviewed deliberately, and the protocol layer is covered by tests.

What it does not mean: I cannot offer security guarantees. This is a
spare-time project by one person, not an audited product. It handles
credentials for services that matter to you, and you should weigh that
before using it. If you find a problem, please open an issue.

## Licence

Whinchat is licensed under GPL-3.0-or-later. The full text is in `LICENSE`.

Parts of the code come from other projects under other licences:

- Parts of the protocol layer in `crates/whinchat-backend-corp` are derived
  from OST (https://github.com/RandyNorthrup/ost), Copyright (c) 2026 Randy
  Northrup, MIT licence. The files keep their SPDX lines. The list of derived
  files, the changes made and the MIT text are in `THIRD-PARTY-LICENSES.md`.

Artwork and fonts shipped with the program:

- The logo and branding files in `assets/branding` (also copied to
  `crates/whinchat-gui/qml/assets/brand`) are an original work of the project,
  licensed under CC BY-SA 4.0. The text is in `assets/branding/CC-BY-SA-4.0.txt`,
  the notice in `assets/branding/LICENSE`. The name "Whinchat" and the logo are
  reserved as trademarks; the licence grants no right to use them in a way that
  suggests an official or endorsed product.
- The icons in `crates/whinchat-gui/qml/assets/icons` are Phosphor Icons,
  Copyright (c) 2023 Phosphor Icons, MIT licence, except the four
  `security-*.svg` files for the protection levels: they are original drawings
  of the project and fall under the licence of this repository
  (GPL-3.0-or-later).
- The fonts in `crates/whinchat-gui/qml/assets/fonts` are Atkinson Hyperlegible
  (Regular and Bold), Copyright 2020 Braille Institute of America, Inc., SIL
  Open Font License 1.1.

The MIT text for the icons and the OFL text for the fonts are in
`THIRD-PARTY-LICENSES.md`.
