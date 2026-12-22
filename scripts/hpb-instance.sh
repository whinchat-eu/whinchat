#!/usr/bin/env bash
# Local Talk "high-performance backend" for the group call tests: the Nextcloud of
# scripts/talk-instance.sh, a signaling server (nextcloud-spreed-signaling), its media server
# (Janus with the videoroom plugin) and a TURN server (coturn), all on 127.0.0.1.
#
#   scripts/hpb-instance.sh up|down|status|env|logs <part>|prepare
#
# - four containers with host networking, each listening on 127.0.0.1 only; random free ports
# - the signaling server speaks TLS with the certificate of the Talk instance (CN localhost) and
#   trusts its CA for the calls back to Nextcloud; Nextcloud trusts the same CA (verified
#   connection to the signaling server)
# - the shared secrets (signaling server and Nextcloud, TURN, session keys) are random per run and
#   live only in mode 600 files; they never appear in an argument list
# - Janus announces its media addresses as 192.0.2.10 (TEST-NET-1), as coturn does with its relay
#   addresses: the media program refuses loopback candidates; the test sockets and coturn turn
#   192.0.2.10 into 127.0.0.1 again (see FAKE_IP in crates/whinchat-gui/src/core/tests/e2e_calls.rs).
#   Janus runs ICE-lite, so it never sends a check of its own to that address.
# - Talk hands out the local coturn as its only STUN and TURN server (no stun.nextcloud.com)
# - three synthetic users (alice, bob, carol) and a group conversation of the three
#
# Variables (all optional):
#   CONTAINER=podman|docker, HPB_PREFIX (default whinchat-hpb-test; names and labels),
#   HPB_STATE_DIR (default ${CARGO_TARGET_DIR:-<repo>/target}/hpb-instance),
#   SIGNALING_IMAGE, JANUS_IMAGE, COTURN_IMAGE, NEXTCLOUD_IMAGE (passed on)
#
# The env file (`env` prints its path) names the Talk env file, the TURN port and the group
# conversation's token.
#
# call-integration.sh runs `up` in a network namespace with only a loopback (scripts/lib/egress.sh);
# `prepare` runs before, with network: the images, Nextcloud and the Talk app (talk-instance.sh
# prepare). Janus and its pasta namespace then have no way out either.
set -eu
# The users inside the containers read the certificates and the Janus files (the state folder
# itself is 700); a caller's umask 077 (call-integration.sh) would lock them out. Secret files
# are written with umask 077 of their own.
umask 022

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
# Scratch XDG folders, no keyring, no session bus; podman keeps its image store.
export ISOLATE_PODMAN=1
. "$SCRIPT_DIR/lib/isolate.sh"

PREFIX=${HPB_PREFIX:-whinchat-hpb-test}
CONTAINER=${CONTAINER:-podman}
SIGNALING_IMAGE=${SIGNALING_IMAGE:-docker.io/strukturag/nextcloud-spreed-signaling:latest}
JANUS_IMAGE=${JANUS_IMAGE:-docker.io/mwalbeck/janus-gateway:latest}
COTURN_IMAGE=${COTURN_IMAGE:-docker.io/coturn/coturn:latest}
STATE_DIR=${HPB_STATE_DIR:-${CARGO_TARGET_DIR:-$REPO_DIR/target}/hpb-instance}
ENV_FILE=$STATE_DIR/hpb.env
MARKER=$STATE_DIR/.$PREFIX
FAKE_IP=192.0.2.10
PARTS="signaling janus turn"

export TALK_PREFIX=$PREFIX-talk TALK_STATE_DIR=$STATE_DIR/talk TALK_USERS="alice bob carol"

die() { echo "error: $*" >&2; exit 1; }
log() { echo "[$PREFIX] $*"; }
need() { command -v "$1" >/dev/null 2>&1 || die "missing tool: $1"; }
need "$CONTAINER"; need curl; need openssl; need jq; need ss

name() { echo "$PREFIX-$1"; }
owned() { [ "$("$CONTAINER" container inspect --format '{{index .Config.Labels "'$PREFIX'"}}' "$1" 2>/dev/null || true)" = 1 ]; }
running() { [ "$("$CONTAINER" container inspect --format '{{.State.Running}}' "$1" 2>/dev/null || true)" = true ]; }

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

rand() { openssl rand -hex "$1"; }
# Writes stdin to $1 with mode 600 (the file holds a secret).
secret_file() { (umask 077 && cat >"$1"); }

