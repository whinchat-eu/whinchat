# Calendar

Whinchat reads the calendars of the accounts that offer one, shows them as one
agenda, finds overlaps between accounts and can mirror busy time from one account
to another. Nothing here runs by itself: reading starts when a calendar is
opened, and every kind of mirroring is **off by default**.

## Where the calendar comes from

| Account | Service | Protocol | Access |
| --- | --- | --- | --- |
| Teams (work or school) | `graph.microsoft.com` | Microsoft Graph v1.0: `/me/calendars`, `/me/calendars/{id}/calendarView`, `/me/calendars/{id}/events`, `/me/events/{id}` | read and write, see the permission below |
| Nextcloud (self-hosted) | the account's own server, the host of the Talk account | CalDAV (RFC 4791) under `/remote.php/dav/` | read and write |

Both are listed in the data sheet of the backend under the feature keys
`calendar` (reading, and writing events the person asks for) and
`calendar-sync` (events that carry an origin marker, that is, mirrored busy
blocks). Each can be switched off per account in the privacy settings; a switch
that is off stops the call before any request is made. No other host is
contacted, and no redirect to another host is followed (CalDAV answers that
point elsewhere are ignored, fail closed).

### Teams: the permission

The Graph token of the app is requested for `https://graph.microsoft.com/.default`,
so it holds whatever the organization consented to for this app. That is not
known in advance, so the backend reads the `scp` claim of the token it holds
(only to decide what to offer, never as proof):

| `scp` names | `calendar_read` | `calendar_write` |
| --- | --- | --- |
| `Calendars.ReadWrite` (or `.Shared`) | yes | yes |
| `Calendars.Read` (or `.Shared`) | yes | no |
| a list without either | no | no |
| not readable (opaque token) | yes (tried; a 403 is reported as below) | no |
| no Graph token (not signed in) | no | no |

Without the permission the calendar methods fail with
`ErrorKind::PermissionDenied` and a message that names the permission:
`Calendars.Read` to read, `Calendars.ReadWrite` to create, change or delete.
**No consent flow is started and no other token is requested.** The permission
has to be granted for the app registration by whoever administers the tenant;
until then the calendar of that account is unavailable and the rest of the
account is unaffected.

### Nextcloud

The server needs only the built-in WebDAV app; the Calendar app is not required.
The app password of the existing Talk account is used (the same host, the same
credential, sent only to that host).

- Discovery: `PROPFIND` for `current-user-principal` and `calendar-home-set`
  (fallback `/remote.php/dav/calendars/<user>/`), then `PROPFIND` depth 1 for the
  calendars; only collections that hold events count. An address that leaves the
  server's own host is not followed.
- Events: `REPORT calendar-query` with a time range per calendar. If one calendar
  fails the call fails as a whole, so an agenda is never silently partial.
- Parsing is done in Rust (`ical.rs`, `dav_xml.rs`): line unfolding, parameters,
  time zones (`VTIMEZONE` offsets, IANA names, a few Windows names; an unknown
  zone or a floating time is read as UTC), all-day events (shown at UTC midnight),
  cancelled events (skipped), recurrence rules (daily, weekly, monthly and yearly
  with interval, count, until, by-day with ordinals, by-month-day, by-month,
  exceptions, extra dates and overridden instances; a rule outside that set shows
  its first instance only). Organizer and attendees are read when present, kept
  out of logs, and never sent anywhere.
- Limits: 16 MiB of XML, 300 000 XML nodes, nesting depth 24, 4 MiB per calendar
  object, 2 000 instances per series, 64 calendars, 20 000 events per call, a
  range of at most ten years. XML is read with `quick-xml`; a document type
  declaration is refused, so there is no entity expansion.
- Writing: `PUT` with `If-None-Match: *` to create (the resource name derives
  from the origin marker, so a retry cannot make a second copy), `PUT` or
  `DELETE` with `If-Match: <etag>` to change. HTTP 412 is
  `ErrorKind::Conflict`. Single instances of a series cannot be changed or
  deleted through the trait, and a series is never rewritten (its recurrence data
  would be lost).

## What the other parts do

All of this is in `crates/whinchat-gui/src/core/calendar/` and has no Qt
dependency.

- **Agenda** (`agenda.rs`): the events of all accounts that can read a calendar,
  merged in time order with the colour and abbreviation of the account. The cache
  lives in memory only, per account, and is never written to disk. A fresh entry
  (5 minutes) is not fetched again; a failing account keeps its older events, is
  marked as failing and backs off (1 minute, doubling, at most 15 minutes); at least 15
  seconds pass between two fetches of one account.
- **Conflicts** (`conflicts.rs`): events of different accounts that overlap are
  returned as groups (events that are linked by overlaps form one group). Events
  of one account never conflict with each other here; back-to-back events do not
  conflict; free time and (by default) all-day events do not count, tentative
  ones can be left out, and a mirrored block is ignored.
- **Mirroring** (`sync.rs`, `marker.rs`, `settings.rs`): described next.

