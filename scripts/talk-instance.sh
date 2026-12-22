#!/usr/bin/env bash
# Local Nextcloud + Talk (spreed) test instance for integration tests.
#
#   scripts/talk-instance.sh up|down|status|env|logs|unthrottle|prepare
#
# - one container (official nextcloud image, Apache with TLS), SQLite
# - bound to 127.0.0.1 only; self-signed CA + server certificate are generated
#   into the state directory (default: ${CARGO_TARGET_DIR:-<repo>/target}/talk-instance), never
#   installed into any trust store
# - synthetic users with random passwords, written to an env file (mode 600)
# - container, volume and state directory are named/labelled "whinchat-talk-test"
#
# Variables (all optional):
#   CONTAINER=podman|docker   container engine (default: podman)
#   TALK_PREFIX=whinchat-talk-test  name and label of container, volume, marker (use another to run a second instance)
#   TALK_PORT=8443            HTTPS port on 127.0.0.1
#   TALK_STATE_DIR=...        state directory (default: ${CARGO_TARGET_DIR:-<repo>/target}/talk-instance)
#   TALK_BRUTEFORCE=on|off    Nextcloud brute-force protection (default: on)
#   NEXTCLOUD_IMAGE, TALK_USERS
#
# Host networking is used on purpose: it needs no tun device, bridge or NAT
# (rootless podman networking is unavailable on some machines) and the only
# listener is Apache on 127.0.0.1:$TALK_PORT inside the host's loopback.
#
# The test scripts run `up` in a network namespace with only a loopback (scripts/lib/egress.sh).
# `prepare` runs before, with network: it pulls the image, installs Nextcloud and the Talk app
# (from the app store) into the volume and removes the container again; `up` then starts a new
# one on that volume, which needs no network.
set -eu

PREFIX=${TALK_PREFIX:-whinchat-talk-test}
CONTAINER=${CONTAINER:-podman}
TALK_PORT=${TALK_PORT:-8443}
NEXTCLOUD_IMAGE=${NEXTCLOUD_IMAGE:-docker.io/library/nextcloud:34.0.7-apache}
TALK_USERS=${TALK_USERS:-alice bob}
TALK_BRUTEFORCE=${TALK_BRUTEFORCE:-on}

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
STATE_DIR=${TALK_STATE_DIR:-${CARGO_TARGET_DIR:-$REPO_DIR/target}/talk-instance}
ENV_FILE=$STATE_DIR/talk.env
CA_FILE=$STATE_DIR/certs/ca.crt
MARKER=$STATE_DIR/.$PREFIX
NAME=$PREFIX-nc
VOLUME=$PREFIX-data
BASE_URL=https://localhost:$TALK_PORT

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

occ() { "$CONTAINER" exec -u 33 "$NAME" php occ "$@"; }

# api METHOD PATH USER PASSWORD [curl args...]; credentials never appear in argv.
api() {
  _m=$1; _p=$2; _u=$3; _pw=$4; shift 4
  printf 'user = "%s:%s"\n' "$_u" "$_pw" |
    curl -sS -K - --cacert "$CA_FILE" -X "$_m" -H 'OCS-APIRequest: true' -H 'Accept: application/json' \
      "$@" "$BASE_URL$_p"
}

rand_pw() { openssl rand -base64 48 | tr -dc 'A-Za-z0-9' | cut -c1-28; }

upper() { printf '%s' "$1" | tr 'a-z' 'A-Z'; }

