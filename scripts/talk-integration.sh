#!/bin/sh
# Runs the Talk integration tests (backend and GUI core) against a throw-away
# local Nextcloud:
#   sh scripts/talk-integration.sh [extra cargo test arguments after --]
# Starts the instance, runs the ignored tests, and removes the instance again,
# also when a test fails or the script is interrupted. Not part of CI. The container and the
# tests run in a network namespace with only a loopback (scripts/lib/egress.sh); Nextcloud and
# the Talk app are installed before, with network (talk-instance.sh prepare).
set -eu

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
# Scratch XDG folders, no keyring, no session bus; podman keeps its image store.
export ISOLATE_PODMAN=1
. "$SCRIPT_DIR/lib/isolate.sh"
INSTANCE="$SCRIPT_DIR/talk-instance.sh"
. "$SCRIPT_DIR/lib/egress.sh"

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

if egress_outside; then
  "$INSTANCE" down >/dev/null 2>&1 || true
  "$INSTANCE" prepare
  egress_enter "$0" "$@"
fi
"$INSTANCE" up
WHINCHAT_TALK_ENV=$("$INSTANCE" env)
export WHINCHAT_TALK_ENV
egress_check "${TALK_PREFIX:-whinchat-talk-test}"
# The brute-force protection of the instance counts the tests' wrong logins.
"$INSTANCE" unthrottle >/dev/null 2>&1 || true

cd "$REPO_DIR"
# One test at a time: they share the seeded rooms and users.
cargo test -p whinchat-backend-selfhosted --features test-support --test integration \
  -- --ignored --test-threads=1 "$@"
# The calendar (CalDAV) of the same instance: synthetic events, removed again.
cargo test -p whinchat-backend-selfhosted --features test-support --test calendar_integration \
  -- --ignored --test-threads=1 "$@"
# The mirroring engine between alice's and bob's calendars of the same instance.
cargo test -p whinchat-gui --bin whinchat -- --ignored --test-threads=1 core::calendar::tests::nextcloud "$@"
# The GUI core with the Talk backend next to a fake one (needs curl, plays the browser).
cargo test -p whinchat-gui --bin whinchat -- --ignored --test-threads=1 core::tests::talk "$@"
