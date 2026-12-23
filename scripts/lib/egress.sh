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
#                             9.9.9.9:53 fails (a connect only, no data); in this script a lookup
#                             of example.com fails and one of localhost works; fails the script if
#                             one gets through
#   egress_netns CMD...       runs CMD in such a namespace (egress_enter uses it)
#
# Name resolution: a network namespace does not stop a lookup through systemd-resolved, whose
# varlink socket (/run/systemd/resolve/io.systemd.Resolve, used by nss-resolve) is a file, not a
# network address. So the namespace also gets a mount namespace of its own in which a tmpfs hides
# /run/systemd/resolve and /etc/resolv.conf names only 127.0.0.1 (nothing listens there): a
# lookup fails at once, /etc/hosts and nss-myhostname still answer for localhost.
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
  for _eg_t in ip unshare nsenter bash getent mount; do
    command -v "$_eg_t" >/dev/null 2>&1 || { echo "error: missing tool: $_eg_t" >&2; exit 1; }
  done
  (cd "$REPO_DIR" && cargo fetch --locked -q) || { echo "error: cargo fetch failed" >&2; exit 1; }
  # isolate.sh of the run in there takes over the scratch folder (and removes it at the end).
  export WHINCHAT_TEST_NETNS=1 CARGO_NET_OFFLINE=true ISOLATE_SCRATCH="${_iso_dir:-}"
  echo "[egress] the containers and tests run in a network namespace with only a loopback"
  egress_netns sh "$@"
}

egress_netns() {
  # The file for /etc/resolv.conf; removed again once it is mounted.
  _eg_rc=$(mktemp) || exit 1
  printf 'nameserver 127.0.0.1\noptions timeout:1 attempts:1\n' > "$_eg_rc"
  chmod 644 "$_eg_rc"
  exec podman unshare unshare -n -m sh -c 'set -e; rc=$1; shift
    ip link set lo up
    if [ -d /run/systemd/resolve ]; then
      mount -t tmpfs -o mode=0755 tmpfs /run/systemd/resolve
      # /etc/resolv.conf can be a link to one of these: it must still point at a file.
      cp "$rc" /run/systemd/resolve/resolv.conf
      cp "$rc" /run/systemd/resolve/stub-resolv.conf
    fi
    # Without the file the C library asks 127.0.0.1 anyway.
    if [ -e /etc/resolv.conf ]; then mount --bind "$rc" /etc/resolv.conf; fi
    rm -f "$rc"
    exec "$@"' sh "$_eg_rc" "$@"
}

# The probe: "blocked <target>" or "REACHED <target>" per target.
_egress_probe='for t in 1.1.1.1/443 9.9.9.9/53; do
  if timeout 5 bash -c "exec 3<>/dev/tcp/$t" 2>/dev/null; then echo "REACHED $t"; else echo "blocked $t"; fi
done'

# The lookup check: "resolved" or "unresolved" for example.com, "localhost ok" or "localhost FAILED".
_egress_dns() {
  if timeout 10 getent ahosts example.com >/dev/null 2>&1; then printf 'RESOLVED example.com'
  else printf 'unresolved example.com'; fi
  if getent hosts localhost >/dev/null 2>&1; then printf ' localhost ok'
  else printf ' localhost FAILED'; fi
}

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
  _eg_dns=$(_egress_dns)
  echo "$_eg_out" | sed 's/^/[egress] /'
  echo "[egress] lookups in this script: $_eg_dns"
  [ "$_eg_dns" = 'unresolved example.com localhost ok' ] || {
    echo "error: [egress] a lookup of an outside name works in the test namespace (or localhost does not)" >&2
    exit 1
  }
  # Every line must name both targets as blocked; a probe that did not run counts as a failure.
  if echo "$_eg_out" | grep -q REACHED || echo "$_eg_out" | grep -v -q 'blocked 1.1.1.1/443 blocked 9.9.9.9/53'; then
    echo "error: [egress] a test container or process can reach the internet (or the probe did not run)" >&2
    exit 1
  fi
}
