# Packaging

Two packages exist so far: a Flatpak and an Arch `PKGBUILD`. Both are built from the
committed state by scripts, so they can be rerun whenever the app changes. Scratch
files go to `$WHINCHAT_PKG_WORK` (default `/tmp/whinchat-pkg`).

| Task | Script |
| --- | --- |
| Crate sources for the Flatpak after a `Cargo.lock` change | `scripts/flatpak-cargo-sources.sh` |
| Build the Flatpak (optionally `--install` for the user) | `scripts/flatpak-build.sh` |
| Arch package with a local tarball, `tar -tf`, namcap | `scripts/pkgbuild-build.sh` |
| Release: checksum into `PKGBUILD`, regenerate `.SRCINFO` | `scripts/pkgbuild-checksum.sh` |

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
  nothing else. Only `whinchat-gui` is built; the CLI is not in the Flatpak.
- Cargo runs offline from `cargo-sources.json` (vendored from `Cargo.lock`).

### Permissions (`finish-args`)

| Permission | Why |
| --- | --- |
| `--socket=wayland`, `--socket=fallback-x11`, `--share=ipc` | display; X11 only when there is no Wayland |
| `--device=dri` | GPU rendering of Qt Quick |
| `--share=network` | the backends |
| `--talk-name=org.freedesktop.secrets` | Secret Service (tokens). The crate talks to it directly, so the name is needed. |
| `--talk-name=org.freedesktop.Notifications` | tested: without it the name is invisible in the sandbox. The app notifies through the portal (`org.freedesktop.portal.Notification`, reachable without any permission) and falls back to this older interface when there is no portal; keep the line for that fallback. |
| `--talk-name=org.kde.StatusNotifierWatcher` | the tray icon (StatusNotifierItem, through Qt): Qt registers its icon with the watcher. Without the name the tray is not shown and the window closes normally (no crash). Not verified in a running Flatpak (no desktop session on the build machine); if the icon does not appear, the item's own bus name `org.kde.StatusNotifierItem-*` may need `--own-name` as well. |
| `QTWEBENGINE_DISABLE_SANDBOX=1` | Chromium's own sandbox cannot nest in Flatpak; the Flatpak sandbox is the boundary. |

The secret portal (`ashpd` is in the dependency tree) needs no permission, but the
keyring crate uses the Secret Service name directly.

Not granted: any `--filesystem`, `--socket=session-bus`, `--socket=ssh-auth`. Files
chosen by the user must come through the document portal.

### The app's own sandbox inside Flatpak

Checked on the build machine inside a running Flatpak sandbox (kernel 7.x, Landlock
ABI 11): `landlock_create_ruleset` works, and a `seccomp(SECCOMP_SET_MODE_FILTER)` filter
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

- `source` is the release tarball `https://github.com/whinchat/whinchat/archive/v$_tag.tar.gz`
  (placeholder owner). `WHINCHAT_SOURCE_URL` replaces the URL for local tests.
- The committed `sha256sums=('REPLACE_AT_RELEASE')` makes a build fail until the release
  step ran: tag, then `scripts/pkgbuild-checksum.sh`; commit `PKGBUILD` and `.SRCINFO`.
- `pkgver` is `0.1.0alpha.1` for the tag `v0.1.0-alpha.1` (pacman: sorts before 0.1.0).
- `scripts/pkgbuild-build.sh` takes `git archive HEAD` as the tarball, puts its real
  checksum into a scratch copy of the `PKGBUILD`, runs `makepkg` (no `--skipinteg`, no
  `--nodeps`, no `pacman -U`), lists the package with `tar -tf` and runs `namcap` if it is
  installed. Missing build dependencies make `makepkg` stop; install them yourself.
- Cargo uses its own `CARGO_HOME` under `$srcdir`; the user's registry stays untouched.

## Verified so far (first pass)

- Flatpak builds offline (`scripts/flatpak-build.sh --install`) and the app starts in
  the sandbox: `flatpak run --env=QT_QPA_PLATFORM=offscreen --filesystem=<scratch>
  eu.whinchat.Whinchat --demo --screenshot <scratch>/fp.png --delay 1500` (the extra
  `--filesystem` on the command line only lets the sandbox write the PNG; it is not in
  the manifest). The sign-in window (Qt WebEngine) renders too.
- `appstreamcli validate --no-net` and `desktop-file-validate` pass. With network the
  validator warns that the placeholder URLs (`whinchat.eu/screenshots`, the issue tracker)
  do not exist yet.
- Arch: `makepkg` including `check()` (all workspace tests) passes with the real
  checksum of the local tarball.

## Not done yet

- Real screenshots and URLs in the metainfo, the release source (git tag and commit)
  in the Flatpak manifest, Flathub submission.
- `namcap` is not installed on the build machine; run it where available.
- The app's own Landlock/seccomp sandbox (the notes above are what that code must respect).
- Notifications (portal, older interface), the tray icon and the launcher badge are written
  but could not be tried in a desktop session; see `docs/gui-contract.md` ("Notifications").
- No `.deb`/`.rpm`, no AppImage, no CI job for the packages.
