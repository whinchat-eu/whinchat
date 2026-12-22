#!/usr/bin/env bash
# Local Matrix homeserver (Synapse) test instance for integration tests.
#
#   scripts/matrix-instance.sh up|down|status|env|logs|pull
#
# - one container (matrixdotorg/synapse), SQLite, TLS served by Synapse itself
# - bound to 127.0.0.1 only; self-signed CA + server certificate are generated
#   into the state directory (default: ${CARGO_TARGET_DIR:-<repo>/target}/matrix-instance), never
#   installed into any trust store
# - no federation: no outgoing connection to other servers or key servers
# - synthetic users with random passwords, written to an env file (mode 600)
# - container, volume and state directory are named/labelled "whinchat-matrix-test"
#
# Variables (all optional):
#   CONTAINER=podman|docker   container engine (default: podman)
#   MATRIX_PORT=8448          HTTPS port on 127.0.0.1
#   MATRIX_STATE_DIR=...      state directory (default: ${CARGO_TARGET_DIR:-<repo>/target}/matrix-instance)
#   MATRIX_PREFIX=...         name of the container, volume and label (default:
#                             whinchat-matrix-test), to run a second instance
#   MATRIX_TURN_URIS, MATRIX_TURN_SECRET   a TURN server for calls: space separated URIs
#                             (turn:127.0.0.1:3478?transport=udp) and the shared secret
#                             (both or none; the call tests set them, see call-integration.sh)
#   SYNAPSE_IMAGE, MATRIX_USERS (default: alice bob carol dave erin frank grace;
#   the first two and the next two are pairs that share rooms; the others have
#   no rooms)
#
# Host networking is used on purpose: it needs no tun device, bridge or NAT
# (rootless podman networking is unavailable on some machines). The test scripts run it in a
# network namespace with only a loopback (scripts/lib/egress.sh); `pull` fetches the image
# before.
set -eu

PREFIX=${MATRIX_PREFIX:-whinchat-matrix-test}
CONTAINER=${CONTAINER:-podman}
MATRIX_PORT=${MATRIX_PORT:-8448}
SYNAPSE_IMAGE=${SYNAPSE_IMAGE:-docker.io/matrixdotorg/synapse:v1.167.0}
MATRIX_USERS=${MATRIX_USERS:-alice bob carol dave erin frank grace}

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
STATE_DIR=${MATRIX_STATE_DIR:-${CARGO_TARGET_DIR:-$REPO_DIR/target}/matrix-instance}
ENV_FILE=$STATE_DIR/matrix.env
CA_FILE=$STATE_DIR/certs/ca.crt
CONF_FILE=$STATE_DIR/conf/homeserver.yaml
MARKER=$STATE_DIR/.$PREFIX
NAME=$PREFIX-hs
VOLUME=$PREFIX-data
SERVER_NAME=localhost
BASE_URL=https://localhost:$MATRIX_PORT

die() { echo "error: $*" >&2; exit 1; }
log() { echo "[$PREFIX] $*"; }

need() { command -v "$1" >/dev/null 2>&1 || die "missing tool: $1"; }
need "$CONTAINER"; need curl; need openssl; need jq

has_container() { "$CONTAINER" container inspect "$NAME" >/dev/null 2>&1; }
is_running() { [ "$("$CONTAINER" container inspect --format '{{.State.Running}}' "$NAME" 2>/dev/null || true)" = true ]; }
# Only touch resources that carry our label.
owned() {
  case $1 in container) _f='{{index .Config.Labels "'$PREFIX'"}}';; *) _f='{{index .Labels "'$PREFIX'"}}';; esac
  [ "$("$CONTAINER" "$1" inspect --format "$_f" "$2" 2>/dev/null || true)" = 1 ]
}

rand_pw() { openssl rand -base64 48 | tr -dc 'A-Za-z0-9' | cut -c1-28; }
upper() { printf '%s' "$1" | tr 'a-z' 'A-Z'; }

# api METHOD PATH TOKEN [curl args...]; the token never appears in argv.
api() {
  _m=$1; _p=$2; _t=$3; shift 3
  printf 'header = "Authorization: Bearer %s"\n' "$_t" |
    curl -sS -K - --cacert "$CA_FILE" -X "$_m" -H 'Content-Type: application/json' "$@" "$BASE_URL$_p"
}

