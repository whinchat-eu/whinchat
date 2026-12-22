#!/usr/bin/env bash
# Developer entry point: build, test, check, install, hooks.
set -euo pipefail
cd "$(dirname "$0")/.."

JOBS=$(nproc)

usage() {
    cat <<USAGE
Usage: scripts/dev.sh <command>

  build    cargo build --workspace --locked
  test     cargo test --workspace --locked
  check    fmt --check, clippy -D warnings, audit, deny, gitleaks
  install  install whinchat, whinchat-host, whinchat-decoder, whinchat-media, whinchat-plugin-host, whinchat-translate (next
           to whinchat) and whinchat-cli to ~/.local/bin, the desktop entry
           to ~/.local/share/applications and the icons to ~/.local/share/icons
  hooks    enable the git hooks in .githooks
  all      build, test, install
USAGE
}

build() { cargo build --workspace --locked -j "$JOBS"; }
# In a subshell: only the tests get the scratch XDG folders (install uses the real ones).
run_tests() ( . scripts/lib/isolate.sh && cargo test --workspace --locked -j "$JOBS" )

check() {
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -j "$JOBS" -- -D warnings
    cargo audit
    cargo deny check
    gitleaks dir . --redact --no-banner
    gitleaks git . --redact --no-banner
}

install_cli() {
    cargo install --path crates/whinchat-cli --locked --root "$HOME/.local" --force -j "$JOBS"
}

install_gui() {
    cargo install --path crates/whinchat-gui --locked --root "$HOME/.local" --force -j "$JOBS"
    # The interface starts the backends as separate programs and finds them next to itself.
    cargo install --path crates/whinchat-host --locked --root "$HOME/.local" --force -j "$JOBS"
    cargo install --path crates/whinchat-decoder --locked --root "$HOME/.local" --force -j "$JOBS"
    # The WebRTC engine of calls, in a sandboxed process with no file and no socket.
    cargo install --path crates/whinchat-media --locked --root "$HOME/.local" --force -j "$JOBS"
    # Experimental plugins run in a sandboxed process of their own (off until switched on).
    cargo install --path crates/whinchat-plugin-host --locked --root "$HOME/.local" --force -j "$JOBS"
    # The sandboxed helper of the experimental local translation (off until switched on).
    cargo install --path crates/whinchat-translate --locked --root "$HOME/.local" --force -j "$JOBS"
    local apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    mkdir -p "$apps"
    # The session's PATH may not include ~/.local/bin, so the entry points at the binary.
    sed "s|^Exec=whinchat|Exec=$HOME/.local/bin/whinchat|" \
        assets/linux/eu.whinchat.Whinchat.desktop > "$apps/eu.whinchat.Whinchat.desktop"
    chmod 644 "$apps/eu.whinchat.Whinchat.desktop"
    if command -v update-desktop-database >/dev/null; then
        update-desktop-database "$apps" || true
    fi
}

install_icons() {
    local app_id=eu.whinchat.Whinchat
    local theme="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"
    local size
    for size in 16 24 32 48 64 128 256 512; do
        install -Dm644 "assets/branding/png/icon/whinchat-$size.png" \
            "$theme/${size}x${size}/apps/$app_id.png"
    done
    install -Dm644 assets/branding/svg/whinchat-icon.svg "$theme/scalable/apps/$app_id.svg"
    if command -v gtk-update-icon-cache >/dev/null; then
        gtk-update-icon-cache -q -t -f "$theme" || true
    fi
}

case "${1:-}" in
    build) build ;;
    test) run_tests ;;
    check) check ;;
    install) install_cli; install_gui; install_icons ;;
    hooks) scripts/install-hooks.sh ;;
    all) build; run_tests; install_cli; install_gui; install_icons ;;
    *) usage; [ -z "${1:-}" ] || exit 2 ;;
esac
