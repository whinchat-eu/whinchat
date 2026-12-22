#!/usr/bin/env bash
# Local Mattermost test instance for the integration tests of the `teamserver` backend.
#
#   scripts/teamserver-instance.sh up|down|status|env|logs
#
# - two containers: PostgreSQL and Mattermost (Team Edition), both on host networking and
#   bound to 127.0.0.1 only (the same reason as in matrix-instance.sh: no tun device, no
#   bridge, no NAT needed for rootless podman)
# - TLS is served by Mattermost itself with a self-signed CA and server certificate generated
#   into the state directory (default: ${CARGO_TARGET_DIR:-<repo>/target}/teamserver-instance); the CA is never
#   installed into any trust store, and its key is deleted after signing
# - no outgoing connection from the server: no diagnostics, no security fix alerts, no
#   plugins or marketplace, no link previews, no gravatar, no push notifications
# - synthetic users (random passwords, written to an env file with mode 600), one team and
#   one public channel, made with `mmctl --local` inside the container (the local socket,
#   no token needed)
# - containers, volume and state directory are named/labelled "whinchat-teamserver-test"
#
# Variables (all optional):
#   CONTAINER=podman|docker       container engine (default: podman)
#   TEAMSERVER_PORT=18065         HTTPS port of Mattermost on 127.0.0.1 (PostgreSQL uses +1)
#   TEAMSERVER_STATE_DIR=...      state directory (default: ${CARGO_TARGET_DIR:-<repo>/target}/teamserver-instance)
#   TEAMSERVER_PREFIX=...         name of the containers, volume and label (default:
#                                 whinchat-teamserver-test), to run a second instance
#   MM_IMAGE, PG_IMAGE            the images (pinned; see below)
#   TEAMSERVER_USERS              default: alice bob carol
set -eu

PREFIX=${TEAMSERVER_PREFIX:-whinchat-teamserver-test}
CONTAINER=${CONTAINER:-podman}
MM_PORT=${TEAMSERVER_PORT:-18065}
PG_PORT=$((MM_PORT + 1))
MM_IMAGE=${MM_IMAGE:-docker.io/mattermost/mattermost-team-edition:12.2.1}
PG_IMAGE=${PG_IMAGE:-docker.io/library/postgres:19}
USERS=${TEAMSERVER_USERS:-alice bob carol}
TEAM=demo
TEAM_TITLE="Demo Team"
CHANNEL=general-talk
# The user id the Mattermost image runs as (`exec --user mattermost` does not resolve it).
MM_UID=2000

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
STATE_DIR=${TEAMSERVER_STATE_DIR:-${CARGO_TARGET_DIR:-$REPO_DIR/target}/teamserver-instance}
ENV_FILE=$STATE_DIR/teamserver.env
CA_FILE=$STATE_DIR/certs/ca.crt
SECRET_FILE=$STATE_DIR/db.secret
MARKER=$STATE_DIR/.$PREFIX
NAME=$PREFIX-app
DB_NAME=$PREFIX-db
VOLUME=$PREFIX-data
BASE_URL=https://localhost:$MM_PORT

die() { echo "error: $*" >&2; exit 1; }
log() { echo "[$PREFIX] $*"; }

need() { command -v "$1" >/dev/null 2>&1 || die "missing tool: $1"; }
need "$CONTAINER"; need curl; need openssl

has_container() { "$CONTAINER" container inspect "$1" >/dev/null 2>&1; }
is_running() { [ "$("$CONTAINER" container inspect --format '{{.State.Running}}' "$1" 2>/dev/null || true)" = true ]; }
# Only touch resources that carry our label.
owned() {
  case $1 in container) _f='{{index .Config.Labels "'$PREFIX'"}}';; *) _f='{{index .Labels "'$PREFIX'"}}';; esac
  [ "$("$CONTAINER" "$1" inspect --format "$_f" "$2" 2>/dev/null || true)" = 1 ]
}

