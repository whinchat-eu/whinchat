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
- A feature the person switched off in the data sheet is not offered: its
  `Capabilities` flag is `false`, and its calls fail with `PermissionDenied` (or
  `Unsupported`) before any request. The switches of the privacy page itself stay:
  `read_receipts` (reading then tells the service nothing) and `typing_indicator`,
  which no backend sets, because no call of the trait sends typing notices.
- `whinchat_protocol::contract` (feature `contract`, tests only) checks these rules and
  sending, editing, deleting, reading and files once for all backends. Every backend
  runs it against its own mock or fake (`the_backend_keeps_the_contract`; Matrix
  against the local Synapse in `tests/integration.rs`, the demo without a network).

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
  mentions, format })`. A plain message is routed to `send_message` by default. Flags:
  `replies`, `mentions`. `format` is the formatted text (`richtext::Document`) when the
  message uses formatting; `text` and `mentions` then already hold the degraded text for
  the capabilities `rich_text` of the backend, so a backend that ignores `format` sends
  readable plain text. `edit_message_with` is the same for an edit. Details: `docs/formatting.md`.
- `edit_message`, `delete_message` (flags `edit_messages`, `delete_messages`),
  `react(.., emoji, ReactionAction::Add | Remove)` (flag `reactions`).
- `Message` carries `reactions`, `edited`, `deleted`, `reply_to` and
  `mentions`. A `Mention` is `{ start, len, account_or_user_id }`; `start` and
  `len` count Unicode scalar values, not bytes and not UTF-16 units.
- `search_people(account, query, limit)` for mention completion (flag
  `people_search`).
- `conversations_page(account, cursor, limit)` (flag `conversation_paging`) and
  `search_conversations(account, query, limit)` (flag `conversation_search`): the list in
  pages and the title search over all conversations, see `docs/conversations.md`.
- Events: `MessageEdited`, `MessageDeleted`, `ReactionsChanged`.

Each action fails closed before any request when the person switched the
matching feature off (`reactions` for `react`; `edit` for `edit_message` and
`delete_message`; the capability flags follow the switches) and when the backend
does not offer it (`ErrorKind::Unsupported`). Failures are classified the same
way in both backends: 401 `SessionExpired`, 403 `PermissionDenied`, 404
`NotFound`, 409 and 412 `Conflict`, 429 `RateLimited`, 400, 405 and 413
`InvalidInput`, 5xx and a lost connection `Network` (retryable).

### What each backend supports

| | Teams (corp) | Nextcloud Talk (selfhosted) |
| --- | --- | --- |
| Reply (`reply_to`) | yes; the quoted message is fetched and sent as a quote | yes (`replyTo`), needs server feature `chat-replies` |
| Mentions on send | yes; markup `<span itemtype="http://schema.skype.com/Mention" itemscope itemid="N">` plus the `mentions` property, text escaped, at most 100 per message | yes; written as `@"<user id>"`, ids and ranges validated, at most 100 |
| Mentions on `Message` | yes; read from the span form and from Graph style `<at id="N">` | yes; from `{mention-userN}` placeholders, users and guests (not `@all`/calls) |
| Formatting | HTML through the same sanitizer as received HTML; everything (`docs/formatting.md`) | Markdown; no underline, colour or headings (a heading is a bold line) |
| Edit | own, not deleted, not voice messages; a quote stays in place | `PUT`, needs `edit-messages` |
| Delete | soft delete; own tombstones are not listed, `deleted` arrives with the event | `DELETE` (200 and 202); tombstones are listed with `deleted` set and no text |
| Reactions | the six standard ones (like, heart, laugh, surprised, sad, angry), other emoji give `InvalidInput` | the server's `supported-reactions` list; adding twice is fine (409 is success) |
| `search_people` | the people/contacts search, own account and unusable ids dropped, at most 25 | the user autocomplete, own account and groups dropped, at most 25 |
| Events | from push (`MessageUpdate` with edit/delete marks and `emotions`) | from the system messages `message_edited`, `message_deleted`, `reaction*` |
| Capabilities | static, minus the switches | probed from `/ocs/v2.php/cloud/capabilities` (feature list and reactions), cached for one hour; all `false` until the first probe |

Notes for Talk. The server's long poll does not report bookkeeping messages
posted between two polls, so an idle poll is followed by a look at the newest
messages, and a reaction event is built from the message as the server holds it
now (the parent in the system message can lag). The history list is topped up
with older pages so bookkeeping messages do not shorten it. Both backends
count mention ranges in Unicode scalar values.

## Mark as unread and mute (`mark_unread`, `mute_chats`)

- `mark_unread(account, conversation, unread)` sets or clears the "marked unread" flag the
  service keeps for the conversation (Matrix `m.marked_unread`, Telegram
  `toggleChatIsMarkedAsUnread`). Flag: `mark_unread`. A backend with the flag also counts a
  marked conversation as at least one unread and reports `Event::Unread` when it changes.
- `set_muted(account, conversation, MuteSetting)` with `Off`, `Until(ms)` (end time, ms since
  the epoch) and `Forever`. Flag: `mute_chats`. A service without durations holds `Until`
  as `Forever`; the caller sends `Off` at the end. `Off` must not undo a mute the person set
  elsewhere (Matrix removes its rule only when it is a mute).
- Both default to `ErrorKind::Unsupported`; the flags are false by default. The GUI keeps the
  mute and the mark locally in any case (`docs/comfort.md`).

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
- `list_members(account, conversation)` returns the people of a conversation
  except the own account as `Member { person, verification }`
  (`NotApplicable` when the conversation is not encrypted).
- Nothing is accepted or confirmed on its own: the interface calls
  `accept_verification` and `confirm_verification` only on the person's click.

## Key backup (`Capabilities::key_backup`)

Opt-in backup of the encryption keys with a recovery key.

- `key_backup_state(account)` returns `KeyBackupState`: `Disabled`,
  `Incomplete` (a backup exists, this device lacks its secrets), `Enabled` or
  `Unknown`.
- `enable_key_backup(account)` sets it up and returns the `RecoveryKey` once.
  It fails with `Conflict` when a backup exists (a second key would replace
  the one the person wrote down). The key is never stored by Whinchat, never
  logged and never recorded in the traffic log; `RecoveryKey` prints as
  `RecoveryKey(<redacted>)` and erases its text on drop.
- `restore_key_backup(account, key)` opens the backup with the key the person
  typed; a wrong key is `PermissionDenied`.

## Single sign-on in the browser (`Capabilities::sso_sign_in`)

For a service that signs in on its own web page and sends the browser back to the program
(Matrix `m.login.sso`).

- `sso_options()` asks the service what it offers: `SsoOptions { password, sso, providers }`
  (`IdentityProvider { id, name }`). It needs no sign-in and works on a fresh instance.
- `begin_sso_sign_in(provider, redirect)` returns a `SignInPrompt` with the page to open
  (`needs_response` is true). `redirect` is a loopback address of the interface, `http://127.0.0.1:<port>/...`
  (anything else is `InvalidInput`): the interface listens there because a backend host has no
  listening socket. `provider` is one of the ids of `sso_options`, or `None`.
