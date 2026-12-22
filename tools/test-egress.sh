#!/bin/sh
# Tests egress_check of scripts/lib/egress.sh without the internet: in a network namespace of
# its own (rootless podman's user namespace, as the integration scripts use) the check passes;
# when 1.1.1.1 and 9.9.9.9 answer there (addresses on the loopback, a local listener) it must
# fail; and on this machine's own network it refuses at once (interfaces besides lo).
# Needs podman, ip, unshare, nsenter, bash and python3.
set -eu
lib=$(cd "$(dirname "$0")/.." && pwd)/scripts/lib/egress.sh
fails=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }

if sh -c '. "$1"; egress_check whinchat-egress-test-none' _ "$lib" >/dev/null 2>&1; then
    bad "the host's own network passes the check"
else ok "the host's own network fails the check"; fi

inns() { podman unshare unshare -n sh -c 'ip link set lo up && . "$1" && shift && eval "$1"' _ "$lib" "$@"; }

if inns 'egress_check whinchat-egress-test-none' >/dev/null 2>&1; then
    ok "a namespace with only a loopback passes"
else bad "a namespace with only a loopback passes"; fi

# 1.1.1.1:443 and 9.9.9.9:53 listen in the namespace: the probe must see them and fail the check.
out=$(inns 'ip addr add 1.1.1.1/32 dev lo && ip addr add 9.9.9.9/32 dev lo
    python3 -c "
import socket, time
s = [socket.create_server((a, p)) for a, p in ((\"1.1.1.1\", 443), (\"9.9.9.9\", 53))]
time.sleep(60)" & pid=$!
    i=0; until ss -ltn | grep -q "9.9.9.9:53"; do i=$((i + 1)); [ $i -lt 100 ] || exit 2; sleep 0.1; done
    (egress_check whinchat-egress-test-none) 2>&1; r=$?; kill $pid; exit $r' 2>&1) && r=0 || r=$?
if [ "$r" = 1 ] && echo "$out" | grep -q "REACHED 1.1.1.1/443 REACHED 9.9.9.9/53"; then
    ok "a reachable 1.1.1.1:443 and 9.9.9.9:53 fail the check"
else bad "a reachable 1.1.1.1:443 and 9.9.9.9:53 fail the check (status $r): $out"; fi

echo; [ "$fails" -eq 0 ] && echo "egress.sh: all tests passed" || echo "egress.sh: $fails FAILED"
exit "$fails"
