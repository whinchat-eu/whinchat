# Performance: start-up time and memory

Measured with `scripts/measure-resources.sh` (repeatable, see its header). The
numbers below are from commit `a01daf6` (release build, `--locked`), run twice
on a quiet machine (load average below 1, no other build running). The two runs
agree to within 3 ms for start-up and about 3 MB for memory; the tables show the
second run.

## Machine

AMD Ryzen 7 9800X3D (8 cores, 16 threads), 61 GiB RAM, Linux 7.3.8, Qt 6.12.1
(`qt6-declarative`), `QT_QPA_PLATFORM=offscreen` (software scene graph, no GPU).
An offscreen platform has no compositor and no real graphics driver, so
window-system and GPU costs of a real desktop session are not included.

## Method

* Release build of `whinchat`, `whinchat-host`, `whinchat-decoder`,
  `whinchat-plugin-host` from the same target folder.
* Every program runs with its own XDG folders in a scratch directory, no session
  bus, no keyring (`WHINCHAT_NO_KEYRING=1`). The real profile is never touched.
  The GUI and the helper processes run in an empty network namespace
  (`unshare -rn`), so nothing can reach a network even by mistake.
* Scenario `demo`: `whinchat --demo`. It has three demo accounts with demo
  conversations, all inside the GUI process.
* Scenario `real`: `whinchat --settings <scratch>/gui.json`, process mode with an
  empty profile (no account).
* Start-up has two indirect milestones, because the GUI has no ready log line or
  ready file and production code was not changed:
  * `exposed`: time from `fork` until Qt reports `Loading backend software`
    (`QSG_INFO=1`). The window exists and its scene graph starts. This is the
    earliest point the user could see a window.
  * `screenshot`: time from `fork` until the process has loaded the QML, selected
    nothing, drawn the window into a PNG and exited (`--screenshot --delay 0`).
    The hook has fixed timers of 0 + 400 + 300 + 800 + 200 = 1700 ms and the
    process then shuts down, so "minus 1700 ms" is an upper bound of the time to
    a rendered, grabbed window plus shutdown.
* 1 warm-up run, then 10 timed runs, median and worst reported.
* Memory: RSS and PSS from `/proc/<pid>/smaps_rollup`, thread count from
  `/proc/<pid>/task`, after 10 s of idle time. Idle CPU is `utime + stime` from
  `/proc/<pid>/stat` over the next 10 s (clock tick 10 ms, so the resolution is
  10 ms). Three repetitions per scenario.
* Helper processes (`whinchat-host` for each backend, `whinchat-decoder`,
  `whinchat-plugin-host`) were started by hand and left idle, see caveats.

## Results

### Start-up (ms, n = 10)

| Scenario | exposed median | exposed worst | screenshot median | screenshot worst | minus 1700 ms median |
|---|---|---|---|---|---|
| demo (3 accounts) | 57 | 60 | 1952 | 1974 | 252 |
| real (no account) | 99 | 102 | 1966 | 1970 | 266 |

All ten runs of both scenarios are within a few milliseconds of each other. The
`real` scenario is slower by about 40 ms to the first window. This was not
traced; the likely cause is the extra start-up work of process mode (backend
registry, keyring store, host one-shot `--list-profiles` calls).

### GUI process (after 10 s idle, three repetitions)

| Scenario | RSS (kB) | PSS (kB) | Threads | CPU in 10 s |
|---|---|---|---|---|
| demo | 172888 / 174288 / 174096 | 154966 / 155663 / 154684 | 28 | 10 / 10 / 20 ms |
| real | 172204 / 171952 / 170356 | 152881 / 152647 / 150984 | 28 | 0 / 0 / 0 ms |

That is about 150 to 155 MB PSS (170 to 175 MB RSS) and an idle CPU use of at
most 0.2 % of one core. Most of the footprint is Qt, QML and the shared
libraries; the 3-account demo adds little (about 2 to 3 MB PSS over the empty
real profile).

### Helper processes (idle, started by hand)

