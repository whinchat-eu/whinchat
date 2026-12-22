#!/bin/sh
# Runs the end-to-end call tests: two instances of the program's core (each with its own profile
# folder, its own sandboxed `whinchat-media` process and synthetic devices) call each other
# through a throw-away local Synapse and a local coturn.
#   sh scripts/call-integration.sh [extra test arguments, e.g. --nocapture]
#   CALL_FILTER=<test name part> sh scripts/call-integration.sh   (one test)
#   CALL_PREFIX=<name> sh scripts/call-integration.sh   (container names of their own, for runs side by side)
#   CALL_TALK=1 sh scripts/call-integration.sh   (also the Talk call: Nextcloud and the Talk
#                                                  app from the app store, a few minutes more)
#   CALL_CAPTURE=1 sh scripts/call-integration.sh   (one packet capture per test on the loopback
#       of the run's network namespace, a summary of what went where; the "hide my IP address"
#       tests fail when one packet of theirs went anywhere but the TURN server. Needs the image
#       docker.io/nicolaka/netshoot (CAPTURE_IMAGE) for tcpdump.)
#   CALL_INTEROP=1 ...   also Element Web and a headless browser for the interop tests (see
#                        scripts/interop-integration.sh, which sets it)
#   CALL_HPB=1 sh scripts/call-integration.sh    (also the Talk group calls through a local
#                                                  signaling server, Janus and coturn:
#                                                  scripts/hpb-instance.sh; without CALL_TALK
#                                                  the one-to-one Talk call goes through it too)
# Starts coturn (UDP, TCP and TLS with a certificate of a throw-away authority) and Synapse (both
# on 127.0.0.1, random ports, a random shared secret per run), runs the ignored tests
# `core::tests::e2e_calls`, and removes everything again, also when a test fails or the script is
# interrupted. Needs podman (or CONTAINER=docker), the images docker.io/coturn/coturn and
# docker.io/matrixdotorg/synapse, curl, jq and openssl. No device is opened (synthetic
# microphone and speaker), no real service is contacted: the containers and the tests run in a
# network namespace whose only interface is the loopback (scripts/lib/egress.sh; rootless podman
# only). Images, the browser image and the Talk app are fetched before, with network.
# Not part of the blocking CI. See docs/calls.md, "End-to-end tests".
set -eu

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
CONTAINER=${CONTAINER:-podman}

# Scratch XDG folders, no keyring, no session bus; podman keeps its image store.
export ISOLATE_PODMAN=1
. "$SCRIPT_DIR/lib/isolate.sh"
. "$SCRIPT_DIR/lib/egress.sh"
# The run's namespace has only a loopback, so every packet in it belongs to this run and tcpdump
# may capture it there.
CAPTURE_IMAGE=${CAPTURE_IMAGE:-docker.io/nicolaka/netshoot}
COTURN_IMAGE=${COTURN_IMAGE:-docker.io/coturn/coturn}
STATE_DIR=${CALL_STATE_DIR:-${CARGO_TARGET_DIR:-$REPO_DIR/target}/call-instance}
# CALL_PREFIX: container names of parallel runs must differ.
PREFIX=${CALL_PREFIX:-whinchat-call-test}
NAME=$PREFIX-turn-$$

