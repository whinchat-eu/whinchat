# Packaging

Two packages exist so far: a Flatpak and an Arch `PKGBUILD` (both with the media program of calls). Both are built from the
committed state by scripts, so they can be rerun whenever the app changes. Scratch
files go to `$WHINCHAT_PKG_WORK` (default `/tmp/whinchat-pkg`).

| Task | Script |
| --- | --- |
| Crate sources for the Flatpak after a `Cargo.lock` change (`--check`: offline, a second) | `scripts/flatpak-cargo-sources.sh` |
| Licences of every crate in the programs after a `Cargo.lock` change (`--check`) | `scripts/third-party-crates.sh` |
| Build the Flatpak (optionally `--install` for the user) | `scripts/flatpak-build.sh` |
| Arch package with a local tarball, `tar -tf`, namcap | `scripts/pkgbuild-build.sh` |
| Release: checksum into `PKGBUILD`, regenerate `.SRCINFO` | `scripts/pkgbuild-checksum.sh` |
| Everything above in one run, with checks (about 30 minutes; the Flatpak goes into an installation of its own in the scratch dir, with a scratch HOME, never into yours) | `scripts/package-check.sh` |
| Flathub's linter on manifest and metainfo, `appstreamcli`, `desktop-file-validate` (offline unless `--net`) | `scripts/flatpak-lint.sh` |
| Replace the placeholder repository URL (one command) | `scripts/set-repository-url.sh URL` |
| Flatpak build plus smoke tests on GitHub (tag, weekly, on demand, `Cargo.lock` or Flatpak files changed) | workflow `flatpak.yml` |
| Release tarball, checksums, signatures; readiness check | see `docs/releasing.md` |

## Flatpak (`packaging/flatpak`)

- Runtime: `org.kde.Platform//6.11` is the newest KDE runtime on Flathub (6.10 and 6.11
  exist) and carries Qt 6.11 with Qt Quick, Quick Controls and SVG. Qt WebEngine (the
  sign-in window) is not part of the runtime; it comes from
  `io.qt.qtwebengine.BaseApp//6.11`, which is why the manifest has `base:`.
- Build: cxx-qt links Qt 6 at build time. `cxx-qt-build` finds Qt through `qmake`, which
  the KDE SDK ships as `/usr/bin/qmake`. Qt is split between the runtime (`/usr`) and the
  WebEngine BaseApp (`/app`), but qmake only reports `/usr`; the manifest therefore links
  all `libQt6*` of both into one directory and a small `qmake-wrapper` script answers
  `QT_INSTALL_LIBS` with it (`CXXFLAGS=-I/app/include` adds the WebEngine headers). The crates
  `libdbus-sys` (vendored libdbus) and `openssl-sys` (system OpenSSL of the runtime) need
  nothing else. `whinchat-gui`, `whinchat-host` (all backends, `teamserver` included), `whinchat-decoder`,
  `whinchat-media` (the WebRTC engine of calls, no files, no sockets) and `whinchat-plugin-host`
  (experimental plugins, off by default; wasmtime makes it about 11 MB) are built and installed in
  `/app/bin`: the GUI starts the others from there (`default_exe()` of each looks next to the running
  executable); the CLI is not in the Flatpak.
  `whinchat-translate` (the helper of the experimental local translation, `docs/ai.md`) is built and
  installed next to `whinchat` in the Arch package and by `scripts/dev.sh install`; the Flatpak does
  not contain it or the `bergamot` engine, so the translation page says the engine is not installed
  there (adding it to the Flatpak needs `cargo-sources.json` regenerated for the new crates).
- **Two cargo runs.** `whinchat-media` is built in its own `cargo build`: features unify inside one run,
  and the interface links the media library without the engine (`default-features = false`). In one
  run the engine (str0m, DTLS, Opus) would be linked into `whinchat` as well. The manifest and the
  PKGBUILD fail the build if `whinchat` contains the string `str0m` or `whinchat-media` is missing;
  `scripts/package-check.sh` checks it again in the finished package.
- **Qt Multimedia needs no extra module.** `org.kde.Platform//6.11` has `libQt6Multimedia` and the
  backend plugins (`/usr/lib/plugins/multimedia/libffmpegmediaplugin.so` and
  `libgstreamermediaplugin.so`), and `libpipewire-0.3`. The Qt build link line gets it through the
  `qmake-wrapper` like the other Qt libraries. `package-check.sh` checks that the files are there.
