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
  records it in the traffic log; the interface shows it on screen only.
- Setting it up again is refused (`Conflict`) because the SDK would silently
  replace the key the person wrote down. A backup that exists on the server
  but is unknown to this device is restored, not replaced.
- `restore_key_backup` opens the secret storage with the typed key, imports the
  secrets and then asks for the room keys of the encrypted rooms. A wrong key is
  `PermissionDenied`. `key_backup_state` says `Disabled`, `Incomplete` (a backup
  exists but this device lacks its secrets) or `Enabled`.
- The only host involved is the homeserver. The data sheet lists the flow
  `key-backup`.

## Mentions, pinned messages, threads, polls

The "@ me" view reads `m.mentions.user_ids` (nothing is searched in the text); pins are the state
event `m.room.pinned_events`; a thread is a relation of type `m.thread`; polls are read in the stable
and the unstable spelling and sent with the unstable one. Details and limits in
`docs/conversations.md`. Not tested against a real homeserver here (the Synapse test instance of
`docs/matrix-test-instance.md` is the place for it).

## Not supported

- **Single sign-on (SSO/OIDC).** Out of scope: it needs a real identity
  provider, which no test here may contact. Only password sign-in exists.
  A homeserver that offers only SSO cannot be used yet.
