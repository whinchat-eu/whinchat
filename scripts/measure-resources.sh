#!/usr/bin/env bash
# Measures start-up time, memory (RSS, PSS), threads and idle CPU of the release
# build. Repeatable; prints a report on stdout (see docs/performance.md).
#
# Usage:  scripts/measure-resources.sh [release-dir]
#   release-dir  folder with whinchat, whinchat-host, whinchat-decoder and
#                whinchat-plugin-host (default: $CARGO_TARGET_DIR/release,
#                else ./target/release). Build them first:
#                cargo build --release --locked -p whinchat-gui -p whinchat-host \
#                  -p whinchat-decoder -p whinchat-plugin-host -p whinchat-cli
# Environment (all optional):
#   RUNS=10       timed start-ups per scenario (after one warm-up run)
#   IDLE=10       seconds to settle, and again the length of the GUI CPU window
#   MEM_RUNS=3    repetitions of the memory/CPU scenarios
#   SCRATCH=/tmp/claude-1000/measure/run   scratch folder (deleted at the end)
#
# Safety: every program runs with its own XDG folders under SCRATCH, no session
# bus (DBUS_SESSION_BUS_ADDRESS points nowhere), no keyring (WHINCHAT_NO_KEYRING)
# and QT_QPA_PLATFORM=offscreen. The real profile is never read or written.
# The GUI and the helper processes run in an empty network namespace
# (`unshare -rn`: no interface but a down loopback), so nothing can reach a
# network even by mistake. The script stops if that namespace is unavailable.
#
# Scenarios
#   demo  `whinchat --demo`: three demo accounts, all in the GUI process; no
#         child process (demo previews are not decoded, nothing is hosted).
#   real  `whinchat --settings <scratch>/gui.json`: process mode without any
#         account. The GUI starts no host, because there is no account to host.
#   kids  the helper processes of process mode, started by hand and left idle:
#         one whinchat-host per backend (no sign-in), whinchat-decoder and
#         whinchat-plugin-host (sandbox on, nothing to decode or to run).
# Start-up milestones (no production hook exists, so both are indirect):
#   exposed     time from fork until Qt's scene graph reports "Loading backend"
#               (QSG_INFO=1): the window exists and renders its first frame.
#   screenshot  time from fork until the process has drawn the window into a
#               PNG and exited (`--screenshot --delay 0`). The hook waits a fixed
#               0+400+300+800+200 ms = 1700 ms and the exit adds the shutdown, so
#               the script also prints the value minus 1700 ms.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
rel=${1:-${CARGO_TARGET_DIR:-$root/target}/release}
RUNS=${RUNS:-10}
IDLE=${IDLE:-10}
MEM_RUNS=${MEM_RUNS:-3}
SCRATCH=${SCRATCH:-/tmp/claude-1000/measure/run}

for exe in whinchat whinchat-host whinchat-decoder whinchat-plugin-host; do
    [ -x "$rel/$exe" ] || { echo "missing $rel/$exe (build the release first)" >&2; exit 1; }
done
unshare -rn true 2>/dev/null || { echo "no network namespace (unshare -rn): refusing to run" >&2; exit 1; }
command -v python3 >/dev/null || { echo "python3 is needed for the helper processes" >&2; exit 1; }
tick=$(getconf CLK_TCK)

rm -rf "$SCRATCH"; mkdir -p "$SCRATCH"
trap 'pkill -P $$ 2>/dev/null || true; rm -rf "$SCRATCH"' EXIT
export XDG_CONFIG_HOME=$SCRATCH/xdg/config XDG_DATA_HOME=$SCRATCH/xdg/data
export XDG_CACHE_HOME=$SCRATCH/xdg/cache XDG_STATE_HOME=$SCRATCH/xdg/state
export DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent QT_QPA_PLATFORM=offscreen
export WHINCHAT_NO_KEYRING=1 QSG_INFO=1 QT_FORCE_STDERR_LOGGING=1
# Checks the folders above (one in the real profile, SCRATCH below ~/.cache say, is replaced).
. "$root/scripts/lib/isolate.sh"
unset WHINCHAT_LOG WHINCHAT_HOST WHINCHAT_IN_PROCESS

