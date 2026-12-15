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
  install  install whinchat-cli to ~/.local/bin and the icons to ~/.local/share/icons
  hooks    enable the git hooks in .githooks
  all      build, test, install
USAGE
}

build() { cargo build --workspace --locked -j "$JOBS"; }
run_tests() { cargo test --workspace --locked -j "$JOBS"; }

check() {
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -j "$JOBS" -- -D warnings
    cargo audit
    cargo deny check
    gitleaks dir . --redact --no-banner
    gitleaks git . --redact --no-banner
}

install_cli() {
    if [ ! -d crates/whinchat-cli ]; then
        echo "crates/whinchat-cli does not exist yet; nothing to install."
        return 0
    fi
    cargo install --path crates/whinchat-cli --locked --root "$HOME/.local" --force -j "$JOBS"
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
    install) install_cli; install_icons ;;
    hooks) scripts/install-hooks.sh ;;
    all) build; run_tests; install_cli; install_icons ;;
    *) usage; [ -z "${1:-}" ] || exit 2 ;;
esac
