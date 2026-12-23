#!/usr/bin/env bash
# The whole release of docs/releasing.md (sections 4 and 5) as a dry run, on a clean clone of
# a commit, with a throwaway key: tarball and SHA256SUMS, SBOM, three detached signatures,
# then the checks a user makes (signatures, sums) and a look at what the tarball holds.
# Nothing is tagged, published or signed with a real key: the key is made in a scratch
# GNUPGHOME and deleted at the end, like the scratch folder.
#
#   tools/release-dry-run.sh [REF] [--keep DIR]
#
# REF: the commit to release (default HEAD). --keep DIR: copy the artifacts to DIR.
# Needs gpg, git, python3, cargo with the crates fetched (cargo fetch --locked) and
# cargo-cyclonedx 0.5.10 in PATH (scripts/make-sbom.sh).
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
REF=HEAD KEEP=
while [ $# -gt 0 ]; do
    case $1 in
        --keep) KEEP=${2:?}; shift 2 ;;
        -*) sed -n '2,13p' "$0" >&2; exit 2 ;;
        *) REF=$1; shift ;;
    esac
done
COMMIT=$(git -C "$ROOT" rev-parse --verify "$REF^{commit}")
VERSION=$(git -C "$ROOT" show "$COMMIT:Cargo.toml" | sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p}' | head -1)
T=$(mktemp -d "${TMPDIR:-/tmp}/whinchat-reldry.XXXXXX")
export GNUPGHOME=$T/gnupg
cleanup() { gpgconf --kill all 2>/dev/null || true; rm -rf "$T"; }
trap cleanup EXIT
step() { printf '\n== %s\n' "$*"; }
fails=0
check() { local what=$1; shift; if "$@" >"$T/out" 2>&1; then echo "ok    $what"; else echo "FAIL  $what"; sed 's/^/      /' "$T/out"; fails=$((fails + 1)); fi; }

step "clean clone of $COMMIT (version $VERSION)"
git clone -q --no-hardlinks "$ROOT" "$T/clone"
git -C "$T/clone" checkout -q --detach "$COMMIT"
cd "$T/clone"

step "throwaway key in $GNUPGHOME"
mkdir -m 700 "$GNUPGHOME"
echo disable-scdaemon > "$GNUPGHOME/gpg-agent.conf"   # never touch a plugged-in smartcard
gpg --batch --quiet --pinentry-mode loopback --passphrase '' \
    --quick-generate-key "Whinchat dry run <dry-run@example.invalid>" ed25519 sign 1d
FPR=$(gpg --batch --with-colons --list-secret-keys | awk -F: '/^fpr/ {print $10; exit}')
echo "fingerprint $FPR (deleted at the end)"
gpg --batch --armor --export "$FPR" > "$T/dry-run-key.pub"

step "artifacts (docs/releasing.md, sections 4 and 5)"
DIST=$T/dist
scripts/make-release-artifacts.sh "$VERSION" --ref "$COMMIT" --out "$DIST"
scripts/make-sbom.sh "$VERSION" --out "$DIST"
for f in "$DIST/whinchat-$VERSION.tar.gz" "$DIST/whinchat-$VERSION-sbom.tar.gz" "$DIST/SHA256SUMS"; do
    gpg --batch --armor --detach-sign --local-user "$FPR" "$f"
done
ls -l "$DIST"

step "what a user checks, with a fresh keyring that has only the public key"
export GNUPGHOME=$T/gnupg-user
mkdir -m 700 "$GNUPGHOME"
echo disable-scdaemon > "$GNUPGHOME/gpg-agent.conf"   # never touch a plugged-in smartcard
gpg --batch --quiet --import "$T/dry-run-key.pub"
cd "$DIST"
check "fingerprint of the imported key" bash -c "gpg --batch --with-colons --fingerprint $FPR | grep -q '^fpr:::::::::$FPR:'"
check "signature of the tarball" gpg --batch --verify "whinchat-$VERSION.tar.gz.asc" "whinchat-$VERSION.tar.gz"
check "signature of the SBOM archive" gpg --batch --verify "whinchat-$VERSION-sbom.tar.gz.asc" "whinchat-$VERSION-sbom.tar.gz"
check "signature of SHA256SUMS" gpg --batch --verify SHA256SUMS.asc SHA256SUMS
check "sha256sum -c SHA256SUMS" sha256sum -c SHA256SUMS
check "SHA256SUMS lists both archives" bash -c "test \$(wc -l < SHA256SUMS) = 2 && grep -q ' whinchat-$VERSION.tar.gz\$' SHA256SUMS && grep -q ' whinchat-$VERSION-sbom.tar.gz\$' SHA256SUMS"
cp "whinchat-$VERSION.tar.gz" "$T/tampered.tar.gz"; printf x >> "$T/tampered.tar.gz"
check "a changed tarball fails its signature" bash -c "! gpg --batch --verify 'whinchat-$VERSION.tar.gz.asc' '$T/tampered.tar.gz'"

