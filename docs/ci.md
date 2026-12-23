# Continuous integration

What each workflow does, how long it takes, and whether it can block. All workflows have
`permissions: contents: read`, use no secrets and no token, and pin actions by major version.
Nothing in CI holds a signing key: releases are signed by hand (`docs/releasing.md`).

| Workflow | Trigger | Job | Blocks? | Runtime (GitHub runner, estimate) |
| --- | --- | --- | --- | --- |
| `ci.yml` | every push and pull request | `build-test`, `lint`, `gui-tests`, `audit`, `deny`, `secrets` | yes (required checks) | 15-25 min |
| `ci.yml` | same | `release-tests` (`cargo test --release` of `whinchat-sandbox`, `whinchat-decoder` and `whinchat-host`: the profile the packages test in) | not a required check yet | 10-15 min |
| `ci.yml` | same | `release-ready`: `cargo-sources.json` and `THIRD-PARTY-CRATES.txt` must match `Cargo.lock` (fails the job), then `tools/test-release-scripts.sh` and `scripts/check-release-ready.sh --warn-only` (only warnings) | the two freshness checks fail the job; not a required check | 3 min |
| `ci.yml` | same | `matrix-integration` (`tools/test-egress.sh`, then `scripts/matrix-integration.sh`: 29 tests against a local Synapse container) | a failure turns the job red; not a required check | 10 min |
| `ci.yml` | same | `teamserver-integration` (`scripts/teamserver-integration.sh`: the Mattermost tests against local Mattermost and PostgreSQL containers; `docs/mattermost.md`; `WHINCHAT_TEAMSERVER_REQUIRED` turns a skip, for example without podman or an image, into a failure) | a failure or a skip turns the job red; not a required check | 10 min |
| `ci.yml` | same | `fuzz-smoke` (30 s per fuzz target, 61 targets: 30 min build plus 33 min run) | no (`continue-on-error`) | 60-70 min |
| `fuzz-nightly.yml` | daily 02:17 UTC, on demand | one job per fuzz target, 10 min each | a finding fails its own job; nothing else depends on it | 15 min each |
| `distros.yml` | push and pull request on `main`/`dev`, Mondays 03:41 UTC, on demand | `distro` (Ubuntu 24.04, Debian 13, Fedora latest) | no (`continue-on-error`) | 25-45 min each |
| `distros.yml` | same | `flatpak-lint` | no (`continue-on-error`) | 5 min |
| `flatpak.yml` | tag `v*`, Wednesdays 04:17 UTC, on demand, a push that changes the Flatpak files or `Cargo.lock` | `flatpak-build` (`scripts/package-check.sh --flatpak-only --keep`: build, permissions, files, offscreen `--demo`, sandbox of host, decoder, media program and plugin host; uploads the bundle and the screenshot) | no (`continue-on-error`) | 40-70 min, about 25 GB |
| `reproducible.yml` | push on `main`/`dev`, Mondays 04:23 UTC, on demand | `repro` | no (`continue-on-error`, a difference is a warning) | 40-90 min |
| `release-artifacts.yml` | tag `v*`, on demand, push that changes the release scripts (dry run) | `artifacts` | not a check: makes files | 10 min |

The end-to-end call tests (`scripts/call-integration.sh`, `docs/calls.md`) are not a CI job: they need
the Qt build of the interface (about 3 minutes of compile for the test binary on a warm cache), a
media program, coturn and Synapse images, and about 3 minutes of run time; run them by hand
before a release.

Required checks are the ones of `ci.yml` (`build-test`, `lint`, `gui-tests`, `audit`, `deny`,
`secrets`). The other workflows add checks to a commit but are not part of the branch
protection, so adding or changing them never blocks a merge.

## `distros.yml`: other distributions

The runner is Ubuntu; the workspace is also built on the distributions people install it on,
because Qt, the C and C++ compilers and the system libraries differ between them.