- Cargo runs offline from `cargo-sources.json` (vendored from `Cargo.lock`).

### Permissions (`finish-args`)

| Permission | Why |
| --- | --- |
| `--socket=wayland`, `--socket=fallback-x11`, `--share=ipc` | display; X11 only when there is no Wayland |
| `--device=dri` | GPU rendering of Qt Quick |
| `--share=network` | the backends |
| `--socket=pulseaudio` | sound output and the microphone of voice messages and calls (Qt Multimedia of the runtime; PipeWire answers the socket as well). The sandbox has no per-use prompt for this socket, so the app asks itself: a device opens only after a click or an answered call and the consent text (`docs/media.md`, `docs/device-privacy.md`). |
| (none) camera | `--device=all` is **not** granted, on purpose: it would hand the app every device node, not only the camera. Calls have video now (VP8 in the media process, `docs/video-codec.md`), and the camera is opened with Qt Multimedia, which reads V4L2 device nodes and does not use the camera portal. In the Flatpak the camera therefore does not open: a video call goes on without our picture (the call says the camera failed), the other side's picture and screen sharing (portal) work. The way to a camera in the Flatpak is the camera portal (`org.freedesktop.portal.Camera`, a PipeWire node), not built yet; until then this stays without a permission. |
| (none) screen sharing | The screen capture will go through the ScreenCast portal (`org.freedesktop.portal.Desktop`). Portals are reachable in every Flatpak without a permission, so no `--talk-name` is added. |
| `--talk-name=org.freedesktop.secrets` | Secret Service (tokens). The crate talks to it directly, so the name is needed. |
| `--talk-name=org.freedesktop.Notifications` | tested: without it the name is invisible in the sandbox. The app notifies through the portal (`org.freedesktop.portal.Notification`, reachable without any permission) and falls back to this older interface when there is no portal; keep the line for that fallback. |
| `--talk-name=org.kde.StatusNotifierWatcher` | the tray icon: the app serves a StatusNotifierItem itself and registers it with the watcher by object path, so it needs no bus name of its own (no `--own-name`; verified in a running Flatpak on Plasma/Wayland). Without the watcher name no icon is shown and the window closes normally (no crash). |
| `--env=QTWEBENGINEPROCESS_PATH=/app/bin/QtWebEngineProcess` | where the BaseApp's WebEngine helper is. |
| `QTWEBENGINE_DISABLE_SANDBOX=1` | Chromium's own sandbox cannot nest in Flatpak; the Flatpak sandbox is the boundary. |

The KDE runtime adds, on its own, `xdg-config/kdeglobals:ro` (theme) and the bus names
`org.kde.kconfig.notify`, `org.kde.KGlobalSettings` and `com.canonical.AppMenu.Registrar`;
they are not in the manifest (`flatpak info --show-permissions` shows them).
`scripts/package-check.sh` fails if the installed app gets any other `filesystems=`,
`devices=...all`, session or system bus socket, SSH agent, and so on.

The secret portal (`ashpd` is in the dependency tree) needs no permission, but the
keyring crate uses the Secret Service name directly.

Not granted: any `--filesystem`, `--socket=session-bus`, `--socket=ssh-auth`. Files
chosen by the user must come through the document portal.

### The app's own sandbox inside Flatpak

Checked on the build machine inside a running Flatpak sandbox (kernel 7.x, Landlock
ABI 11; the processes of `whinchat-host`, `whinchat-decoder` and `whinchat-plugin-host` apply it to themselves,
see `docs/sandbox.md`): `landlock_create_ruleset` works, and a `seccomp(SECCOMP_SET_MODE_FILTER)` filter
installs on top of Flatpak's own filter (filters stack; the stricter result wins).
Flatpak's seccomp profile blocks other calls (for example `mount`, `unshare`, `keyctl`,
`perf_event_open`) but not the Landlock calls. Requirements:

- Landlock needs a kernel >= 5.13 with `landlock` in the active LSMs
  (`/sys/kernel/security/lsm`). Without it the app's sandbox code must fall back as it
  does outside Flatpak; do not widen the Flatpak permissions for that.
- `PR_SET_NO_NEW_PRIVS` is already set by Flatpak; setting it again is harmless.
- Landlock rules only restrict further. The paths a backend process needs inside Flatpak
  are `/app`, `/usr`, `$XDG_RUNTIME_DIR/app/eu.whinchat.Whinchat` and the app's own
  `~/.var/app/eu.whinchat.Whinchat/{config,data,cache}` (set as `XDG_*_HOME` by Flatpak).
  Build the allow-list from the `XDG_*` variables, never from `$HOME`.
