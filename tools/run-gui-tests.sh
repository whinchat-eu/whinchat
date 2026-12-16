#!/bin/sh
# Runs the QML unit tests in crates/whinchat-gui/qml/tests headless with Qt 6's
# `qmltestrunner`. The tests import the real components from qml/ and get the
# `eu.whinchat.app` module (App mock, real Theme/Util) from tools/qml-preview.
# Usage: tools/run-gui-tests.sh [qmltestrunner options, e.g. -input <file>]
# Set QMLTESTRUNNER to pick a runner (a Qt 5 runner of the same name fails).
root=$(cd "$(dirname "$0")/.." && pwd)
runner=$QMLTESTRUNNER
for c in /usr/lib/qt6/bin/qmltestrunner /usr/lib64/qt6/bin/qmltestrunner qmltestrunner6 qmltestrunner; do
    [ -n "$runner" ] && break
    runner=$(command -v "$c")
done
[ -n "$runner" ] || { echo "qmltestrunner (Qt 6) not found" >&2; exit 1; }
export QT_QPA_PLATFORM=${QT_QPA_PLATFORM:-offscreen} QML_XHR_ALLOW_FILE_READ=1 QT_FORCE_STDERR_LOGGING=1
exec "$runner" -import "$root/tools/qml-preview" -input "$root/crates/whinchat-gui/qml/tests" "$@"
