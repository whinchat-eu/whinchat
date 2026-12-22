#!/usr/bin/env bash
# Load test of the data layer with synthetic data (10 accounts, 2,000 conversations, 500,000
# messages by default): the encrypted cache and its search index, the state and the list
# models, and the core with a scaled demo backend. Prints `PERF <name> key=value ...` lines
# and writes them to $OUT (default: $SCRATCH/perf-cache.txt). Deterministic: one seed, invented
# words only (core/synth.rs).
#
# Usage:  tools/perf-cache.sh [cache|state|core|all]       (default: all)
# Environment (all optional):
#   WHINCHAT_PERF_ACCOUNTS / _CONVERSATIONS / _MESSAGES   size of the cache test
#                                                         (default 10 / 2000 / 500000)
#   SCRATCH=/tmp/claude-1000/perf-cache   scratch folder (the cache files go here and are
#                                         deleted by the test; 500,000 messages take about 150 MB)
#   CARGO_TARGET_DIR   build folder outside /tmp (release build of the test program)
#   OUT                result file
#
# Safety: the test program gets its own XDG folders under SCRATCH, no session bus and no keyring
# (the cache uses an in-memory key store, never the real one). The real profile is not touched.
set -euo pipefail
what=${1:-all}
root=$(cd "$(dirname "$0")/.." && pwd)
SCRATCH=${SCRATCH:-/tmp/claude-1000/perf-cache}
OUT=${OUT:-$SCRATCH/perf-cache.txt}
mkdir -p "$SCRATCH"/xdg/{config,data,cache,state} "$SCRATCH/cache-files"
export XDG_CONFIG_HOME=$SCRATCH/xdg/config XDG_DATA_HOME=$SCRATCH/xdg/data
export XDG_CACHE_HOME=$SCRATCH/xdg/cache XDG_STATE_HOME=$SCRATCH/xdg/state
export DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent QT_QPA_PLATFORM=offscreen
export WHINCHAT_NO_KEYRING=1
# Checks the folders above (one in the real profile, SCRATCH below ~/.cache say, is replaced).
. "$root/scripts/lib/isolate.sh"
{
    echo "# perf-cache $what"
    echo "date: $(date -u +%FT%TZ)"
    echo "commit: $(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)"
    echo "loadavg at start: $(cat /proc/loadavg)"
} | tee "$OUT"

run() { # <test name filter> [env assignments...]
    local filter=$1; shift
    echo "# $filter" | tee -a "$OUT"
    (cd "$root" && env "$@" cargo test --release --locked -p whinchat-gui "$filter" \
        -- --ignored --nocapture --test-threads=1 --exact 2>&1) |
        grep -E '^(PERF|test |error|thread .* panicked)|panicked' | tee -a "$OUT"
}
case $what in cache | all)
    rm -rf "$SCRATCH/cache-files" && mkdir -p "$SCRATCH/cache-files"
    run core::cache::perf::perf_cache_load WHINCHAT_PERF_DIR="$SCRATCH/cache-files"
    ;;
esac
case $what in state | all) run core::tests::perf::perf_state_load ;; esac
case $what in core | all)
    run core::tests::perf::perf_core_scaled_demo WHINCHAT_DEMO_SCALE="${DEMO_SCALE:-10:200:25}"
    ;;
esac
echo "loadavg at end: $(cat /proc/loadavg)" | tee -a "$OUT"
