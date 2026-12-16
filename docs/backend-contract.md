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
- Everything a peer controls is untrusted. Names go through the one shared
  `whinchat_protocol::sanitize_filename` (no separator, control or invisible
  character, no leading dot, at most 255 bytes, never a Windows device name;
  idempotent; fuzzed by `filename_sanitize`). A size that differs from the
  announced one, a truncated body or more bytes than announced end the stream
  with an error (`DownloadGuard`). The first bytes are compared with the
  claimed media type (`content::check_content`); a mismatch (for example HTML
  announced as `image/png`) ends the stream with `ErrorKind::InvalidInput`. The
  contract has no `sniffed_mime` field on purpose: an interface never has to
  decide, it only sees a failed stream. The backends never decode an image.
- `AttachmentSource::Path` is read only from the backend's staging folder
  (`CorpBackend::staging_dir()`, `TalkBackend::staging_dir()`): the path is
  canonicalised, must stay inside, is opened without following a link, must be a
  regular file and must have the declared size. The interface copies a file
  there first. Nothing is read when the declared size is above the limit.
- Downloads run only on an explicit call; previews only on `fetch_thumbnail`.
  A redirect to another host is never followed. The privacy switch for
  attachments (`feature::ATTACHMENTS`, optional) and the security guard apply
  to every call; a host that is not in the data sheet for that feature is
  refused (Teams: `Refusal::NotAttachmentHost`).

| | Teams (corporate) | Talk (self-hosted) |
|---|---|---|
| `max_attachment_bytes` | 100 MiB | 100 MiB |
| Upload | OneDrive "Microsoft Teams Chat Files": one PUT up to 4 MiB, else an upload session with 5 MiB pieces; cancelled on drop; shared by invite, posted as a file record | WebDAV `PUT` into the Talk folder (`spreed` capability, default `/Talk`), then share with `shareType` 10; single `PUT`, streamed, no chunked upload (a web server in front may cap it lower: 413 and 507 map to `InvalidInput` and `Service`) |
| Download | Graph `/shares/u!.../driveItem/content` | WebDAV `GET` by path |
| Preview | AMS preview or Graph thumbnail, up to 8 MiB | `/index.php/core/preview`, up to 8 MiB |
| Hosts (data sheet) | `*.sharepoint.com` (per tenant), `1drv.com`, `svc.ms`, `asm.skype.com`, `asyncgw.teams.microsoft.com`, `teams.public.onecdn.static.microsoft`; third-party hosts are refused | the server's own host only |
| Channels | `Unsupported` (only chats) | all rooms |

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
- Teams reads the permission of its Graph token (`scp`) and offers reading with
  `Calendars.Read` and writing with `Calendars.ReadWrite`; without it the methods
  fail with `PermissionDenied` naming the permission. Nextcloud uses CalDAV.
  Details, limits and the mirroring rules: `docs/calendar.md`.
- `Capabilities::calendar` is the older, coarse flag for the interface; the
  two new flags say what the trait offers.

## Status sync

Nothing in the trait. A local feature reads the calendar and calls
`set_presence(account, Some(Presence))`, which already names the account;
`Presence` is serialisable.

## Feature keys

`feature::CALENDAR`, `CALENDAR_SYNC`, `ATTACHMENTS`, `REACTIONS` and `EDIT` are
the keys for the data sheet and for the per-account switches, next to the
existing ones.
