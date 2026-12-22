#!/usr/bin/env bash
# Reproducible-build check: builds the release binaries twice from the committed state, in two
# clean directories with different paths, and compares their SHA-256 sums. The two builds
# share nothing but the cargo registry (downloaded crates) and the toolchain.
#
#   scripts/repro-check.sh [--work DIR] [--out DIR] [--keep]
#
#   --work DIR   scratch directory (default: $WHINCHAT_REPRO_WORK or ./repro-work); needs
#                about 2 x 6 GB. Not under /tmp if that is a small tmpfs.
#   --out DIR    copy the binaries of both builds to DIR/a and DIR/b (the CI uploads them on a mismatch)
#   --keep       keep the build directories (default: delete them, also on a mismatch)
#
# Fixed for both builds: `--locked`, the same SOURCE_DATE_EPOCH (commit time of HEAD), the
# same rustc and the same flags apart from the path remapping, which names the build
# directory. Exit status 0: all six binaries are identical; 1: at least one differs (a
# summary says which and where); 2: the check could not run. See docs/releasing.md for what
# is known to differ.
set -euo pipefail

WORK=${WHINCHAT_REPRO_WORK:-$PWD/repro-work}
OUT=
KEEP=0
while [ $# -gt 0 ]; do
    case $1 in
        --work) WORK=${2:?}; shift 2 ;;
        --out) OUT=${2:?}; shift 2 ;;
        --keep) KEEP=1; shift ;;
        *) sed -n '2,15p' "$0" >&2; exit 2 ;;
    esac
done
BINARIES=(whinchat whinchat-host whinchat-decoder whinchat-plugin-host whinchat-cli whinchat-media)
PACKAGES=(whinchat-gui whinchat-host whinchat-decoder whinchat-plugin-host whinchat-cli)

cd "$(git rev-parse --show-toplevel)"
ROOT=$(pwd)
if [ -n "$(git status --porcelain --untracked-files=all)" ]; then
    echo "note: the working tree is not clean; only the committed state (HEAD) is built" >&2
fi
mkdir -p "$WORK"
WORK=$(cd "$WORK" && pwd)
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct HEAD)}
export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}
export RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
rustc -Vv | sed 's/^/rustc: /' | head -3
echo "SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH"

cleanup() { [ "$KEEP" = 1 ] || rm -rf "$WORK/a" "$WORK/bbbb"; }
trap cleanup EXIT
rm -rf "$WORK/a" "$WORK/bbbb"

# Different directory names AND different lengths: a path that leaks into a binary changes
# its size or offsets, not only some bytes.
build() { # name dir
    local name=$1 dir=$2
    mkdir -p "$dir/src"
    git -C "$ROOT" archive HEAD | tar -x -C "$dir/src"
    (
        cd "$dir/src" || exit 1
        export CARGO_TARGET_DIR=$dir/target
        # Rust: the source tree, the registry and the toolchain get fixed names. C and C++
        # (cxx-qt bridge, aws-lc): the same mapping for the compilers.
        export RUSTFLAGS="--remap-path-prefix=$dir/src=/build --remap-path-prefix=$dir/target=/build/target --remap-path-prefix=$CARGO_HOME=/cargo --remap-path-prefix=$RUSTUP_HOME=/rustup"
        export CFLAGS="-ffile-prefix-map=$dir/src=/build -ffile-prefix-map=$dir/target=/build/target -ffile-prefix-map=$CARGO_HOME=/cargo"
        export CXXFLAGS=$CFLAGS
        export CARGO_INCREMENTAL=0
        local pkgs=()
        for p in "${PACKAGES[@]}"; do pkgs+=(-p "$p"); done
        echo "== build $name in $dir ($(date +%T))"
        cargo build --release --locked "${pkgs[@]}" 2>&1 | tail -3
        # The media program in its own run, as the packages do: features unify inside one run.
        cargo build --release --locked -p whinchat-media 2>&1 | tail -3
    )
}
start=$SECONDS
# A build that does not run is "could not run" (2), not "not reproducible".
build a "$WORK/a" || { echo "the first build failed" >&2; exit 2; }
build b "$WORK/bbbb" || { echo "the second build failed" >&2; exit 2; }
echo "both builds took $((SECONDS - start)) s"

status=0
first_diff=
echo
printf '%-22s %12s %12s  %s\n' binary "size a" "size b" result
for b in "${BINARIES[@]}"; do
    fa=$WORK/a/target/release/$b fb=$WORK/bbbb/target/release/$b
    if ! [ -f "$fa" ] || ! [ -f "$fb" ]; then
        printf '%-22s %12s %12s  MISSING\n' "$b" - -
        status=1; continue
    fi
    sa=$(sha256sum < "$fa" | cut -d' ' -f1) sb=$(sha256sum < "$fb" | cut -d' ' -f1)
    if [ "$sa" = "$sb" ]; then
        printf '%-22s %12d %12d  identical %s\n' "$b" "$(stat -c %s "$fa")" "$(stat -c %s "$fb")" "${sa:0:16}"
    else
        printf '%-22s %12d %12d  DIFFERENT a=%s b=%s\n' "$b" "$(stat -c %s "$fa")" "$(stat -c %s "$fb")" "${sa:0:16}" "${sb:0:16}"
        status=1
        [ -n "$first_diff" ] || first_diff=$b
    fi
done

if [ -n "$first_diff" ]; then
    fa=$WORK/a/target/release/$first_diff fb=$WORK/bbbb/target/release/$first_diff
    echo
    echo "== first differing binary: $first_diff"
    echo "differing bytes: $(LC_ALL=C cmp -l "$fa" "$fb" 2>/dev/null | wc -l) (first at offset: $(LC_ALL=C cmp "$fa" "$fb" 2>&1 | sed -n 's/.*\(byte\|char\) \([0-9]*\).*/\2/p'))"
    if command -v diffoscope >/dev/null; then
        diffoscope --text - --max-report-size 200000 "$fa" "$fb" 2>&1 | head -80 || true
    else
        # Without diffoscope: the strings that differ, and the sections whose size differs.
        echo "-- strings only in a / only in b (first 30 of each; build paths show here):"
        diff <(strings -a -n 8 "$fa" | sort -u) <(strings -a -n 8 "$fb" | sort -u) | grep '^[<>]' | head -60 || true
        if command -v readelf >/dev/null; then
            echo "-- section sizes that differ:"
            diff <(readelf -SW "$fa" | awk '/\]/ {print $2, $6}') <(readelf -SW "$fb" | awk '/\]/ {print $2, $6}') || true
        fi
    fi
fi
if [ -n "$OUT" ]; then
    mkdir -p "$OUT/a" "$OUT/b"
    for b in "${BINARIES[@]}"; do
        cp "$WORK/a/target/release/$b" "$OUT/a/" 2>/dev/null || true
        cp "$WORK/bbbb/target/release/$b" "$OUT/b/" 2>/dev/null || true
    done
    echo "binaries of both builds copied to $OUT/a and $OUT/b"
fi
echo
if [ "$status" = 0 ]; then echo "REPRODUCIBLE: all ${#BINARIES[@]} binaries are identical"
else echo "NOT REPRODUCIBLE: see above"; fi
exit "$status"
