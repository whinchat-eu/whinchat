#!/usr/bin/env bash
# Start-up, memory and idle CPU of the offscreen `--demo` app, plain or at scale, from your own
# build. Prints a short report; the numbers go into docs/performance.md.
#
# Usage:  tools/perf-gui.sh [whinchat-binary]
#   whinchat-binary  default $CARGO_TARGET_DIR/release/whinchat (a build of this tree)
# Environment (all optional):
#   RUNS=5            timed start-ups per scenario (after one warm-up run)
#   SETTLE=15         seconds to wait before memory and CPU are read
#   CPU_WINDOW=15     length of the idle CPU window, seconds
#   SCALES="plain 10:20:20 10:200:25"   scenarios; `plain` is the small 3-account demo,
#                     the others are WHINCHAT_DEMO_SCALE values (accounts:conversations
#                     per account:messages per conversation)
#   SCRATCH=/tmp/claude-1000/perf-gui
#
# Milestones (WHINCHAT_PERF_MARKS=1 makes the program write PERFMARK lines to stderr):
#   qml           fork until the QML is loaded
#   first-rows    fork until the conversation list model holds its first rows: the window is usable
#   all-rows      fork until the conversation list has stopped growing for 300 ms
# Safety: own XDG folders under SCRATCH, no session bus, no keyring, offscreen platform, an empty
# network namespace when `unshare -rn` works. The real profile is never touched; an installed
# program is refused. The machine's load average is printed, because it changes every number.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
bin=${1:-${CARGO_TARGET_DIR:-$root/target}/release/whinchat}
RUNS=${RUNS:-5}
SETTLE=${SETTLE:-15}
CPU_WINDOW=${CPU_WINDOW:-15}
SCALES=${SCALES:-"plain 10:20:20 10:200:25"}
SCRATCH=${SCRATCH:-/tmp/claude-1000/perf-gui}
[ -x "$bin" ] || { echo "perf-gui: $bin is not an executable" >&2; exit 2; }
case $bin in */.local/bin/*) echo "perf-gui: never run an installed program" >&2; exit 2 ;; esac
tick=$(getconf CLK_TCK)
rm -rf "$SCRATCH"; mkdir -p "$SCRATCH/xdg"/{config,data,cache,state}
trap 'kill "${pid:-0}" 2>/dev/null || true; rm -rf "$SCRATCH"' EXIT
export XDG_CONFIG_HOME=$SCRATCH/xdg/config XDG_DATA_HOME=$SCRATCH/xdg/data
export XDG_CACHE_HOME=$SCRATCH/xdg/cache XDG_STATE_HOME=$SCRATCH/xdg/state
export DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent QT_QPA_PLATFORM=offscreen
export WHINCHAT_NO_KEYRING=1 QSG_INFO=1 QT_FORCE_STDERR_LOGGING=1 WHINCHAT_PERF_MARKS=1
# Checks the folders above (one in the real profile, SCRATCH below ~/.cache say, is replaced).
. "$root/scripts/lib/isolate.sh"
unset WHINCHAT_LOG WHINCHAT_HOST WHINCHAT_IN_PROCESS WHINCHAT_DEMO_SCALE
wrap=(); if unshare -rn true 2>/dev/null; then wrap=(unshare -rn); fi
now() { echo "${EPOCHREALTIME/[.,]/}"; } # microseconds

start() { # <scale>: sets pid, t0
    local scale=$1
    : >"$SCRATCH/err"; rm -f "$SCRATCH/pid"
    [ "$scale" = plain ] || export WHINCHAT_DEMO_SCALE=$scale
    t0=$(now)
    "${wrap[@]}" bash -c 'echo $$ >"$1"; shift; exec "$@"' _ "$SCRATCH/pid" \
        "$bin" --demo >/dev/null 2>"$SCRATCH/err" &
    unset WHINCHAT_DEMO_SCALE
    until [ -s "$SCRATCH/pid" ]; do sleep 0.001; done
    pid=$(<"$SCRATCH/pid")
}
stop() { kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; }
mark_us() { # <name> [first|last]: epoch microseconds of a mark in the log, empty if none
    local pick=${2:-first}
    if [ "$pick" = first ]; then awk -v n="$1" '$1=="PERFMARK" && $2==n {print $3; exit}' "$SCRATCH/err"
    else awk -v n="$1" '$1=="PERFMARK" && $2==n {v=$3} END {if (v) print v}' "$SCRATCH/err"; fi
}
run_once() { # <scale>: prints "qml first all" in ms
    start "$1"
    local deadline=$(($(now) + 60000000)) q f a
    until [ -n "$(mark_us conversation-rows)" ]; do
        kill -0 "$pid" 2>/dev/null && (($(now) < deadline)) || { echo "the program died or hangs" >&2; stop; return 1; }
        sleep 0.002
    done
    sleep 1.5 # the list settles
    q=$(mark_us qml-loaded); f=$(mark_us conversation-rows first); a=$(mark_us conversation-rows last)
    stop
    echo "$(((q - t0) / 1000)) $(((f - t0) / 1000)) $(((a - t0) / 1000))"
}
median() { sort -n | awk '{a[NR]=$1} END {print (NR%2)?a[(NR+1)/2]:int((a[NR/2]+a[NR/2+1])/2)}'; }
sample() { # <pid>: rss pss threads fds cpu_ticks
    local p=$1 st
    st=$(<"/proc/$p/stat"); st=${st##*) }; set -- $st
    echo "$(awk '/^Rss:/{print $2}' /proc/$p/smaps_rollup) $(awk '/^Pss:/{print $2}' /proc/$p/smaps_rollup) $(ls /proc/$p/task | wc -l) $(ls /proc/$p/fd | wc -l) $((${12} + ${13}))"
}

echo "# whinchat perf-gui"
echo "date: $(date -u +%FT%TZ)"
echo "commit: $(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)"
echo "binary: $bin ($(stat -c %y "$bin" | cut -c1-19))"
echo "machine: $(nproc) cores, loadavg at start $(cut -d' ' -f1-3 /proc/loadavg)"
for scale in $SCALES; do
    echo "## scenario $scale"
    run_once "$scale" >/dev/null || true # warm-up
    out=()
    for ((i = 0; i < RUNS; i++)); do out+=("$(run_once "$scale")"); done
    for col in 1 2 3; do
        names=(x qml first-rows all-rows)
        vals=$(printf '%s\n' "${out[@]}" | awk -v c="$col" '{print $c}')
        echo "  ${names[$col]}: median $(echo "$vals" | median) ms, worst $(echo "$vals" | sort -n | tail -1) ms (n=$RUNS: $(echo $vals))"
    done
    start "$scale"
    sleep "$SETTLE"
    a=($(sample "$pid")); sleep "$CPU_WINDOW"; b=($(sample "$pid"))
    cpu_ms=$(((b[4] - a[4]) * 1000 / tick))
    echo "  after ${SETTLE}s: RSS ${a[0]} kB, PSS ${a[1]} kB, threads ${a[2]}, fds ${a[3]}"
    echo "  idle CPU: ${cpu_ms} ms in ${CPU_WINDOW} s ($((cpu_ms * 100 / CPU_WINDOW / 1000)).$((cpu_ms * 1000 / CPU_WINDOW / 100 % 10)) % of one core)"
    echo "  loadavg now: $(cut -d' ' -f1-3 /proc/loadavg)"
    stop
done