rand_pw() { openssl rand -base64 48 | tr -dc 'A-Za-z0-9' | cut -c1-28; }
upper() { printf '%s' "$1" | tr 'a-z' 'A-Z'; }
mmctl() { "$CONTAINER" exec --user "$MM_UID" "$NAME" /mattermost/bin/mmctl --local "$@"; }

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
  # The server runs as an unprivileged user of the container, which must read the key: a
  # throw-away key in a mode 700 directory, valid for 14 days, for 127.0.0.1 only.
  chmod 644 "$d"/*.key "$d"/*.crt
}

# ---- env file ---------------------------------------------------------------
write_env() {
  umask 077
  {
    echo "# $PREFIX instance; generated, do not commit"
    echo "WHINCHAT_TEAMSERVER_URL=$BASE_URL"
    echo "WHINCHAT_TEAMSERVER_CA=$CA_FILE"
    echo "WHINCHAT_TEAMSERVER_TEAM=$TEAM"
    echo "WHINCHAT_TEAMSERVER_CHANNEL=$CHANNEL"
    echo "WHINCHAT_TEAMSERVER_USERS=$(echo "$USERS" | tr ' ' ',')"
    for u in $USERS; do
      U=$(upper "$u")
      eval "pw=\${PW_$U:-}"
      echo "WHINCHAT_TEAMSERVER_${U}_USER=$u"
      echo "WHINCHAT_TEAMSERVER_${U}_PASSWORD=$pw"
    done
  } >"$ENV_FILE.tmp"
  chmod 600 "$ENV_FILE.tmp"
  mv "$ENV_FILE.tmp" "$ENV_FILE"
}

load_or_create_passwords() {
  if [ -f "$ENV_FILE" ]; then
    for u in $USERS; do
      U=$(upper "$u")
      pw=$(sed -n "s/^WHINCHAT_TEAMSERVER_${U}_PASSWORD=//p" "$ENV_FILE")
      [ -n "$pw" ] || die "$ENV_FILE has no password for $u; run '$0 down' first"
      eval "PW_$U=\$pw"
    done
  else
    for u in $USERS; do
      U=$(upper "$u"); eval "PW_$U=$(rand_pw)"
    done
  fi
  if [ -f "$SECRET_FILE" ]; then DB_PW=$(cat "$SECRET_FILE"); else DB_PW=$(rand_pw); fi
}

ensure_image() {
  for img in "$PG_IMAGE" "$MM_IMAGE"; do
    "$CONTAINER" image inspect "$img" >/dev/null 2>&1 || {
      log "pulling $img"; "$CONTAINER" pull -q "$img" >/dev/null; }
    log "image $img"
    log "digest $("$CONTAINER" image inspect --format '{{index .RepoDigests 0}}' "$img")"
  done
}

wait_ready() {
  log "waiting for Mattermost (the first start migrates the database)"
  i=0
  while [ "$i" -lt 180 ]; do
    is_running "$NAME" || { "$CONTAINER" logs --tail 30 "$NAME" >&2; die "container exited"; }
    if curl -sf --cacert "$CA_FILE" "$BASE_URL/api/v4/system/ping" >/dev/null 2>&1; then
      return 0
    fi
    i=$((i + 1)); sleep 1
  done
  die "timeout waiting for Mattermost"
}

wait_database() {
  i=0
  while [ "$i" -lt 60 ]; do
    "$CONTAINER" exec "$DB_NAME" pg_isready -h 127.0.0.1 -p "$PG_PORT" -U mmuser >/dev/null 2>&1 && return 0
    i=$((i + 1)); sleep 1
  done
  die "timeout waiting for PostgreSQL"
}

seed() {
  if mmctl team list 2>/dev/null | grep -qx "$TEAM"; then
    log "team $TEAM exists"
    return 0
  fi
  for u in $USERS; do
    U=$(upper "$u"); eval "pw=\$PW_$U"
    log "creating user $u"
    mmctl user create --email "$u@example.invalid" --username "$u" --password "$pw" >/dev/null
  done
  log "creating team $TEAM and channel $CHANNEL"
  mmctl team create --name "$TEAM" --display-name "$TEAM_TITLE" >/dev/null
  # shellcheck disable=SC2086
  mmctl team users add "$TEAM" $USERS >/dev/null
  mmctl channel create --team "$TEAM" --name "$CHANNEL" --display-name "General Talk" >/dev/null
  # shellcheck disable=SC2086
  mmctl channel users add "$TEAM:$CHANNEL" $USERS >/dev/null
}

cmd_up() {
  case $MM_PORT in ''|*[!0-9]*) die "TEAMSERVER_PORT must be numeric";; esac
  for c in "$NAME" "$DB_NAME"; do
    if has_container "$c" && ! owned container "$c"; then die "container $c exists but is not ours"; fi
  done
  if ! has_container "$NAME" && command -v ss >/dev/null 2>&1; then
    for p in "$MM_PORT" "$PG_PORT"; do
      ss -ltn "sport = :$p" | grep -q LISTEN && die "port $p is already in use (set TEAMSERVER_PORT)"
    done
  fi
  mkdir -p "$STATE_DIR"; chmod 700 "$STATE_DIR"; : >"$MARKER"
  load_or_create_passwords
  ensure_image
  gen_certs
  umask 077; printf '%s' "$DB_PW" >"$SECRET_FILE"
  [ -f "$ENV_FILE" ] || write_env # keep passwords even if a later step fails

  if "$CONTAINER" volume inspect "$VOLUME" >/dev/null 2>&1; then
    owned volume "$VOLUME" || die "volume $VOLUME exists but is not ours"
  else
    "$CONTAINER" volume create --label "$PREFIX=1" "$VOLUME" >/dev/null
  fi
  if has_container "$DB_NAME"; then
    is_running "$DB_NAME" || "$CONTAINER" start "$DB_NAME" >/dev/null
  else
    log "starting $DB_NAME on 127.0.0.1:$PG_PORT"
    "$CONTAINER" run -d --network host --label "$PREFIX=1" --name "$DB_NAME" \
      -e POSTGRES_USER=mmuser -e POSTGRES_DB=mattermost -e POSTGRES_PASSWORD="$DB_PW" \
      -v "$VOLUME:/var/lib/postgresql" "$PG_IMAGE" \
      -c listen_addresses=127.0.0.1 -c "port=$PG_PORT" >/dev/null
  fi
  wait_database
  if has_container "$NAME"; then
    is_running "$NAME" || { log "starting existing container"; "$CONTAINER" start "$NAME" >/dev/null; }
  else
    log "starting container $NAME on 127.0.0.1:$MM_PORT"
    "$CONTAINER" run -d --network host --label "$PREFIX=1" --name "$NAME" \
      -v "$STATE_DIR/certs:/certs:ro" \
      -e MM_SQLSETTINGS_DRIVERNAME=postgres \
      -e "MM_SQLSETTINGS_DATASOURCE=postgres://mmuser:$DB_PW@127.0.0.1:$PG_PORT/mattermost?sslmode=disable&connect_timeout=10" \
      -e "MM_SERVICESETTINGS_LISTENADDRESS=127.0.0.1:$MM_PORT" \
      -e "MM_SERVICESETTINGS_SITEURL=$BASE_URL" \
      -e MM_SERVICESETTINGS_CONNECTIONSECURITY=TLS \
      -e MM_SERVICESETTINGS_TLSCERTFILE=/certs/server.crt \
      -e MM_SERVICESETTINGS_TLSKEYFILE=/certs/server.key \
      -e MM_SERVICESETTINGS_ENABLELOCALMODE=true \
      -e MM_LOGSETTINGS_ENABLEDIAGNOSTICS=false \
      -e MM_SERVICESETTINGS_ENABLESECURITYFIXALERT=false \
      -e MM_PLUGINSETTINGS_ENABLE=false \
      -e MM_PLUGINSETTINGS_ENABLEMARKETPLACE=false \
      -e MM_PLUGINSETTINGS_ENABLEREMOTEMARKETPLACE=false \
      -e MM_ANNOUNCEMENTSETTINGS_ADMINNOTICESENABLED=false \
      -e MM_ANNOUNCEMENTSETTINGS_USERNOTICESENABLED=false \
      -e MM_SERVICESETTINGS_ENABLEGIFPICKER=false \
      -e MM_SERVICESETTINGS_ENABLELINKPREVIEWS=false \
      -e MM_SERVICESETTINGS_ENABLEGRAVATAR=false \
      -e MM_EMAILSETTINGS_SENDPUSHNOTIFICATIONS=false \
      "$MM_IMAGE" >/dev/null
  fi
  wait_ready
  seed
  write_env
  log "ready: $BASE_URL"
  log "env file: $ENV_FILE (mode 600); CA: $CA_FILE"
}

cmd_down() {
  for c in "$NAME" "$DB_NAME"; do
    if has_container "$c"; then
      owned container "$c" || die "container $c is not ours, not touching it"
      log "removing container $c"
      "$CONTAINER" rm -f "$c" >/dev/null
    fi
  done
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
  for c in "$DB_NAME" "$NAME"; do
    if has_container "$c" && owned container "$c"; then
      log "$c: $("$CONTAINER" container inspect --format '{{.State.Status}}' "$c")"
    else
      log "$c: absent"
    fi
  done
  if [ -f "$CA_FILE" ]; then
    curl -sS --cacert "$CA_FILE" --max-time 5 "$BASE_URL/api/v4/system/ping" 2>&1 | head -c 300 || true
    echo
  fi
  [ -f "$ENV_FILE" ] && log "env file: $ENV_FILE" || log "env file: absent"
  return 0
}

cmd_env() { [ -f "$ENV_FILE" ] || die "no env file; run '$0 up'"; echo "$ENV_FILE"; }
cmd_logs() { has_container "$NAME" || die "container is absent"; "$CONTAINER" logs "$@" "$NAME"; }

case ${1:-} in
  up) cmd_up ;;
  down) cmd_down ;;
  status) cmd_status ;;
  env) cmd_env ;;
  logs) shift; cmd_logs "$@" ;;
  *) echo "usage: $0 up|down|status|env|logs" >&2; exit 2 ;;
esac