die() { echo "error: $*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "missing tool: $1"; }
need "$CONTAINER"; need openssl; need curl; need jq

# A port that nothing listens on (TCP and UDP), picked at random.
free_port() {
  _i=0
  while [ "$_i" -lt 50 ]; do
    _p=$(( $(od -An -N2 -tu2 /dev/urandom | tr -d ' ') % 30000 + 20000 ))
    if ! { ss -ltn "sport = :$_p"; ss -lun "sport = :$_p"; } 2>/dev/null | grep -q ":$_p"; then
      echo "$_p"; return 0
    fi
    _i=$((_i + 1))
  done
  die "no free port"
}

cleanup() {
  status=$?
  trap - EXIT INT TERM
  # The browsers and Element Web of the interop tests carry the label.
  "$CONTAINER" ps -aq --filter "label=$PREFIX=1" | xargs -r "$CONTAINER" rm -f >/dev/null 2>&1 || true
  if [ -n "${CALL_TALK:-}" ]; then
    TALK_PREFIX=$PREFIX-talk TALK_STATE_DIR=$STATE_DIR/talk "$SCRIPT_DIR/talk-instance.sh" down \
      || echo "warning: the Talk instance could not be removed completely" >&2
  fi
  if [ -n "${CALL_HPB:-}" ]; then
    HPB_PREFIX=$PREFIX-hpb HPB_STATE_DIR=$STATE_DIR/hpb "$SCRIPT_DIR/hpb-instance.sh" down \
      || echo "warning: the HPB instance could not be removed completely" >&2
  fi
  MATRIX_PREFIX=$PREFIX MATRIX_STATE_DIR=$STATE_DIR/matrix "$SCRIPT_DIR/matrix-instance.sh" down \
    || echo "warning: the Synapse instance could not be removed completely" >&2
  "$CONTAINER" rm -f "$NAME" "$NAME-cap" >/dev/null 2>&1 || true
  rm -rf "$STATE_DIR"
  isolate_cleanup
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if egress_outside; then
  # A clean slate: what a run that was killed hard may have left behind.
  MATRIX_PREFIX=$PREFIX MATRIX_STATE_DIR=$STATE_DIR/matrix "$SCRIPT_DIR/matrix-instance.sh" down >/dev/null 2>&1 || true
  TALK_PREFIX=$PREFIX-talk TALK_STATE_DIR=$STATE_DIR/talk "$SCRIPT_DIR/talk-instance.sh" down >/dev/null 2>&1 || true
  [ -z "${CALL_HPB:-}" ] || HPB_PREFIX=$PREFIX-hpb HPB_STATE_DIR=$STATE_DIR/hpb "$SCRIPT_DIR/hpb-instance.sh" down >/dev/null 2>&1 || true
  # What needs the network: the images, the browser image, Nextcloud with the Talk app.
  "$CONTAINER" image exists "$COTURN_IMAGE" >/dev/null 2>&1 || "$CONTAINER" pull -q "$COTURN_IMAGE" >/dev/null
  MATRIX_PREFIX=$PREFIX "$SCRIPT_DIR/matrix-instance.sh" pull
  [ -z "${CALL_CAPTURE:-}" ] || "$CONTAINER" image exists "$CAPTURE_IMAGE" >/dev/null 2>&1 \
    || "$CONTAINER" pull -q "$CAPTURE_IMAGE" >/dev/null
  [ -z "${CALL_INTEROP:-}" ] || . "$SCRIPT_DIR/interop/images.sh"
  [ -z "${CALL_TALK:-}" ] || TALK_PORT=$(free_port) TALK_PREFIX=$PREFIX-talk TALK_STATE_DIR=$STATE_DIR/talk \
    "$SCRIPT_DIR/talk-instance.sh" prepare
  [ -z "${CALL_HPB:-}" ] || HPB_PREFIX=$PREFIX-hpb HPB_STATE_DIR=$STATE_DIR/hpb "$SCRIPT_DIR/hpb-instance.sh" prepare
  egress_enter "$0" "$@"
fi

mkdir -p "$STATE_DIR/turn"
chmod 700 "$STATE_DIR"
FAKE_IP=192.0.2.10 # see FAKE_IP in crates/whinchat-gui/src/core/tests/e2e_calls.rs
TURN_PORT=$(free_port)
TURN_TLS_PORT=$(free_port)
MATRIX_PORT=$(free_port)
# Below the ephemeral ports (32768 and up): a relay port is never one of a client.
RELAY_BASE=$(( $(free_port) % 10000 + 20000 ))
SECRET=$(openssl rand -hex 24)

umask 077
# coturn's certificate for 192.0.2.10 (the name the tests use, see below), from an authority
# made for this run; its key is deleted after signing. The tests add the authority as a person
# adds their own (network settings); the TLS connection is verified as every other.
T=$STATE_DIR/turn
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 \
  -subj "/CN=$PREFIX TURN test CA" -addext 'basicConstraints=critical,CA:TRUE,pathlen:0' \
  -addext 'keyUsage=critical,keyCertSign,cRLSign' -addext 'subjectKeyIdentifier=hash' \
  -keyout "$T/ca.key" -out "$T/ca.crt" 2>/dev/null
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
  -subj "/CN=$FAKE_IP" -keyout "$T/turn.key" -out "$T/turn.csr" 2>/dev/null
printf '%s\n' 'basicConstraints=CA:FALSE' 'keyUsage=critical,digitalSignature' \
  'extendedKeyUsage=serverAuth' "subjectAltName=IP:$FAKE_IP" 'authorityKeyIdentifier=keyid' \
  >"$T/ext.cnf"
openssl x509 -req -in "$T/turn.csr" -CA "$T/ca.crt" -CAkey "$T/ca.key" -CAcreateserial \
  -days 2 -extfile "$T/ext.cnf" -out "$T/turn.crt" 2>/dev/null
rm -f "$T/turn.csr" "$T/ext.cnf" "$T/ca.srl" "$T/ca.key"

# The coturn configuration (with the secret) lives in a mode 600 file, never in an argument list.
# UDP and TCP on TURN_PORT, TLS (1.2 and up) on TURN_TLS_PORT.
cat >"$STATE_DIR/turn/turnserver.conf" <<EOF
tls-listening-port=$TURN_TLS_PORT
cert=/conf/turn.crt
pkey=/conf/turn.key
no-tlsv1
no-tlsv1_1
no-dtls
use-auth-secret
static-auth-secret=$SECRET
realm=whinchat.invalid
listening-ip=127.0.0.1
relay-ip=127.0.0.1
# The relayed addresses are announced as 192.0.2.10 (the test sockets turn that into 127.0.0.1):
# the media program refuses loopback candidates, and nothing may listen on a real interface.
external-ip=$FAKE_IP/127.0.0.1
listening-port=$TURN_PORT
min-port=$RELAY_BASE
max-port=$((RELAY_BASE + 200))
allow-loopback-peers
no-multicast-peers
fingerprint
log-file=stdout
EOF

echo "[$PREFIX] starting coturn on 127.0.0.1:$TURN_PORT"
"$CONTAINER" run -d --rm --name "$NAME" --label "$PREFIX=1" --network host --user 0:0 \
  -v "$STATE_DIR/turn:/conf:ro" "$COTURN_IMAGE" -n -c /conf/turnserver.conf >/dev/null
i=0
until ss -lun "sport = :$TURN_PORT" 2>/dev/null | grep -q ":$TURN_PORT" \
  && ss -ltn "sport = :$TURN_TLS_PORT" 2>/dev/null | grep -q ":$TURN_TLS_PORT"; do
  i=$((i + 1)); [ "$i" -lt 40 ] || { "$CONTAINER" logs "$NAME" >&2 || true; die "coturn did not come up"; }
  sleep 0.5
done

export MATRIX_PREFIX="$PREFIX" MATRIX_PORT MATRIX_STATE_DIR="$STATE_DIR/matrix" MATRIX_USERS="alice bob"
# All three ways; each test picks one (its socket layer refuses the others).
MATRIX_TURN_URIS="turn:$FAKE_IP:$TURN_PORT?transport=udp turn:$FAKE_IP:$TURN_PORT?transport=tcp"
export MATRIX_TURN_URIS="$MATRIX_TURN_URIS turns:$FAKE_IP:$TURN_TLS_PORT" MATRIX_TURN_SECRET="$SECRET"
"$SCRIPT_DIR/matrix-instance.sh" up
unset MATRIX_TURN_SECRET
WHINCHAT_MATRIX_ENV=$("$SCRIPT_DIR/matrix-instance.sh" env)
export WHINCHAT_MATRIX_ENV
export WHINCHAT_CALL_TURN_PORT="$TURN_PORT" WHINCHAT_CALL_TURN_TLS_PORT="$TURN_TLS_PORT"
export WHINCHAT_CALL_TURN_CA="$T/ca.crt"
# A missing prerequisite fails the tests instead of skipping them.
export WHINCHAT_CALL_REQUIRED=1

if [ -n "${CALL_TALK:-}" ]; then
  # Nextcloud with the Talk app (downloaded from the Nextcloud app store; a few minutes).
  TALK_PORT=$(free_port)
  export TALK_PREFIX="$PREFIX-talk" TALK_PORT TALK_STATE_DIR="$STATE_DIR/talk"
  "$SCRIPT_DIR/talk-instance.sh" up
  WHINCHAT_TALK_ENV=$("$SCRIPT_DIR/talk-instance.sh" env)
  export WHINCHAT_TALK_ENV
  # Talk's default STUN server is a public one: the local coturn instead, as STUN and TURN server
  # (named like its relays). The secret goes through the environment and stdin, not an argument.
  TURN_SECRET=$SECRET TURN_AT="$FAKE_IP:$TURN_PORT" jq -n '{apps: {spreed: {
      stun_servers: ([env.TURN_AT] | tojson),
      turn_servers: ([{schemes: "turn", server: env.TURN_AT, secret: env.TURN_SECRET, protocols: "udp"}] | tojson)}}}' |
    "$CONTAINER" exec -i -u 33 "$PREFIX-talk-nc" php occ config:import >/dev/null
