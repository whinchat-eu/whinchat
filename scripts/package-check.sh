#!/usr/bin/env bash
# One run that builds both packages from the committed state (HEAD) and checks them.
#   scripts/package-check.sh [--flatpak-only | --arch-only] [--keep] [--nocheck]
#     --keep      leave the Flatpak in the scratch installation (default: uninstall it at the end)
#     --nocheck   Arch: skip check() (the workspace tests; saves about 10 minutes)
#     --no-build  only run the checks on what is already built/installed (scratch dir kept)
# Needs no sudo; the Flatpak build needs a native flatpak-builder (the Builder app would run
# flatpak on the host through the session bus, outside the isolation: CI has one). The
# Flatpak goes into an installation of its own in the scratch dir (FLATPAK_USER_DIR, with
# its own runtimes from flathub), and every flatpak command runs with a scratch HOME and
# runtime dir and no session bus: the user's installation (~/.local/share/flatpak) and app
# data (~/.var/app) are never touched; the run fails if the user's installation changed.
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

# Never a scratch dir in, above or equal to the user's own Flatpak installation or ~/.var
# (symlinks resolved), checked before anything is created.
WORK_REAL=$(realpath -m "$WHINCHAT_PKG_WORK")
for p in ~/.local/share/flatpak ~/.var; do
    r=$(realpath -m "$p")
    case "${WORK_REAL%/}/" in "$r"/*) echo "WHINCHAT_PKG_WORK must not lie in $p" >&2; exit 2 ;; esac
    case "$r/" in "${WORK_REAL%/}"/*) echo "WHINCHAT_PKG_WORK must not hold $p" >&2; exit 2 ;; esac
done
# The Flatpak build needs a native flatpak-builder: the Builder app runs its flatpak commands
# on the host through the session bus (HostCommand), outside this run's isolation.
if [ "$DO_FLATPAK" = 1 ] && [ "$BUILD" = 1 ] && ! command -v flatpak-builder >/dev/null; then
    echo "the Flatpak build needs a native flatpak-builder (the Builder app would run flatpak on the host," >&2
    echo "outside the scratch installation); install flatpak-builder, or build in CI: gh workflow run flatpak.yml" >&2
    exit 1
fi
mkdir -p "$WHINCHAT_PKG_WORK"
[ -O "$WHINCHAT_PKG_WORK" ] || { echo "WHINCHAT_PKG_WORK belongs to someone else" >&2; exit 2; }
WHINCHAT_PKG_WORK=$(cd "$WHINCHAT_PKG_WORK" && pwd)

# Flatpak isolation: own installation, HOME and runtime dir and no session bus, through a
# `flatpak` shim first in PATH, so flatpak-build.sh, flatpak-lint.sh and the native flatpak-builder
# use them. Without a session bus no portal and no permission store of the user's session sees
# the scratch instances.
# The real flatpak, not the shim of an earlier or an enclosing run.
REAL_FLATPAK=$(type -aP flatpak | grep -v '/flatpak-shim/flatpak$' | head -1 || true)
if [ -n "$REAL_FLATPAK" ]; then
    REAL_USER_DIR=$(realpath -m ~/.local/share/flatpak)
    export WHINCHAT_FP_HOME=$WHINCHAT_PKG_WORK/flatpak-home WHINCHAT_FP_RUN=$WHINCHAT_PKG_WORK/flatpak-run
    # The default place under the scratch HOME: the Builder app's xdg-data/flatpak permission
    # shows exactly that folder in its sandbox; a FLATPAK_USER_DIR elsewhere would be hidden
    # there under an empty tmpfs.
    export FLATPAK_USER_DIR=$WHINCHAT_FP_HOME/.local/share/flatpak
    mkdir -p "$FLATPAK_USER_DIR" "$WHINCHAT_FP_RUN" "$WHINCHAT_PKG_WORK/flatpak-shim"
    chmod 700 "$WHINCHAT_FP_RUN"
    # No folder below the scratch dir may lead elsewhere (a symlink left from another run).
    for d in "$FLATPAK_USER_DIR" "$WHINCHAT_FP_RUN" "$WHINCHAT_PKG_WORK/flatpak-shim"; do
        [ "$(realpath -m "$d")" = "$WORK_REAL/${d#"$WHINCHAT_PKG_WORK"/}" ] \
            || { echo "$d leads outside $WHINCHAT_PKG_WORK" >&2; exit 2; }
    done
    cat > "$WHINCHAT_PKG_WORK/flatpak-shim/flatpak" <<EOF
#!/bin/sh
# shim of scripts/package-check.sh: scratch HOME, installation and runtime dir, no session bus
if [ "\$1" = run ]; then shift; set -- run --env=FLATPAK_USER_DIR="\$FLATPAK_USER_DIR" "\$@"; fi
exec env -u XDG_DATA_HOME -u XDG_CONFIG_HOME -u XDG_CACHE_HOME -u XDG_STATE_HOME -u DBUS_SESSION_BUS_ADDRESS \\
    XDG_RUNTIME_DIR="\$WHINCHAT_FP_RUN" HOME="\$WHINCHAT_FP_HOME" FLATPAK_USER_DIR="\$FLATPAK_USER_DIR" "$REAL_FLATPAK" "\$@"
EOF
    chmod 755 "$WHINCHAT_PKG_WORK/flatpak-shim/flatpak"
    export PATH=$WHINCHAT_PKG_WORK/flatpak-shim:$PATH
    # The user's own installation, named by its path (XDG_DATA_HOME may point elsewhere in an
    # isolated run): refs, remotes and a stat fingerprint of its top two levels (overrides/
    # included, no file is read; db/ and repo/tmp left out: the portals of the user's session
    # write them during ordinary desktop use, and this run reaches no portal), and the top-level
    # stat of the two app data folders a run could create (their contents are not read).
    # flatpak only runs on an existing repo: it would create one. A change made meanwhile by
    # the user's own flatpak shows up as well.
    real_state() {
        if [ -d "$REAL_USER_DIR/repo" ]; then
            env -u XDG_DATA_HOME FLATPAK_USER_DIR="$REAL_USER_DIR" "$REAL_FLATPAK" list --user --columns=ref,active 2>&1
            env -u XDG_DATA_HOME FLATPAK_USER_DIR="$REAL_USER_DIR" "$REAL_FLATPAK" remotes --user --columns=name,url,options 2>&1
        fi
        find "$REAL_USER_DIR" -maxdepth 2 -not -path "$REAL_USER_DIR/repo/objects*" -not -path "$REAL_USER_DIR/repo/tmp" \
            -not -path "$REAL_USER_DIR/db" -not -path "$REAL_USER_DIR/db/*" -printf '%p %T@ %s\n' 2>/dev/null | sort
        for a in $ID org.flatpak.Builder; do
            stat -c '%n %Y' ~/.var/app/$a 2>/dev/null || echo "~/.var/app/$a absent"
        done
    }
    real_check() {
        trap - EXIT
        step "the user's own Flatpak installation"
        REAL_AFTER=$(real_state)
        if [ "$REAL_AFTER" = "$REAL_BEFORE" ]; then
            ok "unchanged ($REAL_USER_DIR: refs, remotes, top two levels; ~/.var/app/$ID and org.flatpak.Builder: not created, removed or changed at the top)"
        else
            fail "the user's own Flatpak installation or ~/.var/app changed during the run:"
            diff <(echo "$REAL_BEFORE") <(echo "$REAL_AFTER") >&2 || true
        fi
    }
    REAL_BEFORE=$(real_state)
    # Also when the run stops early.
    trap 'st=$?; real_check; [ "$FAILED" = 0 ] || [ "$st" != 0 ] || st=1; exit "$st"' EXIT
    if [ "$DO_FLATPAK" = 1 ] && [ "$BUILD" = 1 ]; then
        flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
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
    echo "skip  flatpak-builder-lint: not installed, and no Builder app in the scratch installation yet (a run with the Flatpak installs it)"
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

[ -z "$REAL_FLATPAK" ] || real_check

echo
if [ "$FAILED" = 0 ]; then echo "package-check: all checks passed"; else echo "package-check: FAILURES above" >&2; exit 1; fi
