#!/usr/bin/env bash
# Release step for the Arch package: fills sha256sums in packaging/arch/PKGBUILD from
# the real release tarball and regenerates packaging/arch/.SRCINFO. Commit both.
#   scripts/pkgbuild-checksum.sh                  download v$_tag from the PKGBUILD's URL
#   scripts/pkgbuild-checksum.sh --file TARBALL   use a local tarball (tests)
#   scripts/pkgbuild-checksum.sh --pkgbuild FILE  work on another PKGBUILD (tests)
set -euo pipefail
cd "$(dirname "$0")/.."

PKGBUILD=packaging/arch/PKGBUILD
TARBALL=
while [ $# -gt 0 ]; do
    case $1 in
        --file) TARBALL=$2; shift 2 ;;
        --pkgbuild) PKGBUILD=$2; shift 2 ;;
        *) echo "usage: $0 [--file TARBALL] [--pkgbuild FILE]" >&2; exit 2 ;;
    esac
done
DIR=$(dirname "$PKGBUILD")

if [ -z "$TARBALL" ]; then
    # The url comes from the PKGBUILD itself, evaluated in a subshell.
    URL=$(bash -c 'source "$1"; echo "${source[0]#*::}"' _ "$PKGBUILD")
    TARBALL=$(mktemp)
    trap 'rm -f "$TARBALL"' EXIT
    curl -fsSL -o "$TARBALL" "$URL"
fi
SUM=$(sha256sum "$TARBALL" | cut -d' ' -f1)
sed -i "s|^sha256sums=.*|sha256sums=('$SUM')|" "$PKGBUILD"
(cd "$DIR" && makepkg --printsrcinfo > .SRCINFO)
echo "sha256sums=$SUM"
