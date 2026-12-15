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

Portions derived from OST (https://github.com/RandyNorthrup/ost),
Copyright (c) 2026 Randy Northrup, MIT licence. See
THIRD-PARTY-LICENSES.md.