- `complete_sign_in(prompt, Some(address))` takes the address the browser arrived at. The backend
  checks it against the redirect (same port and path, one `loginToken`) and signs in; a
  second call with the same prompt is `InvalidInput`. The token is never logged.
- The defaults answer `Unsupported`.

## Spaces (`Capabilities::spaces`)

- `list_spaces(account)` returns the joined and invited `Space`s (`id`, `name`, `parents`,
  `children`, `invited`). A space is not in `conversations`.
- `space_hierarchy(account, space, limit)` returns the `SpaceRoom`s below a space as the server
  lists them (`kind` `Room` or `Space`, `joined_members`, `joined`, `suggested`, `via`).
- `join_space_room(account, room, via)` joins a room or space, or accepts an invitation.
- The defaults answer `Unsupported`; the interface hides the switcher without the capability.

## Stepwise sign-in (`Capabilities::stepwise_sign_in`)

For a service that asks for one input after the other (Telegram: phone number,
code, password), `begin_sign_in` returns the first prompt and
`continue_sign_in(prompt, input)` takes one input and returns
`SignInOutcome::Next(prompt)` or `SignInOutcome::Done(account)`.

- The prompt is a `SignInPrompt` with `needs_response` true and an empty `url`.
  `user_code` names the input that is asked for, in the backend's own words
  (Telegram: `phone`, `code`, `password`); the interface shows one field and
  looks the label up by that word. `id` is the same for all steps of one
  sign-in; a prompt with another id is refused with `InvalidInput`.
