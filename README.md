<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/branding/svg/whinchat-logo-dark.svg">
    <img src="assets/branding/svg/whinchat-logo-light.svg" alt="Whinchat" height="96">
  </picture>
</p>

# Whinchat

A multi-protocol desktop messenger for Linux, written in Rust.

Whinchat brings conversations from several services together in one
place. Microsoft Teams is the first supported backend; Nextcloud Talk
is planned. The protocol layer is kept separate from the interface so
that further services can be added without touching the UI.

Whinchat is an independent project. It is not affiliated with,
endorsed by, or supported by Microsoft or any other service provider
it connects to. All product names and trademarks belong to their
respective owners.

## Status

Early development. Not ready for daily use.

What exists today:

- `whinchat-protocol`: the `Backend` trait, its error, event and data
  types, and the Fluent localisation scaffold. A UI talks to this crate only.
- `whinchat-backend-corp`: the Microsoft Teams backend, implementing the trait
  (accounts, conversations, messages, presence, live events).
- `whinchat-cli`: a small command-line client on top of the trait.
- `whinchat-gui` (the `whinchat` binary): a Qt Quick front end on top of the
  trait. Sign-in in a window of the app (Qt WebEngine, nothing stored, passkeys and security keys work) or with a device code, conversations with
  unread markers, history, sending, live incoming messages, presence, English
  and German texts (Fluent), light and dark theme. Several backends can run at
  the same time; `whinchat --demo` starts with synthetic data and no network.

<p align="center">
  <img src="docs/screenshots/demo-light.png" alt="Whinchat with demo data, light theme" width="48%">
  <img src="docs/screenshots/demo-dark.png" alt="Whinchat with demo data, dark theme" width="48%">
</p>

Known limits: one Teams account per process (the backend code keeps its state
per process; use `--profile` with the command line client for more), and no
attachments, reactions or calls yet.

## Build and test

Rust (edition 2024), a C++ compiler, Qt 6 with Quick and Quick Controls
(`qt6-base`, `qt6-declarative`, `qt6-svg`, `qt6-webengine` on Arch) and libdbus are needed.
Secret storage needs a running Secret Service (GNOME Keyring, KeePassXC and
similar).

```sh
scripts/dev.sh build     # build the workspace
scripts/dev.sh test      # run the tests
scripts/dev.sh check     # fmt, clippy, cargo audit, cargo deny, gitleaks
scripts/dev.sh install   # install whinchat and whinchat-cli to ~/.local/bin,
                         # the desktop entry and the icons under ~/.local/share
scripts/dev.sh hooks     # enable the git hooks (secret scan before commit)
```

## Graphical client

After `scripts/dev.sh install` Whinchat is in the application menu, or run
`whinchat`. Options: `--demo`, `--lang en|de`, `--theme system|light|dark`,
`--settings <file>`. `packaging/arch/PKGBUILD` is a draft for Arch Linux.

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

GPL-3.0-or-later. See LICENSE.

The logo and branding files in `assets/branding` are licensed under CC BY-SA 4.0.
The name "Whinchat" and the logo are reserved as trademarks. See
`assets/branding/LICENSE`.

Portions derived from OST (https://github.com/RandyNorthrup/ost),
Copyright (c) 2026 Randy Northrup, MIT licence. See
THIRD-PARTY-LICENSES.md.
