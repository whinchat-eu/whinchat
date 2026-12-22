# shellcheck shell=sh
# Sourced by scripts/call-integration.sh when CALL_INTEROP is set (after Synapse, coturn and, with
# CALL_TALK, Nextcloud are up): Element Web on the loopback, the browser image, and the settings
# the interop tests read. Everything it starts carries the label "$PREFIX=1" (the script's cleanup
# removes it).
ELEMENT_IMAGE=${ELEMENT_IMAGE:-docker.io/vectorim/element-web:v1.12.38}
BROWSER_IMAGE=${INTEROP_BROWSER_IMAGE:-localhost/whinchat-interop-browser:trixie}

if ! "$CONTAINER" image exists "$BROWSER_IMAGE" >/dev/null 2>&1; then
  echo "[$PREFIX] building $BROWSER_IMAGE (Debian packages only)"
  # Without a systemd user session buildah cannot use the systemd cgroup manager.
  "$CONTAINER" ${CONTAINER_BUILD_FLAGS:---cgroup-manager=cgroupfs} build --network host -q \
    -t "$BROWSER_IMAGE" "$SCRIPT_DIR/interop" >/dev/null
fi
"$CONTAINER" image exists "$ELEMENT_IMAGE" >/dev/null 2>&1 || "$CONTAINER" pull -q "$ELEMENT_IMAGE" >/dev/null

ELEMENT_PORT=$(free_port)
mkdir -p "$STATE_DIR/element"
matrix_url=$(sed -n 's/^WHINCHAT_MATRIX_URL=//p' "$WHINCHAT_MATRIX_ENV")
# A DM of two uses Element's own one-to-one calls (m.call.*); Element Call (MatrixRTC) needs a
# LiveKit service that this test does not have, so it is switched off: no other call stack to pick.
jq -n --arg hs "$matrix_url" '{
  default_server_config: {"m.homeserver": {base_url: $hs, server_name: "localhost"}},
  disable_custom_urls: true, disable_guests: true, disable_3pid_login: true,
  brand: "Element", show_labs_settings: false, default_theme: "light",
  element_call: {disable: true},
  setting_defaults: {"UIFeature.Feedback": false, "UIFeature.registration": false}
}' >"$STATE_DIR/element/config.json"
chmod 644 "$STATE_DIR/element/config.json"
echo "[$PREFIX] starting Element Web ($ELEMENT_IMAGE) on 127.0.0.1:$ELEMENT_PORT"
"$CONTAINER" run -d --rm --name "$PREFIX-element-$$" --label "$PREFIX=1" --network host \
  -e ELEMENT_WEB_PORT="$ELEMENT_PORT" \
  -v "$STATE_DIR/element/config.json:/app/config.json:ro" \
  -v "$SCRIPT_DIR/interop/element-nginx.conf.template:/etc/nginx/templates/default.conf.template:ro" \
  "$ELEMENT_IMAGE" >/dev/null
i=0
until curl -sf "http://127.0.0.1:$ELEMENT_PORT/config.json" >/dev/null 2>&1; do
  i=$((i + 1)); [ "$i" -lt 60 ] || die "Element Web did not come up"
  sleep 0.5
done
echo "[$PREFIX] Element Web $(curl -sf "http://127.0.0.1:$ELEMENT_PORT/version")"

if [ -n "${WHINCHAT_TALK_ENV:-}" ]; then
  # Talk lists a one-to-one conversation for the invited person only after a first message.
  talk_url=$(sed -n 's/^WHINCHAT_TALK_URL=//p' "$WHINCHAT_TALK_ENV")
  talk_ca=$(sed -n 's/^WHINCHAT_TALK_CA=//p' "$WHINCHAT_TALK_ENV")
  talk_auth=$(sed -n 's/^WHINCHAT_TALK_ALICE_USER=//p' "$WHINCHAT_TALK_ENV"):$(sed -n 's/^WHINCHAT_TALK_ALICE_APP_PASSWORD=//p' "$WHINCHAT_TALK_ENV")
  talk_api() { # path [curl args]; the credentials go through stdin
    _p=$1; shift
    printf 'user = "%s"\n' "$talk_auth" | curl -sS -K - --cacert "$talk_ca" -H 'OCS-APIRequest: true' \
      -H 'Accept: application/json' "$@" "$talk_url$_p"
  }
  # The first-run wizard's dialog would stand in front of the call buttons.
  "$CONTAINER" exec -u 33 "$PREFIX-talk-nc" php occ app:disable firstrunwizard >/dev/null 2>&1 || true
  one=$(talk_api /ocs/v2.php/apps/spreed/api/v4/room | jq -r '[.ocs.data[] | select(.type == 1)][0].token')
  [ -n "$one" ] && [ "$one" != null ] || die "no one-to-one Talk conversation"
  talk_api "/ocs/v2.php/apps/spreed/api/v1/chat/$one" -X POST --data-urlencode "message=Demo hello" >/dev/null
  unset talk_auth
fi

export INTEROP_PREFIX="$PREFIX" INTEROP_BROWSER_IMAGE="$BROWSER_IMAGE"
export INTEROP_TCP_PORTS="$MATRIX_PORT $ELEMENT_PORT ${TALK_PORT:-}" INTEROP_UDP_PORTS="$TURN_PORT"
export INTEROP_ELEMENT_URL="http://localhost:$ELEMENT_PORT"
export INTEROP_MATRIX_ENV="$WHINCHAT_MATRIX_ENV" INTEROP_TALK_ENV="${WHINCHAT_TALK_ENV:-}"
export WHINCHAT_INTEROP_BROWSER="$SCRIPT_DIR/interop/run-browser.sh"
export WHINCHAT_INTEROP_WORK="$STATE_DIR/browser"
mkdir -p "$WHINCHAT_INTEROP_WORK"
