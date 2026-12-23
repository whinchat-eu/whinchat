#!/usr/bin/env bash
# One run that builds both packages from the committed state (HEAD) and checks them.
#   scripts/package-check.sh [--flatpak-only | --arch-only] [--keep] [--nocheck]
#     --keep      leave the Flatpak installed (default: uninstall it at the end)
#     --nocheck   Arch: skip check() (the workspace tests; saves about 10 minutes)
#     --no-build  only run the checks on what is already built/installed (scratch dir kept)
# Needs no sudo. The Flatpak goes into an installation of its own in the scratch dir
# (FLATPAK_USER_DIR, with its own runtimes from flathub), and every flatpak command runs
# with a scratch HOME: the user's installation (~/.local/share/flatpak) and app data
# (~/.var/app) are never touched; the run fails if the user's installation changed.
# The Arch package is only built and listed, never installed.
# Scratch dir: $WHINCHAT_PKG_WORK (default /tmp/whinchat-pkg; put it on a disk with
# ~35 GB free, not on a small tmpfs).
# Steps: crate sources fresh? -> metainfo and desktop file valid -> Flatpak build ->
# permissions are the minimal set -> app starts offscreen -> host and decoder sandbox in
# the Flatpak (host, decoder, media program) -> Arch build -> package has every expected file.
set -euo pipefail
cd "$(dirname "$0")/.."

ID=eu.whinchat.Whinchat
export WHINCHAT_PKG_WORK=${WHINCHAT_PKG_WORK:-/tmp/whinchat-pkg}
DO_FLATPAK=1 DO_ARCH=1 KEEP=0 NOCHECK=() BUILD=1
for a in "$@"; do
    case $a in
        --flatpak-only) DO_ARCH=0 ;;
        --arch-only) DO_FLATPAK=0 ;;
        --keep) KEEP=1 ;;
        --nocheck) NOCHECK=(--nocheck) ;;
        --no-build) BUILD=0 ;;
        *) echo "usage: $0 [--flatpak-only|--arch-only] [--keep] [--nocheck] [--no-build]" >&2; exit 2 ;;
    esac
