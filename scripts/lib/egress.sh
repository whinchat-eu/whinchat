# shellcheck shell=sh
# Sourced by the container test scripts (scripts/*-integration.sh): their containers and test
# processes run in a network namespace whose only interface is the loopback, so nothing in a
# test can reach a host outside this machine (no route out, not even to an IP literal).
#
#   egress_outside            true before the script runs in that namespace: the place for
#                             image pulls, builds and other downloads
#   egress_enter "$0" "$@"    runs the script again in a namespace of its own (a child of the
#                             rootless podman user namespace, as CALL_CAPTURE did); the
#                             dependencies are fetched first, cargo works offline in there
#   egress_check PREFIX       proves it: the namespace of this script has no interface but the
#                             loopback, and from the namespace of every running container whose
#                             name starts with PREFIX a TCP connect to 1.1.1.1:443 and to
#                             9.9.9.9:53 fails (a connect only, no data); fails the script if
#                             one gets through
#
# Containers with --network host share the namespace; one with pasta gets a namespace of its
# own whose only way out is pasta in this namespace. Needs rootless podman (docker's daemon
# lives outside it: refused), ip, unshare and nsenter (util-linux) and bash for the probe.

egress_outside() { [ -z "${WHINCHAT_TEST_NETNS:-}" ]; }

egress_enter() {
  egress_outside || return 0
  [ "${CONTAINER:-podman}" = podman ] || {
    echo "error: CONTAINER=${CONTAINER}: the tests need rootless podman for a network namespace without a way out" >&2
    exit 1
  }
  for _eg_t in ip unshare nsenter bash; do
    command -v "$_eg_t" >/dev/null 2>&1 || { echo "error: missing tool: $_eg_t" >&2; exit 1; }
  done
  (cd "$REPO_DIR" && cargo fetch --locked -q) || { echo "error: cargo fetch failed" >&2; exit 1; }
  # isolate.sh of the run in there takes over the scratch folder (and removes it at the end).
  export WHINCHAT_TEST_NETNS=1 CARGO_NET_OFFLINE=true ISOLATE_SCRATCH="${_iso_dir:-}"
  echo "[egress] the containers and tests run in a network namespace with only a loopback"
  exec podman unshare unshare -n sh -c 'ip link set lo up && exec sh "$@"' sh "$@"
}

# The probe: "blocked <target>" or "REACHED <target>" per target.
_egress_probe='for t in 1.1.1.1/443 9.9.9.9/53; do
  if timeout 5 bash -c "exec 3<>/dev/tcp/$t" 2>/dev/null; then echo "REACHED $t"; else echo "blocked $t"; fi
done'

egress_check() {
  _eg_if=$(awk 'NR > 2 { sub(":", "", $1); if ($1 != "lo") printf "%s ", $1 }' /proc/net/dev)
  [ -z "$_eg_if" ] || { echo "error: [egress] the test namespace has interfaces besides lo: $_eg_if" >&2; exit 1; }
  _eg_out="this script: $(bash -c "$_egress_probe" | tr '\n' ' ')"
  for _eg_c in $(podman ps --filter "name=^$1" --format '{{.Names}}'); do
    _eg_pid=$(podman inspect --format '{{.State.Pid}}' "$_eg_c")
    _eg_r=$(nsenter -t "$_eg_pid" -n bash -c "$_egress_probe" | tr '\n' ' ') || _eg_r=
    _eg_out="$_eg_out
$_eg_c ($(podman inspect --format '{{.HostConfig.NetworkMode}}' "$_eg_c")): $_eg_r"
  done
  echo "$_eg_out" | sed 's/^/[egress] /'
  # Every line must name both targets as blocked; a probe that did not run counts as a failure.
  if echo "$_eg_out" | grep -q REACHED || echo "$_eg_out" | grep -v -q 'blocked 1.1.1.1/443 blocked 9.9.9.9/53'; then
    echo "error: [egress] a test container or process can reach the internet (or the probe did not run)" >&2
    exit 1
  fi
}