fi

if [ -n "${CALL_INTEROP:-}" ]; then
  . "$SCRIPT_DIR/interop/setup.sh"
else
  # The interop tests need the browser and Element Web.
  set -- --skip e2e_calls::interop "$@"
fi

if [ -n "${CALL_HPB:-}" ]; then
  # Nextcloud with Talk (app store), a signaling server, Janus and coturn of their own.
  export HPB_PREFIX="$PREFIX-hpb" HPB_STATE_DIR="$STATE_DIR/hpb"
  "$SCRIPT_DIR/hpb-instance.sh" up
  WHINCHAT_HPB_ENV=$("$SCRIPT_DIR/hpb-instance.sh" env)
  export WHINCHAT_HPB_ENV
  # Without CALL_TALK the one-to-one Talk test runs through the signaling server.
  if [ -z "${WHINCHAT_TALK_ENV:-}" ]; then
    WHINCHAT_TALK_ENV=$HPB_STATE_DIR/talk/talk.env
    export WHINCHAT_TALK_ENV
  fi
else
  # The group calls need the HPB instance (their names say "hpb").
  set -- --skip _hpb "$@"
fi

# The proof, with a container of the browser's network (the tests start the browsers later).
[ -z "${CALL_INTEROP:-}" ] || "$WHINCHAT_INTEROP_BROWSER" probe "$WHINCHAT_INTEROP_WORK/egress" >/dev/null
egress_check "$PREFIX"
[ -z "${CALL_INTEROP:-}" ] || "$WHINCHAT_INTEROP_BROWSER" stop "$WHINCHAT_INTEROP_WORK/egress"

