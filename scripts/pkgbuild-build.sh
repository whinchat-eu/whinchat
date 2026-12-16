#!/usr/bin/env bash
# Local proof of the Arch package: git archive of HEAD as the "release" tarball, its
# real checksum in a scratch copy of the PKGBUILD, a real makepkg run, file list and
# namcap. Nothing is installed. Result: $WHINCHAT_PKG_WORK/arch/*.pkg.tar.zst
set -euo pipefail
cd "$(dirname "$0")/.."

WORK=${WHINCHAT_PKG_WORK:-/tmp/whinchat-pkg}/arch
TAG=$(sed -n 's/^_tag=//p' packaging/arch/PKGBUILD)
rm -rf "$WORK"
mkdir -p "$WORK/build"
TARBALL=$WORK/whinchat-$TAG.tar.gz
git archive --prefix="whinchat-$TAG/" -o "$TARBALL" HEAD
cp packaging/arch/PKGBUILD "$WORK/build/"
scripts/pkgbuild-checksum.sh --file "$TARBALL" --pkgbuild "$WORK/build/PKGBUILD"

cd "$WORK/build"
export WHINCHAT_SOURCE_URL=file://$TARBALL
# Rustup keeps its toolchains in the real home; everything else stays in the scratch dir.
export RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
makepkg -f --cleanbuild --noconfirm "$@"
PKG=$(ls ./*.pkg.tar.zst | grep -v debug | head -1)
tar -tf "$PKG"
if command -v namcap >/dev/null; then namcap PKGBUILD "$PKG"; else echo "namcap not installed, skipped"; fi