# Waits until $2 (tcp|udp) port $3 listens; the container $1 must keep running.
wait_listen() {
  _i=0
  until ss -l"$( [ "$2" = udp ] && echo u || echo t )"n "sport = :$3" 2>/dev/null | grep -q ":$3"; do
    running "$1" || { "$CONTAINER" logs --tail 40 "$1" >&2 || true; die "$1 exited"; }
    _i=$((_i + 1)); [ "$_i" -lt 120 ] || { "$CONTAINER" logs --tail 40 "$1" >&2 || true; die "$1 did not come up"; }
    sleep 0.5
  done
}

image() {
  "$CONTAINER" image exists "$1" >/dev/null 2>&1 || { log "pulling $1"; "$CONTAINER" pull -q "$1" >/dev/null; }
  log "image $1 $("$CONTAINER" image inspect --format '{{index .RepoDigests 0}}' "$1" 2>/dev/null || true)"
}

value() { sed -n "s/^$1=//p" "$2"; }

# ---- the parts ----------------------------------------------------------------

start_turn() {
  d=$STATE_DIR/turn; mkdir -p "$d"
  secret_file "$d/turnserver.conf" <<EOF
no-tls
use-auth-secret
static-auth-secret=$TURN_SECRET
realm=whinchat.invalid
listening-ip=127.0.0.1
relay-ip=127.0.0.1
external-ip=$FAKE_IP/127.0.0.1
listening-port=$TURN_PORT
min-port=$RELAY_BASE
max-port=$((RELAY_BASE + 200))
allow-loopback-peers
no-multicast-peers
no-cli
fingerprint
log-file=stdout
EOF
  image "$COTURN_IMAGE"
  "$CONTAINER" run -d --rm --name "$(name turn)" --label "$PREFIX=1" --network host --user 0:0 \
    -v "$d:/conf:ro" "$COTURN_IMAGE" -n -c /conf/turnserver.conf >/dev/null
  wait_listen "$(name turn)" udp "$TURN_PORT"
  log "coturn on 127.0.0.1:$TURN_PORT"
}