| Process | RSS (kB) | PSS (kB) | Threads | CPU in 5 s |
|---|---|---|---|---|
| `whinchat-host` corp | 9180 | 3758 | 3 | 0 ms |
| `whinchat-host` talk | 11428 | 5265 | 3 | 0 ms |
| `whinchat-host` matrix | 11984 | 6152 | 3 | 0 ms |
| `whinchat-host` telegram | 8972 | 4534 | 3 | 0 ms |
| `whinchat-decoder` | 3764 | 1720 | 1 | 0 ms |
| `whinchat-plugin-host` | 3780 | 1678 | 1 | 0 ms |

Sum of the six: 23107 kB PSS. In process mode every account has its own host
process, so with three accounts the host share is roughly 3 times 4 to 6 MB PSS
at this idle baseline, on top of the GUI's 150 to 155 MB.

Estimated total for "GUI + 3 hosts of different backends + decoder in use":
about 155 + 5 + 5 + 4 + 2 = 170 MB PSS at idle. This is an estimate from the
tables, not a measured run (see caveats).

## Caveats

* What is NOT measured, and why:
  * Hosts with a signed-in account. Process mode needs a real sign-in (token in
    the keyring or a per-account profile) and a server to talk to. With synthetic
    accounts in `gui-accounts.json` (no credentials) the GUI listed no account
    and no host process appeared, and there is no local mock server for the production backends outside the test
    suites. Running real accounts is excluded (no real services). A host with
    a live connection holds TLS state, HTTP clients and caches and will be
    larger than the idle numbers above.
  * The decoder and plugin host after real work (an image decoded, a plugin
    loaded). Both start on first use; they were measured right after the sandbox
    reported ready. An image decode can raise the decoder far above 2 MB.
  * Memory "after opening a large conversation list". Opening one needs UI
    automation that the GUI does not offer in a normal run (the `--screenshot`
    hook quits straight after). All memory numbers are idle numbers.
  * Hosts live only about 10 s without a client hello (the supervisor of the
    GUI is that client), hence the shorter 5 s CPU window for helpers.
* Helper-process PSS depends on what else maps the same libraries at the time:
  a host started with many siblings shows a lower PSS than a single one (the
  RSS value is the stable one for comparison).
* The `exposed` milestone is the scene graph start, not the first complete
  frame with all data; the `screenshot` milestone adds the fixed 1700 ms of the
  hook and the shutdown. Neither is a hook in the program, the true
  "usable window" time lies between them (roughly 60 to 100 ms to the window,
  well under 0.3 s to a rendered one).
* Offscreen and software rendering: a desktop with a GPU adds the driver start
  and the compositor, so real start-up on a desktop is slower than shown.