# ---- certificates -----------------------------------------------------------
gen_certs() {
  d=$STATE_DIR/certs
  [ -f "$d/server.crt" ] && return 0
  log "generating self-signed CA and server certificate in $d"
  mkdir -p "$d"
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 14 \
    -subj "/CN=$PREFIX test CA" -addext 'basicConstraints=critical,CA:TRUE,pathlen:0' \
    -addext 'keyUsage=critical,keyCertSign,cRLSign' \
    -keyout "$d/ca.key" -out "$d/ca.crt" 2>/dev/null
  openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
    -subj "/CN=localhost" -keyout "$d/server.key" -out "$d/server.csr" 2>/dev/null
  printf '%s\n' 'basicConstraints=CA:FALSE' 'keyUsage=critical,digitalSignature' \
    'extendedKeyUsage=serverAuth' 'subjectAltName=DNS:localhost,IP:127.0.0.1' >"$d/ext.cnf"
  openssl x509 -req -in "$d/server.csr" -CA "$d/ca.crt" -CAkey "$d/ca.key" -CAcreateserial \
    -days 14 -extfile "$d/ext.cnf" -out "$d/server.crt" 2>/dev/null
  rm -f "$d/server.csr" "$d/ext.cnf" "$d/ca.srl" "$d/ca.key" # the CA key is not needed after signing
  chmod 600 "$d"/*.key
  chmod 644 "$d"/*.crt
}

gen_apache_conf() {
  d=$STATE_DIR/conf
  mkdir -p "$d"
  cat >"$d/ports.conf" <<EOF
LoadModule ssl_module /usr/lib/apache2/modules/mod_ssl.so
Listen 127.0.0.1:$TALK_PORT https
EOF
  cat >"$d/000-default.conf" <<EOF
<VirtualHost 127.0.0.1:$TALK_PORT>
	ServerName localhost
	DocumentRoot /var/www/html
	SSLEngine on
	SSLCertificateFile /certs/server.crt
	SSLCertificateKeyFile /certs/server.key
	ErrorLog \${APACHE_LOG_DIR}/error.log
	CustomLog \${APACHE_LOG_DIR}/access.log combined
</VirtualHost>
EOF
  chmod 644 "$d"/*.conf
}

# ---- env file ---------------------------------------------------------------
write_env() {
  umask 077
  {
    echo "# $PREFIX instance; generated, do not commit"
    echo "WHINCHAT_TALK_URL=$BASE_URL"
    echo "WHINCHAT_TALK_CA=$CA_FILE"
    echo "WHINCHAT_TALK_USERS=$(echo "$TALK_USERS" | tr ' ' ',')"
    for u in $TALK_USERS; do
      U=$(upper "$u")
      eval "pw=\${PW_$U:-}; ap=\${APP_$U:-}"
      echo "WHINCHAT_TALK_${U}_USER=$u"
      echo "WHINCHAT_TALK_${U}_PASSWORD=$pw"
      echo "WHINCHAT_TALK_${U}_APP_PASSWORD=$ap"
    done
  } >"$ENV_FILE.tmp"
  chmod 600 "$ENV_FILE.tmp"
  mv "$ENV_FILE.tmp" "$ENV_FILE"
}

load_or_create_passwords() {
  if [ -f "$ENV_FILE" ]; then
    for u in $TALK_USERS; do
      U=$(upper "$u")
      pw=$(sed -n "s/^WHINCHAT_TALK_${U}_PASSWORD=//p" "$ENV_FILE")
      ap=$(sed -n "s/^WHINCHAT_TALK_${U}_APP_PASSWORD=//p" "$ENV_FILE")
      [ -n "$pw" ] || die "$ENV_FILE has no password for $u; run '$0 down' first"
      eval "PW_$U=\$pw; APP_$U=\$ap"
    done
  else
    for u in $TALK_USERS; do
      U=$(upper "$u"); eval "PW_$U=$(rand_pw); APP_$U="
    done
  fi
}

# ---- up ---------------------------------------------------------------------
ensure_image() {
  "$CONTAINER" image inspect "$NEXTCLOUD_IMAGE" >/dev/null 2>&1 || {
    log "pulling $NEXTCLOUD_IMAGE"; "$CONTAINER" pull -q "$NEXTCLOUD_IMAGE" >/dev/null; }
  log "image $NEXTCLOUD_IMAGE"
  log "digest $("$CONTAINER" image inspect --format '{{index .RepoDigests 0}}' "$NEXTCLOUD_IMAGE")"
}

wait_ready() {
  log "waiting for Nextcloud (first start installs; takes 1-3 minutes)"
  i=0
  while [ "$i" -lt 180 ]; do
    is_running || { "$CONTAINER" logs --tail 30 "$NAME" >&2; die "container exited"; }
    if curl -sf --cacert "$CA_FILE" "$BASE_URL/status.php" 2>/dev/null | jq -e '.installed == true and .maintenance == false' >/dev/null 2>&1; then
      return 0
    fi
    i=$((i + 1)); sleep 2
  done
  die "timeout waiting for Nextcloud"
}

provision() {
  log "configuring Nextcloud"
  occ config:system:set trusted_domains 0 --value="localhost:$TALK_PORT" >/dev/null
  occ config:system:set trusted_domains 1 --value="127.0.0.1:$TALK_PORT" >/dev/null
  occ config:system:set overwrite.cli.url --value="$BASE_URL/" >/dev/null
  occ config:system:set overwritehost --value="localhost:$TALK_PORT" >/dev/null
  occ config:system:set overwriteprotocol --value=https >/dev/null
  occ config:system:set debug --type=boolean --value=false >/dev/null
  if [ "$TALK_BRUTEFORCE" = off ]; then
    occ config:system:set auth.bruteforce.protection.enabled --type=boolean --value=false >/dev/null
  else
    occ config:system:delete auth.bruteforce.protection.enabled >/dev/null 2>&1 || true
  fi
  # No HaveIBeenPwned lookups (network) for synthetic passwords.
  occ app:disable password_policy >/dev/null 2>&1 || true
  if ! occ app:list --output=json | jq -e '.enabled.spreed' >/dev/null; then
    log "installing Talk (spreed) from the Nextcloud app store"
    occ app:install spreed >/dev/null
  fi
  occ app:enable spreed >/dev/null 2>&1 || true
  log "Talk version $(occ app:list --output=json | jq -r '.enabled.spreed')"
  # Set after the app store install, which needs the network.
  offline

  for u in $TALK_USERS; do
    U=$(upper "$u"); eval "pw=\$PW_$U"
    if ! occ user:info "$u" >/dev/null 2>&1; then
      log "creating user $u"
      OC_PASS=$pw "$CONTAINER" exec -u 33 -e OC_PASS "$NAME" php occ user:add \
        --password-from-env --display-name="Demo $u" "$u" >/dev/null
    fi
    occ user:setting "$u" settings email "$u@example.invalid" >/dev/null
    # The default calendar is made on a first web login, which no seeded user has done;
    # the calendar tests need it (an existing one is left alone).
    occ dav:create-calendar "$u" personal >/dev/null 2>&1 || true
    eval "ap=\${APP_$U:-}"
    if [ -z "$ap" ]; then
      ap=$(OC_PASS=$pw "$CONTAINER" exec -u 33 -e OC_PASS "$NAME" php occ user:auth-tokens:add \
        --password-from-env --name "$PREFIX" "$u" | tail -n 1)
      [ -n "$ap" ] || die "no app password for $u"
      eval "APP_$U=\$ap"
    fi
  done
}

# Create a room (idempotent by name); prints "<token> new|old".
ensure_room() { # owner ownerpw type name [invitee...]
  o=$1; opw=$2; t=$3; n=$4; shift 4
  tok=$(api GET /ocs/v2.php/apps/spreed/api/v4/room "$o" "$opw" | jq -r --arg n "$n" '.ocs.data[] | select(.displayName == $n) | .token' | head -n 1)
  if [ -z "$tok" ]; then
    tok=$(api POST /ocs/v2.php/apps/spreed/api/v4/room "$o" "$opw" \
      --data-urlencode "roomType=$t" --data-urlencode "roomName=$n" | jq -r '.ocs.data.token')
    for inv in "$@"; do
      api POST "/ocs/v2.php/apps/spreed/api/v4/room/$tok/participants" "$o" "$opw" \
        --data-urlencode "newParticipant=$inv" --data-urlencode source=users >/dev/null
    done
    printf '%s new' "$tok"
  else
    printf '%s old' "$tok"
  fi
}

seed_data() {
  set -- $TALK_USERS
  a=$1; b=${2:-}
  [ -n "$b" ] || return 0
  eval "apw=\$PW_$(upper "$a")"
  log "creating rooms and messages"
  set -- $(ensure_room "$a" "$apw" 2 "Demo Group" "$b")
  t=$1
  if [ "$2" = new ]; then
    for m in "Demo message one" "Demo message two" "Demo message three"; do
      api POST "/ocs/v2.php/apps/spreed/api/v1/chat/$t" "$a" "$apw" --data-urlencode "message=$m" >/dev/null
    done
  fi
  set -- $(ensure_room "$a" "$apw" 3 "Demo Public")
  if [ "$2" = new ]; then
    api POST "/ocs/v2.php/apps/spreed/api/v1/chat/$1" "$a" "$apw" \
      --data-urlencode "message=Welcome to the demo room" >/dev/null
  fi
  # one-to-one: Talk reuses the existing room, so this is idempotent
  api POST /ocs/v2.php/apps/spreed/api/v4/room "$a" "$apw" --data-urlencode roomType=1 \
    --data-urlencode "invite=$b" --data-urlencode source=users >/dev/null
  return 0
}

cmd_up() {
  case $TALK_PORT in ''|*[!0-9]*) die "TALK_PORT must be numeric";; esac
  if has_container && ! owned container "$NAME"; then die "container $NAME exists but is not ours"; fi
  if ! has_container && command -v ss >/dev/null 2>&1 && ss -ltn "sport = :$TALK_PORT" | grep -q LISTEN; then
    die "port $TALK_PORT is already in use (set TALK_PORT)"
  fi
  mkdir -p "$STATE_DIR"; chmod 700 "$STATE_DIR"; : >"$MARKER"
  load_or_create_passwords
  ensure_image
  gen_certs
  gen_apache_conf
  [ -f "$ENV_FILE" ] || write_env # keep passwords even if a later step fails

  if has_container; then
    is_running || { log "starting existing container"; "$CONTAINER" start "$NAME" >/dev/null; }
  else
    if "$CONTAINER" volume inspect "$VOLUME" >/dev/null 2>&1; then
      owned volume "$VOLUME" || die "volume $VOLUME exists but is not ours"
    fi
    run_container
  fi
  wait_ready
  provision
  seed_data
  write_env
  log "ready: $BASE_URL"
  log "env file: $ENV_FILE (mode 600); CA: $CA_FILE"
}

run_container() {
    # The admin password is only needed by the installer and is not stored.
    ADMIN_PW=$(rand_pw)
    "$CONTAINER" volume inspect "$VOLUME" >/dev/null 2>&1 || "$CONTAINER" volume create --label "$PREFIX=1" "$VOLUME" >/dev/null
    log "starting container $NAME on 127.0.0.1:$TALK_PORT"
    NEXTCLOUD_ADMIN_PASSWORD=$ADMIN_PW "$CONTAINER" run -d --name "$NAME" --network host \
      --label "$PREFIX=1" \
      -v "$VOLUME:/var/www/html" \
      -v "$STATE_DIR/conf/ports.conf:/etc/apache2/ports.conf:ro" \
      -v "$STATE_DIR/conf/000-default.conf:/etc/apache2/sites-enabled/000-default.conf:ro" \
      -v "$STATE_DIR/certs:/certs:ro" \
      -e SQLITE_DATABASE=nextcloud -e NEXTCLOUD_ADMIN_USER=admin -e NEXTCLOUD_ADMIN_PASSWORD \
      -e "NEXTCLOUD_TRUSTED_DOMAINS=localhost:$TALK_PORT 127.0.0.1:$TALK_PORT" \
      -e OVERWRITEPROTOCOL=https -e "OVERWRITEHOST=localhost:$TALK_PORT" \
      -e "OVERWRITECLIURL=$BASE_URL/" \
      "$NEXTCLOUD_IMAGE" >/dev/null
}

# Nextcloud and the Talk app into the volume (needs the app store), then no container.
cmd_prepare() {
  if has_container; then
    owned container "$NAME" || die "container $NAME exists but is not ours"
    die "container $NAME exists already; run '$0 down' first"
  fi
  if "$CONTAINER" volume inspect "$VOLUME" >/dev/null 2>&1; then
    owned volume "$VOLUME" || die "volume $VOLUME exists but is not ours"
  fi
  if command -v ss >/dev/null 2>&1 && ss -ltn "sport = :$TALK_PORT" | grep -q LISTEN; then
    die "port $TALK_PORT is already in use (set TALK_PORT)"
  fi
  mkdir -p "$STATE_DIR"; chmod 700 "$STATE_DIR"; : >"$MARKER"
  ensure_image
  gen_certs
  gen_apache_conf
  run_container
  wait_ready
  if ! occ app:list --output=json | jq -e '.enabled.spreed' >/dev/null; then
    log "installing Talk (spreed) from the Nextcloud app store"
    occ app:install spreed >/dev/null
  fi
  offline
  log "prepared: Talk $(occ app:list --output=json | jq -r '.enabled.spreed'); removing the container"
  "$CONTAINER" stop -t 30 "$NAME" >/dev/null
  "$CONTAINER" rm -f "$NAME" >/dev/null
}

# Nothing that calls home: no app store, no update check, no news, no STUN server of
# nextcloud.com (without this Talk hands out stun.nextcloud.com to every call).
offline() {
  occ config:system:set has_internet_connection --type=boolean --value=false >/dev/null
  occ config:system:set appstoreenabled --type=boolean --value=false >/dev/null
  occ config:system:set updatechecker --type=boolean --value=false >/dev/null
  for a in nextcloud_announcements updatenotification survey_client support; do
    occ app:disable "$a" >/dev/null 2>&1 || true
  done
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
    curl -sS --cacert "$CA_FILE" --max-time 5 "$BASE_URL/status.php" 2>&1 || true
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
  unthrottle) occ security:bruteforce:reset 127.0.0.1 ;; # after repeated failed logins
  prepare) cmd_prepare ;;
  *) echo "usage: $0 up|down|status|env|logs|unthrottle|prepare" >&2; exit 2 ;;
esac
