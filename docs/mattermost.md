# Mattermost

`whinchat-backend-teamserver` is the Mattermost backend (backend id `teamserver`; people see
the name "Mattermost"). It runs in its own host process with its own sandbox profile, like the
other backends, and speaks only the **official** interfaces of the server: the REST API v4
(`/api/v4/...`) and its WebSocket (`/api/v4/websocket`). It scrapes nothing and calls no
endpoint that is not documented in the API reference. Self-hosted servers (Team Edition and
up) are the target; no real Mattermost server is contacted by the tests.

## Signing in

The account chooser asks for the server address, then the common form (server, user name,
password). The address is checked as for Talk and Matrix: `https://` unless the security
policy allows unprotected connections, no credentials, query or fragment in it, a sub-path
(a server behind `/chat`) is kept.

| Input | What happens |
| --- | --- |
| user name or e-mail + password | `POST /users/login`; the **session token** the server returns in its `Token` header is kept, the password is not. |
| password with two-step verification | Type the password, a space and the current 6 to 8 digit code. The first try goes out without a code; only when the server asks for one (`mfa.validate_token.authenticate.app_error`) is the text split at its last space and sent again with the code. |
| user name `[token]` + a token as the password | A **personal access token**: checked with `GET /users/me`, kept, and never revoked by Whinchat (sign-out only forgets it; revoke it in the profile settings of the server). `[token]` cannot be a Mattermost user name, so it is no clash. |

The token is stored in the system keyring (service `whinchat`, account `teamserver:<profile>`),
or in memory until the process ends when no keyring works. It is never written to a log, an
error text, a `Debug` output or the profile file (which holds the server address only, mode
0600). A token is sent in the `Authorization: Bearer` header only, never in an address; the
WebSocket upgrade carries it in the same header.

**Not done: single sign-on.** Mattermost's SSO (GitLab, SAML, OpenID Connect) ends in a cookie
on the server's own page, not in a token that a loopback address could take back, so it does not
fit the browser path the Matrix backend uses. Use a personal access token on such a server.

## What works

| Feature | Notes |
| --- | --- |
| Teams, channels | A team is a "space" (`Capabilities::spaces`). Public and private channels, direct and group messages are conversations; with several teams the team's name is added to a channel's title. The public channels of a team can be listed and joined. |
| Messages | History (paged), send, **thread** replies (`root_id`), edit, delete, mentions (`@username`), **Markdown** through the common rich-text path (bold, italic, strike, code, code block, quote, lists, links, headings; no underline or colour: the server has none). A message is at most 16 000 characters.  A post that a webhook or integration shows under another name appears as `Name (account)`, so it cannot pass for a person it does not come from. File names are made safe (no separators, no direction marks) before they are shown or used. |
| Reactions | Add and remove; the emoji names of the server map to characters and back (a name without a character shows as `:name:`). |
| Pins | Pin, unpin, list; a change by someone else arrives as an event. |
| Files | Upload (raw body, up to 100 MiB, from the staging folder like the other backends) and download with the usual checks (size announced and counted, type claim checked); thumbnails of pictures. |
| Unread, read, mute | Counts are `channel.total_msg_count − member.msg_count`; "mark read" is `POST /channels/members/me/view`, "mark unread" `POST /users/me/posts/{id}/set_unread`. Mute is the server's own notion (`mark_unread: mention`); it has no end time, so a timed mute is "for good" here and the caller takes it back at the time. |
| Presence | Own status (`online`, `away`, `dnd`, `offline`) and the status changes the server sends. `set_presence(None)` sets "online": the API has no way back to automatic. |
| Typing | Incoming only (the backend trait has no way to send it). |
| People search | `POST /users/search`, for mention completion. |

Not offered, and the capability flags say so: quotes (Mattermost has threads instead; a quoted
reply is refused with `Unsupported`), polls, read receipts (the server shows none), link
previews, calls, calendar, end-to-end encryption (`SecurityInfo` says the messages are readable
by the server).

## Events, reconnects and no loss

The WebSocket delivers `posted`, `post_edited`, `post_deleted`, reactions, typing, status,
`channel_viewed` and `post_unread`. The stream is "connected" only after the server's `hello`.

- A broken connection (an error, a close, nothing heard for 100 seconds) is "reconnecting" and
  is made again after an exponential wait (1 s doubling to 60 s, with up to 20 % jitter). A
  rejected token (401) ends the stream and asks for a new sign-in.