| Name | Image | Qt | Notes |
| --- | --- | --- | --- |
| `ubuntu-24.04` | `ubuntu:24.04` | 6.4.2 | too old for the interface (needs 6.5): Rust build and tests only, QML tests skipped loudly (below) |
| `debian-13` | `debian:13` (trixie) | 6.8.x | |
| `fedora-latest` | `fedora:latest` | the current release's | **floats**: the image tag moves to the next Fedora when it is released; the weekly run notices a new Fedora, Qt or GCC early. A red `fedora-latest` after a Fedora upgrade is a finding, not a flaw of the job. Pin to a number (`fedora:43`) to stop that. |

Each job runs `scripts/ci-distro.sh container <image> all` on the runner's Docker. The same
command runs on a developer machine with rootless podman (the default engine):

```sh
scripts/ci-distro.sh container docker.io/library/ubuntu:24.04          # build, test, QML tests
scripts/ci-distro.sh container docker.io/library/debian:13 build       # one step only
WHINCHAT_CI_CACHE=$HOME/ci-cache CARGO_BUILD_JOBS=5 scripts/ci-distro.sh container docker.io/library/fedora:latest
```

The script mounts the checkout, installs the build dependencies in the container (`deps`),
and then runs `cargo build --workspace --locked`, `cargo test --workspace --locked
--no-fail-fast` and `tools/run-gui-tests.sh`. Nothing of the host profile is mounted; the
tests use the container's own home.

### Build dependencies

| | Debian and Ubuntu | Fedora |
| --- | --- | --- |
| compilers, `pkg-config` | `build-essential pkg-config` | `gcc gcc-c++ make pkgconf-pkg-config` |
| D-Bus (`libdbus-sys`) | `libdbus-1-dev` | `dbus-devel` |
| SQLite (`libsqlite3-sys`, the system library, not bundled) | `libsqlite3-dev` | `sqlite-devel` |
| Qt base, tools (cxx-qt asks `qmake`) | `qt6-base-dev qt6-base-dev-tools` | `qt6-qtbase-devel qt6-qttools-devel` |
| Qt Quick, QML | `qt6-declarative-dev qt6-declarative-dev-tools` | `qt6-qtdeclarative-devel` |
| Qt SVG (icons; the image plugin too) | `qt6-svg-dev qt6-svg-plugins` | `qt6-qtsvg-devel` |
| Qt Multimedia (sound output and microphone of voice messages; linked by `whinchat-gui`) | `qt6-multimedia-dev` | `qt6-qtmultimedia-devel` |
| Qt WebEngine (sign-in window, linked by `whinchat-gui`) | `qt6-webengine-dev qt6-webengine-dev-tools` | `qt6-qtwebengine-devel` |
| GL, Vulkan headers (Qt's link line) | `libgl1-mesa-dev libvulkan-dev` | `mesa-libGL-devel vulkan-headers` |
| QML test modules | `qml6-module-qttest`, `-qtqml`, `-qtqml-models`, `-qtqml-workerscript`, `-qtquick`, `-qtquick-controls`, `-dialogs`, `-layouts`, `-templates`, `-window`, `qml6-module-qtwebengine` | in `qt6-qtdeclarative-devel` and the Qt packages above |
| keyring and D-Bus tests | `dbus gnome-keyring` | `dbus-daemon gnome-keyring` |
| fetching | `ca-certificates curl git` | `ca-certificates curl git` |

Calls need no further package: the media process is pure Rust (no C library), the audio and
camera classes use only Qt Multimedia (`qt6-multimedia-dev`, already in the list) and the
QML tests import no Multimedia module. For the screen capture agent (PipeWire, ScreenCast portal)
`WHINCHAT_CI_OPTIONAL=1 scripts/ci-distro.sh ...` also installs `libpipewire-0.3-dev` (Debian,
Ubuntu) or `pipewire-devel` (Fedora); the workflow does not set it yet because no crate links it.

TLS is rustls with aws-lc-rs: no OpenSSL headers, no `cmake`, no `clang`. `aws-lc-sys` builds
its C code with the distribution's GCC (prebuilt bindings).

### Rust version

The distributions' own `cargo` is older than the dependencies and edition 2024 need (Ubuntu
24.04 ships 1.75), so each container installs the toolchain with `rustup` (`--profile
minimal`), as the runner does with `dtolnay/rust-toolchain`. The channel is `RUST_TOOLCHAIN`
in `distros.yml` and defaults to `stable`, the same as `ci.yml`; there is no `rust-version` in
the manifests, so the minimal version is whatever the newest dependency needs (edition 2024
alone needs 1.85). To pin, put an exact version into `RUST_TOOLCHAIN`.

