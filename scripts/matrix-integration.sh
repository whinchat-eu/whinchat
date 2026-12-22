#!/bin/sh
# Runs the Matrix integration tests of the backend crate against a throw-away
# local Synapse:
#   sh scripts/matrix-integration.sh [extra cargo test arguments after --]
# Starts the instance, runs the ignored tests, and removes the instance again,
# also when a test fails or the script is interrupted. The container and the tests run in a
# network namespace with only a loopback (scripts/lib/egress.sh): the image is pulled before.
set -eu

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
# Scratch XDG folders, no keyring, no session bus; podman keeps its image store.
export ISOLATE_PODMAN=1
. "$SCRIPT_DIR/lib/isolate.sh"
INSTANCE="$SCRIPT_DIR/matrix-instance.sh"
. "$SCRIPT_DIR/lib/egress.sh"
if egress_outside; then
  "$INSTANCE" pull
  egress_enter "$0" "$@"
fi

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
WHINCHAT_MATRIX_ENV=$("$INSTANCE" env)
export WHINCHAT_MATRIX_ENV
egress_check "${MATRIX_PREFIX:-whinchat-matrix-test}"

cd "$REPO_DIR"
# One test at a time: they share the seeded rooms and users.
cargo test -p whinchat-backend-matrix --features test-support --test integration \
  -- --ignored --test-threads=1 "$@"
