#!/usr/bin/env bash
# Builds the Flatpak from the committed state (git archive HEAD) into a scratch dir.
#   scripts/flatpak-build.sh [--install]
# --install  also installs the result for the current user (remove it afterwards with
#            `flatpak uninstall --user eu.whinchat.Whinchat`).
# Needs (user installation, no sudo): org.flatpak.Builder, org.kde.Sdk//6.11,
# org.kde.Platform//6.11, org.freedesktop.Sdk.Extension.rust-stable//25.08 and
# io.qt.qtwebengine.BaseApp//6.11, all from flathub.
set -euo pipefail
cd "$(dirname "$0")/.."

ID=eu.whinchat.Whinchat
WORK=${WHINCHAT_PKG_WORK:-/tmp/whinchat-pkg}/flatpak
INSTALL=()
[ "${1:-}" = "--install" ] && INSTALL=(--install)

rm -rf "$WORK/tree"
mkdir -p "$WORK/tree/src"
git archive HEAD | tar -x -C "$WORK/tree/src"
# The committed files, not the working tree: the build must be what HEAD says.
cp "$WORK/tree/src/packaging/flatpak/cargo-sources.json" "$WORK/tree/"
# The committed manifest points at ../.. (the repository); here it is the export.
sed 's|path: \.\./\.\.|path: src|' "$WORK/tree/src/packaging/flatpak/$ID.yml" > "$WORK/tree/$ID.yml"

# The Builder is a Flatpak here (org.flatpak.Builder) unless flatpak-builder is installed
# natively (the CI does that). The Flatpak needs access to the scratch dir (e.g. under /tmp).
# state-dir keeps the download and build cache between runs.
if command -v flatpak-builder >/dev/null; then
    BUILDER=(flatpak-builder)
else
    BUILDER=(flatpak run --filesystem="$WORK" org.flatpak.Builder)
fi
# Inside scripts/package-check.sh the builder, too, gets its scratch HOME and runtime dir and
# no session bus (its flatpak calls go through package-check's shim).
ISO=()
[ -z "${WHINCHAT_FP_HOME:-}" ] || ISO=(-u DBUS_SESSION_BUS_ADDRESS HOME="$WHINCHAT_FP_HOME" XDG_RUNTIME_DIR="$WHINCHAT_FP_RUN")
env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_CACHE_HOME "${ISO[@]}" \
    "${BUILDER[@]}" \
    --user "${INSTALL[@]}" --force-clean --disable-rofiles-fuse \
    --state-dir="$WORK/state" --install-deps-from=flathub \
    --jobs="${WHINCHAT_JOBS:-6}" \
    "$WORK/build" "$WORK/tree/$ID.yml"
