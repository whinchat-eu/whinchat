#!/usr/bin/env bash
# Replaces the placeholder repository URL (https://github.com/whinchat/whinchat) in every
# packaging file and regenerates packaging/arch/.SRCINFO. Run once when the real
# repository exists:  scripts/set-repository-url.sh https://example.org/owner/whinchat
set -euo pipefail
cd "$(dirname "$0")/.."
OLD=https://github.com/whinchat/whinchat
NEW=${1:?usage: $0 NEW_REPOSITORY_URL}
case $NEW in https://*) ;; *) echo "the URL must start with https://" >&2; exit 2 ;; esac
case $NEW in *[\|\&\\]*) echo "the URL must not contain | & or \\" >&2; exit 2 ;; esac
sed -i "s|$OLD|$NEW|g" packaging/arch/PKGBUILD packaging/flatpak/eu.whinchat.Whinchat.metainfo.xml
(cd packaging/arch && makepkg --printsrcinfo > .SRCINFO)
grep -rn "$NEW" packaging --include=PKGBUILD --include=*.xml --include=.SRCINFO
echo "still to do by hand: homepage and screenshot URLs (whinchat.eu) if they change; the git source in the Flatpak manifest at release"