step "tarball content"
tar -tzf "whinchat-$VERSION.tar.gz" | sed 's|/$||' | LC_ALL=C sort > "$T/got"
git -C "$T/clone" ls-tree -r -t --name-only "$COMMIT" | sed "s|^|whinchat-$VERSION/|" | { echo "whinchat-$VERSION"; cat; } | LC_ALL=C sort > "$T/want"
check "tar -t equals the committed tree ($(wc -l < "$T/want") entries)" cmp "$T/want" "$T/got"
check "one top directory whinchat-$VERSION" bash -c "! grep -v '^whinchat-$VERSION\(/\|\$\)' '$T/got'"
check "no absolute path, no .." bash -c "! grep -E '^/|(^|/)\.\.(/|\$)' '$T/got'"
check "no symbolic link pointing outside" bash -c "! tar -tvzf 'whinchat-$VERSION.tar.gz' | grep -E '^l.* -> (/|\.\./)'"
for f in Cargo.lock LICENSE THIRD-PARTY-LICENSES.md THIRD-PARTY-CRATES.txt packaging/arch/PKGBUILD \
    packaging/flatpak/cargo-sources.json packaging/flatpak/eu.whinchat.Whinchat.yml assets/branding/LICENSE; do
    check "has $f" grep -qx "whinchat-$VERSION/$f" "$T/got"
done
check "no build output, no signature, no .env" bash -c "! grep -E '^whinchat-$VERSION/target(/|\$)|/target/(debug|release)/|\.(p12|gpg|asc)\$|(^|/)\.env\$' '$T/got'"
mkdir "$T/x" && tar -xzf "whinchat-$VERSION.tar.gz" -C "$T/x"
# Test fixtures may hold PEM frames with a dummy body ("AAAA"); a real private key has a body.
check "no private key with a real body" python3 -I -c '
import os, re, sys
pem = re.compile(rb"-----BEGIN [A-Z ]*PRIVATE KEY-----\s*([A-Za-z0-9+/=\s]+?)-----END")
bad = []
for root, _, files in os.walk(sys.argv[1]):
    for f in files:
        p = os.path.join(root, f)
        with open(p, "rb") as fh:
            for m in pem.finditer(fh.read()):
                if len(re.sub(rb"\s", b"", m.group(1))) > 64:
                    bad.append(p)
print("\n".join(bad)); sys.exit(1 if bad else 0)' "$T/x"
check "owner and group are 0 in every entry" bash -c "! tar --numeric-owner -tvzf 'whinchat-$VERSION.tar.gz' | awk '{print \$2}' | grep -v '^0/0\$'"
check "the same tarball again from the clone" bash -c "cd '$T/clone' && scripts/make-release-artifacts.sh '$VERSION' --ref '$COMMIT' --out '$T/dist2' >/dev/null 2>&1 && cmp '$T/dist2/whinchat-$VERSION.tar.gz' '$DIST/whinchat-$VERSION.tar.gz'"

if [ -n "$KEEP" ]; then
    mkdir -p "$KEEP" && cp -r "$DIST"/. "$KEEP"/ && cp "$T/dry-run-key.pub" "$KEEP"/
    echo "artifacts copied to $KEEP (signed with the deleted throwaway key)"
fi
echo
[ "$fails" = 0 ] && echo "release dry run: all checks passed" || echo "release dry run: $fails check(s) FAILED"
exit "$fails"
