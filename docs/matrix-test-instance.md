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
(pinned tag, digest printed by `up`), `MATRIX_USERS` (default `alice bob carol dave`).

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
  off, rate limits raised (the tests send many requests from one address).
- Self-signed CA + `localhost`/`127.0.0.1` server certificate (14 days) in
  `target/matrix-instance/certs/`. Not installed anywhere; the tests trust only
  `ca.crt`. The CA key is deleted right after signing.
- Users `alice`, `bob`, `carol` and `dave` (`@alice:localhost`, display names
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
mention, edit / redact / react, the encrypted room with emoji verification,
unread counts and read receipts, typing, attachments up and down (plain and
encrypted), the staging folder rules, the plain-http policy, the transport
report, presence and people search, and a restart that finds the stored
sign-in. Every sign-in creates a new device on the seed users; `down` removes
them all.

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
  script does that.
- Verifying another person needs a direct chat with them (the request travels
  as a message of that room); that is why each pair has "Demo direct".
- Synapse keeps a user online while a sync request of the user is in flight, so
  an account that sets itself offline reads back as online until the running
  request ends (up to the sync timeout). The presence test therefore checks
  away and online only, and sets them again a few times.
- Python 3.13 (inside the image) checks the certificate strictly; the CA has a
  subject key identifier and the server certificate an authority key
  identifier for that reason.
