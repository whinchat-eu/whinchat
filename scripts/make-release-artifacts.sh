#!/usr/bin/env bash
# Builds the release artifacts of a tagged version from a clean git checkout:
#   whinchat-<version>.tar.gz   source tarball (git archive, deterministic)
#   SHA256SUMS                  checksum of the tarball
# and, only when WHINCHAT_SIGN_CMD is set, a detached signature of both files.
# It never reads or stores a key: signing is the command you give it.
#
#   scripts/make-release-artifacts.sh 0.1.0-alpha.1 [--out DIR] [--ref REF]
#
# WHINCHAT_SIGN_CMD is run with the file as its last argument and must leave
# an armoured OpenPGP detached signature <file>.asc next to it, for example
#   WHINCHAT_SIGN_CMD='gpg --armor --detach-sign --local-user FINGERPRINT'
# See docs/releasing.md. Run it from the repository root (or any folder in it).
set -euo pipefail

usage() { echo "usage: $0 VERSION [--out DIR] [--ref REF]" >&2; exit 2; }
VERSION=${1:-}; [ -n "$VERSION" ] || usage; shift
OUT=dist
REF=
while [ $# -gt 0 ]; do
    case $1 in
        --out) OUT=${2:?}; shift 2 ;;
        --ref) REF=${2:?}; shift 2 ;;
        *) usage ;;
    esac
done
# Semantic version, no leading "v": the tag is v<version>.
if ! [[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
    echo "not a version (expected 0.1.0 or 0.1.0-alpha.1): $VERSION" >&2; exit 2
fi

cd "$(git rev-parse --show-toplevel)"
if [ -n "$(git status --porcelain --untracked-files=all)" ]; then
    echo "refusing: the working tree is not clean (commit or stash first)" >&2
    git status --short >&2
    exit 1
fi
if [ -z "$REF" ]; then
    REF=v$VERSION
    if ! git rev-parse -q --verify "refs/tags/$REF^{commit}" >/dev/null; then
        echo "refusing: tag $REF does not exist (the owner creates it; use --ref for a dry run)" >&2
        exit 1
    fi
else
    echo "warning: building from $REF, not from the release tag v$VERSION" >&2
fi
git rev-parse -q --verify "$REF^{commit}" >/dev/null || { echo "unknown ref: $REF" >&2; exit 1; }

NAME=whinchat-$VERSION
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
# Deterministic: file times are the commit's, owner and group are 0 (git archive),
# modes are normalised by tar.umask, gzip gets no name and no time (-n).
pack() { git -c tar.umask=0022 archive --format=tar --prefix="$NAME/" "$REF" | gzip -n -9 > "$1"; }
pack "$OUT/$NAME.tar.gz"
pack "$OUT/.again.tar.gz"
if ! cmp -s "$OUT/$NAME.tar.gz" "$OUT/.again.tar.gz"; then
    rm -f "$OUT/.again.tar.gz"
    echo "the tarball is not reproducible on this machine (two runs differ)" >&2
    exit 1
fi
rm -f "$OUT/.again.tar.gz"
# The content is exactly the committed tree of REF below one top directory: every file, no
# other entry, nothing outside the prefix (tar -t against git ls-tree).
want=$(git ls-tree -r -t --name-only "$REF" | sed "s|^|$NAME/|" | LC_ALL=C sort)
got=$(tar -tzf "$OUT/$NAME.tar.gz" | sed 's|/$||' | grep -vx "$NAME" | LC_ALL=C sort)
if [ "$want" != "$got" ]; then
    echo "the tarball does not hold exactly the files of $REF:" >&2
    diff <(printf '%s\n' "$want") <(printf '%s\n' "$got") | head -20 >&2
    exit 1
fi
echo "tarball content matches $REF ($(printf '%s\n' "$want" | wc -l) entries)"
(cd "$OUT" && sha256sum "$NAME.tar.gz" > SHA256SUMS && sha256sum -c SHA256SUMS >/dev/null)
echo "wrote $OUT/$NAME.tar.gz and $OUT/SHA256SUMS (from $REF, reproducible)"
cat "$OUT/SHA256SUMS"

if [ -z "${WHINCHAT_SIGN_CMD:-}" ]; then
    cat <<MSG

Not signed: WHINCHAT_SIGN_CMD is not set. To sign (the owner's key, never in the repository):
  gpg --armor --detach-sign --local-user <FINGERPRINT> $OUT/$NAME.tar.gz
  gpg --armor --detach-sign --local-user <FINGERPRINT> $OUT/SHA256SUMS
or set WHINCHAT_SIGN_CMD (see the header of this script) and run it again.
MSG
    exit 0
fi
for f in "$OUT/$NAME.tar.gz" "$OUT/SHA256SUMS"; do
    rm -f "$f.asc"
    # The command is the owner's own configuration; the file is passed as one argument.
    bash -c "$WHINCHAT_SIGN_CMD \"\$1\"" _ "$f"
    if ! [ -s "$f.asc" ]; then
        echo "WHINCHAT_SIGN_CMD left no signature ($f.asc)" >&2
        exit 1
    fi
done
echo "signed: $(cd "$OUT" && ls ./*.asc 2>/dev/null | tr '\n' ' ')"
echo "now verify with the public key (docs/releasing.md) before uploading."