# login USER PASSWORD -> access token (the password goes through stdin)
login() {
  jq -n --arg u "$1" --arg p "$2" \
    '{type:"m.login.password",identifier:{type:"m.id.user",user:$u},password:$p,initial_device_display_name:"seed"}' |
    curl -sS --cacert "$CA_FILE" -X POST -H 'Content-Type: application/json' --data-binary @- \
      "$BASE_URL/_matrix/client/v3/login" | jq -r '.access_token // empty'
}

# ---- certificates -----------------------------------------------------------
gen_certs() {
  d=$STATE_DIR/certs
  [ -f "$d/server.crt" ] && return 0
  log "generating self-signed CA and server certificate in $d"
  mkdir -p "$d"
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 14 \
    -subj "/CN=$PREFIX test CA" -addext 'basicConstraints=critical,CA:TRUE,pathlen:0' \
    -addext 'keyUsage=critical,keyCertSign,cRLSign' -addext 'subjectKeyIdentifier=hash' \
    -keyout "$d/ca.key" -out "$d/ca.crt" 2>/dev/null
  openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
    -subj "/CN=localhost" -keyout "$d/server.key" -out "$d/server.csr" 2>/dev/null
  printf '%s\n' 'basicConstraints=CA:FALSE' 'keyUsage=critical,digitalSignature' \
    'extendedKeyUsage=serverAuth' 'subjectAltName=DNS:localhost,IP:127.0.0.1' \
    'authorityKeyIdentifier=keyid' >"$d/ext.cnf"
  openssl x509 -req -in "$d/server.csr" -CA "$d/ca.crt" -CAkey "$d/ca.key" -CAcreateserial \
    -days 14 -extfile "$d/ext.cnf" -out "$d/server.crt" 2>/dev/null
  rm -f "$d/server.csr" "$d/ext.cnf" "$d/ca.srl" "$d/ca.key" # the CA key is not needed after signing
  chmod 600 "$d"/*.key
  chmod 644 "$d"/*.crt
}

# ---- Synapse configuration (secrets in a mode 600 file) -----------------------
gen_conf() {
  [ -f "$CONF_FILE" ] && return 0
  mkdir -p "$STATE_DIR/conf"
  umask 077
  cat >"$CONF_FILE" <<YAML
server_name: "$SERVER_NAME"
pid_file: /data/homeserver.pid
listeners:
  - port: $MATRIX_PORT
    tls: true
    type: http
    x_forwarded: false
    bind_addresses: ['127.0.0.1']
    resources:
      - names: [client]
tls_certificate_path: /certs/server.crt
tls_private_key_path: /certs/server.key
database:
  name: sqlite3
  args:
    database: /data/homeserver.db
media_store_path: /data/media_store
signing_key_path: /data/$SERVER_NAME.signing.key
registration_shared_secret: "$(rand_pw)"
macaroon_secret_key: "$(rand_pw)"
form_secret: "$(rand_pw)"
report_stats: false
enable_registration: false
# No federation, no key servers: nothing leaves this machine.
federation_domain_whitelist: []
trusted_key_servers: []
suppress_key_server_warning: true
url_preview_enabled: false
presence:
  enabled: true
max_upload_size: 50M
# Tests send many requests from one address.
rc_message: { per_second: 1000, burst_count: 1000 }
rc_login:
  address: { per_second: 1000, burst_count: 1000 }
  account: { per_second: 1000, burst_count: 1000 }
  failed_attempts: { per_second: 1000, burst_count: 1000 }
rc_registration: { per_second: 1000, burst_count: 1000 }
rc_room_creation: { per_second: 1000, burst_count: 1000 }
rc_joins:
  local: { per_second: 1000, burst_count: 1000 }
rc_invites:
  per_room: { per_second: 1000, burst_count: 1000 }
  per_user: { per_second: 1000, burst_count: 1000 }
rc_key_requests: { per_second: 1000, burst_count: 1000 }
rc_3pid_validation: { per_second: 1000, burst_count: 1000 }
rc_presence:
  per_user: { per_second: 1000, burst_count: 1000 }
# A token for a second login of a signed-in session (the single sign-on test
# trades such a token like the one an identity provider sends back).
login_via_existing_session:
  enabled: true
  require_ui_auth: false
  token_timeout: 5m
# The key upload of cross-signing needs no extra wait in a test.
ui_auth:
  session_timeout: "10m"
YAML
  if [ -n "${MATRIX_TURN_URIS:-}" ] && [ -n "${MATRIX_TURN_SECRET:-}" ]; then
    {
      echo 'turn_uris:'
      for u in $MATRIX_TURN_URIS; do echo "  - \"$u\""; done
      echo "turn_shared_secret: \"$MATRIX_TURN_SECRET\""
      echo 'turn_user_lifetime: 1h'
      echo 'turn_allow_guests: false'
    } >>"$CONF_FILE"
  fi
  chmod 600 "$CONF_FILE"
}

# ---- env file ---------------------------------------------------------------
write_env() {
  umask 077
  {
    echo "# $PREFIX instance; generated, do not commit"
    echo "WHINCHAT_MATRIX_URL=$BASE_URL"
    echo "WHINCHAT_MATRIX_CA=$CA_FILE"
    echo "WHINCHAT_MATRIX_SERVER_NAME=$SERVER_NAME"
    echo "WHINCHAT_MATRIX_USERS=$(echo "$MATRIX_USERS" | tr ' ' ',')"
    for u in $MATRIX_USERS; do
      U=$(upper "$u")
      eval "pw=\${PW_$U:-}"
      echo "WHINCHAT_MATRIX_${U}_USER=$u"
      echo "WHINCHAT_MATRIX_${U}_ID=@$u:$SERVER_NAME"
      echo "WHINCHAT_MATRIX_${U}_PASSWORD=$pw"
    done
  } >"$ENV_FILE.tmp"
  chmod 600 "$ENV_FILE.tmp"
  mv "$ENV_FILE.tmp" "$ENV_FILE"
}

load_or_create_passwords() {
  if [ -f "$ENV_FILE" ]; then
    for u in $MATRIX_USERS; do
      U=$(upper "$u")
      pw=$(sed -n "s/^WHINCHAT_MATRIX_${U}_PASSWORD=//p" "$ENV_FILE")
      [ -n "$pw" ] || die "$ENV_FILE has no password for $u; run '$0 down' first"
      eval "PW_$U=\$pw"
    done
  else
    for u in $MATRIX_USERS; do
      U=$(upper "$u"); eval "PW_$U=$(rand_pw)"
    done
  fi
}

# ---- up ---------------------------------------------------------------------
ensure_image() {
  "$CONTAINER" image inspect "$SYNAPSE_IMAGE" >/dev/null 2>&1 || {
    log "pulling $SYNAPSE_IMAGE"; "$CONTAINER" pull -q "$SYNAPSE_IMAGE" >/dev/null; }
  log "image $SYNAPSE_IMAGE"
  log "digest $("$CONTAINER" image inspect --format '{{index .RepoDigests 0}}' "$SYNAPSE_IMAGE")"
}

# Runs the Synapse process directly as the (unprivileged, rootless) container
# user, so that it can read the private key of the certificate.
run_synapse() { # extra container args..., then the synapse arguments after --
  "$CONTAINER" run --network host --label "$PREFIX=1" \
    -v "$VOLUME:/data" -v "$STATE_DIR/conf:/conf:ro" -v "$STATE_DIR/certs:/certs:ro" \
    --entrypoint python "$@"
}

wait_ready() {
  log "waiting for Synapse"
  i=0
  while [ "$i" -lt 90 ]; do
    is_running || { "$CONTAINER" logs --tail 30 "$NAME" >&2; die "container exited"; }
    if curl -sf --cacert "$CA_FILE" "$BASE_URL/_matrix/client/versions" >/dev/null 2>&1; then
      return 0
    fi
    i=$((i + 1)); sleep 1
  done
  die "timeout waiting for Synapse"
}

# Registers a user with the shared secret (HMAC), inside the container: the
# password and the secret travel in the environment, never in an argument list.
register_user() { # name password
  "$CONTAINER" exec -i -e RU="$1" -e RP="$2" -e PORT="$MATRIX_PORT" "$NAME" python - <<'PY'
import hashlib, hmac, json, os, re, ssl, urllib.request
ctx = ssl.create_default_context(cafile="/certs/ca.crt")
base = "https://localhost:" + os.environ["PORT"] + "/_synapse/admin/v1/register"
secret = re.search(r'registration_shared_secret:\s*"([^"]+)"', open("/conf/homeserver.yaml").read()).group(1)
user, pw = os.environ["RU"], os.environ["RP"]
nonce = json.load(urllib.request.urlopen(base, context=ctx))["nonce"]
msg = hmac.new(secret.encode(), b"\x00".join(p.encode() for p in (nonce, user, pw, "notadmin")), hashlib.sha1).hexdigest()
body = json.dumps({"nonce": nonce, "username": user, "password": pw, "admin": False, "mac": msg}).encode()
req = urllib.request.Request(base, data=body, headers={"Content-Type": "application/json"})
try:
    urllib.request.urlopen(req, context=ctx)
except urllib.error.HTTPError as e:
    # 400 "User ID already taken" on a re-run is fine.
    if e.code != 400:
        raise
PY
}

# Creates the rooms of one pair of users once (the first owns them, the second
# joins): a group, a direct chat (a verification of a person runs in it) and an
# encrypted room. "secret" leaves out the group and the direct chat.
seed_pair() { # first second full|secret
  a=$1; b=$2; what=$3
  eval "apw=\$PW_$(upper "$a"); bpw=\$PW_$(upper "$b")"
  ta=$(login "$a" "$apw"); tb=$(login "$b" "$bpw")
  [ -n "$ta" ] && [ -n "$tb" ] || die "could not log in the seed users"
  ida="@$a:$SERVER_NAME"; idb="@$b:$SERVER_NAME"
  if [ "$(api GET "/_matrix/client/v3/joined_rooms" "$ta" | jq '.joined_rooms | length')" != 0 ]; then
    log "rooms of $a and $b exist"
  else
    log "creating rooms of $a and $b"
    api PUT "/_matrix/client/v3/profile/$ida/displayname" "$ta" -d "{\"displayname\":\"Demo $a\"}" >/dev/null
    api PUT "/_matrix/client/v3/profile/$idb/displayname" "$tb" -d "{\"displayname\":\"Demo $b\"}" >/dev/null
    mkroom() { # name encrypted(0|1) direct(0|1)
      body=$(jq -n --arg n "$1" --arg inv "$idb" --argjson enc "$2" --argjson dm "$3" '
        {name:$n, invite:[$inv], preset:"private_chat", is_direct:($dm==1)}
        + (if $enc==1 then {initial_state:[{type:"m.room.encryption",state_key:"",content:{algorithm:"m.megolm.v1.aes-sha2"}}]} else {} end)')
      api POST /_matrix/client/v3/createRoom "$ta" -d "$body" | jq -r '.room_id // empty'
    }
    join() { api POST "/_matrix/client/v3/join/$(printf '%s' "$1" | jq -sRr @uri)" "$tb" -d '{}' >/dev/null; }
    say() { # token room text
      api PUT "/_matrix/client/v3/rooms/$(printf '%s' "$2" | jq -sRr @uri)/send/m.room.message/$(openssl rand -hex 8)" "$1" \
        -d "$(jq -n --arg t "$3" '{msgtype:"m.text",body:$t}')" >/dev/null
    }
    if [ "$what" = full ]; then
      g=$(mkroom "Demo Group" 0 0); [ -n "$g" ] || die "could not create a room"; join "$g"
      for m in "Demo message one" "Demo message two" "Demo message three"; do say "$ta" "$g" "$m"; done
      dm=$(mkroom "Demo direct" 0 1); join "$dm"
      say "$tb" "$dm" "Hello from $b"
      # The one-to-one room is a direct chat for both accounts.
      api PUT "/_matrix/client/v3/user/$ida/account_data/m.direct" "$ta" -d "$(jq -n --arg o "$idb" --arg r "$dm" '{($o):[$r]}')" >/dev/null
      api PUT "/_matrix/client/v3/user/$idb/account_data/m.direct" "$tb" -d "$(jq -n --arg o "$ida" --arg r "$dm" '{($o):[$r]}')" >/dev/null
    fi
    e=$(mkroom "Demo Secret" 1 0); [ -n "$e" ] || die "could not create a room"; join "$e"
  fi
  api POST /_matrix/client/v3/logout "$ta" -d '{}' >/dev/null
  api POST /_matrix/client/v3/logout "$tb" -d '{}' >/dev/null
}

seed_data() {
  set -- $MATRIX_USERS
  [ -n "${2:-}" ] && seed_pair "$1" "$2" full
  [ -n "${4:-}" ] && seed_pair "$3" "$4" full
  return 0
}

cmd_up() {
  case $MATRIX_PORT in ''|*[!0-9]*) die "MATRIX_PORT must be numeric";; esac
  if has_container && ! owned container "$NAME"; then die "container $NAME exists but is not ours"; fi
  if ! has_container && command -v ss >/dev/null 2>&1 && ss -ltn "sport = :$MATRIX_PORT" | grep -q LISTEN; then
    die "port $MATRIX_PORT is already in use (set MATRIX_PORT)"
  fi
  mkdir -p "$STATE_DIR"; chmod 700 "$STATE_DIR"; : >"$MARKER"
  load_or_create_passwords
  ensure_image
  gen_certs
  gen_conf
  [ -f "$ENV_FILE" ] || write_env # keep passwords even if a later step fails

  if has_container; then
    is_running || { log "starting existing container"; "$CONTAINER" start "$NAME" >/dev/null; }
  else
    if "$CONTAINER" volume inspect "$VOLUME" >/dev/null 2>&1; then
      owned volume "$VOLUME" || die "volume $VOLUME exists but is not ours"
    fi
    "$CONTAINER" volume inspect "$VOLUME" >/dev/null 2>&1 || "$CONTAINER" volume create --label "$PREFIX=1" "$VOLUME" >/dev/null
    log "generating the signing key"
    run_synapse --rm "$SYNAPSE_IMAGE" -m synapse.app.homeserver --config-path /conf/homeserver.yaml --generate-keys >/dev/null 2>&1 ||
      die "could not generate the signing key"
    log "starting container $NAME on 127.0.0.1:$MATRIX_PORT"
    run_synapse -d --name "$NAME" "$SYNAPSE_IMAGE" -m synapse.app.homeserver --config-path /conf/homeserver.yaml >/dev/null
  fi
  wait_ready
  for u in $MATRIX_USERS; do
    U=$(upper "$u"); eval "pw=\$PW_$U"
    log "registering user $u"
    register_user "$u" "$pw"
  done
  seed_data
  write_env
  log "ready: $BASE_URL"
  log "env file: $ENV_FILE (mode 600); CA: $CA_FILE"
}

# ---- other commands ---------------------------------------------------------
cmd_down() {
  if has_container; then
    owned container "$NAME" || die "container $NAME is not ours, not touching it"
    log "removing container $NAME"
    "$CONTAINER" rm -f "$NAME" >/dev/null
  fi
  if "$CONTAINER" volume inspect "$VOLUME" >/dev/null 2>&1; then
    owned volume "$VOLUME" || die "volume $VOLUME is not ours, not touching it"
    log "removing volume $VOLUME"
    "$CONTAINER" volume rm -f "$VOLUME" >/dev/null
  fi
  if [ -d "$STATE_DIR" ]; then
    [ -f "$MARKER" ] || die "$STATE_DIR has no marker file, not removing it"
    log "removing $STATE_DIR"
    rm -rf "$STATE_DIR"
  fi
  log "down"
}

cmd_status() {
  if has_container && owned container "$NAME"; then
    log "container: $("$CONTAINER" container inspect --format '{{.State.Status}}' "$NAME")"
  else
    log "container: absent"
  fi
  if [ -f "$CA_FILE" ]; then
    curl -sS --cacert "$CA_FILE" --max-time 5 "$BASE_URL/_matrix/client/versions" 2>&1 | head -c 300 || true
    echo
  fi
  [ -f "$ENV_FILE" ] && log "env file: $ENV_FILE" || log "env file: absent"
  return 0
}

cmd_env() { [ -f "$ENV_FILE" ] || die "no env file; run '$0 up'"; echo "$ENV_FILE"; }
cmd_logs() { has_container || die "container is absent"; "$CONTAINER" logs "$@" "$NAME"; }

case ${1:-} in
  up) cmd_up ;;
  down) cmd_down ;;
  status) cmd_status ;;
  env) cmd_env ;;
  logs) shift; cmd_logs "$@" ;;
  pull) ensure_image ;;
  *) echo "usage: $0 up|down|status|env|logs|pull" >&2; exit 2 ;;
esac
