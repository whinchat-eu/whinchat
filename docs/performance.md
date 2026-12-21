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