done
ok() { printf 'OK    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*" >&2; FAILED=1; }
FAILED=0
step() { printf '\n== %s\n' "$*"; }
clean_env() { env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_CACHE_HOME -u DBUS_SESSION_BUS_ADDRESS "$@"; }

mkdir -p "$WHINCHAT_PKG_WORK"
WHINCHAT_PKG_WORK=$(cd "$WHINCHAT_PKG_WORK" && pwd)

# Flatpak isolation: own installation, own HOME, through a `flatpak` shim first in PATH, so
# flatpak-build.sh, flatpak-lint.sh and the Builder app (its inner flatpak too) use them.
# The real flatpak, not the shim of an earlier or an enclosing run.
REAL_FLATPAK=$(type -aP flatpak | grep -v '/flatpak-shim/flatpak$' | head -1 || true)
if [ -n "$REAL_FLATPAK" ]; then
    REAL_USER_DIR=$(realpath -m ~)/.local/share/flatpak
    export WHINCHAT_FP_HOME=$WHINCHAT_PKG_WORK/flatpak-home
    # The default place under the scratch HOME: the Builder app's xdg-data/flatpak permission
    # shows exactly that folder in its sandbox; a FLATPAK_USER_DIR elsewhere would be hidden
    # there under an empty tmpfs.
    export FLATPAK_USER_DIR=$WHINCHAT_FP_HOME/.local/share/flatpak
    case $(realpath -m "$FLATPAK_USER_DIR")/ in
        "$REAL_USER_DIR"/*|"$(realpath -m ~)"/.var/*)
            echo "WHINCHAT_PKG_WORK must not lie in the user's own Flatpak installation or ~/.var" >&2; exit 2 ;;
    esac
    mkdir -p "$FLATPAK_USER_DIR" "$WHINCHAT_PKG_WORK/flatpak-shim"
    cat > "$WHINCHAT_PKG_WORK/flatpak-shim/flatpak" <<EOF
#!/bin/sh
# shim of scripts/package-check.sh: scratch HOME, scratch installation, also inside the sandbox
if [ "\$1" = run ]; then shift; set -- run --env=FLATPAK_USER_DIR="\$FLATPAK_USER_DIR" "\$@"; fi
exec env -u XDG_DATA_HOME -u XDG_CONFIG_HOME -u XDG_CACHE_HOME -u XDG_STATE_HOME \\
    HOME="\$WHINCHAT_FP_HOME" FLATPAK_USER_DIR="\$FLATPAK_USER_DIR" "$REAL_FLATPAK" "\$@"
EOF
    chmod 755 "$WHINCHAT_PKG_WORK/flatpak-shim/flatpak"
    export PATH=$WHINCHAT_PKG_WORK/flatpak-shim:$PATH
    # What the user's own installation holds now (named explicitly: XDG_DATA_HOME may point
    # elsewhere in an isolated run); compared again at the end.
    real_list() {
        env -u XDG_DATA_HOME FLATPAK_USER_DIR="$REAL_USER_DIR" "$REAL_FLATPAK" list --user --columns=ref,active 2>&1
        env -u XDG_DATA_HOME FLATPAK_USER_DIR="$REAL_USER_DIR" "$REAL_FLATPAK" remotes --user 2>&1
    }
    real_var() { [ -e ~/.var/app/$ID ] && echo "~/.var/app/$ID present" || echo "~/.var/app/$ID absent"; }
    REAL_BEFORE=$(real_list; real_var)
    flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    if [ "$DO_FLATPAK" = 1 ] && ! command -v flatpak-builder >/dev/null; then
        flatpak info --user org.flatpak.Builder >/dev/null 2>&1 \
            || flatpak install --user -y --noninteractive flathub org.flatpak.Builder
        # Before any build: the Builder app must see this installation, not an empty tmpfs and
        # not the user's: a marker file and the same list inside its sandbox as outside.
        touch "$FLATPAK_USER_DIR/.whinchat-package-check"
        inside=$(flatpak run --command=sh org.flatpak.Builder -c \
            'test -e "$FLATPAK_USER_DIR/.whinchat-package-check" && echo marker && flatpak --user list --columns=ref' 2>&1 || true)
        if [ "$(head -1 <<<"$inside")" != marker ] \
            || [ "$(tail -n +2 <<<"$inside" | sort)" != "$(flatpak --user list --columns=ref | sort)" ]; then
            printf 'the Builder app does not see the scratch installation; no Flatpak build:\n%s\n' "$inside" >&2
            exit 1
        fi
        echo "the Builder app sees the scratch installation ($FLATPAK_USER_DIR)"
    fi
fi
if [ "$BUILD" = 1 ]; then
    step "crate sources and crate licences are current"
    # Offline checks of the committed files; the builds use HEAD, so a stale file is a failure.
    if [ "$DO_FLATPAK" = 1 ]; then
        scripts/flatpak-cargo-sources.sh --check && ok "cargo-sources.json matches Cargo.lock" \
            || fail "cargo-sources.json is stale: run scripts/flatpak-cargo-sources.sh, commit it and rerun"
    fi
    cargo fetch --locked --quiet && scripts/third-party-crates.sh --check && ok "THIRD-PARTY-CRATES.txt matches Cargo.lock" \
        || fail "THIRD-PARTY-CRATES.txt is stale: run scripts/third-party-crates.sh, commit it and rerun"
fi

step "metainfo and desktop file"
appstreamcli validate --no-net packaging/flatpak/$ID.metainfo.xml && ok "appstreamcli validate --no-net" || fail "appstreamcli"
if command -v desktop-file-validate >/dev/null; then
    desktop-file-validate assets/linux/$ID.desktop && ok "desktop-file-validate" || fail "desktop-file-validate"
fi
if command -v flatpak-builder-lint >/dev/null || flatpak info org.flatpak.Builder >/dev/null 2>&1; then
    scripts/flatpak-lint.sh && ok "flatpak-builder-lint (manifest, appstream)" || fail "flatpak-builder-lint"
else
    echo "skip  flatpak-builder-lint is not installed (flatpak install --user flathub org.flatpak.Builder)"
fi

if [ "$DO_FLATPAK" = 1 ]; then
    step "Flatpak build"
    start=$SECONDS
    [ "$BUILD" = 1 ] && scripts/flatpak-build.sh --install
    echo "build time: $((SECONDS - start)) s"

    step "Flatpak permissions"
    perms=$(flatpak info --user --show-permissions $ID)
    echo "$perms"
    # Nothing wider than docs/packaging.md lists: no files, no all devices, no bus or agent sockets.
    # (The KDE runtime itself adds xdg-config/kdeglobals:ro for the theme; that one is fine.)
    if sed 's|xdg-config/kdeglobals:ro;\?||' <<<"$perms" | grep -E '^filesystems=.|^devices=.*all|^sockets=.*(session-bus|system-bus|ssh-auth|pcsc|cups|gpg-agent)|^features=.*(devel|multiarch)' >&2; then
        fail "permissions wider than the documented set"
    else
        ok "no filesystem, no device=all, no bus sockets"
    fi

    step "Flatpak: files installed"
    files=$(flatpak run --command=sh $ID -c 'ls /app/bin; ls /app/share/applications /app/share/metainfo /app/share/licenses/'$ID)
    for f in whinchat whinchat-host whinchat-decoder whinchat-media whinchat-plugin-host $ID.desktop $ID.metainfo.xml LICENSE THIRD-PARTY-LICENSES.md THIRD-PARTY-CRATES.txt BRANDING-LICENSE; do
        grep -qx "$f" <<<"$files" && ok "has $f" || fail "missing $f in the Flatpak"
    done

    # The sandbox checks use scratch XDG folders inside the app, never ~/.var/app data.
    SCRATCH=$WHINCHAT_PKG_WORK/fp-xdg
    rm -rf "$SCRATCH"; mkdir -p "$SCRATCH"/{config,data,cache,state}
    FPRUN=(clean_env flatpak run --filesystem="$SCRATCH"
        --env=XDG_CONFIG_HOME="$SCRATCH/config" --env=XDG_DATA_HOME="$SCRATCH/data"
        --env=XDG_CACHE_HOME="$SCRATCH/cache" --env=XDG_STATE_HOME="$SCRATCH/state")

    step "Flatpak: app starts offscreen (demo)"
    rm -f "$SCRATCH/fp.png"
    if "${FPRUN[@]}" --env=QT_QPA_PLATFORM=offscreen $ID --demo --screenshot "$SCRATCH/fp.png" --delay 1500 \
        && [ -s "$SCRATCH/fp.png" ]; then
        ok "screenshot $(stat -c %s "$SCRATCH/fp.png") bytes"
    else
        fail "the GUI did not start in the Flatpak"
    fi

    step "Flatpak: process isolation (Landlock and seccomp of host and decoder)"
    for b in corp talk matrix telegram teamserver; do
        status=0
        out=$("${FPRUN[@]}" --command=whinchat-host $ID --backend "$b" --list-profiles 2>&1) || status=$?
        # The unix socket scope needs Landlock ABI 9; an older kernel (GitHub's runners have
        # ABI 8) must report it off, never on.
        abi=$(sed -n 's/.*landlock abi \([0-9]*\),.*/\1/p' <<<"$out" | head -1)
        scope=on
        [ "${abi:-0}" -ge 9 ] || scope=off
        [ "$status" = 0 ] && grep -q "landlock abi [0-9]*, files on.*scope $scope, seccomp Kill" <<<"$out" \
            && ok "host $b: $out" || fail "host $b sandbox (expected scope $scope): $out"
    done
    # The decoder with an empty input: reports ready and ends with status 0 (a seccomp
    # kill would show as status 159).
    if "${FPRUN[@]}" --command=whinchat-decoder $ID </dev/null >"$SCRATCH/decoder.out"; then
        ok "decoder starts under its sandbox and ends cleanly"
    else
        fail "decoder status $? (159 = killed by seccomp)"
    fi

    # The media program of calls: sandbox applied, then the Ready event on standard output
    # (status 0 on an empty input; 3 = no sandbox, 159 = killed by seccomp).
    if "${FPRUN[@]}" --command=whinchat-media $ID </dev/null >"$SCRATCH/media.out" && [ -s "$SCRATCH/media.out" ]; then
        ok "media program starts under its sandbox, sends Ready and ends cleanly ($(stat -c %s "$SCRATCH/media.out") bytes)"
    else
        fail "media program: status $? or no Ready event (3 = sandbox refused, 159 = killed by seccomp)"
    fi
    # The WebRTC engine lives in the media program only, not in the interface process.
    if flatpak run --command=sh $ID -c 'grep -aq str0m /app/bin/whinchat'; then
        fail "the WebRTC engine (str0m) is linked into the interface binary"
    else
        ok "no WebRTC engine in the interface binary"
    fi
    # Qt Multimedia must be loadable in the sandbox (the runtime carries it and its backends).
    if flatpak run --command=sh $ID -c 'ls /usr/lib/*/libQt6Multimedia.so.6 /usr/lib/plugins/multimedia/*.so' >/dev/null; then
        ok "Qt Multimedia and its backend plugins are in the runtime"
    else
        fail "Qt Multimedia or its backend plugin is missing in the runtime"
    fi

    # The plugin host the same way: ready, then a clean end on an empty input.
    if "${FPRUN[@]}" --command=whinchat-plugin-host $ID </dev/null >"$SCRATCH/plugin-host.out"; then
        ok "plugin host starts under its sandbox and ends cleanly"
    else
        fail "plugin host status $? (159 = killed by seccomp)"
    fi

    if [ "$KEEP" = 0 ]; then
        flatpak uninstall --user -y $ID >/dev/null && ok "Flatpak uninstalled"
    fi
fi

if [ "$DO_ARCH" = 1 ]; then
    step "Arch package"
    start=$SECONDS
    if [ "$BUILD" = 1 ]; then
        scripts/pkgbuild-build.sh "${NOCHECK[@]}" >"$WHINCHAT_PKG_WORK/arch-build.log" 2>&1 \
            || { tail -30 "$WHINCHAT_PKG_WORK/arch-build.log" >&2; fail "makepkg failed"; }
    fi
    echo "build time: $((SECONDS - start)) s (log: $WHINCHAT_PKG_WORK/arch-build.log)"
    PKG=$(ls "$WHINCHAT_PKG_WORK"/arch/build/*.pkg.tar.zst 2>/dev/null | grep -v debug | head -1 || true)
    if [ -n "$PKG" ]; then
        list=$(pacman -Qlp "$PKG")
        for f in usr/bin/whinchat usr/bin/whinchat-host usr/bin/whinchat-decoder usr/bin/whinchat-media usr/bin/whinchat-plugin-host \
            usr/bin/whinchat-translate usr/bin/whinchat-cli \
            usr/share/applications/$ID.desktop usr/share/metainfo/$ID.metainfo.xml \
            usr/share/icons/hicolor/scalable/apps/$ID.svg usr/share/icons/hicolor/256x256/apps/$ID.png \
            usr/share/licenses/whinchat/LICENSE usr/share/licenses/whinchat/THIRD-PARTY-LICENSES.md \
            usr/share/licenses/whinchat/THIRD-PARTY-CRATES.txt usr/share/licenses/whinchat/BRANDING-LICENSE; do
            grep -q " /$f\$" <<<"$list" && ok "has /$f" || fail "missing /$f in the package"
        done
        # The engine belongs to the media program only (never linked into the interface). Files, not
        # pipes: `grep -q` ends early and the pipeline's status would hide a hit (pipefail).
        for bin in whinchat whinchat-media; do
            bsdtar -xOf "$PKG" usr/bin/$bin > "$WHINCHAT_PKG_WORK/arch-$bin.bin"
        done
        if grep -aq str0m "$WHINCHAT_PKG_WORK/arch-whinchat.bin"; then
            fail "the WebRTC engine (str0m) is linked into usr/bin/whinchat"
        else
            ok "no WebRTC engine in usr/bin/whinchat"
        fi
        if grep -aq str0m "$WHINCHAT_PKG_WORK/arch-whinchat-media.bin"; then
            ok "the engine is in usr/bin/whinchat-media"
        else
            fail "usr/bin/whinchat-media has no WebRTC engine (built without the webrtc feature?)"
        fi
        rm -f "$WHINCHAT_PKG_WORK"/arch-whinchat*.bin
        LC_ALL=C pacman -Qip "$PKG" | grep -E '^(Name|Version|Installed Size|Depends On)'
        ls -l "$PKG" | awk '{print "package size: " $5 " bytes"}'
        if command -v namcap >/dev/null; then namcap "$PKG" || true; else echo "namcap not installed, skipped"; fi
    fi
fi

if [ -n "$REAL_FLATPAK" ]; then
    step "the user's own Flatpak installation"
    REAL_AFTER=$(real_list; real_var)
    if [ "$REAL_AFTER" = "$REAL_BEFORE" ]; then
        ok "unchanged (flatpak list and remotes of $REAL_USER_DIR, ~/.var/app/$ID not created or removed)"
    else
        fail "the user's own Flatpak installation or ~/.var/app changed during the run:"
        diff <(echo "$REAL_BEFORE") <(echo "$REAL_AFTER") >&2 || true
    fi
fi

echo
if [ "$FAILED" = 0 ]; then echo "package-check: all checks passed"; else echo "package-check: FAILURES above" >&2; exit 1; fi
