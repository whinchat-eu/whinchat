#!/usr/bin/env bash
# Lints the Flatpak manifest and the AppStream metadata the way Flathub does, plus the
# offline validators. Needs `flatpak-builder-lint` (or the Flatpak app org.flatpak.Builder:
# `flatpak install --user flathub org.flatpak.Builder`), appstreamcli, desktop-file-validate.
#
#   scripts/flatpak-lint.sh [--warn-only]
#
# Findings that only mean "this address does not exist (yet)" are the known pending ones
# (the project site with the screenshots) and are shown but do not fail; every other
# finding fails, unless --warn-only (exit status 0, findings shown as warnings).
# Not covered: `flatpak-builder-lint builddir|repo`, which needs a finished build
# (scripts/package-check.sh does the build; see docs/packaging.md).
set -euo pipefail
cd "$(dirname "$0")/.." || exit 2
WARN_ONLY=0
[ "${1:-}" = --warn-only ] && WARN_ONLY=1
ID=eu.whinchat.Whinchat
MANIFEST=packaging/flatpak/$ID.yml
METAINFO=packaging/flatpak/$ID.metainfo.xml
DESKTOP=assets/linux/$ID.desktop
# Findings that wait for the published project site (docs/ci.md).
PENDING='url-not-reachable|screenshot-image-not-found'

if command -v flatpak-builder-lint >/dev/null; then
    lint() { flatpak-builder-lint "$@"; }
elif flatpak info org.flatpak.Builder >/dev/null 2>&1; then
    lint() { flatpak run --command=flatpak-builder-lint org.flatpak.Builder "$@"; }
else
    echo "flatpak-builder-lint not found (flatpak install --user flathub org.flatpak.Builder)" >&2
    exit 2
fi

fails=0
note() { echo "  $*"; }
check() { # name command...
    local name=$1; shift
    local out status
    status=0
    out=$("$@" 2>&1) || status=$?
    echo "== $name (exit $status)"
    [ -n "$out" ] && printf '%s\n' "$out" | sed 's/^/  /'
    # Lines like "E: id:line code ..." / "W: ...": errors always fail, warnings unless pending.
    local bad
    bad=$(printf '%s\n' "$out" | grep -E '^(E|W): ' | grep -vE "^W: [^ ]+ ($PENDING)( |$)" || true)
    if [ "$status" -ne 0 ] && [ -z "$out" ]; then bad="no output but exit status $status"; fi
    if [ "$status" -ne 0 ] && [ -n "$bad" ]; then
        fails=$((fails + 1))
        echo "  -> findings that must be fixed:"; printf '%s\n' "$bad" | sed 's/^/     /'
    elif [ "$status" -ne 0 ]; then
        note "-> only the known pending findings (project site not published yet)"
    fi
}

check "flatpak-builder-lint manifest" lint manifest "$MANIFEST"
check "flatpak-builder-lint appstream" lint appstream "$METAINFO"
check "appstreamcli validate --no-net" appstreamcli validate --no-net "$METAINFO"
check "desktop-file-validate" desktop-file-validate "$DESKTOP"

echo
if [ "$fails" -gt 0 ]; then
    echo "$fails lint step(s) with findings"
    [ "$WARN_ONLY" = 1 ] && { echo "(--warn-only: not failing)"; exit 0; }
    exit 1
fi
echo "flatpak lint: clean (known pending findings aside)"