- Do not use user namespaces or `clone(CLONE_NEWUSER)` in the sandbox code: Flatpak's
  filter blocks them.

## Arch (`packaging/arch/PKGBUILD`)

- `source` is the release tarball `https://github.com/whinchat-eu/whinchat/archive/v$_tag.tar.gz`
  (placeholder owner). `WHINCHAT_SOURCE_URL` replaces the URL for local tests.
- The committed `sha256sums=('REPLACE_AT_RELEASE')` makes a build fail until the release
  step ran: tag, then `scripts/pkgbuild-checksum.sh`; commit `PKGBUILD` and `.SRCINFO`.
- `pkgver` is `0.1.0alpha.1` for the tag `v0.1.0-alpha.1` (pacman: sorts before 0.1.0).
- `scripts/pkgbuild-build.sh` takes `git archive HEAD` as the tarball, puts its real
  checksum into a scratch copy of the `PKGBUILD`, runs `makepkg` (no `--skipinteg`, no
  `--nodeps`, no `pacman -U`), lists the package with `tar -tf` and runs `namcap` if it is
  installed. Missing build dependencies make `makepkg` stop; install them yourself.
- Cargo uses its own `CARGO_HOME` under `$srcdir`; the user's registry stays untouched.
- `build()` runs cargo twice, as the Flatpak does (the media program in its own run, so the engine is
  not linked into `whinchat`) and fails if `whinchat` contains `str0m` or `whinchat-media` is missing.
  `package()` installs `whinchat-media` next to `whinchat` (`default_exe()` looks there). Calls add no
  dependency: `qt6-multimedia` was already one; PipeWire is not linked yet (the screen capture agent may
  add `libpipewire` as a dependency later).

- `check()` runs `cargo test --release --workspace` with every XDG folder (config, data, cache,
  state, runtime) in `$srcdir`, a dead session bus and no keyring: a test build refuses to run
  when one of them points at a real profile. Tests that need the developer switch of the sandbox
  (`WHINCHAT_SANDBOX=off`), which a release build does not read, say `SKIPPED` there; the CI job
  `release-tests` runs the sandbox, decoder and host tests in the same profile.

## Licences in the packages

Both packages install, in their licence folder (`/usr/share/licenses/whinchat/`,
`/app/share/licenses/eu.whinchat.Whinchat/`):

- `LICENSE`: GPL-3.0-or-later, the program.
- `THIRD-PARTY-LICENSES.md`: code taken over (OST), the built-in libdbus, fonts, icons, the
  libraries that are not bundled.
- `THIRD-PARTY-CRATES.txt`: every crate from crates.io built into the programs, with its licence
  and the licence texts it ships (generated, `scripts/third-party-crates.sh`).
- `BRANDING-LICENSE`: CC BY-SA 4.0 of the icon and the logo (`assets/branding/LICENSE`).

`scripts/package-check.sh` fails when one of them is missing.

## TDLib for the Telegram backend (not part of any package)

The Telegram backend loads `libtdjson.so` at run time. **The library is never in
this repository, never in a Whinchat package and never linked at build time**
(Boost Software License 1.0; the build and the tests need no TDLib). A package
that wants Telegram to work depends on, or recommends, the distribution's own
TDLib package (Arch: `tdlib`; elsewhere often `libtdjson` or `tdlib`), version
1.8.21 or newer. What a packager has to know:

- The backend looks for `libtdjson.so` in `/usr/lib`, `/usr/lib64`,
  `/usr/lib/x86_64-linux-gnu`, `/usr/lib/aarch64-linux-gnu`, `/usr/local/lib`,
  `/lib`, `/lib64` (in that order), or at the absolute path in `WHINCHAT_TDJSON`.
  A package that ships only a versioned file (`libtdjson.so.1.8.x`) needs the
  unversioned link, or the launcher sets `WHINCHAT_TDJSON`. The dynamic loader's
  own search path is not used.
