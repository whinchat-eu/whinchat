#!/usr/bin/env bash
# Checks that the repository is ready for the release of one version.
#   scripts/check-release-ready.sh [--version X.Y.Z[-pre]] [--release] [--warn-only]
# Default version: the workspace version. Prints ok / WARN / ERROR lines and exits 1 on
# any ERROR, unless --warn-only (every ERROR is shown as WARN and the exit status is 0; this
# is what CI runs, so the list stays visible without blocking). --release also turns the
# known placeholders (repository URL, screenshot URLs, checksum) into ERRORs.
set -euo pipefail
cd "$(dirname "$0")/.." || exit 2

VERSION= WARN_ONLY=0 RELEASE=0
while [ $# -gt 0 ]; do
    case $1 in
        --version) VERSION=${2:?}; shift 2 ;;
        --warn-only) WARN_ONLY=1; shift ;;
        --release) RELEASE=1; shift ;;
        *) echo "usage: $0 [--version X.Y.Z[-pre]] [--release] [--warn-only]" >&2; exit 2 ;;
    esac
done
errors=0 warnings=0
ok() { echo "ok     $*"; }
warn() { echo "WARN   $*"; warnings=$((warnings + 1)); }
err() {
    if [ "$WARN_ONLY" = 1 ]; then echo "WARN   $*"; warnings=$((warnings + 1))
    else echo "ERROR  $*"; errors=$((errors + 1)); fi
}

# ---- versions ----
meta=$(cargo metadata --locked --no-deps --format-version 1 2>/dev/null) || meta=
if [ -z "$meta" ]; then
    err "cargo metadata --locked failed (Cargo.lock out of date or manifest broken)"
else
    versions=$(printf '%s' "$meta" | python3 -I -c '
import json, sys
m = json.load(sys.stdin)
ids = set(m["workspace_members"])
print("\n".join(sorted({p["version"] for p in m["packages"] if p["id"] in ids})))')
    [ -n "$VERSION" ] || VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p}' Cargo.toml | head -1)
    if [ "$(printf '%s\n' "$versions" | wc -l)" = 1 ] && [ "$versions" = "$VERSION" ]; then
        ok "all workspace crates are at $VERSION"
    else
        err "workspace crate versions: $(echo $versions) (expected only $VERSION)"
    fi
fi
[ -n "$VERSION" ] || { echo "no version" >&2; exit 2; }
case $VERSION in *[!0-9A-Za-z.-]*|"") echo "bad version $VERSION" >&2; exit 2 ;; esac
if cargo metadata --locked --format-version 1 >/dev/null 2>&1; then ok "Cargo.lock is up to date (cargo metadata --locked)"
else err "cargo metadata --locked failed with dependencies (Cargo.lock out of date, or no registry access)"; fi

# ---- changelog ----
CL=${WHINCHAT_CHANGELOG:-CHANGELOG.md} # another file only for tools/test-release-scripts.sh
if grep -qE "^## \[$(printf '%s' "$VERSION" | sed 's/[.]/\\./g')\]" "$CL"; then ok "CHANGELOG.md has a section for $VERSION"
else err "CHANGELOG.md has no '## [$VERSION]' section"; fi
# Entries still under [Unreleased] are not in the notes of this release (docs/releasing.md, 2.2).
pending=$(awk '/^## \[Unreleased\]/ {u = 1; next} /^## \[/ {u = 0} u && /^- /' "$CL" | wc -l)
if [ "$pending" -gt 0 ]; then
    msg="CHANGELOG.md has $pending entries under [Unreleased]: move them into the section of $VERSION"
    [ "$RELEASE" = 1 ] && err "$msg" || warn "$msg"
else ok "CHANGELOG.md [Unreleased] is empty"; fi
dups=$(awk -v v="## [$VERSION]" 'index($0, v) == 1 {s = 1; next} /^## \[/ {s = 0} s && /^### /' "$CL" | sort | uniq -d | paste -sd ' ')
[ -z "$dups" ] && ok "the section of $VERSION has each heading once" || warn "the section of $VERSION repeats the headings: $dups"