now() { echo "${EPOCHREALTIME/[.,]/}"; } # microseconds

# gui <demo|real> [extra args]: starts the GUI in the empty namespace, stderr to
# $SCRATCH/err, pid in $pid (the shell inside `exec`s the GUI, so it is the GUI).
gui() {
    local mode=$1; shift
    local args=(--demo)
    [ "$mode" = real ] && args=(--settings "$SCRATCH/gui.json")
    : >"$SCRATCH/err"; rm -f "$SCRATCH/pid"
    unshare -rn bash -c 'echo $$ >"$1"; shift; exec "$@"' _ "$SCRATCH/pid" \
        "$rel/whinchat" "${args[@]}" "$@" >/dev/null 2>"$SCRATCH/err" &
    until [ -s "$SCRATCH/pid" ]; do sleep 0.001; done
    pid=$(<"$SCRATCH/pid")
}
stop() { kill "$pid" 2>/dev/null || true; wait 2>/dev/null || true; }

# exposed_ms <mode>: one run to the first-frame milestone.
exposed_ms() {
    local t0 t1
    t0=$(now); gui "$1"
    until grep -q 'Loading backend' "$SCRATCH/err" 2>/dev/null; do
        kill -0 "$pid" 2>/dev/null && (($(now) - t0 < 30000000)) || { echo "gui died or hangs" >&2; stop; return 1; }
        sleep 0.002
    done
    t1=$(now); stop
    echo $(((t1 - t0) / 1000))
}
shot_ms() {
    local t0 t1
    t0=$(now); gui "$1" --screenshot "$SCRATCH/shot.png" --delay 0
    while kill -0 "$pid" 2>/dev/null; do
        (($(now) - t0 < 30000000)) || { echo "screenshot hangs" >&2; stop; return 1; }
        sleep 0.002
    done
    t1=$(now); wait 2>/dev/null || true
    [ -s "$SCRATCH/shot.png" ] || { echo "no screenshot" >&2; return 1; }
    rm -f "$SCRATCH/shot.png"
    echo $(((t1 - t0) / 1000))
}
stats() { # median and worst of the numbers on stdin (ms)
    sort -n | awk '{a[NR]=$1} END {m=(NR%2)?a[(NR+1)/2]:(a[NR/2]+a[NR/2+1])/2;
        printf "median %d ms, worst %d ms, best %d ms, n=%d\n", m, a[NR], a[1], NR}'
}
timing() { # <label> <fn> <mode> [offset to subtract, printed as a second line]
    local label=$1 fn=$2 mode=$3 off=${4:-} out=() i
    "$fn" "$mode" >/dev/null # warm-up
    for ((i = 0; i < RUNS; i++)); do out+=("$("$fn" "$mode")"); done
    echo "$label: $(printf '%s\n' "${out[@]}" | stats)"
    echo "  runs (ms): ${out[*]}"
    [ -z "$off" ] || echo "$label minus fixed $off ms: $(printf '%s\n' "${out[@]}" | awk -v o="$off" '{print $1-o}' | stats)"
}

