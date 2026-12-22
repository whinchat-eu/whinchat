#!/bin/sh
# Runs the end-to-end call tests: two instances of the program's core (each with its own profile
# folder, its own sandboxed `whinchat-media` process and synthetic devices) call each other
# through a throw-away local Synapse and a local coturn.
#   sh scripts/call-integration.sh [extra test arguments, e.g. --nocapture]
#   CALL_FILTER=<test name part> sh scripts/call-integration.sh   (one test)
#   CALL_TALK=1 sh scripts/call-integration.sh   (also the Talk call: Nextcloud and the Talk
#                                                  app from the app store, a few minutes more)
#   CALL_HPB=1 sh scripts/call-integration.sh    (also the Talk group calls through a local
#                                                  signaling server, Janus and coturn:
#                                                  scripts/hpb-instance.sh; without CALL_TALK
#                                                  the one-to-one Talk call goes through it too)
# Starts coturn and Synapse (both on 127.0.0.1, random ports, a random shared secret per run),
# runs the ignored tests `core::tests::e2e_calls`, and removes everything again, also when a test
# fails or the script is interrupted. Needs podman (or CONTAINER=docker), the images
# docker.io/coturn/coturn and docker.io/matrixdotorg/synapse, curl, jq and openssl. No device is
# opened (synthetic microphone and speaker), no real service is contacted.
# Not part of the blocking CI. See docs/calls.md, "End-to-end tests".
set -eu

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
# Scratch XDG folders, no keyring, no session bus; podman keeps its image store.
export ISOLATE_PODMAN=1
. "$SCRIPT_DIR/lib/isolate.sh"
CONTAINER=${CONTAINER:-podman}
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
  "$CONTAINER" rm -f "$NAME" >/dev/null 2>&1 || true
  rm -rf "$STATE_DIR"
  isolate_cleanup
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# A clean slate: what a run that was killed hard may have left behind.
MATRIX_PREFIX=$PREFIX MATRIX_STATE_DIR=$STATE_DIR/matrix "$SCRIPT_DIR/matrix-instance.sh" down >/dev/null 2>&1 || true
TALK_PREFIX=$PREFIX-talk TALK_STATE_DIR=$STATE_DIR/talk "$SCRIPT_DIR/talk-instance.sh" down >/dev/null 2>&1 || true
[ -z "${CALL_HPB:-}" ] || HPB_PREFIX=$PREFIX-hpb HPB_STATE_DIR=$STATE_DIR/hpb "$SCRIPT_DIR/hpb-instance.sh" down >/dev/null 2>&1 || true

mkdir -p "$STATE_DIR/turn"
chmod 700 "$STATE_DIR"
FAKE_IP=192.0.2.10 # see FAKE_IP in crates/whinchat-gui/src/core/tests/e2e_calls.rs
TURN_PORT=$(free_port)
MATRIX_PORT=$(free_port)
RELAY_BASE=$(( $(free_port) / 2 + 10000 ))
SECRET=$(openssl rand -hex 24)

# The coturn configuration (with the secret) lives in a mode 600 file, never in an argument list.
umask 077
cat >"$STATE_DIR/turn/turnserver.conf" <<EOF
no-tls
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
"$CONTAINER" image exists "$COTURN_IMAGE" >/dev/null 2>&1 || "$CONTAINER" pull -q "$COTURN_IMAGE" >/dev/null
"$CONTAINER" run -d --rm --name "$NAME" --label "$PREFIX=1" --network host --user 0:0 \
  -v "$STATE_DIR/turn:/conf:ro" "$COTURN_IMAGE" -n -c /conf/turnserver.conf >/dev/null
i=0
until ss -lun "sport = :$TURN_PORT" 2>/dev/null | grep -q ":$TURN_PORT"; do
  i=$((i + 1)); [ "$i" -lt 40 ] || { "$CONTAINER" logs "$NAME" >&2 || true; die "coturn did not come up"; }
  sleep 0.5
done

export MATRIX_PREFIX="$PREFIX" MATRIX_PORT MATRIX_STATE_DIR="$STATE_DIR/matrix" MATRIX_USERS="alice bob"
export MATRIX_TURN_URIS="turn:$FAKE_IP:$TURN_PORT?transport=udp" MATRIX_TURN_SECRET="$SECRET"
"$SCRIPT_DIR/matrix-instance.sh" up
unset MATRIX_TURN_SECRET
WHINCHAT_MATRIX_ENV=$("$SCRIPT_DIR/matrix-instance.sh" env)
export WHINCHAT_MATRIX_ENV
export WHINCHAT_CALL_TURN_PORT="$TURN_PORT"
# A missing prerequisite fails the tests instead of skipping them.
export WHINCHAT_CALL_REQUIRED=1

if [ -n "${CALL_TALK:-}" ]; then
  # Nextcloud with the Talk app (downloaded from the Nextcloud app store; a few minutes).
  TALK_PORT=$(free_port)
  export TALK_PREFIX="$PREFIX-talk" TALK_PORT TALK_STATE_DIR="$STATE_DIR/talk"
  "$SCRIPT_DIR/talk-instance.sh" up
  WHINCHAT_TALK_ENV=$("$SCRIPT_DIR/talk-instance.sh" env)
  export WHINCHAT_TALK_ENV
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
fi

cd "$REPO_DIR"
# The media program is a separate binary of the same profile as the test binary.
cargo build -p whinchat-media --locked
# One test at a time: the tests share the two users, and every call holds real sockets.
cargo test -p whinchat-gui --bin whinchat --locked \
  -- --ignored --test-threads=1 "${CALL_FILTER:-core::tests::e2e_calls}" "$@"