# ---- AppStream ----
MI=packaging/flatpak/eu.whinchat.Whinchat.metainfo.xml
rel=$(grep -E "<release [^>]*version=\"$(printf '%s' "$VERSION" | sed 's/[.]/\\./g')\"" "$MI" || true)
if [ -z "$rel" ]; then err "$MI has no <release> for $VERSION"
else
    date=$(printf '%s' "$rel" | sed -n 's/.*date="\([^"]*\)".*/\1/p')
    if [[ $date =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] && [ "$(date -d "$date" +%F 2>/dev/null)" = "$date" ]; then
        ok "metainfo release $VERSION dated $date"
        [[ $date > $(date +%F) ]] && warn "metainfo release date $date is in the future (the owner sets it on release day)"
    else err "metainfo release date is not a valid YYYY-MM-DD date: '$date'"; fi
fi
# The changelog keeps a visible placeholder (YYYY-MM-DD) until the owner sets the date of the tag.
cldate=$(grep -E "^## \[$(printf '%s' "$VERSION" | sed 's/[.]/\\./g')\]" "$CL" | head -1 | sed -n 's/^## \[[^]]*\] - \(.*\)$/\1/p' || true)
if [[ $cldate =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] && [ "$(date -d "$cldate" +%F 2>/dev/null)" = "$cldate" ]; then
    if [ "$cldate" = "${date:-}" ]; then ok "CHANGELOG.md dates $VERSION $cldate, like the metainfo"
    else msg="CHANGELOG.md dates $VERSION $cldate, the metainfo '${date:-}': set both to the day of the tag"
        [ "$RELEASE" = 1 ] && err "$msg" || warn "$msg"; fi
else
    msg="CHANGELOG.md has no real date for $VERSION ('$cldate'): set it to the day of the tag"
    [ "$RELEASE" = 1 ] && err "$msg" || warn "$msg"
fi
if command -v appstreamcli >/dev/null; then
    if appstreamcli validate --no-net "$MI" >/dev/null 2>&1; then ok "appstreamcli validate --no-net"
    else err "appstreamcli validate --no-net fails on $MI"; fi
else warn "appstreamcli not installed: metainfo not validated"; fi

# ---- Arch package ----
PKG=packaging/arch/PKGBUILD
want_pkgver=${VERSION//-/}
got_tag=$(bash -c 'source "$1" >/dev/null 2>&1; echo "$_tag"' _ "$PKG")
got_pkgver=$(bash -c 'source "$1" >/dev/null 2>&1; echo "$pkgver"' _ "$PKG")
[ "$got_tag" = "$VERSION" ] && ok "PKGBUILD _tag is $VERSION" || err "PKGBUILD _tag is '$got_tag', expected $VERSION"
[ "$got_pkgver" = "$want_pkgver" ] && ok "PKGBUILD pkgver is $want_pkgver" || err "PKGBUILD pkgver is '$got_pkgver', expected $want_pkgver"
if grep -q "^sha256sums=('REPLACE_AT_RELEASE')" "$PKG"; then
    [ "$RELEASE" = 1 ] && err "PKGBUILD checksum is still REPLACE_AT_RELEASE" || warn "PKGBUILD checksum is still REPLACE_AT_RELEASE (scripts/pkgbuild-checksum.sh after the upload)"
else ok "PKGBUILD has a checksum"; fi
if [ -f packaging/arch/.SRCINFO ]; then
    grep -q "pkgver = $want_pkgver\$" packaging/arch/.SRCINFO && ok ".SRCINFO pkgver matches" || err ".SRCINFO pkgver is not $want_pkgver (regenerate: makepkg --printsrcinfo)"
else err "packaging/arch/.SRCINFO is missing"; fi

# ---- Flatpak ----
FP=packaging/flatpak/eu.whinchat.Whinchat.yml
if grep -qE "^[[:space:]]*tag: v?$(printf '%s' "$VERSION" | sed 's/[.]/\\./g')\$" "$FP"; then ok "Flatpak manifest source is the tag v$VERSION"
else
    msg="Flatpak manifest does not use a git source with tag v$VERSION (a dir source is for local builds only)"
    [ "$RELEASE" = 1 ] && err "$msg" || warn "$msg"
fi
if [ ! -s packaging/flatpak/cargo-sources.json ]; then err "packaging/flatpak/cargo-sources.json missing"
elif out=$(scripts/flatpak-cargo-sources.sh --check 2>&1); then ok "$out"
else err "$(printf '%s\n' "$out" | tail -1)"; fi

# ---- placeholders ----
# Known ones are WARN (ERROR with --release); anything else that looks unfinished is an ERROR.
scope=(packaging README.md CHANGELOG.md assets/linux)
known='REPLACE_AT_RELEASE|github\.com/whinchat/whinchat|whinchat\.eu/screenshots'
k=$(git grep -nIE "$known" -- "${scope[@]}" ':!packaging/arch/.SRCINFO' 2>/dev/null || true)
if [ -n "$k" ]; then
    n=$(printf '%s\n' "$k" | wc -l)
    if [ "$RELEASE" = 1 ]; then err "$n known placeholders left:"; else warn "$n known placeholders left (owner: scripts/set-repository-url.sh, real screenshots, checksum):"; fi
    printf '%s\n' "$k" | cut -c1-150 | sed 's/^/         /'
else ok "no known placeholder left"; fi
u=$(git grep -nIE 'TODO|FIXME|PLACEHOLDER|example\.org/owner' -- "${scope[@]}" 2>/dev/null || true)
if [ -n "$u" ]; then err "unfinished markers:"; printf '%s\n' "$u" | cut -c1-150 | sed 's/^/         /'; else ok "no TODO/FIXME/PLACEHOLDER in the release files"; fi
if grep -q 'UPDATE_REPO: &str = "' crates/whinchat-gui/src/core/update.rs; then
    r=$(sed -n 's/.*UPDATE_REPO: &str = "\(.*\)";/\1/p' crates/whinchat-gui/src/core/update.rs)
    warn "update check asks the releases of '$r' (UPDATE_REPO in crates/whinchat-gui/src/core/update.rs): set the public slug on release"
fi

# ---- licences and supply chain ----
for f in LICENSE THIRD-PARTY-LICENSES.md THIRD-PARTY-CRATES.txt assets/branding/LICENSE; do
    [ -s "$f" ] && ok "$f present" || err "$f missing or empty"
done
status=0
out=$(scripts/third-party-crates.sh --check 2>&1) || status=$?
case $status in
    0) ok "$out" ;;
    2) msg="THIRD-PARTY-CRATES.txt not checked: $out"
       [ "$RELEASE" = 1 ] && err "$msg" || warn "$msg" ;;
    *) err "$out" ;;
