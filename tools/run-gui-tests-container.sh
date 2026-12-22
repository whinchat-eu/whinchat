#!/bin/sh
# Runs tools/run-gui-tests.sh in a throw-away container that mirrors the CI's gui-tests job
# (Ubuntu 26.04, Qt 6.10 from apt), so QML faults of the older Qt show up before a push.
# Usage: tools/run-gui-tests-container.sh [qmltestrunner options]
# Needs podman (or CONTAINER=docker). The first run builds the image (apt packages only);
# the repository is mounted read-only, the container has no network at test time.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
# podman keeps the user's image store; the XDG folders of this script are scratch.
export ISOLATE_PODMAN=1
. "$root/scripts/lib/isolate.sh"
engine=${CONTAINER:-podman}
image=whinchat-gui-tests:ubuntu-26.04
base=${GUI_TESTS_BASE_IMAGE:-docker.io/library/ubuntu:26.04}
if ! "$engine" image exists "$image" 2>/dev/null; then
    ctx=$(mktemp -d)
    trap 'rm -rf "$ctx"; isolate_cleanup' EXIT
    # Keep the package list in step with the gui-tests job in .github/workflows/ci.yml.
    cat > "$ctx/Containerfile" <<EOC
FROM $base
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \\
    qt6-declarative-dev-tools qml6-module-qttest qml6-module-qtquick qml6-module-qtquick-controls \\
    qml6-module-qtquick-dialogs qml6-module-qtquick-layouts qml6-module-qtquick-templates \\
    qml6-module-qtquick-window && rm -rf /var/lib/apt/lists/*
EOC
    "$engine" build -t "$image" "$ctx"
fi
"$engine" run --rm --network none -v "$root:/src:ro" -w /src "$image" tools/run-gui-tests.sh "$@"