### Caches

Only the cargo registry and git database are cached (`actions/cache`, key
`distro-cargo-<name>-<hash of Cargo.lock>`, one per distribution, about 1 GB each). The
`target` directory is not: three of them would use the 10 GB cache budget of the repository
on their own, and a cold build is the more honest check of a distribution. Rustup and the
distribution packages are fetched on every run. Rust-cache is not used for the same reason.

### Skipped tests are loud

Some tests skip themselves when the system cannot run them: the sandbox and keyring tests
without Landlock or seccomp (a container may forbid both) or without `dbus-daemon` and
`gnome-keyring-daemon`, and the plugin tests when the sample plugin or `whinchat-plugin-host`
was not built. `cargo test` hides the output of passing tests, so the script runs it with
`--show-output`, counts the `SKIPPED` lines, prints them grouped, emits a `::warning` and writes
them to the job summary. A skip never passes silently. `WHINCHAT_REQUIRE_SANDBOX=1` makes the
tests that honour it fail instead of skipping; it is not set here because a container on a
hosted runner may legitimately have no Landlock.

`--show-output` also prints what passing tests wrote, under `successes:`: the panic of a test
that checks that a panic is contained ("provider bug", "a send panicked") and the compiler error
of a `compile_fail` doc test (`PluginHttp::for_tests`) are expected there. The failures are the
`FAILURE:` lines of the summary at the end.

The runner's kernel has Landlock ABI 8; the developer machine has 9 or more. Tests of the
sandbox must pass without ABI 9 (`docs/sandbox.md`); the job prints the kernel and the active
security modules before the tests. A Docker or container-runtime seccomp profile that blocks the
`landlock_*` calls shows up as SKIPPED lines, not as a pass.

### Qt 6.5 or newer

The interface needs Qt 6.5 (`Qt.styleHints.colorScheme` and `Overlay.overlay` in the QML
code). Ubuntu 24.04 ships Qt 6.4.2: the workspace builds there and all Rust tests pass, but
the QML tests fail (48 of 166 on the Qt 6.4 engine: `Type ... unavailable`, `Overlay is not
defined`) and the application would not run. The script therefore skips the QML tests when
`qmake -query QT_VERSION` is below 6.5, with a `SKIPPED` line, a warning and a line in the
job summary (`QML_FORCE=1` runs them anyway). The window tests of `whinchat-gui` (the real
`Main.qml`, `src/ui_tests.rs`) skip the same way, with a `SKIPPED` line, when the Qt the test
links is older than 6.5. The program itself ends with a message (status 1) when its window
cannot be built, instead of running on without one. On Ubuntu 24.04 use the Flatpak or a newer Qt.
This is a finding about the product's minimum, not about the job; the README says Qt 6.5.
Screen sharing needs `QScreenCapture` (Qt 6.5) as well: with an older Qt, `cpp/call_devices.cpp`
is built without it and reports screen sharing as unavailable, so the workspace still builds.

### Container notes

- `gnome-keyring-daemon` of Fedora carries file capabilities and aborts with "error dropping
  process capabilities" when the container lacks `CAP_IPC_LOCK`; the keyring test of
  `whinchat-host` starts one and failed on Fedora for this reason. The container runs with
  `--cap-add=IPC_LOCK` (nothing else is added).
