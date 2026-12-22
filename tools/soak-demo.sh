#!/usr/bin/env bash
# Soak test: runs the offscreen `--demo` app for N minutes and samples its memory,
# file descriptors, threads and CPU every INTERVAL seconds into a CSV. At the end it
# flags monotonic growth (a leak candidate) and exits 1 when it finds one.
#
# Usage:  tools/soak-demo.sh [minutes] [whinchat-binary] [csv-file]
#   minutes          length of the run (default 120)
#   whinchat-binary  your OWN build (default $CARGO_TARGET_DIR/release/whinchat)
#   csv-file         result (default $SCRATCH/soak.csv)
# Environment (all optional):
#   INTERVAL=30      seconds between samples
#   SCRATCH=/tmp/claude-1000/soak   scratch folder, also the isolated XDG folders
#   WARMUP=20        percent of the samples ignored at the start (caches fill)
#   DEMO_SCALE=...   passed on as WHINCHAT_DEMO_SCALE (see docs/performance.md)
#
# Safety: the program gets its own XDG folders under SCRATCH, no session bus, no keyring,
# QT_QPA_PLATFORM=offscreen, and runs in an empty network namespace when `unshare -rn`
# works (otherwise it runs without; --demo has no network code either way). It never reads
# or writes the real profile. Only the process this script started is stopped, by its PID.
#
# Verdict. For RSS, anonymous memory (heap incl. swapped out), FDs and threads the script fits a straight line through the
# samples after the warm-up and reports the slope per hour. A series is flagged when it
# rises over the whole run by more than its limit AND most of the steps go up:
#   rss/anon: more than 5 % of the mean or 4 MiB, whichever is larger
#   fds, threads: more than 2
set -euo pipefail

minutes=${1:-120}
root=$(cd "$(dirname "$0")/.." && pwd)
bin=${2:-${CARGO_TARGET_DIR:-$root/target}/release/whinchat}
INTERVAL=${INTERVAL:-30}
SCRATCH=${SCRATCH:-/tmp/claude-1000/soak}
WARMUP=${WARMUP:-20}
csv=${3:-$SCRATCH/soak.csv}

[ -x "$bin" ] || { echo "soak-demo: $bin is not an executable (build it first)" >&2; exit 2; }
case $bin in */.local/bin/*) echo "soak-demo: never run an installed program" >&2; exit 2 ;; esac
mkdir -p "$SCRATCH/xdg"/{config,data,cache,state} "$(dirname "$csv")"
export XDG_CONFIG_HOME=$SCRATCH/xdg/config XDG_DATA_HOME=$SCRATCH/xdg/data
export XDG_CACHE_HOME=$SCRATCH/xdg/cache XDG_STATE_HOME=$SCRATCH/xdg/state
export DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent QT_QPA_PLATFORM=offscreen
export WHINCHAT_NO_KEYRING=1 QT_FORCE_STDERR_LOGGING=1
# Checks the folders above (one in the real profile, SCRATCH below ~/.cache say, is replaced).
. "$root/scripts/lib/isolate.sh"
[ -z "${DEMO_SCALE:-}" ] || export WHINCHAT_DEMO_SCALE=$DEMO_SCALE
unset WHINCHAT_LOG WHINCHAT_HOST WHINCHAT_IN_PROCESS

wrap=()
if unshare -rn true 2>/dev/null; then wrap=(unshare -rn); fi
rm -f "$SCRATCH/pid"
"${wrap[@]}" bash -c 'echo $$ >"$1"; shift; exec "$@"' _ "$SCRATCH/pid" \
    "$bin" --demo >/dev/null 2>"$SCRATCH/err" &
until [ -s "$SCRATCH/pid" ]; do sleep 0.01; done
pid=$(<"$SCRATCH/pid")
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true' EXIT

tick=$(getconf CLK_TCK)
echo "t_s,rss_kb,anon_kb,fds,threads,cpu_ms" >"$csv"
start=$SECONDS
end=$((start + minutes * 60))
while :; do
    kill -0 "$pid" 2>/dev/null || { echo "soak-demo: the program died, see $SCRATCH/err" >&2; tail -5 "$SCRATCH/err" >&2; exit 3; }
    rss=$(awk '/^Rss:/{print $2}' "/proc/$pid/smaps_rollup")
    # Anonymous memory including what the system swapped out: a busy machine pages the process
    # out and back in, which moves RSS up and down but not this number.
    anon=$(awk '/^(RssAnon|VmSwap):/{n+=$2} END{print n+0}' "/proc/$pid/status")
    fds=$(ls "/proc/$pid/fd" | wc -l)
    thr=$(ls "/proc/$pid/task" | wc -l)
    st=$(<"/proc/$pid/stat"); st=${st##*) }; set -- $st
    echo "$((SECONDS - start)),$rss,$anon,$fds,$thr,$(((${12} + ${13}) * 1000 / tick))" >>"$csv"
    ((SECONDS >= end)) && break
    sleep "$INTERVAL"
done

# Verdict, from the CSV.
awk -F, -v warm="$WARMUP" '
NR == 1 { next }
{ t[NR - 1] = $1; v["rss", NR - 1] = $2; v["anon", NR - 1] = $3; v["fds", NR - 1] = $4
  v["threads", NR - 1] = $5; cpu[NR - 1] = $6; n = NR - 1 }
function check(name, limit_abs, limit_rel,    i, a, sx, sy, sxx, sxy, m, slope, up, steps, rise, mean, lim, flag) {
    a = int(n * warm / 100) + 1
    if (n - a < 3) { printf "%-8s too few samples\n", name; return 0 }
    m = 0; sx = sy = sxx = sxy = 0; up = steps = 0
    for (i = a; i <= n; i++) {
        m++; sx += t[i]; sy += v[name, i]; sxx += t[i] * t[i]; sxy += t[i] * v[name, i]
        if (i > a) { steps++; if (v[name, i] > v[name, i - 1]) up++ }
    }
    mean = sy / m
    slope = (m * sxy - sx * sy) / (m * sxx - sx * sx)       # units per second
    rise = slope * (t[n] - t[a])
    lim = limit_abs; if (limit_rel * mean > lim) lim = limit_rel * mean
    flag = (rise > lim && up / steps > 0.6)
    printf "%-8s first %d, last %d, mean %.0f, slope %+.1f /h, rise %+.0f (limit %.0f), %.0f %% of steps up -> %s\n",
        name, v[name, a], v[name, n], mean, slope * 3600, rise, lim, 100 * up / steps, flag ? "GROWING" : "ok"
    return flag
}
END {
    printf "soak: %d samples over %d s, first %d %% ignored\n", n, t[n], warm
    bad = check("rss", 4096, 0.05) + check("anon", 4096, 0.05) + check("fds", 2, 0) + check("threads", 2, 0)
    printf "cpu: %.1f %% of one core on average (%d ms in %d s)\n", cpu[n] / 10 / t[n], cpu[n], t[n]
    exit bad > 0
}' "$csv"
