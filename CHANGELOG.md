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
- `whinchat-backend-corp`: texts through Fluent (`locales/en`, `locales/de`),
  `i18n::install` sets the app language; lists are joined with ICU list
  patterns. German texts fall back to English where missing.

### Known issues

- `cargo audit` reports three unmaintained crates (`zvariant`,
  `zvariant_derive`, `zbus_names`), pulled in by `keyring`.
