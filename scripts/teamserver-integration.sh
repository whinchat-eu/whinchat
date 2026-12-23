#!/bin/sh
# Runs the Mattermost integration tests of the backend crate against a throw-away
# local Mattermost (and PostgreSQL):
#   sh scripts/teamserver-integration.sh [extra cargo test arguments after --]
# Starts the instance, runs the ignored tests, and removes the instance again,
# also when a test fails or the script is interrupted. Without podman the tests skip, loudly
# (with WHINCHAT_TEAMSERVER_REQUIRED set, as in CI, the skip fails the script).
# The containers and the tests run in a network namespace with only a loopback
# (scripts/lib/egress.sh; rootless podman only, docker is refused); the images are pulled before.
set -eu

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
# Scratch XDG folders, no keyring, no session bus; podman keeps its image store.
export ISOLATE_PODMAN=1
. "$SCRIPT_DIR/lib/isolate.sh"
INSTANCE="$SCRIPT_DIR/teamserver-instance.sh"
CONTAINER=${CONTAINER:-podman}
MM_IMAGE=${MM_IMAGE:-docker.io/mattermost/mattermost-team-edition:12.2.1}
PG_IMAGE=${PG_IMAGE:-docker.io/library/postgres:19}

skip() {
  echo "################################################################" >&2
  echo "# SKIPPED: the Mattermost integration tests did NOT run:" >&2
  echo "# $*" >&2
  echo "################################################################" >&2
  [ -z "${WHINCHAT_TEAMSERVER_REQUIRED:-}" ] || exit 1
  exit 0
}

command -v "$CONTAINER" >/dev/null 2>&1 || skip "no $CONTAINER"
for tool in curl openssl; do
  command -v "$tool" >/dev/null 2>&1 || skip "no $tool"
done
for img in "$PG_IMAGE" "$MM_IMAGE"; do
  "$CONTAINER" image inspect "$img" >/dev/null 2>&1 ||
    "$CONTAINER" pull -q "$img" >/dev/null 2>&1 ||
    skip "the image $img is not here and could not be pulled"
done
# The containers and the tests run in a network namespace with only a loopback.
. "$SCRIPT_DIR/lib/egress.sh"
egress_enter "$0" "$@"

cleanup() {
  status=$?
  trap - EXIT INT TERM
  "$INSTANCE" down || echo "warning: the test instance could not be removed completely" >&2
  isolate_cleanup
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

"$INSTANCE" up
WHINCHAT_TEAMSERVER_ENV=$("$INSTANCE" env)
export WHINCHAT_TEAMSERVER_ENV
egress_check "${TEAMSERVER_PREFIX:-whinchat-teamserver-test}"

cd "$REPO_DIR"
# One test at a time: they share the team, the channel and the users.
cargo test -p whinchat-backend-teamserver --features test-support --test integration \
  -- --ignored --test-threads=1 "$@"
# The host process in its real sandbox against the same instance.
cargo test -p whinchat-host --test host --locked \
  -- --ignored --test-threads=1 the_mattermost_host_works_in_its_sandbox
