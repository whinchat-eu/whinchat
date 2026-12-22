# shellcheck shell=sh
# Sourced by scripts/call-integration.sh (CALL_INTEROP) before the tests run in their network
# namespace, which has no way out (and again by setup.sh in there): the images of the interop
# tests, Element Web from docker.io and the browser built from Debian's packages.
ELEMENT_IMAGE=${ELEMENT_IMAGE:-docker.io/vectorim/element-web:v1.12.38}
BROWSER_IMAGE=${INTEROP_BROWSER_IMAGE:-localhost/whinchat-interop-browser:trixie}

if ! "$CONTAINER" image exists "$BROWSER_IMAGE" >/dev/null 2>&1; then
  echo "[$PREFIX] building $BROWSER_IMAGE (Debian packages only)"
  # Without a systemd user session buildah cannot use the systemd cgroup manager.
  "$CONTAINER" ${CONTAINER_BUILD_FLAGS:---cgroup-manager=cgroupfs} build --network host -q \
    -t "$BROWSER_IMAGE" "$SCRIPT_DIR/interop" >/dev/null
fi
"$CONTAINER" image exists "$ELEMENT_IMAGE" >/dev/null 2>&1 || "$CONTAINER" pull -q "$ELEMENT_IMAGE" >/dev/null
