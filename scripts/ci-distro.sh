#!/usr/bin/env bash
# Builds and tests the workspace on one Linux distribution. The same script runs in the
# `distros` workflow (inside a container job) and on a developer machine (podman):
#
#   scripts/ci-distro.sh deps        install the build dependencies (needs root: the container)
#   scripts/ci-distro.sh build       cargo build --workspace --locked
#   scripts/ci-distro.sh test        cargo test --workspace --locked --no-fail-fast, skips shown
#   scripts/ci-distro.sh gui-tests   QML unit tests (tools/run-gui-tests.sh)
#   scripts/ci-distro.sh all         all of the above
#   scripts/ci-distro.sh container IMAGE [STEP]   (also: podman)
#                                    run STEP (default: all) in a container of IMAGE with this
#                                    checkout mounted (rootless podman; CONTAINER_ENGINE=docker
#                                    in CI), see docs/ci.md
#
# Environment: CONTAINER_ENGINE (podman|docker, default podman), RUST_TOOLCHAIN (default:
# stable, as in ci.yml), WHINCHAT_CI_OPTIONAL (1: also install the optional development packages, PipeWire), CARGO_BUILD_JOBS,
# CARGO_TARGET_DIR, WHINCHAT_CI_CACHE (podman mode: host directory for cargo registry,
# rustup and target; default $HOME/.cache/whinchat-ci/<image>).
set -euo pipefail

RUST_TOOLCHAIN=${RUST_TOOLCHAIN:-stable}
here=$(cd "$(dirname "$0")/.." && pwd)

# ---- package lists (docs/ci.md explains each) ----
# Qt 6 base (Core, Gui, Network, DBus), Declarative (Quick, QML), SVG, Multimedia (the sound
# devices of voice messages), Tools (qmake/lrelease,
# moc comes with base), WebEngine (the sign-in window, linked by whinchat-gui). dbus for
# libdbus-sys, sqlite for libsqlite3-sys (system library, not bundled), a C and C++ compiler
# for cxx-qt and aws-lc-sys, GL/Vulkan headers for Qt's Gui link line.
deb_packages="ca-certificates curl git build-essential pkg-config libdbus-1-dev libsqlite3-dev
  qt6-base-dev qt6-base-dev-tools qt6-declarative-dev qt6-declarative-dev-tools qt6-svg-dev
  qt6-multimedia-dev qt6-webengine-dev qt6-webengine-dev-tools libgl1-mesa-dev libvulkan-dev
  dbus dbus-x11 gnome-keyring xz-utils"
# QML modules for the unit tests (qmltestrunner needs the runtime modules).
deb_gui_test_packages="qml6-module-qttest qml6-module-qtqml qml6-module-qtqml-models
  qml6-module-qtqml-workerscript qml6-module-qtquick qml6-module-qtquick-controls
  qml6-module-qtquick-dialogs qml6-module-qtquick-layouts qml6-module-qtquick-templates
  qml6-module-qtquick-window qml6-module-qtwebengine"
rpm_packages="ca-certificates curl git gcc gcc-c++ make pkgconf-pkg-config dbus-devel sqlite-devel
  qt6-qtbase-devel qt6-qtdeclarative-devel qt6-qtsvg-devel qt6-qttools-devel
  qt6-qtmultimedia-devel qt6-qtwebengine-devel mesa-libGL-devel vulkan-headers dbus-daemon dbus-x11 gnome-keyring xz"
rpm_gui_test_packages="qt6-qtdeclarative-devel"

# Optional, for the screen capture agent (PipeWire and the ScreenCast portal): installed only when
# WHINCHAT_CI_OPTIONAL=1, so the standard run does not pay for what no crate links yet.
deb_optional_packages="libpipewire-0.3-dev"
rpm_optional_packages="pipewire-devel"

os_id() { . /etc/os-release && echo "${ID}"; }

step() { echo; echo "=== $* ($(date +%T)) ==="; }

install_deps() {
    [ "$(id -u)" = 0 ] || { echo "deps needs root (run it in the container)" >&2; exit 1; }
    step "dependencies for $(. /etc/os-release && echo "$PRETTY_NAME")"
    case "$(os_id)" in
        ubuntu|debian)
            export DEBIAN_FRONTEND=noninteractive
            extra=
            # Debian 13 ships the SVG image plugin in its own package (without it every icon
            # fails to load, "Unsupported image format"); Ubuntu 24.04 has it in libqt6svg6.
            [ "$(os_id)" = debian ] && extra=qt6-svg-plugins
            apt-get update
            # shellcheck disable=SC2086
            apt-get install -y --no-install-recommends $deb_packages $deb_gui_test_packages $extra
            # shellcheck disable=SC2086
            [ "${WHINCHAT_CI_OPTIONAL:-0}" != 1 ] || apt-get install -y --no-install-recommends $deb_optional_packages
            ;;
        fedora)
            # shellcheck disable=SC2086
            dnf install -y --setopt=install_weak_deps=False $rpm_packages $rpm_gui_test_packages
            # shellcheck disable=SC2086
            [ "${WHINCHAT_CI_OPTIONAL:-0}" != 1 ] || dnf install -y --setopt=install_weak_deps=False $rpm_optional_packages
            ;;
        *) echo "unsupported distribution: $(os_id)" >&2; exit 1 ;;
    esac
    ensure_rust
}

ensure_rust() {
    export PATH="$HOME/.cargo/bin:$PATH"
    if ! command -v rustup >/dev/null; then
        step "rustup ($RUST_TOOLCHAIN)"
        # rustup-init over TLS from the official host; the distros' own cargo is too old
        # for edition 2024 and the dependencies (docs/ci.md).
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o /tmp/rustup-init.sh
        sh /tmp/rustup-init.sh -y --profile minimal --default-toolchain "$RUST_TOOLCHAIN"
    else
        rustup toolchain install "$RUST_TOOLCHAIN" --profile minimal
        rustup default "$RUST_TOOLCHAIN"
    fi
    rustc -V
    cargo -V
}

