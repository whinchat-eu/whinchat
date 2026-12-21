# Linux integration

Application id: `eu.whinchat.Whinchat`.

- `eu.whinchat.Whinchat.desktop`: desktop entry for the graphical client
  (`whinchat`). `scripts/dev.sh install` copies it to
  `~/.local/share/applications` with the full path of the binary.
- Icons are installed from `assets/branding` into the hicolor theme by
  `scripts/dev.sh install`:
  `~/.local/share/icons/hicolor/<size>x<size>/apps/eu.whinchat.Whinchat.png`
  (16, 24, 32, 48, 64, 128, 256, 512) and
  `~/.local/share/icons/hicolor/scalable/apps/eu.whinchat.Whinchat.svg`.