## Mirroring busy time, and what it means for privacy

For an ordered pair of accounts A to B the person can switch on `busy_block`:
every event of A (tentative and free ones only if asked, all-day ones by default)
becomes an event **"Busy"** in B's main calendar with the same start, end and
all-day flag. The title is a fixed text; no title, place, organizer, attendee,
link or note of the source is copied.

This still **creates data on the other service**. Service B stores it, B's
provider can see it, and so can everyone who can see B's calendar (colleagues
with access to a shared or delegated calendar, the people a calendar is
published to, an assistant). It tells them when the person is busy, and the
person may not want one employer or one provider to learn that the other side
has appointments at all. Because of this nothing is switched on by default, the
switch carries a plain warning text (`calendar-mirror-notice`), and the
real-time form carries a stronger one that has to be confirmed
(`calendar-sync-warning`).

Two switches per pair and direction:

- `busy_block`: mirror when the person asks ("mirror now"). Default off.
- `realtime`: mirror automatically and keep it in step (create, change, move,
  delete). Default off, needs `busy_block`, and can only be switched on after the
  warning was shown.

They are stored per source account in the account store (version 3, additive;
older files read as everything off). **The settings export never carries them**:
the export is an explicit allow-list, so they are absent and an import leaves
every pair off.

### Safety of the real-time sync

- Every block carries an **origin marker**, `wcb1.<32 hex>.<8 hex>`: a SHA-256 over
  the source account id and the source event id (length-prefixed, domain-tagged)
  and a tag of the source account. The marker is not a secret and reveals nothing
  by itself; the hash cannot be turned back into the ids without guessing them. In
  Nextcloud it is stored in the property `X-WHINCHAT-ORIGIN`, in Teams in a
  single-value extended property.
- **Only blocks with our marker are ever changed or deleted**, and only those of
  this pair's source. Events the person made, and blocks of other pairs, are never
  touched. A block that carries any marker is never mirrored again, so there are
  no loops (A to B to A), and two directions on the same two accounts do not
  chase each other.
- Runs are **idempotent**: planning compares what both calendars hold, so a second
  run does nothing, and a create that finds its block already there (the marker is
  unique per server) does not duplicate it. A second block of one source event is
  removed.
- If a backend does not store the marker, the block is taken back at once and the
  pair stops (`marker not stored`) until the person looks at it.
- If the source comes back empty while three or more blocks exist (a failed or
  empty read looks like this), deletions are held back.
- Writes are capped: **50 per run, 200 per day** over all pairs; the day counter
  does not reset when the clock moves back. A **kill switch** stops everything
  and stays tripped until reset. A **dry run** plans and reports (counts and
  markers, never titles) without writing.
- Failures: transient network errors are retried three times with a pause; rate
  limiting stops the run and backs the pair off (1 minute, doubling, at most 15);
  a stale etag is a conflict that makes the run read both sides again (at most two
  more plans); other errors are reported and the pair backs off.
- **What runs.** The engine is wired into the GUI hub (`core/hub/calendar.rs`)
  and does nothing until the person switches something on:
  - The calendar view (read only, all accounts with the calendar feature on)
    reads events only while the dialog is open; nothing is read in the
    background for the view.
  - Per account pair, *Busy blocker* is off by default. Switching it on only
    allows a manual "Mirror now" and the dry-run preview ("would create N
    blocks").
  - Per pair and direction, *real time* is off by default, needs the busy
    blocker, and is asked for with a confirmation that carries the warning
    (the core refuses it without `confirmed`). Only then does the scheduler
    (one tick every 60 s, started by a real run only, never with `--demo` and
    never in tests) run the pair, with the engine's backoff and caps.
  - A tick skips a pair when either account is not connected, the `calendar`
    or `calendar-sync` feature is off for either account, or the target
    calendar is not writable.
  - Signing an account out removes its pairs; "delete all data" clears the
    view cache and the engine state.
  - Tests and the demo use fake backends only; the demo calendars are synthetic.
- **The switches are never exported.** The settings export is an allow-list
  that has no calendar key, and the import ignores unknown keys, so a settings
  file can never switch mirroring on (tests in `core/tests/calendar.rs`).
- There is no UI for the kill switch; it stays an internal safety stop.
- The engine has still not been run against a real account.

## Tests

- Mocks: `crates/whinchat-backend-selfhosted/src/tests/calendar.rs`,
  `ical/tests.rs`, `dav_xml.rs` (CalDAV and parsers),
  `crates/whinchat-backend-corp/src/api/calendar_graph_net_tests.rs` and
  `corp_backend.rs` (Graph, against the local test server only).
- Local Nextcloud (`scripts/talk-instance.sh up`, localhost only, synthetic
  data): `crates/whinchat-backend-selfhosted/tests/calendar_integration.rs`, run
  by `scripts/talk-integration.sh`.
- GUI core: `crates/whinchat-gui/src/core/calendar/tests/`.
- Fuzzing: `ical_parse` and `caldav_multistatus` (see `docs/fuzzing.md`).
