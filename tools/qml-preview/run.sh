#!/bin/sh
# Shows the real QML UI with mock data (no Rust core). Needs Qt 6 `qml6`.
# Usage: tools/qml-preview/run.sh   (QT_QPA_PLATFORM=offscreen for headless runs)
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
export QML_XHR_ALLOW_FILE_READ=1 QT_FORCE_STDERR_LOGGING=1
exec qml6 -I "$root/tools/qml-preview" "$root/crates/whinchat-gui/qml/Main.qml" "$@"