- Debian 13 has the Qt SVG image plugin in its own package (`qt6-svg-plugins`); without it
  every icon fails to load in the QML tests (they still pass). Ubuntu 24.04 has it in
  `libqt6svg6`.
- The QML test modules (`qml6-module-qtqml-workerscript`, `-qtqml-models`, ...) are not
  pulled in when recommended packages are off, which the job does to keep the image small.
- Three tests of the sample plugin skip when it was not built (`scripts/build-plugins.sh`,
  needs the `wasm32-unknown-unknown` target); they are shown in the list of skips on every
  distribution (and in the main `ci.yml`, where nobody sees it). A fourth one, the plugin
  process test of `whinchat-gui`, skipped silently everywhere until it was fixed here: it looked
  for `whinchat-plugin-host` two folders above the test binary, but newer cargo puts test
  binaries below `target/debug/build/<package>/<hash>/out/`; it now searches the parent
  folders.

### Status

Verified on the development machine in rootless podman with exactly these commands
(`scripts/ci-distro.sh container <image> all`; not yet on a GitHub runner, which is why the
jobs report but do not block). Cold target directory, `CARGO_BUILD_JOBS=5`, dev profile with
line tables only, a machine that other builds were using at the same time:

| Distribution | Build | Rust tests | QML tests | Wall time |
| --- | --- | --- | --- | --- |
| Ubuntu 24.04 (Qt 6.4.2) | ok | 2306 passed, 0 failed, 29 ignored | skipped (Qt < 6.5), loud | 5:39 |
| Debian 13 (Qt 6.8) | ok | 2306 passed, 0 failed, 29 ignored | 306 passed | 9:47 |
| Fedora 45 (Qt 6.x current) | ok | 2306 passed, 0 failed, 29 ignored (after `IPC_LOCK`; before it the keyring test failed) | 306 passed | 12:00 (first run), 3:00 (warm rerun) |

Each of the three runs shows four skipped tests: three tests of the sample plugin (not built)
and the plugin process test (its search path was wrong, fixed afterwards: on Fedora the test ran
and passed once the path was fixed). The sandbox tests ran and passed in all three containers
(rootless podman, kernel Landlock ABI 9 or newer); on a hosted runner (ABI 8, Docker's
seccomp profile) they may skip, and then the list says so. A GitHub runner needs roughly
three to five times the wall time of the table (4 cores, no shared cache): the estimates in
the workflow table are 25-45 minutes.

Flip `continue-on-error` to `false` for a distribution once it has been green on GitHub for a
while, and add the job to the branch protection only after that.

## `flatpak-lint`

`scripts/flatpak-lint.sh` runs, on the manifest and the metainfo, `flatpak-builder-lint`
(from the Flatpak app `org.flatpak.Builder`, installed from Flathub in the job),
`appstreamcli validate --no-net` and `desktop-file-validate`. The job passes `--net`; without
it (a local run) the linter runs in a network namespace of its own and fetches nothing. The
script reads both output forms of the linter: the `E:`/`W:` lines of the AppStream check and
the JSON object (`errors`, `warnings`) of the manifest check. Findings that only say that an
address does not answer (`url-not-reachable`, `screenshot-image-not-found`: the project site
is not published yet, or the run is offline) are listed as pending and do not fail the script;
any other finding does, and so does an exit status without a finding the script knows.
The job itself never blocks. Not covered: the lint of a finished build (`builddir`, `repo`),
which needs the Flatpak build of `scripts/package-check.sh`.

## `flatpak.yml`: the Flatpak build