- The file must be owned by root (or by the user), not writable by group or
  others, and every folder above it (and above the target of a link) must be
  owned by root or the user and not writable by others (a sticky folder such as
  `/tmp` is allowed). Distribution packages meet this without any step. The
  file is opened once, checked on the open descriptor (`fstat`), and then loaded
  through `/proc/self/fd/<n>`, so the path is not looked up a second time and
  nothing can be swapped between the check and the load. A library that depends
  on `$ORIGIN` for its own dependencies would not find them that way; TDLib's
  `libtdjson.so` does not.
- Flatpak: the runtime does not carry TDLib, and the host's sandbox reads only
  `/usr`, `/lib` and `/lib64` (`docs/sandbox.md`), so a library under `/app` could
  not be opened. The Flatpak of this repository does not offer Telegram: it
  reports "TDLib could not be loaded".
- Without the library nothing else is affected: a Telegram account fails with a
  clear message (`docs/telegram.md`); there is no mock fallback.

## Verified (second pass)

All checks run by `scripts/package-check.sh`, on a CachyOS machine with Plasma, kernel 7.x
(Landlock ABI 11), 6 build jobs. Scratch data lived on a disk, not on the tmpfs.

- Crate sources: `cargo-sources.json` regenerated from the then current `Cargo.lock`; the
  committed file was stale (about 3100 lines changed). The script now fails when the file
  does not match `Cargo.lock`.
- Flatpak builds offline (KDE 6.11 runtime, `io.qt.qtwebengine.BaseApp//6.11`,
  `rust-stable//25.08`). Build time (Rust release build of the three programs, Qt link and
  install): about 6 minutes on a warm download cache (Runtimes, BaseApp and crates already
  local); the first run adds the downloads (runtimes and BaseApp, a few GB).
