#!/usr/bin/env bash
# Lints the Flatpak manifest and the AppStream metadata the way Flathub does, plus the
# offline validators. Needs `flatpak-builder-lint` (or the Flatpak app org.flatpak.Builder:
# `flatpak install --user flathub org.flatpak.Builder`), appstreamcli, desktop-file-validate.
#
#   scripts/flatpak-lint.sh [--warn-only] [--net]
#
# Findings that only mean "this address does not exist (yet)" are the known pending ones
# (the project site with the screenshots) and are shown but do not fail; every other
# finding fails, unless --warn-only (exit status 0, findings shown as warnings).
# Offline by default: the linter runs in a network namespace of its own (unshare -rn), so
# every address in the metainfo shows as not reachable (pending). --net lets it fetch them
# (the CI does that); without user namespaces and without --net the linter is skipped.
# Not covered: `flatpak-builder-lint builddir|repo`, which needs a finished build
# (scripts/package-check.sh does the build; see docs/packaging.md).
set -euo pipefail
cd "$(dirname "$0")/.." || exit 2
WARN_ONLY=0 NET=0
for a in "$@"; do
    case $a in
        --warn-only) WARN_ONLY=1 ;;
        --net) NET=1 ;;
        *) echo "usage: $0 [--warn-only] [--net]" >&2; exit 2 ;;
    esac
done
ID=eu.whinchat.Whinchat
MANIFEST=packaging/flatpak/$ID.yml
METAINFO=packaging/flatpak/$ID.metainfo.xml
DESKTOP=assets/linux/$ID.desktop
# Findings that wait for the published project site (docs/ci.md).
PENDING='url-not-reachable|screenshot-image-not-found'

if command -v flatpak-builder-lint >/dev/null; then
    LINT=(flatpak-builder-lint)
elif flatpak info org.flatpak.Builder >/dev/null 2>&1; then
    LINT=(flatpak run --command=flatpak-builder-lint org.flatpak.Builder)
else
    echo "flatpak-builder-lint not found (flatpak install --user flathub org.flatpak.Builder)" >&2
    exit 2
fi
OFFLINE=()
if [ "$NET" = 0 ]; then
    if unshare -rn true 2>/dev/null; then
        OFFLINE=(unshare -rn)
    else
        LINT=()
    fi
fi
lint() {
    if [ ${#LINT[@]} = 0 ]; then echo "SKIPPED: no network namespace here; run with --net to let the linter go online"; return 0; fi
    "${OFFLINE[@]}" "${LINT[@]}" "$@"
}

fails=0
note() { echo "  $*"; }
check() { # name command...
    local name=$1; shift
    local out status
    status=0
    out=$("$@" 2>&1) || status=$?
    echo "== $name (exit $status)"
    [ -n "$out" ] && printf '%s\n' "$out" | sed 's/^/  /'
    # Findings: lines like "E: id:line code ..." / "W: ..." (appstream), or the JSON object
    # {"errors": [...], "warnings": [...]} of the manifest and build lints, turned into the
    # same lines. Errors always fail, warnings unless pending. A non-zero exit status
    # without any finding (a crash, an unknown format) fails too.
    local found bad
    found=$(printf '%s\n' "$out" | python3 -I -c '
import json, sys
text = sys.stdin.read()
start = text.find("{")
try:
    doc = json.loads(text[start:]) if start >= 0 else None
except ValueError:
    doc = None
if isinstance(doc, dict):
    for kind, tag in (("errors", "E"), ("warnings", "W")):
        for f in doc.get(kind) or []:
            print("%s: json %s" % (tag, f))
for line in text.splitlines():
    if line.startswith(("E: ", "W: ")):
        print(line)
')
    bad=$(printf '%s\n' "$found" | grep -E '^(E|W): ' | grep -vE "^W: [^ ]+ ($PENDING)( |$)" || true)
    if [ "$status" -ne 0 ] && [ -z "$found" ]; then bad="exit status $status without a finding the script knows"; fi
    if [ -n "$bad" ]; then
        fails=$((fails + 1))
        echo "  -> findings that must be fixed:"; printf '%s\n' "$bad" | sed 's/^/     /'
    elif [ -n "$found" ]; then
        note "-> only the known pending findings (project site not published yet, or offline)"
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