Job `flatpak-build` runs `scripts/package-check.sh --flatpak-only --keep` on an Ubuntu runner with
`flatpak` and `flatpak-builder` from apt (the build script uses the native `flatpak-builder` when
there is one): the crate sources must match `Cargo.lock`, the metainfo and desktop file are
validated, the Flatpak is built offline from `cargo-sources.json` against the KDE 6.11 runtime
(runtimes come from Flathub), the permissions are compared with the documented set, the files
(`whinchat`, `whinchat-host`, `whinchat-decoder`, `whinchat-media`, `whinchat-plugin-host`) must be
there, the app must start offscreen with `--demo` and write a picture, and the host, decoder, media
program and plugin host must start under their own Landlock and seccomp sandbox. The bundle and the
picture are kept 7 days. The workspace is `/mnt/whinchat-pkg` (the runner's big disk).

It runs on a version tag, on Wednesdays, on demand and on a push that changes the Flatpak files
or `Cargo.lock` (a new crate needs `cargo-sources.json` regenerated): 40 to 70 minutes and about
25 GB. It reports only (`continue-on-error`), so a red job still shows the workflow as a success:
read the job, not the workflow. It has run on GitHub; the same build was also made from the
source tarball in a clean container (`docs/packaging.md`, "Verified (fourth pass)").

## `release-artifacts.yml`

On a tag `v*` (or by hand, as a dry run from the selected ref) it runs the release script
tests, then builds the reproducible source tarball (`scripts/make-release-artifacts.sh`),
the CycloneDX SBOM (`scripts/make-sbom.sh`, `cargo-cyclonedx` 0.5.10 pinned and cached) and
`SHA256SUMS`, and uploads them as a workflow artifact (30 days). It does not sign, does not
create a release and does not upload to one: the owner downloads or rebuilds the files, signs
on the hardware token and creates the release (`docs/releasing.md`). Because the tarball is a
function of the commit, the owner can compare the checksum of the workflow's tarball with a
local build.

## `reproducible.yml`

`scripts/repro-check.sh` builds the five release binaries twice from `git archive HEAD`, in two
directories with different names and lengths, with the same `SOURCE_DATE_EPOCH`, `--locked`,
`CARGO_INCREMENTAL=0` and fixed path remapping (`--remap-path-prefix` for Rust and
`-ffile-prefix-map` for C and C++), and compares the SHA-256 sums. On a difference it prints
the first differing binary, the sizes, and the strings or sections that differ (diffoscope
when installed), the job warns and uploads both sets of binaries. What is known to differ
is in `docs/releasing.md` ("Reproducible builds").

## Test isolation: never the real profile

Tests never read or write the real profile, the keyring or the session bus:

- **Test builds refuse the real profile.** Every crate turns on the `test-guard` feature of
  `whinchat-protocol` in its dev-dependencies. In such a build the functions that name the
  profile folders (`whinchat_protocol::paths`, `layout::Bases::from_env`, the interface's
  `LocalPaths`, the corporate cache folder) panic when the folder lies below `$HOME/.config`,
  `$HOME/.local` or `$HOME/.cache`, whatever the XDG variables say: a test that forgot to
  isolate them fails instead of touching data. A binary that `cargo test` built
  (`target/debug/whinchat` right after a test run) has the guard too; `cargo build` or
  `cargo run` build it again without.
- **Scripts source `scripts/lib/isolate.sh`.** It points `XDG_CONFIG_HOME`, `XDG_DATA_HOME`,
  `XDG_CACHE_HOME` and `XDG_STATE_HOME` at scratch folders (removed on exit) unless they are
  isolated already, sets `WHINCHAT_NO_KEYRING=1` and a session bus address that leads nowhere,
  and stops (exit 99) if a folder is still in the real profile. The `build-test` job runs
  `cargo test` through it, and so do `scripts/dev.sh test`, `scripts/ci-distro.sh test`, the
  integration scripts and `tools/run-gui-tests*.sh`. `tools/test-isolate.sh` tests it.
- **Podman keeps its images.** Rootless podman keeps its image store below `XDG_DATA_HOME`. The
  container scripts set `ISOLATE_PODMAN=1` before they source the library: it asks `podman info`
  for the store in use (before the XDG values change) and names it in a generated
  `storage.conf` (`CONTAINERS_STORAGE_CONF`), so no image is pulled again. A
  `containers.conf` or `registries.conf` below the real `XDG_CONFIG_HOME` is passed on through
  `CONTAINERS_CONF` and `CONTAINERS_REGISTRIES_CONF`; a `CONTAINERS_STORAGE_CONF` you set is
  kept. The state folders of the test instances go to `$CARGO_TARGET_DIR` when it is set
  (else `target/`).
- **No way out of the container tests.** `scripts/matrix-integration.sh`,
  `teamserver-integration.sh`, `talk-integration.sh`, `call-integration.sh` (with `CALL_TALK`,
  `CALL_HPB`) and `interop-integration.sh` first fetch what needs the network (images, the
  interop browser image, `cargo fetch`, and with Talk a Nextcloud installed with the Talk app
  from the app store into its volume: `talk-instance.sh prepare`). Then they run themselves again
  in a network namespace of their own (`scripts/lib/egress.sh`: `podman unshare unshare -n`, a
  child of rootless podman's user namespace, no root needed) whose only interface is the
  loopback. Every container joins it with `--network host`, or gets a pasta namespace whose only
  way out is pasta in there (Janus, the interop browser); the test processes run in it too, cargo
  offline. Before the tests, `egress_check` proves it: the namespace has no interface but `lo`,
  and from the namespace of every running container of the run (nsenter) a TCP connect to
  1.1.1.1:443 and to 9.9.9.9:53 fails; one that succeeds fails the run. Name lookups fail
  too: the namespace has a mount namespace of its own in which a tmpfs hides
  `/run/systemd/resolve` (the varlink socket of systemd-resolved, a file that a network
  namespace does not cut off) and `/etc/resolv.conf` names only 127.0.0.1; `egress_check` fails
  the run when `example.com` resolves or `localhost` does not. The interop browser also
  fails the test when Chromium's network log shows a request to any host but `localhost`. Only
  rootless podman can do this; `CONTAINER=docker` is refused. Without it, measured on the
  development machine, every container (host networking or pasta) reached both addresses.
  `tools/test-egress.sh` tests the check itself without the internet (it lets 1.1.1.1 and
  9.9.9.9 answer on the loopback of a namespace of its own, and `example.com` resolve through
  `/etc/hosts`).
  `tools/run-gui-tests-container.sh` runs with `--network none` already.
- **Test folders are removed.** The interface's `settings::temp_dir` returns a guard that removes
  the folder when it is dropped, also when the test fails.

## Running the checks locally

| What | Command |
| --- | --- |
| the required checks | `scripts/dev.sh check`, `scripts/dev.sh test` (`cargo test` with scratch XDG folders), `tools/run-gui-tests.sh` |
| the QML tests under the CI's Qt (Ubuntu 26.04, Qt 6.10) | `tools/run-gui-tests-container.sh` (podman; builds the image on the first run, no network at test time, checkout mounted read-only) |
| the Matrix server-side tests (mute, mark unread, ...) | `sh scripts/matrix-integration.sh [test name]` (local Synapse container; the CI job `matrix-integration` runs it too) |
| every connection of a test run against the data sheet | `sh tools/net-capture.sh matrix\|teamserver\|talk\|call\|corp\|telegram\|selfhosted` (strace from `docker.io/nicolaka/netshoot` on every test process in the namespace of `scripts/lib/egress.sh`; fails on a non-loopback address, a DNS query, or a TLS or HTTP host name the sheet does not list) |
| a distribution | `scripts/ci-distro.sh container docker.io/library/debian:13` |
| Flatpak lint | `scripts/flatpak-lint.sh` (offline; `--net` to fetch the addresses; needs `flatpak install --user flathub org.flatpak.Builder`) |
| files generated from `Cargo.lock` | `scripts/flatpak-cargo-sources.sh --check`, `scripts/third-party-crates.sh --check` |
| release dry run with a throwaway key | `tools/release-dry-run.sh` |
| release scripts | `tools/test-release-scripts.sh` |
| SBOM | `scripts/make-sbom.sh X --out dist` |
| reproducible build | `scripts/repro-check.sh --work /path/with/12/GB/free` |
| validate the workflow files | `actionlint .github/workflows/*.yml` |