# The sandbox and keyring tests print SKIPPED when the kernel or the container does not
# allow Landlock/seccomp or no D-Bus tools exist. `cargo test` hides the output of passing
# tests, so --show-output brings it back; the skips are then listed and annotated: a skip
# is never silent (docs/ci.md).
run_tests() {
    ensure_rust
    cd "$here" || exit 1
    # Scratch XDG folders, no keyring, no session bus: test builds refuse the real profile.
    . scripts/lib/isolate.sh
    step "cargo test --workspace --locked --no-fail-fast"
    log=${TEST_LOG:-${TMPDIR:-/tmp}/whinchat-test.log}
    set +e
    cargo test --workspace --locked --no-fail-fast -- --show-output 2>&1 | tee "$log"
    status=${PIPESTATUS[0]}
    set -e
    echo
    echo "=== test summary ==="
    grep -E '^test result:' "$log" | awk '{p+=$4; f+=$6; i+=$8} END {print "passed " p ", failed " f ", ignored " i}'
    # Test binaries without the libtest harness (the keyring test) print no "test result" line.
    grep -aE '^error: test failed|^error: [0-9]+ targets? failed|^test .* FAILED$' "$log" | sed 's/^/FAILURE: /' || true
    skips=$(grep -ac 'SKIPPED' "$log" || true)
    if [ "$skips" -gt 0 ]; then
        echo "SKIPPED lines: $skips (the sandbox or an external tool is not available here):"
        grep -a 'SKIPPED' "$log" | sort | uniq -c | sort -rn | head -40
        [ -z "${GITHUB_ACTIONS:-}" ] || echo "::warning title=Skipped tests on $(os_id)::$skips test(s) skipped, see the job summary"
        if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
            {
                echo "### Skipped tests on $(. /etc/os-release && echo "$PRETTY_NAME")"
                echo '```'
                grep -a 'SKIPPED' "$log" | sort | uniq -c | sort -rn | head -40
                echo '```'
            } >> "$GITHUB_STEP_SUMMARY"
        fi
    else
        echo "no test skipped itself"
    fi
    return "$status"
}

run_build() {
    ensure_rust
    cd "$here" || exit 1
    step "cargo build --workspace --locked"
    cargo build --workspace --locked
}

# The interface needs Qt 6.5 (Qt.styleHints.colorScheme and Overlay.overlay in the QML code).
# Ubuntu 24.04 ships Qt 6.4: the program builds and the Rust tests pass there, but the QML
# tests fail by design, so they are skipped there, loudly. QML_FORCE=1 runs them anyway.
run_gui_tests() {
    cd "$here" || exit 1
    step "QML tests"
    local qmake qt
    qmake=$(command -v qmake6 || command -v qmake || true)
    qt=$("$qmake" -query QT_VERSION 2>/dev/null || true)
    echo "Qt $qt"
    if [ -n "$qt" ] && [ "${QML_FORCE:-0}" != 1 ] && [ "$(printf '%s\n6.5\n' "$qt" | sort -V | head -1)" != 6.5 ]; then
        echo "SKIPPED QML tests: Qt $qt is older than 6.5, which the interface needs (docs/ci.md)"
        [ -z "${GITHUB_ACTIONS:-}" ] || echo "::warning title=QML tests skipped on $(os_id)::Qt $qt is older than 6.5"
        [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- QML tests skipped on $(os_id): Qt $qt is older than 6.5 (the interface needs 6.5)" >> "$GITHUB_STEP_SUMMARY"
        return 0
    fi
    tools/run-gui-tests.sh
}

run_podman() {
    image=${1:?usage: $0 podman IMAGE [STEP]}; shift
    step_name=${1:-all}
    cache=${WHINCHAT_CI_CACHE:-$HOME/.cache/whinchat-ci/$(echo "$image" | tr '/:' '__')}
    mkdir -p "$cache"/{cargo,rustup,target}
    # The checkout is mounted read-write (cargo does not write to it with --locked); the
    # container's root is the invoking user. Nothing of the host profile is mounted.
    # IPC_LOCK: gnome-keyring-daemon of Fedora carries file capabilities and aborts ("error
    # dropping process capabilities") when the container's bounding set lacks it; the keyring
    # test starts one. No other capability is added.
    exec "${CONTAINER_ENGINE:-podman}" run --rm --security-opt label=disable --cap-add=IPC_LOCK --pull=missing \
        -v "$here:/src" -w /src \
        -v "$cache/cargo:/root/.cargo" -v "$cache/rustup:/root/.rustup" -v "$cache/target:/target" \
        -e CARGO_TARGET_DIR=/target -e TEST_LOG=/target/test.log -e CARGO_TERM_COLOR=never \
        -e "CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-5}" -e "RUST_TOOLCHAIN=$RUST_TOOLCHAIN" -e "WHINCHAT_CI_OPTIONAL=${WHINCHAT_CI_OPTIONAL:-0}" \
        -e CARGO_PROFILE_DEV_DEBUG=line-tables-only \
        "$image" bash -c 'set -e; scripts/ci-distro.sh deps && scripts/ci-distro.sh "$0"' "$step_name"
}

case "${1:-}" in
    deps) install_deps ;;
    build) run_build ;;
    test) run_tests ;;
    gui-tests) run_gui_tests ;;
    all) run_build; run_tests; run_gui_tests ;;
    podman|container) shift; run_podman "$@" ;;
    *) sed -n '2,18p' "$0" >&2; exit 2 ;;
esac