cd "$REPO_DIR"
# The media program is a separate binary of the same profile as the test binary.
cargo build -p whinchat-media --locked
TESTS="cargo test -p whinchat-gui --bin whinchat --locked --"
if [ -z "${CALL_CAPTURE:-}" ]; then
  # One test at a time: the tests share the two users, and every call holds real sockets.
  $TESTS --ignored --test-threads=1 "${CALL_FILTER:-core::tests::e2e_calls}" "$@"
  exit 0
fi

# What a capture holds, by the ports of each packet (no address but the loopback exists here,
# no payload is printed): signalling to Synapse, a client and a TURN listener, coturn's relay
# ports among themselves, and anything else.
summary() {
  "$CONTAINER" run --rm --network none -v "$STATE_DIR/cap:/cap:ro" "$CAPTURE_IMAGE" \
    tcpdump -nn -q -r "/cap/$1.pcap" 2>/dev/null | awk -v m="$MATRIX_PORT" -v u="$TURN_PORT" \
    -v t="$TURN_TLS_PORT" -v lo="$RELAY_BASE" -v hi="$((RELAY_BASE + 200))" '
    function port(a) { sub(/:$/, "", a); n = split(a, p, "."); return p[n] + 0 }
    {
      if ($2 != "IP" && $2 != "IP6") { c["other (not IP: " $2 ")"]++; next }
      if ($6 == "ICMP" || $6 == "ICMP6,") {
        # An error the kernel sends back for a packet counted here, often a datagram that arrived
        # after its socket closed; it is no packet of its own. By the port it is about.
        q = -1; for (j = 7; j < NF; j++) if ($j == "port") { q = $(j + 1) + 0; break }
        w = (q == u || q == t) ? "a TURN port" : (q >= lo && q <= hi) ? "a relay port" \
          : (q < 0) ? "no port" : "a client port"
        c["ICMP error about " w " (a reply)"]++; next
      }
      proto = ($6 == "tcp") ? "tcp" : ($6 ~ /^UDP/ ? "udp" : $6)
      s = port($3); d = port($5)
      if (s == m || d == m) k = "signalling, Synapse port (tcp)"
      else if (s == u || d == u) k = "client <-> TURN port " u " (" proto ")"
      else if (s == t || d == t) k = "client <-> TURN TLS port " t " (" proto ")"
      else if (s >= lo && s <= hi && d >= lo && d <= hi) k = "coturn relay <-> relay (" proto ")"
      else { k = "OTHER"; o[proto " " s " > " d]++ }
      c[k]++
    }
    END {
      for (k in c) printf "  %8d  %s\n", c[k], k
      for (k in o) printf "            other: %s (%d)\n", k, o[k]
      if (!("OTHER" in c)) print "  OTHER=0"
    }'
}

