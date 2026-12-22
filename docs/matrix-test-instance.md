# Local Matrix test instance

`scripts/matrix-instance.sh` runs a throw-away Synapse homeserver on this
machine for the integration tests of `whinchat-backend-matrix`. Nothing here is
real data, and nothing leaves the machine: no federation, no key servers.

```
scripts/matrix-instance.sh up      # pull, start, register users, seed (idempotent, ~15 s)
scripts/matrix-instance.sh env     # print the env file path
scripts/matrix-instance.sh status|logs
scripts/matrix-instance.sh down    # remove container, volume, state directory
sh scripts/matrix-integration.sh   # up, run the ignored tests, down (also on failure)
```

Variables: `CONTAINER=podman|docker` (default podman), `MATRIX_PORT` (default
8448), `MATRIX_STATE_DIR` (default `target/matrix-instance`), `SYNAPSE_IMAGE`
(pinned tag, digest printed by `up`), `MATRIX_PREFIX` (name of container, volume
and label; set it to run a second instance next to another one), `MATRIX_USERS`
(default `alice bob carol dave erin frank grace`), `MATRIX_TURN_URIS` and
`MATRIX_TURN_SECRET` (both or none: Synapse then hands out that TURN server at
`/voip/turnServer`; `scripts/call-integration.sh` sets them for a local coturn).

## What it creates

- One container `whinchat-matrix-test-hs` (`matrixdotorg/synapse`, pinned
  tag) and one volume `whinchat-matrix-test-data`, both labelled
  `whinchat-matrix-test=1`; `down` refuses to touch anything without the label.
  Synapse is licensed AGPL-3.0; it only runs here as a test fixture and is
  neither linked nor shipped.
- Host networking, Synapse serves TLS itself on **127.0.0.1:$MATRIX_PORT only**.
  Host networking is used because rootless podman bridge/pasta networking needs
  `/dev/net/tun`, which is not always usable. The process runs as the
  unprivileged container user (rootless: your own user), not through the
  image's start script, so it can read the private key.
- SQLite, `server_name: localhost`, federation switched off
  (`federation_domain_whitelist: []`, `trusted_key_servers: []`), URL previews
  off, rate limits raised (the tests send many requests from one address),
  `login_via_existing_session` on (the single sign-on test gets a login token
  from a signed-in session, as an identity provider would send one back).
- Self-signed CA + `localhost`/`127.0.0.1` server certificate (14 days) in
  `target/matrix-instance/certs/`. Not installed anywhere; the tests trust only
  `ca.crt`. The CA key is deleted right after signing.
- Users `alice`, `bob`, `carol`, `dave` (rooms), `erin` (key backup), `frank` (verification of own devices) and `grace` (single sign-on token exchange) (`@alice:localhost`, display names
  "Demo alice" and so on), random passwords. They are registered through the shared secret
  (HMAC) from inside the container: password and secret travel in the process
  environment, never in an argument list. The homeserver config with its
  secrets is mode 600.
- Two pairs, alice/bob and carol/dave, each with the same rooms owned by the
  first of the pair, the second one joined: "Demo Group" (3 messages), "Demo
  direct" (a direct chat, one message from the second, listed in `m.direct`) and
  "Demo Secret" (encrypted with Megolm, no messages).

## Env file

`target/matrix-instance/matrix.env`, mode 600, gitignored via `/target`:
`WHINCHAT_MATRIX_URL` (`https://localhost:8448`), `WHINCHAT_MATRIX_CA`,
`WHINCHAT_MATRIX_SERVER_NAME`, `WHINCHAT_MATRIX_USERS`, and per user
`WHINCHAT_MATRIX_<USER>_USER|_ID|_PASSWORD`. Never log the values. `up` reuses
the passwords on re-runs; the tests read the file named by
`WHINCHAT_MATRIX_ENV` (the integration script sets it) or the default path.

## Tests

`sh scripts/matrix-integration.sh` runs the ignored tests of the backend crate:
sign-in and sign-out, rooms and history, send and receive with reply and
mention, spaces (list, nesting, invitation, hierarchy, join), single sign-on
(a login token the server issues to a signed-in session is traded for a new
session), the verification of another device of the same account, a mismatch
that cancels both sides, edit / redact / react, the encrypted room with emoji verification,
unread counts and read receipts, typing, attachments up and down (plain and
encrypted), the staging folder rules, the plain-http policy, the transport
report, presence and people search, and a restart that finds the stored
sign-in, and calls between two people (invitation, answer, candidates, hangup, decline,
a glare, the encrypted room, a room of three refused; the tests make private rooms because
Synapse refuses call invitations in public rooms). Every sign-in creates a new device on the
seed users; `down` removes them all.

## Quirks

- The `localhost` certificate has `localhost` and `127.0.0.1` in its SAN; the
  user ids contain `:localhost`, so the URL cannot change without re-creating
  the instance (`down`, `up`).
- Cross-signing keys are created by the backend at the first password sign-in
  of an account that has none (this needs the password once more, for the
  server's user-interactive authentication); that is what the verification
  tests rely on. Only the first device of an account holds the private
  cross-signing keys, so the verification tests use the second pair (carol and
  dave) and need a fresh instance (`down`, `up`) for every run; the integration
  script does that. The call tests use the first pair and rooms of two made for each test
  (the encrypted one starts with encryption on), so they do not depend on the verification
  tests.
- Verifying another person needs a direct chat with them (the request travels
  as a message of that room); that is why each pair has "Demo direct".
- Synapse counts a user that syncs as online and flips a state set through the
  presence endpoint back on its own schedule, so the presence test checks that
  every state is accepted and answered, not what reads back.
- Python 3.13 (inside the image) checks the certificate strictly; the CA has a
  subject key identifier and the server certificate an authority key
  identifier for that reason.