* Single machine, one confirming run. Compare only with runs of the same script
  on the same machine. Both reported runs were taken with load average below 1
  (another agent's build had finished). Earlier smoke runs at load 1.5 to 3 were
  discarded; start-up there was within a few ms of the quiet runs, so the
  start-up numbers are not sensitive to this kind of background load.

## Reproduce

```sh
export CARGO_TARGET_DIR=<build folder outside /tmp>
cargo build --release --locked -p whinchat-gui -p whinchat-host \
  -p whinchat-decoder -p whinchat-plugin-host -p whinchat-cli
scripts/measure-resources.sh "$CARGO_TARGET_DIR/release" | tee run.txt
```

`RUNS`, `IDLE`, `MEM_RUNS` and `SCRATCH` change the run, see the script header.
The script needs `unshare -rn` (unprivileged user namespaces) and `python3`.

# Load test, fixes and soak (Etappe 7c)

The sections above are the idle numbers of a small demo. This part measures the program with a
big synthetic profile: 10 accounts, 2,000 conversations and 500,000 messages, made from a fixed
seed (`core/synth.rs`; only invented words, no real names or texts), through the real cache,
the real state layer and the real list models.

## Tools

| Tool | What it measures |
|---|---|
| `tools/perf-cache.sh cache` | The encrypted cache with 500,000 messages: write rate, disk size, index build at start (time, CPU, memory), search, switching a conversation, the window of a long conversation, search while writing and while the index builds. Test `core::cache::perf::perf_cache_load` (ignored by default, needs `WHINCHAT_PERF_DIR`). |
| `tools/perf-cache.sh state` | The state layer and the list-model diff with 2,000 conversation rows and message lists of 100 to 10,000 rows: building the rows, the plan for a new message, the plan when a conversation moves to the top, paging older messages. Test `core::tests::perf::perf_state_load`. |
| `tools/perf-cache.sh core` | `Core::start` with the scaled demo backend (`WHINCHAT_DEMO_SCALE=accounts:conversations per account:messages per conversation`), switching, scrolling a 2,000-message conversation by `LoadOlder`, and 10 s idle. Test `core::tests::perf::perf_core_scaled_demo`. |
| `tools/perf-gui.sh` | The offscreen `--demo` process (own build): fork until the QML is loaded and until the conversation list has rows (marks from `WHINCHAT_PERF_MARKS=1`), RSS and PSS, threads, file handles and idle CPU, for the plain demo and scaled demos. |
| `tools/soak-demo.sh [minutes] [binary] [csv]` | A long offscreen `--demo` run. Every 30 s a line `t_s,rss_kb,anon_kb,fds,threads,cpu_ms` goes to a CSV file; at the end a linear fit says whether memory, handles or threads grow steadily (exit code 1). |

All of them use their own XDG folders in a scratch directory, no session bus, no keyring
(`WHINCHAT_NO_KEYRING=1`), the offscreen platform and, when possible, an empty network
namespace. The real profile is never touched, and an installed program is refused.

Because the program is a binary crate, the load tests are `#[ignore]`d tests of the `whinchat`
test executable. Run one by hand with the isolation variables of the tools, then
`cargo test --release -p whinchat-gui <name> -- --ignored --nocapture --test-threads=1 --exact`.
They are not part of CI: their timings depend on the machine, and a limit that is wide enough
to pass on a busy machine says little. The correctness part of the same code (the world is
generated the same way every time, every conversation is listed once, a moving conversation is
not a reset) is in the normal unit tests.

## Method and caveats

* Same machine as above (16 cores), Qt 6.12.1, release build. The machine was shared: during all
  runs the load average was between 8 and 21, and for some runs it was swapping (18 to 25 GB of
  swap in use). Absolute times and especially RSS are therefore not comparable with the idle
  tables above. The before and after runs of the cache test were repeated back to back, twice,
  and the numbers below are those pairs. Numbers that moved less than the difference between two
  runs are not claimed as results.
* RSS is a poor number on a swapping machine (pages go out and come back); the soak uses
  `anon_kb` (resident anonymous memory plus swap) instead.
* The offscreen platform has no GPU and no compositor. What a real window costs for 500
  delegates (scene graph, text layout, painting) is not measured; only the work before QML
  (rows, models, plans) is, and the QML load of the whole window.

## Results

"Before" is the base commit `6f15dbc` with the measurement harness only; "after" is the same
harness on the fixed tree.

### Cache (10 accounts, 2,000 conversations, 500,000 messages written, index bound 200,000)

| | before | after |
|---|---|---|
| Bytes on disk after the write | 142.7 MB (all 500,000 messages stay in the log) | 88.7 MB (the log is compacted behind the bound) |
| Index build at start, wall (CPU) | 4.57 s / 4.66 s (4.49 / 4.46 s) | 2.90 s / 4.03 s (2.85 / 2.95 s) |
| Write rate, CPU time of the write | 6.1 / 6.2 s CPU | 6.8 / 7.0 s CPU (compaction is paid here) |
| Messages indexed | 199,500 | 199,500 |
| RSS after the index is built | 316 / 323 MB | 327 / 322 MB (no change) |
| Search p50 / p95 (200 queries) | 0.04 / 1.11 ms | 0.02 / 0.45 ms (single runs under different load; not claimed) |
| Window of a long conversation, p50 | 1.27 ms | 0.34 ms (as above) |

The search, the conversation switch and the window are already fast, in the microsecond to
millisecond range. What the test found was the log: messages dropped by the bound were never
counted as dead records, so the log was never compacted behind the bound, and every start read
all of it again. The first "before" run of the start showed 164 MB RSS because the machine had
swapped the process out; two later back-to-back runs show 316 and 323 MB for the old code too.

### List models (state layer, 2,000 conversation rows, p50)

| | before | after |
|---|---|---|
| A new message moves a conversation to the top | a full model reset in 30 of 30 cases | no reset: one remove and one insert in 30 of 30 cases |
| `message_rows` of a conversation with 100 / 1,000 / 5,000 / 10,000 messages | 0.25 / 2.76 / 9.8 / 21.6 ms | 0.025 / 0.24 / 1.6 / 2.4 ms |
| Scroll a 2,000-message conversation up (one step of 100) | 9.5 ms (UI refresh 3.5 ms) | 2.7 ms (UI refresh 0.63 ms) |
| Switch conversation | 2.3 ms | 2.2 ms |
| Core start to the conversation list (500 rows) | 37 ms | 22 ms (within noise) |

Why: the list diff answered a changed order with a full reset, so every message in any
conversation but the first made the interface throw away and rebuild all rows (and their
delegates, selection and scroll position). It now removes and inserts only the rows that
moved (a longest increasing run of the old order stays) and resets only when more than half
of the rows moved. The plain text of a message (Markdown stripped, for search and the list
preview) was made again for every row of every rebuild; it is made once per message now.

### Whole program (offscreen, `--demo`)

At 10 accounts, 200 conversations per account and 25 messages per conversation the window
loaded its QML in 430 to 930 ms and had its first rows after 170 to 340 ms, for old and new
code alike, with idle CPU between 1 and 2.6 % of one core. The spread between repeated runs
of the same binary (for example 757 and 927 ms) is as large as any difference between the
binaries, so no gain in start-up of the whole window is claimed, and the 15 s idle windows of
`tools/perf-gui.sh` (1.0 to 2.6 %) are too short and too noisy to separate the two. The long
soak below does show a lower CPU use. The idle CPU is mostly the Qt scene graph repainting a
demo that produces about three changes a second; the core's own idle is 20 to 30 ms of CPU in
10 s.

## Faults

Automated and without a network or a device. What was already tested and what was added:

| Fault | Where it is tested |
|---|---|
| A backend process crashes | `tests/process.rs`: the crash is shown, the process restarts, nothing is doubled or lost; repeated failures end in `failed` until the person restarts it. Supervisor tests in `ipc/tests/supervisor.rs`. |
| The network goes away | `tests/sched.rs`, `tests/sync.rs`: a failed try of a scheduled send is repeated later and a refusal is not; an offline account within its grace window waits. A plain message that failed is marked as failed and is not sent again by itself, by design. |
| Standby, wake, the clock jumps | `tests/sched.rs` with the injected clock: the clock going back or far forward never sends by surprise; a send that was under way at a crash is asked about, never repeated. |
| The disk is full | new, `cache/fault_tests.rs`: a write that stops after 17 bytes of a frame; the next write cuts the piece off first, the state is `write-failed`, messages stay in memory and are found by search, and when space is back the log is written again with the missed messages. New, `tests/fault.rs`: a refused account store or settings file shows the banner and keeps the change in memory; a draft that cannot be written never replaces the good file. |
| The cache folder is damaged | new, `cache/fault_tests.rs`: a segment of noise is dropped, the state is `altered` and new messages are kept; empty files, stray files, a leftover temporary file and a folder with a segment's name do not stop the start; broken settings and journal files do not stop the start. Older tests: a flipped byte, a truncated log, an interrupted rotation, a rollback. |

Found by these tests and fixed: a failed append left a piece of a frame at the end of the
segment, so the next frames could not be read after the next start; a disk that refused the
folder was reported as "no keyring" and retried every five minutes; a folder with the name of
the next segment stopped the start of an account; a refused settings or account file was only
a log line.

## Soak

`tools/soak-demo.sh` runs the offscreen `--demo` with `WHINCHAT_DEMO_SCALE=10:20:20` (10
accounts, 200 conversations, 4,000 messages, a demo that keeps producing messages) and samples
every 30 s. The verdict fits a line to the samples after the first 20 % and flags a steady rise.

| Run | Length | Anonymous memory (RssAnon + swap) | File handles | Threads | CPU, mean | Verdict |
|---|---|---|---|---|---|---|
| Before (base commit with the harness) | 2 h (241 samples) | 149.4 MB at the start of the fit, 153.9 MB at the end (about +2 MB/h) | 20, flat | 28, flat | 1.5 % of one core (2.1 % in the first 2,000 s, 1.3 % after) | no growth flagged |
| After (this tree) | 40 min (81 samples) | 148.3 MB, 151.4 MB (about +4 MB/h over a short run) | 20, flat | 28, flat | 1.1 % (1.2 % in the first 2,000 s, 0.5 % after) | no growth flagged |

The resident size (`rss_kb`) moves by 50 to 100 MB in both runs, up and down, because the
machine swapped the process in and out; it is in the CSV but is not a usable trend, which is
why the verdict uses the anonymous size. The creep of a few MB per hour in both runs is in the
size of the demo's own histories (it adds messages to the conversations all the time, and a
conversation keeps up to 10,000); two hours do not show whether it stops. No handle or thread
leak was seen. The CPU use fell by about 40 % in the same scenario, which fits the list models
no longer being reset for every message.

