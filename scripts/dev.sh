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
  install  build and install whinchat-cli to ~/.local/bin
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

case "${1:-}" in
    build) build ;;
    test) run_tests ;;
    check) check ;;
    install) install_cli ;;
    hooks) scripts/install-hooks.sh ;;
    all) build; run_tests; install_cli ;;
    *) usage; [ -z "${1:-}" ] || exit 2 ;;
esac