mkdir -p "$STATE_DIR/cap"
failed=0
for t in $($TESTS --ignored --list "${CALL_FILTER:-core::tests::e2e_calls}" 2>/dev/null \
    | sed -n 's/: test$//p'); do
  name=$(echo "$t" | sed 's/.*:://')
  "$CONTAINER" run -d --rm --name "$NAME-cap" --network host --cap-add NET_RAW --user 0:0 \
    -v "$STATE_DIR/cap:/cap" "$CAPTURE_IMAGE" \
    tcpdump -i lo -nn -s 96 -U -w "/cap/$name.pcap" >/dev/null
  i=0
  until "$CONTAINER" logs "$NAME-cap" 2>&1 | grep -q 'listening on'; do
    i=$((i + 1)); [ "$i" -lt 40 ] || die "tcpdump did not start"
    sleep 0.25
  done
  status=0
  $TESTS --ignored --test-threads=1 --exact "$t" "$@" || status=$?
  "$CONTAINER" stop -t 10 "$NAME-cap" >/dev/null
  "$CONTAINER" rm -f "$NAME-cap" >/dev/null 2>&1 || true
  out=$(summary "$name")
  printf '[capture] %s (test status %s)\n%s\n' "$name" "$status" "$out"
  [ "$status" = 0 ] || failed=1
  case $name in
    *hide_my_address*)
      if ! echo "$out" | grep -q 'OTHER=0' || ! echo "$out" | grep -q 'client <-> TURN'; then
        echo "[capture] $name: a packet of the call went elsewhere than the TURN server" >&2
        failed=1
      fi ;;
  esac
done
exit "$failed"
