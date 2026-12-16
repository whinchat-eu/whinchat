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

## Build and try (no sudo, user installation)

```sh
flatpak install --user -y flathub org.flatpak.Builder
export WHINCHAT_PKG_WORK=/tmp/claude-1000/pkg      # scratch dir, default /tmp/whinchat-pkg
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
- The tray icon (StatusNotifierItem, through Qt Labs Platform) needs
  `--talk-name=org.kde.StatusNotifierWatcher`, which the manifest has. Without a tray host
  the app logs once and closes its window normally. Whether Qt's own item name
  (`org.kde.StatusNotifierItem-*`) also needs `--own-name` inside the sandbox was not
  verified (no desktop session on the build machine).
- The badge on the launcher is a `com.canonical.Unity.LauncherEntry` signal; it needs no
  permission to send, but the shell must listen for it.
- The generated tray icon (unread number) is a small PNG under `$XDG_RUNTIME_DIR/whinchat`.

## Release

Replace the `type: dir` source in the manifest by `type: git` with `url`, `tag` and
`commit`, then submit to Flathub. The repository URL is a placeholder for now.