A soak of 2 h is a script and a manual run, not a CI job.

## Not done

* (Done in Etappe 6 of Paket 11, see below: the conversation list loads in pages.)
* Scrolling up in a conversation asks the backend for the newest `have + 100` messages again
  at every step, because the backend call only offers "the newest N". The cost is quadratic in
  the history (10,000 messages is the limit). A "before this message" call in the backend
  contract would fix it and is a contract change.
* `Core::start` reads the keyring and some files before the window opens (drafts, vaults). A
  locked keyring could delay the first window. The hub writes files on the blocking pool;
  some small user-triggered file operations (snippet import and export, rule export) still run
  on the dispatch thread.
* `Cache::mentions` scans every message of the account (10 to 37 ms at 200,000 messages).
* The scene graph cost of long lists is not measured (see the caveats).

# Conversation list in pages (Paket 11, Etappe 6)

The limit of 50 conversations per account is gone (`docs/conversations.md`). The same tools as
above, one account with 1,000 and with 5,000 conversations (`WHINCHAT_DEMO_SCALE=1:1000:10`,
`1:5000:10`), before (`c710a9b`) and after, back to back on the shared machine (load average 7
to 15). `tools/perf-cache.sh core` now also measures the title search and scrolling the list to
its end; the first page is still 50 rows, so the start does not change.

