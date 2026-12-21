# Matrix

`whinchat-backend-matrix` talks to one homeserver the person names, through the
matrix-rust-sdk (password sign-in, end-to-end encryption with the SDK's
encrypted sqlite store). `docs/matrix-test-instance.md` describes the local
Synapse the integration tests run against.

## Verification of keys

- Another device of the own account and other people are verified by comparing
  emoji (SAS). Verifying a person needs a direct chat with them: the request
  travels as a message of that room.
- Nothing is accepted or confirmed by the program itself. An incoming request
  only becomes a state (`Requested`) and a notification; `accept_verification`
  and `confirm_verification` are called by the person's clicks.
- `list_members` returns the joined members of a conversation (not the own
  account) with `Verified` or `Unverified` for an encrypted room and
  `NotApplicable` for a plain one. The interface shows a shield for it.

## Key backup (opt-in)

- Off until the person sets it up (`enable_key_backup`). It creates the
  server-side key backup and secret storage with the SDK's recovery API and
  returns the recovery key once. Whinchat never stores the key, logs it or
  records it in the traffic log; the interface shows it on screen once and puts
  it on the clipboard only when the person clicks "Copy the key".
- Setting it up again is refused (`Conflict`) because the SDK would silently
  replace the key the person wrote down. A backup that exists on the server
  but is unknown to this device is restored, not replaced.
- `restore_key_backup` opens the secret storage with the typed key, imports the
  secrets and then asks for the room keys of the encrypted rooms. A wrong key is
  `PermissionDenied`. `key_backup_state` says `Disabled`, `Incomplete` (a backup
  exists but this device lacks its secrets) or `Enabled`.
- The only host involved is the homeserver. The data sheet lists the flow
  `key-backup`.

## Single sign-on in the browser

- The sign-in form asks the homeserver what it offers (`GET /_matrix/client/v3/login`, no
  credentials) when the address is typed. Only when the server lists `m.login.sso` the form
  shows "Sign in with single sign-on", or one button per identity provider (at most 32;
  an id that is not a plain path segment, a name with control characters and duplicates are
  dropped). The password form stays.
- The click starts `begin_sso_sign_in(provider, redirect)`. The **interface** listens on
  `127.0.0.1` (the backend's sandbox has no listening socket): a port the system picks, the
  path `/sso/<128 random bits>`, only a `GET` with `Host: 127.0.0.1:<port>` (DNS rebinding is
  refused), 3 s to send the request head, 8 KiB at most, 32 wrong requests at most, 5 minutes
  in all. The first good request is answered with a static page (no token, no scripts, no
  referrer: `Referrer-Policy: no-referrer`, `Content-Security-Policy: default-src 'none'`)
  and the listener is closed; a second request has nowhere to go. A callback without a
  `loginToken` ends the sign-in as declined. Cancelling closes the listener.
- The backend builds `<server>/_matrix/client/v3/login/sso/redirect[/<provider>]?redirectUrl=...`
  (the redirect must be `http://127.0.0.1:<port>/...`, nothing else), the page opens in the
  system browser and is shown as a link as well. The address the browser arrived at is
  checked again by the backend (same port and path, exactly one `loginToken`) and the token
  is exchanged with `m.login.token`. The token is a secret: never logged, never in an error,
  never in the state.
- The program contacts the homeserver only; the identity provider is reached by the browser.
  The data sheet lists the optional flow `sso-sign-in`.
- No password is typed, so the one-time authentication that sets up cross-signing cannot be
  answered: it is tried without and the account stays as it is when the server asks for more.
  The new device is then unverified until another device verifies it (see above).
- Tests: parsers and the address check in the crate (`sso/tests.rs`), the listener
  (`core/sso/tests.rs`: wrong state, wrong host, a second request, no token, timeout, silent
  and oversized requests, cancel), the hub against a fake backend (`core/tests/sso.rs`), QML
  (`tst_spaces_sso.qml`) and the fuzz targets `matrix_sso` and `gui_sso_request`. There is no
  single sign-on provider in the local Synapse (it would need a real or emulated identity
  provider), so the exchange of the token is tested against the container with a token Synapse
  issues itself (`single_sign_on_trades_a_login_token`, see `docs/matrix-test-instance.md`);
  the flow document and the failure cases are tested against a local TLS server in the crate.

## Spaces

- A space is a room of type `m.space` that lists rooms with `m.space.child` events (an event
  without a `via` is a removed link). A room may claim a parent with `m.space.parent`; the claim
  counts only when the parent lists the room. `list_spaces` returns the joined and the invited
  spaces with their children and parents. A space is not a conversation: it is no longer in the
  conversation list.
- `space_hierarchy(space, limit)` asks `GET /_matrix/client/v1/rooms/{roomId}/hierarchy`
  (pages of 100, at most 1000 rooms, 2 MiB per page) and returns the rooms and spaces below
  with name, topic, member count, "suggested", the servers to join through and whether the
  account has joined them. Ids, server names and texts from the answer are checked and capped.
- `join_space_room(room, via)` joins a room or space, or accepts the invitation to it. It is
  called only by a click.
- The interface (`Capabilities::spaces`, Matrix only) shows a switcher above the list: "All
  conversations" and one chip per space (nested spaces indented, unread counts, invitations
  marked). A chosen space filters the list to its rooms and the rooms of the spaces below
  it. "Rooms to join" lists the rooms of the chosen space the account has not joined, each
  with a "Join" button. Without a space (or on another backend) nothing of it is shown.
- Not done: space avatars (a picture would need a media request per space).

## Mentions, pinned messages, threads, polls

The "@ me" view reads `m.mentions.user_ids` (nothing is searched in the text); pins are the state
event `m.room.pinned_events`; a thread is a relation of type `m.thread`; polls are read in the stable
and the unstable spelling and sent with the unstable one. Details and limits in
`docs/conversations.md`. Not tested against a real homeserver here (the Synapse test instance of
`docs/matrix-test-instance.md` is the place for it).

## Not supported

- **OIDC-native sign-in** (the account-management flow of the newest servers): the sign-in
  uses the classic `m.login.sso` / `m.login.token` exchange, which servers keep for clients
  that are not registered with the identity provider.
