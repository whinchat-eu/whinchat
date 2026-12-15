# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Cargo workspace with two crates: `whinchat-protocol` and
  `whinchat-backend-corp`.
- `whinchat-protocol`: the `Backend` trait and its types for accounts,
  conversations, messages and presence.
- `whinchat-protocol`: Fluent localisation scaffold (`Localizer`), English as
  the default and the fallback.
- `whinchat-backend-corp`: sign-in, push channel, configuration, networking,
  redaction and sanitising code, and the API clients for chats, messages,
  teams and channels, derived from OST (MIT). See `THIRD-PARTY-LICENSES.md`.

### Known issues

- Texts of the backend are English only: `crate::i18n` in
  `whinchat-backend-corp` returns the source text. Five tests that need real
  localisation are ignored until the backend uses Fluent.
- `cargo audit` reports three unmaintained crates (`zvariant`,
  `zvariant_derive`, `zbus_names`), pulled in by `keyring`.