- After every reconnect the **resync** reads the channel list (the unread counts are the
  server's, and new channels show up), and for the channels with a newer post and the most
  recently used ones (at most 25) the posts changed since the last one seen
  (`GET /channels/{id}/posts?since=`: new, edited and deleted ones).
- A post is reported once: ids are remembered with the latest moment reported, so a post that
  the socket and the resync both bring is shown once, and a post whose report failed is read
  again by the next resync. The first connection takes the latest post as the point to start
  from and reports nothing for the past.
- Limit: edits and deletions in channels outside those 25 are not caught by a resync; the
  interface shows them the next time it loads the channel.

## Rate limits and sending twice

A `429` is answered with a wait (`Retry-After`, else `X-Ratelimit-Reset`, at least one second,
at most 60) and up to three repeats; a longer demand, or no success after three repeats, fails
with "rate limited". When a response says `X-Ratelimit-Remaining: 0`, the next request waits for
the reset first. Every post is sent with a client-made `pending_post_id` (`<user id>:<random>`);
a request that was lost on the way is repeated (up to three tries) with the **same** id, and the
server answers the same post instead of making a second one (verified against the server). The
server remembers the id for 30 seconds only, so a repeat goes out within 25 seconds of the first
try or not at all (a lost answer that ends in the 60-second timeout is not repeated).

## Security

- TLS 1.2 or newer by rustls with the system's trust store and X25519MLKEM768 offered first
  (`whinchat-tls`); there is **no switch** that turns certificate checks off. A CA the person
  added in the network settings is trusted as for the other backends.
- The security policy is applied before anything is sent: `http://` needs
  `allow_unprotected`; `require_quantum_safe` is checked on the real connection (the HTTP
  connector and the WebSocket's own TLS) and refuses the connection before a request is written.
- The proxy of the network settings is used for the REST calls and, with `CONNECT`, for the
  WebSocket. `require_proxy` is enforced by the backend itself: without a proxy for the
  server, no connection is made at all (REST and WebSocket).
- Enterprise policy: `backends.allow` can name `teamserver`; `[servers] teamserver = [...]`
  restricts the server address; `network.deny_hosts` is applied to a typed server address of
  every backend (Talk, Matrix, Mattermost).
- The data sheet lists the one host of the server for sign-in, messages (REST and WebSocket),
  attachments, presence, reactions and edit; nothing else is contacted (no push, no link
  previews, no gravatar). Features the person switched off (attachments, reactions, edit,
  presence) send nothing.
- Every id that goes into a path is checked (26 characters of `a-z0-9`), answers are read
  with size limits (frames at most 4 MiB), error texts name the status only, never the body or
  address.
- The sandbox profile is the one of Talk and Matrix: a folder per profile
  (`<config>/whinchat/teamserver/<profile>/`), TCP to the port of the server (and the proxy).

## Tests

- Unit tests (`cargo test -p whinchat-backend-teamserver`) run against a scripted loopback
  server on an ephemeral port (`src/mock.rs`: REST over HTTP or HTTPS with its own CA, and the
  WebSocket on the same port). They cover sign-in, a second factor, tokens, rate limiting
  (429, `Retry-After`, `X-Ratelimit-*`), a retry with the same `pending_post_id`, files, spaces,
  the policy refusals (`http://`, `require_proxy`, `require_quantum_safe`, a switched-off
  feature), the token never in errors or `Debug`, the WebSocket (header, hello, every frame
  type, garbage frames, refused upgrade, backoff, **reconnect and resync without loss or
  duplicates**, proxy tunnel) and the hostile-input test of the fuzz target.
- `fuzz/fuzz_targets/mm_events.rs` feeds WebSocket frames and REST answers (as UTF-8 JSON or
  not), the texts of the writers, server addresses and the stored sign-in; seeds in
  `fuzz/seeds/mm_events/`.
- The integration tests (`crates/whinchat-backend-teamserver/tests/integration.rs`) run
  against a **local** Mattermost in containers; see below. What only the mocks cover: rate
  limiting, the proxy tunnel, a refused upgrade, the policy refusals. What the container
  covers: the real API shapes, TLS and the negotiated key exchange, the real WebSocket events,
  files, spaces, direct channels, and the reconnect with a cut connection.

### The local test instance

`scripts/teamserver-instance.sh up|down|status|env|logs` starts PostgreSQL and Mattermost Team
Edition (pinned image tag, digest printed by `up`) in two podman containers with host networking,
**127.0.0.1 only**, TLS by Mattermost itself with a generated CA (14 days, not installed
anywhere, CA key deleted after signing), no diagnostics, no plugins, no link previews, no push,
no gravatar. It makes synthetic users `alice`, `bob`, `carol` (random passwords in an env file
with mode 600), the team `demo` and the channel `general-talk` with `mmctl --local` inside the
container. Containers and volume are labelled `whinchat-teamserver-test=1`; `down` touches
nothing without the label. Variables: `CONTAINER`, `TEAMSERVER_PORT` (default 18065, the
database uses the next one), `TEAMSERVER_STATE_DIR`, `TEAMSERVER_PREFIX`, `MM_IMAGE`,
`PG_IMAGE`, `TEAMSERVER_USERS`.

`sh scripts/teamserver-integration.sh` starts it, runs the ignored tests one at a time, and
removes everything again, also on failure. Without podman or without the images (and no way to
pull them) it says **SKIPPED** in capital letters and exits successfully, so a machine without
containers is not a failure; the tests themselves also print `SKIPPED` when no instance's env file
is there. CI runs it as the non-blocking job `teamserver-integration`.

Mattermost's licence (the server core is AGPL-3.0 with an MIT-licensed API surface) is no
concern for Whinchat: the container is a test fixture, not linked, copied or shipped.

## API calls used

`POST /users/login`, `POST /users/logout`, `GET /users/me`, `GET /users/me/teams`,
`GET /users/me/channels`, `GET /users/me/teams/{id}/channels/members`,
`GET /users/me/channel_members`, `GET /teams/{id}/channels`, `POST /channels/{id}/members`,
`GET /channels/{id}/posts` (with `since`, or `page` and `per_page`), `GET /channels/{id}/pinned`, `POST /posts`, `GET /posts/{id}`, `PUT /posts/{id}/patch`,
`DELETE /posts/{id}`, `POST /posts/{id}/pin|unpin`, `POST /reactions`,
`DELETE /users/{id}/posts/{id}/reactions/{emoji}`, `POST /channels/members/me/view`,
`POST /users/me/posts/{id}/set_unread`, `PUT /channels/{id}/members/{id}/notify_props`,
`POST /users/ids`, `POST /users/search`, `GET|PUT /users/me/status`, `POST /files`,
`GET /files/{id}`, `GET /files/{id}/info`, `GET /files/{id}/thumbnail`, and the WebSocket
`GET /api/v4/websocket`.