# sample <pid>: RSS kB, PSS kB, threads, cpu ticks (utime+stime).
sample() {
    local p=$1 rss pss thr st
    rss=$(awk '/^Rss:/{print $2}' "/proc/$p/smaps_rollup")
    pss=$(awk '/^Pss:/{print $2}' "/proc/$p/smaps_rollup")
    thr=$(ls "/proc/$p/task" | wc -l)
    st=$(<"/proc/$p/stat"); st=${st##*) }; set -- $st
    echo "$rss $pss $thr $((${12} + ${13}))"
}
memrun() { # <mode>: settle, then a CPU window
    local mode=$1 t0 a b
    t0=$(now); gui "$mode"
    until grep -q 'Loading backend' "$SCRATCH/err" 2>/dev/null; do
        kill -0 "$pid" 2>/dev/null && (($(now) - t0 < 30000000)) || { echo "gui died or hangs" >&2; stop; return 1; }
        sleep 0.01
    done
    sleep "$IDLE"
    a=($(sample "$pid")); sleep "$IDLE"; b=($(sample "$pid"))
    local cpu_ms=$(((b[3] - a[3]) * 1000 / tick))
    echo "  gui: RSS ${b[0]} kB, PSS ${b[1]} kB, threads ${b[2]}, cpu ${cpu_ms} ms in ${IDLE} s ($((cpu_ms / IDLE / 10)) % of one core)"
    stop
}

echo "# whinchat resource measurement"
echo "date: $(date -u +%FT%TZ)"
echo "commit: $(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)"
echo "cpu: $(awk -F': ' '/model name/{print $2; exit}' /proc/cpuinfo), $(nproc) threads"
echo "mem: $(awk '/MemTotal/{print int($2/1024)}' /proc/meminfo) MiB, load average at start: $(cut -d' ' -f1-3 /proc/loadavg)"
echo "kernel: $(uname -sr)"
echo "qt: $(pacman -Q qt6-declarative 2>/dev/null || echo unknown)"
echo "runs: $RUNS (+1 warm-up), idle: ${IDLE} s, memory repetitions: $MEM_RUNS"
echo

# a settings file for the real scenario: defaults, no account.
echo '{}' >"$SCRATCH/gui.json"; chmod 600 "$SCRATCH/gui.json"

echo "## start-up"
for m in demo real; do
    timing "$m exposed   " exposed_ms "$m"
    timing "$m screenshot" shot_ms "$m" 1700
done
echo "load average at end of start-up: $(cut -d' ' -f1-3 /proc/loadavg)"

echo
echo "## memory, threads, idle CPU of the GUI (after ${IDLE} s settle)"
for m in demo real; do
    echo "$m:"
    for ((i = 0; i < MEM_RUNS; i++)); do memrun "$m"; done
done

echo
echo "## helper processes, idle (2 s settle, 5 s CPU window)"
cat >"$SCRATCH/kids.py" <<'EOF'
import os, socket, subprocess, sys, time

# A host that gets no hello gives up after 10 s: settle 2 s, then a 5 s CPU window.
rel, idle, tick = sys.argv[1], 5, os.sysconf("SC_CLK_TCK")
kids = []
for b in ("corp", "talk", "matrix", "telegram"):
    a, c = socket.socketpair()
    p = subprocess.Popen([f"{rel}/whinchat-host", "--backend", b, "--profile", "syn-1",
                          "--fd", str(c.fileno())], pass_fds=[c.fileno()],
                         stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    c.close()
    kids.append((f"host {b}", p, a))
for n in ("whinchat-decoder", "whinchat-plugin-host"):
    p = subprocess.Popen([f"{rel}/{n}"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                         stderr=subprocess.DEVNULL)
    kids.append((n, p, None))


def sample(p):
    f = {l.split(":")[0]: int(l.split()[1]) for l in open(f"/proc/{p.pid}/smaps_rollup")
         if l.startswith(("Rss:", "Pss:"))}
    st = open(f"/proc/{p.pid}/stat").read().rsplit(") ", 1)[1].split()
    return f["Rss"], f["Pss"], len(os.listdir(f"/proc/{p.pid}/task")), int(st[11]) + int(st[12])


time.sleep(2)
a = {n: sample(p) for n, p, _ in kids if p.poll() is None}
time.sleep(idle)
tot = 0
for n, p, _ in kids:
    if p.poll() is not None:
        print(f"  {n}: exited with {p.returncode} (not measurable)")
        continue
    b = sample(p)
    cpu = (b[3] - a[n][3]) * 1000 // tick
    tot += b[1]
    print(f"  {n}: RSS {b[0]} kB, PSS {b[1]} kB, threads {b[2]}, cpu {cpu} ms in {idle} s")
    p.kill()
print(f"  sum of PSS: {tot} kB")
EOF
unshare -rn python3 -I "$SCRATCH/kids.py" "$rel"