- A wrong input fails with `InvalidInput` (or `RateLimited`, `SignInExpired`,
  `SignInBlocked`) and the same prompt stays valid. `Done` is the account, as
  `complete_sign_in` returns it.
- The input can be a password. It is never printed: on the wire it is a
  `Redacted` string (`Debug` prints `Redacted`), and a backend keeps it in no
  log, error or state. `complete_sign_in` of such a backend is `Unsupported`.
- The default of `continue_sign_in` is `Unsupported`; the flag is false.

## Status sync

Nothing in the trait. A local feature reads the calendar and calls
`set_presence(account, Some(Presence))`, which already names the account;
`Presence` is serialisable.

## Feature keys

`feature::CALENDAR`, `CALENDAR_SYNC`, `ATTACHMENTS`, `REACTIONS` and `EDIT` are
the keys for the data sheet and for the per-account switches, next to the
existing ones.

## Faults

Every HTTP backend runs one fault table (`whinchat_tls::test_faults::table`, feature
`test-server`, never in a release): a fault proxy sits between the backend and its mock server
(Talk, Mattermost, Teams: unit tests) or the local Synapse (container test) and breaks the
requests of one call. Each call must end within a bound with the expected error kind, send a
bounded number of requests, and a send under a fault is never repeated by the backend (no
doubled message). Telegram runs the rows TDLib can carry against its fake (errors, a hung TDLib,
no network); TDLib owns the connection and its certificates.

| Fault | Expected | Notes |
| --- | --- | --- |
| 401 (token expired) | `SessionExpired` | the event stream ends; the interface makes one call and shows "sign in again" |
| 403 | `PermissionDenied` | |
| 429, with and without `Retry-After` | `RateLimited`, at most 4 tries | Talk, Teams and Matrix send a request once and leave the retry to the caller (Matrix: the SDK's own retries are off, they waited up to a quarter of an hour). Mattermost waits out up to 3 short waits (up to 60 s each); a longer wait fails at once. A `Retry-After` date is not read: the backend's own backoff applies |
| 5xx | `Network` (500 with a Matrix error body: `Service`) | 502, 503 and 504 are a gateway that cannot reach the server. No backend repeats a send after a 5xx |
| broken JSON | `Service` | |
| slow server (2 s) | success | |
| connection dropped or refused | `Network` | a restarted server is used by the next call |
| no answer (timeout, a connection lost in standby) | `Network` within the request timeout | Talk, Mattermost, Teams 60 s; Matrix 30 s (the SDK); Telegram 30 s |
| untrusted certificate, certificate for another name | `Network` | told as a network error; its next step names the server address and the authorities under Settings > Network |

A backend process that hangs (SIGSTOP), dies (SIGKILL) or keeps one call open does not slow the
other accounts or the interface (`core/tests/process.rs`, measured: about 15 ms per step of the
other account, about 1 ms per snapshot). A stopped process is ended by the watchdog after three
missed pings; its open calls fail with `Network` and are not repeated.