- Sizes: bundle (`flatpak build-bundle`, without the runtimes) 132 MB; installed app
  458 MB (the BaseApp's Qt WebEngine is most of it); `whinchat` 85 MB, `whinchat-host`
  77 MB, `whinchat-decoder` 3 MB, all stripped. Arch package 56 MB compressed
  (`whinchat` 89 MB, `whinchat-host` 79 MB, `whinchat-cli` 22 MB, `whinchat-decoder` 3 MB).
- The app starts in its own Flatpak sandbox: `flatpak run --env=QT_QPA_PLATFORM=offscreen
  eu.whinchat.Whinchat --demo --screenshot <png> --delay 1500` writes a correct picture of
  the demo window (checked by eye).
- Process isolation inside the Flatpak: `whinchat-host --backend {corp,talk,matrix}
  --list-profiles` prints `sandbox <backend>: landlock abi 11, files on, tcp on ports [],
  scope on, seccomp Kill, hardened on` and ends with status 0, so Landlock and seccomp work
  on top of Flatpak's own filter. A host process built without the GUI in a bare Flatpak
  (same runtime) gave the same line. On a kernel below Landlock ABI 9 (GitHub's runners
  have ABI 8) the line says `scope off`: the unix socket scope needs ABI 9, and
  `scripts/package-check.sh` expects `scope off` there and `scope on` from ABI 9.
- Metainfo: `appstreamcli validate --no-net` passes (one pedantic hint: the id has upper
  case letters, which Flathub accepts for reverse-DNS ids). `desktop-file-validate`
  passes. `flatpak-builder-lint` (Flathub's linter, version of 2026-12) finds nothing in the
  manifest and, in the metainfo, only the three addresses of the project site that do not
  answer yet (`whinchat.eu`, the two screenshots; the site answered 401/403 when tried):
  `scripts/flatpak-lint.sh` runs the linter and the two offline validators and lists
  exactly those as known pending findings. A lint of the finished build
  (`flatpak-builder-lint builddir|repo`) needs the 30-minute build and has not been run.
  The metainfo has the developer id, `launchable`, OARS rating, categories, keywords,
  `vcs-browser`, a release entry and the licences; the only pedantic hint left is the upper
  case in the application id, which Flathub accepts (the id is fixed).
- Arch: `makepkg` with the real checksum of the local tarball (`git archive`), `cargo fetch`
  and `--frozen` build work; the file list has `whinchat`, `whinchat-host`,
  `whinchat-decoder`, `whinchat-cli`, the desktop file, the metainfo, the icons (8 PNG sizes
  and the SVG) and `LICENSE`, `THIRD-PARTY-LICENSES.md`, `BRANDING-LICENSE`. Extracted to a
  scratch folder the binaries have no unresolved libraries (`ldd`), the GUI starts offscreen
  in the demo and writes its picture, `whinchat-host` reports the same sandbox line and
  `whinchat-cli --help` works. The package was not installed.
- Dependencies of the PKGBUILD were checked with `readelf -d`: the first draft listed
  `openssl` (not linked) and missed `sqlite` (linked dynamically); fixed. `qt6-wayland`
  is an optional dependency.

### Verified (third pass, calls: media program, Qt Multimedia)

Same machine (CachyOS, Plasma, kernel 7.x, Landlock ABI 11), 4 build jobs, state of branch
`p10/pack`. The scratch directory was on a disk.

- **Flatpak, real build**, offline from the regenerated `cargo-sources.json` (the file matched
  `Cargo.lock`; the previous one lacked the crates of calls, devices, keys and Mattermost): about 21
  minutes with the runtimes already local (4 jobs, machine loaded by other builds). Two cargo runs
  (interface and backends; media program). Installed `/app/bin`: `whinchat` 42 MB, `whinchat-host` 72 MB,
  `whinchat-media` 6.3 MB, `whinchat-decoder` 4 MB, `whinchat-plugin-host` 12 MB. Bundle 129 MB,
  installed app 430 MB. `package-check.sh --flatpak-only` passes: permissions unchanged
  (`devices=dri` only, no filesystem, no bus socket), all five programs present, the offscreen
  `--demo` start writes a correct picture (looked at), `whinchat-host` of `corp`, `talk`, `matrix`,
  `telegram` and `teamserver` reports `landlock abi 11, files on, ... seccomp Kill`, the decoder
  and the plugin host end cleanly, **`whinchat-media` applies its sandbox, writes the `Ready` frame
  (20 bytes) and ends with status 0**, `whinchat` does not contain `str0m`, and the runtime has
  `libQt6Multimedia` with the FFmpeg and GStreamer plugins. `flatpak-builder-lint builddir` finds only
  `appstream-missing-screenshots` (the known pending screenshots).
- The runs used scratch XDG folders through `--env` and `--filesystem`; `config/whinchat` and
  `data/whinchat` below `~/.var/app/eu.whinchat.Whinchat` (left over from earlier runs) were
  not changed.
- **Not verified in the Flatpak:** a real call (no account, no real microphone, speaker or camera
  was opened by design: the demo uses synthetic sources and the in-process synthetic engine), so the
  real `whinchat-media` is only proven to start and shake hands, not to carry audio; PulseAudio and
  Qt Multimedia with a real device; the camera (not granted, see the table).
- **Arch**, real `makepkg` (checksum of the local `git archive`; `check()`, the workspace tests, was skipped with
  `--nocheck`): 15 minutes; package 50 MB compressed, 157 MB installed. The file list
  has all seven programs (`whinchat`, `-host`, `-decoder`, `-media`, `-plugin-host`, `-translate`,
  `-cli`); `whinchat` has no `str0m`, `whinchat-media` has; the extracted `whinchat-media` links only
  libc, libm and libgcc and prints the same `Ready` frame. `namcap` (Arch container, all runtime
  packages installed) has no error and no missing dependency, only the usual notes about
  implicitly satisfied `glibc`, `libgcc`, `libstdc++`. `namcap PKGBUILD`: only the placeholder checksum
  and the missing Maintainer line. The `PKGBUILD` needs no new dependency for calls:
  `qt6-multimedia` was already there.
- SBOM: `scripts/make-sbom.sh` gives seven documents (`whinchat-media`: 164 components);
  `tools/test-release-scripts.sh` passes. `cargo deny check` is clean.
- **Not verified:** the GitHub workflow `flatpak.yml` (it can only run on GitHub). Debian, Ubuntu and
  Fedora builds of the new C++ (`call_devices.cpp`): no new system package is needed and the Qt
  classes used exist since Qt 6.2, but the distribution matrix has not run on this state.

### Verified (fourth pass: from the source tarball, in clean containers)

State before the first alpha. The tarball was made by `scripts/make-release-artifacts.sh --ref`
(content checked against the committed tree); both packages were built from it, not from a
checkout, each in a fresh container (podman, rootless), installed, started and removed there. Nothing
was installed on the build machine. An older build (the state before this pass) was installed first
and then updated to the new one. Every start used scratch XDG folders, no session bus, no keyring,
`QT_QPA_PLATFORM=offscreen` and `--demo`, in a container without a network (`--network none`).

- **Flatpak**, in a Fedora container with `flatpak-builder` 1.4.12 from the distribution and the
  runtimes from Flathub (KDE 6.11, BaseApp 6.11, rust-stable 25.08), the manifest's directory source
  pointed at the unpacked tarball, offline from its `cargo-sources.json`: 14 to 16 minutes per build
  with 3 jobs. `flatpak-builder-lint builddir` and `repo` find only `appstream-missing-screenshots`
  and `appstream-screenshots-not-mirrored-in-ostree` (the screenshots wait for the project site).
  Both builds exported to local repositories; the old one installed from its repository and started
  (picture looked at), then `flatpak update` to the new commit. Then `scripts/package-check.sh
  --flatpak-only --no-build` on the installed new build: permissions unchanged (`devices=dri`, no
  filesystem, no bus socket), all five programs and the four licence files (`LICENSE`,
  `THIRD-PARTY-LICENSES.md`, `THIRD-PARTY-CRATES.txt`, `BRANDING-LICENSE`) present, the `--demo`
  picture correct (looked at), `whinchat-host` of all five backends reports `landlock abi 11, files
  on, ... scope on, seccomp Kill, hardened on`, decoder, media program (Ready, 20 bytes) and plugin
  host end cleanly under their sandbox, no `str0m` in `whinchat`, Qt Multimedia and its plugins in
  the runtime; then uninstalled. Its manifest lint failed only because the checks ran from a
  read-only mount whose `.git` pointed outside the container (the lint ran clean on the host).
- **Arch**, in a fresh `archlinux` container (rust 1.100.1, Qt 6.12.1), `makepkg` as a normal user
  with the real checksum of the tarball, **with `check()`**: build 23 minutes with 3 jobs, then
  `cargo test --release --workspace`: 81 test binaries, 4029 passed, 0 failed, 75 ignored. Package
  56 MB, 154 MiB installed; the file list has the seven programs, the desktop file, the metainfo,
  the icons and the four licence files. `namcap`: no error; warnings only for the missing
  Maintainer line, the embedded QML module, `ld-linux` "unused", implicitly satisfied `glibc`,
  `libgcc`, `libstdc++`, `hicolor-icon-theme`, and "may not be needed" for `qt6-svg`, `dbus`,
  `gnome-keyring` (run-time dependencies namcap cannot see). In a second container without a
  network (runtime packages preinstalled): the old package (`pkgrel` 1) installed and started, then
  `pacman -U` of the new one (`pkgrel` 2): `pacman -Qkk` finds no altered file, `ldd` no missing
  library, the `--demo` picture is correct (looked at), a 10-second `--demo` run ends only by the
  timeout, `whinchat-host` of all five backends reports the same sandbox line as above, decoder,
  media program (Ready, 20 bytes) and plugin host end with status 0; libdbus is in `whinchat` and
  `whinchat-cli`, not in `whinchat-host`. `pacman -R` leaves no file behind. The demo writes no
  profile, so this checks the package update, not a profile migration.
- **Distribution matrix** (`scripts/ci-distro.sh container IMAGE all`, from the exported tree):
  Ubuntu 24.04 4030 tests passed (QML tests skipped by design, Qt 6.4), Fedora 4030 passed and 866
  QML tests passed; Debian 13 first failed one test whose fake decoder did not read its input (fixed,
  see the test `a_decoder_that_lies_about_a_voice_is_not_believed`), then 4030 passed and 866 QML
  tests passed (Qt 6.8.2). The only skips everywhere: the sample plugin (needs the wasm32 target)
  and two tests that cannot run as root.
- **Reproducible build** (`scripts/repro-check.sh`, two directories): five of six binaries identical,
  `whinchat` not, for the known reason (`docs/releasing.md`, "Reproducible builds").

### Findings that need a fix outside the packaging

These were found while packaging; they are not changed by the packaging commits.

1. **Release build of `whinchat-gui` fails** at the state of this pass (26a5078): in
   `crates/whinchat-gui/src/main.rs` the imports of `TalkFactory` and `MatrixFactory` are
   behind `#[cfg(debug_assertions)]`, but `profile_dir()` and `staging_resolver()` use them
   in every build (`cannot find type TalkFactory in this scope`). Fix: remove the two
   `#[cfg(debug_assertions)]` lines above those imports. Until then neither package builds
   as a real release; the checks above used a release build with
   `CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true` (the only difference to a release is that
   the in-process debug paths are compiled in; the host and decoder sandbox checks do not
   depend on it).
2. **`whinchat-decoder` is killed by seccomp (SIGSYS, status 159) in the Flatpak** when it
   ends: the kernel audit log shows `syscall=131` (`sigaltstack`), which the decoder's
   system call list (`DECODER` in `crates/whinchat-sandbox/src/syscalls.rs`) does not have
   (the host list has it). The same binary built with the host's newer Rust ends with
   status 0 on Arch; the Flatpak uses the Rust of the SDK extension (1.98), whose runtime
   calls `sigaltstack` on exit. Fix: add `libc::SYS_sigaltstack` to `DECODER` (harmless:
   it can only set the stack for the signal handler of the process itself). The check
   `decoder ... ends cleanly` in `package-check.sh` fails until then.
3. **Tray icon did not appear** in the Flatpak (KDE session, Wayland): the app printed
   `ERROR: No native Menu implementation available. Qt Labs Platform requires Qt Widgets on
   this setup.` and registered no item. Cause: `Platform.Menu` of Qt Labs Platform needs a
   platform menu from the theme or a `QApplication`; the app is a `QGuiApplication`. Fixed
   by not using Qt for the tray: the core serves the StatusNotifierItem and its dbusmenu
   itself (`crates/whinchat-gui/src/core/sni.rs`, `docs/gui-contract.md`). Checked with
   `scripts/package-check.sh --flatpak-only --keep` and then
   `flatpak run ... eu.whinchat.Whinchat --demo --delay 40000` on a running Plasma/Wayland
   session (with the session bus passed through; `package-check.sh` itself runs the app
   without one): `busctl --user get-property org.kde.StatusNotifierWatcher
   /StatusNotifierWatcher org.kde.StatusNotifierWatcher RegisteredStatusNotifierItems`
   gained `:1.N/StatusNotifierItem`; `IconName`, `ToolTip` (`Whinchat, 24 unread`), `Menu` and
   `GetLayout` of the item answered through the sandbox's bus proxy; `Event` with `clicked`
   on Quit made the app exit. Not checked: how the panel draws the icon and its menu (no
   screen access), a click with the mouse.
4. Without a release profile the binaries are large (`profile.release` has no `lto`, no
   `codegen-units = 1`, no `panic = abort` and relies on `strip` of the packager). Not a bug;
   a size option for later.

## Not done yet

- Real screenshots and URLs in the metainfo, the release source (git tag and commit)
  in the Flatpak manifest, Flathub submission. The repository URL is a placeholder in two
  files (`_repo` in the PKGBUILD, the bug tracker in the metainfo); replace it with
  `scripts/set-repository-url.sh https://.../whinchat`.
- `namcap` is not installed on the build machine; it runs in the Arch container of the
  fourth pass.
- Notifications through the portal and the launcher badge could not be tried end to end.
- No `.deb`/`.rpm`, no AppImage. CI builds the Flatpak (`flatpak.yml`, not on every push) but not
  the Arch package; it lints the Flatpak files and builds and tests the workspace on Ubuntu, Debian
  and Fedora (`docs/ci.md`).

## Rebuild recipe (about 30 minutes)

```sh
export WHINCHAT_PKG_WORK=$HOME/whinchat-pkg     # disk, about 35 GB; not a small tmpfs
git switch <branch> && git status                # the packages are built from HEAD
scripts/package-check.sh --nocheck               # both packages; needs a native flatpak-builder
# --keep leaves the Flatpak in the scratch installation; run it from there with
#   WHINCHAT_FP_HOME=$WHINCHAT_PKG_WORK/flatpak-home WHINCHAT_FP_RUN=$WHINCHAT_PKG_WORK/flatpak-run \
#   FLATPAK_USER_DIR=$WHINCHAT_PKG_WORK/flatpak-home/.local/share/flatpak \
#   $WHINCHAT_PKG_WORK/flatpak-shim/flatpak run eu.whinchat.Whinchat --demo
# Without a native flatpak-builder: build in CI (gh workflow run flatpak.yml --ref <branch>).
# only one of them:
scripts/package-check.sh --flatpak-only
scripts/package-check.sh --arch-only             # with check(): all workspace tests, +10 minutes
```

If the script says the crate sources or the crate licences are stale, run
`scripts/flatpak-cargo-sources.sh` and `scripts/third-party-crates.sh`, commit the two files and run
it again. Delete `$WHINCHAT_PKG_WORK` after.
