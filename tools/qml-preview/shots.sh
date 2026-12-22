#!/bin/sh
# Renders the UI in many states (mock data) to PNG files in the given directory.
# ONLY=<regex> renders just the scenes whose names match.
set -eu
out=$(realpath -m "${1:?usage: shots.sh <output dir>}")
mkdir -p "$out"
root=$(cd "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d) && trap 'rm -rf "$tmp"' EXIT
sed "s#@OUT@#$out#; s#@MAIN@#file://$root/crates/whinchat-gui/qml/Main.qml#; s#@ONLY@#${ONLY:-}#" "$root/tools/qml-preview/Shots.qml" > "$tmp/tst_shots.qml"
export QML_XHR_ALLOW_FILE_READ=1 QT_FORCE_STDERR_LOGGING=1 QT_QPA_PLATFORM=${QT_QPA_PLATFORM:-offscreen}
qml6 -I "$root/tools/qml-preview" "$tmp/tst_shots.qml"