start_janus() {
  d=$STATE_DIR/janus; mkdir -p "$d"
  cat >"$d/janus.jcfg" <<EOF
general: {
	configs_folder = "/conf"
	plugins_folder = "/opt/janus/lib/janus/plugins"
	transports_folder = "/opt/janus/lib/janus/transports"
	events_folder = "/opt/janus/lib/janus/events"
	loggers_folder = "/opt/janus/lib/janus/loggers"
	debug_level = 4
}
media: {
	rtp_port_range = "$RTP_BASE-$((RTP_BASE + 200))"
}
nat: {
	ice_lite = true
	full_trickle = true
	nat_1_1_mapping = "$FAKE_IP"
	keep_private_host = false
	ignore_mdns = true
}
plugins: {
	disable = "libjanus_audiobridge.so,libjanus_echotest.so,libjanus_textroom.so,libjanus_videocall.so"
}
transports: {
	disable = "libjanus_http.so"
}
events: {
	broadcast = false
}
EOF
  cat >"$d/janus.transport.websockets.jcfg" <<EOF
general: {
	json = "compact"
	ws = true
	ws_port = $JANUS_PORT
	wss = false
}
admin: {
	admin_ws = false
	admin_wss = false
}
EOF
  printf 'general: {\n}\n' >"$d/janus.plugin.videoroom.jcfg"
  # Janus runs as a user of its own in the container; these files hold no secret.
  chmod 755 "$d"; chmod 644 "$d"/*.jcfg
  image "$JANUS_IMAGE"
  # Janus never gathers loopback addresses, so it gets a network namespace of its own (rootless
  # pasta) with its ports published on 127.0.0.1; in there it may bind to what it finds.
  rtp="$RTP_BASE-$((RTP_BASE + 200))"
  if ! "$CONTAINER" run -d --name "$(name janus)" --label "$PREFIX=1" --network pasta \
    -p "127.0.0.1:$JANUS_PORT:$JANUS_PORT/tcp" -p "127.0.0.1:$rtp:$rtp/udp" \
    -v "$d:/conf:ro" "$JANUS_IMAGE" /opt/janus/bin/janus -F /conf -C /conf/janus.jcfg >/dev/null; then
    # A published port was taken in the meantime: once more with new ones.
    "$CONTAINER" rm -f "$(name janus)" >/dev/null 2>&1 || true
    [ "${1:-0}" -lt 2 ] || die "Janus did not start"
    JANUS_PORT=$(free_port); RTP_BASE=$(( RTP_BASE + 250 ))
    start_janus $(( ${1:-0} + 1 ))
    return
  fi
  wait_listen "$(name janus)" tcp "$JANUS_PORT"
  log "Janus on 127.0.0.1:$JANUS_PORT (media $RTP_BASE-$((RTP_BASE + 200)), announced as $FAKE_IP)"
}

start_signaling() {
  d=$STATE_DIR/signaling; mkdir -p "$d"
  secret_file "$d/server.conf" <<EOF
[https]
listen = 127.0.0.1:$SIG_PORT
certificate = /certs/server.crt
key = /certs/server.key

[app]
debug = false

[sessions]
hashkey = $(rand 32)
blockkey = $(rand 16)

[clients]
internalsecret = $(rand 24)

[backend]
backends = nc
allowall = false
timeout = 10
connectionsperhost = 8

[nc]
urls = https://localhost:$TALK_PORT
secret = $SIG_SECRET

[nats]
url = nats://loopback

[mcu]
type = janus
url = ws://127.0.0.1:$JANUS_PORT
EOF
  image "$SIGNALING_IMAGE"
  # Go reads SSL_CERT_FILE: the calls back to Nextcloud trust the instance's CA (and only it).
  "$CONTAINER" run -d --name "$(name signaling)" --label "$PREFIX=1" --network host \
    -e SSL_CERT_FILE=/certs/ca.crt -v "$d:/conf:ro" -v "$STATE_DIR/talk/certs:/certs:ro" \
    "$SIGNALING_IMAGE" /usr/bin/nextcloud-spreed-signaling -config /conf/server.conf >/dev/null
  wait_listen "$(name signaling)" tcp "$SIG_PORT"
  _i=0
  until curl -sf --cacert "$STATE_DIR/talk/certs/ca.crt" "https://localhost:$SIG_PORT/api/v1/welcome" 2>/dev/null | jq -e .version >/dev/null; do
    _i=$((_i + 1)); [ "$_i" -lt 60 ] || { "$CONTAINER" logs --tail 40 "$(name signaling)" >&2; die "the signaling server does not answer"; }
    sleep 0.5
  done
  log "signaling server on https://localhost:$SIG_PORT"
}

nc_occ() { "$CONTAINER" exec -i -u 33 "$TALK_PREFIX-nc" php occ "$@"; }

# Talk uses the signaling server and hands out only the local coturn. The values go in through
# stdin (config:import), so the secrets are in no argument list.
configure_talk() {
  out=$(nc_occ security:certificates:import /certs/ca.crt 2>&1) || die "Nextcloud did not import the CA: $out"
  jq -n --arg sig "https://localhost:$SIG_PORT" --arg sigsecret "$SIG_SECRET" \
    --arg turn "$FAKE_IP:$TURN_PORT" --arg turnsecret "$TURN_SECRET" '{apps: {spreed: {
      signaling_servers: ({servers: [{server: $sig, verify: true}], secret: $sigsecret} | tojson),
      stun_servers: ([$turn] | tojson),
      turn_servers: ([{schemes: "turn", server: $turn, secret: $turnsecret, protocols: "udp"}] | tojson)
    }}}' | nc_occ config:import >/dev/null || die "Nextcloud did not take the Talk settings"
  log "Talk: signaling $(nc_occ talk:signaling:list --output=json | jq -c '[.servers[].server]' 2>/dev/null || echo '?')"
}

# The group conversation of the three, made by alice (idempotent by name).
make_room() {
  te=$STATE_DIR/talk/talk.env
  apw=$(value WHINCHAT_TALK_ALICE_PASSWORD "$te")
  api() { # METHOD PATH [curl args]; the login goes through stdin
    _m=$1; _p=$2; shift 2
    printf 'user = "alice:%s"\n' "$apw" | curl -sS -K - --cacert "$STATE_DIR/talk/certs/ca.crt" -X "$_m" \
      -H 'OCS-APIRequest: true' -H 'Accept: application/json' "$@" "https://localhost:$TALK_PORT$_p"
  }
  tok=$(api GET /ocs/v2.php/apps/spreed/api/v4/room | jq -r '.ocs.data[] | select(.displayName == "HPB Group") | .token' | head -n 1)
  if [ -z "$tok" ]; then
    tok=$(api POST /ocs/v2.php/apps/spreed/api/v4/room --data-urlencode roomType=2 \
      --data-urlencode "roomName=HPB Group" | jq -r .ocs.data.token)
    for u in bob carol; do
      api POST "/ocs/v2.php/apps/spreed/api/v4/room/$tok/participants" \
        --data-urlencode "newParticipant=$u" --data-urlencode source=users >/dev/null
    done
    api POST "/ocs/v2.php/apps/spreed/api/v1/chat/$tok" --data-urlencode "message=Group call room" >/dev/null
  fi
  [ -n "$tok" ] && [ "$tok" != null ] || die "no group conversation"
  ROOM=$tok
}

write_env() {
  (umask 077 && {
    echo "# $PREFIX instance; generated, do not commit"
    echo "HPB_TALK_PORT=$TALK_PORT"
    echo "HPB_TURN_PORT=$TURN_PORT"
    echo "HPB_RELAY_BASE=$RELAY_BASE"
    echo "HPB_SIG_PORT=$SIG_PORT"
    echo "HPB_JANUS_PORT=$JANUS_PORT"
    echo "HPB_RTP_BASE=$RTP_BASE"
    echo "HPB_SIG_SECRET=$SIG_SECRET"
    echo "HPB_TURN_SECRET=$TURN_SECRET"
    echo "WHINCHAT_TALK_ENV=$STATE_DIR/talk/talk.env"
    echo "WHINCHAT_HPB_TURN_PORT=$TURN_PORT"
    echo "WHINCHAT_HPB_SIGNALING=https://localhost:$SIG_PORT"
    echo "WHINCHAT_HPB_ROOM=${ROOM:-}"
  } >"$ENV_FILE.tmp")
  chmod 600 "$ENV_FILE.tmp"
  mv "$ENV_FILE.tmp" "$ENV_FILE"
}

# The ports and secrets of `up` (TALK_PORT now, the others in `up`).
init_env() {
  mkdir -p "$STATE_DIR"; chmod 700 "$STATE_DIR"; : >"$MARKER"
  if [ -f "$ENV_FILE" ]; then
    for v in TALK_PORT TURN_PORT RELAY_BASE SIG_PORT JANUS_PORT RTP_BASE SIG_SECRET TURN_SECRET; do
      eval "$v=\$(value HPB_$v \"\$ENV_FILE\")"
    done
  else
    TALK_PORT=$(free_port); SIG_SECRET=$(rand 24); TURN_SECRET=$(rand 24)
    TURN_PORT=; SIG_PORT=; JANUS_PORT=; RELAY_BASE=; RTP_BASE=
  fi
  write_env
  export TALK_PORT
}

cmd_prepare() {
  for i in "$COTURN_IMAGE" "$JANUS_IMAGE" "$SIGNALING_IMAGE"; do image "$i"; done
  init_env
  "$SCRIPT_DIR/talk-instance.sh" prepare
}

cmd_up() {
  for p in $PARTS; do
    if "$CONTAINER" container inspect "$(name "$p")" >/dev/null 2>&1; then
      owned "$(name "$p")" || die "container $(name "$p") exists but is not ours"
      die "$(name "$p") exists already; run '$0 down' first"
    fi
  done
  init_env
  "$SCRIPT_DIR/talk-instance.sh" up
  # The other ports are picked only now: Nextcloud takes minutes to start, and a port picked
  # before may be in use by then (the range overlaps the ephemeral ports of connections).
  if [ -z "$TURN_PORT" ]; then
    TURN_PORT=$(free_port); SIG_PORT=$(free_port); JANUS_PORT=$(free_port)
    RELAY_BASE=$(( $(free_port) / 2 + 10000 )); RTP_BASE=$(( RELAY_BASE + 300 ))
  fi
  start_turn
  start_janus
  start_signaling
  configure_talk
  make_room
  write_env
  log "ready; env file: $ENV_FILE (mode 600)"
}

cmd_down() {
  for p in $PARTS; do
    n=$(name "$p")
    if "$CONTAINER" container inspect "$n" >/dev/null 2>&1; then
      owned "$n" || die "container $n is not ours, not touching it"
      log "removing container $n"
      "$CONTAINER" rm -f "$n" >/dev/null
    fi
  done
  "$SCRIPT_DIR/talk-instance.sh" down
  if [ -d "$STATE_DIR" ]; then
    [ -f "$MARKER" ] || die "$STATE_DIR has no marker file, not removing it"
    log "removing $STATE_DIR"
    rm -rf "$STATE_DIR"
  fi
  log "down"
}

cmd_status() {
  for p in $PARTS; do
    n=$(name "$p")
    log "$p: $("$CONTAINER" container inspect --format '{{.State.Status}}' "$n" 2>/dev/null || echo absent)"
  done
  "$SCRIPT_DIR/talk-instance.sh" status
}

case ${1:-} in
  up) cmd_up ;;
  down) cmd_down ;;
  status) cmd_status ;;
  env) [ -f "$ENV_FILE" ] || die "no env file; run '$0 up'"; echo "$ENV_FILE" ;;
  prepare) cmd_prepare ;;
  logs) [ -n "${2:-}" ] || die "usage: $0 logs signaling|janus|turn|nc"
    if [ "$2" = nc ]; then "$SCRIPT_DIR/talk-instance.sh" logs; else "$CONTAINER" logs "$(name "$2")"; fi ;;
  *) echo "usage: $0 up|down|status|env|logs <part>|prepare" >&2; exit 2 ;;
esac
