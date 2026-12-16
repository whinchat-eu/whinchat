# Backend contract

The `Backend` trait in `crates/whinchat-protocol` is the only thing an interface
knows about a service. This page lists the optional parts. The required part
(sign-in, conversations, messages, `send_message`, presence, events, security,
privacy) is documented on the trait itself.

Rules that hold for everything below:

- Every optional method has a default that fails with `ErrorKind::Unsupported`.
  A backend overrides what it does and sets the matching `Capabilities` flag.
  An interface checks the flag first and hides the control.
- Every type in a signature is `Serialize + Deserialize` and is covered by the
  round-trip test in `wire_tests`, so a backend can run in its own process.
  New fields of `Message` and `Capabilities` have `#[serde(default)]`; older
  data still reads.
- What a backend learns on its own (edits, deletions, reactions, calendar
  changes) arrives through `Event`, never through callbacks.
- Code that builds a `Message` or `Capabilities` uses `..Default::default()`, so
  it stays valid when fields are added.

## Attachments (`Capabilities::attachments`, `max_attachment_bytes`)

- `Message::attachments` still holds the file names. `Message::attachment_info`
  lists `Attachment { id, name, mime, size, kind, thumbnail_available }`.
- `send_attachment(account, conversation, &AttachmentUpload)`. The bytes come
  from `AttachmentSource::Path` (any size; a file inside a folder the backend
  may read, for example below its data directory; the backend resolves the path,
  follows no link out of it and answers `PermissionDenied` otherwise) or
  `AttachmentSource::Inline` (at most `MAX_INLINE_BYTES`, 1 MiB). Why: a
  backend behind IPC must not receive a whole file in one message, and an
  interface cannot assume that both sides see the same file system.
- `fetch_attachment` and `fetch_thumbnail` return a stream of
  `AttachmentChunk { offset, data }` (at most `CHUNK_BYTES`, 64 KiB each). The
  caller passes `max_bytes`; the effective limit is the smaller of it and
  `Capabilities::max_attachment_bytes`. A file above the limit ends the stream
  with `ErrorKind::InvalidInput`; `size` is checked before the first byte moves.
- `MAX_ATTACHMENT_BYTES` (100 MiB) is the ceiling for every backend; each
  backend states its own limit in `Capabilities::max_attachment_bytes` (0 when it
  has no attachments).

## Message actions

- `send_message_with(account, conversation, &OutgoingMessage { text, reply_to,
  mentions })`. A plain message is routed to `send_message` by default. Flags:
  `replies`, `mentions`.
- `edit_message`, `delete_message` (flags `edit_messages`, `delete_messages`),
  `react(.., emoji, ReactionAction::Add | Remove)` (flag `reactions`).
- `Message` carries `reactions`, `edited`, `deleted`, `reply_to` and
  `mentions`. A `Mention` is `{ start, len, account_or_user_id }`; `start` and
  `len` count Unicode scalar values, not bytes and not UTF-16 units.
- `search_people(account, query, limit)` for mention completion (flag
  `people_search`).
- Events: `MessageEdited`, `MessageDeleted`, `ReactionsChanged`.

## Calendar (`calendar_read`, `calendar_write`)

- `list_calendars`, `list_events(account, TimeRange)` (all calendars of the
  account, recurring events expanded, times in ms since the epoch, UTC).
- `create_event`, `update_event`, `delete_event` (flag `calendar_write`).
  `update_event` and `delete_event` send the `etag` last seen; a stale one fails
  with `ErrorKind::Conflict`.
- `CalendarEvent::title` is `None` where the service hides it (private event,
  free/busy share). `origin_marker` marks events this program created for a sync,
  so a sync never mirrors its own events back.
- Event: `CalendarChanged`.
- `Capabilities::calendar` is the older, coarse flag for the interface; the
  two new flags say what the trait offers.

## Password sign-in (`password_sign_in`)

`sign_in_with_password(user, password, kind)` for services that sign in with a
name and a password (Matrix). The password is used for this one call and is
never stored or logged; only what the service hands back (a token) is kept, in
the keyring. A wrong password fails with `PermissionDenied`. The interface
shows a server, name and password form (`beginPasswordSignIn`, see
`docs/gui-contract.md`) for a backend that is listed with `needsPassword`; browser and device-code
sign-in stay as they are.

## Verification of keys (`device_verification`)

Emoji comparison (SAS) between two people or two devices of one account. All
methods name the account and fail with `Unsupported` by default.

- `start_verification(account, with)` returns a `VerificationId`;
  `with` is another person, or the own account for another device.
- `accept_verification(account, id)` answers a request from the other side.
- `verification_emojis(account, id)` returns the seven emoji
  (`VerificationEmoji { symbol, description }`) once the state is
  `EmojisReady`; before that `Conflict`.
- `confirm_verification(account, id, matches)`: the person compares the emoji
  on both screens. `false` ends the verification as failed.
- `cancel_verification(account, id)`.
- Event `Event::Verification(VerificationInfo { id, with, state })` with
  `VerificationState`: `Requested`, `Ready`, `EmojisReady(emojis)`,
  `Confirmed`, `Done`, `Cancelled { reason }`.
- A finished verification shows in `SecurityInfo::end_to_end.verification`
  (`Verified`; `Partial` when only some keys of a group are verified).

## Status sync

Nothing in the trait. A local feature reads the calendar and calls
`set_presence(account, Some(Presence))`, which already names the account;
`Presence` is serialisable.

## Feature keys

`feature::CALENDAR`, `CALENDAR_SYNC`, `ATTACHMENTS`, `REACTIONS` and `EDIT` are
the keys for the data sheet and for the per-account switches, next to the
existing ones.
