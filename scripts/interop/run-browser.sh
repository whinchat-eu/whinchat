#!/bin/sh
# Starts and stops the headless browser of one interop test (called by the test, see
# crates/whinchat-gui/src/core/tests/e2e_calls/interop.rs):
#   run-browser.sh start element|talk <work folder>   (runs until the calls are over)
#   run-browser.sh stop <work folder>
#   run-browser.sh probe <work folder>   (the same network, a sleep instead of the browser, in the
#                                        background: scripts/lib/egress.sh looks into it)
# The settings come from scripts/interop-integration.sh: INTEROP_BROWSER_IMAGE, INTEROP_PREFIX,
# INTEROP_ELEMENT_URL, INTEROP_MATRIX_ENV, INTEROP_TALK_ENV (env files of the instances; their CAs
# are trusted inside the container only), INTEROP_TCP_PORTS and INTEROP_UDP_PORTS.
# The browser gets a network namespace of its own (pasta): its loopback reaches the host's
# loopback only on the listed ports (the web servers, coturn), so the browser binds nothing on the
# host's interfaces and its media go through the local coturn.
set -eu
CONTAINER=${CONTAINER:-podman}
HERE=$(cd "$(dirname "$0")" && pwd)
name() { echo "$INTEROP_PREFIX-browser-$(basename "$1")"; }
case $1 in
  stop) "$CONTAINER" rm -f "$(name "$2")" >/dev/null 2>&1 || true; exit 0 ;;
  start) client=$2; work=$3 ;;
  probe) client=; work=$2 ;;
  *) echo "usage: $0 start element|talk <dir> | stop <dir> | probe <dir>" >&2; exit 2 ;;
esac
net=pasta:--no-map-gw,-4
for p in $INTEROP_TCP_PORTS; do net="$net,-T,$p"; done
for p in $INTEROP_UDP_PORTS; do net="$net,-U,$p"; done
echo "[browser] network $net"
if [ -z "$client" ]; then
  exec "$CONTAINER" run -d --rm --name "$(name "$work")" --label "$INTEROP_PREFIX=1" --network "$net" \
    --userns=keep-id "$INTEROP_BROWSER_IMAGE" sleep 600
fi
set --
for f in "${INTEROP_MATRIX_ENV:-}" "${INTEROP_TALK_ENV:-}"; do
  [ -n "$f" ] || continue
  base=$(basename "$f" .env)
  ca=$(sed -n 's/^WHINCHAT_[A-Z]*_CA=//p' "$f")
  set -- "$@" -v "$f:/env/$base.env:ro" -v "$ca:/env/$base-ca.crt:ro"
done
# keep-id: the container user is the user that owns the work folder and the env files.
exec "$CONTAINER" run --rm --name "$(name "$work")" --label "$INTEROP_PREFIX=1" --network "$net" \
  --userns=keep-id --shm-size=512m -v "$HERE:/drive:ro" -v "$work:/work" "$@" \
  -e INTEROP_ELEMENT_URL="${INTEROP_ELEMENT_URL:-}" -e SE_OFFLINE=true -e SE_AVOID_STATS=true \
  "$INTEROP_BROWSER_IMAGE" sh -c '
    set -e
    db=sql:$HOME/.pki/nssdb
    mkdir -p "$HOME/.pki/nssdb"
    certutil -d "$db" -N --empty-password
    for ca in /env/*-ca.crt; do certutil -d "$db" -A -t "C,," -n "$(basename "$ca")" -i "$ca"; done
    exec python3 -I /drive/browser.py "$0"' "$client"
