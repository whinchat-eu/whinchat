# Flatpak

Application id `eu.whinchat.Whinchat`, runtime `org.kde.Platform//6.11` (Qt 6.11), Qt
WebEngine from `io.qt.qtwebengine.BaseApp//6.11`, Rust from
`org.freedesktop.Sdk.Extension.rust-stable//25.08`. Details: `docs/packaging.md`.

## Files

- `eu.whinchat.Whinchat.yml`: manifest.
- `eu.whinchat.Whinchat.metainfo.xml`: AppStream metadata (the desktop file and the
  icons come from `assets/`).
- `cargo-sources.json`: all crates from `Cargo.lock`, so the build runs offline.
  Generated, committed, never edited by hand.

## Rebuild the crate sources (after every change of `Cargo.lock`)

```sh
scripts/flatpak-cargo-sources.sh      # pinned flatpak-cargo-generator, own venv
git add packaging/flatpak/cargo-sources.json
```

The script fetches the generator at a pinned commit, checks its SHA-256 and runs
`flatpak-cargo-generator.py Cargo.lock -o packaging/flatpak/cargo-sources.json`.

## Lint (Flathub's rules)

```sh
flatpak install --user flathub org.flatpak.Builder      # once; provides flatpak-builder-lint
scripts/flatpak-lint.sh
```

Runs `flatpak-builder-lint` on the manifest and the metainfo, `appstreamcli validate --no-net`
and `desktop-file-validate`. The only findings left are the addresses of the project site
that do not answer yet (the site, two screenshots): they are listed as pending and wait for
the real screenshots and the published site (`docs/releasing.md`, section 1). Before a Flathub
submission also lint the finished build (`flatpak-builder-lint builddir <dir>` and `repo`),
and replace the `dir` source of the manifest by the release tag (`docs/releasing.md`, section 7).

## All checks in one run

`scripts/package-check.sh` builds this Flatpak and the Arch package from `HEAD` and checks
both (sources fresh, metainfo, permissions, start, sandbox of host, decoder, media program and plugin host,
no WebRTC engine in the interface binary). See
`docs/packaging.md`.

## Build and try (no sudo, user installation)

```sh
flatpak install --user -y flathub org.flatpak.Builder
export WHINCHAT_PKG_WORK=$HOME/whinchat-pkg        # scratch dir (about 25 GB), default /tmp/whinchat-pkg
scripts/flatpak-build.sh --install                 # builds HEAD (committed state)
flatpak run --env=QT_QPA_PLATFORM=offscreen eu.whinchat.Whinchat \
    --demo --screenshot "$WHINCHAT_PKG_WORK/fp.png" --delay 1500
flatpak uninstall --user -y eu.whinchat.Whinchat   # clean up
```

Runtimes and the SDK extension are installed from flathub on first use
(`--install-deps-from=flathub`). Uncommitted changes are not part of the build.

## Notifications and tray

- Desktop notifications go through the portal `org.freedesktop.portal.Notification`
  (no permission needed); `--talk-name=org.freedesktop.Notifications` stays for the
  fallback to the older interface where there is no portal.
- The tray icon is a StatusNotifierItem served by the app itself (no Qt Widgets, no Qt Labs
  Platform). It needs `--talk-name=org.kde.StatusNotifierWatcher`, which the manifest has. It
  registers with the watcher by object path, so the sandbox needs no `--own-name` for it
  (checked on Plasma/Wayland: the item appears in `RegisteredStatusNotifierItems` and its
  menu answers). Without a watcher or a host the app logs once and closes its window normally.
- The badge on the launcher is a `com.canonical.Unity.LauncherEntry` signal; it needs no
  permission to send, but the shell must listen for it.
- The unread number in the tray icon is sent as pixels over the bus; no file is written.

## Sandbox of the host and the decoder

`whinchat-host`, `whinchat-decoder`, `whinchat-media` and `whinchat-plugin-host` put Landlock and seccomp on themselves
(`docs/sandbox.md`). This sits inside the Flatpak sandbox, not instead of it: the
packaging stage measured that Landlock (ABI 11 on the test machine) and seccomp
filters stack on top of Flatpak's own, so the self-applied sandbox works in the
Flatpak and needs no helper, no user namespace and no extra permission. If a
runtime ever lacks Landlock, the host exits with status 3 and the supervisor shows
the account as failed; there is no silent fallback.

What the manifest does for them (checked in a running Flatpak, see `docs/packaging.md`):

- `whinchat-host`, `whinchat-decoder`, `whinchat-media` and `whinchat-plugin-host` are installed next to
  `/app/bin/whinchat` (`Decoder::default_exe`, `whinchat_media::client::default_exe` and the factory
  look for them beside the running binary). The host carries every backend, Mattermost included.
- Paths the profile names are read from the environment of the process: the data
  folders from `XDG_CONFIG_HOME`, `XDG_DATA_HOME`,
  `XDG_CACHE_HOME` and `XDG_STATE_HOME` (below `~/.var/app/eu.whinchat.Whinchat`),
  the runtime folder from `XDG_RUNTIME_DIR`. The CA store is `/etc/ssl` and
  `/etc/ca-certificates` (provided by the runtime).
- `--talk-name=org.freedesktop.secrets` stays, for the interface only: the hosts have no
  session bus (their sandbox allows no connection to it) and get their secrets from
  the interface over the secret broker, for their own account's keys only
  (`docs/ipc.md`, `docs/sandbox.md`).
- Attachments chosen by the user must be copied into the data folder (a portal gives
  a file the host may not read directly), or the folder is passed with `--allow-rw`.

Try it without touching your own data (scratch folders; the sandbox line must show
`landlock abi N, files on ... seccomp Kill`):

```sh
S=$WHINCHAT_PKG_WORK/xdg; mkdir -p $S/{config,data,cache,state}
flatpak run --filesystem=$S --env=XDG_CONFIG_HOME=$S/config --env=XDG_DATA_HOME=$S/data \
    --env=XDG_CACHE_HOME=$S/cache --env=XDG_STATE_HOME=$S/state \
    --command=whinchat-host eu.whinchat.Whinchat --backend matrix --list-profiles
```

## Calls: media program, Qt Multimedia, devices

- `whinchat-media` (the WebRTC engine of calls, no files and no sockets) is built in its own cargo
  run, so the interface binary does not contain the engine; the manifest fails the build if it does.
- Qt Multimedia comes with `org.kde.Platform//6.11` (library and the FFmpeg and GStreamer backend
  plugins), so the manifest builds no extra module.
- Sound: `--socket=pulseaudio`. Camera: nothing yet (`--device=all` is not granted; calls have no
  video). Screen sharing: the ScreenCast portal needs no permission. The reasons and the plan are in
  `docs/packaging.md`.
- Try the media program in the Flatpak (prints a `Ready` frame, status 0; it applies its sandbox
  first and exits with status 3 if it cannot):
  `flatpak run --command=whinchat-media eu.whinchat.Whinchat </dev/null | od -An -tx1`

## Permissions (`finish-args`), each with its reason

See the table in `docs/packaging.md`. No `--filesystem`, no `--device=all`, no
`--socket=session-bus`, no `--socket=ssh-auth`.

## Release

Replace the `type: dir` source in the manifest by `type: git` with `url`, `tag` and
`commit`, then submit to Flathub. The repository URL is a placeholder for now.
