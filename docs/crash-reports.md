# Crash reports (opt-in)

Whinchat can keep a small report on the computer when a part of it crashes, so that the person
can look at it and decide whether to share it. It is **off by default**, nothing is sent by
itself, and the program has **no server and no default address** for reports.

## The rules

1. **Off by default; then nothing is written.** No report, no marker file, no folder. The switch
   is Settings > Crash reports > *Keep local crash reports*.
2. **Local first.** A report is a JSON file of at most 64 KiB in `<data>/whinchat/crash-reports/`
   (mode 0600, folder 0700). At most 20 reports are kept (the oldest goes), at most 3 per
   component per run, and reports older than the retention (7, 14, 30 or 90 days, default 14) are
   deleted. "Delete all local data" removes the folder and the settings file.
3. **Review before anything is sent.** *Review* shows each field with its real value, a box to
   untick each optional part, the **exact text** that would be sent (selectable, scrolling), and
   buttons *Copy*, *Save as file …*, *Delete* and *Send*.
4. **The address is the person's.** Settings > Crash reports has one field for an `https` address.
   It is empty by default. Without it the dialog offers only copy, save and delete. The address is
   validated (https only, a host, no user name or password, no query or fragment, 512 bytes at
   most) when it is entered and again when sending.
5. **One click, one request.** *Send* makes a single `POST` of the bytes the review shows (the same
   bytes, not a second rendering), over the program's TLS stack (TLS 1.2 or newer, certificates
   checked, no redirects, no cookies, 20 s) and under the network settings and the policy like plugin
   HTTP (`Egress::connect`, `docs/enterprise.md`, "Proxy and SSRF"): the proxy of Settings > Network,
   `require_proxy` and `deny_hosts` apply, and the address must be a public name on port 443; an
   address that is not (a number, an internal name, another port) fails as a "network" error and
   nothing is sent. Each send is a line of the connection log (host and
   sizes) and the data sheet lists the feature `crash-reports` with the host, once an address is set.
6. **Policy.** `crash_reports_allowed()` is false when a policy forbids crash reports
   (`Recorder::set_policy_locked`, setting `crash_reports_policy_locked`, default false; never
   stored in the file). Then nothing is recorded, an open review closes and *Send* does nothing.
   The page says so.

## What is in a report

| Field | Content |
|---|---|
| `component` | `gui`, `host:<backend>`, `decoder`, `plugin-host` |
| `kind` | `panic`, `signal`, `exit`, `timeout`, `unclean` |
| `time_utc` | to the minute |
| `version`, `build_id`, `build_profile` | program version, short commit id, debug or release |
| `os`, `kernel`, `arch` | `ID` and `VERSION_ID` of `/etc/os-release`, kernel release, architecture |
| `qt_version` | the Qt version of the run |
| `sandbox` | the state the host reported (`active`, `files-only`, ...) |
| `panic_location` | `crates/<crate>/src/<file>.rs:<line>` only; the panic message is never read |
| `signal`, `exit_code` | from the supervisor's exit status |
| `stack` (optional) | function names only: no addresses, no paths, no arguments |
| `log_tail` (optional) | at most 40 warning or error lines of the program's own log, cleaned again (below) |
| `states` (optional) | number of accounts, number connected, the phase of each backend process |
| `hosts` (optional, off) | server host names, only if the person ticks the box |

**Never in a report:** message content, names, addresses, tokens, keys, URLs with a query, or
host names (except the `hosts` box). The values that come from outside the program are not
trusted: each goes through a cleaner on the way in (and once more when a report is read back),
which keeps only the shape that the field allows.

### The log tail

The program's log is already scrubbed (`whinchat-redact`: tokens, keys, e-mail addresses,
user names in URLs). For a report each kept line is cleaned again: URLs lose host, query and
deep path; quoted strings become `"<text>"`; `key=value` becomes `key=<v>` (numbers stay);
IP addresses become `<ip>`; host-like words become `<host>` (unless the box is ticked);
long opaque runs become `<redacted>`. The result is shown in the review, where the person can
untick the whole tail. Free text that is not quoted and has no such shape cannot be recognised;
the project rule that **logs never contain content** is what covers that, and tests plant tokens,
addresses and message-like strings in logs and prove that they are absent from the bytes.

## What counts as a crash

* **A panic** in the interface (a panic hook that prints only the place and writes a report if on).
  The hosts, the decoder and the plugin host keep their own hooks that print only the place;
  their end shows up in the supervisor.
* **A helper process ends** (host, decoder, plugin host): the exit status from the supervisor
  (`signal: 31 (SIGSYS)`, `exit status: 3`) or a timeout.
* **An unclean end of the interface:** while reports are on, a marker file `running.marker` is
  written at start and removed at a normal end. If it is still there at the next start the last
  run ended without the normal end, and a report of kind `unclean` is made. This cannot tell a
  crash from a kill, a power loss or a logout; the report says only that. No signal handler is
  installed and no C library is added.

## For developers

* `crates/whinchat-crashreport` has the engine (settings, scrubbing, store, recorder, uploader);
  `core/crashreport` is the service of the settings page; `bridge/crashreports.rs` and
  `qml/SettingsCrashReports.qml` are the page.
* `Uploader` is a trait; tests use `FakeUploader` and a local TLS server (127.0.0.1).
* Fuzz target `crashreport_scrub` covers the cleaners and the address check (`docs/fuzzing.md`).
