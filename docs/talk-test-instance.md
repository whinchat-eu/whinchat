# Local Nextcloud Talk test instance

`scripts/talk-instance.sh` runs a throw-away Nextcloud with the Talk app (spreed)
on this machine for integration tests. Nothing here is real data.

```
scripts/talk-instance.sh up          # pull, start, install, seed (idempotent, ~40 s first time)
scripts/talk-instance.sh env         # print the env file path
scripts/talk-instance.sh status|logs
scripts/talk-instance.sh unthrottle  # reset brute-force counters for 127.0.0.1
scripts/talk-instance.sh down        # remove container, volume, state dir
scripts/talk-instance.sh prepare     # pull, install Nextcloud and Talk into the volume, no container
```

The test scripts run `prepare` with network and then `up` in a network namespace with only a
loopback (`scripts/lib/egress.sh`, `docs/ci.md`): the container of `up` reaches nothing outside
this machine. The download of `prepare` (the app list of apps.nextcloud.com, the release archive
it names, a GitHub release of `nextcloud-releases/spreed`) is checked by Nextcloud itself: the
archive's SHA-512 signature against the app's certificate, which Nextcloud's app store authority
signed (`lib/private/Installer.php`); the version is logged. Both switch off what calls home: the app store, the update check, the news and
survey apps, and `has_internet_connection` (else Talk hands out `stun.nextcloud.com`).

Variables: `CONTAINER=podman|docker` (default podman), `TALK_PORT` (default 8443),
`TALK_PREFIX` (default `whinchat-talk-test`; name and label of container, volume and marker, so a
second instance with its own port and state directory runs next to the first without touching it),
`TALK_STATE_DIR` (default `target/talk-instance`), `TALK_BRUTEFORCE=on|off`,
`NEXTCLOUD_IMAGE`, `TALK_USERS` (default `alice bob`).

## What it creates

- One container `whinchat-talk-test-nc` (official `nextcloud:34.0.7-apache`, pinned
  tag, digest printed by `up`), volume `whinchat-talk-test-data`, both labelled
  `whinchat-talk-test=1`; `down` refuses to touch anything without the label.
- Host networking, Apache listens on **127.0.0.1:$TALK_PORT only** (TLS). Host
  networking is used because rootless podman bridge/pasta networking needs
  `/dev/net/tun`, which is not always usable; no network object is created.
- SQLite, Talk installed from the Nextcloud app store (not bundled in the image;
  needs internet on first `up` or `prepare`). Talk 24.0.9 on Nextcloud 34.0.7 at time of writing.
- Self-signed CA + `localhost`/`127.0.0.1` server certificate (14 days) in
  `target/talk-instance/certs/`. Not installed anywhere; tests must trust only `ca.crt`.
- Users `alice`, `bob` (e-mail `<user>@example.invalid`), random passwords and one
  app password each; the admin password is random and not stored.
- Rooms owned by alice: "Demo Group" (alice, bob; 3 messages), "Demo Public"
  (public, 1 message), one-to-one with bob. Talk also adds its own default rooms.

## Tests

`sh scripts/talk-integration.sh` runs the ignored tests of the backend crate and
of the GUI core (`crates/whinchat-gui/src/core/tests/talk.rs`), and the calendar
tests (`crates/whinchat-backend-selfhosted/tests/calendar_integration.rs`: CalDAV
discovery, create, change and delete with etags, the origin marker, series, zones
and cancelled events from a foreign client, user isolation). The calendar tests use
alice's app password from the env file, passed to `curl` on stdin only. The latter signs in
through the core with the real Login Flow v2; `curl` plays the browser and agrees
with a fresh app password (the page for the alternative login), never with the
one from the env file, because the client revokes its app password at sign-out.

## Env file

`target/talk-instance/talk.env`, mode 600, gitignored via `/target`:
`WHINCHAT_TALK_URL` (`https://localhost:8443`), `WHINCHAT_TALK_CA`,
`WHINCHAT_TALK_USERS`, and per user `WHINCHAT_TALK_<USER>_USER|_PASSWORD|_APP_PASSWORD`.
Never log the values. `up` reuses the passwords on re-runs.

## Verified facts for the client

All with `curl --cacert $WHINCHAT_TALK_CA https://localhost:8443/...`:

| Call | Result |
| --- | --- |
| `GET /status.php` | `{"installed":true,...,"version":"34.0.7.2"}`; works without auth, any Host |
| `POST /index.php/login/v2` | 200 JSON `{"poll":{"token","endpoint"},"login"}`; endpoint `https://localhost:8443/login/v2/poll`, login URL `https://localhost:8443/login/v2/flow/<token>` (correct scheme/host thanks to `overwrite*`). `POST /login/v2/poll` with `token=` answers 404 until the user grants in a browser (the grant step itself was not automated here) |
| `GET /ocs/v2.php/cloud/capabilities` | 200; `capabilities.spreed.version` = `24.0.9`; `features` has `chat-v2`, `chat-unread`, `edit-messages`, `delete-messages`, `typing-privacy`, `reactions`, `threads`, ...; `config.chat.max-length` 32000; `user_status.enabled` true |
| `GET /ocs/v2.php/apps/spreed/api/v4/room` | 200, list of rooms (`token`, `displayName`, `type` 1 one-to-one / 2 group / 3 public / 4 changelog / 6 note-to-self, `lastMessage`) |
| `POST /ocs/v2.php/apps/spreed/api/v1/chat/{token}` (`message=`) | 201, `ocs.data.id` |
| `GET .../api/v1/chat/{token}?lookIntoFuture=0&limit=N` | newest first; `X-Chat-Last-Given` = **oldest** id returned |
| `GET .../api/v1/chat/{token}?lookIntoFuture=1&timeout=20&lastKnownMessageId=ID` | blocks until a newer message, then 200 with it (+ `X-Chat-Last-Given`); with no news after `timeout` it returns 304 without body. Use the **newest** known id as `ID` (take it from a `lookIntoFuture=0&limit=1` call); an older id returns the backlog at once |
| `GET /ocs/v2.php/apps/user_status/api/v1/user_status` | 200; `[]` data until a status is set |
| `PUT .../user_status/api/v1/user_status/status` (`statusType=dnd`) | 200; then `GET .../user_status/api/v1/statuses/{user}` shows it |

Auth: HTTP basic with user and **app password** (also works with the account
password for the OCS calls above).

## Quirks

- The script runs `occ` as user id `33` (`www-data`): `podman exec -u www-data` can
  fail on the name lookup, the numeric id does not.

- Every OCS call needs `OCS-APIRequest: true`, otherwise **412**. Add
  `Accept: application/json` (default is XML).
- Use `/ocs/v2.php/...`, it returns real HTTP status codes (`v1.php` wraps them in the body).
- `overwritehost=localhost:8443` and `overwriteprotocol=https` are set, so the
  `Host` header is ignored; `trusted_domains` holds `localhost:PORT` and
  `127.0.0.1:PORT`. Both names are in the certificate SAN, other names fail TLS.
  The URL changes if `TALK_PORT` changes, so re-create the instance (`down`, `up`).
- Brute-force protection is on. After about 10 failed logins from 127.0.0.1 every
  request, even with valid credentials, gets **429** (delay grows up to 25 s).
  Do not test bad credentials in a loop; keep it to one or two. Recover with
  `talk-instance.sh unthrottle`, or start with `TALK_BRUTEFORCE=off`.
- Talk's own limits (message length 32000) apply. This instance has no signaling
  server (calls use Talk's internal signaling); `scripts/hpb-instance.sh` builds on
  it and adds one, see below.
- The cert expires after 14 days; `down` and `up` regenerates it.
- Image tag is pinned in the script; bump `NEXTCLOUD_IMAGE` deliberately. Spreed
  is fetched unpinned from the app store, so its version may move.

## With a signaling server (HPB)

`scripts/hpb-instance.sh up|down|status|env|logs <part>` starts this instance (users alice, bob,
carol and a group conversation "HPB Group") plus a signaling server
(`docker.io/strukturag/nextcloud-spreed-signaling`, TLS with this instance's certificate, NATS
built in), Janus (`docker.io/mwalbeck/janus-gateway`, videoroom plugin only, ICE-lite) and coturn,
and points Talk at them (`config:import` through stdin: the signaling server with certificate
check, the coturn as the only STUN and TURN server). Everything listens on 127.0.0.1 with random
ports; Janus never gathers loopback addresses, so it runs in a network namespace of its own
(rootless pasta) with its ports published on 127.0.0.1 and announces 192.0.2.10. The shared
secrets are random per run and live in mode 600 files of the state directory
(`HPB_STATE_DIR`, default `${CARGO_TARGET_DIR:-target}/hpb-instance`); `env` prints the env file
the group call tests read (`WHINCHAT_HPB_ENV`). The images default to `latest` (tested:
signaling server 2.2.1, Janus 1.4.5); `SIGNALING_IMAGE`, `JANUS_IMAGE` and `COTURN_IMAGE` pin
others, and the script logs the digests it used.