esac
[ -f packaging/release-signing-key.pub ] && ok "packaging/release-signing-key.pub present" || err "packaging/release-signing-key.pub missing"
if [ -f packaging/release-signing-key.pub ] && ! grep -qvE '^[[:space:]]*(#|$)' packaging/release-signing-key.pub; then
    msg="packaging/release-signing-key.pub is still the placeholder (the owner adds the public key)"
    [ "$RELEASE" = 1 ] && err "$msg" || warn "$msg"
elif [ -f packaging/release-signing-key.pub ] && command -v gpg >/dev/null; then
    fpr=$(gpg --batch --show-keys --with-colons packaging/release-signing-key.pub 2>/dev/null | awk -F: '/^fpr/{print $10; exit}') || fpr=
    if [ -n "$fpr" ] && grep -q "$fpr" SECURITY.md && grep -q "$fpr" README.md && grep -q "$fpr" docs/releasing.md; then
        ok "the fingerprint of the signing key ($fpr) is in SECURITY.md, README.md and docs/releasing.md"
    else
        err "the fingerprint of packaging/release-signing-key.pub (${fpr:-unreadable}) is not in SECURITY.md, README.md and docs/releasing.md"
    fi
fi
[ -x scripts/make-sbom.sh ] && ok "scripts/make-sbom.sh present (SBOM, attach it to the release)" || warn "scripts/make-sbom.sh is missing: no CycloneDX SBOM can be made for the release"
[ -f .github/workflows/release-artifacts.yml ] && ok "release-artifacts workflow present" || warn ".github/workflows/release-artifacts.yml is missing (tarball and SBOM as a workflow artifact)"
[ -f deny.toml ] && ok "deny.toml present" || err "deny.toml missing"
grep -q "cargo-deny-action" .github/workflows/ci.yml 2>/dev/null && grep -q "cargo audit" .github/workflows/ci.yml && ok "CI runs cargo deny and cargo audit" || err "CI does not run cargo deny and cargo audit"

echo
echo "release readiness for $VERSION: $errors error(s), $warnings warning(s)"
[ "$errors" -eq 0 ]