| Measurement | Before | After |
| --- | --- | --- |
| Core start until the first rows (1,000 / 5,000) | 27 / 42 ms | 20 / 43 ms |
| GUI offscreen, first rows, median of 3 (1,000 / 5,000) | 178 / 197 ms | 189 / 183 ms |
| GUI memory after 10 s, RSS (1,000 / 5,000) | 258 / 285 MB | 263 / 294 MB (the background fill has 250 rows instead of 50) |
| GUI idle CPU in 10 s | 20 to 30 ms | 20 to 30 ms |
| Rows the list can reach (one account) | 50 | all 5,000 |
| One scroll step at the end of the list (one page of 50), p50 / p95 (5,000) | (none) | 3.1 / 5.5 ms; model refresh 1.1 / 2.0 ms |
| Title search over the loaded list, p50 / p95 | (none) | 0.06 / 0.09 ms |
| Title search asking the service (demo), p50 / p95 | (none) | 2.2 / 2.3 ms (mostly the test's 2 ms poll) |
| Rows of the list model with all 5,000 loaded, p50 | 0.016 ms (50 rows) | 1.6 ms (5,000 rows) |
| Switching a conversation with all 5,000 loaded, p50 | 2.1 ms (50 rows) | 4.7 ms (5,000 rows) |
| Core RSS with all 5,000 loaded | 94 MB (50 rows) | 109 MB |

What grows with the list is linear in the rows the person loaded: the list model, the unread
total of the snapshot and of the account rows. With the default (the first page and four
background pages, 250 rows per account) it stays below a millisecond. The offscreen numbers do
not include the scene graph of a 5,000-row list (see the caveats).

The list's QML filter (`ConversationList.refilter`) used to run over every row on each change
of the model and read each row back to build the rows for the keys. With thousands of rows that
blocked the UI thread: a QML bench (5,000 synthetic rows, five refilters per size) took 28.6 s
in total, one refilter at 2,000 rows 28 ms, at 5,000 rows 20 to 296 ms depending on the load.
Now a change of the model costs nothing while no filter is typed, and the rows for the keys
are built when a key needs them (6 ms at 5,000 rows, then cached). The bench took 0.5 s;
setting or clearing a filter at 5,000 rows stays at about 90 to 140 ms, as before.

